//! What was lost since a moment that the caller names: who fell, what broke
//! and which work stands still. The falls and breaks are kept by the valley's
//! own time, which goes on across deliveries. All else is read from the
//! register, the orders for work and the delivery when it is asked, so nothing
//! here can differ from what a card says.
use super::{Cache, Reply, physical};
use crate::{
    Kind, TICK_HZ, Trial,
    people::{People, PersonId},
    sightings::Moment,
    state::state,
    traffic::{Traffic, build, still::Still},
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

/// How many falls and breaks are kept. The oldest go first, and an answer that
/// reaches back to one of them says so.
const KEPT: usize = 256;

/// What was lost since then, as the player, the driver and a script read it.
#[derive(Clone, Debug, JsonSchema, PartialEq, Serialize)]
pub struct Losses {
    /// In minutes of the valley's time.
    pub since: f64,
    pub now: Moment,
    /// Whoever fell and whatever broke up to here is not known: it is too old
    /// to be kept, or from before anything was. None if that was all before
    /// `since`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub forgotten: Option<Moment>,
    /// Everybody, of any kind, the latest last.
    pub fallen: Vec<Fell>,
    /// One for each part, as it broke last, the latest last.
    pub broken: Vec<Broke>,
    /// As it is now, whenever it began.
    pub still: Vec<Still>,
}

#[derive(Clone, Debug, JsonSchema, PartialEq, Serialize)]
pub struct Fell {
    pub at: Moment,
    pub person: PersonId,
    pub name: String,
    pub kind: Kind,
    /// The work they had, and the good they made there unless they carried.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub work: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub makes: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub home: Option<String>,
}

#[derive(Clone, Debug, JsonSchema, PartialEq, Serialize)]
pub struct Broke {
    pub at: Moment,
    pub site: String,
    pub part: String,
    /// The parts that came down with it.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub with: Vec<String>,
    pub now: Stands,
    /// The order for work that puts it up again.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub order: Option<String>,
}

#[derive(Clone, Copy, Debug, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Stands {
    Down,
    /// It was put up again.
    Up,
    /// Its site was taken away.
    Gone,
}

/// Every fall and break up to a bound, and whether the player has the answer
/// open.
#[derive(Clone, Default)]
pub(super) struct Record {
    kept: VecDeque<Lost>,
    /// Up to when nothing is known.
    dropped: Option<Moment>,
    /// The `Moment::lived` that the open answer reaches back to.
    shown: Option<u64>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Lost {
    at: Moment,
    what: What,
}

/// An edit is named by its place among all edits, for undo.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum What {
    Fell(PersonId),
    Broke {
        site: String,
        part: String,
        with: Vec<String>,
        edit: usize,
        /// The edit that put it up again, or took its site away.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        over: Option<(usize, Over)>,
    },
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Over {
    Mended,
    Removed,
}

state!(plain Lost);
state!(Record { kept: kept, dropped, shown; });

/// The `Moment::lived` of so many minutes. Before the valley began is all of
/// it.
fn lived(since: f64) -> Result<u64, String> {
    if !since.is_finite() {
        return Err(format!("{since} is no time"));
    }
    Ok((since * f64::from(60 * TICK_HZ)).round() as u64)
}

impl Record {
    fn note(&mut self, at: Moment, what: What) {
        if self.kept.len() == KEPT {
            self.dropped = self.kept.pop_front().map(|old| old.at);
        }
        self.kept.push_back(Lost { at, what });
    }

    /// Nothing was kept up to now.
    pub fn starts(&mut self, now: Moment) {
        self.dropped = Some(now);
    }

    pub fn fell(&mut self, at: Moment, who: &PersonId) {
        self.note(at, What::Fell(who.clone()));
    }

    /// A part broke or was put up again, by the edit of this number.
    pub fn broke(&mut self, at: Moment, id: &str, broken: &physical::Broken, nth: usize) {
        if !broken.mended {
            let (site, part, with) = (id.into(), broken.part.clone(), broken.dropped.clone());
            let (edit, over) = (nth, None);
            return self.note(
                at,
                What::Broke {
                    site,
                    part,
                    with,
                    edit,
                    over,
                },
            );
        }
        self.end(nth, Over::Mended, |site, part| {
            site == id && (part == broken.part || broken.dropped.iter().any(|p| p == part))
        });
    }

    /// These sites were taken away or built anew by the edit of this number.
    pub fn removed(&mut self, nth: usize, gone: impl Fn(&str) -> bool) {
        self.end(nth, Over::Removed, |site, _| gone(site));
    }

    fn end(&mut self, nth: usize, how: Over, which: impl Fn(&str, &str) -> bool) {
        for lost in &mut self.kept {
            if let What::Broke {
                site, part, over, ..
            } = &mut lost.what
                && over.is_none()
                && which(site, part)
            {
                *over = Some((nth, how));
            }
        }
    }

    /// The edit of this number was taken back.
    pub fn undone(&mut self, nth: usize) {
        (self.kept).retain(|lost| !matches!(lost.what, What::Broke { edit, .. } if edit == nth));
        for lost in &mut self.kept {
            if let What::Broke { over, .. } = &mut lost.what {
                over.take_if(|(edit, _)| *edit == nth);
            }
        }
    }

    pub fn show(&mut self, since: Option<f64>) -> Result<(), String> {
        self.shown = since.map(lived).transpose()?;
        Ok(())
    }

    pub fn since(
        &self,
        since: f64,
        now: Moment,
        people: &People,
        t: Option<&Traffic>,
    ) -> Result<Losses, String> {
        let from = lived(since)?;
        let (mut fallen, mut broken) = (Vec::new(), Vec::<Broke>::new());
        for Lost { at, what } in self.kept.iter().filter(|lost| lost.at.lived >= from) {
            match what {
                What::Fell(id) => {
                    // Whoever was taken out of the valley was never here.
                    let Some(p) = people.get(id) else {
                        continue;
                    };
                    fallen.push(Fell {
                        at: *at,
                        person: id.clone(),
                        name: p.name.clone(),
                        kind: p.kind,
                        work: p.work.as_ref().map(|job| job.site.clone()),
                        makes: p.work.as_ref().and_then(|job| job.makes.clone()),
                        home: p.home.clone(),
                    });
                }
                What::Broke {
                    site,
                    part,
                    with,
                    over,
                    ..
                } => {
                    broken.retain(|b| (&b.site, &b.part) != (site, part));
                    let repair = build::Job::Repair {
                        id: site.clone(),
                        part: part.clone(),
                    };
                    let mut works = t.into_iter().flat_map(|t| t.builds());
                    let order = works.find(|b| b.open() && b.work == repair);
                    broken.push(Broke {
                        at: *at,
                        site: site.clone(),
                        part: part.clone(),
                        with: with.clone(),
                        now: match over {
                            None => Stands::Down,
                            Some((_, Over::Mended)) => Stands::Up,
                            Some((_, Over::Removed)) => Stands::Gone,
                        },
                        order: order.map(|b| b.id.clone()),
                    });
                }
            }
        }
        Ok(Losses {
            since,
            now,
            forgotten: self.dropped.filter(|at| at.lived >= from),
            fallen,
            broken,
            still: t.map_or_else(Vec::new, Traffic::still),
        })
    }
}

impl Cache {
    pub(super) fn show_losses(&mut self, since: Option<f64>) -> Result<Reply<'static>, String> {
        self.harm.lost.show(since)?;
        Ok(self.losses_shown().map_or(Reply::Applied, Reply::Losses))
    }

    /// The answer that is open, as things stand now.
    pub(crate) fn losses_shown(&self) -> Option<Losses> {
        let since = self.harm.lost.shown? as f64 / f64::from(60 * TICK_HZ);
        let t = match self.trial() {
            Some(Trial::Traffic(t)) => Some(t),
            _ => None,
        };
        let losses = (self.harm.lost).since(since, self.now(), &self.people, t);
        Some(losses.expect("a time that was shown"))
    }
}
