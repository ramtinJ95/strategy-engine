//! Who lives in the valley. A person is registered once, under the site
//! they first belonged to, and keeps that id for good: it says where they
//! were registered, never where they live or work now. The register is the
//! truth about a person who exists. Housing is capacity: whoever has no home
//! moves into a free place before anyone new is registered for it.
use crate::{
    Kind, Role,
    fingerprint::{Canonical, Section},
    generate::Stream,
    harm::Condition,
    kit::villagers::Heals,
    motion::End,
    state::state,
};
use glam::{DVec2, DVec3, Vec3Swizzles};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashSet},
    fmt,
    str::FromStr,
    sync::{Arc, LazyLock},
};

/// What people can be called. A placeholder: the game brings its own.
static NAMES: LazyLock<Vec<String>> = LazyLock::new(|| {
    names(include_str!("../assets/names.json")).unwrap_or_else(|e| panic!("assets/names.json: {e}"))
});

fn names(json: &str) -> Result<Vec<String>, String> {
    let names: Vec<String> = serde_json::from_str(json).map_err(|e| e.to_string())?;
    let mut seen = HashSet::new();
    if let Some(bad) = (names.iter()).find(|n| n.is_empty() || n.trim() != *n || !seen.insert(*n)) {
        return Err(format!("{bad:?} is blank, padded or there twice"));
    }
    (!names.is_empty())
        .then_some(names)
        .ok_or_else(|| "nobody can be named from an empty list".into())
}

/// `plot4.2`: the second person registered under plot4. `stranger#1`: the
/// first stranger put on the ground, under no site. No site id holds a dot or
/// a hash, so none of them ever reads as another.
#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(try_from = "String", into = "String")]
pub struct PersonId {
    origin: Origin,
    n: u16,
}

/// What someone was registered under.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Origin {
    Site(Arc<str>),
    Kind(Kind),
}

impl PersonId {
    /// A number that goes with them for good, to pick their clothes by.
    pub(crate) fn look(&self) -> usize {
        match &self.origin {
            // The first few of every house would all look the same.
            Origin::Site(site) => (site.bytes()).fold(usize::from(self.n), |sum, b| {
                sum.wrapping_mul(31).wrapping_add(b.into())
            }),
            Origin::Kind(_) => self.n.into(),
        }
    }

    /// Whether this building is why they are in the valley.
    pub(crate) fn came_with(&self, building: &str) -> bool {
        matches!(&self.origin, Origin::Site(site) if **site == *building)
    }

    fn new(site: &str, n: u16) -> Self {
        Self {
            origin: Origin::Site(site.into()),
            n,
        }
    }
}

impl fmt::Display for PersonId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.origin {
            Origin::Site(site) => write!(f, "{site}.{}", self.n),
            Origin::Kind(kind) => write!(f, "{kind}#{}", self.n),
        }
    }
}

impl FromStr for PersonId {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, String> {
        let parts = if let Some((kind, n)) = s.rsplit_once('#') {
            (kind.parse().ok().zip(n.parse().ok())).map(|(kind, n)| Self {
                origin: Origin::Kind(kind),
                n,
            })
        } else {
            s.rsplit_once('.').and_then(|(site, n)| {
                crate::validate_id(site).ok()?;
                Some(Self::new(site, n.parse().ok()?))
            })
        };
        // One spelling each: no plus sign or leading zero.
        parts
            .filter(|id| id.n > 0 && id.to_string() == s)
            .ok_or_else(|| format!("{s} is not a person: expected an id like plot4.2"))
    }
}

impl TryFrom<String> for PersonId {
    type Error = String;

    fn try_from(s: String) -> Result<Self, String> {
        s.parse()
    }
}

impl From<PersonId> for String {
    fn from(id: PersonId) -> Self {
        id.to_string()
    }
}

impl Canonical for PersonId {
    fn feed(&self, out: &mut Section) {
        match &self.origin {
            Origin::Site(site) => site.as_ref().feed(out),
            Origin::Kind(kind) => format!("#{kind}").feed(out),
        }
        self.n.feed(out);
    }
}

/// What someone's work is: at which site, and what they make there.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Job {
    pub site: String,
    /// The good a process there turns out. None for whoever carries.
    pub makes: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Person {
    /// What they are, for good.
    pub kind: Kind,
    /// What everyone calls them, given once when they are registered. A
    /// command that renames someone would set this and nothing else.
    pub name: String,
    pub home: Option<String>,
    pub work: Option<Job>,
    /// Where they are if it is not indoors at home. A trial that runs knows
    /// better where they are by now.
    pub out: Option<Out>,
    /// The harm done to them. Whoever has taken all that their kind takes has
    /// fallen, and lies where `out` says.
    pub hurt: u32,
    /// Who struck them last.
    pub struck_by: Option<PersonId>,
    /// How they lie once they have fallen.
    pub lies: Option<Box<Fallen>>,
}

/// Where someone is, and where they are on their way to.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Out {
    pub at: End,
    pub to: Option<Place>,
    /// The group they are of, if they were ordered with others.
    pub called: Option<Called>,
    /// Nothing holds them there, see [`crate::traffic::Agent::free`].
    pub free: bool,
}

impl Out {
    pub(crate) fn at(at: End) -> Self {
        Self {
            at,
            to: None,
            called: None,
            free: false,
        }
    }

    /// None behind a door.
    pub(crate) fn point(&self) -> Option<DVec2> {
        match self.at {
            End::Beside { side: at, .. } | End::At(at) | End::Here(at) => Some(at),
            End::Door(_) => None,
        }
    }
}

impl Person {
    pub(crate) fn condition(&self) -> Condition {
        Condition::after(self.hurt, self.kind.takes())
    }

    /// Whether they lie on the ground. They keep their name, their house and
    /// what their work was, and nobody counts on them for it.
    pub(crate) fn fallen(&self) -> bool {
        self.condition().spent()
    }
}

/// Where someone is: inside a building, or out on the ground.
#[derive(Clone, Debug, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum At {
    Site(String),
    Ground([f64; 2]),
}

impl At {
    pub(crate) fn ground(p: DVec3) -> Self {
        Self::Ground([p.x, p.z])
    }

    /// Whether this is inside somebody's own house. The one answer to that.
    pub(crate) fn is_home(&self, home: Option<&str>) -> bool {
        matches!(self, Self::Site(site) if home == Some(site))
    }
}

/// One line of the census.
#[derive(Clone, Debug, JsonSchema, PartialEq, Serialize)]
pub struct Listed {
    pub id: PersonId,
    pub kind: Kind,
    pub name: String,
    /// Null for hands who found no house.
    pub home: Option<String>,
    pub work: Option<String>,
    /// The good they make there, unless they carry.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub makes: Option<String>,
    pub at: At,
    /// Null for whoever is whole.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub condition: Option<Condition>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub struck_by: Option<PersonId>,
}

impl Listed {
    #[cfg(feature = "viewer")]
    pub(crate) fn fallen(&self) -> bool {
        self.condition.is_some_and(Condition::spent)
    }
}

/// Where someone lived and worked before an edit.
#[derive(Clone, Debug, Default, PartialEq)]
struct Was {
    home: Option<String>,
    work: Option<Job>,
}

/// Everyone a layout edit changed, as they were. None is someone it
/// registered. The edit it belongs to keeps it, so whatever can be undone in
/// the layout can be undone here.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Moved(BTreeMap<PersonId, Option<Was>>);

impl Moved {
    /// Crews were hired since: an undo gives nobody their old work back.
    pub(crate) fn forget_work(&mut self) {
        (self.0.values_mut().flatten()).for_each(|was| was.work = None);
    }
}

// What a person keeps of a delivery: where they were sent, the group
// that called them, and how they lie if they fell.
/// A place as the player names it.
#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Place {
    /// By the door of a building.
    Site(String),
    /// A point of the ground, [x,z]: beside the road if there is one.
    #[serde(alias = "road")]
    Ground([f64; 2]),
}

/// What makes someone one of a group.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub(crate) struct Called {
    pub group: u16,
    /// Where someone was before the group's first order who has neither work
    /// nor a place of their own to go to after it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub left: Option<End>,
    /// They were off the job before it.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub was_off: bool,
}

crate::state::state!(Called { kept: group, left, was_off; });

/// How somebody lies who fell, in this delivery and after it. They are in
/// nobody's way.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Fallen {
    pub at: DVec3,
    pub(crate) facing: DVec3,
    /// What their clothes are picked by.
    pub(crate) look: usize,
    /// The good they carried, which lies beside them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub load: Option<String>,
    /// What the next delivery has to know of it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) known: Option<Known>,
}

/// Where a load came from, and where it was to go.
#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Bound {
    pub from: String,
    pub to: String,
}

/// What there is to know of a load wherever it lies, in any delivery.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Known {
    /// Whom it fell from first, which is its name.
    pub load: PersonId,
    pub bound: Option<Bound>,
    /// Where somebody set it down. None if it lies beside this body.
    pub at: Option<DVec3>,
}

state!(plain Place, Fallen, Bound);

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct People(BTreeMap<PersonId, Person>);

state!(Job { kept: site, makes; });
state!(Person { kept: kind, name, home, work, out, hurt, struck_by, lies; });
state!(Out { kept: at, to, called, free = false; });
state!(Was { kept: home, work; });
state!(around Moved, People);
state!(plain PersonId);

impl People {
    /// What is ordered when work starts for all who live in a building.
    pub(crate) fn asked(&self) -> crate::roles::Asked<'_> {
        let mut all = crate::roles::Asked::new();
        for (_, p) in self.iter().filter(|(_, p)| !p.fallen()) {
            let Some(home) = &p.home else { continue };
            crate::roles::ask(&mut all, home, p.kind, 1);
        }
        all
    }

    pub(crate) fn get(&self, id: &PersonId) -> Option<&Person> {
        self.0.get(id)
    }

    /// Everyone there is, by id.
    pub(crate) fn iter(&self) -> impl Iterator<Item = (&PersonId, &Person)> {
        self.0.iter()
    }

    /// Somebody new of a kind, who stands here. `seed` is for their name.
    pub(crate) fn put(&mut self, kind: Kind, at: End, seed: u32) -> PersonId {
        let origin = Origin::Kind(kind);
        let id = (1..)
            .map(|n| PersonId {
                origin: origin.clone(),
                n,
            })
            .find(|id| !self.0.contains_key(id))
            .expect("fewer people than numbers");
        self.register(&id, seed).out = Some(Out::at(at));
        id
    }

    /// One of a kind to try a script on, whose id is nobody's here.
    #[cfg(feature = "luau-dispatch")]
    pub(crate) fn imagine(&mut self, kind: Kind) -> PersonId {
        let origin = Origin::Kind(kind);
        let id = PersonId {
            origin,
            n: u16::MAX,
        };
        self.register(&id, 0).out = Some(Out::at(End::At(DVec2::ZERO)));
        id
    }

    /// Everyone who is not indoors at home, by id.
    pub(crate) fn out(&self) -> impl Iterator<Item = (&PersonId, Kind, &Out)> {
        (self.0.iter()).filter_map(|(id, p)| Some((id, p.kind, p.out.as_ref()?)))
    }

    /// Everyone has come this far. None is indoors at home.
    pub(crate) fn note(&mut self, out: impl Fn(&PersonId) -> Option<Out>) {
        self.0.iter_mut().for_each(|(id, p)| p.out = out(id));
    }

    /// Where everyone lives who has a house.
    pub(crate) fn homes(&self) -> BTreeMap<PersonId, String> {
        (self.0.iter())
            .filter_map(|(id, p)| Some((id.clone(), p.home.clone()?)))
            .collect()
    }

    /// While nobody has a seat: whoever had one of these houses and has none
    /// now stands where its `door` was, and whoever has one is in it.
    pub(crate) fn turn_out(
        &mut self,
        had: &BTreeMap<PersonId, String>,
        door: impl Fn(&str) -> Option<DVec2>,
    ) {
        for (id, p) in &mut self.0 {
            if p.home.is_some() {
                p.out = None;
            } else if let Some(at) = had.get(id).and_then(|house| door(house)) {
                p.out = Some(Out {
                    free: true,
                    ..Out::at(End::Here(at))
                });
            }
        }
    }

    /// Whether someone can be taken away again: only who was put on the
    /// ground, and has neither house nor work here by now. Whoever came with a
    /// house or for work is one of the valley's people, also without either.
    pub(crate) fn can_leave(&self, id: &PersonId) -> Result<(), String> {
        match self.get(id) {
            None => Err(format!("nobody here is {id}")),
            Some(p) if p.home.is_some() => Err(format!("{id} lives here")),
            Some(p) if p.work.is_some() => Err(format!("{id} works here")),
            Some(p) if matches!(id.origin, Origin::Site(_)) => {
                Err(format!("{} is one of the people here", p.name))
            }
            Some(_) => Ok(()),
        }
    }

    /// Harm to someone here, and what it leaves of them.
    pub(crate) fn hurt(&mut self, id: &PersonId, harm: u32, by: PersonId) -> Condition {
        let person = self.0.get_mut(id).expect("someone here");
        person.hurt = person.hurt.saturating_add(harm);
        person.struck_by = Some(by);
        person.condition()
    }

    /// Everyone who is hurt and gets better by themselves, with how.
    pub(crate) fn mending(&self) -> impl Iterator<Item = (&PersonId, &'static Heals)> {
        (self.0.iter())
            .filter(|(_, p)| p.hurt > 0 && !p.fallen())
            .filter_map(|(id, p)| Some((id, p.kind.heals()?)))
    }

    /// So much of the harm to someone is gone. Nobody struck whoever is whole.
    pub(crate) fn heal(&mut self, id: &PersonId, harm: u32) {
        let person = self.0.get_mut(id).expect("someone here");
        person.hurt = person.hurt.saturating_sub(harm);
        if person.hurt == 0 {
            person.struck_by = None;
        }
    }

    /// They lie there from now on, whatever is delivered.
    pub(crate) fn lay(&mut self, id: &PersonId, fallen: &Fallen, called: Option<Called>) {
        let person = self.0.get_mut(id).expect("someone here");
        person.out = Some(Out {
            called,
            ..Out::at(End::Here(fallen.at.xz()))
        });
        person.lies = Some(Box::new(fallen.clone()));
    }

    /// They lie as the delivery has them, if they fell.
    pub(crate) fn lie_as(&mut self, id: &PersonId, fallen: Option<&Fallen>) {
        self.0.get_mut(id).expect("someone here").lies = fallen.cloned().map(Box::new);
    }

    /// The delivery gave somebody a job. Whoever had it and fell keeps the name
    /// of the work they had.
    pub(crate) fn job_given(&mut self, who: &PersonId, job: Job, instead_of: Option<&PersonId>) {
        let loses = instead_of.filter(|id| self.get(id).is_some_and(|p| !p.fallen()));
        if let Some(id) = loses {
            self.let_go(id);
        }
        self.employ(who, job);
    }

    /// They have this job from now on, wherever they were before.
    pub(crate) fn employ(&mut self, id: &PersonId, job: Job) {
        let person = self.0.get_mut(id).expect("someone here");
        (person.work, person.out) = (Some(job), None);
    }

    /// Somebody else has their job.
    fn let_go(&mut self, id: &PersonId) {
        self.0.get_mut(id).expect("someone here").work = None;
    }

    /// As if they had never been put here.
    pub(crate) fn remove(&mut self, id: &PersonId) {
        self.0.remove(id);
    }

    /// Everyone is where the other register has them on the ground.
    pub(crate) fn note_as_in(&mut self, other: &Self) {
        for (id, person) in &mut self.0 {
            person.out = other.get(id).and_then(|p| p.out.clone());
        }
    }

    /// The one answer to what a person is called.
    pub(crate) fn name(&self, id: &PersonId) -> Option<&str> {
        self.0.get(id).map(|p| p.name.as_str())
    }

    /// What everyone registered is called and what they are, also whoever
    /// is away by now: news of them, or that they told, outlasts their stay.
    pub(crate) fn called(&self, id: &PersonId) -> Result<(&str, Kind), String> {
        let known = self.0.get(id).map(|p| (p.name.as_str(), p.kind));
        known.ok_or_else(|| format!("nobody is known as {id}"))
    }

    /// A name for someone new from `list`. The seed and their id say where
    /// in it to start, and the first name that nobody registered has is
    /// theirs, so nobody is ever renamed for them. Once every name is given
    /// the list goes round again as "Alda 2", then "Alda 3".
    fn pick(&self, list: &[String], id: &PersonId, seed: u32) -> String {
        let taken: HashSet<&str> = self.0.values().map(|p| p.name.as_str()).collect();
        let start = Stream::named(seed, &id.to_string()).pick(list.len() as u32) as usize;
        (start..)
            .map(
                |at| match ((at - start) / list.len(), &list[at % list.len()]) {
                    (0, name) => name.clone(),
                    (round, name) => format!("{name} {}", round + 1),
                },
            )
            .find(|name| !taken.contains(name.as_str()))
            .expect("more rounds than people")
    }

    /// The record of a person, made and named if they are new.
    fn register(&mut self, id: &PersonId, seed: u32) -> &mut Person {
        if !self.0.contains_key(id) {
            let person = Person {
                kind: match id.origin {
                    Origin::Kind(kind) => kind,
                    Origin::Site(_) => Kind::default(),
                },
                name: self.pick(&NAMES, id, seed),
                home: None,
                work: None,
                out: None,
                hurt: 0,
                struck_by: None,
                lies: None,
            };
            self.0.insert(id.clone(), person);
        }
        self.0.get_mut(id).expect("registered")
    }

    /// What everyone registered is called.
    pub(crate) fn names(&self) -> BTreeMap<&PersonId, &str> {
        (self.0.iter())
            .map(|(id, p)| (id, p.name.as_str()))
            .collect()
    }

    /// Follow the layout: `sites` holds every building and how many people
    /// it has room for. Whoever loses their house keeps their work, and the
    /// other way round. Free places go to those without a home, whoever
    /// works before whoever is away, and then to new people. `seed` is the
    /// valley's, for their names.
    pub(crate) fn settle(&mut self, sites: &BTreeMap<&str, u16>, seed: u32) {
        let mut living: BTreeMap<String, u16> = BTreeMap::new();
        for person in self.0.values_mut() {
            (person.work).take_if(|job| !sites.contains_key(job.site.as_str()));
            (person.home).take_if(|site| sites.get(site.as_str()).is_none_or(|&n| n == 0));
            if let Some(home) = &person.home {
                *living.entry(home.clone()).or_default() += 1;
            }
        }
        let homeless = |works: bool| {
            (self.0.iter())
                .filter(move |(_, p)| p.home.is_none() && p.work.is_some() == works)
                .filter(|(_, p)| p.kind.lives_in_houses() && !p.fallen())
                .map(|(id, _)| id.clone())
        };
        let mut waiting = (homeless(true).chain(homeless(false)))
            .collect::<Vec<_>>()
            .into_iter();
        for (&site, &size) in sites {
            for _ in living.get(site).copied().unwrap_or(0)..size {
                let id = waiting.next().unwrap_or_else(|| {
                    (1..)
                        .map(|n| PersonId::new(site, n))
                        .find(|id| !self.0.contains_key(id))
                        .expect("fewer people than numbers")
                });
                self.register(&id, seed).home = Some(site.into());
            }
        }
    }

    /// Whoever had work at a building whose new role has no such work has
    /// none.
    fn lapse(&mut self, refitted: &[(&str, Role)]) {
        for person in self.0.values_mut() {
            (person.work).take_if(|job| {
                let mut now = refitted.iter().filter(|(site, _)| *site == job.site);
                now.any(|(_, role)| !role.employs(job.makes.as_deref()))
            });
        }
    }

    /// Settle after a layout edit, and say what `undo` needs to take it
    /// back. `refitted` are the buildings it gave another role.
    pub(crate) fn edit(
        &mut self,
        sites: &BTreeMap<&str, u16>,
        refitted: &[(&str, Role)],
        seed: u32,
    ) -> Moved {
        let mut before = self.0.clone();
        self.lapse(refitted);
        self.settle(sites, seed);
        let moved = (self.0.iter())
            .map(|(id, now)| (id, now, before.remove(id)))
            .filter(|(_, now, was)| was.as_ref() != Some(now))
            .map(|(id, _, was)| {
                let was = was.map(|Person { home, work, .. }| Was { home, work });
                (id.clone(), was)
            });
        Moved(moved.collect())
    }

    /// Take the last edit back: everyone lives where they lived before it.
    /// Work given since then stays, and so does whoever has it, unless the
    /// building was for that work only since the edit. So does whoever is not
    /// at `leisure` right now.
    pub(crate) fn undo(
        &mut self,
        moved: Moved,
        sites: &BTreeMap<&str, u16>,
        refitted: &[(&str, Role)],
        leisure: impl Fn(&PersonId) -> bool,
        seed: u32,
    ) {
        self.lapse(refitted);
        for (id, was) in moved.0 {
            let Some(person) = self.0.get_mut(&id) else {
                continue;
            };
            let new = was.is_none();
            let was = was.unwrap_or_default();
            person.home = was.home;
            person.work = person.work.take().or(was.work);
            if new && person.home.is_none() && person.work.is_none() && leisure(&id) {
                self.0.remove(&id);
            }
        }
        self.settle(sites, seed);
    }

    /// Fill each crew, in seat order: first whoever has that job already and
    /// can still come to it from home, then the free people who live nearest
    /// by the way they would walk, and those without a home after them. `far`
    /// is that way in metres, or None without one. What is still missing
    /// comes from outside, registered under the workplace and without a home.
    /// Nobody else has work after this. Whoever is under an order is left
    /// alone.
    pub(crate) fn hire(
        &mut self,
        crews: &[(Job, u16)],
        seed: u32,
        mut far: impl FnMut(&str, &str) -> Option<f64>,
    ) -> Vec<PersonId> {
        let mut far = |home: &str, site: &str| {
            if home == site {
                Some(0.)
            } else {
                far(home, site)
            }
        };
        let mut free = self.0.clone();
        free.retain(|_, p| p.out.as_ref().is_none_or(|out| out.free));
        let able = |p: &Person, job: &Job| match job.makes {
            Some(_) => p.kind.works(),
            None => p.kind.carries(),
        };
        let mut seats: Vec<Vec<PersonId>> = crews
            .iter()
            .map(|(job, count)| {
                let ids: Vec<_> = (free.iter())
                    .filter(|(_, p)| p.work.as_ref() == Some(job))
                    .filter(|(_, p)| {
                        (p.home.as_deref()).is_none_or(|home| far(home, &job.site).is_some())
                    })
                    .map(|(id, _)| id.clone())
                    .take((*count).into())
                    .collect();
                ids.iter().for_each(|id| drop(free.remove(id)));
                ids
            })
            .collect();
        for ((job, count), crew) in crews.iter().zip(&mut seats) {
            let missing = usize::from(*count) - crew.len();
            if missing == 0 {
                continue;
            }
            let mut ways: BTreeMap<&str, Option<f64>> = BTreeMap::new();
            let mut near: Vec<(f64, PersonId)> = Vec::new();
            for (id, person) in free.iter().filter(|(_, p)| able(p, job)) {
                let way = match person.home.as_deref() {
                    Some(home) => *ways.entry(home).or_insert_with(|| far(home, &job.site)),
                    None => (person.kind.lives_in_houses()).then_some(f64::INFINITY),
                };
                near.extend(way.map(|metres| (metres, id.clone())));
            }
            near.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
            crew.extend(near.into_iter().take(missing).map(|(_, id)| id));
            crew.iter().for_each(|id| drop(free.remove(id)));
        }
        for ((Job { site, .. }, count), crew) in crews.iter().zip(&mut seats) {
            let mut n = 0;
            while crew.len() < (*count).into() {
                n += 1;
                let id = PersonId::new(site, n);
                let taken = |p: &Person| p.home.is_some() || !free.contains_key(&id);
                if !self.0.get(&id).is_some_and(taken) {
                    self.register(&id, seed);
                    free.remove(&id);
                    crew.push(id);
                }
            }
            crew.sort();
        }
        // Whoever has fallen keeps the name of their work, and has no seat.
        let up = self.0.values_mut().filter(|p| !p.fallen());
        up.for_each(|p| p.work = None);
        for ((job, _), crew) in crews.iter().zip(&seats) {
            for id in crew {
                self.0.get_mut(id).expect("registered").work = Some(job.clone());
            }
        }
        seats.into_iter().flatten().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn crew(makes: Option<&str>, count: u16) -> (Job, u16) {
        let (site, makes) = ("mill".into(), makes.map(Into::into));
        (Job { site, makes }, count)
    }

    #[test]
    fn a_crew_is_filled_by_the_way_to_work_and_then_from_outside() {
        let id = |s: &str| s.parse::<PersonId>().unwrap();
        let mut people = People::default();
        people.settle(&[("a", 1), ("b", 2), ("mill", 0)].into(), 7);
        let far = |from: &str, _: &str| (from != "a").then_some(5.);
        // Nobody walks to work from a. The third hand has no house.
        let three = people.hire(&[crew(None, 3)], 7, far);
        assert_eq!(three, ["b.1", "b.2", "mill.1"].map(id));
        assert_eq!(people.iter().count(), 4);
        // Whoever works there stays, and hands who leave are still here.
        assert_eq!(people.hire(&[crew(None, 1)], 7, far), [id("b.1")]);
        assert_eq!(people.get(&id("mill.1")).unwrap().work, None);
        assert_eq!(people.hire(&[crew(None, 3)], 7, far), three);
        // One of them makes something, and has that job again among carriers.
        let jobs = [crew(Some("flour"), 1), crew(None, 2)];
        people.hire(&[], 7, far);
        let seats = people.hire(&jobs, 7, far);
        assert_eq!(people.hire(&jobs, 7, far), seats);
        let turned = [jobs[1].clone(), jobs[0].clone()];
        assert_eq!(people.hire(&turned, 7, far)[2], seats[0]);
        // Without a way from home somebody else has to do it.
        assert_ne!(people.hire(&jobs, 7, |_, _| None)[0], seats[0]);
        for bad in ["b", "b.0", "b.01", "b.+1", ".1", "b c.1"] {
            assert!(bad.parse::<PersonId>().is_err(), "{bad}");
        }
    }

    #[test]
    fn a_free_place_goes_to_the_homeless_first_and_undo_gives_it_back() {
        let id = |s: &str| s.parse::<PersonId>().unwrap();
        let home = |people: &People, s: &str| people.get(&id(s)).and_then(|p| p.home.clone());
        let far = |_: &str, _: &str| Some(1.);
        let mut people = People::default();
        people.settle(&[("a", 1), ("b", 1), ("mill", 0)].into(), 7);
        assert_eq!(
            people.hire(&[crew(None, 2)], 7, far),
            ["a.1", "b.1"].map(id)
        );
        assert_eq!(people.hire(&[crew(None, 1)], 7, far), [id("a.1")]);
        let mut edits = vec![people.edit(&[("b", 1), ("mill", 0)].into(), &[], 7)];
        let without_a = people.clone();
        edits.push(people.edit(&[("mill", 0)].into(), &[], 7));
        // One place for two: a.1 has work. Then b.1, then somebody new.
        edits.push(people.edit(&[("c", 1), ("mill", 0)].into(), &[], 7));
        assert_eq!(home(&people, "a.1").as_deref(), Some("c"));
        let built_d = people.edit(&[("c", 1), ("d", 2), ("mill", 0)].into(), &[], 7);
        assert_eq!(home(&people, "b.1").as_deref(), Some("d"));
        assert_eq!(home(&people, "d.1").as_deref(), Some("d"));
        // Whoever was hired since keeps the job when their house is undone.
        assert_eq!(people.hire(&[crew(None, 3)], 7, far).len(), 3);
        people.undo(built_d, &[("c", 1), ("mill", 0)].into(), &[], |_| true, 7);
        assert_eq!(home(&people, "d.1"), None);
        assert!(people.get(&id("d.1")).is_some_and(|p| p.work.is_some()));
        // Nobody else is left over, and everyone is back where they lived.
        assert_eq!(people.hire(&[crew(None, 1)], 7, far), [id("a.1")]);
        edits.iter_mut().for_each(Moved::forget_work);
        for sites in [vec![("mill", 0)], vec![("b", 1), ("mill", 0)]] {
            let sites = sites.into_iter().collect();
            people.undo(edits.pop().unwrap(), &sites, &[], |_| true, 7);
        }
        assert_eq!(home(&people, "b.1").as_deref(), Some("b"));
        assert_eq!(people.get(&id("a.1")), without_a.get(&id("a.1")));
    }

    #[test]
    fn nobody_shares_a_name_and_a_new_neighbour_renames_nobody() {
        let sites = |houses: &[&'static str]| houses.iter().map(|&id| (id, 9)).collect();
        let settled = |seed| {
            let mut people = People::default();
            people.settle(&sites(&["a", "b", "c"]), seed);
            people
        };
        let mut people = settled(7);
        assert_eq!(people, settled(7));
        assert_ne!(people, settled(8));
        let first = people.clone();
        assert!(
            first
                .names()
                .values()
                .all(|n| NAMES.iter().any(|name| name == n))
        );
        people.settle(&sites(&["a", "aa", "b", "c"]), 7);
        assert!((first.0.iter()).all(|(id, p)| people.name(id) == Some(&p.name)));
        // More people than names: the list goes round again.
        let few = ["Ada", "Bo"].map(String::from);
        for n in 1..=5 {
            let id = PersonId::new("d", n);
            let name = people.pick(&few, &id, 7);
            people.register(&id, 7).name = name;
        }
        let names: HashSet<_> = people.names().into_values().collect();
        assert_eq!(names.len(), people.0.len());
    }
}
