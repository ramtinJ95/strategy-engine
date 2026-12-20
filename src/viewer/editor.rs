use crate::{Camera, Command, Part, Recipe, Reply, Session, Side, Site, Trial, World};
use glam::{Vec2, Vec3};

struct Drag {
    grab: Grab,
    applied: bool,
    trial: Option<Trial>,
}

enum Grab {
    Site {
        id: String,
        plane_y: Option<f32>,
        offset: Vec2,
        original: Site,
        last: Vec2,
    },
    Stairs {
        start: Vec2,
        metres_per_pixel: Vec2,
        original: f64,
        last: f64,
    },
}

// Only authored levels constrain dragging. They require a dry span map:
// the deck has a single top, but ground can rise onto any of its banks.
fn drag_plane(world: &World, site: &Site, camera: Camera, pixel: Vec2) -> Option<f32> {
    let level = site.level.as_deref()?;
    if level != crate::terrain::GROUND {
        return Some(world.spans[level].top() as f32);
    }
    // A downward ray meets the highest matching top first. Ask the same
    // support query as site placement; never take a side face or a cap.
    // Beyond a support continue its plane and let Command::Site validate.
    let mut height = 0.;
    for bank in world.spans.banks() {
        let y = bank.max.y;
        if y > height {
            let at = camera.plane(pixel, y as f32).as_dvec2();
            if world
                .surface_at(at, Some(level))
                .is_ok_and(|s| s.elevation == y)
            {
                height = y;
            }
        }
    }
    Some(height as f32)
}

/// A move is reversible until release, including a suspended travel trial.
pub(super) struct Editor {
    pub title: &'static str,
    pub session: Session,
    pub selected: Option<String>,
    pub cutaway: Option<String>,
    pub error: Option<String>,
    pub dirty: bool,
    pub recipe: Option<Recipe>,
    initial_recipe: Option<Recipe>,
    drag: Option<Drag>,
    initial: World,
    initial_trial: Option<Trial>,
}

impl Editor {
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
        let mut session = Session::default();
        let mut recipe = None;
        for (i, line) in source.lines().enumerate() {
            let cmd =
                serde_json::from_str(line).map_err(|e| format!("scene line {}: {e}", i + 1))?;
            // Replay edits and movement. Inspecting an agent trace should
            // never run its captures or create a second graphics device.
            if matches!(
                cmd,
                Command::Inspect {}
                    | Command::Route { .. }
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
                    | Command::Preview {}
                    | Command::Sweep { .. }
                    | Command::Shelter { .. }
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
            title,
            initial: session.world.clone(),
            initial_trial: session.trial.clone(),
            initial_recipe: None,
            recipe: None,
            session,
            selected: None,
            cutaway: None,
            error: None,
            dirty: true,
            drag: None,
        }
    }

    pub fn reset(&mut self) {
        self.session.world.clone_from(&self.initial);
        self.session.trial.clone_from(&self.initial_trial);
        self.recipe = self.initial_recipe;
        if self.recipe.is_some() {
            self.select_settlement();
        }
        self.cutaway = None;
        self.drag = None;
        self.dirty = true;
        self.error = None;
    }

    fn select_settlement(&mut self) {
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

    pub fn toggle_roof(&mut self) {
        self.cutaway = self
            .selection()
            .filter(|(id, site)| site.door.is_some() && self.cutaway.as_deref() != Some(id))
            .map(|(id, _)| id.to_owned());
    }

    pub fn select(&mut self, camera: Camera, pixel: Vec2) {
        self.error = None;
        let reply = self.session.execute(Command::Pick {
            camera,
            pixel: pixel.into(),
            cutaway: self.cutaway.clone(),
        });
        match reply {
            Ok(Reply::Pick {
                site,
                ground,
                terrain,
                level,
                ..
            }) => {
                let terrace_step = terrain == Some(Part::Stairs)
                    && level.is_none_or(|id| id == crate::terrain::GROUND);
                self.selected = site;
                let grab = if let Some((id, site)) = self.selection() {
                    let plane_y = drag_plane(&self.session.world, site, camera, pixel);
                    let anchor =
                        plane_y.map_or_else(|| Vec2::from(ground), |y| camera.plane(pixel, y));
                    Grab::Site {
                        id: id.to_owned(),
                        original: site.clone(),
                        plane_y,
                        offset: site.center.as_vec2() - anchor,
                        last: site.center.as_vec2(),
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
                });
            }
            Err(err) => self.error = Some(err),
            _ => unreachable!("pick returns a pick reply"),
        }
    }

    pub fn apply(&mut self, id: String, site: Site) {
        self.edit(Command::Site { id, site });
    }

    pub fn edit(&mut self, command: Command) {
        let geometry_edit = !matches!(command, Command::SetTime { .. });
        self.error = self.session.execute(command).err();
        self.dirty |= geometry_edit && self.error.is_none();
    }

    pub fn preview(&mut self, camera: Camera, pixel: Vec2) {
        let Some(drag) = &mut self.drag else { return };
        let command = match &mut drag.grab {
            Grab::Site {
                id,
                plane_y,
                offset,
                original,
                last,
            } => {
                let height = drag_plane(&self.session.world, original, camera, pixel);
                let point = match height {
                    Some(y) => camera.plane(pixel, y),
                    None => {
                        let (p, _, _, _) =
                            camera.terrain(&self.session.world, pixel, self.cutaway.as_deref());
                        Vec2::new(p.x, p.z)
                    }
                };
                let candidate = point + *offset;
                if *plane_y == height && candidate.distance(*last) < 0.001 {
                    return;
                }
                *plane_y = height;
                *last = candidate;
                let mut site = original.clone();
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
        self.error = self.session.execute(command).err();
        if self.error.is_some() {
            self.session.trial = live;
            return;
        }
        if !drag.applied {
            drag.trial = live;
            drag.applied = true;
        }
        self.dirty = true;
    }

    pub fn finish(&mut self, cancel: bool) {
        if let Some(drag) = self.drag.take()
            && (cancel || self.error.is_some())
        {
            if !drag.applied {
                if cancel {
                    self.error = None;
                }
                return;
            }
            let reason = self.error.take();
            self.edit(match drag.grab {
                Grab::Site { id, original, .. } => Command::Site { id, site: original },
                Grab::Stairs { original, .. } => Command::MoveStairs { x: original },
            });
            if self.error.is_none() {
                self.session.trial = drag.trial;
                if !cancel {
                    self.error = reason;
                }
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
        if site.door.is_none() && site.size.x == site.size.y {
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
fn drag_plane_is_the_explicit_support_not_the_visible_surface() {
    // Orthographic translations alone cannot distinguish two parallel
    // planes: the grab offset cancels a constant height error.
    let mut editor = Editor::load(include_str!("../../scenes/underpass-house.jsonl")).unwrap();
    let camera = Camera {
        size: [916, 740],
        ..Camera::default()
    }
    .resolve()
    .unwrap();
    for (id, pixel, expected) in [
        ("low", [624., 420.], Some(0.)),
        ("high", [518., 320.], Some(7.)),
        // West has a resolved deck support but no authored level.
        ("west", [111., 346.], None),
    ] {
        editor.select(camera, pixel.into());
        assert_eq!(editor.selected.as_deref(), Some(id));
        let Grab::Site { plane_y, .. } = editor.drag.as_ref().unwrap().grab else {
            panic!("expected a site drag");
        };
        assert_eq!(plane_y, expected, "{id}");
        editor.finish(false);
    }

    // Behind the house the centre ray reaches the jamb at x=12 before
    // the floor at 9.25 + 2.5 * cot(30°) / sqrt(2). A stationary press
    // must not move the house by that difference or clear its trial.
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
    editor.preview(oblique, pixel);
    editor.finish(false);
    assert_eq!(editor.error, None);
    assert_eq!(
        editor.session.world.sites["low"].center.to_array(),
        [7., 4.]
    );
    assert!(editor.session.traffic().is_some());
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
