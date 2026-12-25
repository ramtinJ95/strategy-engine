use crate::{
    Camera, Command, Part, Recipe, Reply, Session, Side, Site, Trial, World, environment::Key,
    journal::Comparison, scenario::Scenario,
};
use glam::{Vec2, Vec3, Vec3Swizzles};
use std::sync::Arc;

/// Provenance of the last successful open, not the current playback cursor.
#[derive(serde::Serialize)]
pub(super) struct Saved {
    #[serde(skip)]
    source: Arc<Scenario>,
    pub scenario_revision: String,
    pub slot: String,
    pub revision: u64,
    #[serde(flatten)]
    pub report: Comparison,
}

impl Saved {
    pub fn reload(&self) -> Result<Editor, String> {
        Editor::slot(self.source.clone(), &self.scenario_revision, &self.slot).map_err(|error| {
            // A decoder diagnostic can quote a corrupt field. Never
            // hand a blob-sized string to the one-line status painter.
            if error.len() > 160 {
                format!("{}…", &error[..error.floor_char_boundary(160)])
            } else {
                error
            }
        })
    }
}

struct Drag {
    grab: Grab,
    applied: bool,
    trial: Option<Trial>,
    /// The world before the first applied step. Cancel restores it
    /// exactly, including which trees and rocks are generated cover.
    before: Option<Box<crate::World>>,
}

enum Grab {
    Site {
        id: String,
        offset: Vec2,
        original: Box<Site>,
        last: Option<Vec2>,
    },
    Stairs {
        start: Vec2,
        metres_per_pixel: Vec2,
        original: f64,
        last: f64,
    },
}

// An explicit deck continues as a plane past its edge, but ground
// follows the first bank face or floor, even behind a span shoulder.
fn drag_point(world: &World, site: &Site, camera: Camera, pixel: Vec2) -> Option<Vec3> {
    let level = site.level.as_deref()?;
    if level == crate::terrain::GROUND {
        return Some(camera.ground_drag(world, pixel));
    }
    let y = world.spans[level].top() as f32;
    let at = camera.plane(pixel, y);
    Some(Vec3::new(at.x, y, at.y))
}

impl super::controls::Stage for Editor {
    fn drawer(&self) -> Option<super::Drawer> {
        self.drawer
    }
    fn set_drawer(&mut self, panel: Option<super::Drawer>) -> Result<(), String> {
        if !matches!(panel, None | Some(super::Drawer::Scenes)) {
            return Err("this drawer requires the live valley".into());
        }
        self.drawer = panel;
        Ok(())
    }
    fn environment(&self) -> crate::Environment {
        self.session.world.environment
    }
    fn dial(&mut self, key: Key, value: Option<u16>) -> Result<(), String> {
        self.edit(match (key, value) {
            (Key::Time, minute) => Command::SetTime {
                minute: minute.ok_or(super::controls::NO_TIME)?,
            },
            (Key::DayLength, minutes) => Command::SetDayLength { minutes },
            (Key::Quantity(quantity), value) => Command::Hold { quantity, value },
        });
        self.error.take().map_or(Ok(()), Err)
    }
    fn busy(&self) -> bool {
        self.dragging() || self.valley_busy()
    }
    fn site(&self, id: &str) -> Option<&Site> {
        self.session.world.sites.get(id).map(|s| &s.plan)
    }
    fn elevation(&self, id: &str) -> f32 {
        let world = &self.session.world;
        super::site_elevation(world, id, world.sites[id].center)
    }
    fn trial(&self) -> Option<&crate::Trial> {
        self.session.trial.as_ref()
    }
    fn tunnel(&self, id: &str) -> bool {
        self.session.world.spans.contains_key(id)
    }
    fn selected(&self) -> Option<&str> {
        self.selected.as_deref()
    }
    fn cutaway(&self) -> Option<&str> {
        self.cutaway.as_deref()
    }
    fn set_selected(&mut self, id: Option<String>) {
        self.selected = id;
    }
    fn set_cutaway(&mut self, id: Option<String>) {
        self.cutaway = id;
    }
    fn restock(&mut self, stock: crate::traffic::Stock) -> Result<(), String> {
        self.session.execute(Command::Restock { stock }).map(drop)
    }
    fn reorder(&mut self, request: usize, units: u32) -> Result<(), String> {
        let reorder = Command::Reorder { request, units };
        self.session.execute(reorder).map(drop)
    }
    fn effects(&mut self) -> &mut crate::render::Effects {
        &mut self.effects
    }
    fn report(&mut self, error: Option<String>) {
        self.error = error;
    }
    fn land(&self) -> super::heatmap::Land<'_> {
        let relief = self.displayed_world().relief.as_ref();
        super::heatmap::Land {
            grids: relief
                .map(|r| {
                    let (min, stride) = r.grid.extent();
                    (min, stride - 1, &*r.grid)
                })
                .into_iter()
                .collect(),
            relief,
            hydrology: self.displayed_world().hydrology,
            heatmap: &self.heatmap,
        }
    }
    fn heatmap(&self) -> Option<&str> {
        self.heatmap.field.as_deref()
    }
    fn set_heatmap(&mut self, field: Option<String>) {
        self.heatmap.field = field;
    }
}

/// A move is reversible until release, including a suspended travel trial.
pub(super) struct Editor {
    pub saved: Option<Box<Saved>>,
    pub title: &'static str,
    pub session: Session,
    pub selected: Option<String>,
    pub cutaway: Option<String>,
    pub effects: crate::render::Effects,
    pub heatmap: super::heatmap::Heatmap,
    pub error: Option<String>,
    pub dirty: bool,
    pub recipe: Option<Recipe>,
    pub wall: Option<Vec<[i32; 2]>>,
    /// Fit a gate wherever the drawn line crosses an authored road.
    pub wall_gates: bool,
    /// The barrier kit the next drawn line is laid from.
    pub wall_kit: crate::barrier::KitName,
    /// The laid line the next click fits an opening into.
    pub opening: Option<String>,
    /// The drawer open in the sidebar: the Scenes menu or none.
    pub drawer: Option<super::Drawer>,
    pub valley: Option<super::valley::Valley>,
    pub road_draft: Option<Vec<[f64; 2]>>,
    /// The crossing kit that carries the drafted road over water, if any.
    pub road_deck: Option<&'static str>,
    initial_recipe: Option<Recipe>,
    drag: Option<Drag>,
    initial: World,
    initial_closed_road: Option<String>,
    initial_trial: Option<Trial>,
}

impl Editor {
    pub fn slot(
        source: Arc<Scenario>,
        scenario_revision: &str,
        slot: &str,
    ) -> Result<Self, String> {
        let mut play = source.play(scenario_revision)?;
        let (revision, report) = play.open_slot(slot)?;
        let mut editor = Self::new("Delivery", play.into_view());
        editor.saved = Some(Box::new(Saved {
            source,
            scenario_revision: scenario_revision.into(),
            slot: slot.into(),
            revision,
            report,
        }));
        Ok(editor)
    }

    pub fn terrace() -> Self {
        let mut editor = Self::load(include_str!("../../scenes/terrace.jsonl"))
            .expect("valid bundled terrace layout");
        editor.title = "Terrace";
        editor.selected = Some("fountain".into());
        editor
    }

    pub fn map(source: &str) -> Result<Self, String> {
        let plan = serde_json::from_str(source).map_err(|e| format!("map: {e}"))?;
        let mut session = Session::default();
        session.execute(Command::Map { plan })?;
        let mut editor = Self::new("Map", session);
        editor.selected = editor
            .session
            .world
            .sites
            .iter()
            .find(|(_, site)| site.door.is_some())
            .map(|(id, _)| id.clone());
        Ok(editor)
    }

    pub fn load(source: &str) -> Result<Self, String> {
        Self::replay(source, Session::default())
    }

    pub(super) fn replay(source: &str, mut session: Session) -> Result<Self, String> {
        #[derive(serde::Deserialize)]
        #[serde(tag = "op", rename_all = "snake_case")]
        enum SkippedQuery {
            CandidateRoute(serde::de::IgnoredAny),
            CandidateImpact(serde::de::IgnoredAny),
        }
        let mut recipe = None;
        for (i, line) in source.lines().enumerate() {
            let cmd = match serde_json::from_str(line) {
                Ok(cmd) => cmd,
                // A trace can include a refused preview with invalid edit arguments.
                Err(_) if serde_json::from_str::<SkippedQuery>(line).is_ok() => continue,
                Err(e) => return Err(format!("scene line {}: {e}", i + 1)),
            };
            // Replay edits and movement. Inspecting an agent trace should
            // never run its captures or create a second graphics device.
            if matches!(
                cmd,
                Command::Inspect {}
                    | Command::Route { .. }
                    | Command::CandidateRoute { .. }
                    | Command::CandidateImpact { .. }
                    | Command::SupplyPlan {}
                    | Command::CustodyTrace { .. }
                    | Command::LaneDistance {}
                    | Command::SurfaceDistance {}
                    | Command::Census {}
                    | Command::Fingerprint {}
                    | Command::Resident { .. }
                    | Command::Pose { .. }
                    | Command::Surface { .. }
                    | Command::Water { .. }
                    | Command::CalmReach { .. }
                    | Command::Preview {}
                    | Command::Sweep { .. }
                    | Command::Shelter { .. }
                    | Command::RainSample { .. }
                    | Command::Doorway { .. }
                    | Command::Forecast { .. }
                    | Command::Pick { .. }
                    | Command::Capture { .. }
            ) {
                continue;
            }
            match cmd {
                Command::Generate { recipe: r } => recipe = Some(r),
                Command::Reset {} | Command::Map { .. } => recipe = None,
                _ => {}
            }
            session
                .execute(cmd)
                .map_err(|e| format!("scene line {}: {e}", i + 1))?;
        }
        let mut editor = Self::new("Replay", session);
        if recipe.is_some() {
            editor.recipe = recipe;
            editor.initial_recipe = recipe;
            editor.select_settlement();
        }
        Ok(editor)
    }

    fn new(title: &'static str, session: Session) -> Self {
        Self {
            saved: None,
            title,
            initial: session.world.clone(),
            initial_closed_road: session.closed_road.clone(),
            initial_trial: session.trial.clone(),
            initial_recipe: None,
            recipe: None,
            wall: None,
            wall_gates: true,
            wall_kit: Default::default(),
            opening: None,
            drawer: None,
            valley: super::valley::Valley::new(&session.world),
            session,
            selected: None,
            cutaway: None,
            effects: Default::default(),
            heatmap: Default::default(),
            road_draft: None,
            road_deck: None,
            error: None,
            dirty: true,
            drag: None,
        }
    }

    pub fn reset(&mut self) {
        self.session.world.clone_from(&self.initial);
        self.session
            .closed_road
            .clone_from(&self.initial_closed_road);
        self.session.trial.clone_from(&self.initial_trial);
        self.recipe = self.initial_recipe;
        self.wall = None;
        self.opening = None;
        self.valley = super::valley::Valley::new(&self.session.world);
        self.road_draft = None;
        self.selected = self
            .selected
            .take()
            .filter(|id| self.initial.sites.contains_key(id));
        if self.recipe.is_some() {
            self.select_settlement();
        }
        self.cutaway = None;
        self.drag = None;
        self.dirty = true;
        self.error = None;
    }

    fn select_settlement(&mut self) {
        self.wall = None;
        self.opening = None;
        self.title = match self.recipe.map(|r| r.landscape) {
            Some(crate::Landscape::Highlands) => "Highlands",
            Some(crate::Landscape::Town) => "Town",
            Some(crate::Landscape::Street) => "Street",
            _ => "Village",
        };
        self.selected = self
            .session
            .world
            .sites
            .contains_key("bakery")
            .then(|| "bakery".into());
    }

    pub fn large_map(&self) -> bool {
        // The largest village fits the ordinary list (7 plots + 38 props).
        self.session.world.sites.len() > 45
    }

    pub fn regenerate(&mut self, recipe: Recipe) {
        self.edit(Command::Generate { recipe });
        if self.error.is_none() {
            self.road_draft = None;
            self.cutaway = None;
            self.select_settlement();
        }
    }

    pub fn selection(&self) -> Option<(&str, &Site)> {
        let id = self.selected.as_deref()?;
        Some((id, &self.session.world.sites[id]))
    }

    pub fn dragging(&self) -> bool {
        self.drag.is_some()
    }

    pub fn wall_point(&self, camera: Camera, pixel: Vec2) -> [i32; 2] {
        let hit = camera
            .terrain(&self.session.world, pixel, self.cutaway.as_deref())
            .0;
        let mut p = hit.xz().round().as_ivec2().to_array();
        if let Some(last) = self.wall.as_ref().and_then(|points| points.last()) {
            if (p[0] - last[0]).abs() > (p[1] - last[1]).abs() {
                p[1] = last[1];
            } else {
                p[0] = last[0];
            }
        }
        p
    }

    /// The laid line the selected barrier piece belongs to.
    pub fn selected_line(&self) -> Option<String> {
        let id = self.selected.as_deref()?;
        let world = &self.session.world;
        world.sites.get(id).filter(|site| site.defence())?;
        [Some(id), id.rsplit_once('-').map(|(line, _)| line)]
            .into_iter()
            .flatten()
            .find(|line| world.wall_line(line).is_ok())
            .map(str::to_owned)
    }

    pub fn select(&mut self, camera: Camera, pixel: Vec2) {
        self.error = None;
        if let Some(wall) = self.opening.clone() {
            let at = self.wall_point(camera, pixel);
            self.edit(Command::FitOpening { wall, at });
            if self.error.is_none() {
                self.opening = None;
            }
            return;
        }
        if self.wall.is_some() {
            let p = self.wall_point(camera, pixel);
            let points = self.wall.as_mut().unwrap();
            if let &[start, tower] = points.as_slice() {
                let world = &self.session.world;
                let id = (1..)
                    .map(|i| format!("watch{i}"))
                    .find(|id| {
                        let prefix = format!("{id}-");
                        !world
                            .sites
                            .keys()
                            .chain(world.roads.keys())
                            .chain(world.spans.keys())
                            .any(|key| key == id || key.starts_with(&prefix))
                    })
                    .unwrap();
                let points = [start, tower, p];
                let kit = self.wall_kit.name().to_owned();
                let openings = if self.wall_gates {
                    match world.wall_crossings(&kit, points) {
                        Ok(found) => found,
                        Err(error) => {
                            self.error = Some(error);
                            return;
                        }
                    }
                } else {
                    Vec::new()
                };
                self.edit(Command::Wall {
                    id: id.clone(),
                    points,
                    openings,
                    kit,
                    top: None,
                });
                if self.error.is_none() {
                    self.selected = Some(id);
                    self.wall = None;
                }
            } else if let &[start] = points.as_slice()
                && let Err(error) = crate::wall::arm(start, p)
            {
                self.error = Some(error);
            } else {
                points.push(p);
            }
            return;
        }
        let reply = self.session.world.pick_resolved(
            camera.into(),
            pixel.as_dvec2().into(),
            self.cutaway.as_deref(),
        );
        match reply {
            Ok(Reply::Pick {
                site,
                ground,
                terrain,
                level,
                ..
            }) => {
                if let Some(points) = &mut self.road_draft {
                    if site.is_some() || level.is_some_and(|id| id != crate::terrain::GROUND) {
                        self.error = Some("Choose an open point on the terrain".into());
                    } else if points.len() == crate::routes::MAX_CART_POINTS {
                        self.error = Some("Road already has 32 points".into());
                    } else {
                        points.push(ground);
                    }
                    return;
                }
                let terrace_step = terrain == Some(Part::Stairs)
                    && level.is_none_or(|id| id == crate::terrain::GROUND);
                self.selected = site;
                let grab = if let Some((id, site)) = self.selection() {
                    if site.defence() {
                        return;
                    }
                    let anchor = drag_point(&self.session.world, site, camera, pixel)
                        .map_or_else(|| glam::DVec2::from(ground).as_vec2(), |p| p.xz());
                    Grab::Site {
                        id: id.to_owned(),
                        original: Box::new(site.clone()),
                        offset: site.center.as_vec2() - anchor,
                        last: Some(site.center.as_vec2()),
                    }
                } else if terrace_step {
                    // Resolve pointer motion along the projected wall. A
                    // second ground pick would jump to a different height
                    // as soon as the cursor left the original flight.
                    let east = camera.project(Vec3::X) - camera.project(Vec3::ZERO);
                    let original = self.session.world.terrace.unwrap().stair_x;
                    Grab::Stairs {
                        start: pixel,
                        metres_per_pixel: east / east.length_squared(),
                        original,
                        last: original,
                    }
                } else {
                    self.drag = None;
                    return;
                };
                self.drag = Some(Drag {
                    grab,
                    applied: false,
                    trial: None,
                    before: None,
                });
            }
            Err(err) => self.error = Some(err),
            _ => unreachable!("pick returns a pick reply"),
        }
    }

    pub fn apply(&mut self, id: String, site: Site) {
        self.edit(Command::Site { id, site });
    }

    /// Every editor command runs here, so a command that replaces pieces
    /// of the world never leaves the selection on a site that is gone. A
    /// closure that strands a carrier reports it as the error.
    pub fn execute(&mut self, command: Command) -> Result<(), String> {
        let result = match self.session.execute(command) {
            Ok(Reply::RoadClosure(report) | Reply::GateClosure(report)) => report
                .stranded
                .into_iter()
                .next()
                .map_or(Ok(()), |no| Err(no.error.in_full())),
            other => other.map(drop),
        };
        self.resolve();
        result
    }

    /// Keep the selection and cutaway only while the world still has them.
    pub fn resolve(&mut self) {
        let world = &self.session.world;
        self.selected = self
            .selected
            .take()
            .filter(|id| world.sites.contains_key(id));
        self.cutaway = self
            .cutaway
            .take()
            .filter(|id| world.sites.contains_key(id) || world.spans.contains_key(id));
    }

    pub fn edit(&mut self, command: Command) {
        let geometry_edit = !matches!(
            command,
            Command::SetTime { .. }
                | Command::SetDayLength { .. }
                | Command::Hold { .. }
                | Command::SetWeather { .. }
        );
        self.error = self.execute(command).err();
        self.dirty |= geometry_edit && self.error.is_none();
    }

    pub fn preview(&mut self, camera: Camera, pixel: Vec2) {
        let Some(drag) = &mut self.drag else { return };
        let command = match &mut drag.grab {
            Grab::Site {
                id,
                offset,
                original,
                last,
            } => {
                let point = drag_point(&self.session.world, original, camera, pixel)
                    .unwrap_or_else(|| {
                        camera
                            .terrain(&self.session.world, pixel, self.cutaway.as_deref())
                            .0
                    });
                let candidate = point.xz() + *offset;
                if original.level.as_deref() == Some(crate::terrain::GROUND) {
                    // A stationary grab on a silhouette can have rock behind it.
                    let start = original.center.as_vec2();
                    if !drag.applied && candidate.distance(start) < 0.001 {
                        *last = Some(start);
                        self.error = None;
                        return;
                    }
                    // Check the pointer, not the offset site centre. Crossing the
                    // lip can change visibility within the 1 mm preview threshold.
                    // Span stairs belong to the span; its banks belong to ground.
                    let (_, _, part, level) =
                        camera.terrain(&self.session.world, pixel, self.cutaway.as_deref());
                    if part.is_some() && level != crate::terrain::GROUND {
                        *last = None;
                        self.error = Some(format!("Ground hidden by span {level}"));
                        return;
                    }
                }
                if last.is_some_and(|p| candidate.distance(p) < 0.001) {
                    return;
                }
                *last = Some(candidate);
                let mut site = (**original).clone();
                site.center = candidate.as_dvec2();
                Command::Site {
                    id: id.clone(),
                    site,
                }
            }
            Grab::Stairs {
                start,
                metres_per_pixel,
                original,
                last,
            } => {
                let x = *original + f64::from((pixel - *start).dot(*metres_per_pixel));
                if (x - *last).abs() < 0.001 {
                    return;
                }
                *last = x;
                Command::MoveStairs { x }
            }
        };
        // A successful layout command clears its trial. Move the original
        // into the gesture instead of copying thousands of agents on press.
        // A rejected first preview leaves that same live trial in place.
        let live = self.session.trial.take();
        let before = (!drag.applied).then(|| Box::new(self.session.world.clone()));
        self.error = self.execute(command).err();
        if self.error.is_some() {
            self.session.trial = live;
            return;
        }
        let drag = self.drag.as_mut().expect("a preview runs during a drag");
        if !drag.applied {
            drag.trial = live;
            drag.applied = true;
            drag.before = before;
        }
        self.dirty = true;
    }

    pub fn finish(&mut self, cancel: bool) {
        let Some(drag) = self.drag.take() else { return };
        // A preview temporarily owns the trial. Validate the actual move
        // against it on release, before discarding the rollback state.
        if !cancel
            && self.error.is_none()
            && let (Some(trial), Grab::Site { id, original, .. }) = (&drag.trial, &drag.grab)
        {
            let to = self.session.world.sites[id].center;
            self.error = trial.check_destination_move(id, original.center, to).err();
        }
        if cancel || self.error.is_some() {
            if !drag.applied {
                if cancel {
                    self.error = None;
                }
                return;
            }
            // Restore the exact world from before the gesture: the layout,
            // its paths and which trees and rocks are generated cover.
            self.session.world = *drag.before.expect("an applied drag records its start");
            self.session.trial = drag.trial;
            self.dirty = true;
            if cancel {
                self.error = None;
            }
        }
    }

    pub fn rotate(&mut self) {
        if self.dragging() {
            return;
        }
        let Some((id, site)) = self.selection() else {
            return;
        };
        if site.defence() || site.door.is_none() && site.size.x == site.size.y {
            return;
        }
        let mut rotated = site.clone();
        rotated.size = glam::DVec2::new(site.size.y, site.size.x);
        rotated.door = site.door.map(|side| match side {
            Side::North => Side::East,
            Side::East => Side::South,
            Side::South => Side::West,
            Side::West => Side::North,
        });
        self.apply(id.to_owned(), rotated);
    }
}

#[cfg(test)]
mod tests;
