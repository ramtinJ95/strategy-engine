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
    requests: usize,
    fail_at: Option<usize>,
    denied: bool,
}

impl Heap {
    pub fn new(cap: usize) -> Self {
        Self {
            cap,
            live: 0,
            peak: 0,
            requests: 0,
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
    if next > heap.cap {
        return heap.deny();
    }
    let (Ok(before), Ok(after)) = (
        Layout::from_size_align(old, 16),
        Layout::from_size_align(new, 16),
    ) else {
        return heap.deny();
    };
    if new != 0 {
        heap.requests = heap.requests.wrapping_add(1);
    }
    // SAFETY: only nonzero layouts are allocated. Every non-null block
    // came from this allocator with exactly the old size and alignment.
    let result = unsafe {
        if new == 0 {
            if !block.is_null() {
                dealloc(block.cast(), before);
            }
            null_mut()
        } else if heap.fail_at == Some(heap.requests) {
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

#[test]
fn failing_each_scalar_allocation_releases_the_entire_heap() {
    fn scalar(heap: &mut Heap) -> Result<f64, &'static str> {
        Vm::load(heap, super::MIN)?.call([4., 4., 2.], 32)
    }

    let mut baseline = Heap::new(super::CAP);
    assert_eq!(scalar(&mut baseline), Ok(2.));
    assert_eq!(baseline.live, 0);
    assert!(baseline.requests > 0);
    for index in 1..=baseline.requests {
        let mut heap = Heap::new(super::CAP);
        heap.fail_at = Some(index);
        let outcome = scalar(&mut heap);
        assert_eq!(heap.live, 0, "allocation {index}");
        assert!(heap.denied, "missed allocation {index}");
        // This is a valid chunk. Even a failure during luau_load must
        // report memory exhaustion rather than a syntax/load error.
        assert!(
            matches!(outcome, Ok(2.) | Err("VM memory")),
            "allocation {index}: {outcome:?}"
        );
    }
}

#[test]
fn cap_during_load_reports_memory_and_reusing_the_heap_clears_the_refusal() {
    // Bootstrap needs less than loading MIN. Stop one byte short of the
    // measured load peak rather than assuming a platform-specific layout.
    let mut baseline = Heap::new(super::CAP);
    drop(Vm::load(&mut baseline, super::MIN).unwrap());
    assert_eq!(baseline.live, 0);

    let mut heap = Heap::new(baseline.peak - 1);
    assert_eq!(Vm::load(&mut heap, super::MIN).err(), Some("VM memory"));
    assert!(heap.denied);
    assert_eq!(heap.live, 0);

    heap.cap = super::CAP;
    assert_eq!(Vm::load(&mut heap, "return (").err(), Some("load"));
    assert!(!heap.denied);
    assert_eq!(heap.live, 0);
}

#[test]
fn failed_grow_keeps_the_old_block_and_exact_charge() {
    let mut heap = Heap::new(super::CAP);
    heap.fail_at = Some(2);
    let ud = std::ptr::from_mut(&mut heap).cast();
    // SAFETY: identical size/alignment pairs to the VM contract. Failed
    // realloc preserves the original 32-byte block until the final free.
    unsafe {
        let block = reserve(ud, null_mut(), 0, 32);
        assert!(!block.is_null());
        let grown = reserve(ud, block, 32, 96);
        assert!(grown.is_null());
        let charge = ((*ud.cast::<Heap>()).live, (*ud.cast::<Heap>()).peak);
        reserve(ud, block, 32, 0);
        assert_eq!(charge, (32, 32));
    }
    assert_eq!(heap.live, 0);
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
        heap.denied = false;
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
                // luau_load returns 1 for both syntax errors and OOM.
                // End the allocator borrow before reading its refusal.
                drop(vm);
                return Err(if heap.denied { "VM memory" } else { "load" });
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
