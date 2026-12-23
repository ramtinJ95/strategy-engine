//! Authored support is independent of incidental contact. Each fixture
//! slot emits one rigid section, identified by (site, slot), not its range.
use super::{Model, TIMBER};
use crate::{
    Part, PlacedSite, Reply, Session, Site, Trial, World,
    fingerprint::{Canonical, Section},
    support::{Link, standing},
};
use arrayvec::ArrayVec;
use glam::Vec3;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

const MAX_GROUPS: usize = u32::BITS as usize;
const FAN: usize = 4;
// Per block: five 64-byte IDs, six numbers at 32 bytes each, and 512
// bytes for keys, punctuation and whitespace. Total: 32 × 1 KiB.
const MAX_BYTES: usize = MAX_GROUPS * ((1 + FAN) * crate::MAX_ID_LEN + 6 * 32 + 512);

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SupportGroup {
    pub id: String,
    pub root: bool,
    pub parents: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum SupportState {
    Attached,
    Removed,
    Settled {
        center: [f32; 3],
        on: Option<String>,
    },
}

impl SupportState {
    fn attached(&self) -> bool {
        matches!(self, Self::Attached)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SupportSlot {
    #[serde(flatten)]
    pub group: SupportGroup,
    #[serde(skip_serializing_if = "SupportState::attached")]
    pub state: SupportState,
    #[serde(skip)]
    center: Vec3,
    #[serde(skip)]
    size: Vec3,
    #[serde(skip)]
    parents: u32,
}

impl SupportSlot {
    fn position(&self) -> Option<Vec3> {
        match self.state {
            SupportState::Attached => Some(self.center),
            SupportState::Removed => None,
            SupportState::Settled { center, .. } => Some(center.into()),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Member {
    group: SupportGroup,
    center: [f32; 3],
    size: [f32; 3],
}

impl Model {
    // One explicit root, never a falling block. Its fingerprint uses the
    // fitted section's extent; its solids remain the actual kit pieces.
    fn attach_roof(&mut self) -> Result<(), &'static str> {
        let roof = self
            .sections
            .last()
            .filter(|s| s.part == Part::Roof)
            .ok_or("support fixture requires a fitted roof")?;
        let [lo, hi] = Self::extent(self.pieces[roof.range.clone()].iter().map(|p| p.0));
        self.slots = Box::new([SupportSlot {
            group: SupportGroup {
                id: "roof".into(),
                root: true,
                parents: vec![],
            },
            center: ((lo + hi) * 0.5).as_vec3(),
            size: (hi - lo).as_vec3(),
            parents: 0,
            state: SupportState::Attached,
        }]);
        Ok(())
    }

    fn without_roof(&self, slots: Box<[SupportSlot]>) -> Self {
        // The entire terminal section goes, including gables and upper
        // chimney. Nothing retained needs to know which slot was lost.
        let mut model = Self {
            slots,
            ..Self::default()
        };
        let (roof, body) = self.sections.split_last().unwrap();
        for s in body {
            model.section(s.part, |m| {
                m.pieces.extend_from_slice(&self.pieces[s.range.clone()])
            });
        }
        // The body keeps its pieces in place, so its part placements and
        // rotors keep their ranges and stay instanced.
        debug_assert_eq!(model.pieces.len(), roof.range.start);
        let cut = roof.range.start;
        model.placements = (self.placements.iter())
            .filter(|p| p.pieces.end <= cut)
            .cloned()
            .collect();
        model.rotors = (self.rotors.iter())
            .filter(|r| r.pieces.end <= cut)
            .cloned()
            .collect();
        model.bounds = Self::extent(model.pieces.iter().map(|p| p.0));
        model
    }

    fn rig(blocks: Vec<Member>) -> Result<Self, String> {
        if blocks.len() > MAX_GROUPS {
            return Err(format!("at most {MAX_GROUPS} support groups"));
        }
        let mut pending = BTreeMap::new();
        let mut children = BTreeMap::<_, Vec<_>>::new();
        let mut ready = BTreeSet::new();
        for mut block in blocks {
            let g = &mut block.group;
            crate::validate_id(&g.id)?;
            if pending.contains_key(&g.id) {
                return Err("duplicate support id".into());
            }
            if g.parents.len() > FAN {
                return Err(format!("support fan-in exceeds {FAN}"));
            }
            g.parents.sort();
            if g.parents.windows(2).any(|p| p[0] == p[1]) {
                return Err("duplicate support edge".into());
            }
            if g.parents.is_empty() {
                ready.insert(g.id.clone());
            }
            for parent in &g.parents {
                if parent == &g.id {
                    return Err("support self-edge".into());
                }
                let out = children.entry(parent.clone()).or_default();
                out.push(g.id.clone());
                if out.len() > FAN {
                    return Err(format!("support fan-out exceeds {FAN}"));
                }
            }
            pending.insert(g.id.clone(), block);
        }
        if children.keys().any(|id| !pending.contains_key(id)) {
            return Err("dangling support edge".into());
        }
        if !pending.values().any(|b| b.group.root) {
            return Err("support graph needs a root".into());
        }
        if ready.iter().any(|id| !pending[id].group.root) {
            return Err("unrooted group without parents".into());
        }

        // Kahn's algorithm: take the smallest available slot, never file order.
        let mut slots = Vec::new();
        let mut bits = BTreeMap::new();
        while let Some(id) = ready.pop_first() {
            let block = pending.remove(&id).unwrap();
            let (c, size) = (Vec3::from(block.center), Vec3::from(block.size));
            if size.min_element() < 0.1
                || (c.abs() + size * 0.5).max_element() > 8.
                || c.y < size.y * 0.5
            {
                return Err("support fixture block outside test rig or too small".into());
            }
            let parents = block
                .group
                .parents
                .iter()
                .fold(0, |mask, id| mask | bits[id]);
            bits.insert(id.clone(), 1u32 << slots.len());
            slots.push(SupportSlot {
                group: block.group,
                center: c,
                size,
                parents,
                state: SupportState::Attached,
            });
            for child in children.remove(&id).unwrap_or_default() {
                let parents = &pending[&child].group.parents;
                if parents.iter().all(|p| !pending.contains_key(p)) {
                    ready.insert(child);
                }
            }
        }
        if !pending.is_empty() {
            return Err("support cycle".into());
        }
        Ok(Self::assemble(slots.into_boxed_slice()))
    }

    fn assemble(slots: Box<[SupportSlot]>) -> Self {
        let mut model = Model::default();
        for slot in &slots {
            if let Some(center) = slot.position() {
                model.section(Part::Wall, |m| m.block(center, slot.size, TIMBER));
            }
        }
        model.slots = slots;
        if !model.pieces.is_empty() {
            model.bounds = Model::extent(model.pieces.iter().map(|p| p.0));
        }
        model
    }

    // The kits' support rule. A resting block can catch a fall but is no
    // longer a parent in the authored graph.
    fn loss(&self, id: &str) -> Result<(usize, ArrayVec<usize, MAX_GROUPS>), &'static str> {
        let target = (self.slots.iter())
            .position(|s| s.group.id == id)
            .ok_or("unknown support group")?;
        if !self.slots[target].state.attached() {
            return Err("support group is no longer attached");
        }
        let links: ArrayVec<Link, MAX_GROUPS> = (self.slots.iter())
            .map(|s| Link {
                root: s.group.root,
                on: s.parents,
                needs: 1,
            })
            .collect();
        let attached = |i: &usize| *i != target && self.slots[*i].state.attached();
        let slots = 0..self.slots.len();
        let gone = (slots.clone().filter(|i| !attached(i))).fold(0, |mask, i| mask | 1 << i);
        let up = standing(&links, gone);
        let falling = slots.filter(|i| attached(i) && up & (1 << i) == 0);
        Ok((target, falling.collect()))
    }

    // With no rotation the downward swept box only needs one XZ test
    // per surviving block. Side contact has zero area and cannot catch it.
    fn settle(
        &self,
        falling: usize,
        removed: usize,
        trial: Option<&Trial>,
    ) -> Result<SupportState, &'static str> {
        let beam = &self.slots[falling];
        let start = beam.center.as_dvec3();
        let half = beam.size.as_dvec3() * 0.5;
        let mut floor = 0.;
        let mut on: Option<&str> = None;
        for (i, other) in self.slots.iter().enumerate() {
            if i == falling || i == removed {
                continue;
            }
            let Some(center) = other.position() else {
                continue;
            };
            let p = center.as_dvec3();
            let d = (p - start).abs();
            let ext = other.size.as_dvec3() * 0.5;
            if d.x >= ext.x + half.x || d.z >= ext.z + half.z {
                continue;
            }
            if d.y < ext.y + half.y {
                return Err("fall starts inside another block");
            }
            if p.y > start.y {
                continue;
            }
            let top = p.y + ext.y;
            let name = other.group.id.as_str();
            if top > floor || (top == floor && on.is_some_and(|id| name < id)) {
                floor = top;
                on = Some(name);
            }
        }
        if let Some(Trial::Solo(m)) = trial {
            let r = m.size * 0.5;
            let d = (m.position - start).abs();
            if d.x < r.x + half.x
                && d.z < r.z + half.z
                && m.position.y + r.y > floor
                && m.position.y - r.y < start.y + half.y
            {
                return Err("support fall is occupied");
            }
        }
        // Round toward the clear side of a non-representable contact.
        let y = floor + half.y;
        let mut center = beam.center;
        center.y = y as f32;
        if f64::from(center.y) < y {
            center.y = center.y.next_up();
        }
        Ok(SupportState::Settled {
            center: center.into(),
            on: on.map(str::to_owned),
        })
    }
}

impl Session {
    pub fn load_support_fixture_file(&mut self, path: &std::path::Path) -> Result<(), String> {
        let source = crate::scenario::read_regular(path, "support fixture", MAX_BYTES as u64)?;
        self.load_support_fixture(&source)
    }

    /// Replace the session with an isolated test rig. The fixture file,
    /// not the parcel in inspect, is the source for replay.
    pub fn load_support_fixture(&mut self, source: &str) -> Result<(), String> {
        if source.len() > MAX_BYTES {
            return Err(format!("support fixture exceeds {MAX_BYTES} bytes"));
        }
        let mut world = World::default();
        let rig = if source.trim_start().starts_with('{') {
            // An existing Site, not a plan extension or a magic block ID.
            let site: Site = serde_json::from_str(source).map_err(|e| e.to_string())?;
            if !site.construction.is_some_and(|c| {
                matches!(
                    c.archetype,
                    crate::Archetype::House
                        | crate::Archetype::Watermill
                        | crate::Archetype::Bakery
                )
            }) || site.landmark.is_some()
            {
                return Err(
                    "support fixture requires a fitted house, watermill or bakery without a landmark"
                        .into(),
                );
            }
            if site.size.max_element() > 16. {
                return Err("house outside support fixture".into());
            }
            let mut placed = world.prepare_site("rig", site)?;
            let model = std::sync::Arc::get_mut(&mut placed.model).unwrap();
            if model.bounds.iter().any(|p| p.abs().max_element() > 8.) {
                return Err("house outside support fixture".into());
            }
            model.attach_roof()?;
            placed
        } else {
            let blocks = serde_json::from_str(source).map_err(|e| e.to_string())?;
            PlacedSite {
                plan: Site::new([0.; 2], [16.; 2], None),
                model: Model::rig(blocks)?.into(),
                support: None,
            }
        };
        world.sites.insert("rig".into(), rig);
        self.world = world;
        self.clear_wear();
        self.end_trial();
        Ok(())
    }
}

impl World {
    pub(crate) fn damaged_rig(&self) -> Option<&[SupportSlot]> {
        let slots = &self.sites.get("rig")?.model.slots;
        slots
            .iter()
            .any(|slot| !slot.state.attached())
            .then_some(slots)
    }

    pub(crate) fn support_section(&self) -> Option<Section> {
        let slots = self.damaged_rig()?;
        let mut out = Section::new("support");
        "rig".feed(&mut out);
        slots.len().feed(&mut out);
        for slot in slots {
            slot.group.id.feed(&mut out);
            slot.group.root.feed(&mut out);
            slot.group.parents.as_slice().feed(&mut out);
            slot.center.to_array().feed(&mut out);
            slot.size.to_array().feed(&mut out);
            match &slot.state {
                SupportState::Attached => 0u8.feed(&mut out),
                SupportState::Removed => 1u8.feed(&mut out),
                SupportState::Settled { center, on } => {
                    2u8.feed(&mut out);
                    center.feed(&mut out);
                    on.feed(&mut out);
                }
            }
        }
        Some(out)
    }

    fn rig(&self, site: &str) -> Result<(&str, &Model), &'static str> {
        self.sites
            .get_key_value(site)
            .filter(|(_, s)| !s.model.slots.is_empty())
            .map(|(key, s)| (key.as_str(), s.model.as_ref()))
            .ok_or("site has no authored support groups")
    }

    pub(crate) fn support(&self, site: &str, without: Option<&str>) -> Result<Reply<'_>, String> {
        let (site, rig) = self.rig(site)?;
        let mut unsupported = Vec::new();
        if let Some(id) = without {
            for i in rig.loss(id)?.1 {
                unsupported.push(rig.slots[i].group.id.as_str());
            }
        }
        Ok(Reply::Support {
            site,
            groups: &rig.slots,
            unsupported,
            digest: self.support_section().map(Section::finish),
        })
    }
}

impl Session {
    /// Fixture edit, deliberately not a recordable Command or a plan change.
    pub fn remove_support(&mut self, site: &str, id: &str) -> Result<Reply<'_>, String> {
        if self.recorder.is_some() {
            return Err("remove_support requires an unrecorded support fixture".into());
        }
        let (_, rig) = self.world.rig(site)?;
        let (removed, falling) = rig.loss(id)?;
        let fall = match falling.as_slice() {
            [] => None,
            [i] => Some(*i),
            _ => return Err("cannot settle multiple support groups".into()),
        };
        for s in &rig.slots {
            if let SupportState::Settled { on: Some(base), .. } = &s.state
                && (base == id || fall.is_some_and(|i| rig.slots[i].group.id == *base))
            {
                return Err("cannot wake a settled support group".into());
            }
        }
        let rest = fall
            .map(|i| rig.settle(i, removed, self.trial.as_ref()))
            .transpose()?;
        if self.trial.is_some() {
            return Err("remove_support requires no active trial".into());
        }

        let mut slots = rig.slots.clone();
        slots[removed].state = SupportState::Removed;
        if let Some((i, state)) = fall.zip(rest) {
            slots[i].state = state;
        }
        let placed = self.world.sites.get_mut(site).unwrap();
        placed.model = if placed.construction.is_some() {
            placed.model.without_roof(slots)
        } else {
            Model::assemble(slots)
        }
        .into();
        let rig = &placed.model;
        Ok(Reply::SupportRemoved {
            site: "rig",
            slot: &rig.slots[removed].group.id,
            settled: fall.map(|i| &rig.slots[i]),
        })
    }
}

#[test]
fn roof_loss_keeps_only_the_body_ranges_and_bounds() {
    let mut s = Session::default();
    s.load_support_fixture(include_str!("../../scenes/support-roof.json"))
        .unwrap();
    let whole = s.world.sites["rig"].model.clone();
    s.remove_support("rig", "roof").unwrap();
    let body = s.world.sites["rig"].model.clone();
    let (roof, kept) = whole.sections.split_last().unwrap();
    assert_eq!(roof.part, Part::Roof);
    assert_eq!(body.sections, kept);
    assert_eq!(body.pieces, whole.pieces[..roof.range.start]);
    // The windows and entrance stay part placements; the chimney goes.
    let (kept, lost): (Vec<_>, Vec<_>) =
        (whole.placements.iter().cloned()).partition(|p| p.pieces.end <= roof.range.start);
    assert!(kept.len() > 1 && !lost.is_empty());
    assert_eq!(body.placements, kept);
    // Chimney cap: 3 m wall + 2.5 m rise + 85 cm + 8 cm half-height.
    assert!((whole.bounds[1].y - 6.43).abs() < 1e-6);
    assert!((body.bounds[1].y - 3.).abs() < 1e-6);
    // East eave: 3.5 + .03 plate + .25 lip. Sill: 3.5 - .08 + .36/2.
    assert!((whole.bounds[1].x - 3.78).abs() < 1e-6);
    assert!((body.bounds[1].x - 3.60).abs() < 1e-6);
    s.remove_support("rig", "roof").unwrap_err();
    assert!(std::sync::Arc::ptr_eq(&body, &s.world.sites["rig"].model));
}

#[test]
fn loss_replaces_ranges_and_bounds_only_on_success() {
    let mut s = Session::default();
    s.load_support_fixture(
        r#"[
        {"group":{"id":"a","root":true,"parents":[]},"center":[0,1,0],"size":[1,2,1]},
        {"group":{"id":"b","root":false,"parents":["a"]},"center":[0,2.5,0],"size":[4,1,1]}
    ]"#,
    )
    .unwrap();
    let original = s.world.sites["rig"].model.clone();
    s.remove_support("rig", "a").unwrap();
    let after = s.world.sites["rig"].model.clone();
    assert_eq!(original.bounds[1].y, 3.);
    assert_eq!((after.bounds[0].y, after.bounds[1].y), (0., 1.));
    assert_eq!((after.pieces.len(), after.sections.len()), (1, 1));
    assert_eq!(after.sections[0].range, 0..1);
    s.remove_support("rig", "b").unwrap_err();
    assert!(std::sync::Arc::ptr_eq(&after, &s.world.sites["rig"].model));
}
