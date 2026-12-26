//! A rules module in a VM of its own: no libraries, no bytecode input, a heap
//! cap, and the host functions that `api` lists. Each call starts the module
//! afresh, so a script remembers nothing from one call to the next.
#![deny(unsafe_op_in_unsafe_fn)]

use arrayvec::ArrayVec;
use mlua_sys as lua;
#[cfg(test)]
mod tests;

use std::alloc::{Layout, alloc, dealloc, realloc};
use std::any::Any;
use std::ffi::{CStr, c_char, c_int, c_void};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr::{NonNull, null, null_mut};
use std::sync::Arc;

use super::abi::ARGS;

/// What passes between a script and the engine. Same layout as in vm.cpp.
#[derive(Clone, Copy)]
#[repr(C)]
struct Raw {
    kind: u32,
    number: f64,
    text: *const c_char,
    len: usize,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Value<'a> {
    Nil,
    Number(f64),
    Text(&'a str),
    Flag(bool),
    Function,
    /// A table with items from 1 on, and nothing else.
    List(&'a [Value<'a>]),
    /// Any other table, one within a list, or text that is not UTF-8.
    Other,
}

/// What the engine answers a script: a value, or a table of them.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Answer {
    Nil,
    Number(f64),
    Flag(bool),
    Text(String),
    List(Vec<Answer>),
    /// Fields by name.
    Record(Vec<(&'static str, Answer)>),
}

/// What only a script can hold is nothing to the engine.
impl From<Value<'_>> for Answer {
    fn from(value: Value<'_>) -> Self {
        match value {
            Value::Nil | Value::Function | Value::List(_) | Value::Other => Self::Nil,
            Value::Number(n) => Self::Number(n),
            Value::Flag(on) => Self::Flag(on),
            Value::Text(text) => Self::Text(text.into()),
        }
    }
}

impl Answer {
    /// This value, then all it holds.
    fn lay(&self, out: &mut Vec<Raw>) {
        let holding = |kind, count: usize| Raw {
            kind,
            number: count as f64,
            ..Value::Nil.raw()
        };
        match self {
            Self::Nil => out.push(Value::Nil.raw()),
            Self::Number(n) => out.push(Value::Number(*n).raw()),
            Self::Flag(on) => out.push(Value::Flag(*on).raw()),
            Self::Text(text) => out.push(Value::Text(text).raw()),
            Self::List(items) => {
                out.push(holding(7, items.len()));
                items.iter().for_each(|item| item.lay(out));
            }
            Self::Record(fields) => {
                out.push(holding(8, fields.len()));
                for (name, value) in fields {
                    out.push(Value::Text(name).raw());
                    value.lay(out);
                }
            }
        }
    }
}

impl Value<'_> {
    fn raw(self) -> Raw {
        let (kind, number, text) = match self {
            Self::Nil => (0, 0., ""),
            Self::Number(n) => (1, n, ""),
            Self::Text(text) => (2, 0., text),
            Self::Flag(on) => (3, f64::from(u8::from(on)), ""),
            Self::Function => (4, 0., ""),
            Self::List(_) | Self::Other => (5, 0., ""),
        };
        Raw {
            kind,
            number,
            text: text.as_ptr().cast(),
            len: text.len(),
        }
    }
}

impl Raw {
    /// # Safety
    /// `text` holds `len` bytes for as long as `'a` when `kind` is text.
    unsafe fn value<'a>(self) -> Value<'a> {
        match self.kind {
            0 => Value::Nil,
            1 => Value::Number(self.number),
            2 => {
                // SAFETY: by the contract above.
                let bytes = unsafe { std::slice::from_raw_parts(self.text.cast(), self.len) };
                std::str::from_utf8(bytes).map_or(Value::Other, Value::Text)
            }
            3 => Value::Flag(self.number != 0.),
            4 => Value::Function,
            _ => Value::Other,
        }
    }
}

/// Same layout as in vm.cpp, which says what each field is.
#[repr(C)]
struct Call {
    fuel: u64,
    handler: *const c_char,
    voice: usize,
    facts: *const Raw,
    hosts: *const Raw,
    questions: usize,
    orders: usize,
    answer: unsafe extern "C" fn(
        *mut c_void,
        usize,
        *const Raw,
        usize,
        *mut u64,
        *mut usize,
    ) -> *const Raw,
    context: *mut c_void,
    result: Raw,
    collect: bool,
}

// vm.cpp has no header to take these from.
const _: () = assert!(
    lua::LUA_REGISTRYINDEX == -1_002_000
        && lua::LUA_GLOBALSINDEX == lua::LUA_REGISTRYINDEX - 2
        && lua::LUA_GCCOLLECT == 2
        && lua::LUA_TBOOLEAN == 1
        && lua::LUA_TNUMBER == 3
        && lua::LUA_TSTRING == 5
        && lua::LUA_TTABLE == 6
        && lua::LUA_TFUNCTION == 7
);

#[link(name = "dispatch_vm", kind = "static")]
// SAFETY: signatures match vm.cpp. Both are noexcept.
unsafe extern "C" {
    // Same pointer type as mlua_sys::luau_compile_; recheck on upgrades.
    #[expect(
        improper_ctypes,
        reason = "mlua-sys 0.14's non-exhaustive repr(C) options match Luau 0.748 luacode.h"
    )]
    fn dispatch_compile(
        state: *mut lua::lua_State,
        text: *const c_char,
        len: usize,
        options: *mut lua::lua_CompileOptions,
        out_code: *mut *mut c_char,
        out_size: *mut usize,
    ) -> c_int;
    fn dispatch_free(code: *mut c_char);
    fn dispatch_install(state: *mut lua::lua_State, code: *const c_char, size: usize) -> c_int;
    fn dispatch_call(state: *mut lua::lua_State, call: *mut Call) -> c_int;
}

// SAFETY: the C++ step hook can throw, but is installed only under lua_cpcall.
unsafe extern "C-unwind" {
    fn dispatch_step(state: *mut lua::lua_State, debug: *mut lua::lua_Debug);
}

/// What a script asks of the engine during a call: a host function by its
/// place in the list, with its arguments and the steps that are left. The
/// engine takes from those what the answer costs.
pub(super) type Asked<'a> = dyn FnMut(usize, &[Value<'_>], &mut u64) -> Result<Answer, String> + 'a;

struct Context<'a, 'b> {
    asked: &'a mut Asked<'b>,
    /// The last answer, or why there was none, and the same as vm.cpp reads
    /// it: that points into the first.
    last: Result<Answer, String>,
    laid: &'a mut Vec<Raw>,
}

/// # Safety
/// vm.cpp calls it during `dispatch_call`, with the context of that call and
/// `count` values from the script's stack: up to five, and what the lists
/// among them hold after each. A panic must not leave it, as that aborts.
unsafe extern "C" fn answer(
    context: *mut c_void,
    row: usize,
    args: *const Raw,
    count: usize,
    fuel: *mut u64,
    length: *mut usize,
) -> *const Raw {
    // SAFETY: by the contract above; the context is borrowed for the call,
    // and vm.cpp leaves its live fuel alone until this returns.
    let (context, raw, fuel) = unsafe {
        let args: &[Raw] = if count == 0 {
            &[]
        } else {
            std::slice::from_raw_parts(args, count)
        };
        (&mut *context.cast::<Context>(), args, &mut *fuel)
    };
    let mut values: ArrayVec<Value<'_>, { ARGS + 64 }> = ArrayVec::new();
    for r in raw {
        // SAFETY: the text is on the script's stack until this returns.
        values.push(unsafe { r.value() });
    }
    let mut args: ArrayVec<Value<'_>, ARGS> = ArrayVec::new();
    let mut at = 0;
    while at < count && !args.is_full() {
        let items = if raw[at].kind == 7 {
            raw[at].number as usize
        } else {
            0
        };
        let held = &values[at + 1..][..items];
        args.push(if raw[at].kind == 7 {
            Value::List(held)
        } else {
            values[at]
        });
        at += 1 + items;
    }
    context.laid.clear();
    // The script fails on a panic, and what that left half done goes with it:
    // with no `pcall`, nothing of the script runs on.
    let asked = AssertUnwindSafe(|| (context.asked)(row, &args, fuel));
    context.last = catch_unwind(asked).unwrap_or_else(|panic| Err(broke(&*panic)));
    match &context.last {
        Ok(answer) => answer.lay(context.laid),
        // Raises this reason in the script.
        Err(why) => context.laid.push(Raw {
            kind: 6,
            ..Value::Text(why).raw()
        }),
    }
    // SAFETY: vm.cpp passes a live length.
    unsafe { *length = context.laid.len() };
    context.laid.as_ptr()
}

/// A panic of the engine, as the reason why a script failed.
fn broke(panic: &(dyn Any + Send)) -> String {
    let text = (panic.downcast_ref::<String>().map(String::as_str))
        .or_else(|| panic.downcast_ref::<&str>().copied());
    format!("the engine broke on this: {}", text.unwrap_or("a panic"))
}

/// One call of a handler.
pub(super) struct Ask<'a> {
    pub handler: &'a CStr,
    /// The module's own, or that of one of its voices, from 1.
    pub voice: usize,
    /// The table it is given.
    pub facts: &'a Answer,
    /// The host functions it may use: the questions, then the orders. With
    /// neither it is given only the facts.
    pub questions: &'a [&'a str],
    pub orders: &'a [&'a str],
}

/// The steps left of a budget, and the memory to give back first.
pub(super) struct Budget {
    pub steps: u64,
    /// Collect what earlier calls left, so that how much memory a call has
    /// does not depend on what ran before this budget.
    pub collect: bool,
}

const MEMORY: &str = "VM memory";
const STEPS: &str = "step budget";

/// Whether this is the reason of a call that had too few steps left.
pub(super) fn overran(why: &str) -> bool {
    why.contains(STEPS) || why.contains(" in one tick")
}

pub fn version() -> Option<&'static str> {
    lua::luau_version()
}

struct Heap {
    cap: usize,
    live: usize,
    #[cfg(test)]
    requests: usize,
    #[cfg(test)]
    fail_at: Option<usize>,
    denied: bool,
}

impl Heap {
    fn new(cap: usize) -> Self {
        Self {
            cap,
            live: 0,
            #[cfg(test)]
            requests: 0,
            #[cfg(test)]
            fail_at: None,
            denied: false,
        }
    }

    fn deny(&mut self) -> *mut c_void {
        self.denied = true;
        null_mut()
    }
}

// Luau supplies the previous size for a non-null block. Use one fixed
// alignment for all allocations and update accounting only on success.
unsafe extern "C" fn reserve(
    ud: *mut c_void,
    block: *mut c_void,
    old: usize,
    new: usize,
) -> *mut c_void {
    // SAFETY: the VM exclusively borrows this heap through lua_close.
    let heap = unsafe { &mut *ud.cast::<Heap>() };
    let old = if block.is_null() { 0 } else { old };
    let Some(next) = heap.live.checked_sub(old).and_then(|n| n.checked_add(new)) else {
        return heap.deny();
    };
    #[cfg(test)]
    if new != 0 {
        heap.requests = heap.requests.wrapping_add(1);
    }
    if next > heap.cap {
        return heap.deny();
    }
    let (Ok(before), Ok(after)) = (
        Layout::from_size_align(old, 16),
        Layout::from_size_align(new, 16),
    ) else {
        return heap.deny();
    };
    #[cfg(test)]
    let inject = heap.fail_at == Some(heap.requests);
    #[cfg(not(test))]
    let inject = false;
    // SAFETY: only nonzero layouts are allocated. Every non-null block
    // came from this allocator with exactly the old size and alignment.
    let result = unsafe {
        if new == 0 {
            if !block.is_null() {
                dealloc(block.cast(), before);
            }
            null_mut()
        } else if inject {
            // Simulate the allocator returning null, not a cap refusal.
            null_mut()
        } else if block.is_null() {
            alloc(after)
        } else {
            realloc(block.cast(), before, new)
        }
    };
    if !result.is_null() || new == 0 {
        heap.live = next;
    } else {
        return heap.deny();
    }
    result.cast()
}

pub(super) struct Vm {
    state: NonNull<lua::lua_State>,
    heap: NonNull<Heap>,
    /// Reused marshalling buffers, always cleared before returning from a call.
    facts: Vec<Raw>,
    hosts: Vec<Raw>,
    laid: Vec<Raw>,
}

// SAFETY: one owner, no thread-affine resources, global allocator, no
// outstanding calls or callbacks between &mut operations. The state and
// boxed heap stay put when the handle moves, and scratch buffers are empty
// between calls. NonNull keeps it !Sync.
unsafe impl Send for Vm {}

impl Drop for Vm {
    fn drop(&mut self) {
        // SAFETY: sole owner, live heap; no user finalizers or open libraries.
        // Reclaim the leaked box exactly once, after the last callback.
        let heap = unsafe {
            lua::lua_close(self.state.as_ptr());
            Box::from_raw(self.heap.as_ptr())
        };
        debug_assert_eq!(heap.live, 0);
    }
}

impl Vm {
    #[cfg(test)]
    pub(super) fn load(cap: usize, text: &str) -> Result<Self, String> {
        Self::load_with_heap(Heap::new(cap), text)
    }

    pub(super) fn compile_and_load(cap: usize, text: &str) -> Result<(Self, Arc<[u8]>), String> {
        Self::compile_and_load_with_heap(Heap::new(cap), text)
    }

    pub(super) fn load_bytecode(cap: usize, bytecode: &[u8]) -> Result<Self, String> {
        let mut vm = Self::new_state(Heap::new(cap))?;
        vm.install_bytecode(bytecode)?;
        Ok(vm)
    }

    #[cfg(test)]
    fn load_with_heap(heap: Heap, text: &str) -> Result<Self, String> {
        Self::compile_and_load_with_heap(heap, text).map(|(vm, _)| vm)
    }

    fn new_state(heap: Heap) -> Result<Self, String> {
        let heap = NonNull::from(Box::leak(Box::new(heap)));
        // SAFETY: reserve cannot panic. The heap outlives protected bootstrap,
        // partial-state cleanup on OOM, and the final close on success.
        let ptr = unsafe { lua::lua_newstate(reserve, heap.as_ptr().cast()) };
        let Some(state) = NonNull::new(ptr) else {
            // SAFETY: bootstrap failed and cleaned up. No live VM holds ud.
            unsafe { drop(Box::from_raw(heap.as_ptr())) }
            return Err(MEMORY.into());
        };
        Ok(Self {
            state,
            heap,
            facts: Vec::new(),
            hosts: Vec::new(),
            laid: Vec::new(),
        })
    }

    fn compile_and_load_with_heap(heap: Heap, text: &str) -> Result<(Self, Arc<[u8]>), String> {
        let mut vm = Self::new_state(heap)?;
        let ptr = vm.state.as_ptr();
        // Instruction budgets depend on the bytecode emitted at these levels.
        let mut options = lua::lua_CompileOptions::default();
        options.optimizationLevel = 1;
        options.debugLevel = 1;
        let mut code = null_mut();
        let mut size = 0;
        // SAFETY: fresh state. The shim borrows options only during
        // compilation and catches compiler exceptions.
        let compiled = unsafe {
            lua::lua_gc(ptr, lua::LUA_GCSTOP, 0);
            dispatch_compile(
                ptr,
                text.as_ptr().cast(),
                text.len(),
                &mut options,
                &mut code,
                &mut size,
            )
        };
        if compiled != lua::LUA_OK {
            // SAFETY: no active call; heap is live.
            if unsafe { vm.heap.as_ref().denied } {
                return Err(MEMORY.into());
            }
            vm.settle(compiled)?;
            return Err("it stopped with an error".into());
        }
        // SAFETY: `dispatch_compile` returned 0, so `code` points to `size`
        // bytes allocated by `luau_compile` and freed via `dispatch_free`.
        let bytecode: Arc<[u8]> = unsafe {
            let bytes = std::slice::from_raw_parts(code.cast::<u8>(), size);
            let arc = Arc::from(bytes);
            dispatch_free(code);
            arc
        };
        vm.install_bytecode(&bytecode)?;
        Ok((vm, bytecode))
    }

    fn install_bytecode(&mut self, bytecode: &[u8]) -> Result<(), String> {
        let ptr = self.state.as_ptr();
        // SAFETY: fresh state; bytecode came from `dispatch_compile` and is
        // loaded under a protected call.
        unsafe {
            lua::lua_gc(ptr, lua::LUA_GCSTOP, 0);
            let status = dispatch_install(ptr, bytecode.as_ptr().cast(), bytecode.len());
            // luau_load gives the same status for bad syntax and for OOM.
            if status != lua::LUA_OK && self.heap.as_ref().denied {
                return Err(MEMORY.into());
            }
            self.settle(status)?;
            (*lua::lua_callbacks(ptr)).debugstep = Some(dispatch_step);
            lua::lua_singlestep(ptr, 1);
        }
        Ok(())
    }

    /// Take the message a failed call left.
    fn settle(&mut self, status: c_int) -> Result<(), String> {
        let l = self.state.as_ptr();
        // SAFETY: no active call. Only a string is read, so nothing is
        // converted or allocated.
        unsafe {
            let result = if status == lua::LUA_OK {
                Ok(())
            } else if status == lua::LUA_ERRMEM {
                Err(MEMORY.into())
            } else if lua::lua_gettop(l) > 0 && lua::lua_type(l, -1) == lua::LUA_TSTRING {
                let mut len = 0;
                let text = lua::lua_tolstring(l, -1, &mut len);
                let text = std::slice::from_raw_parts(text.cast(), len);
                // "line:4: ..." is how Luau names a place in the chunk "line".
                let text = String::from_utf8_lossy(text);
                Err(match text.strip_prefix("line:") {
                    Some(rest) => format!("line {rest}"),
                    None => text.into_owned(),
                })
            } else {
                Err("it stopped with an error".into())
            };
            lua::lua_settop(l, 0);
            result
        }
    }

    /// Visit each entry of the table that the module returns, or of one of
    /// its voices, from 1.
    pub(super) fn entries(
        &mut self,
        voice: usize,
        budget: &mut Budget,
        answer: &mut Asked<'_>,
    ) -> Result<(), String> {
        self.facts.clear();
        self.hosts.clear();
        self.enter((null(), voice), [0, 0], budget, answer)
            .map(drop)
    }

    /// Call a handler that the module declares. The number it returned, if
    /// that is all it returned.
    pub(super) fn call(
        &mut self,
        ask: &Ask<'_>,
        budget: &mut Budget,
        answer: &mut Asked<'_>,
    ) -> Result<Option<f64>, String> {
        self.facts.clear();
        ask.facts.lay(&mut self.facts);
        self.hosts.clear();
        self.hosts.extend(
            ask.questions
                .iter()
                .chain(ask.orders)
                .map(|&name| Value::Text(name).raw()),
        );
        let split = [ask.questions.len(), ask.orders.len()];
        let handler = (ask.handler.as_ptr(), ask.voice);
        self.enter(handler, split, budget, answer)
    }

    fn enter(
        &mut self,
        (handler, voice): (*const c_char, usize),
        [questions, orders]: [usize; 2],
        budget: &mut Budget,
        asked: &mut Asked<'_>,
    ) -> Result<Option<f64>, String> {
        self.laid.clear();
        let facts_ptr = self.facts.as_ptr();
        let hosts_ptr = self.hosts.as_ptr();
        let state_ptr = self.state.as_ptr();
        let mut context = Context {
            asked,
            last: Ok(Answer::Nil),
            laid: &mut self.laid,
        };
        let mut call = Call {
            fuel: budget.steps,
            handler,
            voice,
            facts: facts_ptr,
            hosts: hosts_ptr,
            questions,
            orders,
            answer,
            context: std::ptr::from_mut(&mut context).cast(),
            result: Value::Nil.raw(),
            collect: budget.collect,
        };
        // SAFETY: no active call. The VM borrows the call, its slices and the
        // context only until the protected call returns.
        let status = unsafe { dispatch_call(state_ptr, &mut call) };
        drop(context);
        self.facts.clear();
        self.hosts.clear();
        self.laid.clear();
        budget.collect = false;
        if call.fuel == u64::MAX {
            budget.steps = 0;
            // SAFETY: no active call; drops the error value.
            unsafe { lua::lua_settop(state_ptr, 0) };
            return Err(STEPS.into());
        }
        budget.steps = call.fuel;
        self.settle(status)?;
        Ok((call.result.kind == 1).then_some(call.result.number))
    }

    #[cfg(test)]
    fn requests(&self) -> usize {
        // SAFETY: no active call; the allocator is idle until the next &mut operation.
        unsafe { self.heap.as_ref().requests }
    }
}
