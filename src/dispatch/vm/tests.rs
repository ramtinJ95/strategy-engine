use super::{Heap, Vm, null_mut, reserve, version};
use crate::dispatch::CAP;
use crate::traffic::allocations::ALLOCATIONS;

fn call(vm: &mut Vm, three: [f64; 3], fuel: u32) -> Result<f64, &'static str> {
    let mut args = [0.; 8];
    args[..3].copy_from_slice(&three);
    vm.call(args, false, fuel)
}

const MIN: &str = "--!strict
return function(free: number, demand: number, capacity: number): number
    if free < demand then demand = free end
    if capacity < demand then return capacity end
    return demand
end";

// Both failed bootstrap and lua_close must release the entire heap.
// Check after the last callback, never inside the allocator.
impl Drop for Heap {
    fn drop(&mut self) {
        assert_eq!(self.live, 0, "allocation {:?}", self.fail_at);
        if let Some(index) = self.fail_at {
            assert!(self.denied, "missed allocation {index}");
        }
    }
}

#[test]
fn failing_each_scalar_allocation_releases_the_entire_heap() {
    fn scalar(heap: Heap) -> Result<(f64, usize), &'static str> {
        let mut vm = Vm::load_with_heap(heap, MIN)?;
        Ok((call(&mut vm, [4., 4., 2.], 32)?, vm.requests()))
    }

    let (value, requests) = scalar(Heap::new(CAP)).unwrap();
    assert_eq!(value, 2.);
    assert!(requests > 0);
    for index in 1..=requests {
        let mut heap = Heap::new(CAP);
        heap.fail_at = Some(index);
        let outcome = scalar(heap);
        // Even a failure during luau_load is OOM, not a bad chunk.
        assert!(
            matches!(outcome, Ok((2., _)) | Err("VM memory")),
            "allocation {index}: {outcome:?}"
        );
    }
}

#[test]
fn failed_grow_keeps_the_old_block_and_exact_charge() {
    let mut heap = Heap::new(CAP);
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

#[test]
fn scalar_moves_between_workers_and_reuses_the_warm_stack() {
    assert_eq!(version(), Some("0.748"));
    let mut rule = Vm::load(CAP, MIN).unwrap();
    assert_eq!(call(&mut rule, [4., 4., 2.], 32), Ok(2.));
    std::thread::scope(|s| {
        s.spawn(move || {
            let before = ALLOCATIONS.get();
            assert_eq!(call(&mut rule, [1., 4., 2.], 32), Ok(1.));
            assert_eq!(call(&mut rule, [4., 3., 4.], 32), Ok(3.));
            assert_eq!(ALLOCATIONS.get(), before);
        });
    });
}

#[test]
fn exact_result_shape_does_not_coerce_or_discard() {
    for values in ["'2'", "false", "", "2, 1", "2, nil"] {
        let source = format!("return function() return {values} end");
        let mut rule = Vm::load(CAP, &source).unwrap();
        assert_eq!(
            call(&mut rule, [0.; 3], 32),
            Err("expected one number"),
            "{values}"
        );
    }
}

#[test]
fn refusal_leaves_the_function_callable() {
    let mut rule = Vm::load(CAP, MIN).unwrap();
    assert_eq!(call(&mut rule, [4., 4., 2.], 1), Err("step budget"));
    assert_eq!(call(&mut rule, [4., 4., 2.], 32), Ok(2.));
}

#[test]
fn cap_during_load_reports_memory_without_tainting_the_next_load() {
    // Bootstrap fits, but loading MIN requires one more byte at its peak.
    let peak = Vm::load(CAP, MIN).unwrap().peak();
    assert_eq!(Vm::load(peak - 1, MIN).err(), Some("VM memory"));

    // Unlike the borrowed smoke heap, each load consumes its own heap.
    // The next load on this thread must report syntax, not the prior OOM.
    assert_eq!(Vm::load(CAP, "return (").err(), Some("load"));
}

#[test]
fn allocation_limit_covers_creation_and_growth() {
    assert_eq!(Vm::load(1, MIN).err(), Some("VM memory"));

    let grow = "return function(n) local t = {} for i=1,n do t[i]=i end return n end";
    let mut rule = Vm::load(CAP, grow).unwrap();
    assert_eq!(call(&mut rule, [4., 0., 0.], 100), Ok(4.));
    assert_eq!(
        call(&mut rule, [131_072., 0., 0.], 2_000_000),
        Err("VM memory")
    );
    let peak = rule.peak();
    assert!(peak > 0 && peak <= CAP);
}

#[test]
fn runtime_error_and_wrong_module_shape_are_protected() {
    assert_eq!(Vm::load(CAP, "return os.clock()").err(), Some("VM call"));
    assert_eq!(Vm::load(CAP, "return 2").err(), Some("expected function"));
    assert_eq!(
        Vm::load(CAP, "return function() end, nil").err(),
        Some("expected function")
    );
}
