//! What people have seen and what the valley has been told. Whoever sees
//! someone keeps it to themselves until they come to where reports are handed
//! in; only then does the valley know, and it knows how old the news is.
//! Nothing here looks or walks: `regions::sightings` asks who sees whom.
use crate::{Kind, people::PersonId};
use glam::DVec2;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, sync::LazyLock};

/// Numbers a game tunes. All are placeholders.
static RULES: LazyLock<Rules> = LazyLock::new(|| {
    read(include_str!("../assets/sightings.json"))
        .unwrap_or_else(|e| panic!("assets/sightings.json: {e}"))
});

pub(crate) fn rules() -> &'static Rules {
    &RULES
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Rules {
    /// Ticks from one look at who is there to the next. The answer to a look
    /// is taken as many ticks later, so it never depends on how fast it came.
    pub every: u64,
    /// Metres beyond which nobody takes note, however clear the air.
    pub reach: f64,
    /// Who looks, of those whose kind sees and tells the valley of it.
    pub looks: Who,
    pub ground: Survey,
    /// Civil minutes after which the map shows a report of ground as old as
    /// it ever gets.
    pub fades: u32,
}

/// How often the ground is looked over, and in squares of how many metres.
/// Nearly all the cost of looking is in these two.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Survey {
    pub every: u64,
    pub square: u16,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Who {
    Anyone,
    /// Whoever has nothing else to do.
    OffTheJob,
}

impl Who {
    pub fn holds(self, off_the_job: bool) -> bool {
        self == Self::Anyone || off_the_job
    }
}

fn read(json: &str) -> Result<Rules, String> {
    let rules: Rules = serde_json::from_str(json).map_err(|e| e.to_string())?;
    let Survey { every, square } = rules.ground;
    if !(1..=3600).contains(&rules.every) || every == 0 || !every.is_multiple_of(rules.every) {
        return Err("every is 1 to 3600 ticks, and ground.every a multiple of it".into());
    }
    if square == 0 || !(crate::basis::REGION_SIDE as u16).is_multiple_of(square) {
        return Err("ground.square divides a region evenly".into());
    }
    if !(rules.reach > 0. && rules.reach <= crate::sight::tune::REACH) || rules.fades == 0 {
        return Err("reach is within an eye's own, and fades is not 0".into());
    }
    Ok(rules)
}

/// An instant of the valley.
#[derive(Clone, Copy, Debug, Default, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Moment {
    /// Ticks played since the valley began, with or without a delivery.
    pub tick: u64,
    /// The same time as a day here goes by, in sixtieths of a civil second.
    /// It passes at the day's length while the clock stands, and setting the
    /// clock does not change it.
    pub lived: u64,
    /// What the clock showed.
    pub minute: u16,
}

impl Moment {
    pub(crate) fn minutes(&self) -> f64 {
        self.lived as f64 / f64::from(60 * crate::TICK_HZ)
    }

    pub fn since(&self, then: u64) -> u64 {
        self.lived.saturating_sub(then) / (60 * u64::from(crate::TICK_HZ))
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Sighted {
    pub at: [f64; 2],
    pub seen: Moment,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<PersonId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reported: Option<Moment>,
}

#[cfg(feature = "luau-dispatch")]
impl Sighted {
    pub fn imagined() -> Self {
        Self {
            at: [0.; 2],
            seen: Moment::default(),
            by: None,
            reported: Some(Moment::default()),
        }
    }
}

/// Grid of ground squares, row by row from north-west: `Moment::lived` when last seen, or 0.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Ground {
    square: u16,
    seen: Vec<u64>,
}

impl Ground {
    pub fn new(side: i32, square: u16) -> Self {
        let across = side as usize / usize::from(square);
        Self {
            square,
            seen: vec![0; across * across],
        }
    }

    fn fits(&self, side: i32) -> bool {
        let square = i32::from(self.square);
        self.seen.is_empty()
            || square > 0 && side % square == 0 && self.across() as i32 * square == side
    }

    fn across(&self) -> usize {
        self.seen.len().isqrt()
    }

    fn corner(&self) -> f64 {
        self.across() as f64 * f64::from(self.square) * -0.5
    }

    pub fn squares(&self) -> impl Iterator<Item = (usize, DVec2, Option<u64>)> + '_ {
        let (across, corner) = (self.across(), self.corner());
        self.seen.iter().enumerate().map(move |(i, &seen)| {
            let at = DVec2::new((i % across) as f64, (i / across) as f64) + 0.5;
            let at = at * f64::from(self.square) + corner;
            (i, at, (seen > 0).then_some(seen))
        })
    }

    pub fn at(&self, p: DVec2) -> Option<u64> {
        if self.seen.is_empty() {
            return None;
        }
        let seen = self.seen[self.square_of(p)];
        (seen > 0).then_some(seen)
    }

    fn square_of(&self, p: DVec2) -> usize {
        let cell = ((p - self.corner()) / f64::from(self.square)).floor();
        let last = (self.across() - 1) as f64;
        let cell = cell.clamp(DVec2::ZERO, DVec2::splat(last)).as_uvec2();
        cell.y as usize * self.across() + cell.x as usize
    }

    fn see(&mut self, squares: &[u32], lived: u64) {
        for &i in squares {
            self.seen[i as usize] = lived;
        }
    }

    fn learn(&mut self, told: Self) {
        if self.seen.len() != told.seen.len() {
            *self = told;
            return;
        }
        for (known, told) in self.seen.iter_mut().zip(told.seen) {
            *known = (*known).max(told);
        }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Glimpse {
    pub by: PersonId,
    pub people: Vec<(PersonId, [f64; 2])>,
    pub empty: Vec<[f64; 2]>,
    pub ground: Vec<u32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sought: Vec<(PersonId, [f64; 2])>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Account {
    pub people: BTreeMap<PersonId, Sighted>,
    pub empty: Vec<([f64; 2], u64)>,
    pub ground: Ground,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Book {
    pub known: Account,
    pub carried: BTreeMap<PersonId, Account>,
}

crate::state::state!(plain Moment, Glimpse, Account, Book);

impl Book {
    pub fn fits(&self, side: i32) -> bool {
        (self.carried.values().chain([&self.known])).all(|a| a.ground.fits(side))
    }

    pub fn square(&self) -> u16 {
        (self.carried.values().chain([&self.known]))
            .map(|a| a.ground.square)
            .find(|&square| square > 0)
            .unwrap_or(rules().ground.square)
    }

    pub fn blank(&self, side: i32) -> Ground {
        Ground::new(side, self.square())
    }

    pub fn places(&self) -> Vec<[f64; 2]> {
        let accounts = self.carried.values().chain([&self.known]);
        let mut places: Vec<_> = accounts
            .flat_map(|a| a.people.values().map(|s| s.at))
            .collect();
        places.sort_by(|a, b| a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1])));
        places.dedup();
        places
    }

    pub fn note(&mut self, glimpse: Glimpse, seen: Moment, side: i32) {
        if glimpse.people.is_empty() && glimpse.empty.is_empty() && glimpse.ground.is_empty() {
            return;
        }
        let existing = self.carried.get(&glimpse.by);
        let blank = existing
            .is_none_or(|own| own.ground.seen.is_empty())
            .then(|| self.blank(side));
        let places = existing
            .is_some_and(|own| !own.empty.is_empty())
            .then(|| self.places());
        let Glimpse {
            by,
            people,
            empty,
            ground,
            sought: _,
        } = glimpse;
        let own = self.carried.entry(by.clone()).or_default();
        for (who, at) in people {
            let sighted = Sighted {
                at,
                seen,
                by: Some(by.clone()),
                reported: None,
            };
            own.people.insert(who, sighted);
        }
        // Of a place nobody was seen at last there is nothing to tell.
        if let Some(places) = places {
            own.empty.retain(|(at, _)| places.contains(at));
        }
        own.find_empty(empty.into_iter().map(|at| (at, seen.lived)));
        if let Some(blank) = blank {
            own.ground = blank;
        }
        own.ground.see(&ground, seen.lived);
    }

    /// `by` tells all they have seen. Older news of somebody than the valley
    /// has already changes nothing. Of whom it was news.
    pub fn hand_in(&mut self, by: &PersonId, now: Moment) -> Vec<PersonId> {
        let mut news = Vec::new();
        let Some(told) = self.carried.remove(by) else {
            return news;
        };
        for (who, mut sighted) in told.people {
            let known = self.known.people.get(&who);
            if known.is_none_or(|k| k.seen.lived < sighted.seen.lived) {
                sighted.reported = Some(now);
                news.push(who.clone());
                self.known.people.insert(who, sighted);
            }
        }
        self.known.find_empty(told.empty);
        // Whoever has yet to tell of someone there may come home later.
        let places = self.places();
        self.known.empty.retain(|(at, _)| places.contains(at));
        self.known.ground.learn(told.ground);
        news
    }

    #[cfg_attr(not(feature = "viewer"), allow(dead_code))]
    pub fn untold<'a>(
        &self,
        person: &PersonId,
        now: Moment,
        called: impl Fn(&PersonId) -> Result<(&'a str, Kind), String>,
    ) -> Result<Option<Untold>, String> {
        const NAMED: usize = 3;
        let Some(own) = self.carried.get(person) else {
            return Ok(None);
        };
        let mut people = own.list(now, called)?;
        let more = people.len().saturating_sub(NAMED);
        people.truncate(NAMED);
        let any = !people.is_empty() || own.told_of()[0] > 0;
        Ok(any.then_some(Untold { people, more }))
    }

    pub fn people(&self) -> impl Iterator<Item = &PersonId> {
        let accounts = self.carried.values().chain([&self.known]);
        let named = accounts.flat_map(|a| {
            a.people
                .iter()
                .flat_map(|(who, s)| [Some(who), s.by.as_ref()])
        });
        self.carried.keys().chain(named.flatten())
    }

    /// Forget people, in what is known and what is carried. What somebody
    /// told stays told without them.
    pub fn keep(&mut self, here: impl Fn(&PersonId) -> bool) {
        self.carried.retain(|by, _| here(by));
        for account in self.carried.values_mut().chain([&mut self.known]) {
            account.people.retain(|who, _| here(who));
            for sighted in account.people.values_mut() {
                sighted.by.take_if(|by| !here(by));
            }
        }
    }
}

impl Account {
    fn find_empty(&mut self, places: impl IntoIterator<Item = ([f64; 2], u64)>) {
        for (at, lived) in places {
            match self.empty.iter_mut().find(|e| e.0 == at) {
                Some(known) => known.1 = known.1.max(lived),
                None => self.empty.push((at, lived)),
            }
        }
    }

    /// When the very place somebody was seen at was seen with nobody there.
    /// That its square was seen says nothing: a trunk may hide them in it.
    pub fn gone(&self, sighted: &Sighted) -> Option<u64> {
        let empty = self.empty.iter().find(|e| e.0 == sighted.at)?.1;
        (empty > sighted.seen.lived).then_some(empty)
    }
}

/// One sighting as the player, the driver and a script read it.
#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Sighting {
    pub who: PersonId,
    pub name: String,
    pub kind: Kind,
    /// Where they were. They may be anywhere by now.
    pub at: [f64; 2],
    /// Null if whoever told it was taken out of the valley since.
    pub by: Option<PersonId>,
    pub by_name: Option<String>,
    pub seen: Moment,
    /// Null while whoever saw them has not told it.
    pub reported: Option<Moment>,
    /// Civil minutes since they were seen.
    pub age_minutes: u64,
    /// Civil minutes since that very place was seen with nobody there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gone_minutes: Option<u64>,
}

/// What is known of a point of the ground. Never that it is safe.
#[derive(Clone, Debug, JsonSchema, PartialEq, Serialize)]
#[serde(tag = "ground", rename_all = "snake_case")]
pub enum Known {
    /// Nobody has told of it.
    Unseen,
    /// Told of this many civil minutes ago, with nobody seen here.
    Clear { age_minutes: u64 },
    /// Somebody was seen here, and their place not seen empty since.
    Taken { age_minutes: u64 },
}

#[cfg_attr(not(feature = "luau-dispatch"), allow(dead_code))]
pub(crate) struct Around {
    pub squares: usize,
    pub told: usize,
    pub newest: Option<u64>,
    pub oldest: Option<u64>,
    pub people: Vec<Sighting>,
}

pub(crate) struct Untold {
    pub people: Vec<Sighting>,
    pub more: usize,
}

/// The answer to what the valley knows, or what one person has yet to tell.
#[derive(Clone, Debug, JsonSchema, PartialEq, Serialize)]
pub struct Told {
    pub now: Moment,
    /// When the delivery under way began.
    pub began: Option<Moment>,
    /// Newest first.
    pub sightings: Vec<Sighting>,
    /// Squares of ground told of, of how many, and metres along one.
    pub squares: [usize; 2],
    pub square: u16,
    /// Of the point asked about.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at: Option<Known>,
    /// The longest that play waited for a look, in milliseconds.
    pub held_ms: f64,
    /// The longest that a look took on its own thread.
    pub took_ms: f64,
}

impl Account {
    pub fn list<'a>(
        &self,
        now: Moment,
        called: impl Fn(&PersonId) -> Result<(&'a str, Kind), String>,
    ) -> Result<Vec<Sighting>, String> {
        let sighting = |(who, s): (&PersonId, &Sighted)| {
            let (name, kind) = called(who)?;
            let by = s.by.as_ref().map(&called).transpose()?;
            Ok(Sighting {
                who: who.clone(),
                name: name.into(),
                kind,
                at: s.at,
                by: s.by.clone(),
                by_name: by.map(|(name, _)| name.into()),
                seen: s.seen,
                reported: s.reported,
                age_minutes: now.since(s.seen.lived),
                gone_minutes: self.gone(s).map(|lived| now.since(lived)),
            })
        };
        let mut list = (self.people.iter().map(sighting)).collect::<Result<Vec<_>, String>>()?;
        list.sort_by_key(|s| std::cmp::Reverse(s.seen.lived));
        Ok(list)
    }

    pub fn ground_at(&self, p: DVec2, now: Moment) -> Known {
        let seen = self.ground.at(p);
        let here = |s: &&Sighted| {
            let half = f64::from(self.ground.square.max(1)) * 0.5;
            (DVec2::from(s.at) - p).abs().max_element() <= half && self.gone(s).is_none()
        };
        let taken = (self.people.values().filter(here)).map(|s| s.seen.lived);
        match (taken.max(), seen) {
            (Some(lived), _) => Known::Taken {
                age_minutes: now.since(lived),
            },
            (None, Some(lived)) => Known::Clear {
                age_minutes: now.since(lived),
            },
            (None, None) => Known::Unseen,
        }
    }

    /// What was told of the ground within so many metres of `p`, and of the
    /// square that `p` is in. `blank` is the same ground with nothing told.
    #[cfg_attr(not(feature = "luau-dispatch"), allow(dead_code))]
    pub fn around<'a>(
        &self,
        p: DVec2,
        metres: f64,
        blank: &Ground,
        now: Moment,
        called: impl Fn(&PersonId) -> Result<(&'a str, Kind), String>,
    ) -> Result<Around, String> {
        let ground = match self.ground.seen.is_empty() {
            true => blank,
            false => &self.ground,
        };
        let own = ground.square_of(p);
        let across = ground.across();
        let sq = f64::from(ground.square);
        let corner = ground.corner();
        let (own_x, own_z) = (own % across, own / across);
        let last = (across - 1) as f64;
        let x0 = (((p.x - metres - corner) / sq - 0.5).floor().max(0.) as usize).min(own_x);
        let x1 = (((p.x + metres - corner) / sq - 0.5).ceil().clamp(0., last) as usize).max(own_x);
        let z0 = (((p.y - metres - corner) / sq - 0.5).floor().max(0.) as usize).min(own_z);
        let z1 = (((p.y + metres - corner) / sq - 0.5).ceil().clamp(0., last) as usize).max(own_z);
        let mut squares = 0usize;
        let mut told = 0usize;
        let mut newest_lived: Option<u64> = None;
        let mut oldest_lived: Option<u64> = None;
        for z in z0..=z1 {
            let row = z * across;
            for x in x0..=x1 {
                let i = row + x;
                let at = (DVec2::new(x as f64, z as f64) + 0.5) * sq + corner;
                if i == own || at.distance(p) <= metres {
                    squares += 1;
                    let lived = ground.seen[i];
                    if lived > 0 {
                        told += 1;
                        newest_lived = Some(newest_lived.map_or(lived, |m| m.max(lived)));
                        oldest_lived = Some(oldest_lived.map_or(lived, |m| m.min(lived)));
                    }
                }
            }
        }
        let mut people = self
            .people
            .iter()
            .filter(|(_, s)| {
                let at = DVec2::from(s.at);
                at.distance(p) <= metres || ground.square_of(at) == own
            })
            .map(|(who, s)| {
                let (name, kind) = called(who)?;
                let by = s.by.as_ref().map(&called).transpose()?;
                Ok(Sighting {
                    who: who.clone(),
                    name: name.into(),
                    kind,
                    at: s.at,
                    by: s.by.clone(),
                    by_name: by.map(|(name, _)| name.into()),
                    seen: s.seen,
                    reported: s.reported,
                    age_minutes: now.since(s.seen.lived),
                    gone_minutes: self.gone(s).map(|lived| now.since(lived)),
                })
            })
            .collect::<Result<Vec<_>, String>>()?;
        people.sort_by_key(|s| std::cmp::Reverse(s.seen.lived));
        Ok(Around {
            squares,
            told,
            newest: newest_lived.map(|lived| now.since(lived)),
            oldest: oldest_lived.map(|lived| now.since(lived)),
            people,
        })
    }

    pub fn told_of(&self) -> [usize; 2] {
        let told = self.ground.seen.iter().filter(|&&lived| lived > 0);
        [told.count(), self.ground.seen.len()]
    }

    pub fn square(&self) -> u16 {
        self.ground.square
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_place_seen_empty_since_is_so_whoever_tells_first() {
        let [a, b, who] = ["a.1", "b.1", "c.1"].map(|s| s.parse::<PersonId>().unwrap());
        let at = |lived| Moment {
            lived,
            ..Moment::default()
        };
        let place = [10., 0.];
        let mut told = Vec::new();
        for order in [[&a, &b], [&b, &a]] {
            let mut book = Book::default();
            let saw = |by: &PersonId, people, empty| Glimpse {
                by: by.clone(),
                people,
                empty,
                ground: vec![],
                sought: Vec::new(),
            };
            book.note(saw(&a, vec![(who.clone(), place)], vec![]), at(60), 48);
            book.note(saw(&b, vec![], vec![place]), at(120), 48);
            for by in order {
                book.hand_in(by, at(300));
            }
            assert_eq!(book.known.gone(&book.known.people[&who]), Some(120));
            told.push(book.known);
        }
        let [first, last] =
            [&told[0], &told[1]].map(|a| (&a.empty, a.ground_at(place.into(), at(600))));
        assert_eq!(first, last);
    }

    #[test]
    fn news_is_known_once_told_and_older_news_changes_nothing() {
        let id = |s: &str| s.parse::<PersonId>().unwrap();
        let at = |n: u64| Moment {
            tick: n,
            lived: n * 60,
            minute: 0,
        };
        let look = |by: &str, x: f64, ground: &[u32]| Glimpse {
            by: id(by),
            people: vec![(id("b.1"), [x, 0.])],
            empty: Vec::new(),
            ground: ground.to_vec(),
            sought: Vec::new(),
        };
        let mut book = Book::default();
        // One sees them first and is home last.
        book.note(look("a.1", 10., &[0]), at(60), 48);
        book.note(look("a.2", 20., &[]), at(120), 48);
        assert!(book.known.people.is_empty());
        book.hand_in(&id("a.2"), at(200));
        book.hand_in(&id("a.1"), at(300));
        let known = &book.known.people[&id("b.1")];
        assert_eq!((known.at, known.seen), ([20., 0.], at(120)));
        assert_eq!(known.reported, Some(at(200)));
        assert!(book.carried.is_empty());
        // Ground told of is not ground nobody has told of.
        let now = at(3720);
        let clear = Known::Clear { age_minutes: 61 };
        assert_eq!(book.known.ground_at(DVec2::splat(-20.), now), clear);
        assert_eq!(book.known.ground_at(DVec2::splat(-4.), now), Known::Unseen);
        // The same of the squares around a point, and whoever was seen there.
        let around = |p, metres| {
            let called = |_: &PersonId| Ok(("", Kind::default()));
            let blank = book.blank(48);
            (book.known.around(p, metres, &blank, now, called)).unwrap()
        };
        let near = around(DVec2::splat(-20.), 8.);
        assert_eq!((near.squares, near.told, near.oldest), (3, 1, Some(61)));
        assert!(near.people.is_empty() && around(DVec2::new(4., 4.), 0.).newest.is_none());
        // They stood at 20, 0: the far side of the square that 17, 7 is in.
        assert_eq!(around(DVec2::new(17., 7.), 0.).people.len(), 1);
        assert!(around(DVec2::new(15., 1.), 0.).people.is_empty());
        // Ground seen all around them does not empty their place. That the
        // very place is seen with nobody there does.
        let all: Vec<_> = (0..36).collect();
        for (n, empty) in [(400, vec![]), (600, vec![[20., 0.]])] {
            let again = Glimpse {
                people: Vec::new(),
                empty,
                ..look("a.1", 0., &all)
            };
            let since = (!again.empty.is_empty()).then_some(at(n).lived);
            book.note(again, at(n), 48);
            book.hand_in(&id("a.1"), at(n + 100));
            assert_eq!(book.known.gone(&book.known.people[&id("b.1")]), since);
        }
        // What was told outlasts whoever told it. Whoever was undone with
        // their house is nobody's news.
        book.keep(|who| *who != id("a.2"));
        assert_eq!(book.known.people[&id("b.1")].by, None);
        book.keep(|who| *who != id("b.1"));
        assert!(book.known.people.is_empty());
    }
}
