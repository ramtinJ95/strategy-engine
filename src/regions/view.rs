//! Non-blocking view of a package on the viewer's own graphics device.
use super::{
    Action, Cache, Carried, Crossing, Key, Reply, SIDE, SiteEdit, SitePreview, WallEdit,
    WallPreview, numbered, protocol::LiveKind, worker::LiveResult,
};
use crate::{
    Camera, Road, RoadClosure, Site, Trial, World,
    render::{Frame, Page, Renderer, Scene},
    traffic::Traffic,
    wall::line_of,
};
use glam::{DVec2, DVec3, Vec3Swizzles};
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::mpsc::{Receiver, TryRecvError},
};

#[derive(Serialize)]
pub(crate) struct SiteLocation {
    pub id: String,
    pub center: [f64; 2],
    /// Why the site's wheel stands still, if it does.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dry: Option<String>,
}

#[derive(Serialize)]
pub(crate) struct Placement {
    pub id: String,
    pub center: [f64; 2],
    pub role: crate::Role,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dry: Option<String>,
}

/// The active gesture, independent of how far the route worker has got.
#[derive(Serialize)]
#[serde(tag = "tool", rename_all = "snake_case")]
pub(crate) enum SiteTool {
    Place {
        id: String,
        role: crate::Role,
        /// Line up with the street it comes near, until the player turns it.
        square: bool,
        repeat: bool,
    },
    Move {
        id: String,
        offset: DVec2,
        /// Stand to the next street as to its own, until the player turns it.
        square: bool,
    },
    /// The placed points of a wall line: an end, then its tower.
    Wall {
        points: Vec<[i32; 2]>,
        kit: String,
        /// Fit a gate wherever a road crosses the line squarely.
        gates: bool,
        repeat: bool,
    },
    /// Fit a gate into a standing wall.
    Gate { repeat: bool },
}

/// The wall or gate under the cursor. The pieces are laid here at once by
/// the same rule as the worker's; only the worker says whether they fit.
#[derive(Serialize)]
pub(crate) struct WallAim {
    #[serde(flatten)]
    pub preview: WallPreview,
    #[serde(skip)]
    pub pieces: Vec<(String, Site)>,
}

#[derive(Serialize)]
pub(crate) struct RoadAim {
    pub points: Vec<[f64; 2]>,
    pub deck: Crossing,
    pub crossing: Option<Carried>,
    pub refusal: Option<String>,
}

#[derive(Serialize)]
pub(crate) struct WidthAim {
    pub id: String,
    pub width: f64,
    pub refusal: Option<String>,
}

#[derive(Serialize)]
pub(crate) struct SendAim {
    pub way: crate::traffic::walk::Outlook,
    pub found: bool,
    #[serde(skip)]
    from: Option<DVec3>,
}

#[derive(Serialize)]
pub(crate) struct PutAim {
    pub landing: crate::traffic::walk::Landing,
    pub found: bool,
}

#[derive(Serialize)]
pub(crate) struct GroupAim {
    pub look: crate::traffic::group::GroupOutlook,
    pub found: bool,
    #[serde(skip)]
    from: Vec<Option<DVec3>>,
}

const MOVED_ON: f64 = 1.;

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum LinkChange {
    Width {
        id: String,
        width: f64,
    },
    Pinned {
        id: String,
        pinned: bool,
    },
    Connected {
        id: String,
        connected: bool,
        reaches: usize,
    },
}

#[derive(Serialize)]
pub(crate) struct WallChange {
    pub added: Vec<String>,
    pub removed: Vec<String>,
}

#[derive(Default, Serialize)]
pub(crate) struct Roads {
    pub preview: Option<Box<super::SitePreview>>,
    pub lines: BTreeMap<String, Road>,
    pub draft: Option<Vec<[f64; 2]>>,
    pub width: f64,
    pub width_preview: Option<WidthAim>,
    pub send_preview: Option<SendAim>,
    pub put_preview: Option<PutAim>,
    pub group_preview: Option<GroupAim>,
    pub pinned: BTreeSet<String>,
    pub reaches: BTreeMap<String, usize>,
    pub last_link: Option<LinkChange>,
    pub crossing: Crossing,
    pub closed_road: Option<String>,
    pub selected: Option<String>,
    pub hovered: Option<String>,
    pub gates: BTreeMap<String, bool>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub breached: BTreeMap<String, DVec2>,
    pub tool: Option<SiteTool>,
    /// Preview geometry is synchronous; access is unknown until checked.
    pub checking: bool,
    pub confirming: bool,
    pub vacancy: Option<SiteLocation>,
    pub last_place: Option<Placement>,
    pub last_move: Option<SiteLocation>,
    pub last_refit: Option<super::RefittedSite>,
    pub last_edit: Option<RoadClosure>,
    pub added: bool,
    pub road_preview: Option<RoadAim>,
    pub last_wall: Option<WallChange>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_break: Option<super::Broken>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_repair: Option<super::Repaired>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_order: Option<crate::traffic::build::Taken>,
    pub as_work: bool,
    pub wall_preview: Option<WallAim>,
    pub undo_depth: usize,
    pub undone: Option<String>,
    pub undone_edit: Option<&'static str>,
}

#[derive(Serialize)]
pub(crate) struct Status {
    /// The cache these counts belong to. A new land's cache counts from
    /// zero. Process-unique, so not part of a frame.
    #[serde(skip)]
    pub cache: u64,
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

/// How far short of a wall a road may stop and still be offered a gate.
const ROAD_REACH: f64 = 12.;
/// How far before and behind a gate a road point keeps to its middle.
const GATE_APPROACH: f64 = 6.;

// The viewer never writes the package. Its save revision stays fixed while
// the storage owner compiles the loaded and empty legs alongside camera jobs.
pub(crate) struct Live {
    pub cache: Cache,
    pending: Option<Receiver<LiveResult>>,
    last_point_accepted: bool,
    finish_after_point: bool,
    queued_points: std::collections::VecDeque<[f64; 2]>,
    after_check: Option<Action>,
    /// What the player ordered while a rule heard the news of a tick. It
    /// comes after what the rule orders.
    after_hearing: std::collections::VecDeque<Action>,
    pub(super) publish_road: bool,
    displayed_layout: u64,
    pub state_gen: u64,
    pub roads: Roads,
    pub entrances_changed: bool,
    /// Sites the last edit or undo took away.
    pub removed: Vec<String>,
    pub last_vacated: bool,
    /// What just happened to the whole session, until the next edit.
    pub note: Option<String>,
    pub error: Option<String>,
    /// How what is ordered will look, by order, on the layout it was drawn
    /// for.
    drafts: (u64, BTreeMap<String, Vec<Draft>>),
    /// Why nothing here may be edited, in a player's words. Only the light
    /// changes then.
    pub locked: Option<&'static str>,
}

/// Something that is still to be put up, as it will stand.
pub(crate) struct Draft {
    pub model: crate::geometry::Model,
    /// The parts that are to come. None if all of it is.
    pub parts: Option<Vec<String>>,
}

/// What a layout edit did, for the player who takes it back.
fn edit_name(edit: &Action) -> &'static str {
    match edit {
        Action::PlaceSite { .. } => "Building placed",
        Action::MoveSite { .. } => "Building moved",
        Action::RefitSite(_) => "Building changed",
        Action::VacateSite { .. } => "Building taken down",
        Action::ConnectSite { .. } => "Door path changed",
        Action::Road { .. } => "Road drawn",
        Action::RoadWidth { .. } => "Road width changed",
        Action::PinRoad { .. } => "Road pinned or unpinned",
        Action::RoadClosure { .. } => "Road closed or opened",
        Action::GateClosure { .. } => "Gate closed or opened",
        Action::Wall { .. } => "Wall laid",
        Action::FitOpening { .. } => "Opening fitted",
        Action::RemoveBarrier { .. } => "Wall taken down",
        Action::Break { .. } => "Part broken",
        Action::Repair { .. } => "Part repaired",
        _ => "Last change",
    }
}

impl super::saves::Retake for Live {
    fn over(cache: Cache) -> Self {
        let mut live = Self::new(cache);
        live.roads.undo_depth = live.cache.worker.undos;
        // What the package has may be another town than the saved one.
        live.publish_road = true;
        live
    }
    fn take(&mut self, action: Action) -> Result<(), String> {
        self.execute(action)?;
        self.settle();
        self.error.take().map_or(Ok(()), Err)
    }
    fn keep_undos(&mut self, kept: usize) -> Result<(), String> {
        self.cache.worker.keep_undos(kept)?;
        self.roads.undo_depth = self.cache.worker.undos;
        Ok(())
    }
}

impl AsMut<Cache> for Live {
    fn as_mut(&mut self) -> &mut Cache {
        &mut self.cache
    }
}

impl Live {
    pub fn new(mut cache: Cache) -> Self {
        cache.navigation_enabled = cache.worker.navigation.is_some();
        let mut live = Self {
            cache,
            pending: None,
            last_point_accepted: false,
            finish_after_point: false,
            queued_points: Default::default(),
            after_check: None,
            after_hearing: Default::default(),
            publish_road: false,
            displayed_layout: 0,
            state_gen: 0,
            drafts: Default::default(),
            locked: None,
            entrances_changed: false,
            removed: Vec::new(),
            last_vacated: false,
            note: None,
            roads: Roads {
                width: 2. * crate::routes::ROAD_RADIUS,
                ..Default::default()
            },
            error: None,
        };
        live.refresh_layout();
        live
    }

    /// This session on baked land. Each session edit is taken again through
    /// the same finish as when it was made, so the drawn roads, the routes
    /// and the menus agree on the new land.
    pub fn on_land(&self, land: super::Land, renderer: Option<&Renderer>) -> Result<Self, String> {
        let mut next: Self = self.cache.on_land(land, renderer)?;
        next.clear_feedback();
        Ok(next)
    }

    pub fn new_site_id(&self) -> String {
        let nav = self.cache.worker.navigation().expect("live navigation");
        (1..)
            .map(|i| format!("site{i}"))
            .find(|id| {
                !self.names_work(id)
                    && !self.cache.reserved_ids.contains(id)
                    && !nav.paths.contains_key(id)
                    && !self.roads.lines.contains_key(id)
            })
            .unwrap()
    }

    /// Have what is placed from now on ordered as work, or stand at once. An
    /// aim in hand was checked for the other, and is taken anew.
    pub fn build_as(&mut self, work: bool) {
        if std::mem::replace(&mut self.roads.as_work, work) != work {
            self.roads.preview = None;
            self.roads.wall_preview = None;
        }
    }

    fn names_work(&self, id: &str) -> bool {
        self.works().any(|b| b.work.names() == Some(id))
    }

    pub fn works(&self) -> impl Iterator<Item = &crate::traffic::build::Build> {
        let built = self.cache.walked().map_or(&[][..], |t| t.builds());
        built.iter().filter(|b| b.open())
    }

    pub fn keep_drafts(&mut self) {
        let (layout, mut drafts) = std::mem::take(&mut self.drafts);
        let mut kept = BTreeMap::new();
        for b in self.works() {
            let old = drafts.remove(&b.id).filter(|_| layout == self.cache.layout);
            if let Some(draft) = old.or_else(|| self.draw_up(&b.work)) {
                kept.insert(b.id.clone(), draft);
            }
        }
        self.drafts = (self.cache.layout, kept);
    }

    pub fn drafts(&self, order: &str) -> &[Draft] {
        self.drafts.1.get(order).map_or(&[], Vec::as_slice)
    }

    fn draw_up(&self, work: &crate::traffic::build::Job) -> Option<Vec<Draft>> {
        use crate::traffic::build::Job;
        let nav = self.cache.worker.navigation.as_deref();
        let seed = self.cache.source.0.seed;
        let mut repair_level = None;
        let sites = super::physical::draft_sites(work, nav, seed, |id| {
            let site = match work {
                Job::Repair { .. } => {
                    let placed = self.cache.window.drawn().find_map(|r| r.site(id));
                    repair_level = placed
                        .and_then(|p| p.support.as_ref())
                        .map(|s| s.elevation as f32);
                    placed.map(|p| p.plan.clone())
                }
                _ => self.cache.loaded_site(id).cloned(),
            };
            Ok(site)
        })
        .ok()?;
        sites
            .into_iter()
            .map(|super::physical::DraftSite { id, site, parts }| {
                let level = parts.is_some().then_some(repair_level).flatten();
                let model = match &site.barrier {
                    Some(barrier) => {
                        crate::geometry::Model::barrier(&site, barrier, &self.cache.seat(&site)?)
                    }
                    None => {
                        let level = level.or_else(|| self.cache.rest(site.center))?;
                        let placed = crate::PlacedSite::assemble(&id, site, level, None);
                        std::sync::Arc::unwrap_or_clone(placed.model)
                    }
                };
                Some(Draft { model, parts })
            })
            .collect()
    }

    pub fn role(&self, id: &str) -> Option<crate::Role> {
        Some(self.cache.worker.navigation.as_ref()?.paths.get(id)?.role)
    }

    pub fn entrances(&self) -> Vec<String> {
        let mut ids: Vec<_> = self
            .cache
            .worker
            .navigation
            .iter()
            .flat_map(|nav| nav.paths())
            .filter(|(_, _, disconnected, road)| *disconnected || road.is_some())
            .map(|(id, ..)| id)
            .collect();
        // Generated ids are numbered: plot10 must not displace plot2
        // as the second endpoint in the delivery controls.
        ids.sort_by_key(|id| numbered(id));
        ids.into_iter().map(str::to_owned).collect()
    }

    /// Every building with a door and where it stands, loaded or not, in
    /// the order of its numbered names.
    pub fn buildings(&self) -> impl Iterator<Item = (&str, DVec2)> {
        let nav = self.cache.worker.navigation.as_deref();
        let doors = nav.map_or_else(Vec::new, |nav| nav.buildings());
        doors.into_iter().map(|(id, door)| (id, door.center))
    }

    /// Every gate and where it stands, loaded or not.
    pub fn gates(&self) -> impl Iterator<Item = (&str, DVec2)> {
        let nav = self.cache.worker.navigation.as_deref();
        nav.into_iter()
            .flat_map(|nav| nav.gates().map(|(id, gate)| (id.as_str(), gate.center)))
    }

    /// Where a building or a piece of a wall stands, loaded or not.
    pub fn stands_at(&self, id: &str) -> Option<DVec2> {
        let nav = self.cache.worker.navigation.as_deref()?;
        let piece = nav.passages.get(id).map(|site| site.center);
        piece.or_else(|| Some(nav.paths.get(id)?.center))
    }

    pub fn snap(&self, at: DVec2) -> DVec2 {
        // Prefer exact path junctions, then the nearest road centreline.
        let nav = self.cache.worker.navigation().expect("live navigation");
        let landing = nav
            .paths()
            .filter_map(|(.., road)| road?.last().copied())
            .min_by(|a, b| at.distance(*a).total_cmp(&at.distance(*b)));
        if let Some(p) = landing.filter(|p| at.distance(*p) < 0.25) {
            return p;
        }
        let mut rounded = (at * 10.).round() / 10.;
        // A road passes a gate only dead square: near one, keep to its middle.
        for (_, gate) in nav.gates() {
            let axis = gate.line_axis();
            let off = (at - gate.center).abs();
            if off[axis] <= crate::routes::ROAD_RADIUS && off[1 - axis] <= GATE_APPROACH {
                rounded[axis] = gate.center[axis];
            }
        }
        // Join a road at a tenth of a metre too, so a lane can leave it
        // squarely on the whole metre a gate stands on.
        nav.roads()
            .map(|(_, road)| crate::routes::closest(rounded, road))
            .min_by(|a, b| at.distance(*a).total_cmp(&at.distance(*b)))
            .filter(|p| at.distance(*p) <= crate::routes::ROAD_RADIUS)
            .unwrap_or(rounded)
    }

    fn clear_outcome(&mut self) {
        self.note = None;
        self.error = None;
        self.roads.last_edit = None;
        self.roads.last_move = None;
        self.roads.last_place = None;
        self.roads.last_refit = None;
        self.roads.last_link = None;
        self.roads.last_wall = None;
        self.roads.last_break = None;
        self.roads.last_repair = None;
        self.roads.last_order = None;
        self.roads.undone = None;
        self.roads.added = false;
        self.last_vacated = false;
    }

    pub fn clear_feedback(&mut self) {
        self.clear_outcome();
        self.roads.preview = None;
        self.roads.confirming = false;
        self.roads.road_preview = None;
        self.roads.width_preview = None;
        self.roads.send_preview = None;
        self.roads.put_preview = None;
        self.roads.group_preview = None;
        self.roads.wall_preview = None;
        self.last_point_accepted = false;
        self.finish_after_point = false;
        self.queued_points.clear();
        self.after_check = None;
    }

    pub fn editing_site(&self) -> bool {
        self.roads.tool.is_some()
            || self.roads.preview.is_some()
            || self.roads.width_preview.is_some()
    }

    pub fn hearing(&self) -> bool {
        self.cache.waits()
    }

    pub fn bump_state(&mut self) {
        self.state_gen += 1;
    }

    pub fn hear_out(&mut self, patience: Option<std::time::Duration>) {
        let active = self.cache.waits() || self.cache.following.is_some() || self.cache.untold;
        match self.cache.hear_out(patience) {
            Ok(true) => {
                if active || self.cache.waits() || !self.cache.stood.is_empty() {
                    self.state_gen += 1;
                }
            }
            Ok(false) => return,
            Err(e) => {
                self.state_gen += 1;
                self.error = Some(e);
            }
        }
        while self.idle() && !self.hearing() {
            let Some(action) = self.after_hearing.pop_front() else {
                return;
            };
            if let Err(e) = self.execute(action) {
                self.error = Some(e);
            }
        }
    }

    pub fn settle(&mut self) {
        self.hear_out(None);
        while let Some(pending) = self.pending.take() {
            self.finish(pending.recv().map_err(|e| e.to_string()).flatten());
            self.hear_out(None);
        }
        self.show_stood();
    }

    pub fn committing(&self) -> bool {
        self.preparing() && !self.roads.checking
    }

    pub fn preparing(&self) -> bool {
        self.pending.is_some()
    }

    pub fn answering(&self) -> bool {
        self.preparing() || !self.after_hearing.is_empty()
    }

    pub fn idle(&self) -> bool {
        !self.preparing() || self.seeking()
    }

    pub fn seeking(&self) -> bool {
        let aims = self.roads.send_preview.is_some()
            || self.roads.put_preview.is_some()
            || self.roads.group_preview.is_some();
        self.roads.checking && aims && !self.roads.confirming
    }

    /// Display the exact shell now. Only the worker judges clearance,
    /// connectivity, loaded access and the current delivery. Keep just the
    /// newest request while it is checking an older position.
    fn preview(&mut self, edit: SiteEdit) -> Result<(), String> {
        if self.roads.preview.as_ref().is_some_and(|p| p.edit == edit) {
            return Ok(());
        }
        let seed = self.cache.source.0.seed;
        let mut preview = SitePreview::new(edit);
        let existing = |id: &str| {
            self.cache
                .loaded_site(id)
                .cloned()
                .ok_or("building not loaded")
        };
        let mut plan = match &preview.edit {
            SiteEdit::PlaceSite {
                id,
                role,
                center,
                door,
                turn,
            } => self.cache.worker.navigation()?.new_building(
                id,
                seed,
                *role,
                (*center).into(),
                *door,
                *turn,
            )?,
            SiteEdit::MoveSite {
                id,
                center,
                door,
                turn,
            } => {
                let mut site = existing(id)?;
                preview.wings_removed = site.relocate(*center, *door, *turn, seed)?;
                site
            }
            SiteEdit::RefitSite(fit) => {
                let mut site = existing(&fit.id)?;
                preview.wings_removed = fit.apply(&mut site, seed)?;
                site
            }
            SiteEdit::ConnectSite { id, connected } => {
                let mut site = existing(id)?;
                site.disconnected = !connected;
                site
            }
        };
        if let SiteEdit::PlaceSite { id, .. } | SiteEdit::MoveSite { id, .. } = &preview.edit {
            let neighbours = self
                .cache
                .window
                .drawn()
                .flat_map(|r| &r.chunk.sites)
                .filter(|(name, _)| *name != id)
                .map(|(_, site)| &site.plan);
            self.cache
                .worker
                .navigation()?
                .snap_site(&mut plan, neighbours);
        }
        preview.fit(plan);
        self.error = None;
        self.roads.preview = Some(Box::new(preview));
        self.check_aim()
    }

    /// Aim the next point of the wall line, on whole metres and straight
    /// along the larger offset from the last point.
    pub fn aim_wall(&mut self, at: DVec2, click: Option<bool>) -> Result<(), String> {
        let Some(SiteTool::Wall {
            points, kit, gates, ..
        }) = &self.roads.tool
        else {
            unreachable!("drawing a wall")
        };
        // A click made while the last one is checked waits its turn. The
        // second half of a double click is the same point, not the next.
        if self.roads.confirming {
            let last = self.queued_points.back().copied().or_else(|| {
                let WallEdit::Wall { points, .. } = &self.roads.wall_preview.as_ref()?.preview.edit
                else {
                    return None;
                };
                points.last().map(|p| p.map(f64::from))
            });
            let at = at.round().to_array();
            if click.is_some() && last != Some(at) && points.len() + self.queued_points.len() < 2 {
                self.queued_points.push_back(at);
            }
            return Ok(());
        }
        let mut at = at.round().as_ivec2().to_array();
        if let Some(&[x, z]) = points.last() {
            let along = usize::from((at[0] - x).abs() <= (at[1] - z).abs());
            at[1 - along] = [x, z][1 - along];
        }
        let mut points = points.clone();
        points.push(at);
        let openings = if *gates && points.len() > 1 {
            let world = World {
                roads: self.roads.lines.clone(),
                ..Default::default()
            };
            let end = *points.get(2).unwrap_or(&points[1]);
            world.wall_crossings(kit, [points[0], points[1], end])?
        } else {
            Vec::new()
        };
        let edit = |openings| WallEdit::Wall {
            id: self.new_wall_id(),
            points: points.clone(),
            openings,
            kit: kit.clone(),
            top: None,
        };
        // A gate that has no room here still shows the wall it is refused in.
        let bare = edit(Vec::new());
        let edit = edit(openings);
        let pieces = edit.pieces().or_else(|_| bare.pieces()).unwrap_or_default();
        self.aim_barrier(edit, pieces, click)
    }

    /// Aim a wall or gate edit; a click pins it, true to keep the tool.
    pub fn aim_barrier(
        &mut self,
        edit: WallEdit,
        pieces: Vec<(String, Site)>,
        click: Option<bool>,
    ) -> Result<(), String> {
        let aimed = self.roads.wall_preview.as_ref();
        if aimed.is_none_or(|p| p.preview.edit != edit) {
            self.error = None;
            self.roads.wall_preview = Some(WallAim {
                preview: WallPreview {
                    edit,
                    refusal: None,
                    doors: Vec::new(),
                    roads: Vec::new(),
                    dropped: Vec::new(),
                    goods: None,
                },
                pieces,
            });
            self.check_aim()?;
        }
        if let Some(keep) = click {
            if let Some(SiteTool::Wall { repeat, .. } | SiteTool::Gate { repeat }) =
                &mut self.roads.tool
            {
                *repeat = keep;
            }
            self.accept_barrier()?;
        }
        Ok(())
    }

    /// Take the aimed point, or build what is aimed once it is whole.
    fn accept_barrier(&mut self) -> Result<(), String> {
        let Some(aim) = &self.roads.wall_preview else {
            return Ok(());
        };
        if self.roads.checking {
            self.roads.confirming = true;
            return Ok(());
        }
        if aim.preview.refusal.is_some() {
            if !self.queued_points.is_empty() {
                self.queued_points.clear();
                return Err("Wall point blocked · Later points not added".into());
            }
            return Ok(());
        }
        let Some(action) = aim.preview.edit.commit() else {
            if let (Some(SiteTool::Wall { points, .. }), WallEdit::Wall { points: next, .. }) =
                (&mut self.roads.tool, &aim.preview.edit)
            {
                points.clone_from(next);
            }
            self.roads.wall_preview = None;
            return match self.queued_points.pop_front() {
                Some(at) => self.aim_wall(at.into(), Some(false)),
                None => Ok(()),
            };
        };
        self.execute(action)?;
        match &mut self.roads.tool {
            Some(SiteTool::Wall { points, repeat, .. }) if *repeat => points.clear(),
            Some(SiteTool::Gate { repeat: true }) => {}
            _ => self.roads.tool = None,
        }
        Ok(())
    }

    /// Where a gate can go: every whole metre of the drawn walls, by the
    /// line it is in and the plot it would take there.
    pub fn gate_spots(&self) -> impl Iterator<Item = (&str, [i32; 2], &Site)> {
        self.cache
            .barriers()
            .filter(|(_, site)| site.piece() == Some(crate::Piece::Panel))
            .flat_map(|(id, site)| {
                let site: &Site = site;
                let axis = site.line_axis();
                let (at, half) = (site.center, site.size[axis] * 0.5);
                let [lo, hi] = [(at[axis] - half).ceil(), (at[axis] + half).floor()];
                (lo as i32..=hi as i32).map(move |v| {
                    let mut spot = at.as_ivec2().to_array();
                    spot[axis] = v;
                    (line_of(id).0, spot, site)
                })
            })
    }

    /// Where a road that stops short of a drawn wall would cross it
    /// squarely if it went on: the places to offer a gate.
    pub fn road_gates(&self) -> Vec<[i32; 2]> {
        let mut world = World::default();
        for (id, road) in &self.roads.lines {
            if !road.supports_gate() {
                continue;
            }
            let mut line = road.to_vec();
            let n = line.len();
            for (end, from) in [(0, 1), (n - 1, n - 2)] {
                line[end] += (road[end] - road[from]).normalize_or_zero() * ROAD_REACH;
            }
            world.roads.insert(id.clone(), Road::Plain(line));
        }
        for (id, site) in self.cache.barriers() {
            world.sites.insert(id.clone(), site.clone());
        }
        let towers = world
            .sites
            .iter()
            .filter(|(_, s)| s.piece() == Some(crate::Piece::Tower));
        let mut found: Vec<_> = towers
            .filter_map(|(id, _)| world.wall_line(id).ok())
            .filter_map(|line| world.wall_crossings(&line.kit, line.points).ok())
            .flatten()
            .filter(|&at| {
                let at = glam::IVec2::from(at).as_dvec2();
                !world.sites.values().any(|s| s.gate() && s.center == at)
            })
            .collect();
        found.sort_unstable();
        found.dedup();
        found
    }

    /// One worker slot for every kind of preview. On a stale reply schedule
    /// only the latest aim, even if the player changed tools in the meantime.
    fn check_aim(&mut self) -> Result<(), String> {
        if self.roads.checking {
            return Ok(());
        }
        let action = if let Some(p) = &self.roads.preview {
            Action::PreviewSite {
                ordered: self.roads.as_work && matches!(p.edit, SiteEdit::PlaceSite { .. }),
                edit: p.edit.clone(),
            }
        } else if let Some(p) = &self.roads.road_preview {
            Action::PreviewRoad {
                id: self.new_road_id(),
                points: p.points.clone(),
                width: Some(self.roads.width),
                deck: Some(p.deck.clone()),
            }
        } else if let Some(p) = &self.roads.width_preview {
            Action::PreviewRoadWidth {
                id: p.id.clone(),
                width: p.width,
            }
        } else if let Some(p) = &self.roads.wall_preview {
            Action::PreviewWall {
                ordered: self.roads.as_work && !matches!(p.preview.edit, WallEdit::Break { .. }),
                edit: p.preview.edit.clone(),
            }
        } else if let Some(p) = &self.roads.send_preview {
            Action::PreviewSend {
                resident: p.way.resident.clone(),
                to: p.way.to.clone(),
            }
        } else if let Some(p) = &self.roads.put_preview {
            Action::PreviewPut {
                kind: p.landing.kind,
                at: p.landing.at,
            }
        } else if let Some(p) = &self.roads.group_preview {
            Action::PreviewGroup {
                people: p.look.people.clone(),
                order: p.look.order.clone(),
            }
        } else {
            return Ok(());
        };
        let from = match &action {
            Action::PreviewSend { resident, .. } => self.whereabouts(resident),
            _ => None,
        };
        let stood = match &action {
            Action::PreviewGroup { people, .. } => self.all_whereabouts(people),
            _ => Vec::new(),
        };
        self.pending = Some(self.cache.request_live(action)?);
        self.roads.checking = true;
        if let Some(aim) = &mut self.roads.send_preview {
            aim.from = from;
        }
        if let Some(aim) = &mut self.roads.group_preview {
            aim.from = stood;
        }
        Ok(())
    }

    /// Look for the way someone would take to a place. The last one stays in
    /// view until it is found.
    pub fn aim_send(
        &mut self,
        resident: crate::people::PersonId,
        to: crate::traffic::walk::Place,
    ) -> Result<(), String> {
        if (self.roads.send_preview.as_ref())
            .is_some_and(|p| p.way.resident == resident && p.way.to == to)
        {
            return Ok(());
        }
        let old = self.roads.send_preview.take();
        let points = old.map_or_else(Vec::new, |p| p.way.points);
        self.roads.send_preview = Some(SendAim {
            way: crate::traffic::walk::Outlook {
                resident,
                to,
                points,
                refusal: None,
            },
            found: false,
            from: None,
        });
        self.check_aim()
    }

    /// Look for the place where somebody would be put.
    fn aim_put(&mut self, kind: crate::Kind, at: [f64; 2]) -> Result<(), String> {
        let old = self.roads.put_preview.take();
        if let Some(aim) = &old
            && (aim.landing.kind, aim.landing.at) == (kind, at)
        {
            self.roads.put_preview = old;
            return Ok(());
        }
        self.roads.put_preview = Some(PutAim {
            landing: crate::traffic::walk::Landing {
                kind,
                at,
                spot: None,
                refusal: None,
            },
            found: false,
        });
        self.check_aim()
    }

    /// Look for what an order to several people would do. What was found last
    /// stays in view until then.
    fn aim_group(
        &mut self,
        people: Vec<crate::PersonId>,
        order: crate::traffic::group::GroupOrder,
    ) -> Result<(), String> {
        let old = self.roads.group_preview.take();
        if let Some(aim) = &old
            && aim.look.people == people
            && aim.look.order == order
        {
            self.roads.group_preview = old;
            return Ok(());
        }
        self.roads.group_preview = Some(GroupAim {
            look: crate::traffic::group::GroupOutlook {
                people,
                order,
                ways: old.map_or_else(Vec::new, |old| old.look.ways),
                were_off: Vec::new(),
                refused: Vec::new(),
            },
            found: false,
            from: Vec::new(),
        });
        self.check_aim()
    }

    /// Whom a way is shown for may walk on meanwhile, and a click sends them
    /// from where they are by then. An order or an edit drops the way itself.
    fn follow_aim(&mut self) -> Result<(), String> {
        if let Some(aim) = self.roads.group_preview.as_ref().filter(|p| p.found) {
            let now = self.all_whereabouts(&aim.look.people);
            if moved_on(&aim.from, &now) && !self.preparing() {
                return self.check_aim();
            }
            return Ok(());
        }
        let Some(aim) = self.roads.send_preview.as_ref().filter(|p| p.found) else {
            return Ok(());
        };
        let now = self.whereabouts(&aim.way.resident);
        if moved_on(&[aim.from], &[now]) && !self.preparing() {
            return self.check_aim();
        }
        Ok(())
    }

    fn whereabouts(&self, who: &crate::people::PersonId) -> Option<DVec3> {
        let t = self.cache.delivery()?;
        t.body(t.seat(who)?)
    }

    fn all_whereabouts(&self, people: &[crate::people::PersonId]) -> Vec<Option<DVec3>> {
        people.iter().map(|who| self.whereabouts(who)).collect()
    }

    /// The first wall id no road, loaded site or session wall uses, even
    /// one whose pieces stand in a region that is not loaded.
    pub fn new_wall_id(&self) -> String {
        let laid = |id: &str| {
            self.cache
                .edits
                .iter()
                .any(|(edit, _)| matches!(edit, Action::Wall { id: wall, .. } if wall == id))
        };
        (1..)
            .map(|i| format!("wall{i}"))
            .find(|id| {
                !laid(id)
                    && !self.names_work(id)
                    && self.cache.loaded_site(id).is_none()
                    && !self.roads.lines.contains_key(id)
                    && !self.cache.reserved_ids.contains(id)
            })
            .expect("free wall name")
    }

    /// Choose another width for the road being drawn, or preview it on a
    /// standing road.
    pub fn aim_width(&mut self, id: Option<String>, width: f64) -> Result<(), String> {
        let Some(id) = id else {
            self.roads.width = width;
            // A clicked point stays, and is checked again at this width.
            if !self.roads.confirming {
                self.roads.road_preview = None;
            }
            return Ok(());
        };
        if self.roads.lines.get(&id).ok_or("unknown road")?.width() == width {
            self.clear_feedback();
            return Ok(());
        }
        self.clear_feedback();
        self.roads.width_preview = Some(WidthAim {
            id,
            width,
            refusal: None,
        });
        self.check_aim()
    }

    /// Roads, gates and routes as the published layout holds them. Any
    /// building edit can bend a road, so every edit reads them again.
    fn refresh_layout(&mut self) {
        if let Ok(nav) = self.cache.worker.navigation() {
            self.roads.lines = nav.layout();
            self.roads.pinned.clone_from(&nav.pinned);
            self.roads.closed_road.clone_from(&nav.closed);
            self.roads.reaches = (nav.paths.keys())
                .map(|id| (id.clone(), nav.reaches(id)))
                .collect();
            self.roads.gates = nav
                .gates()
                .map(|(id, gate)| (id.clone(), gate.gate_closed()))
                .collect();
            let breaches = nav.breaches().map(|(id, at)| (id.clone(), at));
            self.roads.breached = breaches.collect();
        }
    }

    pub fn new_road_id(&self) -> String {
        (1..)
            .map(|i| format!("road{i}"))
            .find(|id| !self.roads.lines.contains_key(id) && !self.cache.reserved_ids.contains(id))
            .expect("free road name")
    }

    pub fn aim_road(&mut self, at: [f64; 2], click: bool, double: bool) -> Result<(), String> {
        let draft = self.roads.draft.as_ref().expect("drawing a road");
        // Use the accepted first click even if the second drifts a few
        // pixels. Never finish on a double-click whose first point failed.
        if double && self.last_point_accepted {
            return self.finish_road();
        }
        // A click is a promise, not another hover sample. Validate queued
        // points in order against the last accepted prefix.
        if self.roads.confirming {
            let last = self
                .queued_points
                .back()
                .or_else(|| self.roads.road_preview.as_ref()?.points.last());
            if click && last != Some(&at) {
                if draft.len() + 1 + self.queued_points.len() >= 32 {
                    return Err("Road full · Finish this stretch first".into());
                }
                self.queued_points.push_back(at);
            }
            return Ok(());
        }
        if draft.last() == Some(&at) {
            self.roads.road_preview = None;
            return Ok(());
        }
        let mut points = draft.clone();
        points.push(at);
        if self
            .roads
            .road_preview
            .as_ref()
            .is_none_or(|p| p.points != points || p.deck != self.roads.crossing)
        {
            self.roads.road_preview = Some(RoadAim {
                points,
                deck: self.roads.crossing.clone(),
                crossing: None,
                refusal: None,
            });
            self.error = None;
            self.check_aim()?;
        }
        if click {
            self.last_point_accepted = false;
            self.accept_point()?;
        }
        Ok(())
    }

    fn accept_point(&mut self) -> Result<(), String> {
        if self.roads.checking {
            self.roads.confirming = true;
        } else if self
            .roads
            .road_preview
            .as_ref()
            .is_some_and(|p| p.refusal.is_none())
        {
            self.last_point_accepted = true;
            self.roads.draft = self.roads.road_preview.take().map(|p| p.points);
            if let Some(at) = self.queued_points.pop_front() {
                return self.aim_road(at, true, false);
            }
            if std::mem::take(&mut self.finish_after_point) {
                return self.finish_road();
            }
        } else {
            self.finish_after_point = false;
            if !self.queued_points.is_empty() {
                self.queued_points.clear();
                return Err("Road point blocked · Later points not added".into());
            }
        }
        Ok(())
    }

    pub fn finish_road(&mut self) -> Result<(), String> {
        if self.roads.confirming {
            self.finish_after_point = true;
            return Ok(());
        }
        let points = self.roads.draft.clone().expect("drawing a road");
        if points.len() < 2 {
            return Err("Choose at least two road points".into());
        }
        self.after_preview(Action::Road {
            id: self.new_road_id(),
            level: None,
            points,
            width: Some(self.roads.width),
            deck: Some(self.roads.crossing.clone()),
        })
    }

    /// Enter builds the confirmed prefix, not an unclicked hover. Likewise
    /// Undo can cancel a repeat-build ghost while the worker is checking it.
    pub fn after_preview(&mut self, action: Action) -> Result<(), String> {
        if self.roads.checking {
            self.clear_feedback();
            self.after_check = Some(action);
            self.roads.confirming = true;
            Ok(())
        } else {
            self.execute(action)
        }
    }

    /// A fast click/drop pins this exact edit, never a later hover.
    pub fn confirm(&mut self) -> Result<(), String> {
        if let Some(p) = &self.roads.width_preview {
            if self.roads.checking {
                self.roads.confirming = true;
            } else if p.refusal.is_none() {
                let (id, width) = (p.id.clone(), p.width);
                self.execute(Action::RoadWidth { id, width })?;
            }
            return Ok(());
        }
        let Some(p) = &self.roads.preview else {
            return Ok(());
        };
        if self.roads.checking {
            self.roads.confirming = true;
        } else if p.refusal.is_none() {
            self.execute(p.edit.clone().into())?;
            if !matches!(self.roads.tool, Some(SiteTool::Place { repeat: true, .. })) {
                self.roads.tool = None;
            }
        }
        Ok(())
    }

    pub fn execute(&mut self, action: Action) -> Result<(), String> {
        // Light never waits for a route check: it changes no page or trial. Nor
        // does an answer that is opened.
        if let Action::SetTime { .. }
        | Action::SetDayLength { .. }
        | Action::Hold { .. }
        | Action::ShowLosses { .. } = action
        {
            let result = self.cache.execute(action, None).map(|_| ());
            if result.is_ok() {
                self.state_gen += 1;
            }
            return result;
        }
        if let Some(why) = self.locked {
            return Err(why.into());
        }
        let action = match action.as_job().filter(|_| self.roads.as_work) {
            None => action,
            Some(work) => Action::OrderWork {
                work,
                worker: None,
                takes: None,
                from: None,
            },
        };
        if self.hearing() {
            match action {
                // An aim is no order: it shows at once, and is gone when dropped.
                Action::PreviewSite { .. }
                | Action::PreviewSend { .. }
                | Action::PreviewPut { .. }
                | Action::PreviewGroup { .. } => {}
                Action::ClearMotion {} => self.after_hearing.clear(),
                action => {
                    self.after_hearing.push_back(action);
                    return Ok(());
                }
            }
        }
        if self.preparing()
            && !(self.roads.checking
                && matches!(
                    action,
                    Action::PreviewSite { .. }
                        | Action::PreviewSend { .. }
                        | Action::PreviewPut { .. }
                        | Action::PreviewGroup { .. }
                        | Action::Step { .. }
                        | Action::ClearMotion {}
                ))
        {
            // Nobody waits for the way of a hover: what they do next follows it.
            if self.seeking() {
                return self.after_preview(action);
            }
            return Err("checking routes".into());
        }
        match action {
            Action::StartWork {} => {
                let plan = self.cache.work()?;
                return self.execute(Action::Supply { plan });
            }
            Action::PreviewSite { edit, .. } => return self.preview(edit),
            Action::PreviewSend { resident, to } => return self.aim_send(resident, to),
            Action::PreviewPut { kind, at } => return self.aim_put(kind, at),
            Action::PreviewGroup { people, order } => return self.aim_group(people, order),
            action
                if matches!(action, Action::Supply { .. })
                    || action.live().is_some_and(|live| live != LiveKind::Aim) =>
            {
                let undone = (matches!(action, Action::UndoLayout {}))
                    .then(|| Some(edit_name(&self.cache.edits.last()?.0)));
                self.pending = Some(self.cache.request_live(action)?);
                self.clear_feedback();
                self.roads.undone_edit = undone.flatten();
            }
            Action::ClearMotion {} => {
                self.roads.tool = None;
                self.roads.draft = None;
                // The delivery stays in view until whoever is out goes on.
                if let Some(rest) = self.cache.after_delivery() {
                    return self.after_preview(rest);
                }
                self.cache.execute(action, None)?;
                self.state_gen += 1;
                self.clear_feedback();
            }
            Action::Step { .. } => {
                let layout = self.cache.layout;
                self.cache.execute(action, None)?;
                self.state_gen += 1;
                // Something came down while it played.
                if self.cache.layout != layout {
                    self.refresh_layout();
                    self.publish_road = true;
                    self.roads.undo_depth = self.cache.worker.undos;
                }
            }
            Action::Restock { .. }
            | Action::Reorder { .. }
            | Action::RemovePerson { .. }
            | Action::SetNeed { .. }
            | Action::Mark { .. } => {
                self.cache.execute(action, None)?;
                self.state_gen += 1;
            }
            _ => return Err("unsupported viewer action".into()),
        }
        Ok(())
    }

    // All roads share one ribbon page with the door paths, in resident ID order.
    pub fn upload_road(
        &mut self,
        renderer: &Renderer,
        bytes: Option<&mut u64>,
    ) -> Result<bool, String> {
        // A gate changes a site page without changing the ribbon.
        // Invalidate a stationary view even when no carriers are moving.
        let changed = self.displayed_layout != self.cache.layout;
        self.displayed_layout = self.cache.layout;
        if !self.publish_road {
            return Ok(changed);
        }
        let nav = self.cache.worker.navigation()?;
        let roads: Vec<_> = nav.roads().map(|(_, r)| r.clone()).collect();
        let paths: Vec<_> = nav
            .paths
            .values()
            .filter(|e| e.approach.is_none())
            .filter_map(|e| e.road.as_ref().map(|p| p.to_vec()))
            .collect();
        let fitted = nav
            .paths
            .values()
            .filter_map(|e| e.approach.as_ref())
            .flat_map(|a| a.paint.iter().copied());
        let mut pages = renderer.region_base(&roads, &paths, fitted, None, nav.bench)?;
        let mut uploaded = pages.iter().map(Page::bytes).sum::<u64>();
        let ribbon = pages.pop().expect("base includes ribbons");
        self.cache.window.upload = crate::render::StaticUpload {
            ribbon_bytes: ribbon.bytes(),
            ..Default::default()
        };
        self.cache.window.fixed[1] = ribbon;
        // Every yard keeps clear of the new roads, paths and doorsteps.
        let clear = super::clearance(&self.cache.worker, &self.cache.baked);
        let decks = self
            .cache
            .worker
            .navigation
            .as_deref()
            .map_or(&[][..], |nav| nav.laid.decks());
        for resident in self.cache.window.residents.values_mut() {
            let has_hosts = resident
                .chunk
                .sites
                .values()
                .any(|s| s.door.is_some() && s.support.is_none());
            let (origin, stride) = resident.chunk.grid.extent();
            let middle = origin + (stride - 1) as f64 * 0.5;
            let region_bounds = crate::dressing::region(middle);
            let has_junction = clear
                .junctions
                .iter()
                .any(|&at| crate::dressing::region(at).contains(middle));
            let has_deck = decks.iter().any(|d| {
                let reach = 2. * d.half + 4.;
                let lo = d.a.min(d.b) - reach;
                let hi = d.a.max(d.b) + reach;
                lo.x <= region_bounds.max.x
                    && hi.x >= region_bounds.min.x
                    && lo.y <= region_bounds.max.y
                    && hi.y >= region_bounds.min.y
            });
            if !has_hosts && !has_junction && !has_deck {
                if !resident.props.is_empty() || resident.dressing.is_some() {
                    resident.props.clear();
                    resident.dressing = None;
                }
                continue;
            }
            let next = resident.chunk.props(&clear, &self.cache.worker);
            let same = next.len() == resident.props.len()
                && next
                    .iter()
                    .zip(&resident.props)
                    .all(|((k1, v1), (k2, v2))| {
                        k1 == k2 && v1.plan == v2.plan && v1.support == v2.support
                    });
            if same {
                continue;
            }
            resident.props = next;
            resident.dressing = renderer.dressing_page(&resident.props)?;
            uploaded += resident.dressing.as_ref().map_or(0, Page::bytes);
        }
        if let Some(bytes) = bytes {
            *bytes += uploaded;
        }
        self.publish_road = false;
        Ok(true)
    }

    fn show_stood(&mut self) {
        if self.cache.stood.is_empty() {
            return;
        }
        self.state_gen += 1;
        for reply in std::mem::take(&mut self.cache.stood) {
            self.clear_outcome();
            self.accept(reply);
        }
    }

    pub fn poll(&mut self) {
        self.show_stood();
        if let Some(rx) = &self.pending {
            let result = match rx.try_recv() {
                Ok(result) => result,
                Err(TryRecvError::Empty) => return,
                Err(e) => Err(e.to_string()),
            };
            self.finish(result);
        }
        if let Err(e) = self.follow_aim() {
            self.error = Some(e);
        }
    }

    // Only the explicit settle barrier waits; normal paints use poll.
    pub fn stage(&mut self, deadline: std::time::Instant) -> Result<(), String> {
        if let Some(rx) = &self.pending {
            let result = rx
                .recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()))
                .map_err(|e| format!("waiting for routes: {e}"))?;
            self.finish(result);
        }
        self.cache.worker.stage(Some(deadline))
    }

    fn finish(&mut self, result: LiveResult) {
        self.pending = None;
        self.roads.checking = false;
        if result.as_ref().is_err_and(|e| e == super::GAVE_WAY) {
            // On to what they did next, or to the newest aim.
            let next = match self.after_check.take() {
                Some(action) => {
                    self.roads.confirming = false;
                    self.execute(action)
                }
                None => self.check_aim(),
            };
            self.error = next.err().or(self.error.take());
            return;
        }
        let reply = match self.cache.apply_live(result) {
            Ok(reply) => {
                self.state_gen += 1;
                reply
            }
            Err(error) => {
                self.clear_feedback();
                self.error = Some(error);
                return;
            }
        };
        if let Some(action) = self.after_check.take() {
            self.roads.confirming = false;
            self.error = self.execute(action).err();
            return;
        }
        if let Some(reply) = reply {
            self.accept(reply);
        }
    }

    fn accept(&mut self, reply: Reply<'static>) {
        let added = matches!(reply, Reply::Road(_));
        self.publish_road |= match reply {
            Reply::SitePreview(mut preview) => {
                if self
                    .roads
                    .preview
                    .as_ref()
                    .is_none_or(|p| p.edit != preview.edit)
                {
                    self.error = self.check_aim().err();
                    return;
                }
                let latest = self.roads.preview.as_mut().unwrap();
                // An early refusal such as the settlement limit happens
                // before fitting. Keep the red shell visible in that case.
                if preview.plan.is_none() {
                    preview.plan = latest.plan.take();
                    preview.reserved = latest.reserved;
                }
                self.roads.preview = Some(preview);
                if std::mem::take(&mut self.roads.confirming) {
                    self.error = self.confirm().err();
                }
                return;
            }
            Reply::SendPreview(way) => {
                let aim = self.roads.send_preview.as_mut();
                match aim.filter(|p| p.way.resident == way.resident && p.way.to == way.to) {
                    Some(aim) => (aim.way, aim.found) = (*way, true),
                    None => self.error = self.check_aim().err(),
                }
                return;
            }
            Reply::PutPreview(landing) => {
                let aim = self.roads.put_preview.as_mut();
                match aim.filter(|p| (p.landing.kind, p.landing.at) == (landing.kind, landing.at)) {
                    Some(aim) => (aim.landing, aim.found) = (*landing, true),
                    None => self.error = self.check_aim().err(),
                }
                return;
            }
            Reply::GroupPreview(look) => {
                let aim = self.roads.group_preview.as_mut();
                match aim.filter(|p| p.look.people == look.people && p.look.order == look.order) {
                    Some(aim) => (aim.look, aim.found) = (*look, true),
                    None => self.error = self.check_aim().err(),
                }
                return;
            }
            Reply::RoadWidthPreview { id, width, refusal } => {
                let aim = self.roads.width_preview.as_mut();
                let Some(aim) = aim.filter(|p| p.id == id && p.width == width) else {
                    self.error = self.check_aim().err();
                    return;
                };
                aim.refusal = refusal;
                if std::mem::take(&mut self.roads.confirming) {
                    self.error = self.confirm().err();
                }
                return;
            }
            Reply::RoadPreview {
                points,
                width,
                deck,
                crossing,
                refusal,
            } => {
                let aimed = self.roads.road_preview.as_ref();
                if width != Some(self.roads.width)
                    || aimed.is_none_or(|p| p.points != points || Some(&p.deck) != deck.as_ref())
                {
                    self.error = self.check_aim().err();
                    return;
                }
                self.roads.road_preview = Some(RoadAim {
                    points,
                    deck: deck.unwrap_or_default(),
                    crossing,
                    refusal,
                });
                if std::mem::take(&mut self.roads.confirming) {
                    self.error = self.accept_point().err();
                }
                return;
            }
            Reply::WallPreview(preview) => {
                let aim = self.roads.wall_preview.as_mut();
                let Some(aim) = aim.filter(|p| p.preview.edit == preview.edit) else {
                    self.error = self.check_aim().err();
                    return;
                };
                aim.preview = *preview;
                if std::mem::take(&mut self.roads.confirming) {
                    self.error = self.accept_barrier().err();
                }
                return;
            }
            Reply::LayoutUndone {
                id,
                removed,
                remaining,
            } => {
                self.refresh_layout();
                if self
                    .roads
                    .selected
                    .as_ref()
                    .is_some_and(|id| !self.roads.lines.contains_key(id))
                {
                    self.roads.selected = None;
                }
                self.roads.undo_depth = remaining;
                self.roads.undone = Some(id);
                self.roads.vacancy = None;
                self.entrances_changed = true;
                self.removed = removed;
                true
            }
            Reply::SiteRefitted(fit) => {
                self.roads.last_refit = Some(fit);
                // The role may have changed, and with it what the door is for.
                self.entrances_changed = true;
                true
            }
            Reply::SiteConnected {
                id,
                connected,
                reaches,
            } => {
                self.roads.last_link = Some(LinkChange::Connected {
                    id,
                    connected,
                    reaches,
                });
                true
            }
            Reply::RoadWidth { id, width } => {
                self.roads.last_link = Some(LinkChange::Width { id, width });
                true
            }
            Reply::RoadPinned { id, pinned } => {
                self.roads.last_link = Some(LinkChange::Pinned { id, pinned });
                false
            }
            Reply::SiteMoved {
                id, center, dry, ..
            } => {
                self.roads.last_move = Some(SiteLocation { id, center, dry });
                self.roads.vacancy = None;
                true
            }
            Reply::SiteVacated { id, center } => {
                self.last_vacated = true;
                self.removed = vec![id.clone()];
                let dry = None;
                self.roads.vacancy = Some(SiteLocation { id, center, dry });
                self.entrances_changed = true;
                true
            }
            Reply::SitePlaced {
                id,
                center,
                role,
                dry,
                ..
            } => {
                if matches!(&self.roads.tool, Some(SiteTool::Place { id: held, .. }) if *held == id)
                {
                    self.roads.tool = Some(SiteTool::Place {
                        id: self.new_site_id(),
                        role,
                        square: true,
                        repeat: false,
                    });
                }
                self.roads.last_place = Some(Placement {
                    id,
                    center,
                    role,
                    dry,
                });
                self.roads.vacancy = None;
                self.entrances_changed = true;
                true
            }
            Reply::GateClosure(report) => {
                self.roads.last_edit = Some(report);
                false
            }
            Reply::Plots { added, removed } => {
                self.removed.clone_from(&removed);
                self.roads.last_wall = Some(WallChange { added, removed });
                false
            }
            Reply::Broken(broken) => {
                // No region changed under a prop: only the yards are anew.
                let yard = crate::dressing::is_prop(&broken.id);
                self.roads.last_break = Some(broken);
                yard
            }
            Reply::Repaired(repaired) => {
                let yard = crate::dressing::is_prop(&repaired.id);
                self.roads.last_repair = Some(repaired);
                yard
            }
            Reply::WorkOrdered(taken) => {
                self.roads.last_order = Some(taken);
                // The next one gets a name of its own.
                let next = self.new_site_id();
                if let Some(SiteTool::Place { id, .. }) = &mut self.roads.tool {
                    *id = next;
                }
                return;
            }
            Reply::WorkCancelled { order } => {
                let lost = self.cache.delivery().is_some_and(|t| t.came_for(&order));
                let lost = if lost { " · Its goods are lost" } else { "" };
                self.note = Some(format!("Work called off{lost}"));
                return;
            }
            Reply::Road(report) | Reply::RoadClosure(report) => {
                if added && report.stranded.is_empty() {
                    self.roads.draft = None;
                }
                self.roads.added = added && report.stranded.is_empty();
                self.roads.last_edit = Some(report);
                self.roads.added
            }
            _ => return,
        };
        self.refresh_layout();
        if self.roads.undone.is_none()
            && self
                .roads
                .last_edit
                .as_ref()
                .is_none_or(|edit| edit.stranded.is_empty())
        {
            self.roads.undo_depth = self.cache.worker.undos;
        }
    }
}

/// Whether somebody is far enough from where they were, or in or out since.
fn moved_on(from: &[Option<DVec3>], now: &[Option<DVec3>]) -> bool {
    from.iter().zip(now).any(|(from, now)| match (from, now) {
        (Some(a), Some(b)) => a.distance(*b) >= MOVED_ON,
        (a, b) => a.is_some() != b.is_some(),
    })
}

impl crate::motion::Footing for Cache {
    fn seat(&self, trip: &crate::Motion, next: usize, p: &mut DVec3, inset: f64) {
        // A planted foot may be just across an unloaded seam. In that case
        // use the actor page's halo rather than a different support rule.
        let at = p.xz();
        let grid = self
            .window
            .residents
            .get(&super::owner(self.side, at))
            .or_else(|| {
                self.window.residents.values().find(|r| {
                    let (origin, stride) = r.chunk.grid.extent();
                    (at - origin).min_element() >= 0.
                        && (at - origin).max_element() < (stride - 1) as f64
                })
            })
            .expect("actor page covers its feet");
        // A deck can cross a seam with only one of its ends loaded, so the
        // layout's own ground says what carries this leg.
        if next > 0
            && let Ok(nav) = self.worker.navigation()
            && let Some(ground) = &nav.laid.ground
        {
            let leg = [next - 1, next].map(|i| trip.points[i].xz());
            if ground.seat_foot(leg, trip.size.xz(), p, inset) {
                return;
            }
        }
        p.y = grid.chunk.grid.height(at);
        if let Some(ends) = &trip.between
            && let Ok(nav) = self.worker.navigation()
        {
            for id in ends {
                if let Some(e) = nav.paths.get(id)
                    && let Some(path) = &e.approach
                {
                    path.base.seat(e.line, p, inset);
                }
            }
        }
    }
}

pub(crate) enum Drawn {
    Site(String),
    Carrier(usize),
}

#[derive(Clone, Copy)]
pub(crate) struct PixelRay {
    raw: crate::geometry::Cast,
    depth: Option<f64>,
}

struct Near {
    id: usize,
    off: f64,
    at: DVec3,
}

fn depth(ray: crate::geometry::Cast, p: DVec3) -> f64 {
    (p - ray.start).dot(ray.delta) / ray.delta.length_squared()
}

pub(crate) fn sound_ray(
    mut ray: crate::geometry::Cast,
    model: &crate::geometry::Model,
    part: &str,
) -> Option<crate::geometry::Cast> {
    let until = model
        .spans
        .iter()
        .filter(|span| span.name == part)
        .flat_map(|span| &model.pieces[span.range.clone()])
        .filter_map(|(shape, _)| ray.contact(*shape))
        .min_by(f64::total_cmp)?;
    if until > ray.limit {
        return None;
    }
    ray.limit = (until - 0.01 / ray.delta.length()).max(0.);
    (!model
        .parts()
        .any(|(_, mut pieces)| pieces.any(|(s, _)| ray.contact(s).is_some())))
    .then_some(ray)
}

impl Cache {
    /// Only a contact the camera can actually see, never a hidden actor's
    /// current whereabouts. Uses the same land/solid occlusion as picking.
    pub(crate) fn sound_contact_seen(
        &self,
        camera: Camera,
        at: DVec3,
        model: &crate::geometry::Model,
        part: &str,
    ) -> bool {
        let on_screen = |at: DVec3| {
            let p = camera.project(at.as_vec3()).as_dvec2();
            p.min_element() >= 0.
                && p.x <= f64::from(camera.size[0])
                && p.y <= f64::from(camera.size[1])
        };
        if !on_screen(at) {
            return false;
        }
        // Physics aims at the nearest part bulk, which can fall in a join or
        // behind its hinge. Observe that named part's real solid surfaces,
        // never any other part or merely its site's centre.
        let surfaces = model
            .spans
            .iter()
            .filter(|s| s.name == part)
            .flat_map(|s| &model.pieces[s.range.clone()])
            .flat_map(|(s, _)| {
                std::array::from_fn::<_, 9, _>(|i| match s {
                    crate::geometry::Shape::Block { center, axes } => {
                        let p = if i == 0 {
                            *center
                        } else {
                            axes.iter().enumerate().fold(*center, |p, (j, a)| {
                                p + *a * if (i - 1) & (1 << j) == 0 { -0.99 } else { 0.99 }
                            })
                        };
                        p.as_dvec3()
                    }
                    crate::geometry::Shape::Triangle(p) => {
                        let c = (p[0] + p[1] + p[2]) / 3.;
                        (if i == 0 {
                            c
                        } else {
                            p[(i - 1) % 3] * 0.99 + c * 0.01
                        })
                        .as_dvec3()
                    }
                })
            });
        // Stop just before the struck surface, not before its site centre.
        // Every other solid, including another part of this same model, blocks.
        std::iter::once(at).chain(surfaces).any(|p| {
            if !on_screen(p) {
                return false;
            }
            let pixel = camera.project(p.as_vec3()).as_dvec2();
            let Some(ray) = sound_ray(self.land_ray(camera, pixel), model, part) else {
                return false;
            };
            let mut blocked = false;
            ray.sweep_sites(
                self.window.drawn().flat_map(super::Resident::sites),
                |_, _| blocked = true,
            );
            !blocked
        })
    }

    pub(crate) fn sound_model(&self, id: &str) -> Option<&std::sync::Arc<crate::geometry::Model>> {
        self.window
            .drawn()
            .find_map(|r| r.site(id))
            .map(|site| &site.model)
    }

    /// Same upstream rain cast against standing geometry as a rain sample.
    /// Camera cutaways never take physical shelter away.
    pub(crate) fn sound_shelter(&self, ground: DVec2) -> bool {
        let Some(mut y) = self.rest(ground).map(f64::from) else {
            return false;
        };
        // Only navigation's walkable road decks lift the listener. Roofs and
        // upper floors remain shelter, never a reason to stand outside.
        for deck in self.decks() {
            if let Some(s) = deck.station(ground) {
                y = y.max(deck.top(s));
            }
        }
        let at = DVec3::new(ground.x, y + 1., ground.y);
        let wind = self.environment.sample().wind.velocity / crate::environment::RAIN_FALL;
        let cast = crate::geometry::Cast::rain(at, DVec3::new(wind.x.into(), 0., wind.y.into()));
        let mut covered = false;
        cast.sweep_sites(
            self.window.drawn().flat_map(super::Resident::sites),
            |_, _| covered = true,
        );
        covered
            || self.worker.navigation().is_ok_and(|n| {
                n.laid.ground.as_ref().is_some_and(|ground| {
                    ground.grid.hit(cast).is_some()
                        || n.laid.decks.iter().any(|d| {
                            d.solids(ground, &n.laid.legs)
                                .into_iter()
                                .any(|s| cast.contact(s).is_some())
                        })
                })
            })
    }

    pub(crate) fn barriers(&self) -> impl Iterator<Item = (&String, &crate::PlacedSite)> {
        self.window
            .drawn()
            .flat_map(|r| &r.chunk.sites)
            .filter(|(_, site)| site.defence())
    }

    pub(crate) fn visible_model(&self, id: &str) -> Option<&crate::geometry::Model> {
        self.window
            .drawn()
            .find_map(|r| r.site(id))
            .filter(|s| s.door.is_some() || s.defence() || s.dressing().is_some())
            .map(|s| s.model.as_ref())
    }

    pub(crate) fn squared(&self, at: DVec2) -> Option<f64> {
        self.worker.navigation().ok()?.squared(at)
    }

    pub(crate) fn restood(&self, id: &str, at: DVec2) -> Option<f64> {
        let nav = self.worker.navigation().ok()?;
        nav.restood(id, self.loaded_site(id)?, at)
    }

    pub(crate) fn facing(&self, id: &str, door: Option<crate::Side>) -> Option<f64> {
        let site = self.loaded_site(id)?;
        let nav = self.worker.navigation().ok()?;
        nav.facing(site.center, door.or(site.door)?)
    }

    pub(crate) fn dropped_beside(&self, id: &str, part: &str) -> Vec<String> {
        let mut residents = self.window.residents.values();
        let Some(resident) = residents.find(|r| r.chunk.sites.contains_key(id)) else {
            return Vec::new();
        };
        let was = &resident.chunk.sites[id].plan;
        let mut now = was.clone();
        now.broken.push(part.into());
        crate::dressing::dropped(id, [was, &now], resident.props.iter())
    }

    pub(crate) fn loaded_site(&self, id: &str) -> Option<&crate::Site> {
        self.window
            .residents
            .values()
            .find_map(|r| r.site(id))
            .map(|s| &s.plan)
    }

    pub(crate) fn cache_id(&self) -> u64 {
        self.id
    }

    pub(crate) fn revision(&self) -> i64 {
        self.revision
    }

    pub(crate) fn layout_gen(&self) -> u64 {
        self.layout
    }

    pub(crate) fn published(&self) -> u64 {
        self.published
    }

    pub(crate) fn evicted(&self) -> u64 {
        self.evicted
    }

    pub(crate) fn now_stamp(&self) -> (u64, u64, u16) {
        let now = self.now();
        (now.tick, now.lived, now.minute)
    }

    pub(crate) fn pixel_ray(&self, camera: Camera, pixel: DVec2) -> PixelRay {
        let raw = camera.ray(pixel, self.window.bounds);
        let depth = self.ground_depth(raw);
        PixelRay { raw, depth }
    }

    fn land_ray_from(&self, hit: PixelRay) -> crate::geometry::Cast {
        let mut ray = hit.raw;
        if let Some(depth) = hit.depth {
            ray.limit = ray.limit.min(depth);
        }
        ray
    }

    pub(crate) fn ground_from(&self, hit: PixelRay) -> Option<DVec3> {
        let ray = hit.raw;
        if let Some(t) = hit.depth {
            return Some(ray.start + ray.delta * t);
        }
        let p = ray.start + ray.delta * (-ray.start.y / ray.delta.y);
        let key = super::owner(self.side, p.xz());
        (super::check_point(self.side, p.xz()).is_ok() && self.window.draws(key))
            .then_some(DVec3::new(p.x, 0., p.z))
    }

    pub(crate) fn pick_site_from(&self, hit: PixelRay, cutaway: Option<&str>) -> Option<String> {
        self.site_before(self.land_ray_from(hit), cutaway)
    }

    pub(crate) fn pick_from(
        &self,
        camera: Camera,
        pixel: DVec2,
        hit: PixelRay,
        cutaway: Option<&str>,
    ) -> Option<Drawn> {
        let mut ray = self.land_ray_from(hit);
        let body = (self.carriers_by(camera, pixel))
            .filter(|c| c.off <= 0.5 * crate::traffic::LOADED_WIDTH)
            .map(|c| (depth(ray, c.at), c.id))
            .filter(|c| c.0 < ray.limit)
            .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        if let Some((depth, _)) = body {
            ray.limit = depth;
        }
        (self.site_before(ray, cutaway).map(Drawn::Site)).or(body.map(|c| Drawn::Carrier(c.1)))
    }

    /// The carrier drawn nearest a pixel that nothing stands on, if they are
    /// close to it and the land and buildings leave that side of them in view.
    pub(crate) fn carrier_near(
        &self,
        camera: Camera,
        pixel: DVec2,
        cutaway: Option<&str>,
    ) -> Option<usize> {
        let reach = (12. * f64::from(camera.span) / f64::from(camera.size[0])).max(0.9);
        let mut near: Vec<_> = (self.carriers_by(camera, pixel))
            .filter(|c| c.off <= reach)
            .collect();
        near.sort_by(|a, b| a.off.total_cmp(&b.off).then(a.id.cmp(&b.id)));
        let seen = |c: &Near| {
            let mut ray = self.land_ray(camera, camera.project(c.at.as_vec3()).as_dvec2());
            let depth = depth(ray, c.at);
            let clear = depth < ray.limit;
            ray.limit = ray.limit.min(depth);
            clear && self.site_before(ray, cutaway).is_none()
        };
        near.into_iter().find(seen).map(|c| c.id)
    }

    /// The body of each carrier in view, and the cart of each who pulls one,
    /// at its point nearest a pixel.
    fn carriers_by(&self, camera: Camera, pixel: DVec2) -> impl Iterator<Item = Near> {
        let metre = f64::from(camera.size[0]) / f64::from(camera.span);
        let on = move |p: DVec3| camera.project(p.as_vec3()).as_dvec2();
        let up = DVec3::Y * 0.5 * (crate::traffic::BODY.y - crate::traffic::LOADED_WIDTH);
        (self.delivery().into_iter())
            .flat_map(|t| t.figures())
            .flat_map(move |(id, p, rear)| {
                let parts = [Some((p - up, p + up)), rear.map(|rear| (p, rear))];
                parts.into_iter().flatten().map(move |(from, to)| {
                    let (a, b) = (on(from), on(to));
                    let along = (pixel - a).dot(b - a) / (b - a).length_squared().max(1e-9);
                    let along = along.clamp(0., 1.);
                    Near {
                        id,
                        off: pixel.distance(a.lerp(b, along)) / metre,
                        at: from.lerp(to, along),
                    }
                })
            })
    }

    /// The ray through a pixel as far as the drawn land.
    fn land_ray(&self, camera: Camera, pixel: DVec2) -> crate::geometry::Cast {
        self.land_ray_from(self.pixel_ray(camera, pixel))
    }

    fn site_before(&self, ray: crate::geometry::Cast, cutaway: Option<&str>) -> Option<String> {
        let sites = self.window.drawn().flat_map(super::Resident::sites);
        crate::render::pick_sites(sites, ray, cutaway).map(|(id, _)| id)
    }

    /// The drawn ground under a pixel, by the resident pick's rule: the
    /// relief the ray meets first, else the level datum, which lattices
    /// leave to the plane y = 0. Only a drawn page answers; elsewhere
    /// there is no point rather than a guessed one.
    pub(crate) fn ground_pick(&self, camera: Camera, pixel: DVec2) -> Option<DVec3> {
        self.ground_from(self.pixel_ray(camera, pixel))
    }

    fn ground_depth(&self, ray: crate::geometry::Cast) -> Option<f64> {
        self.window
            .drawn()
            .filter_map(|r| r.chunk.grid.hit(ray).map(|(t, ..)| t))
            .min_by(f64::total_cmp)
    }

    pub(crate) fn delivery(&self) -> Option<&Traffic> {
        match self.trial()? {
            Trial::Traffic(t) => Some(t),
            Trial::Solo(_) => None,
        }
    }

    /// The delivery, unless all that goes on is people out on the ground.
    pub(crate) fn hauling(&self) -> Option<&Traffic> {
        self.delivery().filter(|t| !t.crews().is_empty())
    }

    pub(crate) fn prepare_frame(&self, frame: &mut Frame, camera: Camera) {
        frame.prepare(self.environment.sample());
        if let Some(t) = self.delivery() {
            // Coverage guarantees all on-camera pages. A distant pin can
            // still be in flight; never wait for it to present this view.
            t.poses_on(
                |p| {
                    self.window
                        .residents
                        .get(&super::owner(self.side, p.xz()))
                        .map(|_| self)
                },
                |who| self.people.get(who).is_some_and(|p| p.hurt > 0),
                frame,
                camera,
                self.window.bounds[0],
            );
        }
        self.show_harm(frame);
    }

    pub(crate) fn on_deck(&self, p: DVec2) -> bool {
        self.decks().iter().any(|d| {
            d.station(p)
                .is_some_and(|s| (0.4..=0.6).contains(&(s / d.len())))
        })
    }

    pub(crate) fn side(&self) -> i32 {
        self.side
    }

    pub(crate) fn overview(&self) -> &super::Overview {
        &self.overview
    }

    pub(crate) fn holds(&self, at: [f32; 2]) -> bool {
        super::check_point(self.side, glam::Vec2::from(at).as_dvec2()).is_ok()
    }

    pub(crate) fn rest(&self, at: DVec2) -> Option<f32> {
        Some(self.grid(at).ok()?.1.height(at) as f32)
    }

    pub(crate) fn decks(&self) -> &[crate::terrain::Deck] {
        let nav = self.worker.navigation.as_ref();
        nav.map_or(&[], |nav| nav.laid.decks())
    }

    pub(crate) fn scene(&self) -> &impl Scene {
        &self.window
    }

    pub(crate) fn fixed_geometry_bytes(&self) -> u64 {
        self.window.fixed.iter().map(Page::bytes).sum()
    }

    /// The request includes a prefetch margin. Crossing a cell edge need
    /// not hold the image while the far strip loads, provided no missing
    /// parcel can contribute geometry or cast a shadow in this view.
    pub(crate) fn follow(
        &mut self,
        renderer: &Renderer,
        mut camera: Camera,
        ahead: Camera,
        previous: Option<&Status>,
        region_bytes: Option<&mut u64>,
    ) -> Result<(Status, Option<Camera>), String> {
        let at = DVec2::from(camera.target.map(f64::from));
        // Coverage follows the light that draws this frame. A below-datum
        // receiver or a low sun can extend the shadow footprint. Trim
        // speculative prefetch, never coverage or the two-ring limit.
        let sun = self.environment.sample().light.direction;
        let area = super::Area::view(camera, &self.window, sun);
        let reach = DVec2::splat(super::Area::limit(camera, &self.window));
        let limit = super::Area::around(at, [reach; 2]);
        let prefetch = area.grow(8.).within(limit);
        let mut pins = self.pin_keys(self.delivery().map_or_else(Vec::new, Traffic::actor_pins))?;
        if let Some(board) = self.delivery().and_then(|t| t.supply.as_ref()) {
            // A working station can have no carrier nearby. Pin the building
            // owner, not its door, until the batch releases its output.
            let nav = self.worker.navigation()?;
            for job in board.production.iter().filter(|job| job.batch.is_some()) {
                pins.insert(nav.paths[&job.process.site].owner);
            }
        }
        let ahead = (ahead != camera).then(|| super::Area::view(ahead, &self.window, sun));
        self.focus(at, pins, prefetch, ahead)?;
        self.pump(Some(renderer), region_bytes)?;
        let missing: Vec<_> = self.missing().collect();
        let covered = missing.iter().all(|&key| !area.holds(self.side, key));
        self.show(area);
        let shown = if covered {
            camera.target_y = self.grid(at)?.1.height(at) as f32;
            Some(camera)
        } else {
            None
        };
        let gpu_bytes = self.window.bytes();
        Ok((
            Status {
                cache: self.id,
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
