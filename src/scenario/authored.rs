//! Opt-in inputs for an authored region extent, not a resident manifest or bake.
use super::{Canonical, Command, Scenario, Section, load, read};
use crate::{
    Plan, Session, World,
    regions::SIDE,
    spatial::{Bounds, projection},
};
use glam::DVec2;
use serde::Deserialize;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Extent {
    version: u32,
    origin_m: [i32; 2],
    regions: [u32; 2],
    exterior: String,
}

impl Extent {
    fn decode(text: &str) -> Result<Self, String> {
        // Derived struct deserialization also accepts a positional array.
        // Require an object and decode it directly so duplicate keys survive
        // long enough for serde to reject them.
        const INVALID: &str = "invalid extent descriptor";
        if !text.trim_start().starts_with('{') {
            return Err(INVALID.into());
        }
        let extent: Self = serde_json::from_str(text).map_err(|_| INVALID)?;
        if extent.version != 1 {
            return Err("unsupported extent version".into());
        }
        if extent.exterior != "flat-dry-v1" {
            return Err("unsupported exterior generator".into());
        }
        Ok(extent)
    }
}

/// Decoded authoring inputs. Neither the map nor its containment has been validated.
#[derive(Debug)]
pub struct AuthoredSource {
    plan: Plan,
    source: String,
    extent: Extent,
}

/// A portable comparison value, not a manifest or permission to open a save.
#[derive(Debug, serde::Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AuthoredDescription {
    revision: String,
    build: String,
    fingerprint_version: u32,
    source: String,
    layout: String,
    authored: String,
}

impl Scenario {
    /// Read one map and its explicit extent without executing the map, opening
    /// a package or consulting any play state.
    pub fn read_authored(&self, revision: &str) -> Result<AuthoredSource, String> {
        self.authored_input(revision, None)
    }

    fn authored_input(
        &self,
        revision: &str,
        expected_source: Option<&str>,
    ) -> Result<AuthoredSource, String> {
        let dir = self.directory(revision)?;
        let (command, _, source) = load(&dir, expected_source)?;
        let Command::Map { plan } = command else {
            return Err("authored source requires one map".into());
        };
        let extent = Extent::decode(&read(&dir, "extent.json", 4096)?)?;
        Ok(AuthoredSource {
            plan,
            source,
            extent,
        })
    }

    /// Resolve and bind this revision, without writing a manifest.
    pub fn describe_authored(&self, revision: &str) -> Result<AuthoredDescription, String> {
        self.authored_description(revision, None)
    }

    /// Check the caller's pins, then compare the exact plan before parsing it.
    /// Always return a freshly derived description, never the supplied value.
    pub fn verify_authored(
        &self,
        revision: &str,
        expected: &AuthoredDescription,
    ) -> Result<AuthoredDescription, String> {
        if expected.fingerprint_version != super::VERSION {
            return Err("unsupported scenario or fingerprint version".into());
        }
        if expected.revision != revision {
            return Err("scenario revision mismatch".into());
        }
        if expected.build != self.build {
            return Err("scenario build mismatch".into());
        }
        let current = self.authored_description(revision, Some(&expected.source))?;
        if expected.layout != current.layout {
            return Err("plan layout mismatch".into());
        }
        if expected.authored != current.authored {
            return Err("authored source mismatch".into());
        }
        Ok(current)
    }

    fn authored_description(
        &self,
        revision: &str,
        expected_source: Option<&str>,
    ) -> Result<AuthoredDescription, String> {
        let AuthoredIdentity {
            source,
            layout,
            authored,
        } = self.authored_input(revision, expected_source)?.bind()?;
        Ok(AuthoredDescription {
            revision: revision.into(),
            build: self.build.clone(),
            fingerprint_version: super::VERSION,
            source,
            layout,
            authored,
        })
    }
}

impl AuthoredSource {
    pub fn plan(&self) -> &Plan {
        &self.plan
    }

    /// Digest of the exact plan file, including its final newline if present.
    pub fn source(&self) -> &str {
        &self.source
    }

    /// Unvalidated minimum world X and Z in metres, not a translation of the plan.
    pub fn origin_m(&self) -> [i32; 2] {
        self.extent.origin_m
    }

    /// Unvalidated page counts in X and Z. Version 1 uses 48 m pages and flat dry exterior.
    pub fn regions(&self) -> [u32; 2] {
        self.extent.regions
    }

    /// Encode the authored/1 digest for a supplied lowercase layout digest.
    /// This computes a format value, not proof that the layout matches the plan.
    pub fn digest_for_layout(&self, layout: &str) -> Option<String> {
        if layout.len() != 64
            || !layout
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        {
            return None;
        }
        Some(self.extent.digest(&self.source, layout))
    }

    /// Resolve a scratch map and check placement, not render or route budgets.
    pub fn preflight(self) -> Result<AuthoredBounds, String> {
        self.extent.resolve(self.plan).map(|(bounds, _)| bounds)
    }

    /// Bind the exact bytes read to the resolved, contained layout. No
    /// second read, caller-supplied digest or live session participates.
    pub fn bind(self) -> Result<AuthoredIdentity, String> {
        let (_, world) = self.extent.resolve(self.plan)?;
        let layout = Section::plan(&world).finish();
        let authored = self.extent.digest(&self.source, &layout);
        Ok(AuthoredIdentity {
            source: self.source,
            layout,
            authored,
        })
    }
}

/// Content digests, independent of revision name and executable build.
#[derive(Debug, PartialEq, Eq)]
pub struct AuthoredIdentity {
    pub source: String,
    pub layout: String,
    pub authored: String,
}

impl Extent {
    fn digest(&self, source: &str, layout: &str) -> String {
        let Extent {
            version,
            origin_m,
            regions,
            exterior,
        } = self;
        let mut section = Section::new("authored/1");
        source.feed(&mut section);
        layout.feed(&mut section);
        version.feed(&mut section);
        origin_m.feed(&mut section);
        regions.feed(&mut section);
        exterior.feed(&mut section);
        section.finish()
    }

    fn resolve(&self, plan: Plan) -> Result<(AuthoredBounds, World), String> {
        let bounds = AuthoredBounds::new(self)?;
        // Even an in-bounds stair leads to a shelf wider than any v1 extent.
        if plan.terrace.is_some() {
            return Err("authored source cannot contain a terrace".into());
        }
        let mut scratch = Session::default();
        scratch.execute(Command::Map { plan })?;
        if !bounds.fits(&scratch.world) {
            return Err("authored geometry outside extent".into());
        }
        Ok((bounds, scratch.world))
    }
}

/// A checked square of 48 m pages in the original world coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AuthoredBounds {
    origin_m: [i32; 2],
    upper_m: [i32; 2],
}

impl AuthoredBounds {
    fn new(extent: &Extent) -> Result<Self, String> {
        let origin_m = extent.origin_m;
        if origin_m.iter().any(|m| m % SIDE != 0) {
            return Err("unaligned region origin".into());
        }
        let [x, z] = extent.regions;
        if x != z || !(1..=64).contains(&x) {
            return Err("invalid region dimensions".into());
        }
        let width = x as i32 * SIDE;
        let [east, south] = origin_m.map(|m| m.checked_add(width).ok_or("region extent overflow"));
        Ok(Self {
            origin_m,
            upper_m: [east?, south?],
        })
    }

    pub fn origin_m(self) -> [i32; 2] {
        self.origin_m
    }

    pub fn upper_m(self) -> [i32; 2] {
        self.upper_m
    }

    /// Interior seams belong to the positive side. Only the exact outer
    /// maximum belongs to the preceding page. Never clamp exterior points.
    pub fn owner(self, at: [f64; 2]) -> Option<[u32; 2]> {
        let mut key = [0; 2];
        for i in 0..2 {
            let lo = self.origin_m[i];
            let hi = self.upper_m[i];
            if !(f64::from(lo)..=f64::from(hi)).contains(&at[i]) {
                return None;
            }
            // Floor in world space first. Subtracting a negative origin in
            // floating point can round a point just before a seam onto it.
            let cell = if at[i] == f64::from(hi) {
                hi - 1
            } else {
                at[i].floor() as i32
            };
            key[i] = ((cell - lo) / SIDE) as u32;
        }
        Some(key)
    }

    fn fits(self, world: &World) -> bool {
        let inside = |p: DVec2| self.owner(p.to_array()).is_some();
        let covers = |b: Bounds| inside(b.min) && inside(b.max);
        if let Some(field) = &world.relief {
            let corner = DVec2::splat(f64::from(field.plan.half()));
            if !inside(-corner) || !inside(corner) {
                return false;
            }
        }
        // Check full authored parcels, even when only a trunk blocks travel.
        // Span envelopes include the oriented deck, banks and stair flight.
        if !world
            .sites
            .values()
            .all(|site| covers(site.parcel(0.).bounds()))
            || !world
                .spans
                .values()
                .all(|span| covers(projection(span.envelope())))
        {
            return false;
        }
        // The rectangle is convex. Checking every resolved vertex is
        // sufficient for the centre lines, not for swept clearance.
        let view = world.snapshot();
        view.roads()
            .chain(view.paths.values().flatten())
            .all(|road| road.iter().copied().all(inside))
    }
}
