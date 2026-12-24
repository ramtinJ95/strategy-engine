//! What stands on one region's ground, for sight.
use super::{Map, Navigation, Owners, Simulation, Store};
use crate::{
    regions::{Key, SIDE, start},
    sight::{Builder, Tile},
    spatial::Bounds,
};
use glam::DVec2;
use std::collections::BTreeSet;

/// Everything on a region's own square, whichever region it belongs to. It
/// is read from the saved layout, whatever the view has loaded.
pub(in crate::regions) fn tile(
    sim: &mut Simulation,
    store: &Store,
    nav: &Navigation,
    revision: i64,
    key: Key,
) -> Result<Tile, String> {
    let from = start(sim.side, key);
    let square = Bounds {
        min: from,
        max: from + DVec2::splat(SIDE.into()),
    };
    let mut owners = BTreeSet::from([key]);
    let sides = store.side_owners().map_err(|e| e.to_string())?;
    let here = |&[_, lo, hi]: &[Key; 3]| (0..2).all(|i| (lo[i]..=hi[i]).contains(&key[i]));
    owners.extend(sides.into_iter().filter(here).map(|side| side[0]));
    let mut map = Map::new(sim, store, nav, revision, Owners([0; 64]));
    let mut tile = Builder::new(from, &map.page(key)?.grid);
    for owner in owners {
        for (id, site) in &map.page(owner)?.sites {
            tile.site(id, site);
        }
    }
    for owner in map.yards_near(|ground| ground.overlaps(square)) {
        for (id, prop) in map.yard(owner)? {
            tile.site(id, prop);
        }
    }
    let laid = &nav.laid;
    if let Some(field) = &laid.ground {
        for deck in laid.decks().iter().filter(|d| d.covers(square)) {
            tile.deck(deck, deck.solids(field, &laid.legs));
        }
    }
    Ok(tile.build())
}
