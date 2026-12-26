use super::{
    MUTED, Survey, Ui,
    controls::{Control, Stage},
    egui,
};
use crate::harm::{Condition, Target};
use crate::regions::{Action, view::Drawn};
use crate::traffic::{
    Resident, State, TrafficStatus,
    recall::Phase,
    round::Ahead,
    strike::{Closing, Wait},
    walk::{self, Place},
};
use crate::viewer::format::capital;
use crate::viewer::playback::custody::Names;
use crate::{At, Kind, Listed, PersonId};
use glam::Vec2;
use serde::Serialize;

#[derive(Serialize)]
pub(in crate::viewer) struct Picked<'a> {
    name: String,
    following: bool,
    person: Listed,
    resident: Resident<'a>,
}

#[derive(Serialize)]
pub(in crate::viewer) struct Household {
    pub lives: Vec<Listed>,
    pub works: Vec<Listed>,
    pub waits_for: Vec<PersonId>,
    pub vacancies: Vec<super::jobs::Vacancy>,
}

impl Survey {
    pub(super) fn carrier(&self) -> Option<usize> {
        self.live.cache.delivery()?.seat(self.picked_id()?)
    }

    pub(super) fn person(&self, seat: usize) -> Option<&PersonId> {
        let t = self.live.cache.delivery()?;
        t.agents.get(seat)?.person.as_ref()
    }

    pub(super) fn carrier_name(&self, seat: usize) -> String {
        let person = self.person(seat);
        person.map_or("Carrier".into(), |id| self.carrier_called(id))
    }

    pub(super) fn carrier_called(&self, id: &PersonId) -> String {
        let t = self.live.cache.delivery();
        let builds = t.is_some_and(|t| t.builds_on(id).is_some());
        if let Some(kind) = self.live.cache.out_as(id).filter(|_| !builds) {
            return format!("{} {}", capital(kind.name()), self.person_name(id));
        }
        let Some((t, seat)) = t.and_then(|t| Some((t, t.seat(id)?))) else {
            return self.person_name(id);
        };
        let job = t.works_on(seat);
        let what = match job {
            Some(job) => crate::viewer::format::title(&job.process.output.good) + " maker",
            None if t.builds_on(id).is_some() => "Builder".into(),
            None => "Carrier".into(),
        };
        let name = self.live.cache.name(id);
        name.map_or(what.clone(), |name| format!("{what} {name}"))
    }

    pub(super) fn person_name(&self, id: &PersonId) -> String {
        self.live.cache.name(id).unwrap_or("someone").into()
    }

    pub(super) fn names(&self) -> Names {
        let sites = (self.entrances.iter()).map(|id| (id.clone(), self.site_name(id)));
        let cache = &self.live.cache;
        let struck = cache.orders().filter_map(|o| match o.order {
            Action::Strike {
                target: Some(Target::Part { site, .. }),
                ..
            } => Some((site.clone(), self.struck_name(site))),
            _ => None,
        });
        let struck = struck.filter(|(id, _)| cache.loaded_site(id).is_some());
        let works = (self.live.works()).map(|b| (b.id.clone(), self.job_name(&b.work)));
        let places = struck.chain(sites).chain(works);
        Names(Some(places.chain(cache.names()).collect()))
    }

    pub(super) fn with_names(&self, text: &str) -> String {
        let named = text.split(' ').map(|word| {
            let bare = word.trim_end_matches([',', ':']);
            let id = bare.parse().ok();
            let id = id.filter(|id| self.live.cache.name(id).is_some());
            let called = match id {
                Some(id) => self.carrier_called(&id),
                None if self.is_barrier(bare) => self.barrier_name(bare),
                None => return word.into(),
            };
            called + &word[bare.len()..]
        });
        named.collect::<Vec<_>>().join(" ")
    }

    pub(super) fn with_sites(&self, text: &str) -> String {
        let named = text.split(' ').map(|word| {
            let id = word.trim_end_matches([',', ':']);
            if self.entrances.iter().any(|known| known == id) {
                self.site_name(id) + &word[id.len()..]
            } else {
                word.into()
            }
        });
        named.collect::<Vec<_>>().join(" ")
    }

    pub(super) fn put_buttons(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.colored_label(MUTED, "Put on the ground");
            for kind in Kind::all() {
                let on = self.putting() == Some(kind);
                let button = egui::Button::new(capital(kind.name())).selected(on);
                if (ui.add(button))
                    .on_hover_text("Then click the ground")
                    .clicked()
                {
                    self.stop_sending();
                    if !on {
                        self.tool = super::Tool::Put(kind);
                    }
                }
            }
        });
    }

    pub fn household(&self) -> Option<Household> {
        let id = self.selected_site().map(String::as_str)?;
        self.live.role(id)?;
        let people = self.live.cache.listing().ok()?;
        let of = |place: fn(&Listed) -> &Option<String>| {
            (people
                .iter()
                .filter(move |p| place(p).as_deref() == Some(id)))
            .cloned()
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
            vacancies: (self.vacancies().into_iter())
                .filter(|v| v.site == id)
                .collect(),
            lives: of(|p| &p.home).collect(),
            works: of(|p| &p.work).filter(|p| self.has_place(p)).collect(),
        })
    }

    pub(super) fn household_lines(&self, ui: &mut Ui) -> Option<Control> {
        let Household {
            lives,
            works,
            waits_for,
            vacancies: _,
        } = self.household()?;
        let delivery = self.live.cache.delivery();
        let mut control = None;
        if let n @ 1.. = self.kept().len() {
            ui.horizontal(|ui| {
                if ui.link(format!("{n} chosen")).clicked() {
                    let people = self.kept().to_vec();
                    control = Some(Control::ChoosePeople { people });
                }
                ui.colored_label(MUTED, "· Shift-click a name to add");
            });
        }
        for (title, people) in [("Lives here", lives), ("Works here", works)] {
            if people.is_empty() {
                continue;
            }
            ui.colored_label(MUTED, format!("{title} · {}", people.len()));
            for person in people {
                let site = |id: &Option<String>| id.as_deref().map(|id| self.site_name(id));
                let tie = if title == "Lives here" {
                    let works = self.works_at(&person);
                    site(&person.work).map_or("No work".into(), |s| format!("{works} {s}"))
                } else if let Some(good) = &person.makes {
                    format!("Makes {good}")
                } else {
                    site(&person.home).map_or("No house".into(), |s| format!("Lives in {s}"))
                };
                let waits = (delivery.and_then(|t| t.agents[t.seat(&person.id)?].walk.as_deref()))
                    .filter(|w| w.phase == walk::Phase::Stands && !w.barred)
                    .and_then(|w| w.to.as_ref());
                let at = match &person.at {
                    _ if let Some(to) = waits => format!("Waits by {}", self.place_name(to)),
                    at if at.is_home(person.home.as_deref()) => "At home".into(),
                    At::Site(id) => format!("At {}", self.site_name(id)),
                    At::Ground(p) if self.road_under((*p).into()).is_some() => {
                        "Out on the road".into()
                    }
                    At::Ground(_) => "Out on open ground".into(),
                };
                let mut line = format!("{} · {tie} · {at}", person.name);
                let seat = delivery.and_then(|t| Some(&t.agents[t.seat(&person.id)?]));
                if person.fallen() {
                    line += " · Fallen";
                } else if seat.is_some_and(|a| a.off && a.lane.is_some()) {
                    line += " · Off the job";
                }
                let idle = seat.is_some_and(|a| a.free) && person.work.is_none();
                let row = |ui: &mut Ui| {
                    if ui.link(line).on_hover_text(super::groups::PICK).clicked() {
                        control = Some(self.pick_or_add(ui.ctx(), person.id.clone()));
                    } else if idle && let Some(work) = self.work_menu(ui, &person) {
                        control = Some(work);
                    }
                };
                // A row with a button in it is as high as the button.
                if idle {
                    ui.horizontal_wrapped(row);
                } else {
                    row(ui);
                }
            }
        }
        for who in waits_for {
            ui.colored_label(
                super::GOLD,
                if self.live.cache.person(&who).is_ok_and(|p| p.fallen()) {
                    format!("Work here stands still · {} fell", self.person_name(&who))
                } else {
                    format!("Work here waits for {}", self.person_name(&who))
                },
            );
        }
        let site = self
            .selected_site()
            .map(String::as_str)
            .expect("whose household it is");
        self.vacancy_lines(ui, site).or(control)
    }

    pub(super) fn sending(&self) -> Option<usize> {
        match &self.tool {
            super::Tool::Send { who, .. } if self.picked_id() == Some(who) => self.carrier(),
            _ => None,
        }
    }

    pub(super) fn stop_sending(&mut self) -> bool {
        self.live.roads.send_preview = None;
        self.live.roads.put_preview = None;
        self.live.roads.group_preview = None;
        self.group.drop_refused();
        std::mem::replace(&mut self.tool, super::Tool::Pointer) != super::Tool::Pointer
    }

    pub(super) fn place_at(&self, camera: super::Camera, pixel: glam::DVec2) -> Option<Place> {
        let cache = &self.live.cache;
        let hit = cache.pixel_ray(camera, pixel);
        let site = cache.pick_site_from(hit, self.cutaway.as_deref());
        if let Some(id) = site.filter(|id| self.entrances.contains(id)) {
            return Some(Place::Site(id));
        }
        let ground = cache.ground_from(hit)?;
        let near = |x: f64| (x * 4.).round() / 4.;
        Some(Place::Ground([near(ground.x), near(ground.z)]))
    }

    pub(super) fn ground_at(&self, camera: super::Camera, pixel: glam::DVec2) -> Option<[f64; 2]> {
        let ground = self.live.cache.ground_pick(camera, pixel)?;
        let near = |x: f64| (x * 4.).round() / 4.;
        Some([near(ground.x), near(ground.z)])
    }

    pub(super) fn put_text(&self, aim: &crate::regions::view::PutAim) -> String {
        let kind = aim.landing.kind;
        match &aim.landing.refusal {
            _ if !aim.found => "Looking for room…".into(),
            Some(no) => format!("No {kind} can stand here\n{}", self.blocker(no)),
            None => format!("Click to put a {kind} here"),
        }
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
        self.live.cache.seat_all()?;
        self.live.bump_state();
        let t = self.live.cache.delivery().ok_or("no delivery is running")?;
        let seat = (t.seat(&id)).ok_or_else(|| format!("{id} has no work in this delivery"))?;
        if self.picked_id() != Some(&id) {
            super::controls::Stage::set_selected(self, None);
            self.selection = super::Selection::Carrier(id);
        }
        Ok(seat)
    }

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

    pub(super) fn lead_view(&mut self) {
        if self.navigation.leading()
            && let Some(at) = self.carrier().and_then(|id| self.carrier_at(id))
        {
            self.navigation.lead(at);
        }
    }

    pub(super) fn send_text(&self, aim: &crate::regions::view::SendAim) -> String {
        use super::controls::Stage;
        let who = self.carrier_called(&aim.way.resident);
        if !aim.found {
            return format!("{who}\nLooking for a way…");
        }
        if let Some(no) = &aim.way.refusal {
            return format!("{who} cannot go here\n{}", self.blocker(no));
        }
        let far: f64 = (aim.way.points.windows(2))
            .map(|w| w[0].distance(w[1]))
            .sum();
        let place = match &aim.way.to {
            Place::Site(id) => self.site_name(id) + "\n",
            Place::Ground(_) => String::new(),
        };
        format!("{place}Click to send {who} here\n{far:.0} m on foot")
    }

    pub(super) fn check_order(&mut self) {
        self.note_refused();
        if self.ordered && !self.live.answering() {
            self.ordered = false;
            if self.live.error.is_none() {
                self.stop_sending();
            }
        }
    }

    pub(super) fn check_carrier(&mut self) {
        if self.picked_id().is_some() && self.carrier().is_none() {
            super::controls::Stage::set_selected(self, None);
        }
        self.check_group();
    }

    fn carrier_facts(&self, id: usize) -> Option<Vec<(&'static str, String)>> {
        let mut facts = self.errand(id)?;
        let agent = &self.live.cache.delivery()?.agents[id];
        let by = self.told_by(self.person(id)?);
        facts.extend(by.map(|by| ("Told by", by)));
        let seen = self.untold(self.person(id)?);
        facts.extend(seen.map(|seen| ("Has seen", seen)));
        let person = self.live.cache.person(self.person(id)?).ok()?;
        facts.insert(0, ("Kind", capital(person.kind.name())));
        let whole = "Unhurt".to_owned();
        let condition = person.condition.map_or(whole, |left| {
            self.condition(left, person.struck_by.as_ref())
        });
        facts.insert(1, ("Condition", condition));
        if let Some(called) = &agent.called {
            facts.push(("Group", super::groups::title(called.group)));
        }
        let works = self.works_at(&person);
        let site = |id: Option<String>| id.map(|id| self.site_name(&id));
        facts.push(("Home", site(person.home).unwrap_or("No house".into())));
        facts.extend(self.needs_rows(&person.id));
        facts.push((works, site(person.work).unwrap_or("Nowhere".into())));
        Some(facts)
    }

    pub(super) fn condition(&self, left: Condition, by: Option<&PersonId>) -> String {
        let by = by.map(|by| format!(" · Last struck by {}", self.carrier_called(by)));
        format!("{} of {}{}", left.left, left.of, by.unwrap_or_default())
    }

    pub(super) fn struck_name(&self, site: &str) -> String {
        if self.is_barrier(site) {
            self.barrier_name(site)
        } else {
            self.site_name(site)
        }
    }

    pub(super) fn target_name(&self, target: &Target) -> String {
        match target {
            Target::Person(who) => self.carrier_called(who),
            Target::Kinds(kinds) => {
                let names: Vec<_> = kinds.iter().map(|kind| kind.name()).collect();
                format!("any {} they see", names.join(" or "))
            }
            Target::Part { site, part } => {
                let part = (self.live.cache.loaded_site(site))
                    .map_or_else(|| part.clone(), |plan| plan.part_called(part));
                format!("the {part} of {}", self.struck_name(site))
            }
        }
    }

    pub(super) fn target_at(&self, camera: super::Camera, pixel: glam::DVec2) -> Option<Target> {
        let cache = &self.live.cache;
        let cutaway = self.cutaway.as_deref();
        let hit = cache.pixel_ray(camera, pixel);
        let person = |seat| self.person(seat).cloned().map(Target::Person);
        let site = match cache.pick_from(camera, pixel, hit, cutaway) {
            Some(Drawn::Carrier(seat)) => return person(seat),
            Some(Drawn::Site(id)) => id,
            None => {
                let near = cache.carrier_near(camera, pixel, cutaway);
                return match near {
                    Some(seat) => person(seat),
                    None => self.part_of(self.gate_at_ground(cache.ground_from(hit))?),
                };
            }
        };
        self.part_of(site)
    }

    fn part_of(&self, site: String) -> Option<Target> {
        let cache = &self.live.cache;
        let plan = cache.loaded_site(&site)?;
        let ground = cache.rest(plan.center)?;
        let from = cache.delivery()?.body(self.sending()?)?;
        let far = |part: &str| {
            let near = plan.bulk(part, ground).nearest(from);
            near.map_or(f64::INFINITY, |p| p.distance(from))
        };
        let parts = plan.standing_parts().into_iter();
        let part = (parts.filter(|part| plan.founded(part)))
            .min_by(|a, b| far(a).total_cmp(&far(b)))?
            .to_owned();
        Some(Target::Part { site, part })
    }

    pub(super) fn place_name(&self, to: &Place) -> String {
        match to {
            // A building may be gone since. Its road is not.
            Place::Site(id) if self.entrances.contains(id) => self.site_name(id),
            Place::Ground(at) if let Some(road) = self.road_under((*at).into()) => {
                self.road_name(&road)
            }
            Place::Ground(_) => "open ground".into(),
            Place::Site(_) => "the road".into(),
        }
    }

    fn why_open(&self, ahead: &Ahead) -> String {
        let roads = &self.live.roads;
        let gate = |id| Some((id, *roads.gates.get(id)?));
        let round = "Goes round over open ground";
        let (how, name, closed) = match &ahead.cause {
            Some(id) if let Some((id, closed)) = gate(id) => (round, self.barrier_name(id), closed),
            Some(id) if roads.lines.contains_key(id) => {
                let closed = roads.closed_road.as_ref() == Some(id);
                ("Over open ground", self.road_name(id), closed)
            }
            _ if ahead.work => return "Over open ground · The work is off the road".into(),
            _ => return round.into(),
        };
        match closed {
            true => format!("{how} · {name} is closed"),
            false if ahead.once => {
                format!("{how} · {name} was closed · The next trip this way goes by road")
            }
            false => format!("{how} · {name} was closed"),
        }
    }

    pub(super) fn strike_now(&self, seat: usize) -> Option<(&Target, String)> {
        let t = self.live.cache.delivery()?;
        let strike = t.agents.get(seat)?.strike.as_deref()?;
        let struck = strike.now().unwrap_or(&strike.target);
        let target = self.target_name(struck);
        let now = match t.closing(seat) {
            Closing::Looks => format!("Looks out to strike {target}"),
            Closing::Strikes => format!("Strikes {target}"),
            Closing::Goes if !self.playback.playing() => {
                format!("Goes to strike {target} · Press Play")
            }
            Closing::Goes => format!("Goes to strike {target}"),
            Closing::Indoors => format!("Waits to strike {target} · They are indoors"),
            Closing::Waits(Wait::Room) => format!("Waits for room to strike {target}"),
            Closing::Waits(Wait::Way) => {
                format!("Finds no way to strike {target} · Tries again")
            }
        };
        Some((struck, now))
    }

    fn errand(&self, id: usize) -> Option<Vec<(&'static str, String)>> {
        let name = |id| self.carrier_name(id);
        let t = self.live.cache.delivery()?;
        let r = t.resident(id).ok()?;
        if let Some(fallen) = &r.agent.fallen {
            let mut facts = vec![("Now", "Fallen · Lies where they fell".into())];
            let load = fallen.load.as_ref();
            facts.extend(load.map(|good| {
                let comes = t
                    .awaited_by(id)
                    .map(|who| format!(" · {} comes for it", self.person_name(who)));
                let lies = match fallen.apart() {
                    None => "lies beside them",
                    Some(_) => "was set down on the way",
                };
                (
                    "Load",
                    format!("1 {good} {lies}{}", comes.unwrap_or_default()),
                )
            }));
            return Some(facts);
        }
        if let Some(strike) = r.agent.strike.as_deref() {
            let (_, now) = self.strike_now(id)?;
            let until = match strike.target {
                Target::Person(_) => "Until they fall",
                Target::Part { .. } => "Until it comes down",
                Target::Kinds(_) => "Until told otherwise",
            };
            return Some(vec![("Now", now), ("Then", until.into())]);
        }
        let for_whom = |to: &str| {
            let work = t.builds().iter().find(|b| b.id == to);
            work.map_or_else(|| self.site_name(to), |b| self.job_name(&b.work))
        };
        let still = (r.agent.walk.as_deref()).is_some_and(|w| w.phase == walk::Phase::Stands);
        let hauls = t.hauls(id).map(|loss| {
            let good = &loss.good;
            match loss.goes_to() {
                Some(to) => (
                    format!("1 {good}"),
                    format!("Brings it to {}", for_whom(to)),
                ),
                None if still => (
                    "Nothing yet".into(),
                    format!("Takes up 1 {good} once it can be brought somewhere"),
                ),
                None => ("Nothing yet".into(), format!("Goes to take up 1 {good}")),
            }
        });
        let hauls = hauls.or_else(|| {
            let good = &t.has_set_down(id)?.good;
            let why = format!("Set 1 {good} down here · There is no way on with it");
            Some(("Nothing".into(), why))
        });
        let site = |id: &str| self.site_name(id);
        // Whoever is on no crew comes from nowhere in particular, and to go
        // anywhere they have to get to the road.
        let end = |id: Option<&str>| id.map_or("the road".into(), site);
        let place = |to: &Place| self.place_name(to);
        let state = r.agent.state;
        let order = r.request.and_then(|i| t.supply.as_ref()?.requests.get(i));
        let off = r.agent.off;
        let stuck = t.held_up_by(id);
        let builds = self.person(id).and_then(|who| t.builds_on(who));
        if let Some(b) = builds.map(|b| &t.builds()[b]).filter(|b| !b.resting) {
            let there = (r.agent.walk.as_deref()).is_some_and(|w| w.phase == walk::Phase::Stands);
            let now = match there {
                true => self.work_state(b).0.join(" · "),
                false => "Walks to the work".into(),
            };
            return Some(vec![("Now", now), ("Builds", self.job_name(&b.work))]);
        }
        if let Some(walk) = r.agent.walk.as_deref()
            && walk.phase != walk::Phase::Pending
        {
            let home = self.goes_home(id);
            let to = match (&walk.to, &home) {
                (Some(to), _) => place(to),
                (None, Some(home)) => home.clone(),
                (None, None) => end(r.from),
            };
            if still && walk.position.is_none() {
                let now = match self.person(id) {
                    Some(who) if t.at_home(who) => "At home".into(),
                    _ => format!("In {}", site(t.inside(id).ok()?)),
                };
                let then = match () {
                    () if walk.barred => "Goes on once a way opens",
                    () if r.agent.free => "Stays there until there is something to do",
                    () => "Stays there until sent",
                };
                return Some(vec![("Now", now), ("Then", then.into())]);
            }
            let now = match walk.waits_for {
                _ if walk.barred && still => format!("Stopped · No way to {to}"),
                _ if walk.barred => format!("Steps aside · No way to {to}"),
                _ if still && walk.to.is_none() => "Stands here".into(),
                _ if still => format!("Waits by {to}"),
                _ if let Some(who) = stuck => {
                    format!("Held up by {} · Send them elsewhere", name(who))
                }
                _ if !self.playback.playing() => format!("Walks to {to} · Press Play"),
                Some(who) => format!("Lets {} by", name(who)),
                None => format!("Walks to {to}"),
            };
            let then = match (off, walk.waits_for) {
                _ if !walk.barred
                    && let Some((_, does)) = &hauls =>
                {
                    does.clone()
                }
                _ if walk.barred => "Goes on once a way opens".into(),
                (_, Some(_)) => format!("Walks to {to}"),
                _ if home.is_some() => "Stays at home, without work".into(),
                _ if r.agent.free => "Stays there, without a house or work".into(),
                _ if r.from.is_none() => "Waits there to be sent".into(),
                (true, _) => "Off the job".into(),
                (false, _) => "To work".into(),
            };
            return Some(vec![
                ("Now", now),
                ("Then", then),
                (
                    "Carries",
                    if let Some((load, _)) = hauls {
                        load
                    } else if r.agent.kind.carries() {
                        "Nothing".into()
                    } else {
                        "Nothing · Cannot carry".into()
                    },
                ),
            ]);
        }
        let ahead = t.crew_ahead(id);
        // Returning to duty does not add a person to a load already assigned
        // to their crew. Show that trip, rather than suggesting no work waits.
        let crew = (state == State::Idle && !off)
            .then(|| t.first_of(r.agent.lane?))
            .flatten()
            .and_then(|who| t.resident(who).ok());
        let now = match state {
            _ if let Some(recall) = r.agent.recall.as_deref()
                && r.agent.position.is_some() =>
            {
                match recall.phase {
                    Phase::On { .. } if state == State::Waiting => {
                        "Waits with their crew · Turns back once it goes on".into()
                    }
                    Phase::On { .. } => "Walks on to where there is room to turn back".into(),
                    Phase::Aside { .. } if t.followed(id) => {
                        "Turns back · Lets the others by".into()
                    }
                    Phase::Aside { .. } => "Turns back".into(),
                    _ if state == State::Waiting => "Waits for the way back to clear".into(),
                    _ => format!("Takes the load back to {}", end(r.to)),
                }
            }
            State::Idle => {
                let why = match t.status {
                    _ if off => "Off the job".into(),
                    _ if let Some(job) = t.works_on(id)
                        && let Some(board) = &t.supply =>
                    {
                        crate::viewer::format::station_state(job, board, t, |id| {
                            self.person_name(id)
                        })
                    }
                    _ if crew.is_some() => "Waits for the crew's current trip".into(),
                    TrafficStatus::Complete => "Every order is delivered".into(),
                    TrafficStatus::Shortage => "Nothing left to carry".into(),
                    _ => "Waits for the next load".into(),
                };
                format!("At {} · {why}", end(r.from))
            }
            State::Queued if r.held => "Told to wait before setting out".into(),
            State::Queued if let Some(who) = r.yield_walker => {
                format!("Lets {} by first", name(who))
            }
            State::Queued | State::Waiting
                if let Some(who) = r.yield_to.and_then(|l| t.first_of(l)) =>
            {
                let goes = t.passage(id).is_some_and(|p| {
                    matches!(self.passage_sign(who, p.stopped), super::map::Sign::Goes(_))
                });
                if goes {
                    format!("Lets the crew of {} through first", name(who))
                } else {
                    format!("Waits for the crew of {}", name(who))
                }
            }
            State::Queued => "About to set out".into(),
            _ if ahead.as_ref().is_some_and(|a| a.stopped) => {
                format!("Stopped · No way to {}", end(r.to))
            }
            State::Walking if r.returning => format!("Walks back to {}", end(r.to)),
            State::Walking => format!("Walks to {}", end(r.to)),
            State::Waiting if let Some(who) = stuck => {
                format!("Held up by {} · Send them elsewhere", name(who))
            }
            State::Waiting => "Waits for the one ahead".into(),
            State::Blocked => "Stopped · The way is blocked".into(),
            State::Arrived => format!("At {} · Waits for the rest of the crew", end(r.to)),
        };
        let mut facts = vec![("Now", now)];
        if let Some(work) = self.next_work(id) {
            facts.push(("Then", work));
        } else if let Some(walk) = &r.agent.walk {
            let to = walk.to.as_ref().map_or("the road".into(), place);
            let then = if walk.barred {
                format!("Off the job · No way to {to} yet")
            } else {
                format!("Off the job · Walks to {to}")
            };
            facts.push(("Then", then));
        } else if off && state != State::Idle {
            facts.push(("Then", "Off the job".into()));
        } else if ahead.as_ref().is_some_and(|a| a.stopped) {
            facts.push(("Then", "Goes on once a way opens".into()));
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
        if let Some(crew) = crew {
            facts.push((
                "Crew",
                format!("{} · {} to {}", name(crew.id), end(crew.from), end(crew.to)),
            ));
            let passage = match () {
                _ if crew.held => Some("Told to wait before setting out".into()),
                _ if let Some(who) = crew.yield_walker => {
                    Some(format!("Lets {} by first", name(who)))
                }
                _ => None,
            };
            if let Some(passage) = passage {
                facts.push(("Passage", passage));
            }
        }
        if let Some(passage) = t.passage(id) {
            let where_now = match passage.on {
                Some(crate::routes::Ribbon::Open) => "On open ground".into(),
                Some(_) => "On road".into(),
                None => format!("At {}", site(passage.from)),
            };
            let shared = if passage.shared_road {
                "\nTrips share a road"
            } else {
                ""
            };
            facts.push((
                "Passage",
                format!(
                    "{}'s crew · {}\n{} to {}\n{where_now} · {:.0} m apart{shared}",
                    self.person_name(self.person(passage.passing)?),
                    self.passage_sign(passage.passing, passage.stopped).says(),
                    site(passage.from),
                    site(passage.to),
                    passage.apart,
                ),
            ));
        }
        if state != State::Idle {
            let mut way = format!("{} to {}", end(r.from), end(r.to));
            if let Some(ahead) = ahead.filter(|a| a.open && !a.stopped) {
                way = format!("{way} · {}", self.why_open(&ahead));
            }
            facts.push(("Way", way));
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
        let passing = self.live.cache.delivery().and_then(|t| t.passage(id));
        let passing = passing.map(|p| self.carrier_name(p.passing));
        let mut visit = false;
        egui::Grid::new("carrier")
            .spacing([14., 6.])
            .max_col_width(260.)
            .show(ui, |ui| {
                for (label, value) in facts {
                    ui.colored_label(MUTED, label);
                    if label == "Passage" && passing.is_some() {
                        visit |= ui
                            .link(value)
                            .on_hover_text("Find this crew · Keep this carrier selected")
                            .clicked();
                    } else {
                        ui.colored_label(egui::Color32::WHITE, value);
                    }
                    ui.end_row();
                }
            });
        if visit {
            self.control(Control::GoTo {
                place: passing.expect("a passing crew"),
            });
        }
        let sight = self.sight_button(ui, crate::regions::Viewer::Person(person.clone()));
        if let Some(control) = sight {
            self.control(control);
        }
        self.group_button(ui, id);
        let following = self.navigation.leading();
        let builds =
            (self.live.cache.delivery()).and_then(|t| Some(&t.builds()[t.builds_on(&person)?]));
        let (off, crew) = (self.live.cache.delivery())
            .and_then(|t| t.agents.get(id))
            .map_or((false, false), |a| (a.off, a.lane.is_some()));
        // Whoever builds has that for a job, whatever else they have.
        let (off, crew) = builds.map_or((off, crew), |b| (b.resting, true));
        let agent = (self.live.cache.delivery()).and_then(|t| t.agents.get(id));
        let fallen = agent.is_some_and(|a| a.fallen.is_some());
        // Whoever has a load to bring follows no order until it is there.
        let full = (self.live.cache.delivery()).is_some_and(|t| t.hands_full(id).is_some());
        let free = !fallen && !full;
        let strikes = agent.is_some_and(|a| a.strike.is_some());
        let sent = (self.live.cache.delivery()).is_some_and(|t| t.may_free(id) == Ok(true));
        let housed = agent.is_some_and(|a| a.home.is_some());
        let can_strike = agent.is_some_and(|a| a.kind.strike().is_some());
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
            let (label, hint) = if !crew && !housed {
                ("Release", "They go where people without a house stay")
            } else if !crew {
                ("Send home", "They go back to their house")
            } else if off {
                ("Back to work", "They go back to their work")
            } else {
                (
                    "Take off the job",
                    "They bring back what they carry, and their work waits",
                )
            };
            if (crew || sent) && free && ui.button(label).on_hover_text(hint).clicked() {
                self.control(Control::Duty {
                    carrier: person.clone(),
                    on: off,
                });
            }
            let sending = self.sending() == Some(id) && !self.striking();
            if off
                && free
                && ui
                    .add(egui::Button::new("Send").selected(sending))
                    .on_hover_text("Then click a building or the ground · They wait there")
                    .clicked()
            {
                self.stop_sending();
                if !sending {
                    let who = person.clone();
                    self.tool = super::Tool::Send { who, strike: false };
                }
            }
            let striking = self.sending() == Some(id) && self.striking();
            if off
                && free
                && can_strike
                && ui
                    .add(egui::Button::new("Strike").selected(striking))
                    .on_hover_text("Then click a person, a wall, a building or what stands by it")
                    .clicked()
            {
                self.stop_sending();
                if !striking {
                    let who = person.clone();
                    self.tool = super::Tool::Send { who, strike: true };
                }
            }
            if strikes
                && (ui.button("Stop"))
                    .on_hover_text("Strike no more")
                    .clicked()
            {
                self.stop_sending();
                self.control(Control::Strike {
                    carrier: person.clone(),
                    target: None,
                });
            }
            let load = (self.live.cache.delivery())
                .filter(|_| off && !fallen)
                .and_then(|t| t.nearest_load(id));
            if let Some((load, good, far)) = load
                && ui
                    .button(format!("Take up {good}"))
                    .on_hover_text(format!(
                        "It fell from {}, {far:.0} m from here · They bring it where it belongs",
                        self.person_name(&load)
                    ))
                    .clicked()
            {
                self.stop_sending();
                self.control(Control::TakeLoad {
                    carrier: person.clone(),
                    load,
                });
            }
            let listed = self.live.cache.person(&person);
            if free
                && let Ok(who) = &listed
                && let Some(work) = self.work_menu(ui, who)
            {
                self.stop_sending();
                self.control(work);
            }
            if !crew
                && !full
                && self.live.cache.can_leave(&person)
                && (ui.button("Remove"))
                    .on_hover_text("Take them off the ground again")
                    .clicked()
            {
                self.control(Control::RemovePerson {
                    carrier: person.clone(),
                });
            }
        });
        // Last, so that it moves no row of the card out of sight.
        if let Some(control) = self.mark_toggles(ui, std::slice::from_ref(&person), &[]) {
            self.control(control);
        }
    }
}
