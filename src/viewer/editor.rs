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
    initial_closed_road: Option<String>,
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
        #[derive(serde::Deserialize)]
        #[serde(tag = "op", rename_all = "snake_case")]
        enum SkippedQuery {
            CandidateRoute(serde::de::IgnoredAny),
            CandidateImpact(serde::de::IgnoredAny),
        }
        let mut session = Session::default();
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
            initial_closed_road: session.closed_road.clone(),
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
        self.session
            .closed_road
            .clone_from(&self.initial_closed_road);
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
                    Grab::Site {
                        id: id.to_owned(),
                        original: site.clone(),
                        offset: site.center.as_vec2() - Vec2::from(ground),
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
                offset,
                original,
                last,
            } => {
                let (point, _, _, _) =
                    camera.terrain(&self.session.world, pixel, self.cutaway.as_deref());
                let candidate = Vec2::new(point.x, point.z) + *offset;
                if candidate.distance(*last) < 0.001 {
                    return;
                }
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
