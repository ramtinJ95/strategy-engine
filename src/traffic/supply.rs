//! Freight is claimed before parallel movement and credited after it.
//! Workers never race a shared inventory or pick a job in completion order.
pub(super) mod checkpoint;
mod demand;
#[cfg(test)]
mod fingerprint_tests;
pub(crate) mod join;
pub(crate) mod needs;
mod production;
#[cfg(test)]
mod retry;
use super::{
    Cargo, Flow, Lane, Leg, MAX_AGENTS, MAX_FLOWS, Manifest, State, Traffic, TrafficStatus, WIDTH,
    custody::Reassignment,
};
use crate::{
    PersonId,
    script::{Arrival, News},
    state::state,
};
use arrayvec::ArrayVec;
pub use needs::{Eater, Need, Schedule, Use};
use needs::{MISSES, Miss};
pub(crate) use production::Does;
pub use production::{Amount, Batch, Process, Station};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, VecDeque},
    sync::Arc,
};

#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Crew {
    pub home: String,
    pub count: u16,
}

#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Stock {
    pub site: String,
    pub good: String,
    pub units: u32,
}

#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Demand {
    pub from: String,
    pub to: String,
    pub good: String,
    pub units: u32,
}

#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SupplyPlan {
    /// Reserve shared single-file segments at the door. Disable for comparison.
    #[serde(default = "reserve_routes")]
    pub right_of_way: bool,
    /// A crew with several orders serves the one that has had the least
    /// first. Otherwise it goes down the list, as every plan without this
    /// did: a save plays such a plan again and has to end the same way.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fair: bool,
    pub crews: Vec<Crew>,
    pub stock: Vec<Stock>,
    pub requests: Vec<Demand>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub production: Vec<Process>,
    /// What sites use up, whether or not anything brings it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub needs: Vec<Need>,
    /// Whether those who live somewhere take what their kind needs. If not,
    /// each is given only what is set there, for as long as they live there.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub feeds: bool,
    /// Goods that lie where somebody carries them out, before anybody has
    /// ordered them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub kept: Vec<Stock>,
}

impl SupplyPlan {
    /// No crews and no goods: what runs while only people out on the ground
    /// are about.
    pub(crate) fn nobody() -> Self {
        Self {
            right_of_way: true,
            fair: false,
            crews: Vec::new(),
            stock: Vec::new(),
            requests: Vec::new(),
            production: Vec::new(),
            needs: Vec::new(),
            feeds: false,
            kept: Vec::new(),
        }
    }

    fn is_empty(&self) -> bool {
        self.crews.is_empty()
            && self.stock.is_empty()
            && self.requests.is_empty()
            && self.production.is_empty()
            && self.needs.is_empty()
    }
}

fn reserve_routes() -> bool {
    true
}

#[cfg_attr(test, derive(PartialEq))]
#[derive(Clone, Debug, Serialize)]
pub struct Request {
    #[serde(flatten)]
    pub demand: Demand,
    pub unclaimed: u32,
    pub delivered: u32,
    /// Where it went is gone or does something else now. It keeps its place.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub closed: bool,
    // Reorders change demand.units, not the original order.
    #[serde(skip)]
    initial_units: u32,
    #[serde(skip)]
    pub(super) source: usize,
    #[serde(skip)]
    pub(super) target: usize,
    #[serde(skip)]
    pub(super) route: Lane,
    /// The gate that shuts its way off, once it has none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shut_by: Option<String>,
}

/// What a request brings its goods for.
#[derive(Clone, Copy, Debug, Default, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Serves {
    /// Something that was ordered to be built or repaired.
    Work,
    /// What a site uses up on a schedule.
    Need,
    /// Something that is made of it there.
    Batch,
    /// Nothing yet: it is kept there.
    #[default]
    Stock,
}

#[cfg_attr(test, derive(PartialEq))]
#[derive(Clone, Debug, Serialize)]
pub(super) struct Delivery {
    pub request: usize,
    #[serde(skip)]
    credited: u16,
}

/// One eligible request, after all earlier crews' reservations this tick:
/// what a rule decides a load from.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Job<'a> {
    pub crew: usize,
    pub capacity: u16,
    pub request: usize,
    pub from: &'a str,
    pub to: &'a str,
    pub good: &'a str,
    pub free: u32,
    pub unclaimed: u32,
    pub delivered: u32,
    pub last_eligible: bool,
}

/// What a delivery held of a building when an edit took it out, by place in
/// the ledger, for the undo of that edit.
#[cfg_attr(test, derive(PartialEq))]
#[derive(Clone, Debug)]
pub(super) struct Released {
    /// How many edits of the layout came before that one.
    edit: usize,
    /// When its needs ended, the last time.
    pub(super) tick: u64,
    /// The units ordered and those nobody had claimed.
    pub(super) orders: Vec<(usize, u32, u32)>,
    pub(super) needs: Vec<(usize, Use)>,
    pub(super) stock: Vec<(usize, u32)>,
}

/// Why a building stays in a delivery.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Bound {
    /// Someone is on the way there, or a batch is under way.
    Busy,
    /// Goods are fetched or made there, or a crew has nowhere else to go.
    Assigned,
}

/// Why a rule's decision did not stand.
pub(crate) type Reason = std::borrow::Cow<'static, str>;

/// A rule lives on its session, never in cloneable traffic or the worker
/// pool. Only the serial decision loop borrows it.
#[derive(Default)]
pub(crate) enum Dispatcher {
    #[default]
    Native,
    #[cfg(feature = "luau-dispatch")]
    Luau(Box<crate::dispatch::Draft>),
}

/// A delivery as it stood at one tick, and whose it is. A rule can be tried
/// on it on any thread; nothing is loaded or ordered.
pub(crate) struct Tryout {
    pub traffic: Box<Traffic>,
    pub people: crate::people::People,
    /// What was told of anybody by then.
    pub book: crate::sightings::Book,
    pub navigation: std::sync::Arc<crate::regions::Navigation>,
    /// Metres across the land.
    pub side: i32,
}

#[cfg(feature = "luau-dispatch")]
impl Tryout {
    /// Ask a script what each crew would take now, busy or not, by the
    /// checks a decision makes. A job still waiting for its goods is offered
    /// as if they had come. Then tell it of a unit come in for each request,
    /// of someone seen, and of a tick. One of every kind that has to be told
    /// of is there for that.
    pub(crate) fn ask(mut self, script: &mut crate::dispatch::Draft) -> Result<(), String> {
        for kind in crate::Kind::all().filter(|kind| !kind.tells()) {
            let who = self.people.imagine(kind);
            (self.book.known.people).insert(who, crate::sightings::Sighted::imagined());
        }
        let book = self.book;
        let (people, nav) = (&self.people, &self.navigation);
        let valley = crate::regions::Valley::imagined(*self.traffic, people, nav, self.side, &book);
        let t = &valley.traffic;
        let Some(board) = &t.supply else {
            return Ok(());
        };
        let mut offer = Candidate::new(board);
        for (r, left) in board.requests.iter().zip(&offer.unclaimed) {
            if offer.free[r.source] == 0 {
                offer.free[r.source] = *left;
            }
        }
        if script.loads() {
            let carriers = t.hands().into_iter().take(board.choices.len());
            for (crew, count) in carriers.enumerate() {
                script.begin_loads();
                if count != 0 {
                    board.choose_load(crew, count, &offer, |job| script.decide(job))?;
                }
            }
        }
        let arrivals = (0..board.requests.len()).map(|request| t.arrival(request, 1));
        let tick = News::Tick(crate::script::Tick {
            tick: 0,
            minute: 0,
            time: 0.,
        });
        let told = crate::script::Report::imagined(people, &book).map(News::Sighting);
        let news = arrivals.chain(t.if_unmet().map(News::UnmetNeed));
        let struck = crate::script::Struck::imagined(people);
        let struck = struck.into_iter().map(News::Strike);
        for news in news.chain(struck).chain(told).chain([tick]) {
            // Only whether the script fails counts here, and a refused order
            // is no failure.
            let _refused = script.hear(&valley, &news, true)?;
        }
        script.decided = false;
        Ok(())
    }
}

fn native_load(row: &Job<'_>) -> u32 {
    row.free.min(row.unclaimed).min(u32::from(row.capacity))
}

#[derive(Debug)]
pub(crate) struct Refusal {
    pub crew: usize,
    pub reason: Reason,
}

impl From<Refusal> for String {
    fn from(why: Refusal) -> Self {
        why.to_string()
    }
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "crew {}: {}", self.crew, self.reason)
    }
}

// Two endpoints per request, eight inputs + one output per station, one
// per need.
pub(crate) const MAX_BINS: usize = MAX_FLOWS * (2 + 8 + 1 + 1);

// Only numeric counters change before all crews agree. Keep this scratch
// on the stack, not in the trial, its clones or its fingerprint.
struct Candidate {
    free: ArrayVec<u32, MAX_BINS>,
    /// Units that go over from one order to another, by their places.
    moves: Vec<(usize, usize, u32)>,
    /// Units to add to each order, and with both what each comes to and what
    /// nobody has claimed of it.
    more: ArrayVec<u32, MAX_FLOWS>,
    units: ArrayVec<u32, MAX_FLOWS>,
    unclaimed: ArrayVec<u32, MAX_FLOWS>,
    /// The batches each process is asked for beside the one under way.
    asked: ArrayVec<u32, MAX_FLOWS>,
    batches: ArrayVec<(u32, Option<Batch>), MAX_FLOWS>,
    next_due: Option<u64>,
    pending_output: u32,
    total: u32,
    /// The units of each bin that were used up.
    eaten: ArrayVec<u32, MAX_BINS>,
}

impl Candidate {
    fn new(board: &Supply) -> Self {
        Self {
            free: board.stock.iter().map(|b| b.units).collect(),
            moves: Vec::new(),
            more: board.requests.iter().map(|_| 0).collect(),
            units: board.requests.iter().map(|r| r.demand.units).collect(),
            unclaimed: board.requests.iter().map(|r| r.unclaimed).collect(),
            asked: board.production.iter().map(|s| s.asked).collect(),
            batches: board
                .production
                .iter()
                .map(|s| (s.finished, s.batch))
                .collect(),
            next_due: None,
            pending_output: board.pending_output,
            total: board.total,
            eaten: board.stock.iter().map(|_| 0).collect(),
        }
    }

    fn publish_orders(&self, board: &mut Supply) {
        for &(from, to, units) in &self.moves {
            board.move_units(from, to, units);
        }
        for (id, (&more, &unclaimed)) in self.more.iter().zip(&self.unclaimed).enumerate() {
            if more != 0 {
                board.reorder(id, more).expect("an open order with room");
            }
            board.requests[id].unclaimed = unclaimed;
        }
        for (job, &asked) in board.production.iter_mut().zip(&self.asked) {
            job.asked = asked;
        }
    }

    fn publish(self, tick: u64, board: &mut Supply, people: &[super::Agent]) {
        self.publish_orders(board);
        for (bin, units) in board.stock.iter_mut().zip(self.free) {
            bin.units = units;
        }
        for (station, state) in board.production.iter_mut().zip(self.batches) {
            (station.finished, station.batch) = state;
        }
        board.next_due = self.next_due;
        board.pending_output = self.pending_output;
        board.total = self.total;
        board.record_needs(tick, self.eaten, people);
    }
}

#[cfg_attr(test, derive(PartialEq))]
#[derive(Clone, Debug, Serialize)]
pub struct Supply {
    #[cfg(test)]
    #[serde(skip)]
    pub(crate) refuse_crew: Option<usize>,
    pub right_of_way: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub fair: bool,
    // Preserve the initializer without hashing on every supply start.
    #[serde(skip)]
    pub(super) initial_stock: Vec<Stock>,
    /// The units brought to each bin from outside since.
    #[serde(skip)]
    pub(super) restocked: BTreeMap<usize, u64>,
    pub stock: Vec<Stock>,
    pub requests: Vec<Request>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub production: Vec<Station>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub needs: Vec<Use>,
    /// Who is not given what their kind needs, as long as they live in this
    /// house. None until the people of a plan by hand have settled in.
    #[serde(skip)]
    pub(super) unfed: Option<BTreeMap<PersonId, String>>,
    /// Whoever uses any of it up, each by their own clock.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub eaters: Vec<Eater>,
    /// What was ordered to be built, the oldest first.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub works: Vec<super::build::Build>,
    /// The first tick that a need is due on.
    #[serde(skip)]
    next_need: Option<u64>,
    /// The latest lacks, oldest first, and how many older ones are gone.
    #[serde(skip)]
    pub(crate) misses: ArrayVec<Miss, MISSES>,
    #[serde(skip)]
    pub(crate) misses_dropped: u64,
    #[serde(skip)]
    next_due: Option<u64>,
    #[serde(skip)]
    pending_output: u32,
    /// The requests each crew of carriers can take. People who stay at a
    /// process take none.
    #[serde(skip)]
    pub(super) choices: Vec<Vec<usize>>,
    /// What edits took out, the latest last.
    #[serde(skip)]
    pub(super) released: Vec<Released>,
    /// Where an edit has just opened orders, until its people have settled.
    #[serde(skip)]
    pub(super) reopened: Option<String>,
    /// The units of each bin that went with an edit nobody can take back.
    #[serde(skip)]
    pub(super) discarded: BTreeMap<usize, u64>,
    #[serde(skip)]
    pub(super) wake: bool,
    #[serde(skip)]
    pub(super) total: u32,
    /// Whether a script ever decided a load here.
    #[serde(skip)]
    pub(crate) scripted: bool,
    /// Scripts that failed at a decision, which the rule before them made.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) rule_failures: Vec<crate::script::Failure>,
    /// The latest orders of a script that the engine refused.
    #[serde(skip_serializing_if = "VecDeque::is_empty")]
    pub(crate) rule_refusals: VecDeque<crate::script::Refused>,
    /// The request and units of each load credited on the last tick.
    #[serde(skip)]
    pub(super) arrived: ArrayVec<(usize, u32), MAX_FLOWS>,
    /// The loads that whoever carried them let fall.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(super) lost: Vec<super::haul::Loss>,
}

crate::fingerprint::record!(Delivery: request, credited);

state!(plain Stock, Demand);
state!(Request {
    kept: demand, unclaimed, delivered, closed, initial_units, source, target, route,
        shut_by = None;
});
state!(Delivery { kept: request, credited; });
state!(Released { kept: edit, tick, orders, needs, stock; });
state!(Supply {
    kept: right_of_way, fair, initial_stock, stock, requests, production, needs, next_need,
        misses, misses_dropped, next_due, pending_output, choices, released, wake, total,
        scripted, rule_failures, rule_refusals, arrived, lost, restocked = BTreeMap::new(),
        works = Vec::new(), eaters = Vec::new(), unfed = None, discarded = BTreeMap::new();
    made: #[cfg(test)] refuse_crew = None, reopened = None;
});

impl Lane {
    /// How many of its people take a load.
    pub(super) fn hands(&self, people: &[super::Agent]) -> u16 {
        self.flow.count - people.iter().filter(|a| a.away()).count() as u16
    }

    pub(super) fn head_for(&mut self, request: &Request) -> bool {
        let rerouted = self.flow.to != request.demand.to;
        if rerouted {
            self.flow.to.clone_from(&request.demand.to);
            self.leg.clone_from(&request.route.leg);
            self.reverse.clone_from(&request.route.reverse);
        }
        rerouted
    }

    // Both automatic dispatch and a manual switch use the current compiled
    // routes, including any road closures. The crew stays at its own depot.
    fn assign(&mut self, id: usize, request: &Request, units: u32) -> bool {
        self.barred = false;
        let rerouted = self.head_for(request);
        self.delivery = Some(Delivery {
            request: id,
            credited: 0,
        });
        self.manifest = Some(Manifest {
            at_source: units,
            ..Manifest::default()
        });
        self.active = units as u16;
        rerouted
    }
}

impl Request {
    /// No more is asked for than came or is on its way.
    pub(super) fn drop_unclaimed(&mut self) {
        self.demand.units -= std::mem::take(&mut self.unclaimed);
    }

    /// An order with its way there and back.
    pub(super) fn compile(
        demand: Demand,
        stock: &mut Vec<Stock>,
        map: &mut impl SupplyMap,
    ) -> Result<Self, String> {
        let mut route = Lane::compile(
            Flow {
                from: demand.from.clone(),
                to: demand.to.clone(),
                count: 1,
                trips: 1,
                interval_ticks: 30,
                cargo: Some(Cargo::Crate),
                orders: Vec::new(),
            },
            |from, to, width| map.leg(from, to, width),
        )?;
        route.reverse = Some(map.leg(&demand.to, &demand.from, WIDTH)?);
        route.active = 0;
        route.manifest = None;
        Ok(Self {
            source: bin(stock, &demand.from, &demand.good),
            target: bin(stock, &demand.to, &demand.good),
            route,
            initial_units: demand.units,
            unclaimed: demand.units,
            delivered: 0,
            closed: false,
            shut_by: None,
            demand,
        })
    }
}

impl Supply {
    pub(super) fn routes(&self, crew: usize) -> impl Iterator<Item = &Lane> {
        (self.choices.get(crew).into_iter().flatten()).map(|&id| &self.requests[id].route)
    }

    pub(super) fn fingerprint(
        &self,
        initializer: &mut crate::fingerprint::Section,
        ledger: &mut crate::fingerprint::Section,
        stations: &mut crate::fingerprint::Section,
    ) {
        use crate::fingerprint::Canonical;
        let Self {
            #[cfg(test)]
                refuse_crew: _,
            lost: _,      // With the custody it ended.
            restocked: _, // In the stock.
            discarded: _, // No more in it.
            reopened: _,  // Not between edits.
            right_of_way,
            fair,
            initial_stock,
            stock,
            requests,
            production,
            needs,
            eaters,
            unfed,
            works,
            next_need,
            misses,
            misses_dropped,
            next_due,
            pending_output,
            choices,
            released,
            wake,
            total,
            // How the loads came to be decided, not what they are.
            scripted: _,
            rule_failures: _,
            rule_refusals: _,
            // Gone before the next tick begins.
            arrived: _,
        } = self;

        right_of_way.feed(initializer);
        if *fair {
            "fair.v1".feed(initializer);
            "fair.v1".feed(ledger);
        }
        initial_stock.feed(initializer);
        requests.len().feed(initializer);
        right_of_way.feed(ledger);
        stock.feed(ledger);
        requests.len().feed(ledger);
        for Request {
            demand,
            initial_units,
            unclaimed,
            delivered,
            source,
            target,
            route,
            closed,
            shut_by,
        } in requests
        {
            if *closed {
                "closed.v1".feed(ledger);
            }
            if let Some(gate) = shut_by {
                "shut_by.v1".feed(ledger);
                gate.feed(ledger);
            }
            let Demand {
                from,
                to,
                good,
                units: _, // Reorders change live demand, not the initial quantity.
            } = demand;
            from.feed(initializer);
            to.feed(initializer);
            good.feed(initializer);
            initial_units.feed(initializer);

            demand.feed(ledger);
            unclaimed.feed(ledger);
            delivered.feed(ledger);
            source.feed(ledger);
            target.feed(ledger);
            route.feed(ledger);
        }
        choices.len().feed(ledger);
        for ids in choices {
            ids.feed(ledger);
        }
        // A delivery that no edit took from is what it was before one could.
        if !released.is_empty() {
            "released.v1".feed(ledger);
            released.len().feed(ledger);
            for Released {
                edit,
                tick,
                orders,
                needs,
                stock,
            } in released
            {
                edit.feed(ledger);
                tick.feed(ledger);
                orders.len().feed(ledger);
                for (id, units, unclaimed) in orders {
                    id.feed(ledger);
                    units.feed(ledger);
                    unclaimed.feed(ledger);
                }
                needs.len().feed(ledger);
                for (id, need) in needs {
                    id.feed(ledger);
                    need.feed(ledger);
                }
                stock.len().feed(ledger);
                for (bin, units) in stock {
                    bin.feed(ledger);
                    units.feed(ledger);
                }
            }
        }
        wake.feed(ledger);
        total.feed(ledger);
        // A delivery where nothing was ordered to be built is what it was.
        if !works.is_empty() {
            "works.v1".feed(ledger);
            works.iter().for_each(|build| build.feed(ledger));
        }

        production.len().feed(initializer);
        for station in production {
            station.process.feed(initializer);
        }
        production.feed(stations);
        next_due.feed(stations);
        pending_output.feed(stations);
        // Optional: every process runs by itself.
        if production.iter().any(|s| s.process.workers > 0) {
            "workers.v1".feed(initializer);
            "workers.v1".feed(stations);
            for station in production {
                station.process.workers.feed(initializer);
                let left = match station.batch {
                    Some(Batch::Waits { ticks_left }) => Some(ticks_left),
                    _ => None,
                };
                left.feed(stations);
            }
        }
        // A delivery without needs is what it was before there were any.
        if !needs.is_empty() || !eaters.is_empty() {
            "needs.v2".feed(stations);
            for (person, house) in unfed.iter().flatten() {
                person.feed(stations);
                house.feed(stations);
            }
            eaters.feed(stations);
            needs.feed(stations);
            next_need.feed(stations);
            misses.as_slice().feed(stations);
            misses_dropped.feed(stations);
        }
    }
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct SupplyTotals {
    pub idle: usize,
    pub yielding_crews: usize,
    pub available: u32,
    pub reserved: u32,
    pub carried: u32,
    pub unclaimed: u64,
    pub delivered: u64,
    pub processing: usize,
    pub consumed: u64,
    pub produced: u64,
    /// Units that lie where their carrier fell.
    #[serde(skip_serializing_if = "is_zero")]
    pub lost: usize,
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

fn bin(stock: &mut Vec<Stock>, site: &str, good: &str) -> usize {
    if let Some(i) = stock.iter().position(|s| s.site == site && s.good == good) {
        return i;
    }
    stock.push(Stock {
        site: site.into(),
        good: good.into(),
        units: 0,
    });
    stock.len() - 1
}

// Supply reads the map only while compiling the plan. Every request
// needs both legs, even if its stock will not exist until a later tick.
pub(crate) trait SupplyMap {
    fn leg(&mut self, from: &str, to: &str, width: f64) -> Result<Arc<Leg>, String>;
    /// The way out of a building's own door.
    fn doorstep(&mut self, id: &str) -> Result<Arc<Leg>, String>;
    fn building(&mut self, id: &str) -> Result<bool, String>;
}

impl SupplyMap for crate::Snapshot<'_> {
    fn leg(&mut self, from: &str, to: &str, width: f64) -> Result<Arc<Leg>, String> {
        Leg::between(self, from, to, width)
    }

    fn doorstep(&mut self, id: &str) -> Result<Arc<Leg>, String> {
        Leg::doorstep(self.world, id)
    }

    fn building(&mut self, id: &str) -> Result<bool, String> {
        Ok(self.world.sites.get(id).is_some_and(|s| s.door.is_some()))
    }
}

impl Traffic {
    pub(crate) fn supply(session: &mut crate::Session, plan: SupplyPlan) -> Result<Self, String> {
        if plan.is_empty() {
            return Err("a supply needs crews and requests".into());
        }
        let mut traffic = Self::supply_on(plan, || {
            session.world.snapshot_with(session.closed_road.as_deref())
        })?;
        traffic.open(&mut session.dispatcher)?;
        Ok(traffic)
    }

    /// The delivery before its tick zero, which `open` plays.
    pub(crate) fn supply_on<M: SupplyMap>(
        plan: SupplyPlan,
        map: impl FnOnce() -> M,
    ) -> Result<Self, String> {
        let nobody = plan.is_empty();
        let SupplyPlan {
            right_of_way,
            fair,
            crews,
            stock: initial,
            requests: demands,
            production: processes,
            needs,
            feeds,
            kept,
        } = plan;
        if processes.len() > MAX_FLOWS {
            return Err(format!("at most {MAX_FLOWS} production jobs"));
        }
        if needs.len() > MAX_FLOWS {
            return Err(format!("at most {MAX_FLOWS} needs"));
        }
        let staffed = || processes.iter().map(|p| p.workers).filter(|&n| n > 0);
        let people = crews.iter().map(|c| c.count).chain(staffed());
        if !nobody
            && (crews.is_empty()
                || crews.len() + staffed().count() > MAX_FLOWS
                || !(1..=MAX_FLOWS).contains(&demands.len())
                || initial.len() + kept.len() > MAX_BINS
                || crews.iter().any(|c| c.count == 0)
                || people.map(usize::from).sum::<usize>() > MAX_AGENTS)
        {
            return Err(format!(
                "supply requires 1..{MAX_FLOWS} crews and requests, 1..{MAX_AGENTS} residents and up to {MAX_BINS} stock entries"
            ));
        }
        let mut map = map();
        let mut stock = Vec::new();
        let mut requests = Vec::new();
        for demand in demands {
            crate::validate_id(&demand.good)?;
            if !crews.iter().any(|c| c.home == demand.from) {
                return Err(format!("no crew at {}", demand.from));
            }
            requests.push(Request::compile(demand, &mut stock, &mut map)?);
        }
        let mut production = Vec::new();
        for process in processes {
            production.push(Station::compile(&mut map, &mut stock, process)?);
        }
        let crews_at: Vec<_> = crews.iter().map(|c| c.home.clone()).collect();
        let mut choices = Vec::new();
        let mut lanes = Vec::new();
        for Crew { home, count } in crews {
            let ids: Vec<_> = requests
                .iter()
                .enumerate()
                .filter_map(|(id, r)| (r.demand.from == home).then_some(id))
                .collect();
            let Some(&first) = ids.first() else {
                return Err(format!("no request originates at {home}"));
            };
            let mut lane = requests[first].route.clone();
            lane.flow.count = count;
            lanes.push(lane);
            choices.push(ids);
        }
        for job in production.iter_mut().filter(|j| j.process.workers > 0) {
            job.crew = Some(lanes.len());
            let doorstep = map.doorstep(&job.process.site)?;
            lanes.push(Lane::staying(doorstep, job.process.workers));
        }
        let mut board = Box::new(Supply {
            #[cfg(test)]
            refuse_crew: None,
            right_of_way,
            fair,
            initial_stock: Vec::new(),
            restocked: BTreeMap::new(),
            production,
            needs: Vec::new(),
            eaters: Vec::new(),
            unfed: feeds.then(BTreeMap::new),
            works: Vec::new(),
            next_need: None,
            misses: ArrayVec::new(),
            misses_dropped: 0,
            pending_output: 0,
            next_due: None,
            stock,
            requests,
            choices,
            released: Vec::new(),
            reopened: None,
            discarded: BTreeMap::new(),
            wake: true,
            total: 0,
            scripted: false,
            rule_failures: Vec::new(),
            rule_refusals: VecDeque::new(),
            arrived: ArrayVec::new(),
            lost: Vec::new(),
        });
        for need in needs {
            if (board.needs.iter()).any(|n| n.site == need.site && n.good == need.good) {
                return Err(format!("{} uses up {} twice", need.site, need.good));
            }
            let stands = map.building(&need.site)?;
            board.plan_need(need, stands)?;
        }
        for item in &initial {
            // The people of a house are there only once this has begun.
            let mut homes = board.needs.iter().filter(|n| n.homes);
            let theirs = homes.any(|n| n.site == item.site && n.good == item.good);
            board.add_stock(item, theirs)?;
        }
        board.initial_stock = initial;
        for item in kept {
            let known = crate::validate_id(&item.good).is_ok();
            if !known || !crews_at.contains(&item.site) {
                return Err(format!("nobody carries {} from {}", item.good, item.site));
            }
            let units = board.total.checked_add(item.units);
            board.total = units.ok_or("too many stocked units")?;
            let bin = bin(&mut board.stock, &item.site, &item.good);
            board.stock[bin].units += item.units;
            board.initial_stock.push(item);
        }
        board.pending_output = board.look_asked().pending_output;
        Self::with_lanes(lanes, false, Some(board))
    }

    /// `kept` means that its site is a place that keeps the good, which takes
    /// it before anything asks for it.
    pub(crate) fn restock(&mut self, item: Stock, kept: bool) -> Result<usize, String> {
        if item.units == 0 {
            return Err("restock needs positive units".into());
        }
        let board = self.supply.as_mut().ok_or("start a supply trial first")?;
        let bin = board.add_stock(&item, kept)?;
        *board.restocked.entry(bin).or_default() += u64::from(item.units);
        board.wake = true;
        self.status = TrafficStatus::Running;
        Ok(bin)
    }

    pub(crate) fn reorder(&mut self, request: usize, units: u32) -> Result<(), String> {
        let board = self.supply.as_mut().ok_or("start a supply trial first")?;
        board.reorder(request, units)?;
        self.status = TrafficStatus::Running;
        Ok(())
    }

    /// Why a building cannot be taken out of the delivery now. One that only
    /// receives can, while nobody is on the way to it.
    pub(crate) fn keeps(&self, id: &str) -> Result<(), Bound> {
        if self.site_in_use(id) {
            return Err(Bound::Busy);
        }
        let from = self.lanes.iter().any(|lane| lane.flow.from == id);
        let to = self.lanes.iter().any(|lane| lane.flow.to == id);
        let free = match &self.supply {
            Some(board) => {
                let works = board.production.iter().any(|job| job.process.site == id);
                !from && !works && board.elsewhere(&self.lanes, id).is_some()
            }
            None => !from && !to,
        };
        free.then_some(()).ok_or(Bound::Assigned)
    }

    /// Take a building out of the delivery: its orders close, it uses nothing
    /// up any more, and unless it still `stands` what lies there goes. `edit`
    /// says how many edits came before the one that takes it. Returns whether
    /// the delivery had to do with it.
    pub(crate) fn release(&mut self, id: &str, edit: usize, stands: bool) -> Result<bool, Bound> {
        self.keeps(id)?;
        let Some(board) = self.supply.as_mut().filter(|board| board.holds(id)) else {
            return Ok(false);
        };
        board.released.push(Released {
            edit,
            tick: self.tick,
            orders: (board.requests.iter().enumerate())
                .filter(|(_, r)| r.demand.to == id && !r.closed)
                .map(|(i, r)| (i, r.demand.units, r.unclaimed))
                .collect(),
            needs: (board.needs.iter().enumerate())
                .filter(|(_, n)| n.site == id && !n.homes && n.schedule.is_some())
                .map(|(i, n)| (i, n.clone()))
                .collect(),
            stock: (board.stock.iter().enumerate())
                .filter(|(_, bin)| !stands && bin.site == id && bin.units != 0)
                .map(|(i, bin)| (i, bin.units))
                .collect(),
        });
        let next = board.elsewhere(&self.lanes, id).expect("just asked");
        for &(crew, order) in &next {
            let lane = &mut self.lanes[crew];
            lane.head_for(&board.requests[order]);
            lane.detour = None;
        }
        for r in (board.requests.iter_mut()).filter(|r| r.demand.to == id) {
            r.drop_unclaimed();
            r.closed = true;
        }
        for ids in &mut board.choices {
            ids.retain(|&order| !board.requests[order].closed);
        }
        board.end_needs(id, self.tick, &self.agents);
        for bin in (board.stock.iter_mut()).filter(|bin| !stands && bin.site == id) {
            board.total -= std::mem::take(&mut bin.units);
        }
        board.wake = true;
        if !next.is_empty() {
            self.districts.partition(&self.lanes);
        }
        // What was short or complete is judged again without it.
        self.status = TrafficStatus::Running;
        Ok(true)
    }

    /// What lies in a building.
    pub(crate) fn lies_at(&self, id: &str) -> Vec<Stock> {
        let bins = self.supply.iter().flat_map(|board| &board.stock);
        let there = bins.filter(|bin| bin.site == id && bin.units != 0);
        there.cloned().collect()
    }

    /// Whether a good is brought to a building, used up or worked there.
    pub(crate) fn wants(&self, id: &str, good: &str) -> bool {
        self.supply.as_ref().is_some_and(|board| {
            (board.bin(id, good)).is_some_and(|bin| board.works(bin) || board.used_up(bin))
        })
    }

    /// Whether the undo of this edit gives back something that it took out.
    pub(crate) fn gives_back(&self, edit: usize) -> bool {
        let last = self.supply.as_ref().and_then(|board| board.released.last());
        last.is_some_and(|was| was.edit == edit)
    }

    /// Give back what this edit took out, if it did, on top of what is there
    /// now, and less what was brought since. A need goes on with the wait it
    /// had left.
    pub(crate) fn rejoin(&mut self, edit: usize) -> Result<(), String> {
        let Some(board) = &mut self.supply else {
            return Ok(());
        };
        let Some(was) = board.released.pop_if(|was| was.edit == edit) else {
            return Ok(());
        };
        // On top of what each came to: it may have opened again meanwhile.
        for (id, units, unclaimed) in was.orders {
            let r = &mut board.requests[id];
            // Less what was brought since: nobody was on the way when it was
            // taken out, nor is now.
            let since = r.delivered - (units - unclaimed);
            let more = unclaimed.saturating_sub(since);
            let units = r.demand.units.checked_add(more);
            r.demand.units = units.ok_or("too many units requested")?;
            r.unclaimed += more;
            r.closed = false;
            board.reopened = Some(r.demand.to.clone());
        }
        board.choose(&self.lanes);
        board.resume_needs(was.needs, self.tick, self.tick - was.tick, &self.agents);
        for (bin, units) in was.stock {
            board.total = (board.total.checked_add(units)).ok_or("too many stocked units")?;
            board.stock[bin].units += units;
        }
        board.wake = true;
        self.status = TrafficStatus::Running;
        Ok(())
    }

    /// What the latest release took is gone for good: the edit has no undo.
    pub(crate) fn forget_release(&mut self) {
        let Some(board) = &mut self.supply else {
            return;
        };
        for (bin, units) in board.released.pop().into_iter().flat_map(|was| was.stock) {
            *board.discarded.entry(bin).or_default() += u64::from(units);
        }
    }

    /// Another rule decides from the next tick on. A crew a script left idle
    /// is asked again. The built-in rule leaves none, and a delivery only it
    /// decided stays as it was.
    pub(crate) fn rule_changed(&mut self) {
        if let Some(board) = self.supply.as_mut().filter(|board| board.scripted) {
            board.wake = true;
            if self.status == TrafficStatus::Shortage {
                self.status = TrafficStatus::Running;
            }
        }
    }

    pub(crate) fn reassign(
        &mut self,
        resident: usize,
        request: Option<usize>,
    ) -> Result<Reassignment, String> {
        let board = self.supply.as_mut().ok_or("start a supply trial first")?;
        let custody = self.custody.as_mut().expect("supply trial");
        let released = custody.reservation(resident)?;
        let agent = &mut self.agents[resident];
        let crew = agent.lane.expect("whoever has a ticket is on a crew");
        let lane = &mut self.lanes[crew];
        let source = board.requests[released.request].source;

        // Validate the replacement before freeing anything. The old unit
        // itself can fund a different request for the same good at home.
        if let Some(id) = request {
            if lane.active != 1 {
                return Err(
                    "cannot split a busy crew across requests; send the carrier idle instead"
                        .into(),
                );
            }
            if id == released.request {
                return Err("carrier is already assigned to this request".into());
            }
            let r = board.requests.get(id).ok_or("unknown request")?;
            if r.demand.from != lane.flow.from {
                return Err("request must start at the carrier's home".into());
            }
            if r.unclaimed == 0 {
                return Err("no unclaimed demand".into());
            }
            if r.source != source && board.stock[r.source].units == 0 {
                return Err("no stock at source".into());
            }
        }

        custody.release(self.tick, resident, released);
        board.stock[source].units += 1;
        board.requests[released.request].unclaimed += 1;
        let reserved = if let Some(id) = request {
            let r = &mut board.requests[id];
            board.stock[r.source].units -= 1;
            r.unclaimed -= 1;
            lane.started_at = self.tick;
            let rerouted = lane.assign(id, r, 1);
            *agent = lane.agent(crew, 0);
            if rerouted {
                lane.detour = None;
                self.districts.partition(&self.lanes);
            }
            if board.right_of_way {
                super::priority::reassign(&mut self.lanes, &self.agents, crew);
            }
            Some(custody.reserve_one(self.tick, resident, id))
        } else {
            agent.state = State::Idle;
            agent.wait_ticks = 0;
            lane.active -= 1;
            lane.manifest.as_mut().unwrap().at_source -= 1;
            if lane.active == 0 && lane.disband(self.tick) {
                self.districts.partition(&self.lanes);
            }
            if board.right_of_way {
                super::priority::admit(&mut self.lanes, &self.agents, None);
            }
            None
        };
        board.wake = true;
        self.status = TrafficStatus::Running;
        Ok(Reassignment {
            tick: self.tick,
            resident,
            released,
            reserved,
        })
    }

    pub(crate) fn supply_plan(&self) -> Result<SupplyPlan, String> {
        let board = self.supply.as_ref().ok_or("start a supply trial first")?;
        if self.lanes.iter().any(|l| l.delivery.is_some()) {
            return Err("cannot export supplies until all crews are home".into());
        }
        if board.production.iter().any(|j| j.batch.is_some()) {
            return Err("cannot export a supply plan during a production batch".into());
        }
        Ok(SupplyPlan {
            right_of_way: board.right_of_way,
            fair: board.fair,
            feeds: board.unfed.as_ref().is_some_and(BTreeMap::is_empty),
            production: board.production.iter().map(|j| j.process.clone()).collect(),
            crews: (self.lanes.iter().filter(|l| !l.stays()))
                .map(|l| Crew {
                    home: l.flow.from.clone(),
                    count: l.flow.count,
                })
                .collect(),
            // Without the empty bins that only an ended need had a use for.
            stock: (board.stock.iter().enumerate())
                .filter(|&(i, _)| board.works(i) || board.used_up(i))
                .map(|(_, bin)| bin.clone())
                .collect(),
            kept: self.spare(),
            needs: (board.needs.iter())
                .filter(|n| board.eats(n).next().is_some())
                .map(|n| Need {
                    site: n.site.clone(),
                    good: n.good.clone(),
                    schedule: n.schedule,
                    keeps: n.keeps,
                })
                .collect(),
            requests: (board.requests.iter())
                .filter(|r| !r.closed)
                .map(|r| Demand {
                    units: r.unclaimed,
                    ..r.demand.clone()
                })
                .collect(),
        })
    }

    pub(super) fn dispatch(&mut self, tick: u64, rule: &mut Dispatcher) -> Result<(), Refusal> {
        #[cfg(feature = "luau-dispatch")]
        let mut asked = false;
        #[cfg(feature = "luau-dispatch")]
        if let Dispatcher::Luau(script) = rule {
            script.begin_loads();
        }
        #[cfg(test)]
        let refuse = self.supply.as_ref().unwrap().refuse_crew;
        self.dispatch_with(tick, |row| {
            #[cfg(test)]
            if Some(row.crew) == refuse {
                return Err("rule refused".into());
            }
            match rule {
                #[cfg(feature = "luau-dispatch")]
                Dispatcher::Luau(script) if script.loads() => {
                    asked = true;
                    script.decide(row)
                }
                _ => Ok(native_load(row)),
            }
        })?;
        #[cfg(feature = "luau-dispatch")]
        if let Dispatcher::Luau(script) = rule
            && asked
        {
            script.decided = true;
            self.supply.as_mut().expect("supply trial").scripted = true;
        }
        Ok(())
    }

    fn hands(&self) -> Vec<u16> {
        let mut people = self.agents.as_slice();
        (self.lanes.iter())
            .map(|l| l.hands(people.split_off(..usize::from(l.flow.count)).unwrap()))
            .collect()
    }

    fn arrival(&self, request: usize, units: u32) -> News {
        let board = self.supply.as_ref().expect("supply trial");
        let demand = &board.requests[request].demand;
        News::Arrival(Arrival {
            tick: self.tick,
            request,
            site: demand.to.clone(),
            good: demand.good.clone(),
            units,
            serves: board.serves(request),
        })
    }

    /// What the last tick brought that a script may want to hear.
    pub(crate) fn news(&self) -> impl Iterator<Item = News> {
        let arrived = self.supply.iter().flat_map(|board| &board.arrived);
        let arrived = arrived.map(|&(request, units)| self.arrival(request, units));
        self.unmet().map(News::UnmetNeed).chain(arrived)
    }

    fn dispatch_with(
        &mut self,
        tick: u64,
        mut rule: impl FnMut(&Job<'_>) -> Result<u32, Reason>,
    ) -> Result<(), Refusal> {
        let board = self.supply.as_ref().expect("supply trial");
        if !board.wake && board.next_due != Some(tick) && board.next_need != Some(tick) {
            return Ok(());
        }
        let mut people = self.agents.as_slice();
        let present: ArrayVec<u16, MAX_FLOWS> = (self.lanes.iter())
            .map(|l| l.hands(people.split_off(..usize::from(l.flow.count)).unwrap()))
            .collect();
        let mut candidate = Candidate::new(board);
        candidate.produce(tick, board, &present);
        let mut loads = [None; MAX_FLOWS];
        let crews = self.lanes.iter().zip(&present).take(board.choices.len());
        for (crew, (lane, &hands)) in crews.enumerate() {
            // An outbound tail only turns; a returning tail can reload now.
            if hands == 0
                || lane.arrived != lane.active
                || (lane.delivery.is_some() && !lane.returning)
                || (lane.ready_at != 0 && tick <= lane.ready_at)
            {
                continue;
            }
            if let Some((id, claim)) = board
                .choose_load(crew, hands, &candidate, &mut rule)
                .map_err(|reason| Refusal { crew, reason })?
            {
                candidate.free[board.requests[id].source] -= claim;
                candidate.unclaimed[id] -= claim;
                loads[crew] = Some((id, claim));
            }
        }

        // No more rule calls. Publish production and claims before any
        // crew turns, reroutes or receives a ticket.
        let board = self.supply.as_mut().expect("supply trial");
        candidate.publish(tick, board, &self.agents);
        let mut offset = 0;
        let mut rerouted = false;
        let mut changed = false;
        for (index, lane) in self.lanes.iter_mut().enumerate() {
            let n = usize::from(lane.flow.count);
            let people = &mut self.agents[offset..offset + n];
            offset += n;
            if lane.arrived != lane.active {
                continue;
            }
            if lane.delivery.is_some() {
                changed = true;
                self.arrived -= usize::from(lane.arrived);
                if !lane.returning {
                    lane.turn(people, tick, &mut self.distance);
                    continue;
                }
                // The tail is home. Only now is this crew available again.
                lane.active = 0;
                lane.turn(people, tick, &mut self.distance);
                lane.manifest = None;
                lane.delivery = None;
            }
            let Some((id, claim)) = loads[index] else {
                continue;
            };
            changed = true;
            rerouted |= lane.assign(id, &board.requests[id], claim);
            lane.restart(people, tick);
            self.custody
                .as_mut()
                .expect("supply trial")
                .reserve(tick, id, offset - n, people);
        }
        if rerouted {
            self.districts.partition(&self.lanes);
        }
        if changed && board.right_of_way {
            super::priority::admit(&mut self.lanes, &self.agents, Some(tick));
        }
        // A refused load must not consume the pending dispatch wake.
        board.wake = false;
        Ok(())
    }
}

impl Supply {
    /// Whether no older piece of work still wants what this order brings to
    /// one. Shared out between them, the last units would let none stand.
    fn next_in_line(&self, order: usize, unclaimed: &[u32]) -> bool {
        let Some(work) = self.works.iter().position(|b| b.requests.contains(&order)) else {
            return true;
        };
        let source = self.requests[order].source;
        (self.works[..work].iter().flat_map(|b| &b.requests))
            .all(|&r| unclaimed[r] == 0 || self.requests[r].source != source)
    }

    fn choose_load(
        &self,
        crew: usize,
        capacity: u16,
        candidate: &Candidate,
        mut rule: impl FnMut(&Job<'_>) -> Result<u32, Reason>,
    ) -> Result<Option<(usize, u32)>, Reason> {
        let mut eligible: ArrayVec<usize, MAX_FLOWS> = (self.choices[crew].iter().copied())
            .filter(|&id| {
                let r = &self.requests[id];
                candidate.unclaimed[id] != 0
                    && candidate.free[r.source] != 0
                    && !r.route.barred
                    && self.next_in_line(id, &candidate.unclaimed)
            })
            .collect();
        if self.fair {
            let had = |id: usize| candidate.units[id] - candidate.unclaimed[id];
            eligible.sort_unstable_by_key(|&id| (had(id), id));
        }
        let mut eligible = eligible.into_iter().peekable();
        while let Some(request) = eligible.next() {
            let r = &self.requests[request];
            let row = Job {
                crew,
                capacity,
                request,
                from: &r.demand.from,
                to: &r.demand.to,
                good: &r.demand.good,
                free: candidate.free[r.source],
                unclaimed: candidate.unclaimed[request],
                delivered: r.delivered,
                last_eligible: eligible.peek().is_none(),
            };
            let take = rule(&row)?;
            if take > row.free || take > row.unclaimed || take > u32::from(capacity) {
                return Err("load exceeds stock, demand or crew capacity".into());
            }
            if take != 0 {
                return Ok(Some((request, take)));
            }
            if row.last_eligible {
                return Err("cannot skip the last eligible request".into());
            }
        }
        Ok(None)
    }

    #[cfg(feature = "viewer")]
    pub(crate) fn bins(&self, request: usize) -> (&Stock, &Stock) {
        let r = &self.requests[request];
        (&self.stock[r.source], &self.stock[r.target])
    }

    /// Whether there is news of this tick, the last one played.
    pub(super) fn news(&self, tick: u64) -> bool {
        !self.arrived.is_empty() || self.missed_on(tick)
    }

    /// The units of a good at a site that no crew has claimed, if the plan
    /// brings it there or takes it from there.
    #[cfg(feature = "luau-dispatch")]
    pub(crate) fn held(&self, site: &str, good: &str) -> Option<u32> {
        let bin = |s: &&Stock| s.site == site && s.good == good;
        self.stock.iter().find(bin).map(|s| s.units)
    }

    /// What the goods of a request are for, by what its site does with them.
    fn serves(&self, request: usize) -> Serves {
        let r = &self.requests[request];
        if self.for_work(request) {
            Serves::Work
        } else if self.used_up(r.target) {
            Serves::Need
        } else if (self.production.iter()).any(|p| p.inputs.contains(&r.target)) {
            Serves::Batch
        } else {
            Serves::Stock
        }
    }

    fn for_work(&self, request: usize) -> bool {
        self.works.iter().any(|b| b.requests.contains(&request))
    }

    /// How many units came for a piece of work, used by now or not.
    #[cfg(any(feature = "viewer", feature = "luau-dispatch"))]
    pub(crate) fn came_for(&self, b: &super::build::Build) -> u32 {
        let came = b.requests.iter().map(|&r| self.requests[r].delivered);
        came.sum()
    }

    /// Whether more can be ordered on a request. Work has all that it needs on
    /// order from the start, and a load that is lost is brought again: more
    /// would still be on the way when the work is done.
    pub(crate) fn takes_more(&self, request: usize) -> bool {
        !self.for_work(request) && self.requests.get(request).is_some_and(|r| !r.closed)
    }

    pub(crate) fn reorder(&mut self, request: usize, units: u32) -> Result<(), String> {
        if units == 0 {
            return Err("reorder needs positive units".into());
        }
        let takes_more = self.takes_more(request);
        let r = self.requests.get_mut(request).ok_or("unknown request")?;
        if !takes_more {
            return Err(format!("{} takes no more orders", r.demand.to));
        }
        r.demand.units = r
            .demand
            .units
            .checked_add(units)
            .ok_or("too many units requested")?;
        r.unclaimed += units;
        self.wake = true;
        Ok(())
    }

    /// Tell each crew of the open orders from where it fetches, in the order
    /// they were given. One that opens again is not known to any before this,
    /// nor is any to a new crew. Whoever stays at a process fetches nothing.
    fn choose(&mut self, lanes: &[Lane]) {
        let open = |lane: &Lane| {
            (self.requests.iter().enumerate())
                .filter(|(_, r)| !lane.stays() && !r.closed && r.demand.from == lane.flow.from)
                .map(|(id, _)| id)
                .collect()
        };
        self.choices = lanes.iter().map(open).collect();
    }

    /// Hand units that nobody has claimed from one order on to another for the
    /// same place. Nothing else takes any off an open order.
    fn move_units(&mut self, from: usize, to: usize, units: u32) {
        let [a, b] = (self.requests.get_disjoint_mut([from, to])).expect("two orders");
        a.demand.units -= units;
        a.unclaimed -= units;
        b.demand.units += units;
        b.unclaimed += units;
    }

    /// Whether a request or a process takes from a bin or brings to it.
    pub(super) fn works(&self, bin: usize) -> bool {
        (self.requests.iter()).any(|r| !r.closed && (r.source == bin || r.target == bin))
            || (self.production.iter()).any(|p| p.output == bin || p.inputs.contains(&bin))
    }

    /// Whether a bin is there for work alone, which takes what it needs and no
    /// more. The rest would lie there.
    fn only_for_work(&self, bin: usize) -> bool {
        let used = |(n, r): (usize, &Request)| {
            !r.closed && (r.source == bin || r.target == bin && !self.for_work(n))
        };
        !self.used_up(bin)
            && !self
                .production
                .iter()
                .any(|p| p.output == bin || p.inputs.contains(&bin))
            && !self.requests.iter().enumerate().any(used)
    }

    pub(super) fn used_up(&self, bin: usize) -> bool {
        self.eating().any(|(_, from)| from == Some(bin))
    }

    /// Whether the delivery has to do with a site. A need that ended lets go
    /// of it.
    pub(super) fn holds(&self, site: &str) -> bool {
        (self.stock.iter().enumerate())
            .any(|(i, bin)| bin.site == site && (bin.units != 0 || self.works(i)))
            || (self.needs.iter()).any(|n| n.site == site && self.eats(n).next().is_some())
    }

    /// The order each crew that would next go to `site` goes for instead, or
    /// None if one of them has no other.
    pub(super) fn elsewhere(&self, lanes: &[Lane], site: &str) -> Option<Vec<(usize, usize)>> {
        (lanes.iter().zip(&self.choices).enumerate())
            .filter(|(_, (lane, _))| lane.flow.to == site)
            .map(|(crew, (_, ids))| {
                let to = |id: &&usize| self.requests[**id].demand.to != site;
                let open = |id: &&usize| self.requests[**id].unclaimed != 0;
                let next = (ids.iter().filter(to).find(open)).or_else(|| ids.iter().find(to));
                Some((crew, *next?))
            })
            .collect()
    }

    fn add_stock(&mut self, item: &Stock, kept: bool) -> Result<usize, String> {
        let there = (self.stock.iter())
            .position(|s| s.site == item.site && s.good == item.good)
            .filter(|&bin| kept || self.works(bin) || self.used_up(bin));
        if there.is_none() && !kept {
            return Err(format!(
                "no request, process or need uses {} at {}",
                item.good, item.site
            ));
        }
        if !kept && there.is_some_and(|bin| self.only_for_work(bin)) {
            return Err(format!("{} takes no more than it needs", item.site));
        }
        self.total = self
            .total
            .checked_add(item.units)
            .ok_or("too many stocked units")?;
        let index = there.unwrap_or_else(|| bin(&mut self.stock, &item.site, &item.good));
        self.stock[index].units += item.units;
        Ok(index)
    }

    /// One unit is lost on the way. If it was for a request, that one is to
    /// be brought again.
    pub(super) fn lose(&mut self, request: Option<usize>) {
        self.total -= 1;
        if let Some(id) = request {
            self.requests[id].unclaimed += 1;
        }
    }

    /// Somebody has one in hand again that was lost.
    pub(super) fn find(&mut self, request: Option<usize>) {
        self.total += 1;
        if let Some(id) = request {
            self.requests[id].unclaimed -= 1;
        }
    }

    /// So much of a request has come.
    pub(super) fn receive(&mut self, request: usize, n: u32) {
        let r = &mut self.requests[request];
        r.delivered += n;
        self.stock[r.target].units += n;
        self.wake = true;
        match self.arrived.iter_mut().find(|a| a.0 == request) {
            Some(came) => came.1 += n,
            None => self.arrived.push((request, n)),
        }
    }

    /// One unit is back in the bin it came out of.
    pub(super) fn put_back(&mut self, bin: usize) {
        self.stock[bin].units += 1;
        self.wake = true;
    }

    pub(super) fn settle(
        &mut self,
        lanes: &mut [Lane],
        arrivals: usize,
        progress: bool,
    ) -> TrafficStatus {
        self.arrived.clear();
        if arrivals != 0 {
            // Only the delta is new inventory. Arrived carriers can wait
            // many ticks for the rest of the crew to reach this door.
            self.wake = true;
            for l in lanes.iter_mut().filter(|l| !l.returning && l.arrived != 0) {
                let d = l.delivery.as_mut().expect("outbound assignment");
                let n = u32::from(l.arrived - d.credited);
                d.credited = l.arrived;
                if n != 0 {
                    self.receive(d.request, n);
                }
            }
        }
        if progress || self.next_due.is_some() {
            return TrafficStatus::Running;
        }
        if lanes.iter().any(|l| l.delivery.is_some()) {
            return TrafficStatus::Stalled;
        }
        if self.requests.iter().any(|r| r.unclaimed != 0)
            || self.production.iter().any(|p| p.asked != 0)
        {
            TrafficStatus::Shortage
        } else {
            TrafficStatus::Complete
        }
    }

    pub(super) fn totals(&self, lanes: &[Lane]) -> SupplyTotals {
        let mut s = SupplyTotals::default();
        for l in lanes.iter().filter(|l| !l.stays()) {
            s.idle += usize::from(l.flow.count - l.active);
            s.yielding_crews += usize::from(l.waits());
            if let Some(m) = &l.manifest {
                s.carried += m.carried;
                s.reserved += m.at_source;
            }
        }
        let found = self.lost.iter().filter(|l| l.carried()).count();
        s.carried += found as u32;
        s.lost = self.lost.iter().filter(|l| l.out()).count() - found;
        s.available = self.stock.iter().map(|b| b.units).sum();
        for job in &self.production {
            s.processing += usize::from(job.batch.is_some());
            let started = u64::from(job.finished) + u64::from(job.batch.is_some());
            s.consumed += started
                * job
                    .process
                    .inputs
                    .iter()
                    .map(|a| u64::from(a.units))
                    .sum::<u64>();
            s.produced += u64::from(job.finished) * u64::from(job.process.output.units);
        }
        s.consumed += self.needs.iter().map(|n| n.used).sum::<u64>();
        let built = (self.works.iter()).filter(|b| b.used_goods());
        let units = built
            .flat_map(|b| &b.takes.goods)
            .map(|a| u64::from(a.units));
        s.consumed += units.sum::<u64>();
        for r in &self.requests {
            s.delivered += u64::from(r.delivered);
            s.unclaimed += u64::from(r.unclaimed);
        }
        debug_assert_eq!(s.available + s.carried + s.reserved, self.total);
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Command, Session};

    fn ready() -> (crate::World, Traffic) {
        let mut scene = include_str!("../../scenes/supply.jsonl").lines();
        let mut s = Session::default();
        s.execute(serde_json::from_str(scene.next().unwrap()).unwrap())
            .unwrap();
        let Command::Supply { mut plan } = serde_json::from_str(scene.next().unwrap()).unwrap()
        else {
            unreachable!()
        };
        // Start empty so the first decision is ours: capacity 3, demands 2 and 5.
        let stock = std::mem::take(&mut plan.stock);
        // The last eligible request need not be the last one on the board.
        plan.requests.push(Demand {
            units: 0,
            ..plan.requests[0].clone()
        });
        let mut t = Traffic::supply(&mut s, plan).unwrap();
        for item in stock {
            t.restock(item, false).unwrap();
        }
        (s.world, t)
    }

    #[test]
    fn skip_first_and_take_a_partial_load() {
        let (_, mut t) = ready();
        t.dispatch_with(t.tick, |row| {
            if row.request == 0 {
                assert!(!row.last_eligible);
                return Ok(0);
            }
            assert_eq!(
                *row,
                Job {
                    crew: 0,
                    capacity: 3,
                    request: 1,
                    from: "mill",
                    to: "bakery",
                    good: "grain",
                    free: 5,
                    unclaimed: 5,
                    delivered: 0,
                    last_eligible: true,
                }
            );
            Ok(2)
        })
        .unwrap();
        let b = t.supply.unwrap();
        assert_eq!((b.stock[0].units, b.requests[0].unclaimed), (1, 2));
        assert_eq!((b.stock[2].units, b.requests[1].unclaimed), (3, 3));
        assert_eq!(t.lanes[0].delivery.as_ref().unwrap().request, 1);
        assert_eq!(t.lanes[0].active, 2);
    }

    #[test]
    fn refused_dispatch_is_atomic_with_production_due() {
        use crate::{Reply, traffic::allocations::ALLOCATIONS};
        use serde_json::{json, to_vec};

        let mut s = Session::default();
        let map = include_str!("../../scenes/supply.jsonl")
            .lines()
            .next()
            .unwrap();
        s.execute(serde_json::from_str(map).unwrap()).unwrap();
        for (crews, failing, decision, message) in [
            (
                2,
                1,
                Ok(2),
                "crew 1: load exceeds stock, demand or crew capacity",
            ),
            (2, 1, Ok(0), "crew 1: cannot skip the last eligible request"),
            (2, 1, Err("rule refused"), "crew 1: rule refused"),
            (2, 0, Err("rule refused"), "crew 0: rule refused"),
            (3, 2, Err("rule failed"), "crew 2: rule failed"),
        ] {
            // At tick 0 the mill consumes the only log. Tick 1 publishes three
            // planks and consumes the restock before either crew can claim it.
            let plan = serde_json::from_value(json!({
                "crews":vec![json!({"home":"mill","count":1});crews],
                "stock":[{"site":"mill","good":"log","units":1}],
                "requests":[{"from":"mill","to":"store","good":"log","units":1},
                            {"from":"mill","to":"bakery","good":"plank","units":6}],
                "production":[{"site":"mill","inputs":[{"good":"log","units":1}],
                               "output":{"good":"plank","units":3},"batches":2,"ticks":1}]
            }))
            .unwrap();
            let mut control = Traffic::supply(&mut s, plan).unwrap();
            control
                .restock(
                    Stock {
                        site: "mill".into(),
                        good: "log".into(),
                        units: 1,
                    },
                    false,
                )
                .unwrap();
            // Same boundary as run_ticks, before dispatch or movement.
            control.tick += 1;
            assert_eq!(control.supply.as_ref().unwrap().next_due, Some(1));
            let mut t = control.clone();
            let before = ALLOCATIONS.get();
            let refusal = t
                .dispatch_with(t.tick, |row| {
                    let left = 3 - row.crew as u32;
                    assert_eq!((row.request, row.free, row.unclaimed), (1, left, left + 3));
                    if row.crew == failing {
                        decision.map_err(Reason::from)
                    } else {
                        Ok(native_load(row))
                    }
                })
                .unwrap_err();
            assert_eq!(ALLOCATIONS.get(), before);
            assert_eq!(refusal.to_string(), message);
            let trace = |trial: &Traffic| trial.custody.as_ref().unwrap().trace_bytes();
            let original_trace = trace(&control);
            assert_eq!(trace(&t), original_trace);
            let bytes = |trial: &Traffic| {
                let fp = Reply::Fingerprint(trial.fingerprint(&s.world));
                to_vec(&(Reply::Traffic(trial), fp)).unwrap()
            };
            assert!(bytes(&t) == bytes(&control), "traffic or fingerprint drift");
            t.assert_same_state(&control);

            // An explicit retry at the same tick must publish exactly once.
            t.dispatch(t.tick, &mut Dispatcher::Native).unwrap();
            control
                .dispatch(control.tick, &mut Dispatcher::Native)
                .unwrap();
            t.assert_same_state(&control);
            assert_ne!(trace(&t), original_trace);
            let board = t.supply.as_ref().unwrap();
            assert_eq!(board.production[0].finished, 1);
            assert_eq!(board.next_due, Some(2));
            // One three-plank batch remains. Both logs have been consumed;
            // the first three planks count even when reserved by a crew.
            assert_eq!(board.pending_output, 3);
            assert_eq!(board.total, 3);
            assert_eq!(board.requests[1].unclaimed, 6 - crews as u32);
            assert_eq!(board.totals(&t.lanes).reserved, crews as u32);
        }
    }

    #[test]
    fn refused_reload_leaves_the_returning_tail_home() {
        let mut s = Session::default();
        for line in include_str!("../../tests/dispatch/working-street.jsonl")
            .lines()
            .take(4)
        {
            let mut command = serde_json::from_str(line).unwrap();
            if let Command::Supply { plan } = &mut command {
                // Both carriers take the first trip; one unit remains for the retry.
                // The mill has one of the four, so that no more is ordered.
                plan.requests[0].units = 3;
                plan.stock.push(Stock {
                    site: "mill".into(),
                    good: "grain".into(),
                    units: 1,
                });
            }
            s.execute(command).unwrap();
        }
        let mut t = s.traffic().unwrap().clone();
        t.advance(2227).unwrap();
        assert!(t.lanes[0].returning);
        t.tick += 1;
        let control = t.clone();
        let refusal = t
            .dispatch_with(t.tick, |_| Err("refused".into()))
            .unwrap_err();
        assert_eq!(refusal.to_string(), "crew 0: refused");
        t.assert_same_state(&control);

        t.dispatch(t.tick, &mut Dispatcher::Native).unwrap();
        let lane = &t.lanes[0];
        assert!(!lane.returning);
        assert_eq!((lane.started_at, lane.arrived, lane.active), (2228, 0, 1));
        assert_eq!(lane.delivery.as_ref().unwrap().request, 0);
        assert_eq!(lane.manifest.as_ref().unwrap().at_source, 1);
        t.custody
            .as_ref()
            .unwrap()
            .assert_single_reservation(2228, 0, 0, 2);
    }

    #[test]
    fn invalid_load_never_reserves_or_assigns() {
        let (world, mut t) = ready();
        let reject = |mut trial: Traffic, rule: fn(&Job<'_>) -> u32| {
            let before = trial.clone();
            assert!(
                trial
                    .dispatch_with(trial.tick, |row| Ok(rule(row)))
                    .is_err()
            );
            assert_eq!(
                trial.fingerprint(&world).sections,
                before.fingerprint(&world).sections
            );
            let board = trial.supply.unwrap();
            let original = before.supply.unwrap();
            assert_eq!(board.stock, original.stock);
            assert_eq!(board.requests, original.requests);
            assert_eq!(trial.lanes, before.lanes);
            assert_eq!(trial.agents, before.agents);
        };
        reject(t.clone(), |_| 2); // only one timber
        reject(t.clone(), |r| if r.request == 0 { 0 } else { 4 }); // capacity
        reject(t.clone(), |_| 0); // last eligible
        t.restock(
            Stock {
                site: "mill".into(),
                good: "timber".into(),
                units: 2,
            },
            false,
        )
        .unwrap();
        reject(t, |_| 3); // only two timber requested
    }
}
