use super::{Answer, Ask, Budget, Heap, Value, Vm, null_mut, reserve, version};
use crate::dispatch::CAP;

fn budget(steps: u64) -> Budget {
    Budget {
        steps,
        collect: true,
    }
}

/// Call `f` of a module with one fact and one question, `ask.twice`.
fn call(vm: &mut Vm, n: f64, budget: &mut Budget) -> Result<Option<f64>, String> {
    let ask = Ask {
        handler: c"f",
        voice: 0,
        facts: &Answer::Record(vec![("n", Answer::Number(n))]),
        questions: &["twice", "people"],
        orders: &[],
    };
    let person =
        |id: &str, home| Answer::Record(vec![("id", Answer::Text(id.into())), ("home", home)]);
    vm.call(&ask, budget, &mut |row, args, _| match (row, args) {
        (0, [Value::Number(n)]) => Ok(Answer::Number(2. * n)),
        (1, []) => Ok(Answer::List(vec![
            person("a.1", Answer::Text("a".into())),
            person("b.1", Answer::Nil),
        ])),
        _ => Err("twice takes a number".into()),
    })
}

const TWICE: &str = "return { f = function(fact, ask)
    local people = ask.people()
    if #people ~= 2 or people[1].home ~= 'a' or people[2].home then return 0 end
    return ask.twice(fact.n) + 1
end }";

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
fn failing_each_allocation_is_an_error_and_releases_the_entire_heap() {
    let run = |heap: Heap| {
        let mut vm = Vm::load_with_heap(heap, TWICE)?;
        Ok::<_, String>((call(&mut vm, 4., &mut budget(1000))?, vm.requests()))
    };
    let (value, requests) = run(Heap::new(CAP)).unwrap();
    assert_eq!(value, Some(9.));
    assert_eq!(version(), Some("0.748"));
    for index in 1..=requests {
        let mut heap = Heap::new(CAP);
        heap.fail_at = Some(index);
        match run(heap) {
            Ok((value, _)) => assert_eq!(value, Some(9.), "allocation {index}"),
            Err(why) => assert_eq!(why, "VM memory", "allocation {index}"),
        }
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
        let charge = (*ud.cast::<Heap>()).live;
        reserve(ud, block, 32, 0);
        assert_eq!(charge, 32);
    }
    assert_eq!(heap.live, 0);
}

#[test]
fn a_failed_call_is_an_error_and_the_next_one_starts_afresh() {
    let fails = |body: &str| {
        let module = format!("local seen = 0 return {{ f = function(fact, ask) {body} end }}");
        let mut vm = Vm::load(CAP, &module).unwrap();
        let first = call(&mut vm, 1., &mut budget(20_000));
        assert_eq!(first, call(&mut vm, 1., &mut budget(20_000)), "{body}");
        first
    };
    // Nothing a script writes outlives the call.
    assert_eq!(fails("seen += 1 return seen"), Ok(Some(1.)));
    assert_eq!(fails("return 1, 2"), Ok(None));
    for body in [
        "while true do end",
        "while true do ask.twice(1) end",
        "local s = 'a' while true do s = s .. s end",
        "return ask.twice('a')",
        "global = 1",
        "fact.n = 2",
        "ask.twice = nil",
        "return math.min(1, 2)",
        "return fact.n < 'a'",
    ] {
        assert!(fails(body).is_err(), "{body}");
    }
    assert!(Vm::load(CAP, "return (").is_err());
}

#[test]
fn a_panic_of_the_engine_fails_the_call_and_not_the_process() {
    let mut vm = Vm::load(CAP, TWICE).unwrap();
    let ask = Ask {
        handler: c"f",
        voice: 0,
        facts: &Answer::Record(Vec::new()),
        questions: &["twice", "people"],
        orders: &[],
    };
    let broken = vm.call(&ask, &mut budget(1000), &mut |_, _, _| {
        panic!("a way of one point")
    });
    assert!(broken.unwrap_err().contains("a way of one point"));
    assert_eq!(call(&mut vm, 4., &mut budget(1000)), Ok(Some(9.)));
}
