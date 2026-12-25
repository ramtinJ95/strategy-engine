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
        }
    }
    fn heatmap(&self) -> Option<&str> {
        self.heatmap.as_deref()
    }
    fn set_heatmap(&mut self, field: Option<String>) {
        self.heatmap = field;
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
    pub heatmap: Option<String>,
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
            heatmap: None,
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

#[test]
fn wide_view_selects_the_same_roof_and_deck_point() {
    let mut editor = Editor::load(include_str!("../../scenes/underpass-house.jsonl")).unwrap();
    // Aim off-centre at west: -1/4 span in X and +1/16 span down
    // the screen. At y=7 the ray hits (-18, 7, -3+2√2-3).
    let mut reference = None;
    for size in [[2048, 1440], [2316, 1440], [1158, 720]] {
        let camera = Camera {
            size,
            target: [-10., -3.],
            target_y: 10.,
            span: 32.,
            yaw: 0.,
            tilt: Some(45.),
        }
        .resolve_view()
        .unwrap();
        let [w, h] = size.map(|n| n as f32);
        let pixel = Vec2::new(w / 4., h / 2. + w / 16.);
        editor.selected = None;
        editor.select(camera, pixel);
        assert_eq!(editor.error, None, "{size:?}");
        assert_eq!(editor.selected.as_deref(), Some("west"));
        assert!(editor.dragging());
        editor.finish(false);

        let command = Command::Pick {
            camera: camera.into(),
            pixel: pixel.as_dvec2().into(),
            cutaway: None,
        };
        if size[0] > 2048 {
            assert_eq!(
                editor.session.execute(command).unwrap_err(),
                "camera size must be 64..2048 pixels per side"
            );
            // Scene x = 2171.25, beyond the public limit. At 15/16
            // width the ray is 14 m east of the target: x = 2 + 14.
            let right = Camera {
                target: [2., -3.],
                ..camera
            }
            .resolve_view()
            .unwrap();
            editor.select(right, Vec2::new(w * 15. / 16., pixel.y));
            assert_eq!(editor.error, None);
            assert_eq!(editor.selected.as_deref(), Some("east"));
            assert!(editor.dragging());
            editor.finish(false);
        } else {
            assert!(matches!(editor.session.execute(command).unwrap(),
                Reply::Pick { site: Some(id), part: Some(Part::Roof), .. } if id == "west"));
        }
        let (_, ray, _, _) = camera.terrain(&editor.session.world, pixel, None);
        let hit = ray.start + ray.delta * ray.limit;
        let expected = glam::DVec3::new(-18., 7., 2. * 2f64.sqrt() - 6.);
        // Allow f64 roundoff in the clip depth and ray-plane intersection.
        assert!(hit.distance(expected) < 1e-12, "{size:?} {hit}");
        assert!(hit.distance(*reference.get_or_insert(hit)) < 1e-12);
    }
}

#[test]
fn open_hall_refuses_a_lift_without_changing_the_cutaway() {
    let scene = concat!(
        include_str!("../../scenes/open-hall.jsonl"),
        r#"{"op":"site","id":"shop","center":[12,0],"size":[5,4],"door":"south"}"#
    );
    use super::controls::{run, toggle_roof};
    for previous in [None, Some("shop")] {
        let mut editor = Editor::load(scene).unwrap();
        if let Some(id) = previous {
            editor.selected = Some(id.into());
            let toggle = toggle_roof(&editor);
            run(&mut editor, toggle);
        }
        assert_eq!(editor.cutaway.as_deref(), previous);
        assert!(editor.error.is_none());

        editor.selected = Some("hall".into());
        let toggle = toggle_roof(&editor);
        run(&mut editor, toggle);
        assert!(editor.error.is_some());
        assert_eq!(editor.cutaway.as_deref(), previous);
    }
}

#[cfg(test)]
fn underpass_house() -> (Editor, Camera) {
    let editor = Editor::load(include_str!("../../scenes/underpass-house.jsonl")).unwrap();
    let camera = Camera {
        size: [916, 740],
        ..Camera::default()
    }
    .resolve()
    .unwrap();
    (editor, camera)
}

#[test]
fn drag_plane_is_the_explicit_support_not_the_visible_surface() {
    // Orthographic translations alone cannot distinguish two parallel
    // planes: the grab offset cancels a constant height error.
    let (mut editor, camera) = underpass_house();
    for (id, pixel, expected) in [
        ("low", [624., 420.], Some(0.)),
        ("high", [518., 320.], Some(7.)),
        // West has a resolved deck support but no authored level.
        ("west", [111., 346.], None),
    ] {
        editor.select(camera, pixel.into());
        assert_eq!(editor.selected.as_deref(), Some(id));
        let Grab::Site {
            ref original,
            offset,
            ..
        } = editor.drag.as_ref().unwrap().grab
        else {
            panic!("expected a site drag");
        };
        let point = drag_point(&editor.session.world, original, camera, pixel.into());
        if let Some(p) = point {
            assert_eq!(offset, original.center.as_vec2() - p.xz());
        }
        let plane_y = point.map(|p| p.y);
        assert_eq!(plane_y, expected, "{id}");
        editor.finish(false);
    }

    // Behind the house the centre ray reaches the jamb at x=12 before
    // the floor at 9.25 + 2.5 * cot(30°) / sqrt(2). A stationary press
    // never jumped; dragging off the jamb onto the floor used to jump
    // 0.254634 * cot(30°) = 0.441 m. Check the anchor itself.
    let oblique = Camera {
        target: [9.25, 6.25],
        target_y: 2.5,
        yaw: 315.,
        tilt: Some(30.),
        span: 16.,
        ..camera
    };
    let pixel = Vec2::new(458., 370.);
    editor.select(oblique, pixel);
    assert_eq!(editor.selected.as_deref(), Some("low"));
    let Grab::Site {
        ref original,
        offset,
        ..
    } = editor.drag.as_ref().unwrap().grab
    else {
        panic!("expected a site drag");
    };
    let plane_y = drag_point(&editor.session.world, original, oblique, pixel).map(|p| p.y);
    assert_eq!(plane_y, Some(0.));
    assert!(
        offset.abs_diff_eq(Vec2::new(-5.311862, 0.811862), 0.00005),
        "{offset}"
    );
    editor.preview(oblique, pixel);
    editor.finish(false);
    assert_eq!(editor.error, None);
    assert_eq!(
        editor.session.world.sites["low"].center.to_array(),
        [7., 4.]
    );
    assert!(editor.session.traffic().is_some());
}

#[cfg(test)]
fn grab_ground_rock() -> (Editor, Camera) {
    grab_rock_at(
        r#"{
        "spans":{"pass":{"center":[0,0],"size":[20,16],"height":5,
            "clear_height":4.5,"opening_width":12,
            "east_bank":{"length":16,"height":5,"link_z":0}}},
        "sites":{"low":{"center":[3,3],"size":[3,3],"prop":"boulder","level":"ground"}}
    }"#,
        [3., 3.],
    )
}

#[cfg(test)]
fn grab_rock_at(map: &str, target: [f32; 2]) -> (Editor, Camera) {
    let mut editor = Editor::map(map).unwrap();
    let camera = Camera {
        target,
        target_y: 0.5,
        yaw: 0.,
        tilt: Some(30.),
        span: 40.,
        size: [960, 600],
    };
    editor.select(camera, Vec2::new(480., 300.));
    assert_eq!(editor.selected.as_deref(), Some("low"));
    (editor, camera)
}

#[cfg(test)]
fn check_ground_rock(editor: &Editor, centre: [f64; 2], elevation: f32) {
    assert_eq!(editor.error, None);
    let at = editor.session.world.sites["low"].center;
    assert!(at.abs_diff_eq(centre.into(), 0.00005), "{at} vs {centre:?}");
    assert_eq!(
        super::site_elevation(&editor.session.world, "low", at),
        elevation
    );
}

#[test]
fn deck_and_unlevelled_sites_can_drag_across_a_visible_span() {
    // The same 9 px left, 21 px up stroke on the deck. Only high
    // names its level; west follows the visible surface.
    for (id, from, expected) in [
        ("high", [518., 320.], [1.589024, 2.625609]),
        ("west", [111., 346.], [-17.910976, -1.374391]),
    ] {
        let (mut editor, camera) = underpass_house();
        editor.select(camera, from.into());
        assert_eq!(editor.selected.as_deref(), Some(id));
        let to = Vec2::from(from) - Vec2::new(9., 21.);
        let (_, _, part, owner) = camera.terrain(&editor.session.world, to, None);
        assert_eq!((part, owner), (Some(Part::Span), "pass"));
        editor.preview(camera, to);
        editor.finish(false);
        assert_eq!(editor.error, None, "{id}");
        let at = editor.session.world.sites[id].center;
        assert!(at.abs_diff_eq(expected.into(), 0.00005), "{id}: {at}");
    }
}

#[test]
fn refused_ground_release_restores_the_underpass_trial() {
    let (mut editor, camera) = underpass_house();
    let fingerprint = |s: &Session| s.traffic().unwrap().fingerprint(&s.world);
    let before = fingerprint(&editor.session);
    editor.select(camera, Vec2::new(624., 420.));
    assert_eq!(editor.selected.as_deref(), Some("low"));
    editor.preview(camera, Vec2::new(621., 413.));
    assert_eq!(editor.error, None);
    assert!(editor.session.traffic().is_none());
    editor.preview(camera, Vec2::new(615., 399.));
    editor.finish(false);
    assert_eq!(editor.error.as_deref(), Some("Ground hidden by span pass"));
    assert_eq!(fingerprint(&editor.session), before);
}

#[test]
fn ground_drag_follows_the_bank_face_to_the_floor() {
    let (mut editor, camera) = grab_ground_rock();
    // At X=18 and Z=8 the south face projects to row
    // 300 + 24 * (5 sin 30° - (y - 0.5) cos 30°). The rim, middle
    // and base all drag to Z=8 + 0.5 cot 30°. The parcel cannot fit
    // against that edge: a refusal must not teleport it onto the bank.
    for (row, y) in [(266.46927, 5.), (318.4308, 2.5), (370.3923, 0.)] {
        let pixel = Vec2::new(840., row);
        let (_, _, part, owner) = camera.terrain(&editor.session.world, pixel, None);
        assert_eq!((part, owner), (Some(Part::Terrace), "ground"));
        let hit = camera.ground_drag(&editor.session.world, pixel);
        assert!(hit.abs_diff_eq(Vec3::new(18., y, 8.), 0.00005), "{hit}");
        editor.preview(camera, pixel);
        let Grab::Site { last, .. } = editor.drag.as_ref().unwrap().grab else {
            panic!("expected a site drag");
        };
        let last = last.unwrap();
        assert!(
            last.abs_diff_eq(Vec2::new(18., 8.866025), 0.00005),
            "{last}"
        );
        assert!(editor.error.is_some());
        assert_eq!(
            editor.session.world.sites["low"].center.to_array(),
            [3., 3.]
        );
    }
    // On the floor 120 pixels south of the press is 120 / (24 sin 30°) = 10 m.
    editor.preview(camera, Vec2::new(840., 420.));
    editor.finish(false);
    check_ground_rock(&editor, [18., 13.], 0.);
}

#[test]
fn ground_drag_refuses_hidden_floor_under_cap_and_behind_shoulder() {
    // At 24 px/m the first ray hits [3,5,4], the second [8,5,-6].
    // Ignoring the span puts the floor 5 cot 30° farther north;
    // the grab adds 0.5 cot 30° south. Only the cap can be lifted.
    for (pixel, floor, lifted) in [
        ([480., 218.46925], [3., 0., -4.660254], false),
        ([600., 98.46925], [8., 0., -14.660254], false),
        ([600., 98.46925], [8., 0., -14.660254], true),
        ([480., 218.46925], [3., 0., -4.660254], true),
    ] {
        let (mut editor, camera) = grab_ground_rock();
        editor.cutaway = lifted.then(|| "pass".into());
        let hit = camera.ground_drag(&editor.session.world, pixel.into());
        assert!(hit.abs_diff_eq(floor.into(), 0.00005), "{hit}");
        editor.preview(camera, pixel.into());
        editor.finish(false);
        if lifted && pixel[0] == 480. {
            check_ground_rock(&editor, [3., -3.794229], 0.);
        } else {
            assert_eq!(editor.error.as_deref(), Some("Ground hidden by span pass"));
            assert_eq!(
                editor.session.world.sites["low"].center.to_array(),
                [3., 3.]
            );
        }
    }
}

#[test]
fn ground_drag_refuses_the_floor_behind_span_stairs() {
    let (mut editor, camera) = grab_rock_at(
        r#"{
        "spans":{"pass":{"center":[0,0],"size":[20,6],"height":8,
            "clear_height":7.5,"opening_width":12,"stair_x":8}},
        "sites":{"low":{"center":[-3,8],"size":[3,3],"prop":"boulder","level":"ground"}}
    }"#,
        [-3., 8.],
    );
    // The ray hits the top tread at [8,8,3.25]. Following it through
    // the shoulder to the floor would move low beyond the far wall.
    let pixel = Vec2::new(744., 87.115);
    let (_, _, part, owner) = camera.terrain(&editor.session.world, pixel, None);
    assert_eq!((part, owner), (Some(Part::Stairs), "pass"));
    editor.preview(camera, pixel);
    editor.finish(false);
    assert_eq!(editor.error.as_deref(), Some("Ground hidden by span pass"));
    assert_eq!(
        editor.session.world.sites["low"].center.to_array(),
        [-3., 8.]
    );
}

#[test]
fn hidden_floor_keeps_the_last_good_preview_until_release() {
    let (mut editor, camera) = grab_ground_rock();
    editor.preview(camera, Vec2::new(480., 276.866));
    check_ground_rock(&editor, [3., 1.072167], 0.);
    let good = editor.session.world.sites["low"].center;
    editor.preview(camera, Vec2::new(480., 276.858));
    assert_eq!(editor.error.as_deref(), Some("Ground hidden by span pass"));
    assert_eq!(editor.session.world.sites["low"].center, good);
    editor.finish(false);
    assert_eq!(editor.error.as_deref(), Some("Ground hidden by span pass"));
    assert_eq!(
        editor.session.world.sites["low"].center.to_array(),
        [3., 3.]
    );
}

#[test]
fn ground_drag_rechecks_visibility_within_a_millimetre_of_the_lip() {
    let (mut editor, camera) = grab_ground_rock();
    // The lower edge [3,4.5,8] projects to row 300 + 24(2.5 - 4 cos 30°).
    // Straddle it by 0.008 px (0.67 mm on the floor). Returning to the
    // same valid position must not leave the refusal latched.
    let clear = Vec2::new(480., 276.866);
    let at = [3., 1.072167];
    editor.preview(camera, clear);
    check_ground_rock(&editor, at, 0.);
    editor.preview(camera, Vec2::new(480., 276.858));
    assert_eq!(editor.error.as_deref(), Some("Ground hidden by span pass"));
    editor.preview(camera, clear);
    editor.finish(false);
    check_ground_rock(&editor, at, 0.);
}

#[test]
fn ground_drag_uses_the_nearer_of_two_bank_tops() {
    // The lower bank sorts first. Both cover X=18. From [18,8,8]
    // the same ray reaches Y=3.5 at Z=8 - 4.5 cot 30° = 0.206.
    let (mut editor, camera) = grab_rock_at(
        r#"{
        "spans":{
            "a":{"center":[0,0],"size":[20,6],"height":3.5,"clear_height":3.25,
                "opening_width":12,"east_bank":{"length":16,"height":3.5}},
            "b":{"center":[36,10],"size":[20,10],"height":8,"clear_height":7,
                "opening_width":12,"west_bank":{"length":16,"height":8}}},
        "sites":{"low":{"center":[4,-12],"size":[3,3],"prop":"boulder","level":"ground"}}
    }"#,
        [4., -12.],
    );
    // 14 m right; 24 * (20 sin 30° - 7.5 cos 30°) pixels down.
    let pixel = Vec2::new(816., 384.11542);
    let hit = camera.ground_drag(&editor.session.world, pixel);
    assert!(hit.abs_diff_eq(Vec3::new(18., 8., 8.), 0.00005), "{hit}");
    editor.preview(camera, pixel);
    editor.finish(false);
    check_ground_rock(&editor, [18., 8.866025], 8.);
}

#[test]
fn ground_drag_on_the_bank_top_uses_the_pixel_aim_at_unit_depth() {
    let (editor, camera) = grab_ground_rock();
    let camera = Camera {
        target: [18., 0.],
        target_y: 5.,
        ..camera
    };
    // Centre and one metre east both hit the bank at t=1. Only
    // the second distinguishes the pixel aim from the camera target.
    for (column, x) in [(480., 18.), (504., 19.)] {
        let hit = camera.ground_drag(&editor.session.world, Vec2::new(column, 300.));
        assert_eq!(hit, Vec3::new(x, 5., 0.));
    }
}

#[test]
fn ground_drag_can_drop_on_a_raised_bank() {
    let (mut editor, camera) = grab_ground_rock();
    // At 24 px/m the bank point [18,5,0] is 360 px right and
    // 24 * (3 sin 30° + 4.5 cos 30°) px up. The press ray hits the
    // floor 0.5 cot 30° north of centre, so retain +0.866025 m in Z
    // (0.866028 with the viewer's f32 projection).
    editor.preview(camera, Vec2::new(840., 170.46925));
    editor.finish(false);
    check_ground_rock(&editor, [18., 0.866028], 5.);
}

#[test]
fn ground_drag_crosses_the_bank_and_returns_in_one_stroke() {
    let (mut editor, camera) = grab_ground_rock();
    // On the floor 24 px right = 1 m east; 12 px down = 1 m south.
    // On the bank, 12 px below the previous test's point adds 1 m
    // to the same Z offset. No new grab between these three stops.
    for (pixel, centre, elevation) in [
        ([504., 288.], [4., 2.], 0.),
        ([840., 182.46925], [18., 1.866028], 5.),
        ([480., 312.], [3., 4.], 0.),
    ] {
        editor.preview(camera, pixel.into());
        check_ground_rock(&editor, centre, elevation);
    }
    editor.finish(false);
}

#[test]
fn unlevelled_drag_tracks_relief_from_crest_to_pass() {
    let mut editor = Editor::map(
        r#"{
        "relief":{"seed":73,"peak":14,"half_pass":10},
        "sites":{"rock":{"center":[22,0],"size":[3,3],"prop":"boulder"}}
    }"#,
    )
    .unwrap();
    // Aim at the seed-73 vertex. At 30 px/m, 420 px west reaches x=8
    // on the flat pass. At 45 degrees the fall shifts z by -12.387 m.
    let camera = Camera {
        target: [22., 0.],
        target_y: 12.386_970_5,
        yaw: 0.,
        tilt: Some(45.),
        span: 32.,
        size: [960, 600],
    };
    editor.select(camera, Vec2::new(480., 300.));
    assert_eq!(editor.selected.as_deref(), Some("rock"));
    editor.preview(camera, Vec2::new(60., 300.));
    editor.finish(false);
    assert_eq!(editor.error, None);
    let at = editor.session.world.sites["rock"].center;
    assert!(at.abs_diff_eq([8., -12.38697052].into(), 0.00005), "{at}");
}

#[test]
fn shared_cutaway_lifts_the_tower_but_refuses_curtains_and_the_gate() {
    use super::controls::{Control, run};
    let mut editor = Editor::terrace();
    run(
        &mut editor,
        Control::Cutaway {
            id: Some("bakery".into()),
        },
    );
    for id in ["watch-a1", "watch-gate"] {
        run(
            &mut editor,
            Control::Cutaway {
                id: Some(id.into()),
            },
        );
        assert!(editor.error.is_some(), "{id}");
        assert_eq!(editor.cutaway.as_deref(), Some("bakery"));
    }
    // The slate lookout roof is liftable by design.
    run(
        &mut editor,
        Control::Cutaway {
            id: Some("watch".into()),
        },
    );
    assert_eq!(
        (editor.error.as_deref(), editor.cutaway.as_deref()),
        (None, Some("watch"))
    );
}

#[test]
fn focus_looks_at_the_site_and_refuses_an_unknown_one() {
    use super::controls::{Control, Look, Stage, apply};
    let mut editor = Editor::terrace();
    let centre = editor.session.world.sites["bakery"].center.as_vec2();
    let look = apply(
        &mut editor,
        Control::Focus {
            id: "bakery".into(),
        },
    );
    assert_eq!(
        look,
        Ok(Some(Look {
            target: centre.to_array(),
            elevation: editor.elevation("bakery"),
        }))
    );
    assert!(
        apply(
            &mut editor,
            Control::Focus {
                id: "nowhere".into()
            }
        )
        .is_err()
    );
}
