//! What a rule may know of somebody, and whom it may order. A rule speaks in
//! voices, each for people of some kinds. Those it knows as they are. Of
//! anybody else it knows what it was told, and of whom it was told nothing it
//! knows no more than of somebody who never was. `Asker::knows` alone decides
//! that: every question and every order of a script goes through here.
use super::{Found, Valley};
use crate::{
    Kind, PersonId,
    harm::Target,
    motion::End,
    people::Person,
    regions::{Action, Viewer},
    script::{News, Struck},
    sightings::{Account, Around, Sighted, Sighting},
    traffic::{Traffic, group::Refused, walk::Place},
};
use glam::DVec2;
use std::borrow::Cow;

/// For whom a part of a rule speaks.
#[derive(Clone)]
pub(crate) struct Voice {
    kinds: Vec<Kind>,
    /// Whether people hand in to it what they saw.
    told: bool,
}

impl Voice {
    /// The valley's own: of every kind that tells it what they saw.
    pub fn valley() -> Self {
        Self {
            kinds: Kind::all().filter(|kind| kind.tells()).collect(),
            told: true,
        }
    }

    /// One for kinds that do not tell the valley. Nobody brings it news yet.
    pub fn of(names: &[&str]) -> Result<Self, String> {
        let mut kinds = Vec::new();
        for name in names {
            let kind: Kind = name.parse()?;
            if kind.tells() {
                return Err(format!(
                    "a {kind} tells the valley what they see, and the handlers outside of voices speak for them"
                ));
            }
            kinds.push(kind);
        }
        if kinds.is_empty() {
            return Err("a voice names the kinds it speaks for".into());
        }
        Ok(Self { kinds, told: false })
    }

    pub fn speaks_for(&self, kind: Kind) -> bool {
        self.kinds.contains(&kind)
    }

    /// Whom it speaks for, unless it is the valley's.
    pub fn others(&self) -> &[Kind] {
        if self.told { &[] } else { &self.kinds }
    }
}

/// Somebody a voice knows.
pub(crate) enum Known<'a> {
    /// One of its own, as they are now.
    Own(&'a Person),
    /// Somebody it was told of, as they were seen.
    Told(Kind, &'a Sighted),
}

/// Where somebody is, as far as a voice knows.
pub(crate) enum Whereabouts {
    Now(Found),
    Told {
        at: [f64; 2],
        /// Civil minutes since they were seen there, and since that place was
        /// seen with nobody there.
        age: u64,
        gone: Option<u64>,
    },
}

/// The valley as one voice knows it.
pub(crate) struct Asker<'v, 'a> {
    valley: &'v Valley<'a>,
    voice: &'v Voice,
    /// All that a voice knows whom nobody tells anything.
    nothing: Account,
}

/// What stands and what is in store is nobody's news yet.
impl<'a> std::ops::Deref for Asker<'_, 'a> {
    type Target = Valley<'a>;

    fn deref(&self) -> &Valley<'a> {
        self.valley
    }
}

/// Said of somebody unknown, whether or not there is anybody.
fn nobody(id: &PersonId) -> String {
    format!("nobody here is {id}")
}

impl<'v, 'a> Asker<'v, 'a> {
    pub fn new(valley: &'v Valley<'a>, voice: &'v Voice) -> Self {
        let nothing = Account::default();
        Self {
            valley,
            voice,
            nothing,
        }
    }

    fn account(&self) -> &Account {
        if self.voice.told {
            &self.valley.book.known
        } else {
            &self.nothing
        }
    }

    pub fn knows(&self, id: &PersonId) -> Option<Known<'_>> {
        let person = self.valley.people.get(id)?;
        if self.voice.speaks_for(person.kind) {
            return Some(Known::Own(person));
        }
        let told = self.account().people.get(id)?;
        Some(Known::Told(person.kind, told))
    }

    fn known(&self, id: &PersonId) -> Result<Known<'_>, String> {
        self.knows(id).ok_or_else(|| nobody(id))
    }

    fn own(&self, id: &PersonId) -> bool {
        matches!(self.knows(id), Some(Known::Own(_)))
    }

    /// Everyone it knows, by id.
    pub fn everyone(&self) -> impl Iterator<Item = (&PersonId, Known<'_>)> {
        let people = self.valley.people.iter();
        people.filter_map(|(id, _)| Some((id, self.knows(id)?)))
    }

    /// A question of what is in the valley's keeping.
    pub fn of_the_valley(&self, what: &str) -> Result<(), String> {
        (self.voice.told.then_some(())).ok_or_else(|| format!("nobody told them {what}"))
    }

    pub fn whereabouts(&self, id: &PersonId) -> Result<Whereabouts, String> {
        Ok(match self.known(id)? {
            Known::Own(_) => Whereabouts::Now(self.valley.whereabouts(id)?),
            Known::Told(_, seen) => {
                let now = self.valley.now;
                Whereabouts::Told {
                    at: seen.at,
                    age: now.since(seen.seen.lived),
                    gone: self.account().gone(seen).map(|lived| now.since(lived)),
                }
            }
        })
    }

    /// Whom it was told of, newest first, as the player's map has them.
    pub fn sightings(&self) -> Result<Vec<Sighting>, String> {
        (self.account()).list(self.valley.now, |id| self.valley.people.called(id))
    }

    /// What it was told of the ground within so many metres.
    pub fn around(&self, at: DVec2, metres: f64) -> Result<Around, String> {
        self.valley.around(self.account(), at, metres)
    }

    /// How a point looks now to one of its own, or from a tower of the
    /// valley. Whom they see there is told when they come home.
    pub fn sight(&self, viewer: &str, at: DVec2) -> Result<Option<crate::sight::Sighting>, String> {
        let viewer = Viewer::named(viewer);
        match &viewer {
            Viewer::Tower(_) => self.of_the_valley("what a tower looks out on")?,
            Viewer::Person(id) => {
                if let Known::Told(..) = self.known(id)? {
                    return Err(format!("{id} does not tell what they see"));
                }
            }
        }
        self.valley.sight(viewer, at)
    }

    /// How far it is to a place, or why nobody can go there now: from where
    /// somebody is or was last seen, or from the door of a building. Nobody
    /// but its own people stands in the way: it cannot tell that they do.
    pub fn way(&self, from: &str, to: &Place) -> Result<Result<f64, String>, String> {
        let nobody = self.valley.traffic.agents.len();
        let start = match from.parse::<PersonId>() {
            Ok(id) => match self.known(&id)? {
                Known::Own(person) => self.valley.sets_out(&id, person)?,
                Known::Told(kind, seen) => (kind, End::Here(seen.at.into()), nobody),
            },
            Err(_) if self.valley.nav.stands(from) => {
                (Kind::default(), End::Door(from.into()), nobody)
            }
            Err(_) => return Err(format!("{from} is neither a person nor a building here")),
        };
        Ok(self.valley.way(&self.own_traffic(), start, to))
    }

    /// The delivery with nobody out in it but its own people.
    fn own_traffic(&self) -> Cow<'_, Traffic> {
        let traffic = &self.valley.traffic;
        let hidden = |a: &crate::traffic::Agent| !self.voice.speaks_for(a.kind);
        if !traffic.agents.iter().any(hidden) {
            return Cow::Borrowed(traffic);
        }
        let mut own = traffic.clone();
        for a in own.agents.iter_mut().filter(|a| hidden(a)) {
            (a.walk, a.recall, a.position) = (None, None, None);
        }
        Cow::Owned(own)
    }

    /// Take an order on a copy of the delivery. Only its own people follow
    /// it, and only somebody it knows can be struck. A refusal says no more
    /// of anybody else than a question does.
    pub fn take(&self, copy: &mut Traffic, order: &Action) -> Result<Vec<Refused>, String> {
        let not_own = |id: &PersonId| match self.knows(id) {
            Some(Known::Own(_)) => None,
            Some(Known::Told(..)) => Some(format!("{id} does not follow this rule")),
            None => Some(nobody(id)),
        };
        if let Action::Group { people, order } = order {
            return self.take_group(copy, people, order, not_own);
        }
        match order.told() {
            [] => self.of_the_valley("what is its to order")?,
            people => {
                if let Some(why) = people.iter().find_map(not_own) {
                    return Err(why);
                }
            }
        }
        if let Action::Strike {
            target: Some(Target::Person(who)),
            ..
        } = order
        {
            self.known(who)?;
        }
        self.valley.take(copy, order)
    }

    fn take_group(
        &self,
        copy: &mut Traffic,
        people: &[PersonId],
        order: &crate::traffic::group::GroupOrder,
        not_own: impl Fn(&PersonId) -> Option<String>,
    ) -> Result<Vec<Refused>, String> {
        let others = people.iter().filter_map(|id| {
            Some(Refused {
                resident: id.clone(),
                why: not_own(id)?,
            })
        });
        let mut cannot: Vec<_> = others.collect();
        let own: Vec<_> = people.iter().filter(|id| self.own(id)).cloned().collect();
        let order = Action::Group {
            people: own.clone(),
            order: order.clone(),
        };
        // The others do not go without them, but hear at once if they could.
        let stays = !cannot.is_empty();
        if !stays || !own.is_empty() {
            let mut tried = stays.then(|| copy.clone());
            let refused = self.valley.take(tried.as_mut().unwrap_or(copy), &order)?;
            cannot.extend(refused.into_iter().map(|mut one| {
                one.why = self.unnamed(one.why);
                one
            }));
        }
        cannot.sort_by(|a, b| a.resident.cmp(&b.resident));
        cannot.dedup_by(|a, b| a.resident == b.resident);
        Ok(cannot)
    }

    /// A reason of the engine without the name of anybody unknown.
    fn unnamed(&self, why: String) -> String {
        let mut agents = self.valley.traffic.agents.iter().enumerate();
        let names = agents.any(|(seat, a)| {
            !self.voice.speaks_for(a.kind) && why.starts_with(&format!("{} ", a.who(seat)))
        });
        if names {
            "There is no open way there".into()
        } else {
            why
        }
    }

    /// Whether this is news to it. A voice that nobody tells anything hears
    /// of time, and of blows by its own people and on them.
    pub fn hears(&self, news: &News) -> bool {
        match news {
            _ if self.voice.told || self.valley.land.is_none() => true,
            News::Tick(_) => true,
            News::Strike(Struck { blow, .. }) => {
                self.own(&blow.by) || matches!(&blow.target, Target::Person(who) if self.own(who))
            }
            _ => false,
        }
    }
}
