//! A live moving lens over a baked map. The scene uses the viewer's
//! existing device and texture; the grid shows residency, not a second map.
mod barriers;
mod carriers;
mod groups;
mod hud;
pub(super) use hud::waiting;
pub(super) use needs::Unmet;
mod land;
mod map;
pub(super) mod needs;
mod pins;
mod placement;
mod preview;
mod roads;
mod saves;
mod script;
mod sight;
mod sightings;
pub(super) use carriers::{Household, Picked};
pub(super) use saves::Outcome as SlotOutcome;
pub(super) use script::State as ScriptState;
pub(super) use sight::Shown;

use super::{
    Camera, Frame, GOLD, INK, MUTED, Navigation, Playback, Rect, Renderer, Target, Ui,
    controls::{self, Stage},
    egui,
    playback::PlaybackTarget,
    recording::Recorder,
};
use crate::{
    Archetype, DrawStats, PersonId, Trial,
    environment::Key,
    regions::{
        Action, Cache,
        view::{Live, Status},
    },
    traffic::{Crew, Demand, Stock, SupplyPlan},
};
use egui::Color32;
use std::path::Path;

/// Why a kit comparison takes no edit.
const LOOK: &str = "Kits are only for looking at · Build in the Live valley";
/// Comparisons open from the east, turned to show each kit's front and side.
const KITS_YAW: f32 = 74.;

const LOADED: Color32 = Color32::from_rgb(79, 159, 144);

pub(super) fn package_name(path: &Path) -> String {
    path.file_stem()
        .expect("SQLite package name")
        .to_string_lossy()
        .into_owned()
}

/// The stops of the bread plan in the drawer's order, each with the roles
/// that can do its work.
const BREAD: [(&str, &[Archetype]); 3] = [
    ("store", &[Archetype::Store]),
    ("mill", &[Archetype::Mill, Archetype::Watermill]),
    ("bakery", &[Archetype::Bakery]),
];

// Bind only site identities. The plan's file supplies the crews, goods, batch
// timings, fuel shortfall and what the house uses up; the package supplies
// every physical leg. Without a house nothing goes to one.
fn bread_delivery(
    store: &str,
    mill: &str,
    bakery: &str,
    house: Option<&str>,
) -> Result<Action, String> {
    let mut plan: SupplyPlan = serde_json::from_str(include_str!("../../scenes/valley-bread.json"))
        .map_err(|e| format!("bread plan: {e}"))?;
    if house.is_none() {
        plan.stock.retain(|s| s.site != "house");
        plan.requests.retain(|r| r.to != "house");
        plan.needs.retain(|n| n.site != "house");
    }
    let bind = |site: &mut String| -> Result<(), String> {
        *site = match site.as_str() {
            "store" => store,
            "mill" => mill,
            "bakery" => bakery,
            "house" if let Some(house) = house => house,
            _ => return Err(format!("unknown production site: {site}")),
        }
        .into();
        Ok(())
    };
    for crew in &mut plan.crews {
        bind(&mut crew.home)?;
    }
    for bin in &mut plan.stock {
        bind(&mut bin.site)?;
    }
    for order in &mut plan.requests {
        bind(&mut order.from)?;
        bind(&mut order.to)?;
    }
    for job in &mut plan.production {
        bind(&mut job.site)?;
    }
    for need in &mut plan.needs {
        bind(&mut need.site)?;
    }
    Ok(Action::Supply { plan })
}

impl Stage for Survey {
    fn environment(&self) -> crate::Environment {
        self.live.cache.environment
    }
    fn dial(&mut self, key: Key, value: Option<u16>) -> Result<(), String> {
        self.live.execute(match (key, value) {
            (Key::Time, minute) => Action::SetTime {
                minute: minute.ok_or(controls::NO_TIME)?,
            },
            (Key::DayLength, minutes) => Action::SetDayLength { minutes },
            (Key::Quantity(quantity), value) => Action::Hold { quantity, value },
        })
    }
    // A valley edit holds the session, as it does the resident editor.
    fn busy(&self) -> bool {
        self.valley.as_ref().is_some_and(land::Valley::busy)
    }
    fn site(&self, id: &str) -> Option<&crate::Site> {
        self.live.cache.loaded_site(id)
    }
    // The streamed camera rests its target on the loaded terrain each frame.
    fn elevation(&self, _id: &str) -> f32 {
        0.
    }
    fn trial(&self) -> Option<&Trial> {
        self.live.cache.trial()
    }
    fn called(&self, id: &PersonId) -> String {
        self.person_name(id)
    }
    fn advances(&self) -> bool {
        self.live.has_clock()
    }
    fn levels(&self) -> crate::sound::Levels {
        let camera = self.navigation.camera();
        // The ear hangs over the middle of the picture, higher the more of
        // the land it shows.
        let up = camera.target_y + camera.span * crate::sound::EAR;
        let ear = glam::Vec3::new(camera.target[0], up, camera.target[1]);
        let water = &self.live.cache.overview().water;
        crate::sound::Levels::at(ear.as_dvec3(), water, self.environment().river())
    }
    fn site_name(&self, id: &str) -> String {
        if let Some(kit) = self.exhibit(id) {
            return match self.site(id).filter(|s| s.defence()) {
                Some(part) => format!("{} · {}", kit.name, controls::kind(part)),
                None => kit.name.clone(),
            };
        }
        if let Some(role) = self.live.role(id) {
            let peers = self
                .entrances
                .iter()
                .filter(|e| self.live.role(e) == Some(role));
            if peers.clone().nth(1).is_some()
                && let Some(n) = peers.into_iter().position(|name| name == id)
            {
                return format!("{role:?} {}", n + 1);
            }
            return format!("{role:?}");
        }
        match self.site(id) {
            Some(site) if site.defence() => self.barrier_name(id),
            Some(site) => barriers::title(controls::kind(site)),
            // A wall piece in a region that is not loaded still has a line.
            None if crate::wall::line_of(id).1.is_some() => self.barrier_name(id),
            None => "Building".into(),
        }
    }
    fn selected(&self) -> Option<&str> {
        self.selected.as_deref()
    }
    fn cutaway(&self) -> Option<&str> {
        self.cutaway.as_deref()
    }
    fn set_interface(&mut self, shown: bool) -> Result<(), String> {
        self.hud.hidden = !shown;
        self.hud.hint_start = None;
        Ok(())
    }
    fn drawer(&self) -> Option<controls::Drawer> {
        self.hud.drawer
    }
    fn set_drawer(&mut self, panel: Option<controls::Drawer>) -> Result<(), String> {
        // Asking for a panel asks to see it.
        self.hud.hidden &= panel.is_none();
        if self.hud.drawer != panel {
            self.hud.map = None;
        }
        self.hud.drawer = panel;
        self.hud.asking = None;
        Ok(())
    }
    fn home(&mut self) -> Result<(), String> {
        if !self.kits.is_empty() {
            let extent = self.extent();
            self.navigation.frame_from(extent, KITS_YAW);
            return self.set_drawer(None);
        }
        let settlement = Navigation::survey(&self.live, self.entrances.len() >= 2);
        self.navigation.travel(settlement.goal());
        self.set_drawer(None)
    }
    fn go_to(&mut self, place: &str) -> Result<(), String> {
        self.visit(place)
    }
    fn select_road(&mut self, id: String) -> Result<(), String> {
        if !self.live.roads.lines.contains_key(&id) {
            return Err("unknown road".into());
        }
        self.set_selected(None);
        self.live.roads.selected = Some(id);
        Ok(())
    }
    fn layout(&mut self, edit: controls::LayoutEdit) -> Result<(), String> {
        use controls::LayoutEdit;
        self.live.execute(match edit {
            LayoutEdit::Road { points, width } => Action::Road {
                id: self.live.new_road_id(),
                level: None,
                points,
                width,
                deck: Some(self.live.roads.crossing.clone()),
            },
            LayoutEdit::Width { id, width } => Action::RoadWidth { id, width },
            LayoutEdit::Pin { id, pinned } => Action::PinRoad { id, pinned },
            LayoutEdit::Connect { id, connected } => Action::ConnectSite { id, connected },
            LayoutEdit::Role { id, role } => Action::RefitSite(crate::regions::RefitSite {
                id,
                door: None,
                turn: None,
                size: None,
                role: Some(role),
            }),
            LayoutEdit::Turn { id, turn } => Action::RefitSite(crate::regions::RefitSite {
                turn: turn.or_else(|| self.live.cache.facing(&id, None)),
                id,
                door: None,
                size: None,
                role: None,
            }),
        })
    }
    fn wall(&mut self, edit: controls::WallEdit) -> Result<(), String> {
        use controls::WallEdit;
        self.live.execute(match edit {
            WallEdit::Lay {
                points,
                openings,
                kit,
            } => Action::Wall {
                id: self.live.new_wall_id(),
                points,
                openings,
                kit: kit.unwrap_or_else(crate::barrier::default_kit),
                top: None,
            },
            WallEdit::Fit { wall, at } => Action::FitOpening { wall, at },
            WallEdit::Remove { id, line } => Action::RemoveBarrier { id, line },
            WallEdit::Closure { id, action } => Action::GateClosure { id, action },
            WallEdit::Break { id, part } => Action::Break { id, part },
        })
    }
    fn save(&mut self, slot: &str) -> Result<(), String> {
        Survey::save(self, slot)
    }
    fn load(&mut self, slot: &str) -> Result<(), String> {
        Survey::load(self, slot)
    }
    fn set_speed(&mut self, rate: u32) -> Result<(), String> {
        if let Some(why) = self.live.locked {
            return Err(why.into());
        }
        self.playback.set_rate(rate)?;
        self.autoplay = false;
        Ok(())
    }
    fn select_carrier(&mut self, id: PersonId) -> Result<(), String> {
        self.pick_carrier(id).map(drop)
    }
    fn follow(&mut self, carrier: Option<PersonId>) -> Result<(), String> {
        self.follow_carrier(carrier)
    }
    fn duty(&mut self, resident: PersonId, on: bool) -> Result<(), String> {
        if on && self.sending.as_ref() == Some(&resident) {
            self.stop_sending();
        }
        self.live.execute(Action::Duty { resident, on })
    }
    fn set_need(
        &mut self,
        site: String,
        good: String,
        schedule: Option<crate::traffic::Schedule>,
    ) -> Result<(), String> {
        self.live.execute(Action::SetNeed {
            site,
            good,
            schedule,
        })
    }
    fn reorder(&mut self, request: usize, units: u32) -> Result<(), String> {
        self.live.execute(Action::Reorder { request, units })
    }
    fn send(&mut self, resident: PersonId, to: crate::traffic::walk::Place) -> Result<(), String> {
        self.live.after_preview(Action::Send { resident, to })?;
        self.ordered = true;
        Ok(())
    }
    fn put_person(&mut self, kind: crate::Kind, at: [f64; 2]) -> Result<(), String> {
        self.live.after_preview(Action::PutPerson { kind, at })
    }
    fn aim_put(&mut self, kind: crate::Kind, at: [f64; 2]) -> Result<(), String> {
        self.live.execute(Action::PreviewPut { kind, at })
    }
    fn remove_person(&mut self, resident: PersonId) -> Result<(), String> {
        self.live.after_preview(Action::RemovePerson { resident })
    }
    fn aim_send(
        &mut self,
        resident: PersonId,
        to: crate::traffic::walk::Place,
    ) -> Result<(), String> {
        self.live.execute(Action::PreviewSend { resident, to })
    }
    fn choose_people(&mut self, people: Vec<PersonId>) -> Result<(), String> {
        self.choose(people)
    }
    fn order_group(
        &mut self,
        people: Vec<PersonId>,
        order: crate::traffic::group::GroupOrder,
    ) -> Result<(), String> {
        self.live.after_preview(Action::Group { people, order })?;
        self.ordered = true;
        Ok(())
    }
    fn aim_group(
        &mut self,
        people: Vec<PersonId>,
        order: crate::traffic::group::GroupOrder,
    ) -> Result<(), String> {
        self.live.execute(Action::PreviewGroup { people, order })
    }
    fn apply_script(&mut self, script: crate::Script) -> Result<(), String> {
        Survey::apply_script(self, script)
    }
    fn set_selected(&mut self, id: Option<String>) {
        self.carrier = None;
        self.group.chosen.clear();
        self.stop_sending();
        self.navigation.release();
        self.live.roads.selected = None;
        self.refitting = false;
        if self.selected != id && self.live.roads.tool.is_none() && self.live.editing_site() {
            self.live.clear_feedback();
        }
        self.selected = id;
    }
    fn set_cutaway(&mut self, id: Option<String>) {
        self.scene_dirty |= self.cutaway != id;
        self.cutaway = id;
    }
    fn effects(&mut self) -> &mut crate::render::Effects {
        &mut self.effects
    }
    fn report(&mut self, error: Option<String>) {
        self.live.error = error;
    }
    // Streamed regions keep their solved water, not the drainage graph.
    fn land(&self) -> super::heatmap::Land<'_> {
        super::heatmap::Land {
            grids: self.live.cache.owned_grids().collect(),
            relief: None,
            hydrology: self.live.cache.land.map(|l| l.1),
        }
    }
    fn heatmap(&self) -> Option<&str> {
        self.heatmap.as_deref()
    }
    fn set_heatmap(&mut self, field: Option<String>) {
        self.heatmap = field;
    }
    fn set_sight(&mut self, viewer: Option<crate::regions::Viewer>) -> Result<(), String> {
        self.watch(viewer)
    }
    fn read_parted(&mut self) -> Result<(), String> {
        Survey::read_parted(self);
        Ok(())
    }
    fn set_reports(&mut self, shown: bool) -> Result<(), String> {
        self.reports.shown = shown;
        Ok(())
    }
}

impl PlaybackTarget for Live {
    fn trial(&self) -> Option<&Trial> {
        self.cache.trial()
    }
    // A scene that is only there to look at stands still.
    fn has_clock(&self) -> bool {
        self.locked.is_none()
    }
    fn step(&mut self, ticks: u32) -> Result<(), String> {
        self.execute(Action::Step { ticks })
    }
    fn restock(&mut self, stock: Stock) {
        self.error = self.execute(Action::Restock { stock }).err();
    }
    fn reorder(&mut self, request: usize) {
        self.error = self.execute(Action::Reorder { request, units: 1 }).err();
    }
    fn orders(&self) -> Vec<crate::traffic::custody::Ordered<'_>> {
        self.cache.orders().collect()
    }
    fn clear(&mut self) {
        self.error = self.execute(Action::ClearMotion {}).err();
    }
    fn show_error(&mut self, error: String) {
        self.error = Some(error);
        self.roads.toast_start = None;
    }
}

pub(super) struct Survey {
    pub live: Live,
    valley: Option<land::Valley>,
    saves: saves::Saves,
    scripts: script::Scripts,
    // Drop after Live has joined the region worker.
    _lease: Option<crate::regions::identity::valley::Lease>,
    pub playback: Playback,
    title: String,
    hud: hud::Hud,
    autoplay: bool,
    entrances: Vec<String>,
    from: usize,
    to: usize,
    bakery: usize,
    frame: Frame,
    last_frame: Frame,
    selected: Option<String>,
    /// Who the player picked. Never beside a selected site or road. Read it
    /// through `carrier()`.
    carrier: Option<PersonId>,
    /// Whom the next click on the map sends somewhere, while still picked.
    sending: Option<PersonId>,
    group: groups::Choice,
    /// The kind the next click puts on the ground.
    putting: Option<crate::Kind>,
    /// Their order is on its way. A refusal leaves the tool in hand.
    ordered: bool,
    refitting: bool,
    pub(super) hovered: Option<String>,
    hovered_carrier: Option<usize>,
    /// The parts that the menu entry under the pointer would drop, each by
    /// its site.
    pub(super) falling: Vec<(String, String)>,
    cutaway: Option<String>,
    pub(super) effects: crate::render::Effects,
    heatmap: Option<String>,
    sight: sight::Sight,
    reports: sightings::Reports,
    scene_dirty: bool,
    pub navigation: Navigation,
    pub status: Option<Status>,
    pub displayed: Option<Camera>,
    pub(super) panel: Option<(egui::Painter, Rect)>,
    /// The valley brush while its Paint section is open.
    pub(super) brush: Option<crate::Stroke>,
    /// What a kit comparison shows. Such a scene is only looked at.
    kits: Vec<crate::showcase::Exhibit>,
    /// Whether the first frame, which knows the view's size, still has to
    /// go Home.
    unframed: bool,
    /// How long a frame waits for a rule to hear out the news of a tick.
    /// None is until it has.
    pub(super) patience: Option<std::time::Duration>,
    /// The map image and the cache it shows.
    relief: Option<(u64, egui::TextureHandle)>,
    moving: bool,
}

impl Survey {
    pub fn valley(renderer: &Renderer, host: super::scenes::Host) -> Result<Self, String> {
        let crate::Command::Generate { recipe } =
            serde_json::from_str(include_str!("../../scenes/river.jsonl"))
                .map_err(|e| format!("bundled river: {e}"))?
        else {
            return Err("bundled river requires a generate command".into());
        };
        let (cache, lease) = crate::regions::identity::valley::open(
            host.cache_root()?,
            host.save_root()?,
            recipe,
            renderer,
        )?;
        let mut survey = Self::from_cache(cache, "Riverside Valley".into());
        survey._lease = Some(lease);
        let bread = survey.bread()?;
        survey.live.execute(bread)?;
        survey.stage(std::time::Instant::now() + std::time::Duration::from_secs(10))?;
        if let Some(error) = survey.live.error.take() {
            return Err(error);
        }
        survey.live.execute(Action::SetDayLength {
            minutes: Some(crate::Environment::DAY_LENGTH),
        })?;
        let sky = &mut survey.live.cache.environment;
        sky.set_weather(Some(crate::Weather::following("afternoon shower")?));
        // Dispatch before the first focus so actor pins participate in it.
        survey.live.execute(Action::Step { ticks: 1 })?;
        survey.autoplay = true;
        survey.patience = host.patience();
        Ok(survey)
    }

    pub fn new(path: &Path, renderer: &Renderer) -> Result<Self, String> {
        Ok(Self::from_cache(
            Cache::open(path, Some(renderer))?,
            package_name(path),
        ))
    }

    /// A kit comparison: the valley's own view of what stands on `land`,
    /// with nothing to edit, deliver or solve.
    pub fn kits(
        land: crate::regions::Land,
        kits: Vec<crate::showcase::Exhibit>,
        title: &str,
        renderer: &Renderer,
    ) -> Result<Self, String> {
        let mut survey = Self::from_cache(land.open(Some(renderer))?, title.into());
        survey.live.locked = Some(LOOK);
        survey.valley = None;
        survey.entrances.clear();
        survey.kits = kits;
        survey.unframed = true;
        Ok(survey)
    }

    /// The kit a site, a piece of its line or a road belongs to.
    fn exhibit(&self, id: &str) -> Option<&crate::showcase::Exhibit> {
        let line = crate::wall::line_of(id).0;
        self.kits.iter().find(|kit| kit.id == line)
    }

    fn from_cache(cache: Cache, title: String) -> Self {
        let live = Live::new(cache);
        let valley = land::Valley::new(&live);
        let entrances = live.entrances();
        let mut navigation = Navigation::survey(&live, entrances.len() >= 2);
        if entrances.len() < 2
            && let Some(at) = live.cache.spillway
        {
            navigation.jump(at.map(|v| v as f32));
        }
        let mut survey = Self {
            live,
            valley,
            saves: Default::default(),
            scripts: Default::default(),
            _lease: None,
            playback: Playback::default(),
            title,
            hud: hud::Hud::default(),
            autoplay: false,
            entrances,
            from: 0,
            to: 1,
            bakery: 2,
            frame: Frame::default(),
            last_frame: Frame::default(),
            selected: None,
            carrier: None,
            sending: None,
            group: Default::default(),
            putting: None,
            ordered: false,
            refitting: false,
            hovered: None,
            hovered_carrier: None,
            falling: Vec::new(),
            cutaway: None,
            effects: Default::default(),
            heatmap: None,
            sight: Default::default(),
            reports: Default::default(),
            scene_dirty: false,
            navigation,
            status: None,
            displayed: None,
            panel: None,
            brush: None,
            kits: Vec::new(),
            unframed: false,
            patience: None,
            relief: None,
            moving: false,
        };
        survey.choose_stops();
        survey
    }

    fn does(&self, stop: usize, i: usize) -> bool {
        let role = self.entrances.get(i).and_then(|id| self.live.role(id));
        role.is_some_and(|role| BREAD[stop].1.contains(&role))
    }

    /// Give each stop of the bread plan a building that does its work, if
    /// the chosen one does not and another does.
    fn choose_stops(&mut self) {
        let mut stops = [self.from, self.to, self.bakery];
        for (stop, chosen) in stops.iter_mut().enumerate() {
            if !self.does(stop, *chosen)
                && let Some(i) = (0..self.entrances.len()).find(|&i| self.does(stop, i))
            {
                *chosen = i;
            }
        }
        [self.from, self.to, self.bakery] = stops;
    }

    /// The bread plan over the chosen stops, by what each building is now.
    fn bread(&self) -> Result<Action, String> {
        let stops = [self.from, self.to, self.bakery];
        for (stop, &chosen) in stops.iter().enumerate() {
            let work = BREAD[stop].0;
            if (0..self.entrances.len()).all(|i| !self.does(stop, i)) {
                return Err(format!("No {work} here · Build one or change a Role"));
            }
            if !self.does(stop, chosen) {
                let name = ["Source", "First stop", "Second stop"][stop];
                return Err(format!("{name} must be a {work}"));
            }
        }
        let [store, mill, bakery] = stops.map(|i| self.entrances[i].as_str());
        let mut homes = self.entrances.iter();
        let house = homes.find(|id| self.live.role(id) == Some(Archetype::House));
        bread_delivery(store, mill, bakery, house.map(String::as_str))
    }

    /// Whether the scene shows which ground was told of.
    pub fn reports_shown(&self) -> bool {
        self.reports.shown
    }

    pub fn interface_hidden(&self) -> bool {
        self.hud.hidden
    }

    /// What each pin over the scene covers, in paint order.
    #[cfg(test)]
    pub fn pinned(&self) -> impl Iterator<Item = Rect> + Clone {
        self.hud.pins.iter().map(|pin| pin.0)
    }

    /// Where a point of the land is on the open map, when it is in view.
    pub fn map_point(&self, at: [f32; 2]) -> Option<egui::Pos2> {
        let (_, map) = self.panel.as_ref()?;
        Some(self.on_map(*map, at.into())).filter(|at| map.contains(*at))
    }

    pub fn ready(&self) -> bool {
        !self.moving
            && self.status.as_ref().is_some_and(|s| s.ready)
            && self.loading().is_none()
            && self.sight_settled()
            && !self.valley.as_ref().is_some_and(land::Valley::solving)
    }

    pub fn begin_frame(&mut self, ui: &Ui, recording: &mut Recorder) {
        if self.autoplay && self.ready() {
            self.autoplay = false;
            self.playback.play(ui);
        }
        // Layout previews own a read-only traffic clone. Only committing a
        // migration must hold the tick that will be published by the worker.
        let previewing = self.valley.as_ref().is_some_and(land::Valley::previewing);
        // A rule that is still at the news of a tick holds the clock there,
        // and nothing else. Play goes on by itself.
        self.live.cache.patience = self.patience;
        self.live.hear_out(Some(std::time::Duration::ZERO));
        if self.live.hearing() {
            ui.ctx().request_repaint();
        }
        if self.live.committing() || self.live.hearing() || previewing {
            self.playback.hold(ui);
        } else {
            self.playback.begin_frame(ui, &mut self.live, recording);
        }
        self.live.poll();
        if self.poll_sight(None) {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(8));
        }
        self.live.result_seen &= self.completed();
        self.check_carrier();
        self.check_order();
        self.poll_script(std::time::Duration::ZERO);
        self.tell_trouble();
        self.tell_news();
        if self.checking_script() {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(50));
        }
        // What is gone keeps no selection or lifted roof.
        for id in std::mem::take(&mut self.live.removed) {
            if self.selected.as_ref() == Some(&id) {
                self.selected = None;
            }
            if self.cutaway.as_ref() == Some(&id) {
                self.set_cutaway(None);
            }
        }
        if std::mem::take(&mut self.live.entrances_changed) {
            let next = self.live.entrances();
            // Keep each selection by identity. If one disappears, use
            // an unclaimed door instead of silently aliasing two endpoints.
            let mut selected = [self.from, self.to, self.bakery].map(|i| {
                self.entrances
                    .get(i)
                    .and_then(|id| next.iter().position(|name| name == id))
            });
            // Below three doors only the From and To controls are visible.
            if next.len() < 3 {
                selected[2] = None;
            }
            for i in 0..selected.len() {
                if selected[i].is_none() {
                    selected[i] = (0..next.len()).find(|j| !selected.contains(&Some(*j)));
                }
            }
            [self.from, self.to, self.bakery] = selected.map(|i| i.unwrap_or(next.len()));
            self.entrances = next;
            self.choose_stops();
        }
    }

    pub fn fixed_geometry_bytes(&self) -> u64 {
        self.live.cache.fixed_geometry_bytes()
    }

    pub fn stage(&mut self, deadline: std::time::Instant) -> Result<(), String> {
        self.live.stage(deadline)?;
        self.poll_sight(Some(deadline));
        Ok(())
    }

    pub fn prepare(
        &mut self,
        renderer: &Renderer,
        response: &egui::Response,
        [w, h]: [u32; 2],
        mut region_bytes: Option<&mut u64>,
    ) -> Result<Option<Camera>, String> {
        // Never repeat input or uploads during a layout rerun. If the final
        // viewport changed, schedule a fresh frame before taking a screenshot.
        // A load accepted earlier in this frame already ends its input.
        let size = [w.max(h.div_ceil(18)), h];
        if response.ctx.current_pass_index() != 0 || self.loading().is_some() {
            if size != self.navigation.camera().size {
                self.moving = true;
                response.ctx.request_repaint();
            }
            self.withhold_brush(self.displayed);
            return Ok(None);
        }
        self.poll_valley(renderer, std::time::Duration::ZERO);
        self.site_input(response);
        self.navigation.resize(size);
        if std::mem::take(&mut self.unframed) {
            self.home()?;
        }
        let covered = self.status.as_ref().is_none_or(|s| s.covered);
        let [min, max] = self.extent();
        let middle = (min + max) * 0.5;
        self.lead_view();
        self.moving = self.navigation.survey_input(
            response,
            &self.live.cache,
            self.displayed,
            covered,
            middle,
        );
        // A pose off the land would replace the scene with an error.
        if let Some(shown) = self.displayed
            && !self.live.cache.holds(self.navigation.camera().target)
        {
            self.navigation.restore(shown);
        }
        super::valley::aim(&mut self.brush, self.navigation.camera());
        self.scene_dirty |= self
            .live
            .upload_road(renderer, region_bytes.as_deref_mut())?;
        let (mut status, camera) = self.live.cache.follow(
            renderer,
            self.navigation.camera(),
            self.navigation.goal(),
            self.status.as_ref(),
            region_bytes,
        )?;
        status.ready &= !self.live.preparing();
        self.status = Some(status);
        // A held image keeps the view it already shows.
        self.withhold_brush(camera.or(self.displayed));
        if self.autoplay || !self.ready() {
            response.ctx.request_repaint();
        }
        Ok(camera)
    }

    /// The brush is drawn on the picture and paints at the requested view's
    /// centre, so it waits while the picture still shows another view, as
    /// after an overview jump to terrain that is not loaded yet.
    fn withhold_brush(&mut self, shown: Option<Camera>) {
        let requested = self.navigation.camera().target;
        if shown.is_none_or(|c| c.target != requested) {
            self.brush = None;
        }
    }

    pub fn held(
        &self,
        renderer: &Renderer,
        target: Option<&Target>,
        previous: DrawStats,
    ) -> DrawStats {
        DrawStats {
            last_static: previous.last_static,
            lamps: previous.lamps,
            ..renderer.resident_stats(self.live.cache.scene(), target)
        }
    }

    pub fn last_frame(&self) -> &Frame {
        &self.last_frame
    }

    /// The surface clock the last drawn view used.
    #[cfg(test)]
    pub fn surface_seconds(&self) -> f32 {
        self.last_frame.seconds
    }

    pub fn draw(
        &mut self,
        renderer: &mut Renderer,
        camera: Camera,
        target: &Target,
        previous: DrawStats,
        recording: &mut super::recording::Recorder,
        seconds: f64,
    ) -> DrawStats {
        // Off-camera jobs keep ticking without forcing an unchanged scene
        // to redraw. Compare poses too: the camera may be stationary.
        self.live.cache.prepare_frame(&mut self.frame, camera);
        self.frame.effects = self.effects;
        self.frame
            .set_clock(self.live.cache.scene(), camera, seconds);
        if !self.scene_dirty && self.displayed == Some(camera) && self.frame == self.last_frame {
            return self.held(renderer, Some(target), previous);
        }
        self.scene_dirty = false;
        self.displayed = Some(camera);
        std::mem::swap(&mut self.frame, &mut self.last_frame);
        recording.scene(|| {
            renderer.draw(
                self.live.cache.scene(),
                camera,
                target,
                self.cutaway.as_deref(),
                &self.last_frame,
            )
        })
    }

    /// The map image. A click moves the camera there. Returns the
    /// place whose name or dot was clicked instead.
    fn overview(&mut self, ui: &mut Ui, side: f32) -> Option<String> {
        let cache = self.status.as_ref()?.cache;
        if self.relief.as_ref().is_none_or(|(id, _)| *id != cache) {
            let image = relief_map(self.live.cache.overview());
            let options = egui::TextureOptions::LINEAR;
            let texture = ui.ctx().load_texture("baked overview", image, options);
            self.relief = Some((cache, texture));
        }
        let (map, response) =
            ui.allocate_exact_size(egui::Vec2::splat(side), egui::Sense::click_and_drag());
        response
            .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, "Overview map"));
        let first = ui.ctx().current_pass_index() == 0;
        if first {
            self.move_map(&response);
        }
        if first
            && response.clicked()
            && let Some(pos) = response.interact_pointer_pos()
        {
            let (middle, side) = self.window();
            let off = (map.clamp(pos) - map.center()) / map.width() * side;
            // To the centimetre, so the map's scale leaves no trace.
            let target = (middle + glam::vec2(off.x, off.y)).to_array();
            self.navigation
                .jump(target.map(|v| (v * 100.).round() / 100.));
        }
        self.panel = Some((ui.painter().clone(), map));
        // The marks lie over the image where the last frame painted them.
        let mut chosen = None;
        for (rect, action, name) in std::mem::take(&mut self.hud.marks) {
            let mark = ui.interact(rect, response.id.with(&action), egui::Sense::click());
            mark.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &action));
            if first && mark.clicked() {
                chosen = Some(name);
            }
        }
        chosen
    }

    /// Run a shared control and move this scene's camera when it asks.
    pub(super) fn control(&mut self, control: controls::Control) {
        if let Some(look) = controls::run(self, control) {
            self.navigation.focus(look.target, look.elevation);
        }
    }

    fn camera_help(ui: &mut Ui) {
        use super::hud::{ORBIT, PAN};
        let pan = PAN.map(|key| key.name()).join("");
        let orbit = ORBIT.map(|key| key.name()).join(" / ");
        ui.colored_label(
            MUTED,
            format!("{pan} or right drag · Pan\n{orbit} or middle drag · Orbit\nScroll · Zoom"),
        );
    }

    /// What to say while a rule holds the clock. Few think long enough to be
    /// worth a word.
    fn thinking(&self) -> Option<&'static str> {
        const WORTH_A_WORD: std::time::Duration = std::time::Duration::from_millis(500);
        let thinking = self.live.cache.hearing_for();
        (thinking.is_some_and(|t| t >= WORTH_A_WORD)).then_some("The script is thinking")
    }

    fn completed(&self) -> bool {
        let t = self.live.cache.hauling();
        t.is_some_and(|t| t.status == crate::traffic::TrafficStatus::Complete)
    }

    fn delivery_controls(&mut self, ui: &mut Ui) {
        self.put_buttons(ui);
        ui.separator();
        self.live.result_seen = self.completed();
        let names: Vec<_> = self.entrances.iter().map(|id| self.site_name(id)).collect();
        if self.live.cache.hauling().is_some() {
            let entrances = &self.entrances;
            let people = self.names();
            let site = |id: &str| {
                (entrances.iter().position(|e| e == id)).map_or("Building", |n| names[n].as_str())
            };
            let who = |id: &PersonId| people.of(&id.to_string()).to_owned();
            self.playback.orders(ui, &mut self.live, site, who);
            if let Some(why) = self.shortfall() {
                ui.colored_label(GOLD, why);
            }
            ui.separator();
            if self.hud.ask(
                ui,
                hud::Ask::Clear,
                "Clear…",
                "Discards stock, needs and counts",
                "End delivery",
            ) {
                self.live.clear();
            }
        } else if !self.live.preparing() && !self.live.editing_site() {
            let chain = self.entrances.len() >= 3;
            let mut site = |name: &str, selected: &mut usize| {
                egui::ComboBox::from_label(name)
                    .selected_text(&names[*selected])
                    .show_ui(ui, |ui| {
                        for (i, id) in names.iter().enumerate() {
                            if ui.selectable_value(selected, i, id).changed() {
                                self.live.error = None;
                            }
                        }
                    });
            };
            if chain {
                site("Source", &mut self.from);
                site("First stop", &mut self.to);
                site("Second stop", &mut self.bakery);
            } else {
                site("From", &mut self.from);
                site("To", &mut self.to);
            }
            if ui
                .add_enabled(self.from != self.to, egui::Button::new("Deliver 2 grain"))
                .clicked()
            {
                let from = self.entrances[self.from].clone();
                let to = self.entrances[self.to].clone();
                let plan = SupplyPlan {
                    right_of_way: true,
                    crews: vec![Crew {
                        home: from.clone(),
                        count: 2,
                    }],
                    stock: vec![Stock {
                        site: from.clone(),
                        good: "grain".into(),
                        units: 2,
                    }],
                    requests: vec![Demand {
                        from,
                        to,
                        good: "grain".into(),
                        units: 2,
                    }],
                    production: vec![],
                    needs: vec![],
                };
                self.live.error = self.live.execute(Action::Supply { plan }).err();
                ui.ctx().request_repaint();
            }
            if chain {
                let bread = self.bread();
                let make = ui
                    .add_enabled(bread.is_ok(), egui::Button::new("Make bread"))
                    .on_hover_text(
                        "Six carriers, a miller and a baker · Grain to mill, flour to bakery, bread to store and a house",
                    );
                match bread {
                    Ok(action) if make.clicked() => {
                        self.live.error = self.live.execute(action).err();
                        ui.ctx().request_repaint();
                    }
                    Ok(_) => {}
                    Err(reason) => {
                        ui.colored_label(GOLD, reason);
                    }
                }
            }
        }
    }

    // Input precedes streaming, but the grid and F4 must show the same
    // post-pump counts as the image and the driver reply.
    fn paint_map(&self, s: &Status) -> Vec<map::Mark> {
        let mut marks = Vec::new();
        let Some((p, map)) = &self.panel else {
            return marks;
        };
        let p = p.with_clip_rect(p.clip_rect().intersect(map.expand(64.)));

        let (middle, side) = self.window();
        let cell = map.width() / s.cells as f32;
        let patch = |[x, z]: [i32; 2]| {
            Rect::from_min_size(
                map.min + egui::vec2(x as f32, z as f32) * cell,
                egui::Vec2::splat(cell),
            )
        };
        // On wide maps draw one terrain image instead of thousands of
        // empty cells. Only the small active window changes between frames.
        let (gap, round) = if let Some((_, image)) = &self.relief {
            p.image(
                image.id(),
                *map,
                Rect::from_center_size(
                    egui::pos2(0.5, 0.5) + egui::vec2(middle.x, middle.y) / s.side as f32,
                    egui::Vec2::splat(side / s.side as f32),
                ),
                Color32::WHITE,
            );
            (0.25, 0.)
        } else {
            p.rect_filled(*map, 6., Color32::from_rgb(51, 70, 76));
            (0., 0.)
        };
        if self.hud.debug_map {
            for key in &s.resident {
                p.rect_filled(patch(*key).shrink(gap), round, LOADED);
            }
            for key in &s.missing {
                p.rect_filled(patch(*key).shrink(gap), round, MUTED);
            }
            for key in &s.pins {
                p.rect_stroke(
                    patch(*key).shrink(gap),
                    round,
                    egui::Stroke::new(2., GOLD),
                    egui::StrokeKind::Inside,
                );
            }
            // After a jump the worker may still be finishing an old request.
            if let Some(key) = s.pending {
                p.rect_filled(patch(key).shrink(gap), round, GOLD);
            }
        }
        let point = |at: [f32; 2]| self.on_map(*map, at.into());
        let inside = p.with_clip_rect(p.clip_rect().intersect(*map));
        if !self.hud.debug_map {
            self.paint_reports(&inside, *map);
            marks = self.paint_places(&inside, *map, point);
        }
        if let Some(shown) = self.displayed {
            let [w, h] = shown.size.map(|n| n as f32);
            let corners = [[0., 0.], [w, 0.], [w, h], [0., h]]
                .map(|xy| point(shown.plane(xy.into(), shown.target_y).into()));
            inside.add(egui::Shape::closed_line(
                corners.to_vec(),
                egui::Stroke::new(1.5, Color32::WHITE),
            ));
            // The edge and the arrow at the centre show which way on the
            // map is up on screen.
            inside.line_segment(
                [corners[0], corners[1]],
                egui::Stroke::new(4., Color32::WHITE),
            );
            let at = point(shown.target);
            let up =
                (corners[0].lerp(corners[1], 0.5) - corners[3].lerp(corners[2], 0.5)).normalized();
            pins::arrowhead(&inside, at, up, 12., INK);
            pins::arrowhead(&inside, at, up, 8.5, Color32::WHITE);
        }
        if !s.covered {
            inside.circle_stroke(point(s.requested), 6., egui::Stroke::new(2., GOLD));
        }
        if !self.hud.debug_map {
            return marks;
        }
        for (i, label) in [
            if s.pins.is_empty() {
                format!(
                    "{} / {} regions loaded",
                    s.resident.len(),
                    s.cells * s.cells
                )
            } else {
                format!(
                    "{} loaded  ·  Work pins: {}",
                    s.resident.len(),
                    s.pins.len()
                )
            },
            format!("{} waiting  ·  {} evicted", s.missing.len(), s.evicted),
            format!("{:.2} MiB static geometry", s.gpu_bytes as f64 / 1048576.),
        ]
        .into_iter()
        .enumerate()
        {
            p.text(
                map.left_bottom() + egui::vec2(0., 6. + i as f32 * 19.),
                egui::Align2::LEFT_TOP,
                label,
                egui::FontId::proportional(super::hud::BODY),
                if i == 0 { LOADED } else { MUTED },
            );
        }
        marks
    }

    pub fn overlay(&mut self, ui: &Ui, rect: Rect) {
        if self.hud.hidden {
            self.hud.pins.clear();
            self.way_back(ui, rect);
            return;
        }
        self.click_pins(ui);
        let Some(s) = &self.status else { return };
        self.hud.marks = self.paint_map(s);
        let p = ui.painter_at(rect);
        if let (Some(id), Some(camera)) = (&self.heatmap, self.displayed) {
            self.land().paint(&p, rect, camera, id);
        }
        if let (Some(brush), Some(camera)) = (&self.brush, self.displayed) {
            self.land().footprint(&p, rect, camera, brush);
        }
        if let Some(camera) = self.displayed {
            self.paint_reported(&p, rect, camera);
            self.paint_sight(&p, rect, camera);
        }
        let card = self.selection(ui, rect);
        if self.hud.selection.replace(card) != Some(card) && self.hud.drawer.is_some() {
            ui.ctx().request_discard("drawer moves clear of the card");
        }
        let (subject, hint) = self.road_overlay(&p, rect, card);
        if card.is_positive() {
            // Keep what the player is working on in sight. Redo this pass
            // rather than show the card over it for a frame.
            let mut avoid = self.hud.panels.clone();
            avoid.push(subject.expand(8.));
            let corner = hud::clear_spot(
                rect.shrink(super::hud::MARGIN),
                card.size(),
                &hud::CARD,
                self.hud.card,
                &avoid,
            );
            if corner != self.hud.card {
                self.hud.card = corner;
                ui.ctx().request_discard("selection card moves clear");
            }
            self.hud.panels.push(card);
        }
        self.outcome_toast(ui, rect);
        self.group_notice(ui, rect);
        self.pins(ui, rect, subject);
        if let Some((at, text, color)) = hint {
            preview::caption(&p, rect, card, at, text, color);
        }
    }
}

// Elevation tint and northwest hillshade are a navigation aid, not
// lighting inputs. North is at the top, like the residency overlay.
fn relief_map(land: &crate::regions::Overview) -> egui::ColorImage {
    let (width, heights) = (land.width, &land.heights);
    // Finer cells step less between neighbours. 12 m is the coarsest.
    let steep = (12. / land.step as f32).sqrt();
    let mut rgb = Vec::with_capacity(heights.len() * 3);
    for (i, &height) in heights.iter().enumerate() {
        let v = f32::from(height);
        let west = if i % width == 0 {
            v
        } else {
            f32::from(heights[i - 1])
        };
        let north = if i < width {
            v
        } else {
            f32::from(heights[i - width])
        };
        if land.wet[i] {
            rgb.extend([66, 140, 166]);
            continue;
        }
        let sun = ((2. * v - west - north) * 0.45 * steep).clamp(-46., 54.);
        // Meadow on the low ground, washed yellow and green like the scene,
        // so level ground reads as grass. Bare rock on the heights.
        let at = [i % width, i / width].map(|n| (n * land.step) as f32);
        let wash = (0.6 * wash(at, 26.) + 0.4 * wash(at, 9.) - 0.5) * (1. - v / 255.);
        let color = [
            92. + v * 0.32 + wash * 76.,
            118. + v * 0.16 + wash * 34.,
            76. + v * 0.24 - wash * 22.,
        ];
        rgb.extend(color.map(|c| (c + sun) as u8));
    }
    egui::ColorImage::from_rgb([width, width], &rgb)
}

/// Smooth noise, 0..1, in patches this many metres wide.
fn wash(at: [f32; 2], size: f32) -> f32 {
    let [x, z] = at.map(|v| v / size);
    let corner = |dx: u32, dz: u32| {
        let n =
            (x as u32 + dx).wrapping_mul(0x9e37_79b1) ^ (z as u32 + dz).wrapping_mul(0x85eb_ca77);
        let n = (n ^ (n >> 15)).wrapping_mul(0x2c1b_3c6d);
        ((n ^ (n >> 13)) & 0xffff) as f32 / 65535.
    };
    let ease = |t: f32| t * t * (3. - 2. * t);
    let (u, v) = (ease(x.fract()), ease(z.fract()));
    let row = |dz| corner(0, dz) + (corner(1, dz) - corner(0, dz)) * u;
    row(0) + (row(1) - row(0)) * v
}
