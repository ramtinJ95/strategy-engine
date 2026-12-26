//! Who looks at whom in the live valley, and when what they saw is told.
//! A look is asked on the valley's own tick and answered on the sight
//! thread. Its answer is taken a fixed number of ticks later. If it is not
//! there by then the tick waits for it, so that one trace is one valley.
use super::{Cache, sight::Asked};
use crate::{
    PersonId, Trial,
    people::Person,
    script::Report,
    sightings::{Account, Book, Glimpse, Moment, Told, rules},
    state::{Saved, state},
    traffic::walk::{Phase, Place},
};
use glam::{DVec2, Vec3Swizzles};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    sync::mpsc::Receiver,
    time::{Duration, Instant},
};

/// Grid parameters for a ground-survey look, avoiding materialising every square center.
pub(super) struct GroundGrid {
    pub across: usize,
    pub square: u16,
    pub corner: f64,
}

/// Everyone who looks at one tick, and what there is to see.
pub(super) struct Round {
    pub lookers: Vec<Looker>,
    pub others: Vec<(PersonId, DVec2)>,
    /// Where someone was seen before.
    pub places: Vec<[f64; 2]>,
    /// The ground grid on a look that takes it in.
    pub ground: Option<GroundGrid>,
    pub asked: Asked,
}

pub(super) struct Looker {
    pub who: PersonId,
    pub feet: DVec2,
    /// Whether the valley is told what they see.
    pub tells: bool,
    /// Everyone of the kinds they strike at sight.
    pub seeks: Vec<(PersonId, DVec2)>,
}

pub(super) type Seen = Result<(Vec<Glimpse>, Duration), String>;

/// A look under way.
struct Look {
    at: Moment,
    due: u64,
    answer: Answer,
}

enum Answer {
    Awaited(Receiver<Seen>),
    Here(Vec<Glimpse>),
}

#[derive(Default)]
pub(super) struct Sightings {
    now: Moment,
    /// When the delivery under way began, or whatever goes on without one.
    began: Option<Moment>,
    pub(super) book: Book,
    look: Option<Look>,
    /// Nobody has looked yet on the tick it is now.
    unlooked: bool,
    /// What was never told when the last delivery ended.
    lost: BTreeMap<PersonId, Account>,
    /// The longest wait for a look, and the longest look.
    held: Duration,
    took: Duration,
}

state!(Look { kept: at, due, answer; });
state!(Sightings {
    kept: now, began, book, look, unlooked, lost;
    made: held = Duration::ZERO, took = Duration::ZERO;
});

impl Saved for Answer {
    fn write(&self) -> Result<Value, String> {
        match self {
            Self::Here(glimpses) => glimpses.write(),
            Self::Awaited(_) => Err("is still awaited".into()),
        }
    }
    fn read(from: Value) -> Result<Self, String> {
        Saved::read(from).map(Self::Here)
    }
}

impl Sightings {
    /// Whether everyone it names, and in the look under way, is `known`.
    pub fn names_only(&self, known: impl Fn(&PersonId) -> bool) -> bool {
        let looked = self.look.iter().flat_map(|look| match &look.answer {
            Answer::Here(glimpses) => glimpses.as_slice(),
            Answer::Awaited(_) => &[],
        });
        let looked = looked.flat_map(|g| {
            g.people
                .iter()
                .chain(&g.sought)
                .map(|(who, _)| who)
                .chain([&g.by])
        });
        self.book.people().chain(looked).all(known)
    }

    /// The same time over other land.
    pub fn elsewhere(&self) -> Self {
        Self {
            now: self.now,
            ..Self::default()
        }
    }
}

impl Moment {
    fn pass(&mut self, ticks: u64, clock: crate::Environment) {
        self.tick += ticks;
        self.lived += ticks * clock.rate();
        self.minute = clock.minute();
    }
}

impl Look {
    /// Wait for the answer and keep it until it is due.
    fn arrive(&mut self) -> Result<Option<[Duration; 2]>, String> {
        let Answer::Awaited(answer) = &self.answer else {
            return Ok(None);
        };
        let began = Instant::now();
        let (glimpses, took) = answer.recv().map_err(|e| e.to_string())??;
        self.answer = Answer::Here(glimpses);
        Ok(Some([began.elapsed(), took]))
    }
}

/// The ground by how long ago somebody told of seeing it.
#[cfg(feature = "viewer")]
pub(crate) struct Territory {
    pub across: usize,
    square: f64,
    /// Row by row from the north-west, in civil minutes; none if untold.
    pub ages: Vec<Option<u64>>,
}

#[cfg(feature = "viewer")]
impl Territory {
    pub fn any(&self) -> bool {
        self.ages.iter().any(Option::is_some)
    }

    pub fn corner(&self, cell: [usize; 2]) -> DVec2 {
        let half = self.across as f64 * 0.5;
        (DVec2::from(cell.map(|n| n as f64)) - half) * self.square
    }
}

impl Cache {
    /// Whose news was lost since this was asked last.
    #[cfg(feature = "viewer")]
    pub(crate) fn lost_news(&mut self) -> Vec<PersonId> {
        std::mem::take(&mut self.sightings.lost)
            .into_keys()
            .collect()
    }

    #[cfg(feature = "viewer")]
    pub(crate) fn territory(&self) -> Territory {
        let book = &self.sightings.book;
        let now = self.now();
        let blank;
        let mut ground = &book.known.ground;
        if book.known.told_of()[1] == 0 {
            blank = book.blank(self.side);
            ground = &blank;
        }
        let ages: Vec<_> = (ground.squares())
            .map(|(_, _, seen)| seen.map(|lived| now.since(lived)))
            .collect();
        let across = ages.len().isqrt();
        Territory {
            across,
            square: f64::from(self.side) / across as f64,
            ages,
        }
    }

    /// The valley's own time. It goes on across deliveries.
    pub(crate) fn now(&self) -> Moment {
        Moment {
            minute: self.environment.minute(),
            ..self.sightings.now
        }
    }

    /// Let time pass: the time of day, the trial if there is one, and what
    /// people see and tell meanwhile. After each tick, blows land first and
    /// whoever follows somebody finds a way. Then what is built through
    /// stands. Then a rule hears the news, also what somebody just told, and
    /// what it orders comes before anybody looks. Stops at a tick that still
    /// waits for any of that.
    pub(super) fn pass(&mut self, ticks: u32) -> Result<(), String> {
        let goal = self.sightings.now.tick + u64::from(ticks);
        while self.sightings.now.tick < goal {
            if !self.hear_out(self.patience)? {
                return Ok(());
            }
            let ticks = (self.next_stop(goal) - self.sightings.now.tick) as u32;
            let next = self.trial().and_then(|t| self.next_harm(t.tick()));
            let (passed, result) = match self.prepared.as_mut().map(|p| &mut p.trial) {
                None => (ticks, Ok(())),
                Some(trial) => {
                    let before = trial.tick();
                    let result = match trial {
                        Trial::Traffic(t) => {
                            // A place of work with a part down makes nothing.
                            if let Some(nav) = &self.worker.navigation {
                                let down = |site: &str| nav.passages.get(site)?.broken.first();
                                t.parts_down(|site| down(site).map(String::as_str));
                            }
                            // What is due about harm is on its own tick.
                            let goal = before + u64::from(ticks);
                            (self.slot).advance(t, next.map_or(goal, |next| next.min(goal)))
                        }
                        Trial::Solo(_) => {
                            let rule = &mut crate::traffic::Dispatcher::Native;
                            trial
                                .advance(ticks, crate::session::StepReply::Trial, rule)
                                .map(drop)
                        }
                    };
                    (trial.passed(before, ticks, result.is_err()), result)
                }
            };
            self.environment.advance(passed);
            (self.sightings.now).pass(passed.into(), self.environment);
            result?;
            self.sightings.unlooked = true;
            self.strikes()?;
            let tick = self.trial().map(|t| t.tick());
            if let Some(tick) = tick.filter(|_| passed > 0) {
                self.heal(tick);
            }
            self.untold = true;
        }
        self.hear_out(self.patience).map(drop)
    }

    /// The next tick on which somebody may look or have something to tell.
    fn next_stop(&self, goal: u64) -> u64 {
        let s = &self.sightings;
        // Whoever has news may come to a door on any tick.
        if !s.book.carried.is_empty() {
            return s.now.tick + 1;
        }
        let every = rules().every;
        let next = (s.now.tick / every + 1) * every;
        let due = s.look.as_ref().map_or(u64::MAX, |look| look.due);
        goal.min(next).min(due.max(s.now.tick + 1))
    }

    /// Take the look that is due and hear whoever came to tell. No rule is at
    /// the news of a tick now, so the look can read the land.
    pub(super) fn tell(&mut self) -> Result<Vec<Report>, String> {
        let now = self.now();
        if self
            .sightings
            .look
            .as_ref()
            .is_some_and(|l| l.due <= now.tick)
        {
            self.await_look()?;
            let look = self.sightings.look.take().expect("just there");
            let Answer::Here(glimpses) = look.answer else {
                unreachable!("just awaited")
            };
            for glimpse in glimpses {
                if let Some(Trial::Traffic(t)) = self.prepared.as_mut().map(|p| &mut p.trial) {
                    t.sees(&glimpse.by, &glimpse.sought);
                }
                // Whoever fell since has nobody to tell.
                if !self.people.get(&glimpse.by).is_some_and(Person::fallen) {
                    self.sightings.book.note(glimpse, look.at, self.side);
                }
            }
            self.strike();
        }
        self.hear(now)
    }

    /// Look, once on each tick that somebody may look on.
    pub(super) fn look(&mut self) -> Result<(), String> {
        if !std::mem::take(&mut self.sightings.unlooked) {
            return Ok(());
        }
        let now = self.now();
        let rules = rules();
        if now.tick.is_multiple_of(rules.every) && self.sightings.look.is_none() {
            let ground = now.tick.is_multiple_of(rules.ground.every);
            if let Some(round) = self.round(ground)? {
                let answer = self.worker.watcher(self.side)?.look(round)?;
                self.sightings.look = Some(Look {
                    at: now,
                    due: now.tick + rules.every,
                    answer: Answer::Awaited(answer),
                });
            }
        }
        Ok(())
    }

    /// Have the answer to the look under way. The storage owner must not
    /// take an edit while somebody still looks at the land before it.
    pub(super) fn await_look(&mut self) -> Result<(), String> {
        let s = &mut self.sightings;
        let Some(look) = &mut s.look else {
            return Ok(());
        };
        match look.arrive() {
            Ok(None) => Ok(()),
            Ok(Some([held, took])) => {
                (s.held, s.took) = (s.held.max(held), s.took.max(took));
                Ok(())
            }
            Err(e) => {
                s.look = None;
                Err(e)
            }
        }
    }

    /// A new delivery, or the end of one. Whoever is out by then still has it
    /// to tell what they saw. What the others had not told is told by nobody.
    pub(super) fn gather(&mut self, delivery: bool) {
        let now = self.now();
        (self.sightings.look, self.sightings.unlooked) = (None, false);
        self.sightings.began = delivery.then_some(now);
        let out = |id: &PersonId| self.people.get(id).is_some_and(|p| p.out.is_some());
        let (stay, lost): (_, BTreeMap<_, _>) = std::mem::take(&mut self.sightings.book.carried)
            .into_iter()
            .partition(|(id, _)| out(id));
        self.sightings.book.carried = stay;
        self.sightings.lost.extend(lost);
    }

    /// What somebody who fell had not told is told by nobody.
    pub(super) fn silence(&mut self, who: &PersonId) {
        let carried = self.sightings.book.carried.remove(who);
        let lost = carried.map(|account| (who.clone(), account));
        self.sightings.lost.extend(lost);
    }

    /// Forget whoever was never here, as after an undo or once they are
    /// removed. Someone new may get their number, so a look that may have
    /// seen them ends with them.
    pub(super) fn forget(&mut self) {
        self.sightings.look = None;
        self.strike();
    }

    pub(super) fn strike(&mut self) {
        let people = &self.people;
        self.sightings.book.keep(|id| people.name(id).is_some());
    }

    fn round(&self, ground: bool) -> Result<Option<Round>, String> {
        let Some(t) = self.walked() else {
            return Ok(None);
        };
        let placed = |a: &crate::traffic::Agent| Some((a.person.clone()?, a.at()?.xz()));
        let looker = |a: &crate::traffic::Agent| {
            let off = rules().looks.holds(a.off || a.lane.is_none());
            let (tells, seeks) = (a.kind.sees() && a.kind.tells() && off, a.seeks());
            if !tells && seeks.is_empty() {
                return None;
            }
            let (who, feet) = placed(a)?;
            let sought = |a: &&crate::traffic::Agent| seeks.contains(&a.kind);
            let seeks = if seeks.is_empty() {
                Vec::new()
            } else {
                // Also those who lie there: they see that, too.
                (t.agents.iter().enumerate().filter(|(_, a)| sought(a)))
                    .filter_map(|(seat, a)| Some((a.person.clone()?, t.body(seat)?.xz())))
                    .collect()
            };
            Some(Looker {
                who,
                feet,
                tells,
                seeks,
            })
        };
        let lookers: Vec<_> = t.agents.iter().filter_map(looker).collect();
        if lookers.is_empty() {
            return Ok(None);
        }
        let ground = ground.then(|| {
            let square = self.sightings.book.square();
            let across = self.side as usize / usize::from(square);
            let corner = across as f64 * f64::from(square) * -0.5;
            GroundGrid {
                across,
                square,
                corner,
            }
        });
        Ok(Some(Round {
            lookers,
            others: (t.agents.iter().filter(|a| !a.kind.tells()))
                .filter_map(placed)
                .collect(),
            places: self.sightings.book.places(),
            ground,
            asked: self.asked()?,
        }))
    }

    /// The layout and the air somebody looks at now.
    pub(super) fn asked(&self) -> Result<Asked, String> {
        let layout = self.worker.navigation.clone();
        Ok(Asked {
            air: self.environment.seeing(self.window.bounds[0].into()),
            layout: layout.ok_or("package has no navigation section")?,
            revision: self.revision,
        })
    }

    /// The door somebody is behind, or has come to and waits by.
    fn door_of(&self, id: &PersonId) -> Option<&str> {
        let seat = self.walked().and_then(|t| Some((t, t.seat(id)?)));
        if let Some((t, seat)) = seat {
            if let Some(walk) = t.agents[seat].walk.as_deref()
                && walk.phase == Phase::Stands
                && !walk.barred
                && let Some(Place::Site(site)) = &walk.to
            {
                return Some(site.as_str());
            }
            self.people.get(id)?;
            if t.body(seat).is_some() {
                return None;
            }
            return t.inside(seat).ok();
        }
        let person = self.people.get(id)?;
        if person.out.as_ref().and_then(|out| out.point()).is_some() {
            return None;
        }
        person
            .home
            .as_deref()
            .or_else(|| person.work.as_ref().map(|job| job.site.as_str()))
    }

    /// Whether whoever comes to this building tells there what they saw.
    pub(crate) fn takes_reports(&self, site: &str) -> bool {
        let door = |nav: &super::Navigation| nav.paths.get(site).map(|door| door.role);
        let role = self.worker.navigation.as_deref().and_then(door);
        role.is_some_and(|role| role.entry().reports)
    }

    /// Everyone with news who is where it is handed in tells it, by id. What
    /// each told of people that the valley did not know.
    fn hear(&mut self, now: Moment) -> Result<Vec<Report>, String> {
        let there = |id: &PersonId| {
            let site = self.door_of(id).filter(|site| self.takes_reports(site))?;
            Some((id.clone(), site.to_owned()))
        };
        let carried = self.sightings.book.carried.keys();
        let there: Vec<_> = carried.filter_map(there).collect();
        let mut reports = Vec::new();
        for (by, site) in there {
            let news = self.sightings.book.hand_in(&by, now);
            if news.is_empty() || !self.slot.listens() {
                continue;
            }
            let mut people = (self.sightings.book.known).list(now, |id| self.people.called(id))?;
            people.retain(|s| news.contains(&s.who));
            reports.push(Report {
                tick: self.trial_tick().unwrap_or(0),
                minute: now.minute,
                time: now.minutes(),
                by,
                site,
                people,
            });
        }
        Ok(reports)
    }

    /// What someone has yet to tell, as their card says it.
    #[cfg(feature = "viewer")]
    pub(crate) fn untold(
        &self,
        person: &PersonId,
    ) -> Result<Option<crate::sightings::Untold>, String> {
        let book = &self.sightings.book;
        book.untold(person, self.now(), |id| self.people.called(id))
    }

    /// What the valley knows, or what one person has yet to tell.
    pub(crate) fn told(
        &self,
        person: Option<&PersonId>,
        at: Option<[f64; 2]>,
    ) -> Result<Told, String> {
        let none = Account::default();
        let s = &self.sightings;
        let account = match person {
            None => &s.book.known,
            Some(id) => {
                self.person(id)?;
                s.book.carried.get(id).unwrap_or(&none)
            }
        };
        if let Some(at) = at {
            super::check_point(self.side, at.into())?;
        }
        let now = self.now();
        let ms = |d: Duration| d.as_secs_f64() * 1e3;
        Ok(Told {
            now,
            began: s.began,
            sightings: account.list(now, |id| self.people.called(id))?,
            squares: account.told_of(),
            square: account.square(),
            at: at.map(|at| account.ground_at(at.into(), now)),
            held_ms: ms(s.held),
            took_ms: ms(s.took),
        })
    }
}
