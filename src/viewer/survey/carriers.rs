//! A carrier the player picked: what they carry and for whom, where they
//! are going, what they wait for, and a view that stays on them. It all
//! comes from the delivery's own state; goods and places are its data.
use super::{
    MUTED, Survey, Ui,
    controls::{Control, Stage},
    egui,
};
use crate::traffic::{
    Resident, State, TrafficStatus,
    recall::Phase,
    walk::{self, Place},
};
use crate::{At, Listed, PersonId};
use glam::Vec2;
use serde::Serialize;

/// The picked carrier in a driver reply.
#[derive(Serialize)]
pub(in crate::viewer) struct Picked<'a> {
    name: String,
    /// Whether the view stays on them.
    following: bool,
    person: Listed,
    resident: Resident<'a>,
}

/// Who lives in a building and who works from it, as its card says.
#[derive(Serialize)]
pub(in crate::viewer) struct Household {
    pub lives: Vec<Listed>,
    pub works: Vec<Listed>,
    /// Whom the work here waits for.
    pub waits_for: Vec<PersonId>,
}

impl Survey {
    /// The seat of whom the player picked, while they carry in a delivery.
    pub(super) fn carrier(&self) -> Option<usize> {
        self.live.cache.delivery()?.seat(self.carrier.as_ref()?)
    }

    /// Who has a seat in the delivery.
    pub(super) fn person(&self, seat: usize) -> Option<&PersonId> {
        let t = self.live.cache.delivery()?;
        t.agents.get(seat)?.person.as_ref()
    }

    pub(super) fn carrier_name(&self, seat: usize) -> String {
        let Some(t) = self.live.cache.delivery() else {
            return "Carrier".into();
        };
        let who = t.agents[seat].who(seat);
        match t.works_on(seat) {
            Some(job) => {
                let good = super::barriers::title(&job.process.output.good);
                format!("{good} maker {who}")
            }
            None => format!("Carrier {who}"),
        }
    }

    pub fn household(&self) -> Option<Household> {
        let id = self.selected.as_deref()?;
        self.live.role(id)?;
        let people = self.live.cache.listing().ok()?;
        let of = |place: fn(&Listed) -> &Option<String>| {
            (people.iter().filter(|p| place(p).as_deref() == Some(id)))
                .cloned()
                .collect()
        };
        let delivery = self.live.cache.delivery();
        let jobs = (delivery.iter()).flat_map(|t| {
            t.supply
                .iter()
                .flat_map(|b| &b.production)
                .map(move |job| (t, job))
        });
        Some(Household {
            waits_for: (jobs.filter(|(_, job)| job.process.site == id))
                .flat_map(|(t, job)| t.waits_for(job).into_iter().map(|i| &t.agents[i]))
                .filter_map(|a| a.person.clone())
                .collect(),
            lives: of(|p| &p.home),
            works: of(|p| &p.work),
        })
    }

    /// The people of the selected building. Whoever carries can be picked.
    pub(super) fn household_lines(&self, ui: &mut Ui) -> Option<Control> {
        let Household {
            lives,
            works,
            waits_for,
        } = self.household()?;
        let delivery = self.live.cache.delivery();
        let mut control = None;
        for (title, people) in [("Lives here", lives), ("Works here", works)] {
            if people.is_empty() {
                continue;
            }
            ui.colored_label(MUTED, format!("{title} · {}", people.len()));
            for person in people {
                let site = |id: &Option<String>| id.as_deref().map(|id| self.site_name(id));
                let tie = if title == "Lives here" {
                    site(&person.work).map_or("No work".into(), |s| format!("Works at {s}"))
                } else if let Some(good) = &person.makes {
                    format!("Makes {good}")
                } else {
                    site(&person.home).map_or("No house".into(), |s| format!("Lives in {s}"))
                };
                let at = match &person.at {
                    At::Site(id) if person.home.as_ref() == Some(id) => "At home".into(),
                    At::Site(id) => format!("At {}", self.site_name(id)),
                    At::Ground(_) => "Out on the road".into(),
                };
                let mut line = format!("{} · {tie} · {at}", person.id);
                let seat = delivery.and_then(|t| Some(&t.agents[t.seat(&person.id)?]));
                if let Some(agent) = seat {
                    if agent.off {
                        line += " · Off the job";
                    }
                    if ui.link(line).on_hover_text("Click for details").clicked() {
                        control = Some(Control::SelectCarrier { id: person.id });
                    }
                } else {
                    ui.label(line);
                }
            }
        }
        for who in waits_for {
            ui.colored_label(super::GOLD, format!("Work here waits for {who}"));
        }
        control
    }

    /// Whom the next click on the map sends somewhere.
    pub(super) fn sending(&self) -> Option<usize> {
        (self.sending == self.carrier).then(|| self.carrier())?
    }

    /// The place a click there names: a building, or a point of a road.
    pub(super) fn place_at(&self, camera: super::Camera, pixel: glam::DVec2) -> Option<Place> {
        let cache = &self.live.cache;
        let site = cache.pick_site(camera, pixel, self.cutaway.as_deref());
        if let Some(id) = site.filter(|id| self.entrances.contains(id)) {
            return Some(Place::Site(id));
        }
        let ground = cache.ground_pick(camera, pixel)?;
        self.road_under(glam::dvec2(ground.x, ground.z))?;
        Some(Place::Road([ground.x, ground.z]))
    }

    pub fn picked(&self) -> Option<Picked<'_>> {
        let id = self.carrier()?;
        Some(Picked {
            name: self.carrier_name(id),
            following: self.navigation.leading(),
            person: self.live.cache.person(self.person(id)?).ok()?,
            resident: self.live.cache.delivery()?.resident(id).ok()?,
        })
    }

    /// Where a carrier is seen, or the building they are in.
    pub(super) fn carrier_at(&self, id: usize) -> Option<Vec2> {
        let t = self.live.cache.delivery()?;
        if let Some((_, at, _)) = t.figures().find(|f| f.0 == id) {
            return Some(Vec2::new(at.x as f32, at.z as f32));
        }
        Some(
            self.live
                .cache
                .loaded_site(t.inside(id).ok()?)?
                .center
                .as_vec2(),
        )
    }

    pub(super) fn pick_carrier(&mut self, id: PersonId) -> Result<usize, String> {
        let t = self.live.cache.delivery().ok_or("no delivery is running")?;
        let seat = (t.seat(&id)).ok_or_else(|| format!("{id} has no work in this delivery"))?;
        if self.carrier.as_ref() != Some(&id) {
            super::controls::Stage::set_selected(self, None);
            self.carrier = Some(id);
        }
        Ok(seat)
    }

    /// Keep the view on a carrier until the player moves it, or let go.
    pub(super) fn follow_carrier(&mut self, id: Option<PersonId>) -> Result<(), String> {
        let Some(id) = id else {
            self.navigation.release();
            return Ok(());
        };
        let seat = self.pick_carrier(id)?;
        let at = self.carrier_at(seat);
        self.navigation.release();
        self.navigation
            .lead(at.ok_or("this carrier is outside the loaded land")?);
        Ok(())
    }

    /// Move the view along with whom it follows, before input is read.
    pub(super) fn lead_view(&mut self) {
        if self.navigation.leading()
            && let Some(at) = self.carrier().and_then(|id| self.carrier_at(id))
        {
            self.navigation.lead(at);
        }
    }

    /// Nobody stays picked once their delivery is gone.
    pub(super) fn check_carrier(&mut self) {
        if self.carrier.is_some() && self.carrier().is_none() {
            super::controls::Stage::set_selected(self, None);
        }
    }

    /// What a carrier's card says, a label and its text on each row.
    fn carrier_facts(&self, id: usize) -> Option<Vec<(&'static str, String)>> {
        let mut facts = self.errand(id)?;
        let person = self.live.cache.person(self.person(id)?).ok()?;
        let site = |id: Option<String>| id.map(|id| self.site_name(&id));
        facts.push(("Home", site(person.home).unwrap_or("No house".into())));
        facts.push(("Works at", site(person.work).unwrap_or("Nowhere".into())));
        Some(facts)
    }

    /// What they are doing now.
    fn errand(&self, id: usize) -> Option<Vec<(&'static str, String)>> {
        let name = |id| self.carrier_name(id);
        let t = self.live.cache.delivery()?;
        let r = t.resident(id).ok()?;
        let site = |id: &str| self.site_name(id);
        // A building may be gone since. Its road is not.
        let place = |to: &Place| match to {
            Place::Site(id) if self.entrances.contains(id) => site(id),
            Place::Road(at) if let Some(road) = self.road_under((*at).into()) => {
                self.road_name(&road)
            }
            _ => "the road".into(),
        };
        let state = r.agent.state;
        let order = r.request.and_then(|i| t.supply.as_ref()?.requests.get(i));
        let off = r.agent.off;
        let stuck = (t.status == TrafficStatus::Stalled)
            .then(|| t.held_up_by(id))
            .flatten();
        if let Some(walk) = r.agent.walk.as_deref()
            && walk.phase != walk::Phase::Pending
        {
            let to = (walk.to.as_ref()).map_or_else(|| site(r.from), place);
            let still = walk.phase == walk::Phase::Stands;
            let now = match walk.waits_for {
                _ if still => format!("Waits by {to}"),
                _ if let Some(who) = stuck => {
                    format!("Held up by {} · Send them elsewhere", name(who))
                }
                _ if !self.playback.playing() => format!("Walks to {to} · Press Play"),
                Some(who) => format!("Lets {} by", name(who)),
                None => format!("Walks to {to}"),
            };
            let then = match (off, walk.waits_for) {
                (_, Some(_)) => format!("Walks to {to}"),
                (true, _) => "Off the job".into(),
                (false, _) => "To work".into(),
            };
            return Some(vec![
                ("Now", now),
                ("Then", then),
                ("Carries", "Nothing".into()),
            ]);
        }
        let now = match state {
            _ if let Some(recall) = r.agent.recall.as_deref()
                && r.agent.position.is_some() =>
            {
                match recall.phase {
                    Phase::On { .. } => "Walks on to where there is room to turn back".into(),
                    Phase::Aside { .. } if t.followed(id) => {
                        "Turns back · Lets the others by".into()
                    }
                    Phase::Aside { .. } => "Turns back".into(),
                    _ if state == State::Waiting => "Waits for the way back to clear".into(),
                    _ => format!("Takes the load back to {}", site(r.to)),
                }
            }
            State::Idle => {
                let why = match t.status {
                    _ if off => "Off the job".into(),
                    _ if let Some(job) = t.works_on(id)
                        && let Some(board) = &t.supply =>
                    {
                        super::super::playback::station_state(job, board, t)
                    }
                    TrafficStatus::Complete => "Every order is delivered".into(),
                    TrafficStatus::Shortage => "Nothing left to carry".into(),
                    _ => "Waits for the next load".into(),
                };
                format!("At {} · {why}", site(r.from))
            }
            State::Queued if r.held => "Told to wait before setting out".into(),
            State::Queued if let Some(who) = r.yield_walker => {
                format!("Lets {} by first", name(who))
            }
            State::Queued if r.yield_to.is_some() => "Lets another crew through first".into(),
            State::Queued => "About to set out".into(),
            State::Walking if r.returning => format!("Walks back to {}", site(r.to)),
            State::Walking => format!("Walks to {}", site(r.to)),
            State::Waiting if let Some(who) = stuck => {
                format!("Held up by {} · Send them elsewhere", name(who))
            }
            State::Waiting => "Waits for the one ahead".into(),
            State::Blocked => "Stopped · The way is blocked".into(),
            State::Arrived => format!("At {} · Waits for the rest of the crew", site(r.to)),
        };
        let mut facts = vec![("Now", now)];
        if let Some(walk) = &r.agent.walk {
            let to = walk.to.as_ref().map_or("the road".into(), place);
            facts.push(("Then", format!("Off the job · Walks to {to}")));
        } else if off && state != State::Idle {
            facts.push(("Then", "Off the job".into()));
        }
        let load = match order {
            Some(order) if r.carrying => format!("1 {}", order.demand.good),
            _ if r.carrying => "A load".into(),
            Some(order) if state == State::Queued && !r.returning => {
                format!("Nothing yet · 1 {} is set aside", order.demand.good)
            }
            _ => "Nothing".into(),
        };
        facts.push(("Carries", load));
        if state != State::Idle {
            facts.push(("Way", format!("{} to {}", site(r.from), site(r.to))));
        }
        if let Some(order) = order {
            let d = &order.demand;
            facts.push((
                "Order",
                format!(
                    "{} {} for {} · {} there",
                    d.units,
                    d.good,
                    site(&d.to),
                    order.delivered
                ),
            ));
        }
        Some(facts)
    }

    pub(super) fn carrier_card(&mut self, ui: &mut Ui, id: usize) {
        self.card_title(ui, self.carrier_name(id));
        let (Some(facts), Some(person)) = (self.carrier_facts(id), self.person(id).cloned()) else {
            return;
        };
        egui::Grid::new("carrier")
            .spacing([14., 6.])
            .show(ui, |ui| {
                for (label, value) in facts {
                    ui.colored_label(MUTED, label);
                    ui.colored_label(egui::Color32::WHITE, value);
                    ui.end_row();
                }
            });
        let following = self.navigation.leading();
        let off = (self.live.cache.delivery())
            .and_then(|t| t.resident(id).ok())
            .is_some_and(|r| r.agent.off);
        ui.horizontal(|ui| {
            let button = egui::Button::new("Follow").selected(following);
            if ui
                .add(button)
                .on_hover_text("Keep the view on them · Moving the view lets go")
                .clicked()
            {
                self.control(Control::Follow {
                    carrier: (!following).then(|| person.clone()),
                });
            }
            let (label, hint) = if off {
                ("Back to work", "They go back to their work")
            } else {
                (
                    "Take off the job",
                    "They bring back what they carry, and their work waits",
                )
            };
            if ui.button(label).on_hover_text(hint).clicked() {
                self.control(Control::Duty {
                    carrier: person.clone(),
                    on: off,
                });
            }
            let sending = self.sending() == Some(id);
            if off
                && ui
                    .add(egui::Button::new("Send").selected(sending))
                    .on_hover_text("Then click a building or a road · They wait there")
                    .clicked()
            {
                self.sending = (!sending).then_some(person);
            }
        });
    }
}
