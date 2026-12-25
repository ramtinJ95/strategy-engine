#[cfg(feature = "viewer")]
use super::Cache;
use super::{SIDE, storage};
use crate::Recipe;
#[cfg(feature = "viewer")]
use crate::render::Renderer;
use std::path::Path;

pub fn bake(recipe: Recipe, path: &Path) -> Result<usize, String> {
    storage::bake(recipe, &[], path, false).map_err(|e| e.to_string())
}

pub fn bake_with_navigation(recipe: Recipe, path: &Path) -> Result<usize, String> {
    storage::bake(recipe, &[], path, true).map_err(|e| e.to_string())
}

pub(super) const LAYERS: &str =
    "a bake scene adds only land, site, wall and road lines after generate";

/// Bake a scene: one highlands generate line, an optional land line
/// (terrain for a river recipe, relief for a dry one), sites and walls,
/// then road lines of any kind (plain or native). Each line is a layer laid
/// on the generated world exactly as a resident edit.
pub fn bake_scene(scene: &str, path: &Path, navigation: bool) -> Result<usize, String> {
    let (recipe, layers) = scene_source(scene)?;
    storage::bake(recipe, &layers, path, navigation).map_err(|e| e.to_string())
}

pub(crate) fn scene_source(scene: &str) -> Result<(Recipe, Vec<crate::Command>), String> {
    let mut lines = scene.lines().filter(|line| !line.trim().is_empty());
    let first = lines
        .next()
        .ok_or("expected one highlands generate command")?;
    let Ok(crate::Command::Generate { recipe }) = serde_json::from_str(first) else {
        return Err("expected one highlands generate command".into());
    };
    let layers = lines
        .map(|line| match serde_json::from_str(line) {
            Ok(
                layer @ (crate::Command::Road { .. }
                | crate::Command::Terrain { .. }
                | crate::Command::Relief { .. }
                | crate::Command::Site { .. }
                | crate::Command::Wall { .. }),
            ) => Ok(layer),
            _ => Err(LAYERS.to_owned()),
        })
        .collect::<Result<_, _>>()?;
    Ok((recipe, layers))
}

/// A package baked on new land, owned until a session takes it.
pub(crate) struct Land(pub(super) storage::Temporary);

impl Land {
    /// Bake a recipe with these layers laid on it, with routes over its
    /// roads and doors when `navigation` is set.
    pub(crate) fn bake(
        recipe: Recipe,
        scene: &[crate::Command],
        navigation: bool,
    ) -> Result<Self, String> {
        let scratch = storage::Temporary::new().map_err(|e| e.to_string())?;
        let path = scratch.0.join("regions.sqlite");
        storage::bake(recipe, scene, &path, navigation).map_err(|e| e.to_string())?;
        // Read every region now: new land never replaces the live
        // package and then fails when a far region loads.
        let (store, _) = storage::Store::open(&path).map_err(|e| e.to_string())?;
        let count = i32::from(recipe.side) / SIDE;
        for z in 0..count {
            for x in 0..count {
                store.load([x, z]).map_err(|e| e.to_string())?;
            }
        }
        Ok(Self(scratch))
    }

    /// A session of its own on this land.
    #[cfg(feature = "viewer")]
    pub(crate) fn open(self, renderer: Option<&Renderer>) -> Result<Cache, String> {
        let mut cache = Cache::open(&self.0.0.join("regions.sqlite"), renderer)?;
        cache.scratch = Some(self.0);
        Ok(cache)
    }
}
