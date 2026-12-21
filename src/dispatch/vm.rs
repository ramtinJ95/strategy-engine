//! Only host-generated, strictly checked modules. No libraries, bytecode input or host functions.
#![deny(unsafe_op_in_unsafe_fn)]

use mlua_sys as lua;
#[cfg(test)]
mod tests;

use std::alloc::{Layout, alloc, dealloc, realloc};
use std::ffi::{c_char, c_void};
use std::ptr::{NonNull, null_mut};

#[link(name = "dispatch_vm", kind = "static")]
// SAFETY: signatures match vm.cpp. The compiler boundary is noexcept.
unsafe extern "C" {
    // Same pointer type as mlua_sys::luau_compile_; recheck on upgrades.
    #[expect(
        improper_ctypes,
        reason = "mlua-sys 0.14's non-exhaustive repr(C) options match Luau 0.748 luacode.h"
    )]
    fn dispatch_load(
        state: *mut lua::lua_State,
        text: *const c_char,
        len: usize,
        options: *mut lua::lua_CompileOptions,
    ) -> bool;
}

// SAFETY: the C++ step hook can throw, but is installed only under lua_pcall.
unsafe extern "C-unwind" {
    fn dispatch_step(state: *mut lua::lua_State, debug: *mut lua::lua_Debug);
}

pub fn version() -> Option<&'static str> {
    lua::luau_version()
}

struct Heap {
    cap: usize,
    live: usize,
    peak: usize,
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
            peak: 0,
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
        heap.peak = heap.peak.max(next);
    } else {
        return heap.deny();
    }
    result.cast()
}

pub(super) struct Vm {
    state: NonNull<lua::lua_State>,
    heap: NonNull<Heap>,
}

// SAFETY: one owner, no thread-affine resources, global allocator, no
// outstanding calls or callbacks between &mut operations. The state and
// boxed heap stay put when the handle moves. NonNull keeps it !Sync.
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
    pub(super) fn load(cap: usize, text: &str) -> Result<Self, &'static str> {
        Self::load_with_heap(Heap::new(cap), text)
    }

    fn load_with_heap(heap: Heap, text: &str) -> Result<Self, &'static str> {
        let heap = NonNull::from(Box::leak(Box::new(heap)));
        // SAFETY: reserve cannot panic. The heap outlives protected bootstrap,
        // partial-state cleanup on OOM, and the final close on success.
        let ptr = unsafe { lua::lua_newstate(reserve, heap.as_ptr().cast()) };
        let Some(state) = NonNull::new(ptr) else {
            // SAFETY: bootstrap failed and cleaned up. No live VM holds ud.
            unsafe { drop(Box::from_raw(heap.as_ptr())) }
            return Err("VM memory");
        };
        let mut vm = Self { state, heap };
        // Instruction budgets depend on the bytecode emitted at these levels.
        let mut options = lua::lua_CompileOptions::default();
        options.optimizationLevel = 1;
        options.debugLevel = 1;
        // Pin the shim inputs independently of the instruction count.
        #[cfg(test)]
        assert_eq!((options.optimizationLevel, options.debugLevel), (1, 1));
        // SAFETY: fresh state with stack space for one chunk. The shim
        // borrows options only during compilation and catches compiler
        // exceptions; luau_load protects deserialization.
        unsafe {
            lua::lua_gc(ptr, lua::LUA_GCSTOP, 0);
            if !dispatch_load(ptr, text.as_ptr().cast(), text.len(), &mut options) {
                // luau_load returns 1 for both syntax errors and OOM.
                // The callback has returned and vm still owns the heap.
                return Err(if heap.as_ref().denied {
                    "VM memory"
                } else {
                    "load"
                });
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

    #[cfg(test)]
    fn peak(&self) -> usize {
        // SAFETY: private accessor between calls; the box is live through Drop.
        unsafe { self.heap.as_ref().peak }
    }

    pub(super) fn requests(&self) -> usize {
        // SAFETY: no active call; the allocator is idle until the next &mut operation.
        unsafe { self.heap.as_ref().requests }
    }

    pub(super) fn call(
        &mut self,
        args: [f64; 8],
        last: bool,
        budget: u32,
    ) -> Result<f64, &'static str> {
        let l = self.state.as_ptr();
        // SAFETY: outside pcall, only slot one (the function) is in use.
        // Ten more slots fit in the base frame (LUA_MINSTACK = 20), so
        // lua_checkstack need not grow it. These pushes run no script.
        unsafe {
            if lua::lua_checkstack(l, 10) == 0 {
                return Err("VM stack");
            }
            lua::lua_pushvalue(l, 1);
            for n in args {
                lua::lua_pushnumber(l, n);
            }
            lua::lua_pushboolean(l, last.into());
        }
        let status = self.run(9, budget);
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
