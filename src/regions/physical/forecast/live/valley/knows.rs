//! What a rule may know of somebody, and whom it may order. A rule speaks in
//! voices, each for people of some kinds. Those it knows as they are. Of
//! anybody else it knows what it was told, and of whom it was told nothing it
//! knows no more than of somebody who never was. `Asker::knows` alone decides
//! that: every question and every order of a script goes through here.
use super::{Tried, Valley};
use crate::{
    Kind, PersonId,
    harm::{Condition, Target},
    motion::End,
    regions::{Action, Losses, Viewer},
    script::{Ask, Broken, Known, News, ScriptOrder, Standing, Struck, Turned, Voice, Whereabouts},
    sightings::{Account, Around, Sighting},
    traffic::{
        Agent, Denied, Traffic,
        build::Build,
        employ::Opening,
        walk::{Place, Ways},
    },
};
use glam::DVec2;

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

/// What a voice for other kinds is never told.
const BUILDINGS: &str = "what is written on the valley's buildings";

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

    pub fn own(&self, id: &PersonId) -> bool {
        matches!(self.knows(id), Some(Known::Own(_)))
    }

    /// The same of a seat in the delivery. An empty one is nobody's.
    fn own_agent(&self, a: &Agent) -> bool {
        a.person.as_ref().is_none_or(|id| self.own(id))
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

    /// What stands in the view of one of its own within so many metres, those
    /// that hide the most ground first.
    pub fn seen(&self, viewer: &str, metres: f64) -> Result<Vec<String>, String> {
        let id: PersonId = viewer.parse()?;
        if let Known::Told(..) = self.known(&id)? {
            return Err(format!("{id} does not tell what they see"));
        }
        self.valley.seen(Viewer::Person(id), metres)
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
        let result = if self.valley.traffic.agents.iter().all(|a| self.own_agent(a)) {
            self.valley.way(&self.valley.traffic, start, to)
        } else {
            self.way_filtered(start, to)
        };
        Ok(result.map_err(|why| self.told(why)))
    }

    fn way_filtered(
        &self,
        (kind, start, seat): (Kind, End, usize),
        to: &Place,
    ) -> Result<f64, Denied> {
        let Some(land) = &self.valley.land else {
            return Err("No way is looked for while a script is tried".into());
        };
        let t = &self.valley.traffic;
        let own = |a: &Agent| self.own_agent(a);
        let mut land = land.borrow_mut();
        let mut map = land.map(&self.valley.nav);
        let goal = map.stop(kind, to, &t.claims_where(seat, own))?;
        if goal == start {
            return Ok(0.);
        }
        let way = t.way_of_where(kind, seat, [&start, &goal], &mut map, own)?;
        Ok(way.metres())
    }

    /// Every order for work, with whoever of its own people is at it and who
    /// gave it.
    pub fn works(&self) -> impl Iterator<Item = (&Build, Option<&PersonId>, Option<&String>)> {
        let own = |b: &'_ &PersonId| self.own(b);
        (self.valley.works()).map(move |(b, by)| (b, b.worker.as_ref().filter(own), by))
    }

    /// Every place at a job. Who works where is the valley's to know, and of
    /// others than its own people it hears no name here either.
    pub fn places(&self) -> Result<Vec<Opening>, String> {
        self.of_the_valley("who has which work")?;
        let own = |who: &PersonId| self.own(who);
        let places = self.valley.places().into_iter().map(|place| Opening {
            holder: place.holder.filter(own),
            comer: place.comer.filter(own),
            ..place
        });
        Ok(places.collect())
    }

    /// Whether an order is this voice's to give, by what it knows alone. Only
    /// its own people follow it, and they strike nobody it was only told of:
    /// they would go where that person is, and not where they were seen. Of a
    /// group each is answered for by [`Self::take`].
    pub fn may_give(&self, order: &Action) -> Result<(), String> {
        if let Action::Group { .. } = order {
            return Ok(());
        }
        if let Action::Mark { people, sites, .. } = order {
            if !sites.is_empty() {
                self.of_the_valley(BUILDINGS)?;
            }
            return people
                .iter()
                .find_map(|id| self.not_own(id))
                .map_or(Ok(()), Err);
        }
        let people = order.told();
        if people.is_empty() {
            self.of_the_valley("what is its to order")?;
        }
        if let Some(why) = people.into_iter().find_map(|id| self.not_own(id)) {
            return Err(why);
        }
        if let Action::Strike {
            target: Some(Target::Person(who)),
            ..
        } = order
            && let Known::Told(..) = self.known(who)?
        {
            return Err(format!(
                "{who} is only known from what was told, and nobody is sent to strike on that"
            ));
        }
        Ok(())
    }

    /// The marks on one of its own people, or on a building of the valley.
    pub fn marks(&self, id: &str) -> Result<Vec<String>, String> {
        let marks = &self.valley.marks;
        if let Ok(who) = id.parse::<PersonId>() {
            return match self.not_own(&who) {
                Some(why) => Err(why),
                None => Ok(marks.of_person(&who).map(Into::into).collect()),
            };
        }
        self.of_the_valley(BUILDINGS)?;
        if !self.valley.nav.paths.contains_key(id) {
            return Err(format!("no building here is {id}"));
        }
        Ok(marks.of_site(id).map(Into::into).collect())
    }

    /// Those of its own people who carry a mark, by id, and for the valley the
    /// buildings that do after them.
    pub fn marked(&self, mark: &str) -> Result<Vec<String>, String> {
        crate::marks::named(mark)?;
        let marks = &self.valley.marks;
        let people = marks.people_with(mark).filter(|id| self.own(id));
        let sites = marks.sites_with(mark).filter(|_| self.voice.told);
        Ok((people.map(ToString::to_string))
            .chain(sites.cloned())
            .collect())
    }

    /// Why somebody does not follow its orders, if they do not.
    fn not_own(&self, id: &PersonId) -> Option<String> {
        match self.knows(id) {
            Some(Known::Own(_)) => None,
            Some(Known::Told(..)) => Some(format!("{id} does not follow this rule")),
            None => Some(nobody(id)),
        }
    }

    /// Take an order that it [may give](Self::may_give) on a copy of the
    /// delivery. A refusal can still come of somebody unknown who is in the
    /// way: the player may read who, and the script reads it by
    /// [`Self::told`].
    pub fn take(
        &self,
        copy: &mut Tried,
        order: &mut Action,
    ) -> Result<Vec<(PersonId, Denied)>, Denied> {
        match order {
            Action::Group { people, order } => self.take_group(copy, people, order),
            order => self.valley.take(copy, order),
        }
    }

    fn take_group(
        &self,
        copy: &mut Tried,
        people: &[PersonId],
        order: &crate::traffic::group::GroupOrder,
    ) -> Result<Vec<(PersonId, Denied)>, Denied> {
        let others = people.iter();
        let others = others.filter_map(|id| Some((id.clone(), self.not_own(id)?.into())));
        let mut cannot: Vec<_> = others.collect();
        let own: Vec<_> = people.iter().filter(|id| self.own(id)).cloned().collect();
        let mut order = Action::Group {
            people: own.clone(),
            order: order.clone(),
        };
        // The others do not go without them, but hear at once if they could.
        let stays = !cannot.is_empty();
        if !stays || !own.is_empty() {
            let mut tried = stays.then(|| copy.clone());
            let tried = tried.as_mut().unwrap_or(copy);
            cannot.extend(self.valley.take(tried, &mut order)?);
        }
        cannot.sort_by(|a, b| a.0.cmp(&b.0));
        cannot.dedup_by(|a, b| a.0 == b.0);
        Ok(cannot)
    }

    /// Why it cannot be, without anybody in it who is not its own.
    pub fn told(&self, why: Denied) -> String {
        why.told(|who| self.own(who))
    }

    /// Whether this is news to it. Every voice hears of time, of blows by its
    /// own people and on them, and of those on what stands. A voice that
    /// nobody tells anything hears of nothing else.
    pub fn hears(&self, news: &News) -> bool {
        match news {
            _ if self.valley.land.is_none() => true,
            News::Tick(_) => true,
            News::Strike(Struck { blow, .. }) => match &blow.target {
                Target::Person(who) => self.own(&blow.by) || self.own(who),
                Target::Part { .. } => true,
                Target::Kinds(_) => false,
            },
            News::UnmetNeed(need) => {
                self.voice.told && need.person.as_ref().is_none_or(|who| self.own(who))
            }
            _ => self.voice.told,
        }
    }
}

impl Ask for Asker<'_, '_> {
    fn traffic(&self) -> &Traffic {
        &self.valley.traffic
    }

    fn of_the_valley(&self, what: &str) -> Result<(), String> {
        Asker::of_the_valley(self, what)
    }

    fn own(&self, id: &PersonId) -> bool {
        Asker::own(self, id)
    }

    fn everyone(&self) -> Vec<(&PersonId, Known<'_>)> {
        Asker::everyone(self).collect()
    }

    fn whereabouts(&self, id: &PersonId) -> Result<Whereabouts, String> {
        Asker::whereabouts(self, id)
    }

    fn places(&self) -> Result<Vec<Opening>, String> {
        Asker::places(self)
    }

    fn way(&self, from: &str, to: &Place) -> Result<Result<f64, String>, String> {
        Asker::way(self, from, to)
    }

    fn sightings(&self) -> Result<Vec<Sighting>, String> {
        Asker::sightings(self)
    }

    fn around(&self, at: DVec2, metres: f64) -> Result<Around, String> {
        Asker::around(self, at, metres)
    }

    fn sight(&self, viewer: &str, at: DVec2) -> Result<Option<crate::sight::Sighting>, String> {
        Asker::sight(self, viewer, at)
    }

    fn seen(&self, viewer: &str, metres: f64) -> Result<Vec<String>, String> {
        Asker::seen(self, viewer, metres)
    }

    fn part(&self, site: &str, part: &str) -> Result<Option<Condition>, String> {
        self.valley.part(site, part)
    }

    fn parts(&self, site: &str) -> Result<Vec<Standing>, String> {
        self.valley.parts(site)
    }

    fn building(&self, site: &str) -> bool {
        self.valley.nav.stands(site)
    }

    fn broken(&self) -> Vec<Broken> {
        self.valley.broken()
    }

    fn works(&self) -> Vec<(&Build, Option<&PersonId>, Option<&String>)> {
        Asker::works(self).collect()
    }

    fn losses(&self, since: f64) -> Result<Losses, String> {
        self.of_the_valley("what was lost")?;
        let mut lost = self.valley.losses(since)?;
        // As of blows: of others it hears only whom its own people struck down.
        lost.fallen.retain(|f| {
            let by = (self.valley.people.get(&f.person)).and_then(|p| p.struck_by.as_ref());
            self.own(&f.person) || by.is_some_and(|by| self.own(by))
        });
        Ok(lost)
    }

    fn shut(&self) -> Vec<(&String, Option<String>)> {
        self.valley.shut().collect()
    }

    fn passage(&self, id: &str) -> Option<(bool, Turned)> {
        self.valley.passage(id)
    }

    fn hears(&self, news: &News) -> bool {
        Asker::hears(self, news)
    }

    fn marks(&self, id: &str) -> Result<Vec<String>, String> {
        Asker::marks(self, id)
    }

    fn marked(&self, mark: &str) -> Result<Vec<String>, String> {
        Asker::marked(self, mark)
    }

    fn may_give(&self, order: &ScriptOrder) -> Result<(), String> {
        Asker::may_give(self, &Action::from(order.clone()))
    }

    fn told(&self, why: Denied) -> String {
        Asker::told(self, why)
    }
}
