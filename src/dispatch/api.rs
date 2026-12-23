//! What a rules module is told, may ask and may order. Each is one row here.
//! The types that the strict checker holds a script to are written out from
//! these rows, so the two cannot differ.
use super::vm::Value;
use crate::{
    regions::Action,
    script::{Arrival, News, UnmetNeed},
    traffic::{Job, Schedule, Supply, Traffic},
};
use arrayvec::ArrayVec;
use std::ffi::CStr;
use std::fmt::Write;

/// The `version` a module states. Raise it when a script written for these
/// rows would no longer mean the same.
pub(super) const VERSION: u32 = 1;

/// A function that a module may declare.
pub(super) struct Handler {
    pub name: &'static CStr,
    /// The type of the table it is given.
    facts: &'static str,
    fields: &'static [(&'static str, &'static str)],
    signature: &'static str,
}

/// A function that a module may call.
pub(super) struct Host<F> {
    pub name: &'static str,
    signature: &'static str,
    pub run: F,
}

type Question = fn(&Traffic, &[Value<'_>]) -> Result<Value<'static>, String>;

/// Tries the order on a copy of the board: the orders of one event are all
/// known to be good before the first is taken. It gets the tick too, and
/// whether a building stands.
type Order = fn(&mut Supply, u64, &dyn Fn(&str) -> bool, &[Value<'_>]) -> Result<Action, String>;

pub(super) const LOAD: &CStr = c"load";

pub(super) const HANDLERS: &[Handler] = &[
    Handler {
        name: LOAD,
        facts: "Job",
        fields: Job::FIELDS,
        signature: "(job: Job) -> number",
    },
    Handler {
        name: c"arrival",
        facts: "Arrival",
        fields: Arrival::FIELDS,
        signature: "(event: Arrival, ask: Ask, order: Order) -> ()",
    },
    Handler {
        name: c"unmet_need",
        facts: "UnmetNeed",
        fields: UnmetNeed::FIELDS,
        signature: "(event: UnmetNeed, ask: Ask, order: Order) -> ()",
    },
];

pub(super) const QUESTIONS: &[Host<Question>] = &[Host {
    name: "stock",
    signature: "(site: string, good: string) -> number",
    run: |t, args| {
        let [Value::Text(site), Value::Text(good)] = *args else {
            return Err("stock takes a site and a good".into());
        };
        let units = t.supply.as_ref().and_then(|board| board.held(site, good));
        let units = units.ok_or_else(|| format!("nothing keeps {good} at {site}"))?;
        Ok(Value::Number(units.into()))
    },
}];

pub(super) const ORDERS: &[Host<Order>] = &[
    Host {
        name: "reorder",
        signature: "(request: number, units: number) -> ()",
        run: |board, _, _, args| {
            let [Value::Number(request), Value::Number(units)] = *args else {
                return Err("reorder takes a request and units".into());
            };
            let (request, units) = (whole(request)? as usize, whole(units)?);
            board.reorder(request, units)?;
            Ok(Action::Reorder { request, units })
        },
    },
    // No units end the need.
    Host {
        name: "set_need",
        signature: "(site: string, good: string, units: number, ticks: number) -> ()",
        run: |board, tick, stands, args| {
            let [
                Value::Text(site),
                Value::Text(good),
                Value::Number(units),
                Value::Number(ticks),
            ] = *args
            else {
                return Err("set_need takes a site, a good, units and ticks".into());
            };
            let (units, ticks) = (whole(units)?, whole(ticks)?);
            let schedule = (units != 0).then_some(Schedule { units, ticks });
            if schedule.is_some() {
                crate::roles::good(good)?;
            }
            board.set_need(tick, site, good, schedule, stands)?;
            Ok(Action::SetNeed {
                site: site.into(),
                good: good.into(),
                schedule,
            })
        },
    },
];

/// The handler for a kind of news, and what it is told.
pub(super) fn told(news: &News) -> (&'static CStr, Facts<'_>) {
    match news {
        News::Arrival(arrival) => (c"arrival", arrival.facts()),
        News::UnmetNeed(need) => (c"unmet_need", need.facts()),
    }
}

/// Luau has only floating-point numbers.
pub(super) fn whole(n: f64) -> Result<u32, String> {
    let whole = n as u32;
    if f64::from(whole) == n {
        Ok(whole)
    } else {
        Err(format!("{n} is not a whole number from 0"))
    }
}

/// The types of the API, for the checker.
pub(crate) fn definitions() -> String {
    fn table<'a>(out: &mut String, name: &str, fields: impl Iterator<Item = (&'a str, &'a str)>) {
        writeln!(out, "export type {name} = {{").unwrap();
        for (field, ty) in fields {
            writeln!(out, "  {field}: {ty},").unwrap();
        }
        out.push_str("}\n");
    }
    let mut out = String::new();
    let mut rules = "  version: number,\n".to_owned();
    for h in HANDLERS {
        table(&mut out, h.facts, h.fields.iter().copied());
        let name = h.name.to_str().unwrap();
        writeln!(rules, "  {name}: ({})?,", h.signature).unwrap();
    }
    table(
        &mut out,
        "Ask",
        QUESTIONS.iter().map(|h| (h.name, h.signature)),
    );
    table(
        &mut out,
        "Order",
        ORDERS.iter().map(|h| (h.name, h.signature)),
    );
    writeln!(out, "export type Rules = {{\n{rules}}}").unwrap();
    out
}

/// Names and values by turns.
pub(super) type Facts<'a> = ArrayVec<Value<'a>, 32>;

trait Fact {
    const TYPE: &'static str;
    fn value(&self) -> Value<'_>;
}

macro_rules! fact {
    ($($ty:ty: $name:literal, |$v:ident| $value:expr;)*) => {$(
        impl Fact for $ty {
            const TYPE: &'static str = $name;
            fn value(&self) -> Value<'_> {
                let $v = self;
                $value
            }
        }
    )*};
}
fact! {
    u16: "number", |n| Value::Number(f64::from(*n));
    u32: "number", |n| Value::Number(f64::from(*n));
    u64: "number", |n| Value::Number(*n as f64);
    usize: "number", |n| Value::Number(*n as f64);
    bool: "boolean", |on| Value::Flag(*on);
    &str: "string", |text| Value::Text(text);
    String: "string", |text| Value::Text(text);
    Option<usize>: "number?", |n| n.map_or(Value::Nil, |n| Value::Number(n as f64));
}

/// Name and type the fields of a record that a handler is given.
macro_rules! facts {
    ($record:ty { $($field:ident: $ty:ty),* $(,)? }) => {
        impl $record {
            const FIELDS: &'static [(&'static str, &'static str)] =
                &[$((stringify!($field), <$ty as Fact>::TYPE)),*];

            pub(super) fn facts(&self) -> Facts<'_> {
                let Self { $($field),* } = self;
                let mut facts = Facts::new();
                $(facts.push(Value::Text(stringify!($field)));
                facts.push(<$ty as Fact>::value($field));)*
                facts
            }
        }
    };
}
facts!(Job<'_> {
    crew: usize,
    capacity: u16,
    request: usize,
    from: &str,
    to: &str,
    good: &str,
    free: u32,
    unclaimed: u32,
    delivered: u32,
    last_eligible: bool,
});
facts!(Arrival {
    tick: u64,
    request: usize,
    site: String,
    good: String,
    units: u32,
});
facts!(UnmetNeed {
    tick: u64,
    site: String,
    good: String,
    units: u32,
    coming: u32,
    request: Option<usize>,
});
