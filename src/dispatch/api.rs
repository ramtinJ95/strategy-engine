//! What a rules module is told, may ask and may order. Each is one row here.
//! The types that the strict checker holds a script to are written out from
//! these rows, so the two cannot differ.
use super::vm::{Answer, Value};
use crate::{
    people::At,
    regions::{Action, Doing, Valley},
    script::{Arrival, News, Tick, UnmetNeed},
    traffic::{Job, Schedule, walk::Place},
};
use arrayvec::ArrayVec;
use std::ffi::CStr;
use std::fmt::Write;

/// The `version` a module states. Raise it when a script written for these
/// rows would no longer mean the same.
pub(super) const VERSION: u32 = 1;

/// What the host functions cost in Luau instructions, out of the budget of a
/// tick. Placeholders. One looks through a delivery or the register, and one
/// also searches the land for a way. The clock stands for that, and longest
/// where there is no way, so only five fit in a tick. An answer costs one more
/// for each value in it.
mod price {
    pub const LOOK: u64 = 64;
    pub const WAY: u64 = 6_144;
}

/// Take what a host function costs out of the steps that are left.
pub(super) fn charge(left: &mut u64, steps: u64) -> Result<(), String> {
    *left = left.checked_sub(steps).ok_or(if steps == price::WAY {
        "too many ways in one tick: five searches fit, and send and back to work take one each"
    } else {
        "too many questions and orders in one tick"
    })?;
    Ok(())
}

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
    /// What a call with these arguments costs.
    pub steps: fn(&[Value<'_>]) -> u64,
    pub run: F,
}

/// Reads the valley and changes nothing.
type Question = fn(&Valley<'_>, &[Value<'_>]) -> Result<Answer, String>;

/// The player's command that these arguments give. Whether the engine takes
/// it is not decided here: `Valley::take` tries it like the player's.
type Order = fn(&[Value<'_>]) -> Result<Action, String>;

pub(super) const LOAD: &CStr = c"load";
pub(super) const TICK: &CStr = c"tick";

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
    // Every so many ticks of the delivery as the module's `every` says.
    Handler {
        name: TICK,
        facts: "Tick",
        fields: Tick::FIELDS,
        signature: "(event: Tick, ask: Ask, order: Order) -> ()",
    },
];

/// The tables that questions answer with.
const ANSWERS: &[(&str, &[(&str, &str)])] = &[
    ("Person", Person::FIELDS),
    ("Whereabouts", Whereabouts::FIELDS),
    ("Way", Way::FIELDS),
];

/// Someone who lives or works here, or is out on the ground.
struct Person {
    id: String,
    /// What they are, by its name in the kit.
    kind: String,
    home: Option<String>,
    work: Option<String>,
    /// The good they make there, unless they carry.
    makes: Option<String>,
    /// The harm done to them, and how much of it their kind takes.
    harm: u32,
    takes: u32,
    /// They took all of it, and follow no order.
    fallen: bool,
}

/// Where someone is and what they are about.
struct Whereabouts {
    /// The building they are in. None out of doors.
    site: Option<String>,
    /// Where they are, or the middle of that building.
    x: f64,
    z: f64,
    doing: Doing,
    /// Taken off the job, and not put back since.
    off: bool,
    /// The building they were sent to.
    to: Option<String>,
    /// They follow no order, whatever else is said of them.
    fallen: bool,
}

/// How far it is to a place, or why nobody can go there now.
struct Way {
    metres: Option<f64>,
    refusal: Option<String>,
}

pub(super) const QUESTIONS: &[Host<Question>] = &[
    Host {
        name: "stock",
        signature: "(site: string, good: string) -> number",
        steps: |_| price::LOOK,
        run: |valley, args| {
            let [Value::Text(site), Value::Text(good)] = *args else {
                return Err("stock takes a site and a good".into());
            };
            let board = valley.traffic.supply.as_ref();
            let units = board.and_then(|board| board.held(site, good));
            let units = units.ok_or_else(|| format!("nothing keeps {good} at {site}"))?;
            Ok(Answer::Number(units.into()))
        },
    },
    // By id, so a script that takes the first of equals always takes the same.
    Host {
        name: "people",
        signature: "() -> {Person}",
        steps: |_| price::LOOK,
        run: |valley, args| {
            let [] = *args else {
                return Err("people takes nothing".into());
            };
            let people = valley.people.iter().map(|(id, p)| {
                let person = Person {
                    id: id.to_string(),
                    kind: p.kind.to_string(),
                    home: p.home.clone(),
                    work: p.work.as_ref().map(|job| job.site.clone()),
                    makes: p.work.as_ref().and_then(|job| job.makes.clone()),
                    harm: p.condition().harm(),
                    takes: p.condition().of,
                    fallen: p.fallen(),
                };
                answer(person.facts())
            });
            Ok(Answer::List(people.collect()))
        },
    },
    Host {
        name: "person",
        signature: "(id: string) -> Whereabouts",
        steps: |_| price::LOOK,
        run: |valley, args| {
            let [Value::Text(id)] = *args else {
                return Err("person takes the id of a person".into());
            };
            let found = valley.whereabouts(&id.parse()?)?;
            let whereabouts = Whereabouts {
                site: match found.at {
                    At::Site(site) => Some(site),
                    At::Ground(_) => None,
                },
                x: found.point.x,
                z: found.point.y,
                doing: found.doing,
                off: found.off,
                to: found.to,
                fallen: found.fallen,
            };
            Ok(answer(whereabouts.facts()))
        },
    },
    // From a person, from where they are now, or from the door of a building.
    Host {
        name: "way",
        signature: "((from: string, site: string) -> Way) & ((from: string, x: number, z: number) -> Way)",
        steps: |_| price::WAY,
        run: |valley, args| {
            let Some((Value::Text(from), Some(to))) =
                args.split_first().map(|(from, to)| (*from, place(to)))
            else {
                return Err("way takes a person or a site, and a site or x and z".into());
            };
            let (metres, refusal) = match valley.way(from, &to)? {
                Ok(metres) => (Some(metres), None),
                Err(why) => (None, Some(why)),
            };
            Ok(answer(Way { metres, refusal }.facts()))
        },
    },
];

pub(super) const ORDERS: &[Host<Order>] = &[
    Host {
        name: "reorder",
        signature: "(request: number, units: number) -> ()",
        steps: |_| price::LOOK,
        run: |args| {
            let [Value::Number(request), Value::Number(units)] = *args else {
                return Err("reorder takes a request and units".into());
            };
            Ok(Action::Reorder {
                request: whole(request)? as usize,
                units: whole(units)?,
            })
        },
    },
    // No units end the need.
    Host {
        name: "set_need",
        signature: "(site: string, good: string, units: number, ticks: number) -> ()",
        steps: |_| price::LOOK,
        run: |args| {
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
            if units != 0 {
                crate::roles::good(good)?;
            }
            Ok(Action::SetNeed {
                site: site.into(),
                good: good.into(),
                schedule: (units != 0).then_some(Schedule { units, ticks }),
            })
        },
    },
    // Whoever is put back to work from a walk looks for the way home. Whoever
    // is taken off stays about where they are.
    Host {
        name: "duty",
        signature: "(person: string, on: boolean) -> ()",
        steps: |args| match args {
            [_, Value::Flag(false)] => price::LOOK,
            _ => price::WAY,
        },
        run: |args| {
            let [Value::Text(person), Value::Flag(on)] = *args else {
                return Err("duty takes a person, and true for back to work".into());
            };
            Ok(Action::Duty {
                resident: person.parse()?,
                on,
            })
        },
    },
    Host {
        name: "send",
        signature: "((person: string, site: string) -> ()) & ((person: string, x: number, z: number) -> ())",
        steps: |_| price::WAY,
        run: |args| {
            let Some((Value::Text(person), Some(to))) =
                args.split_first().map(|(person, to)| (*person, place(to)))
            else {
                return Err("send takes a person, and a site or x and z".into());
            };
            Ok(Action::Send {
                resident: person.parse()?,
                to,
            })
        },
    },
];

/// A place is a building, or two numbers for a point of the ground.
fn place(args: &[Value<'_>]) -> Option<Place> {
    match *args {
        [Value::Text(site)] => Some(Place::Site(site.into())),
        [Value::Number(x), Value::Number(z)] => Some(Place::Ground([x, z])),
        _ => None,
    }
}

/// The handler for a kind of news, and what it is told.
pub(super) fn told(news: &News) -> (&'static CStr, Facts<'_>) {
    match news {
        News::Arrival(arrival) => (c"arrival", arrival.facts()),
        News::UnmetNeed(need) => (c"unmet_need", need.facts()),
        News::Tick(tick) => (TICK, tick.facts()),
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
    let mut rules = "  version: number,\n  every: number?,\n".to_owned();
    for (name, fields) in ANSWERS {
        table(&mut out, name, fields.iter().copied());
    }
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

/// A table for a script.
fn answer(facts: Facts<'_>) -> Answer {
    let one = |value: &Value<'_>| match *value {
        Value::Number(n) => Answer::Number(n),
        Value::Flag(on) => Answer::Flag(on),
        Value::Text(text) => Answer::Text(text.into()),
        _ => Answer::Nil,
    };
    let fields = facts.chunks(2).map(|field| match field {
        [Value::Text(name), value] => ((*name).to_owned(), one(value)),
        _ => unreachable!("a name and its value"),
    });
    Answer::Record(fields.collect())
}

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
    f64: "number", |n| Value::Number(*n);
    Option<usize>: "number?", |n| n.map_or(Value::Nil, |n| Value::Number(n as f64));
    Option<f64>: "number?", |n| n.map_or(Value::Nil, Value::Number);
    Option<String>: "string?", |text| text.as_deref().map_or(Value::Nil, Value::Text);
    Doing: "\"home\" | \"idle\" | \"working\" | \"carrying\" | \"walking\" | \"waiting\" | \"stopped\"",
        |doing| Value::Text(match doing {
            Doing::Home => "home",
            Doing::Idle => "idle",
            Doing::Working => "working",
            Doing::Carrying => "carrying",
            Doing::Walking => "walking",
            Doing::Waiting => "waiting",
            Doing::Stopped => "stopped",
        });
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
facts!(Tick {
    tick: u64,
    minute: u16,
});
facts!(Person {
    id: String,
    kind: String,
    home: Option<String>,
    work: Option<String>,
    makes: Option<String>,
    harm: u32,
    takes: u32,
    fallen: bool,
});
facts!(Whereabouts {
    site: Option<String>,
    x: f64,
    z: f64,
    doing: Doing,
    off: bool,
    to: Option<String>,
    fallen: bool,
});
facts!(Way {
    metres: Option<f64>,
    refusal: Option<String>,
});
