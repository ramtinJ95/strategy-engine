//! Trusted scalar smoke fixture only. No libraries, bytecode input or host functions.
#![deny(unsafe_op_in_unsafe_fn)]

use mlua_sys as lua;
use std::alloc::{GlobalAlloc, Layout, System, alloc, dealloc, realloc};
use std::cell::Cell;
use std::ffi::{c_char, c_void};
use std::marker::PhantomData;
use std::ptr::{NonNull, null_mut};

#[link(name = "dispatch_vm", kind = "static")]
// SAFETY: signatures match vm.cpp. The compiler boundary is noexcept.
unsafe extern "C" {
    fn dispatch_load(state: *mut lua::lua_State, text: *const c_char, len: usize) -> bool;
}

// SAFETY: the C++ step hook can throw, but is installed only under lua_pcall.
unsafe extern "C-unwind" {
    fn dispatch_step(state: *mut lua::lua_State, debug: *mut lua::lua_Debug);
}

pub fn version() -> Option<&'static str> {
    lua::luau_version()
}

pub struct Heap {
    cap: usize,
    pub live: usize,
    pub peak: usize,
}

impl Heap {
    pub fn new(cap: usize) -> Self {
        Self {
            cap,
            live: 0,
            peak: 0,
        }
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
        return null_mut();
    };
    if next > heap.cap {
        return null_mut();
    }
    let (Ok(before), Ok(after)) = (
        Layout::from_size_align(old, 16),
        Layout::from_size_align(new, 16),
    ) else {
        return null_mut();
    };
    // SAFETY: only nonzero layouts are allocated. Every non-null block
    // came from this allocator with exactly the old size and alignment.
    let result = unsafe {
        if new == 0 {
            if !block.is_null() {
                dealloc(block.cast(), before);
            }
            null_mut()
        } else if block.is_null() {
            alloc(after)
        } else {
            realloc(block.cast(), before, new)
        }
    };
    if !result.is_null() || new == 0 {
        heap.live = next;
        heap.peak = heap.peak.max(next);
    }
    result.cast()
}

pub struct Vm<'a> {
    state: NonNull<lua::lua_State>,
    heap: PhantomData<&'a mut Heap>,
}

// SAFETY: one owner, no thread-affine resources, global allocator, no
// outstanding calls or callbacks between &mut operations. The state and
// borrowed heap stay put when the handle moves. NonNull keeps it !Sync.
unsafe impl Send for Vm<'_> {}

impl Drop for Vm<'_> {
    fn drop(&mut self) {
        // SAFETY: sole owner, live heap; no user finalizers or open libraries.
        unsafe { lua::lua_close(self.state.as_ptr()) }
    }
}

impl<'a> Vm<'a> {
    pub fn load(heap: &'a mut Heap, text: &str) -> Result<Self, &'static str> {
        // SAFETY: reserve cannot panic. The exclusive heap borrow covers
        // protected bootstrap, partial-state cleanup on OOM and Drop.
        let ptr = unsafe { lua::lua_newstate(reserve, std::ptr::from_mut(heap).cast()) };
        let mut vm = Self {
            state: NonNull::new(ptr).ok_or("VM memory")?,
            heap: PhantomData,
        };
        // SAFETY: fresh state with stack space for one chunk. The shim
        // catches compiler errors; luau_load protects deserialization.
        unsafe {
            lua::lua_gc(ptr, lua::LUA_GCSTOP, 0);
            if !dispatch_load(ptr, text.as_ptr().cast(), text.len()) {
                return Err("load");
            }
            (*lua::lua_callbacks(ptr)).debugstep = Some(dispatch_step);
            lua::lua_singlestep(ptr, 1);
        }
        vm.run(0, 1024)?;
        // SAFETY: the protected call returned, so its entire result list
        // is on the stack. Keep the sole function rooted at slot one.
        if !unsafe { lua::lua_gettop(ptr) == 1 && lua::lua_type(ptr, 1) == lua::LUA_TFUNCTION } {
            return Err("expected function");
        }
        Ok(vm)
    }

    fn run(&mut self, args: i32, budget: u32) -> Result<(), &'static str> {
        let l = self.state.as_ptr();
        let mut fuel = u64::from(budget);
        // SAFETY: callers push exactly one function and args values. The
        // C++ hook borrows fuel only during this synchronous protected call.
        let status = unsafe {
            lua::lua_setthreaddata(l, std::ptr::from_mut(&mut fuel).cast());
            let status = lua::lua_pcall(l, args, lua::LUA_MULTRET, 0);
            lua::lua_setthreaddata(l, null_mut());
            status
        };
        if fuel == u64::MAX {
            Err("step budget")
        } else if status == lua::LUA_ERRMEM {
            Err("VM memory")
        } else if status != lua::LUA_OK {
            Err("VM call")
        } else {
            Ok(())
        }
    }

    pub fn call(&mut self, args: [f64; 3], budget: u32) -> Result<f64, &'static str> {
        let l = self.state.as_ptr();
        // SAFETY: slot one is the rooted function. lua_checkstack protects
        // growth; the four pushes then neither allocate nor run script code.
        unsafe {
            if lua::lua_checkstack(l, 4) == 0 {
                return Err("VM stack");
            }
            lua::lua_pushvalue(l, 1);
            for n in args {
                lua::lua_pushnumber(l, n);
            }
        }
        let status = self.run(3, budget);
        // SAFETY: pcall preserves slot one. Inspect exactly one actual
        // number without coercion, then pop all results or the error.
        unsafe {
            let result = status.and_then(|()| {
                if lua::lua_gettop(l) != 2 || lua::lua_type(l, 2) != lua::LUA_TNUMBER {
                    return Err("expected one number");
                }
                Ok(lua::lua_tonumber(l, 2))
            });
            lua::lua_settop(l, 1);
            result
        }
    }
}

struct Counter;
#[global_allocator]
static COUNTER: Counter = Counter;
thread_local! { static REQUESTS: Cell<usize> = const { Cell::new(0) }; }

pub fn allocations() -> usize {
    REQUESTS.get()
}

// SAFETY: forwards unchanged layouts to System. Constant TLS doesn't
// allocate; default realloc and alloc_zeroed also pass through alloc.
unsafe impl GlobalAlloc for Counter {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let _ = REQUESTS.try_with(|n| n.set(n.get().wrapping_add(1)));
        // SAFETY: caller supplies a nonzero valid layout.
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: same System pointer and layout as on allocation.
        unsafe { System.dealloc(ptr, layout) }
    }
}
