mod barriers;
mod carriers;
mod commands;
mod game;
mod groups;
mod hud;
mod jobs;
pub(super) use hud::waiting;
pub(super) use needs::Unmet;
mod land;
mod listening;
mod losses;
mod map;
mod marks;
pub(super) mod needs;
mod pins;
mod placement;
mod preview;
mod refusal;
mod roads;
mod saves;
mod script;
mod sight;
mod sightings;
mod works;
pub(super) use carriers::{Household, Picked};
pub(super) use jobs::LeftWork;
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
    DrawStats, PersonId, Trial,
    environment::Key,
    regions::{
        Action, Cache,
        identity::valley::{Lease, Place},
        view::{Live, Status},
    },
    scenario::Start,
    traffic::{Crew, Demand, Stock, SupplyPlan},
};
use egui::Color32;
use std::path::Path;

const LOOK: &str = "Kits are only for looking at · Build in the Live valley";
const KITS_YAW: f32 = 74.;

const LOADED: Color32 = Color32::from_rgb(79, 159, 144);

pub(super) fn package_name(path: &Path) -> String {
    path.file_stem()
        .expect("SQLite package name")
        .to_string_lossy()
        .into_owned()
}

const AGAIN: &str =
    "Discards stock, needs, counts and ordered work · Everyone goes back to work · Marks stay";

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
    fn busy(&self) -> bool {
        self.valley.as_ref().is_some_and(land::Valley::busy)
    }
    fn site(&self, id: &str) -> Option<&crate::Site> {
        self.live.cache.loaded_site(id)
    }
    fn stands_at(&self, id: &str) -> Option<glam::DVec2> {
        let site = self.site(id).map(|site| site.center);
        // What is no building and no wall, as a tree, is known by its blows.
        let struck = || {
            let at = self.live.cache.delivery()?.struck_at(id)?;
            Some(glam::dvec2(at.x, at.z))
        };
        site.or_else(|| self.live.stands_at(id)).or_else(struck)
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
        self.live.locked.is_none()
    }
    fn levels(&self) -> crate::sound::Levels {
        self.listening()
    }
    fn site_name(&self, id: &str) -> String {
        if let Some(kit) = self.exhibit(id) {
            return match self.site(id).filter(|s| s.defence()) {
                Some(part) => format!("{} · {}", kit.name, controls::kind(part)),
                None => kit.name.clone(),
            };
        }
        if let Some(name) = self.work_name(id) {
            return name;
        }
        if let Some(role) = self.live.role(id) {
            let peers = self
                .entrances
                .iter()
                .filter(|e| self.live.role(e) == Some(role));
            if peers.clone().nth(1).is_some()
                && let Some(n) = peers.into_iter().position(|name| name == id)
            {
                return format!("{} {}", role.entry().name, n + 1);
            }
            return role.entry().name.clone();
        }
        match self.site(id) {
            Some(site) if site.defence() => self.barrier_name(id),
            Some(site) => super::format::title(controls::kind(site)),
            // A wall piece in a region that is not loaded still has a line.
            None if crate::wall::line_of(id).1.is_some() => self.barrier_name(id),
            None => "Building".into(),
        }
    }
    fn selected(&self) -> Option<&str> {
        self.selected_site().map(String::as_str)
    }
    fn open_order(&self, id: &str) -> bool {
        self.live.works().any(|b| b.id == id)
    }
    fn cutaway(&self) -> Option<&str> {
        self.cutaway.as_deref()
    }
    fn drawer(&self) -> Option<controls::Drawer> {
        self.hud.drawer
    }
    fn set_drawer(&mut self, panel: Option<controls::Drawer>) -> Result<(), String> {
        self.hud.hidden &= panel.is_none();
        if self.hud.drawer != panel {
            self.hud.map = None;
        }
        self.hud.drawer = panel;
        self.hud.asking = None;
        Ok(())
    }
    fn set_selected(&mut self, id: Option<String>) {
        self.stop_sending();
        self.navigation.release();
        self.live.roads.selected = None;
        let other = Stage::selected(self) != id.as_deref();
        if other {
            self.hud.asking = None;
        }
        if other && self.live.roads.tool.is_none() && self.live.editing_site() {
            self.live.clear_feedback();
        }
        let chosen = self.chosen_so_far();
        self.selection = id.map_or(Selection::Nothing, |id| Selection::Site {
            id,
            refitting: false,
            chosen,
        });
    }
    fn set_cutaway(&mut self, id: Option<String>) {
        self.scene_dirty |= self.cutaway != id;
        self.cutaway = id;
    }
    fn effects(&mut self) -> &mut crate::render::Effects {
        &mut self.effects
    }
    fn report(&mut self, error: Option<String>) {
        self.set_error(error);
    }
    // Streamed regions keep their solved water, not the drainage graph.
    fn land(&self) -> super::heatmap::Land<'_> {
        super::heatmap::Land {
            grids: self.live.cache.owned_grids().collect(),
            relief: None,
            hydrology: self.live.cache.land.map(|l| l.1),
            heatmap: &self.heatmap,
        }
    }
    fn heatmap(&self) -> Option<&str> {
        self.heatmap.field.as_deref()
    }
    fn set_heatmap(&mut self, field: Option<String>) {
        self.heatmap.field = field;
    }
    fn restock(&mut self, stock: Stock) -> Result<(), String> {
        self.live.execute(Action::Restock { stock })
    }
    fn reorder(&mut self, request: usize, units: u32) -> Result<(), String> {
        self.live.execute(Action::Reorder { request, units })
    }
    fn live(&mut self) -> Option<&mut Survey> {
        Some(self)
    }
}

pub(super) struct Toast {
    pub(super) note: String,
    pub(super) depth: usize,
    pub(super) start: Option<f64>,
}

impl PlaybackTarget for Live {
    fn trial(&self) -> Option<&Trial> {
        self.cache.trial()
    }
    fn has_clock(&self) -> bool {
        self.locked.is_none()
    }
    fn step(&mut self, ticks: u32) -> Result<(), String> {
        self.execute(Action::Step { ticks })
    }
    fn orders(&self) -> Vec<crate::regions::Ordered<'_>> {
        self.cache.orders().collect()
    }
    fn clear(&mut self) {
        self.error = self.execute(Action::ClearMotion {}).err();
    }
    fn show_error(&mut self, error: String) {
        self.error = Some(error);
    }
}

impl PlaybackTarget for (&mut Live, &mut Option<Toast>) {
    fn trial(&self) -> Option<&Trial> {
        self.0.trial()
    }
    fn has_clock(&self) -> bool {
        self.0.has_clock()
    }
    fn step(&mut self, ticks: u32) -> Result<(), String> {
        self.0.step(ticks)
    }
    fn orders(&self) -> Vec<crate::regions::Ordered<'_>> {
        self.0.orders()
    }
    fn clear(&mut self) {
        self.0.clear();
    }
    fn show_error(&mut self, error: String) {
        self.0.show_error(error);
        *self.1 = None;
    }
}

enum Selection {
    Nothing,
    /// A building's card. Whoever was chosen when it opened stays chosen,
    /// so a Shift-click on a name there adds to them.
    Site {
        id: String,
        refitting: bool,
        chosen: Vec<PersonId>,
    },
    Carrier(PersonId),
    Group(Vec<PersonId>),
}

#[derive(PartialEq)]
enum Tool {
    Pointer,
    Send { who: PersonId, strike: bool },
    SendGroup,
    Put(crate::Kind),
}

enum Hover {
    Nothing,
    Site(String),
    Carrier(usize),
}

type StateKey = (u64, i64, u64, Option<u64>);
type ToldKey = (u64, i64, u64, (u64, u64, u16));
type PlacesKey = (u64, i64, u64, u64, u64, u64, Option<u64>, usize);
type SpotsKey = (
    PlacesKey,
    (u64, u64, u16),
    Option<String>,
    Option<String>,
    Option<PersonId>,
);
type LevelsKey = ([u32; 3], u64, i64, u64, u32);
type RoadProfilesKey = (u64, i64, u64, u64, u64);
type RoadSegment = [(glam::DVec2, f64); 2];
type CorridorsKey = (Camera, [u32; 4], RoadProfilesKey);
type PressingKey = (PlacesKey, std::collections::BTreeSet<String>);
type WaitsKey = (PlacesKey, bool, Option<String>);
type UnhousedSet = std::collections::HashSet<Option<PersonId>>;

#[derive(PartialEq)]
struct HoverKey {
    pos: [u32; 2],
    rect: [u32; 4],
    camera: Camera,
    cutaway: Option<String>,
    cache_id: u64,
    revision: i64,
    layout_gen: u64,
    published: u64,
    evicted: u64,
    state_gen: u64,
    delivery_tick: Option<u64>,
    env_minute: u16,
    kits_len: usize,
}

#[derive(Clone)]
enum HoverOutcome {
    Carrier(usize),
    Work,
    Road(String),
    Site(String, Option<egui::CursorIcon>),
    Nothing,
}

#[derive(Default)]
struct DerivedCache {
    levels: Option<(LevelsKey, crate::sound::Levels)>,
    listening: listening::Activity,
    extent: Option<((u64, u64, usize), [glam::Vec2; 2])>,
    places: Option<(PlacesKey, std::sync::Arc<Vec<map::Place>>)>,
    spots: Option<(SpotsKey, std::sync::Arc<Vec<map::Place>>)>,
    indoors: Option<(
        StateKey,
        std::sync::Arc<std::collections::BTreeMap<String, u32>>,
    )>,
    told: Option<(ToldKey, std::sync::Arc<crate::Told>)>,
    groups: Option<(StateKey, std::sync::Arc<Vec<crate::traffic::group::Group>>)>,
    hover: Option<(HoverKey, HoverOutcome)>,
    road_profiles: Option<(RoadProfilesKey, std::sync::Arc<Vec<RoadSegment>>)>,
    corridors: Option<(CorridorsKey, std::sync::Arc<Vec<pins::Walkway>>)>,
    pin_layout: Option<(pins::PinLayoutKey, std::sync::Arc<pins::PinLayout>)>,
    unhoused: Option<(StateKey, std::sync::Arc<UnhousedSet>)>,
    pressing: Option<(PressingKey, std::sync::Arc<Vec<groups::Pressing>>)>,
    waits: Option<(WaitsKey, Option<std::sync::Arc<hud::Waits>>)>,
    flags: Option<(u64, std::sync::Arc<marks::Flags>)>,
    losses: Option<(PlacesKey, Option<std::sync::Arc<losses::Page>>)>,
}

pub(super) struct Survey {
    pub live: Live,
    valley: Option<land::Valley>,
    valley_error: Option<String>,
    saves: saves::Saves,
    scripts: script::Scripts,
    began: Option<game::Began>,
    /// The start picked for the next new game.
    chosen: String,
    // Drop after Live has joined the region worker.
    lease: Option<Lease>,
    pub playback: Playback,
    title: String,
    hud: hud::Hud,
    autoplay: bool,
    entrances: Vec<String>,
    from: usize,
    to: usize,
    frame: Frame,
    last_frame: Frame,
    selection: Selection,
    tool: Tool,
    group: groups::Choice,
    ordered: bool,
    hover: Hover,
    pub(super) falling: Vec<(String, String)>,
    cutaway: Option<String>,
    pub(super) effects: crate::render::Effects,
    heatmap: super::heatmap::Heatmap,
    sight: sight::Sight,
    reports: sightings::Reports,
    scene_dirty: bool,
    pub owed: Option<bool>,
    pub navigation: Navigation,
    pub status: Option<Status>,
    pub displayed: Option<Camera>,
    pub(super) panel: Option<(egui::Painter, Rect)>,
    pub(super) brush: Option<crate::Stroke>,
    kits: Vec<crate::showcase::Exhibit>,
    unframed: bool,
    pub(super) patience: Option<std::time::Duration>,
    pub(super) held_frames: u32,
    relief: Option<(u64, egui::TextureHandle)>,
    moving: bool,
    /// The player has looked at the result of the delivery, now complete.
    result_seen: bool,
    toast: Option<Toast>,
    derived: std::cell::RefCell<DerivedCache>,
}

impl Survey {
    pub fn valley(renderer: &Renderer, host: super::scenes::Host) -> Result<Self, String> {
        let saves = host.save_root()?;
        let revisions = saves.as_ref().map(|dir| dir.with_file_name("revisions"));
        let place = Place::new(host.cache_root()?, saves, revisions)?;
        let mut survey = game::Game::new(&place, Start::read(Start::first(), &place.revisions)?)?
            .open(renderer)?;
        survey.patience = host.patience();
        Ok(survey)
    }

    pub fn new(path: &Path, renderer: &Renderer) -> Result<Self, String> {
        Ok(Self::from_cache(
            Cache::open(path, Some(renderer))?,
            package_name(path),
        ))
    }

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

    fn exhibit(&self, id: &str) -> Option<&crate::showcase::Exhibit> {
        let line = crate::wall::line_of(id).0;
        self.kits.iter().find(|kit| kit.id == line)
    }

    fn from_cache(cache: Cache, title: String) -> Self {
        Self::from_live(Live::new(cache), title)
    }

    fn from_live(live: Live, title: String) -> Self {
        let valley = land::streamed(&live);
        let entrances = live.entrances();
        let mut navigation = Navigation::survey(&live, entrances.len() >= 2);
        if entrances.len() < 2
            && let Some(at) = live.cache.spillway
        {
            navigation.jump(at.map(|v| v as f32));
        }
        Self {
            live,
            valley,
            valley_error: None,
            saves: Default::default(),
            scripts: Default::default(),
            began: None,
            chosen: Start::first().into(),
            lease: None,
            playback: Playback::default(),
            title,
            hud: hud::Hud::default(),
            autoplay: false,
            entrances,
            from: 0,
            to: 1,
            frame: Frame::default(),
            last_frame: Frame::default(),
            selection: Selection::Nothing,
            tool: Tool::Pointer,
            group: Default::default(),
            ordered: false,
            hover: Hover::Nothing,
            falling: Vec::new(),
            cutaway: None,
            effects: Default::default(),
            heatmap: Default::default(),
            sight: Default::default(),
            reports: Default::default(),
            scene_dirty: false,
            owed: None,
            navigation,
            status: None,
            displayed: None,
            panel: None,
            brush: None,
            kits: Vec::new(),
            unframed: false,
            patience: None,
            held_frames: 0,
            relief: None,
            moving: false,
            result_seen: false,
            toast: None,
            derived: Default::default(),
        }
    }

    fn state_key(&self) -> StateKey {
        (
            self.live.cache.cache_id(),
            self.live.cache.revision(),
            self.live.state_gen,
            self.live.cache.delivery().map(|t| t.tick),
        )
    }

    fn told_key(&self) -> ToldKey {
        (
            self.live.cache.cache_id(),
            self.live.cache.revision(),
            self.live.state_gen,
            self.live.cache.now_stamp(),
        )
    }

    fn places_key(&self) -> PlacesKey {
        (
            self.live.cache.cache_id(),
            self.live.cache.revision(),
            self.live.cache.layout_gen(),
            self.live.cache.published(),
            self.live.cache.evicted(),
            self.live.state_gen,
            self.live.cache.delivery().map(|t| t.tick),
            self.kits.len(),
        )
    }

    fn cached_told(&self) -> Result<std::sync::Arc<crate::Told>, String> {
        let key = self.told_key();
        if let Some((cached_key, told)) = &self.derived.borrow().told
            && *cached_key == key
        {
            return Ok(std::sync::Arc::clone(told));
        }
        let told = std::sync::Arc::new(self.live.cache.told(None, None)?);
        self.derived.borrow_mut().told = Some((key, std::sync::Arc::clone(&told)));
        Ok(told)
    }

    fn cached_groups(&self) -> std::sync::Arc<Vec<crate::traffic::group::Group>> {
        let key = self.state_key();
        if let Some((cached_key, groups)) = &self.derived.borrow().groups
            && *cached_key == key
        {
            return std::sync::Arc::clone(groups);
        }
        let groups = std::sync::Arc::new(self.live.cache.groups());
        self.derived.borrow_mut().groups = Some((key, std::sync::Arc::clone(&groups)));
        groups
    }

    pub(super) fn cached_unhoused(&self) -> std::sync::Arc<UnhousedSet> {
        let key = self.state_key();
        if let Some((cached_key, unhoused)) = &self.derived.borrow().unhoused
            && *cached_key == key
        {
            return std::sync::Arc::clone(unhoused);
        }
        let mut set = UnhousedSet::new();
        if let Some(t) = self.live.cache.delivery() {
            for e in t.supply.iter().flat_map(|b| b.unhoused()) {
                set.insert(e.person.clone());
            }
        }
        let set = std::sync::Arc::new(set);
        self.derived.borrow_mut().unhoused = Some((key, std::sync::Arc::clone(&set)));
        set
    }

    pub(super) fn set_error(&mut self, error: Option<String>) {
        self.live.error = error;
        if self.live.error.is_some() {
            self.toast = None;
        }
    }

    fn selected_site(&self) -> Option<&String> {
        match &self.selection {
            Selection::Site { id, .. } => Some(id),
            _ => None,
        }
    }

    fn refitting(&self) -> bool {
        matches!(
            self.selection,
            Selection::Site {
                refitting: true,
                ..
            }
        )
    }

    fn set_refitting(&mut self, on: bool) {
        if let Selection::Site { refitting, .. } = &mut self.selection {
            *refitting = on;
        }
    }

    pub fn hovered(&self) -> Option<&String> {
        match &self.hover {
            Hover::Site(id) => Some(id),
            _ => None,
        }
    }

    fn picked_id(&self) -> Option<&PersonId> {
        match &self.selection {
            Selection::Carrier(id) => Some(id),
            _ => None,
        }
    }

    pub fn chosen(&self) -> &[PersonId] {
        match &self.selection {
            Selection::Group(people) => people,
            _ => &[],
        }
    }

    /// Close the card. A building's card opened over a choice goes back to it.
    fn dismiss(&self) -> controls::Control {
        match &self.selection {
            Selection::Site { chosen, .. } if !chosen.is_empty() => {
                controls::Control::ChoosePeople {
                    people: chosen.clone(),
                }
            }
            _ => controls::Control::Select { id: None },
        }
    }

    /// The chosen, also while a building's card is open over them.
    fn kept(&self) -> &[PersonId] {
        match &self.selection {
            Selection::Group(people) | Selection::Site { chosen: people, .. } => people,
            _ => &[],
        }
    }

    fn striking(&self) -> bool {
        self.striker().is_some()
    }

    fn striker(&self) -> Option<&PersonId> {
        match &self.tool {
            Tool::Send { who, strike: true } => Some(who),
            _ => None,
        }
    }

    fn sending_group(&self) -> bool {
        self.tool == Tool::SendGroup
    }

    fn putting(&self) -> Option<crate::Kind> {
        match self.tool {
            Tool::Put(kind) => Some(kind),
            _ => None,
        }
    }

    pub fn reports_shown(&self) -> bool {
        self.reports.shown
    }

    pub fn interface_hidden(&self) -> bool {
        self.hud.hidden
    }

    #[cfg(test)]
    pub fn pinned(&self) -> impl Iterator<Item = Rect> + Clone {
        self.hud.pins.iter().map(|pin| pin.0)
    }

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
        self.live.cache.held_frames = self.held_frames;
        self.live.cache.frame();
        self.live.hear_out(Some(std::time::Duration::ZERO));
        if self.live.hearing() {
            ui.ctx().request_repaint();
        }
        if self.live.committing() || self.live.hearing() || previewing {
            self.playback.hold(ui);
        } else {
            self.playback
                .begin_frame(ui, &mut (&mut self.live, &mut self.toast), recording);
        }
        self.live.poll();
        if self.poll_sight(None) {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(8));
        }
        self.result_seen &= self.completed();
        self.check_carrier();
        self.check_order();
        self.poll_script(std::time::Duration::ZERO);
        self.tell_news();
        self.tell_trouble();
        if self.checking_script() {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(50));
        }
        for id in std::mem::take(&mut self.live.removed) {
            if self.selected_site() == Some(&id) {
                self.selection = Selection::Nothing;
            }
            if self.cutaway.as_ref() == Some(&id) {
                self.set_cutaway(None);
            }
        }
        let order = (self.selected_site()).filter(|id| crate::traffic::build::is_order(id));
        if order.is_some_and(|id| !self.live.works().any(|b| b.id == *id)) {
            self.selection = Selection::Nothing;
        }
        if std::mem::take(&mut self.live.entrances_changed) {
            let next = self.live.entrances();
            // Keep each selection by identity. If one disappears, use
            // an unclaimed door instead of silently aliasing two endpoints.
            let mut selected = [self.from, self.to].map(|i| {
                self.entrances
                    .get(i)
                    .and_then(|id| next.iter().position(|name| name == id))
            });
            for i in 0..selected.len() {
                if selected[i].is_none() {
                    selected[i] = (0..next.len()).find(|j| !selected.contains(&Some(*j)));
                }
            }
            [self.from, self.to] = selected.map(|i| i.unwrap_or(next.len()));
            self.entrances = next;
        }
    }

    pub fn fixed_geometry_bytes(&self) -> u64 {
        self.live.cache.fixed_geometry_bytes()
    }

    pub fn waits_for_workers(&self) -> bool {
        self.patience.is_none() || self.held_frames > 0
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
        &mut self,
        renderer: &Renderer,
        target: Option<&Target>,
        previous: DrawStats,
    ) -> DrawStats {
        self.owed = self.owed.map(|_| false);
        DrawStats {
            last_static: previous.last_static,
            lamps: previous.lamps,
            ..renderer.resident_stats(self.live.cache.scene(), target)
        }
    }

    pub fn last_frame(&self) -> &Frame {
        &self.last_frame
    }

    #[cfg(test)]
    pub fn surface_seconds(&self) -> f32 {
        self.last_frame.seconds
    }

    pub fn lay_out(
        &mut self,
        renderer: &Renderer,
        camera: Camera,
        target: &Target,
        previous: DrawStats,
        seconds: f64,
    ) -> DrawStats {
        // Off-camera jobs keep ticking without forcing an unchanged scene
        // to redraw. Compare poses too: the camera may be stationary.
        self.live.cache.prepare_frame(&mut self.frame, camera);
        self.frame.effects = self.effects;
        self.frame
            .set_clock(self.live.cache.scene(), camera, seconds);
        let stats = self.held(renderer, Some(target), previous);
        if self.scene_dirty || self.displayed != Some(camera) || self.frame != self.last_frame {
            self.scene_dirty = false;
            self.displayed = Some(camera);
            std::mem::swap(&mut self.frame, &mut self.last_frame);
            self.owed = Some(true);
        }
        stats
    }

    pub fn present(
        &mut self,
        renderer: &mut Renderer,
        target: &Target,
        recording: &mut Recorder,
    ) -> Option<(DrawStats, bool)> {
        let last = self.owed.take()?;
        let (scene, camera) = (self.live.cache.scene(), self.displayed?);
        let (cutaway, frame) = (self.cutaway.as_deref(), &self.last_frame);
        let stats = recording.scene(|| renderer.draw(scene, camera, target, cutaway, frame));
        Some((stats, last))
    }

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
        self.result_seen = self.completed();
        let names: Vec<_> = self.entrances.iter().map(|id| self.site_name(id)).collect();
        if self.live.cache.hauling().is_some() {
            let entrances = &self.entrances;
            let people = self.names();
            let site = |id: &str| {
                (entrances.iter().position(|e| e == id)).map_or("Building", |n| names[n].as_str())
            };
            let who = |id: &PersonId| people.of(&id.to_string()).to_owned();
            let trial = self.live.cache.trial();
            if let Some(control) = self.playback.orders(ui, trial, site, who) {
                self.control(control);
            }
            if let Some(control) = self.work_rows(ui, None) {
                self.control(control);
            }
            if let Some(why) = self.shortfall() {
                ui.colored_label(GOLD, why);
                let mut short: Vec<_> = self.short().iter().map(|n| n.site.clone()).collect();
                short.dedup();
                let mut chosen = None;
                ui.horizontal_wrapped(|ui| {
                    for id in short {
                        if ui.button(self.site_name(&id)).clicked() {
                            chosen = Some(id);
                        }
                    }
                });
                if let Some(id) = chosen {
                    self.control(controls::Control::Select { id: Some(id) });
                }
            }
            ui.separator();
            if self.hud.ask(
                ui,
                hud::Ask::Start,
                "Start again…",
                AGAIN,
                "Start work again",
            ) {
                self.control(controls::Control::StartWork {});
            }
            if self.hud.ask(
                ui,
                hud::Ask::Clear,
                "Clear…",
                "Discards stock, needs, counts and ordered work",
                "End delivery",
            ) {
                self.control(controls::Control::EndDelivery {});
            }
        } else if !self.live.preparing() && !self.live.editing_site() {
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
            site("From", &mut self.from);
            site("To", &mut self.to);
            let good = &crate::roles::goods()[0].id;
            let deliver = egui::Button::new(format!("Deliver 2 {good}"));
            if ui.add_enabled(self.from != self.to, deliver).clicked() {
                let from = self.entrances[self.from].clone();
                let to = self.entrances[self.to].clone();
                let plan = SupplyPlan {
                    right_of_way: true,
                    fair: true,
                    feeds: false,
                    crews: vec![Crew {
                        home: from.clone(),
                        count: 2,
                    }],
                    stock: vec![Stock {
                        site: from.clone(),
                        good: good.clone(),
                        units: 2,
                    }],
                    requests: vec![Demand {
                        from,
                        to,
                        good: good.clone(),
                        units: 2,
                    }],
                    production: vec![],
                    needs: vec![],
                    kept: Vec::new(),
                };
                self.control(controls::Control::Supply { plan });
            }
            if ui
                .button("Start work")
                .on_hover_text("Everyone makes, keeps and carries what their building is for")
                .clicked()
            {
                self.control(controls::Control::StartWork {});
                ui.ctx().request_repaint();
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
        if let (Some(id), Some(camera)) = (&self.heatmap.field, self.displayed) {
            self.land().paint(&p, rect, camera, id);
        }
        if let (Some(brush), Some(camera)) = (&self.brush, self.displayed) {
            self.land().footprint(&p, rect, camera, brush);
        }
        if let Some(camera) = self.displayed {
            self.paint_reported(&p, rect, camera);
            self.paint_sight(&p, rect, camera);
            self.paint_works(&p, rect, camera);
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
        self.look_at_breaches();
        self.outcome_toast(ui, rect);
        self.group_notice(ui, rect);
        self.losses_panel(ui, rect);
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
