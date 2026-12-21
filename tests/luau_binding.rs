//! Dependency gate, not a live dispatch path.
#![cfg(feature = "luau-dispatch")]
#![deny(unsafe_code)]

#[allow(unsafe_code)]
#[path = "luau_binding/vm.rs"]
mod vm;

use vm::{Heap, Vm};

const CAP: usize = 1 << 20;
const MIN: &str = "--!strict
return function(free: number, demand: number, capacity: number): number
    if free < demand then demand = free end
    if capacity < demand then return capacity end
    return demand
end";

#[test]
fn scalar_moves_between_workers_and_reuses_the_warm_stack() {
    assert_eq!(vm::version(), Some("0.748"));
    let mut heap = Heap::new(CAP);
    let mut rule = Vm::load(&mut heap, MIN).unwrap();
    assert_eq!(rule.call([4., 4., 2.], 32), Ok(2.));
    std::thread::scope(|s| {
        s.spawn(move || {
            let before = vm::allocations();
            assert_eq!(rule.call([1., 4., 2.], 32), Ok(1.));
            assert_eq!(rule.call([4., 3., 4.], 32), Ok(3.));
            assert_eq!(vm::allocations(), before);
        });
    });
    assert!(heap.peak > 0 && heap.peak <= CAP);
    assert_eq!(heap.live, 0);
}

#[test]
fn exact_result_shape_does_not_coerce_or_discard() {
    for values in ["'2'", "false", "", "2, 1", "2, nil"] {
        let mut heap = Heap::new(CAP);
        let source = format!("return function() return {values} end");
        let mut rule = Vm::load(&mut heap, &source).unwrap();
        assert_eq!(
            rule.call([0.; 3], 32),
            Err("expected one number"),
            "{values}"
        );
    }
}

#[test]
fn refusal_leaves_the_function_callable() {
    let mut heap = Heap::new(CAP);
    let mut rule = Vm::load(&mut heap, MIN).unwrap();
    assert_eq!(rule.call([4., 4., 2.], 1), Err("step budget"));
    assert_eq!(rule.call([4., 4., 2.], 32), Ok(2.));
}

#[test]
fn allocation_limit_covers_creation_and_growth() {
    let mut tiny = Heap::new(1);
    assert_eq!(Vm::load(&mut tiny, MIN).err(), Some("VM memory"));
    assert_eq!(tiny.peak, 0);

    let mut heap = Heap::new(CAP);
    let grow = "return function(n) local t = {} for i=1,n do t[i]=i end return n end";
    let mut rule = Vm::load(&mut heap, grow).unwrap();
    assert_eq!(rule.call([4., 0., 0.], 100), Ok(4.));
    assert_eq!(rule.call([131_072., 0., 0.], 2_000_000), Err("VM memory"));
    drop(rule);
    assert!(heap.peak <= CAP);
    assert_eq!(heap.live, 0);
}

#[test]
fn bad_chunk_and_runtime_error_are_protected() {
    let mut heap = Heap::new(CAP);
    assert_eq!(Vm::load(&mut heap, "return (").err(), Some("load"));
    assert_eq!(
        Vm::load(&mut heap, "return os.clock()").err(),
        Some("VM call")
    );
    assert_eq!(
        Vm::load(&mut heap, "return 2").err(),
        Some("expected function")
    );
    assert_eq!(
        Vm::load(&mut heap, "return function() end, nil").err(),
        Some("expected function")
    );
    assert_eq!(heap.live, 0);
}
