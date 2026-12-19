use crate::{Camera, Command, Motion, Reply, Session, Side, Site, World};
use glam::Vec2;

struct Drag {
    id: String,
    offset: Vec2,
    original: Site,
    motion: Option<Motion>,
    last: Vec2,
}

/// A move is reversible until release, including a suspended travel trial.
pub(super) struct Editor {
    pub title: &'static str,
    pub session: Session,
    pub selected: Option<String>,
    pub cutaway: Option<String>,
    pub error: Option<String>,
    pub dirty: bool,
    drag: Option<Drag>,
    initial: World,
    initial_motion: Option<Motion>,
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
        for (i, line) in source.lines().enumerate() {
            let cmd =
                serde_json::from_str(line).map_err(|e| format!("scene line {}: {e}", i + 1))?;
            // Replay edits and movement. Inspecting an agent trace should
            // never run its captures or create a second graphics device.
            if matches!(
                cmd,
                Command::Inspect {}
                    | Command::Surface { .. }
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
            session
                .execute(cmd)
                .map_err(|e| format!("scene line {}: {e}", i + 1))?;
        }
        Ok(Self::new("Replay", session))
    }

    fn new(title: &'static str, session: Session) -> Self {
        Self {
            title,
            initial: session.world.clone(),
            initial_motion: session.motion.clone(),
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
        self.session.motion.clone_from(&self.initial_motion);
        self.cutaway = None;
        self.drag = None;
        self.dirty = true;
        self.error = None;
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
            Ok(Reply::Pick { site, ground, .. }) => {
                self.selected = site;
                self.drag = self.selection().map(|(id, site)| Drag {
                    id: id.to_owned(),
                    original: site.clone(),
                    motion: self.session.motion.clone(),
                    offset: site.center.as_vec2() - Vec2::from(ground),
                    last: site.center.as_vec2(),
                });
            }
            Err(err) => self.error = Some(err),
            _ => unreachable!("pick returns a pick reply"),
        }
    }

    pub fn apply(&mut self, id: String, site: Site) {
        let command = Command::Site { id, site };
        self.error = self.session.execute(command).err();
        self.dirty |= self.error.is_none();
    }

    pub fn preview(&mut self, ground: Vec2) {
        let Some(drag) = &mut self.drag else { return };
        let candidate = ground + drag.offset;
        if candidate.distance(drag.last) < 0.001 {
            return;
        }
        drag.last = candidate;
        let mut site = drag.original.clone();
        site.center = candidate.as_dvec2();
        let id = drag.id.clone();
        self.apply(id, site);
    }

    pub fn finish(&mut self, cancel: bool) {
        if let Some(drag) = self.drag.take()
            && (cancel || self.error.is_some())
        {
            let reason = self.error.take();
            self.apply(drag.id, drag.original);
            if self.error.is_none() {
                self.session.motion = drag.motion;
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
