use super::{Vm, version};
use crate::traffic::allocations::ALLOCATIONS;

fn call(vm: &mut Vm, three: [f64; 3], fuel: u32) -> Result<f64, &'static str> {
    let mut args = [0.; 8];
    args[..3].copy_from_slice(&three);
    vm.call(args, false, fuel)
}

const CAP: usize = 1 << 20;
const MIN: &str = "--!strict
return function(free: number, demand: number, capacity: number): number
    if free < demand then demand = free end
    if capacity < demand then return capacity end
    return demand
end";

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
fn bad_chunk_and_runtime_error_are_protected() {
    assert_eq!(Vm::load(CAP, "return (").err(), Some("load"));
    assert_eq!(Vm::load(CAP, "return os.clock()").err(), Some("VM call"));
    assert_eq!(Vm::load(CAP, "return 2").err(), Some("expected function"));
    assert_eq!(
        Vm::load(CAP, "return function() end, nil").err(),
        Some("expected function")
    );
}
