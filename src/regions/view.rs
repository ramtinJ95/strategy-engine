//! Non-blocking view of a package on the viewer's own graphics device.
use super::{Action, Cache, Key, Renderer, SIDE, Scene, physical::Bypass, start, worker::Delivery};
use crate::{Camera, ClosureAction, Road, RoadClosure, Trial, render::Frame, traffic::Traffic};
use glam::{DVec2, DVec3, Vec3Swizzles};
use serde::Serialize;
use std::sync::mpsc::{Receiver, TryRecvError};

pub(crate) enum RoadEdit {
    BuildBypass,
    Pass(ClosureAction),
}

#[derive(Default, Serialize)]
pub(crate) struct Roads {
    pub bypass: Option<Road>,
    pub closed_road: Option<String>,
    pub last_closure: Option<RoadClosure>,
    pub closure_tick: Option<u64>,
}

#[derive(Serialize)]
pub(crate) struct Status {
    pub side: i32,
    pub cells: i32,
    pub revision: i64,
    pub requested: [f32; 2],
    pub pins: Vec<Key>,
    pub resident: Vec<Key>,
    pub missing: Vec<Key>,
    pub pending: Option<Key>,
    pub published: u64,
    pub discarded: u64,
    pub evicted: u64,
    pub gpu_bytes: u64,
    pub peak_resident: usize,
    pub peak_gpu_bytes: u64,
    pub uncovered_frames: u64,
    pub covered: bool,
    pub ready: bool,
}

// The viewer never writes the package. Its save revision stays fixed while
// the storage owner compiles the loaded and empty legs alongside camera jobs.
pub(crate) struct Live {
    pub cache: Cache,
    pending: Option<Receiver<Delivery>>,
    profiles: Option<Result<Bypass, String>>,
    publish_road: bool,
    pub roads: Roads,
    pub error: Option<String>,
}

impl Live {
    pub fn new(mut cache: Cache) -> Self {
        cache.navigation_enabled = cache.worker.navigation.is_some();
        Self {
            cache,
            pending: None,
            profiles: None,
            publish_road: false,
            roads: Roads::default(),
            error: None,
        }
    }

    pub fn entrances(&self) -> Vec<String> {
        self.cache
            .worker
            .navigation
            .iter()
            .flat_map(|nav| nav.paths())
            .filter(|(_, _, _, road)| road.is_some())
            .map(|(id, ..)| id.to_owned())
            .collect()
    }

    pub fn preparing(&self) -> bool {
        self.pending.is_some()
    }

    pub fn execute(&mut self, action: Action) -> Result<(), String> {
        if self.preparing() {
            return Err("preparing delivery".into());
        }
        match action {
            Action::Supply { plan } => {
                self.pending = Some(self.cache.worker.dispatch(
                    self.cache.revision,
                    plan,
                    self.roads.closed_road.is_some(),
                )?);
            }
            Action::ClearMotion {} => {
                self.cache.execute(action, None)?;
                self.profiles = None;
                self.roads.last_closure = None;
                self.roads.closure_tick = None;
            }
            Action::Step { .. } | Action::Restock { .. } | Action::Reorder { .. } => {
                self.cache.execute(action, None)?;
            }
            _ => return Err("unsupported viewer action".into()),
        }
        Ok(())
    }

    pub fn edit(&mut self, edit: RoadEdit) -> Result<(), String> {
        if self.preparing() {
            return Err("preparing delivery".into());
        }
        let profiles = || {
            self.profiles
                .as_ref()
                .ok_or("start a delivery first")?
                .as_ref()
                .map_err(Clone::clone)
        };
        match edit {
            RoadEdit::BuildBypass => {
                if self.roads.bypass.is_some() {
                    return Err("bypass already built".into());
                }
                self.roads.bypass = Some(profiles()?.road.clone());
                self.publish_road = true;
                self.roads.last_closure = None;
                self.roads.closure_tick = None;
            }
            RoadEdit::Pass(action) => {
                let nav = self.cache.worker.navigation()?;
                if self.profiles.is_none() && self.roads.bypass.is_none() {
                    return Err("start a delivery first".into());
                }
                self.roads.last_closure = Some(RoadClosure::apply(
                    self.cache.prepared.as_mut().map(|p| &mut p.trial),
                    &mut self.roads.closed_road,
                    nav.roads().any(|(id, _)| id == "pass"),
                    "pass".into(),
                    action,
                    |traffic, closed, reply| {
                        traffic.migrate(closed, reply, |leg, avoid| {
                            if avoid.is_some() {
                                return Err("per-crew road avoidance is unavailable".into());
                            }
                            if closed.is_some() && self.roads.bypass.is_none() {
                                return Err("no other road; build a bypass first".into());
                            }
                            profiles()?.resolve(leg, closed.is_some())
                        });
                    },
                )?);
                self.roads.closure_tick = self.cache.delivery().map(|t| t.tick);
            }
        }
        Ok(())
    }

    // Road ribbons, like the original pass, outlive the camera window.
    pub fn upload_road(
        &mut self,
        renderer: &Renderer,
        bytes: Option<&mut u64>,
    ) -> Result<bool, String> {
        if !self.publish_road {
            return Ok(false);
        }
        let road = self.roads.bypass.as_ref().expect("pending road");
        let mut pages = renderer.region_base(&[road.to_vec()], &[], None)?;
        if let Some(bytes) = bytes {
            *bytes += pages.iter().map(super::Page::bytes).sum::<u64>();
        }
        let ribbon = pages.pop().expect("base includes ribbons");
        self.cache.window.upload = crate::render::StaticUpload {
            ribbon_bytes: ribbon.bytes(),
            ..Default::default()
        };
        // The fixed pages start with the datum, then the pass and paths.
        // Match the resident road ID order at coplanar joins: bypass, pass.
        self.cache.window.fixed.insert(1, ribbon);
        self.publish_road = false;
        Ok(true)
    }

    pub fn poll(&mut self) {
        let Some(rx) = &self.pending else { return };
        let result = match rx.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(e) => Err(e.to_string()),
        };
        self.finish(result);
    }

    // Only the explicit settle barrier waits; normal paints use poll.
    pub fn stage(&mut self, deadline: std::time::Instant) -> Result<(), String> {
        if let Some(rx) = &self.pending {
            let result = rx
                .recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()))
                .map_err(|e| format!("waiting for delivery: {e}"))?;
            self.finish(result);
        }
        self.cache.worker.stage(Some(deadline))
    }

    fn finish(&mut self, result: Delivery) {
        self.pending = None;
        match result {
            Ok(dispatch) => {
                self.cache.prepared = Some(dispatch.prepared);
                self.profiles = Some(dispatch.bypass);
            }
            Err(error) => self.error = Some(error),
        }
    }
}

impl crate::motion::Footing for super::Lattice {
    fn seat(&self, _: &crate::Motion, _: usize, p: &mut DVec3, _: f64) {
        // Navigation v1 is ground-only. Both feet fit in the actor page's
        // halo, even when the planted foot is across a region boundary.
        p.y = self.height(p.xz());
    }
}

impl Cache {
    pub(crate) fn trial(&self) -> Option<&Trial> {
        self.prepared.as_ref().map(|p| &p.trial)
    }

    pub(crate) fn delivery(&self) -> Option<&Traffic> {
        match self.trial()? {
            Trial::Traffic(t) => Some(t),
            Trial::Solo(_) => None,
        }
    }

    pub(crate) fn prepare_frame(&self, frame: &mut Frame, camera: Camera) {
        frame.prepare(crate::Environment::default().sample(false));
        if let Some(t) = self.delivery() {
            // Coverage guarantees all on-camera pages. A distant pin can
            // still be in flight; never wait for it to present this view.
            t.poses_on(
                |p| {
                    self.window
                        .residents
                        .get(&super::owner(self.side, p.xz()))
                        .map(|r| &r.chunk.grid)
                },
                frame,
                camera,
                self.window.bounds[0],
            );
        }
    }

    pub(crate) fn side(&self) -> i32 {
        self.side
    }

    pub(crate) fn take_overview(&mut self) -> Option<(usize, Vec<u8>)> {
        self.overview
            .take()
            .map(|pixels| (self.side as usize / super::large::STEP, pixels))
    }

    pub(crate) fn scene(&self) -> &impl Scene {
        &self.window
    }

    pub(crate) fn fixed_geometry_bytes(&self) -> u64 {
        self.window.fixed.iter().map(super::Page::bytes).sum()
    }

    /// The request includes a prefetch margin. Crossing a cell edge need
    /// not hold the image while the far strip loads, provided no missing
    /// parcel can contribute geometry or cast a shadow in this view.
    pub(crate) fn follow(
        &mut self,
        renderer: &Renderer,
        mut camera: Camera,
        previous: Option<&Status>,
        region_bytes: Option<&mut u64>,
    ) -> Result<(Status, Option<Camera>), String> {
        let at = DVec2::from(camera.target.map(f64::from));
        let radius = f64::from(camera.region_radius(self.window.bounds));
        // A below-datum receiver can extend the shadow footprint. Trim
        // speculative prefetch, never coverage or the two-ring limit.
        let limit = f64::from(super::PREFETCH_LIMIT);
        let prefetch = (radius + 8.).min(limit);
        if radius > limit {
            return Err("view exceeds the region prefetch margin".into());
        }
        let mut pins = self.pin_keys(self.delivery().map_or_else(Vec::new, Traffic::actor_pins))?;
        if let Some(board) = self.delivery().and_then(|t| t.supply.as_ref()) {
            // A working station can have no carrier nearby. Pin the building
            // owner, not its door, until the batch releases its output.
            let nav = self.worker.navigation()?;
            for job in board.production.iter().filter(|job| job.due.is_some()) {
                pins.insert(nav.paths[&job.process.site].owner);
            }
        }
        self.focus(at, pins, prefetch)?;
        self.pump(Some(renderer), region_bytes)?;
        let missing: Vec<_> = self.missing().collect();
        let covered = missing.iter().all(|&key| {
            let min = start(self.side, key);
            let max = min + DVec2::splat(f64::from(SIDE));
            (at - at.clamp(min, max)).abs().max_element() > radius
        });
        let shown = if covered {
            camera.target_y = self.grid(at)?.1.height(at) as f32;
            Some(camera)
        } else {
            None
        };
        let gpu_bytes: u64 = self.window.pages().map(super::Page::bytes).sum();
        Ok((
            Status {
                side: self.side,
                cells: self.side / SIDE,
                revision: self.revision,
                requested: camera.target,
                pins: self.pins.clone(),
                resident: self.window.residents.keys().copied().collect(),
                missing,
                pending: self.worker.pending.map(|(key, _)| key),
                published: self.published,
                discarded: self.discarded,
                evicted: self.evicted,
                gpu_bytes,
                peak_resident: self
                    .window
                    .residents
                    .len()
                    .max(previous.map_or(0, |p| p.peak_resident)),
                peak_gpu_bytes: gpu_bytes.max(previous.map_or(0, |p| p.peak_gpu_bytes)),
                uncovered_frames: previous.map_or(0, |p| p.uncovered_frames) + u64::from(!covered),
                covered,
                ready: self.settled(),
            },
            shown,
        ))
    }
}
