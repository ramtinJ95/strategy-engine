//! Fingerprint v2. A fixed schema, not a serialization of protocol replies.
//! Field order, section names/order and variant tags are part of the version.
//! Variable lengths and indices are u64 LE. Float bytes include the sign of zero.
#[cfg(test)]
pub(crate) mod tests;

use crate::{
    Archetype, Bank, Bay, Construction, CrownClearance, Finish, Hit, Hydrology, Landmark,
    NorthSouthBank, Part, PlacedSite, Prop, Relief, Road, Roof, Side, Site, Span, SpanOrientation,
    Spillway, Terrace, World, spatial::Bounds,
};
use glam::{DVec2, DVec3};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, sync::Arc};

pub(crate) const VERSION: u32 = 2;

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct Fingerprint {
    pub version: u32,
    pub tick: u64,
    pub sections: BTreeMap<&'static str, String>,
    pub combined: String,
}

pub(crate) struct Section(&'static str, Sha256);

impl Canonical for crate::Bench {
    fn feed(&self, out: &mut Section) {
        "bench.v1".feed(out);
        self.min.feed(out);
        self.max.feed(out);
        if let Some(r) = self.incline {
            "incline.v1".feed(out);
            r.inland.feed(out);
            r.ends.feed(out);
            r.heights.feed(out);
            if let Some(s) = r.step {
                "step.v1".feed(out);
                s.foot.feed(out);
                s.brow.feed(out);
                s.wall.name().feed(out);
            }
        }
        if let Some([min, max]) = self.landing {
            "landing.v1".feed(out);
            min.feed(out);
            max.feed(out);
        }
    }
}

impl Section {
    pub fn new(name: &'static str) -> Self {
        let mut section = Self(
            name,
            Sha256::new_with_prefix(b"strategy-engine/fingerprint\0"),
        );
        VERSION.feed(&mut section);
        name.feed(&mut section);
        section
    }

    pub fn plan(world: &World) -> Self {
        Self::plan_with_sites(
            world,
            world.sites.iter().map(|(id, site)| (id, &site.plan)),
            world.environment.weather,
            world.relief.as_ref().and_then(|field| field.bench),
            &world.props,
        )
    }

    pub fn resolved_plan(plan: &crate::Plan) -> Self {
        Self::plan_with_sites(
            plan,
            plan.sites.iter(),
            plan.environment.weather,
            plan.bench,
            &plan.props,
        )
    }

    fn plan_with_sites<'a>(
        plan: &impl Canonical,
        sites: impl Iterator<Item = (&'a String, &'a Site)>,
        weather: Option<crate::Weather>,
        bench: Option<crate::Bench>,
        props: &crate::dressing::Damage,
    ) -> Self {
        let mut section = Self::new("plan");
        plan.feed(&mut section);
        // Length-framed pairs in site ID order. A dot cannot occur in a
        // site ID, so the framed weather label cannot start another pair.
        for (id, site) in sites {
            if let Some(level) = &site.level {
                id.feed(&mut section);
                level.feed(&mut section);
            }
            if site.turn != 0. {
                id.feed(&mut section);
                "turn.v1".feed(&mut section);
                site.turn.feed(&mut section);
            }
            if let Some(role) = site.role {
                id.feed(&mut section);
                "role.v1".feed(&mut section);
                role.id().feed(&mut section);
            }
            if site.gate_closed() {
                id.feed(&mut section);
                "gate.closed".feed(&mut section);
            }
            if !site.broken.is_empty() {
                id.feed(&mut section);
                "broken".feed(&mut section);
                site.broken.as_slice().feed(&mut section);
            }
            // The kit resolves each wheel and its race; a kit change must
            // move the plan even though the authored plan is the same.
            if let Some(rotor) = site.rotor() {
                id.feed(&mut section);
                "rotor.v1".feed(&mut section);
                rotor.feed(&mut section);
            }
        }
        for (id, broken) in props {
            id.feed(&mut section);
            "broken".feed(&mut section);
            broken.as_slice().feed(&mut section);
        }
        if let Some(weather) = weather {
            "weather.v1".feed(&mut section);
            weather.feed(&mut section);
        }
        if let Some(bench) = bench {
            bench.feed(&mut section);
        }
        section
    }

    /// The resolved wheel and race of one site, for identities that must
    /// change with the kit.
    pub(crate) fn rotor(site: &Site) -> Option<String> {
        let mut section = Self::new("rotor");
        site.rotor()?.feed(&mut section);
        Some(section.finish())
    }

    pub fn build() -> std::io::Result<String> {
        Self::new("build").file(std::fs::File::open(std::env::current_exe()?)?)
    }

    pub fn blob(&mut self, bytes: &[u8]) {
        bytes.len().feed(self);
        self.1.update(bytes);
    }

    /// A single byte string, streamed rather than loaded into memory.
    pub fn file(self, file: std::fs::File) -> std::io::Result<String> {
        let length = file.metadata()?.len();
        self.stream(file, length)
    }

    fn stream(mut self, source: impl std::io::Read, length: u64) -> std::io::Result<String> {
        use std::io::Read;
        length.feed(&mut self);
        let mut reader = source.take(length + 1);
        let mut buf = [0; 16384];
        loop {
            let n = reader.read(&mut buf)?;
            if n == 0 {
                break;
            }
            self.1.update(&buf[..n]);
        }
        if reader.limit() != 1 {
            return Err(std::io::Error::other("file length changed while hashing"));
        }
        Ok(self.finish())
    }

    pub fn finish(self) -> String {
        use std::fmt::Write;
        let mut out = String::with_capacity(64);
        for byte in self.1.finalize() {
            write!(out, "{byte:02x}").unwrap();
        }
        out
    }
}

impl Fingerprint {
    /// Hash the combined domain (prefix, version, "combined"), then each name and 64-character hex digest in order: plan, initializer, clock (includes tick), residents, lanes, supply, production, work, custody, and people where the walkers are somebody.
    pub(crate) fn new(tick: u64, plan: String, parts: impl IntoIterator<Item = Section>) -> Self {
        let mut combined = Section::new("combined");
        let mut sections = BTreeMap::new();
        // An immutable package can supply the plan digest computed at import.
        let digests = parts.into_iter().map(|part| (part.0, part.finish()));
        for (name, digest) in std::iter::once(("plan", plan)).chain(digests) {
            debug_assert!(!sections.contains_key(name), "duplicate section: {name}");
            name.feed(&mut combined);
            digest.feed(&mut combined);
            sections.insert(name, digest);
        }
        Self {
            version: VERSION,
            tick,
            sections,
            combined: combined.finish(),
        }
    }
}

pub(crate) trait Canonical {
    fn feed(&self, out: &mut Section);
}

// Destructure without a rest pattern: each new field needs an explicit decision.
macro_rules! record {
    ($ty:ty: $($field:ident),+ $(; skip $($skip:ident),+)?) => {
        impl $crate::fingerprint::Canonical for $ty {
            fn feed(&self, out: &mut $crate::fingerprint::Section) {
                let Self { $($field,)+ $($($skip: _,)+)? } = self;
                $($field.feed(out);)+
            }
        }
    };
}
pub(crate) use record;

macro_rules! tags {
    ($ty:ty { $($variant:ident = $tag:literal),+ }) => {
        impl Canonical for $ty {
            fn feed(&self, out: &mut Section) {
                let tag: u8 = match self { $(Self::$variant => $tag,)+ };
                tag.feed(out);
            }
        }
    };
}
pub(crate) use tags;

macro_rules! numbers {
    ($($ty:ty),+) => {$(
        impl Canonical for $ty {
            fn feed(&self, out: &mut Section) {
                out.1.update(self.to_le_bytes());
            }
        }
    )+};
}
numbers!(u8, u16, u32, u64, i16, i32, f32, f64);

impl Canonical for usize {
    fn feed(&self, out: &mut Section) {
        (*self as u64).feed(out);
    }
}

impl Canonical for bool {
    fn feed(&self, out: &mut Section) {
        u8::from(*self).feed(out);
    }
}

impl Canonical for str {
    fn feed(&self, out: &mut Section) {
        self.len().feed(out);
        out.1.update(self.as_bytes());
    }
}

impl Canonical for String {
    fn feed(&self, out: &mut Section) {
        self.as_str().feed(out);
    }
}

impl<T: Canonical, const N: usize> Canonical for [T; N] {
    fn feed(&self, out: &mut Section) {
        self.as_slice().feed(out);
    }
}

impl<T: Canonical> Canonical for Option<T> {
    fn feed(&self, out: &mut Section) {
        self.is_some().feed(out);
        if let Some(value) = self {
            value.feed(out);
        }
    }
}

impl<T: Canonical> Canonical for Box<T> {
    fn feed(&self, out: &mut Section) {
        (**self).feed(out);
    }
}

impl<T: Canonical> Canonical for Arc<T> {
    fn feed(&self, out: &mut Section) {
        (**self).feed(out);
    }
}

impl<T: Canonical> Canonical for [T] {
    fn feed(&self, out: &mut Section) {
        self.len().feed(out);
        for value in self {
            value.feed(out);
        }
    }
}

impl<T: Canonical> Canonical for BTreeMap<String, T> {
    fn feed(&self, out: &mut Section) {
        self.len().feed(out);
        for (id, value) in self {
            id.feed(out);
            value.feed(out);
        }
    }
}

impl Canonical for DVec2 {
    fn feed(&self, out: &mut Section) {
        self.to_array().feed(out);
    }
}

impl Canonical for DVec3 {
    fn feed(&self, out: &mut Section) {
        self.to_array().feed(out);
    }
}

// A resolved input hashes like its assembled world: the wrappers for spans,
// relief and placed sites feed only their authored fields. Cover ownership
// steers later editor rebuilds; the placed sites already hash every prop.
record!(crate::Plan: environment, spans, relief, fills, hydrology, terrace, auto_roads, roads, sites; skip props, bench, cover);
record!(World: environment, spans, relief, hydrology, terrace, auto_roads, roads, sites; skip props, cover, graded, streamed_decks);
impl Canonical for Relief {
    fn feed(&self, out: &mut Section) {
        let Relief {
            seed,
            peak,
            half_pass,
            side,
            age,
        } = self;
        seed.feed(out);
        peak.feed(out);
        half_pass.feed(out);
        side.feed(out);
        // Young land keeps the hash it had before age was an input.
        if *age != 0. {
            age.feed(out);
        }
    }
}
record!(crate::Fill: toe, end, top);
record!(crate::Earthwork: max_grade, max_cut, max_fill, cut_slope, fill_slope, shoulder);
impl Canonical for Vec<crate::Fill> {
    fn feed(&self, out: &mut Section) {
        // Old plans go straight to hydrology's option tag (0 or 1).
        if !self.is_empty() {
            // Restore hashes the input before validation. Apply the
            // same zero rule, without changing the order in inspect.
            let mut fills = self.clone();
            for fill in &mut fills {
                fill.normalize_top();
            }
            fills.sort_unstable_by_key(|f| (f.toe, f.end, f.top.to_bits()));
            255u8.feed(out);
            fills.as_slice().feed(out);
        }
    }
}
impl Canonical for Hydrology {
    fn feed(&self, out: &mut Section) {
        let Hydrology {
            spillway,
            water,
            paint,
        } = self;
        spillway.feed(out);
        match *water {
            // Direct runoff keeps the hash it had before rainfall existed.
            crate::WaterInput::Runoff(mm) => mm.feed(out),
            // No legal runoff is u16::MAX, so this prefix is rainfall's own.
            crate::WaterInput::Rainfall(mm) => {
                u16::MAX.feed(out);
                mm.feed(out);
            }
        }
        // An unpainted plan keeps the hash it had before paint existed.
        if !paint.is_blank() {
            254u8.feed(out);
            for layer in paint.layers() {
                layer.as_slice().feed(out);
            }
        }
    }
}
record!(Spillway: id, at, release_lps);
record!(Terrace: edge_z, stair_x, steps);
impl Canonical for Span {
    fn feed(&self, out: &mut Section) {
        let Self {
            center,
            size,
            height,
            clear_height,
            opening_width,
            stair_x,
            west_bank,
            east_bank,
            orientation,
            north_bank,
            south_bank,
            north_terrace_x,
            resolved_north_z: _, // Derived from center, size and the plan terrace.
        } = self;
        center.feed(out);
        size.feed(out);
        height.feed(out);
        clear_height.feed(out);
        opening_width.feed(out);
        stair_x.feed(out);
        west_bank.feed(out);
        east_bank.feed(out);
        // 0 and 1 already begin the two plain orientations. Prefix the
        // attached variant only, preserving every legacy v1 plan byte.
        if let Some(x) = north_terrace_x {
            2u8.feed(out);
            x.feed(out);
        }
        orientation.feed(out);
        north_bank.feed(out);
        south_bank.feed(out);
    }
}
record!(Bank: length, height, link_z);
record!(NorthSouthBank: length, height, link_x);
record!(PlacedSite: plan; skip model, support);
// Explicit levels, turns and roles are a sparse suffix of the plan section (see
// Section::plan).
impl Canonical for Site {
    fn feed(&self, out: &mut Section) {
        let Self {
            level: _,
            center,
            size,
            door,
            turn: _,
            disconnected,
            wall_height,
            roof_rise,
            door_angle,
            landmark,
            construction,
            role: _,
            prop,
            barrier,
            broken: _,
            high_crown,
            asset_seed,
        } = self;
        center.feed(out);
        size.feed(out);
        door.feed(out);
        disconnected.feed(out);
        wall_height.feed(out);
        roof_rise.feed(out);
        door_angle.feed(out);
        landmark.feed(out);
        construction.feed(out);
        // A barrier piece takes the prop slot that once held it. Its pose
        // is a sparse suffix of the plan section (see Section::plan).
        (prop.is_some() || barrier.is_some()).feed(out);
        if let Some(prop) = prop {
            prop.feed(out);
        } else if let Some(barrier) = barrier {
            barrier.feed(out);
        }
        high_crown.feed(out);
        asset_seed.feed(out);
    }
}

// Default-kit pieces keep the v2 prop tags; any other kit is named.
impl Canonical for crate::Barrier {
    fn feed(&self, out: &mut Section) {
        let tag: u8 = match self.piece {
            crate::Piece::Panel => 3,
            crate::Piece::Tower => 4,
            crate::Piece::Opening => 5,
        };
        if !crate::barrier::is_default_kit(self.kit.name()) {
            6u8.feed(out);
            self.kit.name().feed(out);
        }
        // Only a tower that overrides its kit's top names it.
        if let Some(top) = self.top {
            7u8.feed(out);
            (top as u8).feed(out);
        }
        tag.feed(out);
    }
}
// A plan without wings keeps its earlier digest.
impl Canonical for Construction {
    fn feed(&self, out: &mut Section) {
        let Self {
            archetype,
            roof,
            eave_lip,
            crown_clearance,
            front_bay,
            side_bay,
            plaster,
            tile,
            wings,
        } = self;
        archetype.feed(out);
        roof.feed(out);
        eave_lip.feed(out);
        crown_clearance.feed(out);
        front_bay.feed(out);
        side_bay.feed(out);
        plaster.feed(out);
        tile.feed(out);
        for wing in wings.iter() {
            wing.feed(out);
        }
    }
}

impl Canonical for crate::kit::Wing {
    fn feed(&self, out: &mut Section) {
        // A joined wing keeps its earlier digest.
        let (side, offset, width, depth) = self.parts();
        [7u8, self.plan() as u8, side as u8].feed(out);
        [offset, width, depth].feed(out);
    }
}
record!(crate::kit::Rotor: mount, radius_cm, paddles, dip_cm, rim_ratio, axle_cm, race);
record!(crate::kit::Race: width_cm, depth_cm, bank, max_cut_cm, reach_m, roughness);
impl Canonical for (&'static crate::kit::Rotor, glam::Vec3) {
    fn feed(&self, out: &mut Section) {
        self.0.feed(out);
        self.1.as_dvec3().feed(out);
    }
}
record!(Bounds: min, max);
record!(Hit: site, part, level, position, distance);

tags!(crate::kit::Mount { End = 0 });
tags!(SpanOrientation { EastWest = 0, NorthSouth = 1 });
tags!(Side { North = 0, East = 1, South = 2, West = 3 });
tags!(Landmark { Sails = 0, TwinStacks = 1, Lantern = 2 });
impl Canonical for Prop {
    fn feed(&self, out: &mut Section) {
        match self {
            Self::Oak => 0u8.feed(out),
            Self::Fir => 1u8.feed(out),
            Self::Boulder => 2u8.feed(out),
            Self::Kit(prop) => {
                3u8.feed(out);
                prop.kit().name.feed(out);
            }
        }
    }
}
impl Canonical for Archetype {
    fn feed(&self, out: &mut Section) {
        let kit = crate::kit::kit().expect("building kit validated at placement");
        match kit.building(*self).digest {
            Some(number) => number.feed(out),
            None => {
                u8::MAX.feed(out);
                self.id().feed(out);
            }
        }
    }
}
tags!(Roof { Gable = 0, Hip = 1, Open = 2 });
tags!(CrownClearance { Setback = 0, Model = 1 });
tags!(Bay { Window = 0, Slit = 1, Solid = 2, Loading = 3 });
tags!(Finish { Lime = 0, Ochre = 1, Sage = 2, Chalk = 3, Tile = 4, Clay = 5, Slate = 6,
    Timber = 7, Stone = 8, Oak = 9, Brass = 10, Plank = 11, Glass = 12, Ember = 13 });
tags!(Part { Floor = 0, Wall = 1, Roof = 2, Door = 3, Interior = 4, Basin = 5, Trunk = 6,
    Foliage = 7, Rock = 8, Relief = 9, Terrace = 10, Span = 11, Stairs = 12,
    Rubble = 13, Prop = 14 });

impl Canonical for Road {
    fn feed(&self, out: &mut Section) {
        match self {
            Self::Plain(points) => {
                0u8.feed(out);
                points.feed(out);
            }
            Self::On { level, points } => {
                1u8.feed(out);
                level.feed(out);
                points.feed(out);
            }
            Self::Sized { width, points } => {
                4u8.feed(out);
                width.feed(out);
                points.feed(out);
            }
            Self::Native {
                native_width,
                cart,
                points,
                earthwork,
                deck,
            } => {
                (if *cart { 3u8 } else { 2u8 }).feed(out);
                native_width.feed(out);
                points.feed(out);
                // Roads on natural ground keep their earlier identity.
                if let Some(e) = earthwork {
                    "earthwork.v1".feed(out);
                    e.feed(out);
                }
                if let Some(d) = deck {
                    "deck.v1".feed(out);
                    d.kit.feed(out);
                }
            }
        }
    }
}
