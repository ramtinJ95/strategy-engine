//! Who has which work, and giving it to somebody else: from the card of the
//! person, and from the card of the building that is short of a hand. Who
//! takes over is for the player to say.
use super::{
    GOLD, MUTED, Survey, Ui,
    controls::{Control, Stage},
    egui,
};
use crate::{Listed, PersonId, people::Job, traffic::Doing, traffic::employ::Opening};
use serde::Serialize;

/// Work at a building that can be given to somebody now.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub(in crate::viewer) struct Vacancy {
    pub site: String,
    /// The good they make there. None for whoever carries.
    pub makes: Option<String>,
    /// How many places are nobody's. None are if somebody has to lose it.
    pub free: usize,
    /// Who is off this job and loses it to whoever is given it.
    pub instead_of: Option<PersonId>,
}

/// Somebody who left their work, as the list has it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub(in crate::viewer) struct LeftWork {
    pub tick: u64,
    pub resident: PersonId,
    pub site: String,
    pub makes: Option<String>,
}

impl Vacancy {
    fn job(&self) -> Job {
        Job {
            site: self.site.clone(),
            makes: self.makes.clone(),
        }
    }
}

impl Survey {
    fn openings(&self) -> Vec<Opening> {
        self.live
            .cache
            .delivery()
            .map_or_else(Vec::new, |t| t.openings())
    }

    /// Every job that can be given to somebody, with the free ones of a kind
    /// as one.
    pub fn vacancies(&self) -> Vec<Vacancy> {
        let mut all: Vec<Vacancy> = Vec::new();
        for o in self.openings() {
            let free = o.free;
            if !(free || (o.yields && o.holder.is_some())) {
                continue;
            }
            let one = Vacancy {
                site: o.job.site,
                makes: o.job.makes,
                free: usize::from(free),
                instead_of: o.holder,
            };
            let same =
                |v: &&mut Vacancy| free && v.free > 0 && v.site == one.site && v.makes == one.makes;
            match all.iter_mut().find(same) {
                Some(v) => v.free += 1,
                None => all.push(one),
            }
        }
        all
    }

    pub(super) fn job_words(&self, site: &str, makes: Option<&str>) -> String {
        match makes {
            Some(good) => format!("making {good} at {}", self.site_name(site)),
            None => format!("carrying from {}", self.site_name(site)),
        }
    }

    /// Why somebody cannot be given this work, as the order itself would say.
    fn bars(&self, p: &Listed, job: &Job) -> Option<String> {
        self.live.cache.delivery()?.bars(&p.id, p.kind, job)
    }

    /// Whether somebody still has the place at their work. Nobody who fell
    /// does once it was given on.
    pub(super) fn has_place(&self, p: &Listed) -> bool {
        let t = self.live.cache.delivery();
        let seat = t.and_then(|t| Some(&t.agents[t.seat(&p.id)?]));
        !p.fallen() || seat.is_some_and(|a| a.lane.is_some())
    }

    pub(super) fn works_at(&self, p: &Listed) -> &'static str {
        if self.has_place(p) {
            "Works at"
        } else {
            "Worked at"
        }
    }

    /// Everyone who can be given this work now, whoever has none first, and
    /// then whoever could if they were not under an order, with why.
    fn candidates(&self, job: &Vacancy) -> Vec<(Listed, Option<String>)> {
        let people = self.live.cache.listing().unwrap_or_default();
        let t = self.live.cache.delivery();
        let held =
            |p: &Listed| t.is_some_and(|t| t.seat(&p.id).is_some_and(|s| t.held(s).is_some()));
        let mut people: Vec<_> = (people.into_iter())
            .map(|p| (self.bars(&p, &job.job()), p))
            .filter(|(why, p)| why.is_none() || held(p) && !p.fallen())
            .map(|(why, p)| (p, why))
            .collect();
        people.sort_by_key(|(p, why)| (why.is_some(), p.work.is_some()));
        people
    }

    fn employ(&self, who: &PersonId, job: Vacancy) -> Control {
        Control::Employ {
            carrier: who.clone(),
            site: job.site,
            makes: job.makes,
            instead_of: job.instead_of,
        }
    }

    /// The work that somebody can be given, for their card and their line in
    /// the house they live in.
    pub(super) fn work_menu(&self, ui: &mut Ui, who: &Listed) -> Option<Control> {
        let mut jobs = self.vacancies();
        jobs.retain(|job| self.bars(who, &job.job()).is_none());
        let mut control = None;
        ui.add_enabled_ui(!jobs.is_empty(), |ui| {
            let menu = ui.menu_button("Give work…", |ui| {
                for job in jobs {
                    let mut text = crate::viewer::format::capital(
                        &self.job_words(&job.site, job.makes.as_deref()),
                    );
                    if let Some(old) = &job.instead_of {
                        text += &format!(" · instead of {}", self.person_name(old));
                    }
                    if ui.button(text).clicked() {
                        control = Some(self.employ(&who.id, job));
                        ui.close();
                    }
                }
            });
            menu.response.on_disabled_hover_ui(|ui| {
                // Nothing here is for them, or nothing is free.
                let all = self.openings();
                let mut why = all.iter().map(|o| self.bars(who, &o.job));
                let why = why.next().flatten().filter(|_| why.all(|w| w.is_some()));
                ui.label(why.map_or(
                    "No work is free · Take somebody off theirs first".into(),
                    |why| self.blocker(&why),
                ));
            });
        });
        control
    }

    /// The work at a building that waits for somebody, and who could do it.
    pub(super) fn vacancy_lines(&self, ui: &mut Ui, site: &str) -> Option<Control> {
        let mut control = None;
        let openings = self.openings();
        for o in openings.iter().filter(|o| o.leaves && o.job.site == site) {
            if let Some(who) = &o.holder {
                let who = self.person_name(who);
                ui.label(format!(
                    "{who} leaves · Their place is free after this trip"
                ));
            }
        }
        for job in self.vacancies().into_iter().filter(|v| v.site == site) {
            let what = match &job.makes {
                Some(good) => format!("to make {good}"),
                None => "to carry".into(),
            };
            let text = match &job.instead_of {
                Some(who) => format!("{} is off the job · {what}", self.person_name(who)),
                None if job.free == 1 => format!("1 place free {what}"),
                None => format!("{} places free {what}", job.free),
            };
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(GOLD, text);
                let label = match &job.instead_of {
                    Some(who) => format!("Replace {}…", self.person_name(who)),
                    None => "Give to…".into(),
                };
                ui.menu_button(label, |ui| {
                    egui::ScrollArea::vertical()
                        .max_height(260.)
                        .show(ui, |ui| {
                            let people = self.candidates(&job);
                            if people.is_empty() {
                                ui.colored_label(MUTED, "Nobody here can do it");
                            }
                            for (who, why) in people {
                                if let Some(why) = why {
                                    let row = egui::Button::new(self.blocker(&why));
                                    ui.add_enabled(false, row);
                                    continue;
                                }
                                let now = match &who.work {
                                    Some(site) => self.job_words(site, who.makes.as_deref()),
                                    None => "without work".into(),
                                };
                                let row = format!("{} · {now}", who.name);
                                if ui.button(row).clicked() {
                                    control = Some(self.employ(&who.id, job.clone()));
                                    ui.close();
                                }
                            }
                        });
                });
            });
        }
        control
    }

    /// Everyone who left their work in this delivery, the latest first.
    fn left_work(&self) -> Vec<LeftWork> {
        let left = (self.live.cache.delivery()).map_or_else(Vec::new, |t| t.left_jobs());
        (left.into_iter())
            .map(|(tick, resident, Job { site, makes })| LeftWork {
                tick,
                resident,
                site,
                makes,
            })
            .collect()
    }

    /// Those of them the player has not read of.
    pub fn left_unread(&self) -> Vec<LeftWork> {
        let mut left = self.left_work();
        left.retain(|l| !self.group.left.contains(l));
        left
    }

    pub(super) fn read_left(&mut self) {
        self.group.left = self.left_work();
    }

    /// Who left which work and has which now, a line for each.
    pub(super) fn left_line(&self, left: &LeftWork) -> String {
        let now = match self.live.cache.person(&left.resident) {
            Ok(p) if p.fallen() => "fell".into(),
            Ok(p) => match &p.work {
                Some(site) => format!("now {}", self.job_words(site, p.makes.as_deref())),
                None => "now without work".into(),
            },
            Err(_) => "gone".into(),
        };
        let old = self.job_words(&left.site, left.makes.as_deref());
        let who = self.person_name(&left.resident);
        format!("{who} left {old} · {now}")
    }

    /// Whoever takes up other work once they are home from their trip.
    pub(super) fn coming_lines(&self) -> Vec<String> {
        let comes = self.openings().into_iter().filter_map(|o| {
            let work = self.job_words(&o.job.site, o.job.makes.as_deref());
            Some(format!(
                "{} finishes a trip first, then {work}",
                self.person_name(&o.comer?)
            ))
        });
        comes.collect()
    }

    /// The work somebody on a trip takes up after it.
    pub(super) fn next_work(&self, seat: usize) -> Option<String> {
        let job = self.live.cache.delivery()?.next_job(seat)?;
        Some(crate::viewer::format::capital(
            &self.job_words(&job.site, job.makes.as_deref()),
        ))
    }

    /// Where someone without work here goes: to their house.
    pub(super) fn goes_home(&self, seat: usize) -> Option<String> {
        let t = self.live.cache.delivery()?;
        let a = &t.agents[seat];
        let home = self.live.cache.person(a.person.as_ref()?).ok()?.home?;
        let walks = matches!(t.doing(seat), Ok(Doing::Walking));
        (a.lane.is_none() && walks && a.walk.as_ref()?.to.is_none()).then(|| self.site_name(&home))
    }
}
