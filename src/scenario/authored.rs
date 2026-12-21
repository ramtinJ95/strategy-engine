//! Opt-in inputs for an authored region extent, not a resident manifest or bake.
use super::{Canonical, Command, Scenario, Section, load, read};
use crate::Plan;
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

impl Scenario {
    /// Read one map and its explicit extent without executing the map, opening
    /// a package or consulting any play state.
    pub fn read_authored(&self, revision: &str) -> Result<AuthoredSource, String> {
        let dir = self.directory(revision)?;
        let (command, source) = load(&dir, None)?;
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
}

impl AuthoredSource {
    pub fn plan(&self) -> &Plan {
        &self.plan
    }

    /// Digest of the exact plan file, including its final newline if present.
    pub fn source(&self) -> &str {
        &self.source
    }

    /// Minimum world X and Z in metres, not a translation of the plan.
    pub fn origin_m(&self) -> [i32; 2] {
        self.extent.origin_m
    }

    /// Page counts in X and Z. Version 1 uses 48 m pages and flat dry exterior.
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
        let Extent {
            version,
            origin_m,
            regions,
            exterior,
        } = &self.extent;
        let mut section = Section::new("authored/1");
        self.source.feed(&mut section);
        layout.feed(&mut section);
        version.feed(&mut section);
        origin_m.feed(&mut section);
        regions.feed(&mut section);
        exterior.feed(&mut section);
        Some(section.finish())
    }
}
