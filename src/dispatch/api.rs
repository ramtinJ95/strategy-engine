//! What a rules module is told, may ask and may order. Each is one row here.
//! The types that the strict checker holds a script to are written out from
//! these rows, so the two cannot differ.
use super::vm::{Answer, Value};
use crate::{
    ClosureAction,
    harm::{Outcome, Target},
    people::{At, PersonId},
    regions::{Broke, Stands},
    script::{
        Aim, Arrival, Ask, Known, News, Report, ScriptOrder, Struck, Tick, UnmetNeed,
        Whereabouts as Where,
    },
    sight::Look,
    sightings::Sighting,
    traffic::{
        Doing, Job, Schedule, Serves, build,
        group::{GroupOrder, Refused},
        still::{Still, Why},
        walk::Place,
    },
};
use glam::DVec2;
use std::ffi::CStr;
use std::fmt::Write;
use std::sync::LazyLock;

/// The `version` a module states. Raise it when a script written for these
/// rows would no longer mean the same.
pub(super) const VERSION: u32 = 2;

/// What the host functions cost in Luau instructions, out of the budget of a
/// tick. Placeholders. One looks through a delivery or the register, and one
/// also searches the land for a way. The clock stands for that, and longest
/// where there is no way, so only five fit in a tick. Someone's sight reads
/// the ground around them once for each layout, and is quick from then on. An
/// answer costs one more for each value in it.
mod price {
    pub const LOOK: u64 = 64;
    pub const SIGHT: u64 = 1_024;
    /// Of each square metre of ground that a view looks over.
    pub const CELL: u64 = 4;
    pub const WAY: u64 = 6_144;
    /// Of each one more in a group, beside the first: twenty fit in a tick.
    pub const NEXT: u64 = 1_024;
    /// Work looks for a road to bring the goods by, a place to stand and
    /// somebody to do it: two orders fit in a tick.
    pub const WORK: u64 = 2 * WAY;
}

/// What an order costs that is none, or not theirs to give, whatever it is.
pub(super) const REFUSED: u64 = price::LOOK;

/// Said of an order for work that no longer fits in a tick. It is left out,
/// and the script goes on: each piece of work stands by itself, so the others
/// are ordered, and this one can be on a later tick.
pub(super) const WORK_LATER: &str =
    "two orders for work fit in a tick, and the rest can follow on a later one";

/// The orders for work.
const WORKS: [&str; 4] = ["repair", "building", "wall", "fit_opening"];

/// Whether an order is one for work that this many steps are too few for.
pub(super) fn work_later(order: &Host<Order>, steps: u64, left: u64) -> bool {
    WORKS.contains(&order.name) && steps > left
}

/// Take what a host function costs out of the steps that are left.
pub(super) fn charge(left: &mut u64, steps: u64) -> Result<(), String> {
    *left = left.checked_sub(steps).ok_or(if steps >= price::WAY {
        "too many ways in one tick: five searches fit. Send, strike, back to work, a job, a good for a site, a call-off, a gate and a road take one each, a job instead of somebody two, and a group one and 1,024 steps more for each further person, so 26 at most"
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
    /// Whether a voice for people of other kinds than the valley's may have it
    /// too. The rest is told to the valley.
    pub anyone: bool,
}

/// A function that a module may call.
pub(super) struct Host<F> {
    pub name: &'static str,
    signature: &'static str,
    /// What a call with these arguments costs.
    pub steps: fn(&[Value<'_>]) -> u64,
    pub run: F,
}

/// Reads the valley as a voice knows it, and changes nothing.
type Question = fn(&dyn Ask, &[Value<'_>]) -> Result<Answer, String>;

/// The player's command that these arguments give. Whether the engine takes
/// it is not decided here: `Host::take` tries it like the player's.
type Order = fn(&[Value<'_>]) -> Result<ScriptOrder, String>;

pub(super) const LOAD: &CStr = c"load";
pub(super) const TICK: &CStr = c"tick";
/// The order that answers with those who cannot follow it.
pub(super) const GROUP: &str = "group";

pub(super) const HANDLERS: &[Handler] = &[
    Handler {
        name: LOAD,
        facts: "Job",
        fields: Job::FIELDS,
        signature: "(job: Job) -> number",
        anyone: false,
    },
    Handler {
        name: c"arrival",
        facts: "Arrival",
        fields: Arrival::FIELDS,
        signature: "(event: Arrival, ask: Ask, order: Order) -> ()",
        anyone: false,
    },
    Handler {
        name: c"unmet_need",
        facts: "UnmetNeed",
        fields: UnmetNeed::FIELDS,
        signature: "(event: UnmetNeed, ask: Ask, order: Order) -> ()",
        anyone: false,
    },
    // Once for each person who tells of anyone seen later than was known.
    Handler {
        name: c"sighting",
        facts: "Report",
        fields: Report::FIELDS,
        signature: "(event: Report, ask: Ask, order: Order) -> ()",
        anyone: false,
    },
    // Once for each blow, in the order they landed, after all of that tick
    // have. A blow whose target an earlier one took does not land.
    Handler {
        name: c"strike",
        facts: "Strike",
        fields: Strike::FIELDS,
        signature: "(event: Strike, ask: Ask, order: Order) -> ()",
        anyone: true,
    },
    // Every so many ticks of the delivery as the module's `every` says.
    Handler {
        name: TICK,
        facts: "Tick",
        fields: Tick::FIELDS,
        signature: "(event: Tick, ask: Ask, order: Order) -> ()",
        anyone: true,
    },
];

/// The tables that questions answer with.
const ANSWERS: &[(&str, &[(&str, &str)])] = &[
    ("Person", Person::FIELDS),
    ("Whereabouts", Whereabouts::FIELDS),
    ("Place", Post::FIELDS),
    ("Way", Way::FIELDS),
    ("Sighting", Told::FIELDS),
    ("Ground", Ground::FIELDS),
    ("Look", Point::FIELDS),
    ("Part", Part::FIELDS),
    ("Piece", Piece::FIELDS),
    ("Striking", Striking::FIELDS),
    ("Cannot", Cannot::FIELDS),
    ("Broken", Broken::FIELDS),
    ("Work", Work::FIELDS),
    ("Fell", FellThen::FIELDS),
    ("Broke", BrokeThen::FIELDS),
    ("Still", StillNow::FIELDS),
    ("Losses", Lost::FIELDS),
    ("Shut", Shut::FIELDS),
    ("Passage", Passage::FIELDS),
];

/// Someone who lives or works here, or is out on the ground. Of somebody a
/// voice was only told of it knows the id and the kind.
struct Person {
    id: String,
    /// What they are, by its name in the kit.
    kind: String,
    home: Option<String>,
    work: Option<String>,
    /// The good they make there, unless they carry.
    makes: Option<String>,
    /// The harm done to them, and how much of it their kind takes.
    harm: Option<u32>,
    takes: u32,
    /// They took all of it, and follow no order.
    fallen: Option<bool>,
    /// Whether their kind makes and builds things, and carries loads.
    can_work: bool,
    can_carry: bool,
}

/// One place at a job.
struct Post {
    site: String,
    /// The good that is made there. None for a carrier's.
    makes: Option<String>,
    /// It wants a hand: nobody has it or comes to it, or whoever had it fell.
    /// Without a name below that alone does not say so.
    free: bool,
    who: Option<String>,
    /// Who comes to it once they are home from a trip.
    comes: Option<String>,
    /// Whoever has it is off the job, and can lose it to somebody else.
    yields: bool,
}

/// Where someone is and what they are about. With an age, only where they were
/// when they were last seen, and the rest is not known.
struct Whereabouts {
    /// The building they are in. None out of doors.
    site: Option<String>,
    /// Where they are, or the middle of that building.
    x: f64,
    z: f64,
    /// Whole civil minutes since they were seen there, and since that very
    /// place was seen with nobody there. None of whoever is there now.
    age: Option<u64>,
    gone: Option<u64>,
    doing: Option<Doing>,
    /// Taken off the job, and not put back since.
    off: Option<bool>,
    /// The building they were sent to.
    to: Option<String>,
    /// They follow no order, whatever else is said of them.
    fallen: Option<bool>,
    /// Who last told them what to do in this delivery, as their card has it:
    /// `player`, or a script by its name. One script runs at a time, so that
    /// is the one that asks or one that it took over from.
    told_by: Option<String>,
    /// The valley's time when that was. None in a save from before it was kept.
    told_at: Option<f64>,
    /// The number of the group they are called to now, if any.
    group: Option<u32>,
    /// They have an order to strike: one person, whoever of some kinds they
    /// see, or a part of a site.
    strikes: Option<bool>,
    /// What they strike at now: somebody, or a part of a site. None while
    /// whoever strikes at sight sees nobody to go for.
    striking: Option<Striking>,
}

/// What somebody strikes at: a part of a site, or with neither, somebody.
struct Striking {
    site: Option<String>,
    part: Option<String>,
    /// They find no place in reach of it now, for others or for want of a way.
    waits: bool,
}

/// How far it is to a place, or why nobody can go there now.
struct Way {
    metres: Option<f64>,
    refusal: Option<String>,
}

/// Someone who was seen, as the valley was told.
struct Told {
    who: String,
    kind: String,
    /// Where they were then. They may be anywhere by now.
    x: f64,
    z: f64,
    /// None once whoever told it was taken out of the valley.
    by: Option<String>,
    /// The valley's time when they were seen, and when it was told.
    seen: f64,
    told: Option<f64>,
    /// Whole civil minutes since they were seen, and since that very place
    /// was seen with nobody there.
    age: u64,
    gone: Option<u64>,
}

/// What the valley was told of the ground around a point. Nothing is known of
/// squares that nobody told of, and none is ever called safe.
struct Ground {
    squares: usize,
    told: usize,
    /// Whole civil minutes since any of it was last seen, and since all was.
    newest: Option<u64>,
    oldest: Option<u64>,
    people: Vec<Sighting>,
}

/// How a person who stood at a point would look from there now.
struct Point {
    look: Look,
    /// What stands in the way, as the player's question names it.
    behind: Option<String>,
    metres: f64,
}

/// A blow that landed: on a person, or on a part of a site.
struct Strike {
    tick: u64,
    minute: u16,
    time: f64,
    /// None if nobody told of whoever it was, and the same of whom it hit.
    by: Option<String>,
    person: Option<String>,
    site: Option<String>,
    part: Option<String>,
    /// What the blow did, and what it left of how much they take. None of a
    /// person who is not the voice's own: whoever struck them only sees the
    /// outcome.
    harm: Option<u32>,
    left: Option<u32>,
    takes: Option<u32>,
    outcome: Outcome,
}

/// A part that stands: how much harm it takes until it breaks, and how much
/// it does when whole.
struct Part {
    left: u32,
    takes: u32,
}

/// A part that stands, and the parts it rests on: none if it stands on the
/// ground by itself.
struct Piece {
    part: String,
    on: Vec<String>,
    left: u32,
    takes: u32,
}

/// A part that can go up again.
struct Broken {
    site: String,
    part: String,
    /// The work that is ordered for it already.
    order: Option<String>,
}

/// An order for work, also one that is over.
struct Work {
    id: String,
    kind: WorkKind,
    /// The site it is about: the one repaired, the wall that a gate goes in,
    /// or the new one.
    site: String,
    part: Option<String>,
    phase: Phase,
    /// How many units it takes, and how many of them came.
    takes: u32,
    came: u32,
    worker: Option<String>,
    /// The tick it was ordered on, and the one it stood or was called off.
    ordered: u64,
    over: Option<u64>,
    /// `player`, or a script by its name.
    told_by: Option<String>,
}

/// What was lost since a moment, as the player's command shows it.
struct Lost {
    /// The valley's time up to which nothing is known any more. None if that
    /// was all before.
    forgotten: Option<f64>,
    fallen: Vec<FellThen>,
    broken: Vec<Broke>,
    still: Vec<Still>,
}

/// Somebody who fell. They keep the name of their work and home. Like a blow it
/// names only the voice's own people.
struct FellThen {
    time: f64,
    who: Option<String>,
    kind: String,
    work: Option<String>,
    makes: Option<String>,
    home: Option<String>,
}

/// A part that broke, and whether it stands by now or its site is gone. The
/// order is the open one that puts it up again.
struct BrokeThen {
    time: f64,
    site: String,
    part: String,
    now: Stands,
    order: Option<String>,
}

/// Work that is asked for and does not go on now: of a maker, or with no
/// `makes` a load that no carrier takes.
struct StillNow {
    site: String,
    makes: Option<String>,
    why: Why,
    good: Option<String>,
    who: Vec<PersonId>,
}

/// These two are named as the player's commands have them.
struct WorkKind(&'static str);
struct Phase(&'static str);

/// A gate that is shut or a road that is closed.
struct Shut {
    id: String,
    /// Who last shut it. None where the plan has it so.
    told_by: Option<String>,
}

/// A gate or a road, shut or open.
struct Passage {
    open: bool,
    /// Who last shut or opened it: `player`, or a script by its name. What an
    /// Undo took back does not count.
    told_by: Option<String>,
    /// The valley's time when it last changed, also by an Undo.
    since: Option<f64>,
}

/// Somebody who cannot follow a group order.
struct Cannot {
    person: String,
    why: String,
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
            valley.of_the_valley("what is in store")?;
            let board = valley.traffic().supply.as_ref();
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
            let people = valley.everyone().into_iter().map(|(id, known)| {
                let id = named(id);
                let person = match known {
                    Known::Own(p) => Person {
                        id,
                        kind: p.kind.to_string(),
                        home: p.home.clone(),
                        work: p.work.as_ref().map(|job| job.site.clone()),
                        makes: p.work.as_ref().and_then(|job| job.makes.clone()),
                        harm: Some(p.condition().harm()),
                        takes: p.condition().of,
                        fallen: Some(p.fallen()),
                        can_work: p.kind.works(),
                        can_carry: p.kind.carries(),
                    },
                    Known::Told(kind, _) => Person {
                        id,
                        kind: kind.to_string(),
                        home: None,
                        work: None,
                        makes: None,
                        harm: None,
                        takes: kind.takes().get(),
                        fallen: None,
                        can_work: kind.works(),
                        can_carry: kind.carries(),
                    },
                };
                person.facts()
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
            let whereabouts = match valley.whereabouts(&id.parse()?)? {
                Where::Now(found) => Whereabouts {
                    told_by: found.told.told_by,
                    told_at: found.told.since,
                    group: found.group.map(u32::from),
                    strikes: Some(found.strikes),
                    striking: found.striking.map(|aim| match aim {
                        Aim::Person => Striking {
                            site: None,
                            part: None,
                            waits: false,
                        },
                        Aim::Part { site, part, waits } => Striking {
                            site: Some(site),
                            part: Some(part),
                            waits,
                        },
                    }),
                    site: match found.at {
                        At::Site(site) => Some(site),
                        At::Ground(_) => None,
                    },
                    x: found.point.x,
                    z: found.point.y,
                    age: None,
                    gone: None,
                    doing: Some(found.doing),
                    off: Some(found.off),
                    to: found.to,
                    fallen: Some(found.fallen),
                },
                Where::Told {
                    at: [x, z],
                    age,
                    gone,
                } => Whereabouts {
                    site: None,
                    x,
                    z,
                    age: Some(age),
                    gone,
                    doing: None,
                    off: None,
                    to: None,
                    fallen: None,
                    told_by: None,
                    told_at: None,
                    group: None,
                    strikes: None,
                    striking: None,
                },
            };
            Ok(whereabouts.facts())
        },
    },
    // Every place at a job in this delivery, always in the same order. Nobody
    // else knows of one that never had anybody, and `people` has a fallen
    // person at their work also when somebody else has it.
    Host {
        name: "places",
        signature: "() -> {Place}",
        steps: |_| price::LOOK,
        run: |valley, args| {
            let [] = *args else {
                return Err("places takes nothing".into());
            };
            let places = valley.places()?.into_iter().map(|o| Post {
                site: o.job.site,
                makes: o.job.makes,
                free: o.free,
                who: o.holder.as_ref().map(named),
                comes: o.comer.as_ref().map(named),
                yields: o.yields && o.holder.is_some(),
            });
            Ok(Answer::List(places.map(|p| p.facts()).collect()))
        },
    },
    // From a person, from where they are now or were last seen, or from the door
    // of a building.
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
            Ok(Way { metres, refusal }.facts())
        },
    },
    // Newest first, as the player's map has them.
    Host {
        name: "sightings",
        signature: "() -> {Sighting}",
        steps: |_| price::LOOK,
        run: |valley, args| {
            let [] = *args else {
                return Err("sightings takes nothing".into());
            };
            Ok(valley.sightings()?.value())
        },
    },
    // Without metres, of the one square that the point is in.
    Host {
        name: "ground",
        signature: "(x: number, z: number, metres: number?) -> Ground",
        steps: |_| price::LOOK,
        run: |valley, args| {
            let (x, z, metres) = match *args {
                [Value::Number(x), Value::Number(z)]
                | [Value::Number(x), Value::Number(z), Value::Nil] => (x, z, 0.),
                [Value::Number(x), Value::Number(z), Value::Number(metres)] => (x, z, metres),
                _ => return Err("ground takes x and z, and how many metres around".into()),
            };
            let around = valley.around(DVec2::new(x, z), metres)?;
            Ok(Ground {
                squares: around.squares,
                told: around.told,
                newest: around.newest,
                oldest: around.oldest,
                people: around.people,
            }
            .facts())
        },
    },
    // How one point looks now to a person or from a tower. Whom they see there
    // is told when they come home, as a sighting.
    Host {
        name: "sight",
        signature: "(viewer: string, x: number, z: number) -> Look",
        steps: |_| price::SIGHT,
        run: |valley, args| {
            let [Value::Text(viewer), Value::Number(x), Value::Number(z)] = *args else {
                return Err("sight takes a person or a tower, and x and z".into());
            };
            let (look, behind, metres) = match valley.sight(viewer, DVec2::new(x, z))? {
                Some(p) => (p.look, p.behind.map(|b| b.id), p.distance),
                None => (Look::Unknown, None, 0.),
            };
            Ok(Point {
                look,
                behind,
                metres,
            }
            .facts())
        },
    },
    // What stands in a person's view within so many metres, as `sight` names
    // what is behind: what hides the most of that ground first.
    Host {
        name: "seen",
        signature: "(viewer: string, metres: number) -> {string}",
        steps: |args| match args {
            [_, Value::Number(metres)] => {
                let side = (2. * metres.clamp(0., crate::sight::tune::REACH)).ceil() as u64;
                price::SIGHT + price::CELL * side * side
            }
            _ => price::SIGHT,
        },
        run: |valley, args| {
            let [Value::Text(viewer), Value::Number(metres)] = *args else {
                return Err("seen takes a person and metres".into());
            };
            Ok(texts(valley.seen(viewer, metres)?))
        },
    },
    // Nil once it is down, or its site is gone. One that can take no more has
    // nothing left, and comes down when nobody is under it.
    Host {
        name: "part",
        signature: "(site: string, part: string) -> Part?",
        steps: |_| price::LOOK,
        run: |valley, args| {
            let [Value::Text(site), Value::Text(part)] = *args else {
                return Err("part takes a site and the name of a part".into());
            };
            Ok(match valley.part(site, part)? {
                Some(now) => Part {
                    left: now.left,
                    takes: now.of,
                }
                .facts(),
                None => Answer::Nil,
            })
        },
    },
    // What a site is made of as it stands now, in the order its kit names
    // them. Empty once it is gone.
    Host {
        name: "parts",
        signature: "(site: string) -> {Piece}",
        steps: |_| price::LOOK,
        run: |valley, args| {
            let [Value::Text(site)] = *args else {
                return Err("parts takes a site".into());
            };
            let parts = valley.parts(site)?.into_iter().map(|p| Piece {
                part: p.part,
                on: p.on,
                left: p.now.left,
                takes: p.now.of,
            });
            Ok(Answer::List(parts.map(|p| p.facts()).collect()))
        },
    },
    // Whether a building with a door stands at a site: not a piece of wall, a
    // prop or the ground.
    Host {
        name: "building",
        signature: "(site: string) -> boolean",
        steps: |_| price::LOOK,
        run: |valley, args| {
            let [Value::Text(site)] = *args else {
                return Err("building takes a site".into());
            };
            Ok(Answer::Flag(valley.building(site)))
        },
    },
    // By site and part, so a script that takes the first always takes the
    // same.
    Host {
        name: "broken",
        signature: "() -> {Broken}",
        steps: |_| price::LOOK,
        run: |valley, args| {
            let [] = *args else {
                return Err("broken takes nothing".into());
            };
            let broken = valley.broken().into_iter().map(|b| Broken {
                site: b.site,
                part: b.part,
                order: b.order,
            });
            Ok(Answer::List(broken.map(|b| b.facts()).collect()))
        },
    },
    // The oldest first.
    Host {
        name: "works",
        signature: "() -> {Work}",
        steps: |_| price::LOOK,
        run: |valley, args| {
            let [] = *args else {
                return Err("works takes nothing".into());
            };
            let board = valley.traffic().supply.as_ref();
            let works = valley.works().into_iter().map(|(b, worker, by)| {
                let (kind, part) = match &b.work {
                    build::Job::Repair { part, .. } => ("repair", Some(part.clone())),
                    build::Job::Wall { .. } => ("wall", None),
                    build::Job::FitOpening { .. } => ("fit_opening", None),
                    build::Job::Building { .. } => ("building", None),
                };
                let work = Work {
                    id: b.id.clone(),
                    kind: WorkKind(kind),
                    site: b.on_site().into(),
                    part,
                    phase: Phase(b.phase.name()),
                    takes: b.takes.goods.iter().map(|a| a.units).sum(),
                    came: board.map_or(0, |board| board.came_for(b)),
                    worker: worker.map(named),
                    ordered: b.ordered,
                    over: match b.phase {
                        build::Phase::Stands { tick } | build::Phase::Cancelled { tick } => {
                            Some(tick)
                        }
                        _ => None,
                    },
                    told_by: by.cloned(),
                };
                work.facts()
            });
            Ok(Answer::List(works.collect()))
        },
    },
    // Since that time of the valley, as `event.time` has it. A time before the
    // valley began asks for all of it.
    Host {
        name: "losses",
        signature: "(since: number) -> Losses",
        steps: |_| price::LOOK,
        run: |valley, args| {
            let [Value::Number(since)] = *args else {
                return Err("losses takes the time since when".into());
            };
            let lost = valley.losses(since)?;
            let fallen = lost.fallen.into_iter().map(|f| FellThen {
                time: f.at.minutes(),
                who: valley.own(&f.person).then(|| named(&f.person)),
                kind: f.kind.to_string(),
                work: f.work,
                makes: f.makes,
                home: f.home,
            });
            Ok(Lost {
                forgotten: lost.forgotten.map(|at| at.minutes()),
                fallen: fallen.collect(),
                broken: lost.broken,
                still: lost.still,
            }
            .facts())
        },
    },
    Host {
        name: "shut",
        signature: "() -> {Shut}",
        steps: |_| price::LOOK,
        run: |valley, args| {
            let [] = *args else {
                return Err("shut takes nothing".into());
            };
            let shut = valley.shut().into_iter().map(|(id, by)| Shut {
                id: id.clone(),
                told_by: by,
            });
            Ok(Answer::List(shut.map(|s| s.facts()).collect()))
        },
    },
    // One that is open says who opened it and when, so a script can tell that
    // from an order of its own that was refused.
    Host {
        name: "passage",
        signature: "(gate_or_road: string) -> Passage?",
        steps: |_| price::LOOK,
        run: |valley, args| {
            let [Value::Text(id)] = *args else {
                return Err("passage takes a gate or a road".into());
            };
            let passage = valley.passage(id).map(|(open, turned)| Passage {
                open,
                told_by: turned.told_by,
                since: turned.since,
            });
            Ok(passage.map_or(Answer::Nil, |p| p.facts()))
        },
    },
    // By name. Of one of its own people, or of a building of the valley.
    Host {
        name: "marks",
        signature: "(person_or_site: string) -> {string}",
        steps: |_| price::LOOK,
        run: |valley, args| {
            let [Value::Text(id)] = *args else {
                return Err("marks takes a person or a site".into());
            };
            Ok(texts(valley.marks(id)?))
        },
    },
    // Its own people who carry it by id, then for the valley the buildings.
    Host {
        name: "marked",
        signature: "(mark: string) -> {string}",
        steps: |_| price::LOOK,
        run: |valley, args| {
            let [Value::Text(mark)] = *args else {
                return Err("marked takes the name of a mark".into());
            };
            Ok(texts(valley.marked(mark)?))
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
            Ok(ScriptOrder::Reorder {
                request: whole(request)? as usize,
                units: whole(units)?,
            })
        },
    },
    // For a site that no request need bring it to yet. It looks for a road
    // from the nearest place that has the good or makes it.
    Host {
        name: "good",
        signature: "(site: string, good: string, units: number) -> ()",
        steps: |_| price::WAY,
        run: |args| {
            let [Value::Text(site), Value::Text(good), Value::Number(units)] = *args else {
                return Err("good takes a site, a good and units".into());
            };
            Ok(ScriptOrder::OrderGood {
                site: site.into(),
                good: good.into(),
                units: whole(units)?,
            })
        },
    },
    // For each who lives there if it is a house. No units end the need.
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
            Ok(ScriptOrder::SetNeed {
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
            Ok(ScriptOrder::Duty {
                resident: person.parse()?,
                on,
            })
        },
    },
    // A place that makes a good or, without one, a carrier's. It has to be
    // free, or of somebody off the job who is named and loses it: then both
    // look for a way.
    Host {
        name: "employ",
        signature: "(person: string, site: string, makes: string?, instead_of: string?) -> ()",
        steps: |args| match args {
            [_, _, _, Value::Text(_)] => 2 * price::WAY,
            _ => price::WAY,
        },
        run: |args| {
            let ([Value::Text(person), Value::Text(site)], rest) = args.split_at(args.len().min(2))
            else {
                return Err("employ takes a person and a site".into());
            };
            let (makes, instead_of) = match *rest {
                [] => (None, None),
                [makes] => (text(makes)?, None),
                [makes, old] => (text(makes)?, text(old)?),
                _ => return Err("employ takes a good, and who loses the place".into()),
            };
            Ok(ScriptOrder::Employ {
                resident: person.parse()?,
                site: (*site).into(),
                makes: makes.map(Into::into),
                instead_of: instead_of.map(str::parse).transpose()?,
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
            Ok(ScriptOrder::Send {
                resident: person.parse()?,
                to,
            })
        },
    },
    // A person, or a part of a site. With neither they stop.
    Host {
        name: "strike",
        signature: "((person: string, who: string) -> ()) & ((person: string, site: string, part: string) -> ()) & ((person: string, kinds: {string}) -> ()) & ((person: string) -> ())",
        steps: |args| match args {
            [_] | [_, Value::List(_)] => price::LOOK,
            _ => price::WAY,
        },
        run: |args| {
            let (person, target) =
                match *args {
                    [Value::Text(person)] => (person, None),
                    [Value::Text(person), Value::Text(who)] => {
                        (person, Some(Target::Person(who.parse()?)))
                    }
                    // Whoever of these kinds they see. The rule is told of nobody.
                    [Value::Text(person), Value::List(kinds)] => {
                        let kinds = kinds.iter().map(|kind| match kind {
                            Value::Text(kind) => kind.parse(),
                            _ => Err("kinds is a list of names".to_string()),
                        });
                        (
                            person,
                            Some(Target::Kinds(kinds.collect::<Result<_, _>>()?)),
                        )
                    }
                    [Value::Text(person), Value::Text(site), Value::Text(part)] => {
                        let (site, part) = (site.into(), part.into());
                        (person, Some(Target::Part { site, part }))
                    }
                    _ => return Err(
                        "strike takes a person, and whom, a list of kinds or a site and its part"
                            .into(),
                    ),
                };
            Ok(ScriptOrder::Strike {
                resident: person.parse()?,
                target,
            })
        },
    },
    // Put a broken part up again as work, by the nearest who is free.
    Host {
        name: "repair",
        signature: "(site: string, part: string) -> ()",
        steps: |_| price::WORK,
        run: |args| {
            let [Value::Text(site), Value::Text(part)] = *args else {
                return Err("repair takes a site and the name of a part".into());
            };
            Ok(work(build::Job::Repair {
                id: site.into(),
                part: part.into(),
            }))
        },
    },
    // Put up something new as work, never at once. `works` says how far it
    // is, by the id it is given here. A building without a turn faces the
    // road.
    Host {
        name: "building",
        signature: "(id: string, role: string, x: number, z: number, turn: number?) -> ()",
        steps: |_| price::WORK,
        run: |args| {
            let (id, role, center, turn) = match *args {
                [
                    Value::Text(id),
                    Value::Text(role),
                    Value::Number(x),
                    Value::Number(z),
                ]
                | [
                    Value::Text(id),
                    Value::Text(role),
                    Value::Number(x),
                    Value::Number(z),
                    Value::Nil,
                ] => (id, role, [x, z], None),
                [
                    Value::Text(id),
                    Value::Text(role),
                    Value::Number(x),
                    Value::Number(z),
                    Value::Number(turn),
                ] if turn.is_finite() => (id, role, [x, z], Some(turn)),
                _ => return Err("building takes an id, a role, x and z, and a turn".into()),
            };
            Ok(work(build::Job::Building {
                id: id.into(),
                role: role.to_owned().try_into()?,
                center,
                door: None,
                turn,
            }))
        },
    },
    // Three points as x and z in turn, and as many for the gates in it.
    Host {
        name: "wall",
        signature: "(id: string, kit: string, points: {number}, gates: {number}?) -> ()",
        steps: |_| price::WORK,
        run: |args| {
            let (id, kit, points, gates) = match *args {
                [Value::Text(id), Value::Text(kit), Value::List(points)]
                | [
                    Value::Text(id),
                    Value::Text(kit),
                    Value::List(points),
                    Value::Nil,
                ] => (id, kit, points, &[][..]),
                [
                    Value::Text(id),
                    Value::Text(kit),
                    Value::List(points),
                    Value::List(gates),
                ] => (id, kit, points, gates),
                _ => return Err("wall takes an id, a kit, points, and gates".into()),
            };
            let points = spots(points)?.try_into();
            Ok(work(build::Job::Wall {
                id: id.into(),
                points: points.map_err(|_| "a wall has three points: x and z of each")?,
                openings: spots(gates)?,
                kit: kit.into(),
                top: None,
            }))
        },
    },
    Host {
        name: "fit_opening",
        signature: "(wall: string, x: number, z: number) -> ()",
        steps: |_| price::WORK,
        run: |args| {
            let [Value::Text(wall), x, z] = *args else {
                return Err("fit_opening takes a wall, and x and z".into());
            };
            Ok(work(build::Job::FitOpening {
                wall: wall.into(),
                at: [metre(x)?, metre(z)?],
            }))
        },
    },
    // What came for it is lost.
    Host {
        name: "call_off",
        signature: "(work: string) -> ()",
        steps: |_| price::WAY,
        run: |args| {
            let [Value::Text(order)] = *args else {
                return Err("call_off takes the id of an order for work".into());
            };
            Ok(ScriptOrder::CancelWork {
                order: order.into(),
            })
        },
    },
    // Of a gate that stands. A new one in a wall is `fit_opening`.
    Host {
        name: "gate",
        signature: "(gate: string, open: boolean) -> ()",
        steps: |_| price::WAY,
        run: |args| {
            let [Value::Text(id), Value::Flag(open)] = *args else {
                return Err("gate takes a gate, and true to open it".into());
            };
            let (id, action) = (id.into(), closure(open));
            Ok(ScriptOrder::GateClosure { id, action })
        },
    },
    // With whatever crossing carries it.
    Host {
        name: "road",
        signature: "(road: string, open: boolean) -> ()",
        steps: |_| price::WAY,
        run: |args| {
            let [Value::Text(id), Value::Flag(open)] = *args else {
                return Err("road takes a road, and true to open it".into());
            };
            let (id, action) = (id.into(), closure(open));
            Ok(ScriptOrder::RoadClosure { id, action })
        },
    },
    // One order for all of them or, if somebody cannot follow it, for nobody.
    // Those are the answer, and with none it is taken. Unlike any other
    // refused order it leaves the rest that is ordered on the same news.
    Host {
        name: GROUP,
        signature: "((people: {string}, order: \"go\", site: string) -> {Cannot}) & ((people: {string}, order: \"go\", x: number, z: number) -> {Cannot}) & ((people: {string}, order: \"hold\" | \"stand_down\") -> {Cannot})",
        steps: |args| match args {
            [_, Value::Text("hold")] => price::LOOK,
            [Value::List(people), ..] => {
                price::WAY + price::NEXT * (people.len() as u64).saturating_sub(1)
            }
            _ => price::LOOK,
        },
        run: |args| {
            let order = match args {
                [_, Value::Text("go"), to @ ..] => place(to).map(GroupOrder::Go),
                [_, Value::Text("hold")] => Some(GroupOrder::Hold),
                [_, Value::Text("stand_down")] => Some(GroupOrder::StandDown),
                _ => None,
            };
            // Nobody is left out unsaid: a roster with a gap is no list.
            if let Some(Value::Other) = args.first() {
                return Err("a group is a list of people with no gap in it".into());
            }
            let (Some(Value::List(people)), Some(order)) = (args.first(), order) else {
                return Err("group takes people, and go with a place, hold or stand_down".into());
            };
            let people = people.iter().map(|who| match who {
                Value::Text(who) => who.parse(),
                _ => Err("a group is a list of the ids of people".into()),
            });
            Ok(ScriptOrder::Group {
                people: people.collect::<Result<_, String>>()?,
                order,
            })
        },
    },
    // As the player's: on all of them, or on none.
    Host {
        name: "mark",
        signature: "(people_or_sites: {string}, mark: string, on: boolean) -> ()",
        steps: |_| price::LOOK,
        run: |args| {
            let [Value::List(who), Value::Text(mark), Value::Flag(set)] = *args else {
                return Err("mark takes people or sites, a mark, and true to set it".into());
            };
            let (mut people, mut sites) = (Vec::new(), Vec::new());
            for one in who {
                let Value::Text(id) = one else {
                    return Err("mark takes a list of the ids of people or sites".into());
                };
                match id.parse() {
                    Ok(person) => people.push(person),
                    Err(_) => sites.push((*id).to_owned()),
                }
            }
            Ok(ScriptOrder::Mark {
                mark: mark.into(),
                set,
                people,
                sites,
            })
        },
    },
    // Open the answer to `losses` for the player. They close it, or ask for
    // another time.
    Host {
        name: "show_losses",
        signature: "(since: number) -> ()",
        steps: |_| price::LOOK,
        run: |args| {
            let [Value::Number(since)] = *args else {
                return Err("show_losses takes the time since when".into());
            };
            Ok(ScriptOrder::ShowLosses { since })
        },
    },
];

/// Names as a script gets them.
fn texts(names: Vec<String>) -> Answer {
    Answer::List(names.into_iter().map(Answer::Text).collect())
}

/// The player's order for work, with all else left to the engine.
fn work(work: build::Job) -> ScriptOrder {
    ScriptOrder::OrderWork {
        work,
        worker: None,
        takes: None,
        from: None,
    }
}

fn closure(open: bool) -> ClosureAction {
    if open {
        ClosureAction::Open
    } else {
        ClosureAction::Close
    }
}

/// Those who cannot follow a group order, as the script is told.
pub(super) fn cannot(refused: &[Refused]) -> Answer {
    let one = |r: &Refused| Cannot {
        person: r.resident.to_string(),
        why: r.why.clone(),
    };
    Answer::List(refused.iter().map(|r| one(r).facts()).collect())
}

/// A blow as a voice is told of it: it names only its own people. That it was
/// told of somebody once does not tell it where they are now.
fn blow(news: &Struck, valley: &dyn Ask) -> Answer {
    let blow = &news.blow;
    let own = |who: &PersonId| valley.own(who).then(|| who.to_string());
    let (person, site, part, shows) = match &blow.target {
        Target::Person(who) => (own(who), None, None, valley.own(who)),
        Target::Part { site, part } => (None, Some(site.clone()), Some(part.clone()), true),
        Target::Kinds(_) => (None, None, None, false),
    };
    Strike {
        tick: blow.tick,
        minute: news.minute,
        time: news.time,
        by: own(&blow.by),
        person,
        site,
        part,
        harm: shows.then_some(blow.harm),
        left: shows.then_some(blow.condition.left),
        takes: shows.then_some(blow.condition.of),
        outcome: blow.outcome,
    }
    .facts()
}

/// A place is a building, or two numbers for a point of the ground.
fn place(args: &[Value<'_>]) -> Option<Place> {
    match *args {
        [Value::Text(site)] => Some(Place::Site(site.into())),
        [Value::Number(x), Value::Number(z)] => Some(Place::Ground([x, z])),
        _ => None,
    }
}

/// Somebody of the valley, as every answer about its people names them.
fn named(who: &PersonId) -> String {
    who.to_string()
}

/// Text, or none.
fn text(value: Value<'_>) -> Result<Option<&str>, String> {
    match value {
        Value::Nil => Ok(None),
        Value::Text(text) => Ok(Some(text)),
        _ => Err("expected text or nil".into()),
    }
}

/// Walls lie on whole metres.
fn metre(value: Value<'_>) -> Result<i32, String> {
    match value {
        Value::Number(n) if f64::from(n as i32) == n => Ok(n as i32),
        _ => Err("a wall lies on whole metres".into()),
    }
}

/// Points of a wall, from a list of x and z in turn.
fn spots(list: &[Value<'_>]) -> Result<Vec<[i32; 2]>, String> {
    let (pairs, []) = list.as_chunks::<2>() else {
        return Err("every point has an x and a z".into());
    };
    (pairs.iter())
        .map(|[x, z]| Ok([metre(*x)?, metre(*z)?]))
        .collect()
}

/// The handler for a kind of news.
pub(super) fn handler(news: &News) -> &'static CStr {
    match news {
        News::Arrival(_) => c"arrival",
        News::UnmetNeed(_) => c"unmet_need",
        News::Sighting(_) => c"sighting",
        News::Strike(_) => c"strike",
        News::Tick(_) => TICK,
    }
}

/// What a voice is told of it.
pub(super) fn told(news: &News, valley: &dyn Ask) -> Answer {
    match news {
        News::Arrival(arrival) => arrival.facts(),
        News::UnmetNeed(need) => need.facts(),
        News::Sighting(report) => report.facts(),
        News::Strike(struck) => blow(struck, valley),
        News::Tick(tick) => tick.facts(),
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

pub(super) static QUESTION_NAMES: LazyLock<Box<[&'static str]>> =
    LazyLock::new(|| QUESTIONS.iter().map(|h| h.name).collect());

pub(super) static ORDER_NAMES: LazyLock<Box<[&'static str]>> =
    LazyLock::new(|| ORDERS.iter().map(|h| h.name).collect());

static DEFINITIONS: LazyLock<String> = LazyLock::new(|| {
    fn table<'a>(out: &mut String, name: &str, fields: impl Iterator<Item = (&'a str, &'a str)>) {
        writeln!(out, "export type {name} = {{").unwrap();
        for (field, ty) in fields {
            writeln!(out, "  {field}: {ty},").unwrap();
        }
        out.push_str("}\n");
    }
    let mut out = String::new();
    let mut rules = "  version: number,\n  every: number?,\n  voices: {Voice}?,\n".to_owned();
    let mut voice = "  kinds: {string},\n".to_owned();
    for (name, fields) in ANSWERS {
        table(&mut out, name, fields.iter().copied());
    }
    for h in HANDLERS {
        table(&mut out, h.facts, h.fields.iter().copied());
        let name = h.name.to_str().unwrap();
        let row = format!("  {name}: ({})?,\n", h.signature);
        rules += &row;
        if h.anyone {
            voice += &row;
        }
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
    writeln!(out, "export type Voice = {{\n{voice}}}").unwrap();
    writeln!(out, "export type Rules = {{\n{rules}}}").unwrap();
    out
});

/// The types of the API, for the checker.
pub(crate) fn definitions() -> &'static str {
    &DEFINITIONS
}

trait Fact {
    const TYPE: &'static str;
    fn value(&self) -> Answer;
}

macro_rules! fact {
    ($($ty:ty: $name:literal, |$v:ident| $value:expr;)*) => {$(
        impl Fact for $ty {
            const TYPE: &'static str = $name;
            fn value(&self) -> Answer {
                let $v = self;
                $value.into()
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
    PersonId: "string", |id| Answer::Text(id.to_string());
    f64: "number", |n| Value::Number(*n);
    Option<usize>: "number?", |n| n.map_or(Value::Nil, |n| Value::Number(n as f64));
    Option<f64>: "number?", |n| n.map_or(Value::Nil, Value::Number);
    Option<u64>: "number?", |n| n.map_or(Value::Nil, |n| Value::Number(n as f64));
    Option<u32>: "number?", |n| n.map_or(Value::Nil, |n| Value::Number(f64::from(n)));
    Option<bool>: "boolean?", |on| on.map_or(Value::Nil, Value::Flag);
    Option<Striking>: "Striking?", |aim| aim.as_ref().map_or(Answer::Nil, Striking::facts);
    Option<String>: "string?", |text| text.as_deref().map_or(Value::Nil, Value::Text);
    Option<PersonId>: "string?", |id| id.as_ref().map_or(Answer::Nil, |id| Answer::Text(id.to_string()));
    Option<Doing>: "(\"home\" | \"idle\" | \"working\" | \"carrying\" | \"walking\" | \"waiting\" | \"stopped\")?",
        |doing| doing.map_or(Value::Nil, |doing| Value::Text(match doing {
            Doing::Home => "home",
            Doing::Idle => "idle",
            Doing::Working => "working",
            Doing::Carrying => "carrying",
            Doing::Walking => "walking",
            Doing::Waiting => "waiting",
            Doing::Stopped => "stopped",
        }));
    Look: "\"seen\" | \"hidden\" | \"dark\" | \"far\" | \"unknown\"",
        |look| Value::Text(match look {
            Look::Seen => "seen",
            Look::Hidden => "hidden",
            Look::Dark => "dark",
            Look::Far => "far",
            Look::Unknown => "unknown",
        });
    Serves: "\"work\" | \"need\" | \"batch\" | \"stock\"",
        |serves| Value::Text(match serves {
            Serves::Work => "work",
            Serves::Need => "need",
            Serves::Batch => "batch",
            Serves::Stock => "stock",
        });
    WorkKind: "\"repair\" | \"wall\" | \"fit_opening\" | \"building\"", |kind| Value::Text(kind.0);
    Phase: "\"gathers\" | \"waits\" | \"runs\" | \"held\" | \"stands\" | \"cancelled\"",
        |phase| Value::Text(phase.0);
    Outcome: "\"holds\" | \"breaks\" | \"gives\" | \"falls\"",
        |outcome| Value::Text(match outcome {
            Outcome::Holds => "holds",
            Outcome::Breaks => "breaks",
            Outcome::Gives => "gives",
            Outcome::Falls => "falls",
        });
    Vec<Sighting>: "{Sighting}", |list| Answer::List(list.iter().map(|s| Told {
        who: s.who.to_string(),
        kind: s.kind.to_string(),
        x: s.at[0],
        z: s.at[1],
        by: s.by.as_ref().map(ToString::to_string),
        seen: s.seen.minutes(),
        told: s.reported.map(|told| told.minutes()),
        age: s.age_minutes,
        gone: s.gone_minutes,
    }.facts()).collect());
}

fact! {
    Stands: "\"down\" | \"up\" | \"gone\"",
        |now| Value::Text(match now {
            Stands::Down => "down",
            Stands::Up => "up",
            Stands::Gone => "gone",
        });
    Why: "\"fell\" | \"nobody\" | \"called\" | \"away\" | \"lacks\"",
        |why| Value::Text(match why {
            Why::Fell => "fell",
            Why::Nobody => "nobody",
            Why::Called => "called",
            Why::Away => "away",
            Why::Lacks => "lacks",
        });
    Vec<PersonId>: "{string}", |list| Answer::List(list.iter().map(Fact::value).collect());
    Vec<String>: "{string}", |list| Answer::List(list.iter().map(Fact::value).collect());
    Vec<FellThen>: "{Fell}", |list| Answer::List(list.iter().map(FellThen::facts).collect());
    Vec<Broke>: "{Broke}", |list| Answer::List(list.iter().map(|b| BrokeThen {
        time: b.at.minutes(),
        site: b.site.clone(),
        part: b.part.clone(),
        now: b.now,
        order: b.order.clone(),
    }.facts()).collect());
    Vec<Still>: "{Still}", |list| Answer::List(list.iter().map(|s| StillNow {
        site: s.site.clone(),
        makes: s.makes.clone(),
        why: s.why,
        good: s.good.clone(),
        who: s.who.clone(),
    }.facts()).collect());
}

/// Name and type the fields of a record that a handler is given.
macro_rules! facts {
    ($record:ty { $($field:ident: $ty:ty),* $(,)? }) => {
        impl $record {
            const FIELDS: &'static [(&'static str, &'static str)] =
                &[$((stringify!($field), <$ty as Fact>::TYPE)),*];

            pub(super) fn facts(&self) -> Answer {
                let Self { $($field),* } = self;
                Answer::Record(vec![
                    $((stringify!($field), <$ty as Fact>::value($field))),*
                ])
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
    serves: Serves,
});
facts!(UnmetNeed {
    tick: u64,
    person: Option<PersonId>,
    site: Option<String>,
    good: String,
    units: u32,
    coming: u32,
    request: Option<usize>,
});
facts!(Tick {
    tick: u64,
    minute: u16,
    time: f64,
});
facts!(Person {
    id: String,
    kind: String,
    home: Option<String>,
    work: Option<String>,
    makes: Option<String>,
    harm: Option<u32>,
    takes: u32,
    fallen: Option<bool>,
    can_work: bool,
    can_carry: bool,
});
facts!(Post {
    site: String,
    makes: Option<String>,
    free: bool,
    who: Option<String>,
    comes: Option<String>,
    yields: bool,
});
facts!(Whereabouts {
    site: Option<String>,
    x: f64,
    z: f64,
    age: Option<u64>,
    gone: Option<u64>,
    doing: Option<Doing>,
    off: Option<bool>,
    to: Option<String>,
    fallen: Option<bool>,
    told_by: Option<String>,
    told_at: Option<f64>,
    group: Option<u32>,
    strikes: Option<bool>,
    striking: Option<Striking>,
});
facts!(Striking {
    site: Option<String>,
    part: Option<String>,
    waits: bool,
});
facts!(Way {
    metres: Option<f64>,
    refusal: Option<String>,
});
facts!(Report {
    tick: u64,
    minute: u16,
    time: f64,
    by: PersonId,
    site: String,
    people: Vec<Sighting>,
});
facts!(Strike {
    tick: u64,
    minute: u16,
    time: f64,
    by: Option<String>,
    person: Option<String>,
    site: Option<String>,
    part: Option<String>,
    harm: Option<u32>,
    left: Option<u32>,
    takes: Option<u32>,
    outcome: Outcome,
});
facts!(Part {
    left: u32,
    takes: u32,
});
facts!(Piece {
    part: String,
    on: Vec<String>,
    left: u32,
    takes: u32,
});
facts!(Cannot {
    person: String,
    why: String,
});
facts!(Broken {
    site: String,
    part: String,
    order: Option<String>,
});
facts!(Work {
    id: String,
    kind: WorkKind,
    site: String,
    part: Option<String>,
    phase: Phase,
    takes: u32,
    came: u32,
    worker: Option<String>,
    ordered: u64,
    over: Option<u64>,
    told_by: Option<String>,
});
facts!(Lost {
    forgotten: Option<f64>,
    fallen: Vec<FellThen>,
    broken: Vec<Broke>,
    still: Vec<Still>,
});
facts!(FellThen {
    time: f64,
    who: Option<String>,
    kind: String,
    work: Option<String>,
    makes: Option<String>,
    home: Option<String>,
});
facts!(BrokeThen {
    time: f64,
    site: String,
    part: String,
    now: Stands,
    order: Option<String>,
});
facts!(StillNow {
    site: String,
    makes: Option<String>,
    why: Why,
    good: Option<String>,
    who: Vec<PersonId>,
});
facts!(Shut {
    id: String,
    told_by: Option<String>,
});
facts!(Passage {
    open: bool,
    told_by: Option<String>,
    since: Option<f64>,
});
facts!(Told {
    who: String,
    kind: String,
    x: f64,
    z: f64,
    by: Option<String>,
    seen: f64,
    told: Option<f64>,
    age: u64,
    gone: Option<u64>,
});
facts!(Ground {
    squares: usize,
    told: usize,
    newest: Option<u64>,
    oldest: Option<u64>,
    people: Vec<Sighting>,
});
facts!(Point {
    look: Look,
    behind: Option<String>,
    metres: f64,
});
