//! Defensive lines as data. A kit in `assets/barriers.json` names its
//! palette, the plot of each piece and the courses of a straight section;
//! a site carries one barrier piece of one kit.
use crate::{geometry::Paint, support::Parts};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, ops::Range, sync::LazyLock};

pub(crate) mod seat;

/// The kit a line uses when its command names none.
pub(crate) const DEFAULT_KIT: &str = "stone";
/// The longest panel, tower or opening of a wall line. Streamed regions
/// read back wall pieces as plots; they keep the 5 m plot they had before
/// buildings could grow wings.
const MAX_PIECE: f64 = 5.;

pub(crate) fn default_kit() -> String {
    DEFAULT_KIT.into()
}

pub(crate) fn is_default_kit(kit: &str) -> bool {
    kit == DEFAULT_KIT
}

/// A loaded kit, stored by its place in the kit file and written by name,
/// so every site keeps the size it had before kits were data.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct KitName(u8);

impl KitName {
    pub(crate) fn named(name: &str) -> Result<Self, String> {
        let kits = kits()?;
        let index = kits
            .iter()
            .position(|(n, _)| n == name)
            .ok_or_else(|| format!("unknown barrier kit {name:?}"))?;
        Ok(Self(index as u8))
    }

    pub fn name(self) -> &'static str {
        &kits().expect("a named kit was loaded")[usize::from(self.0)].0
    }

    pub(crate) fn kit(self) -> &'static Kit {
        &kits().expect("a named kit was loaded")[usize::from(self.0)].1
    }
}

impl KitName {
    pub fn is_default(&self) -> bool {
        is_default_kit(self.name())
    }
}

impl Default for KitName {
    fn default() -> Self {
        Self::named(DEFAULT_KIT).expect("assets/barriers.json holds the default kit")
    }
}

impl Serialize for KitName {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.name())
    }
}

impl<'de> Deserialize<'de> for KitName {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let name = String::deserialize(d)?;
        Self::named(&name).map_err(serde::de::Error::custom)
    }
}

/// Rewrite a site saved before kits were data: the wall props `curtain`,
/// `watchtower` and `gatehouse` and the `gate_closed` flag become a piece
/// of the default kit.
pub(crate) fn upgrade_site(site: &mut serde_json::Value) {
    let Some(fields) = site.as_object_mut() else {
        return;
    };
    let piece = match fields.get("prop").and_then(|p| p.as_str()) {
        Some("curtain") => "panel",
        Some("watchtower") => "tower",
        Some("gatehouse") => "opening",
        _ => return,
    };
    fields.remove("prop");
    let closed = fields
        .remove("gate_closed")
        .is_some_and(|c| c == serde_json::Value::Bool(true));
    let mut barrier = serde_json::json!({ "kit": DEFAULT_KIT, "piece": piece });
    if closed {
        barrier["closed"] = true.into();
    }
    fields.insert("barrier".into(), barrier);
}

/// One piece of a defensive line, built from a named kit.
#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Barrier {
    /// A kit from assets/barriers.json.
    #[schemars(with = "String")]
    pub kit: KitName,
    pub piece: Piece,
    /// A tower that asks for this top instead of its kit's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub top: Option<Top>,
    /// Closed leaves cut only the crossing through this opening.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub closed: bool,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Piece {
    /// A straight run of the section between towers and openings.
    Panel,
    /// A square tower at the corner of a line.
    Tower,
    /// A gated bay whose leaves can close over one straight road.
    Opening,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Kit {
    palette: Palette,
    pub panel: Panel,
    pub tower: Tower,
    pub opening: Opening,
    pub section: Courses,
    /// What the parts of its pieces come down as.
    pub rubble: BTreeMap<String, Rubble>,
    /// How its pieces stand on ground nobody levelled. A kit without this
    /// keeps to graded ground.
    #[serde(default)]
    pub seating: Option<Seating>,
}

/// What a fallen part leaves on the ground, in metres. Its volume heaps up
/// over the piece's plot, against whatever still stands there, and a few
/// chunks roll up to `spread` metres off it.
#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Rubble {
    /// How much harm a part of this takes before it breaks, on the scale of
    /// the force of a strike.
    pub takes: std::num::NonZeroU32,
    /// Length, height and depth of a common chunk.
    pub chunk: [f32; 3],
    /// The share of the fallen volume that lies there.
    pub bulk: f32,
    /// The most chunks one part leaves.
    pub most: u16,
    /// How high they pile up on the plot itself.
    pub height: f32,
    /// The width across the middle of the plot that stays open to a road:
    /// low scree at its edges and nothing on the track bodies take. Zero
    /// leaves no way across.
    pub way: f32,
    pub spread: f32,
    /// How far in the torn ends of a founded part reach, where it was bonded
    /// to its neighbours. Zero breaks clean.
    #[serde(default)]
    pub ragged: f32,
    /// What it takes to put up a part that falls as this. Without it such a
    /// part cannot be ordered.
    #[serde(default)]
    pub costs: Option<Takes>,
}

/// The goods and the ticks of one person's work that something takes to stand.
#[derive(Clone, Debug, Default, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Takes {
    pub goods: Vec<crate::traffic::Amount>,
    pub ticks: u32,
}

crate::state::state!(plain Takes);

impl Takes {
    pub(crate) fn add(&mut self, other: &Self) -> Result<(), String> {
        const MUCH: &str = "that is too much work for one order";
        for more in &other.goods {
            match self.goods.iter_mut().find(|a| a.good == more.good) {
                Some(a) => a.units = a.units.checked_add(more.units).ok_or(MUCH)?,
                None => self.goods.push(more.clone()),
            }
        }
        self.ticks = self.ticks.checked_add(other.ticks).ok_or(MUCH)?;
        Ok(())
    }

    /// Whether these are goods there are, and some work.
    pub(crate) fn check(&self) -> Result<(), String> {
        let mut seen = std::collections::BTreeSet::new();
        for a in &self.goods {
            crate::roles::good(&a.good)?;
            if a.units == 0 || !seen.insert(&a.good) {
                return Err(format!("name {} once, with some units", a.good));
            }
        }
        if self.ticks == 0 {
            return Err("work takes at least one tick".into());
        }
        Ok(())
    }
}

/// The courses of a straight section, in order, with the part each run of
/// them belongs to.
#[derive(Debug, Deserialize)]
#[serde(from = "Vec<Run>")]
pub(crate) struct Courses {
    pub layers: Vec<Layer>,
    pub parts: Vec<(String, Range<usize>)>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Run {
    part: String,
    layers: Vec<Layer>,
}

impl From<Vec<Run>> for Courses {
    fn from(runs: Vec<Run>) -> Self {
        let (mut layers, mut parts) = (Vec::new(), Vec::new());
        for run in runs {
            let start = layers.len();
            layers.extend(run.layers);
            parts.push((run.part, start..layers.len()));
        }
        Self { layers, parts }
    }
}

/// How the pieces of a line meet sloping ground, and how much of it they
/// take. Heights are in metres.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Seating {
    /// Every piece stands level on the highest ground under it, so the line
    /// goes downhill in steps, and its footing runs down to the lowest.
    Steps {
        /// The most the ground may fall under one piece.
        fall: f32,
    },
    /// Panels rake along the ground from joint to joint on plumb stakes;
    /// towers stand level on stakes cut to the ground.
    Follows {
        /// The steepest rake of a panel, as rise over run.
        slope: f32,
        /// The most the ground may leave a panel's straight rake.
        bow: f32,
        /// The most the ground may fall under a tower.
        fall: f32,
    },
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Panel {
    pub thickness: f64,
    /// Shortest and longest panel in whole metres.
    pub length: [u8; 2],
    pub parts: Parts,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Tower {
    pub size: f64,
    pub form: TowerForm,
    /// The top a tower of this kit gets unless its line asks for another.
    pub top: Top,
    pub parts: Parts,
}

/// How a tower ends above its walls.
#[derive(Clone, Copy, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Top {
    /// A roof on posts that the viewer lifts away.
    Roofed,
    /// An open fighting top behind merlons.
    Crenellated,
}

#[cfg(feature = "viewer")]
impl Top {
    const ALL: [Self; 2] = [Self::Roofed, Self::Crenellated];
}

/// The shortest line that shows every piece of a kit: a longest panel, the
/// tower, then a gate between two shortest panels. Whole metres.
#[cfg(feature = "viewer")]
#[derive(Clone, Copy)]
pub(crate) struct Sample {
    pub arms: [i32; 2],
    /// The gate's centre from the tower's, on the second arm.
    pub gate: i32,
    /// The widest piece across the line.
    pub across: f64,
}

#[cfg(feature = "viewer")]
impl KitName {
    pub(crate) fn sample(self) -> Sample {
        let kit = self.kit();
        let [shortest, longest] = kit.panel.length.map(f64::from);
        let [tower, half] = [kit.tower.size * 0.5, kit.opening.width * 0.5];
        let gate = (tower + shortest + half).ceil();
        Sample {
            arms: [tower + longest, gate + half + shortest].map(|v| v.ceil() as i32),
            gate: gate as i32,
            across: kit.tower.size.max(kit.opening.depth),
        }
    }
}

/// Every kit under every top its tower takes, and what the kit states.
#[cfg(feature = "viewer")]
pub(crate) fn variants() -> Vec<(KitName, Top, crate::showcase::Variant)> {
    let named = kit_names().map(|name| KitName::named(name).expect("a listed kit"));
    let each = named.flat_map(|kit| Top::ALL.map(|top| (kit, top)));
    each.map(|(name, top)| {
        let kit = name.kit();
        let word = format!("{top:?}").to_lowercase();
        let [shortest, longest] = kit.panel.length;
        let slopes = match kit.seating {
            None => "level ground only".to_owned(),
            Some(Seating::Steps { fall }) => format!("in steps · {fall} m under a piece"),
            Some(Seating::Follows { slope, fall, .. }) => {
                format!("up to {:.0}% · {fall} m under a tower", slope * 100.)
            }
        };
        let mut facts = vec![("Slopes", slopes)];
        if let Some(Seating::Follows { bow, .. }) = kit.seating {
            facts.push(("Bumps", format!("{bow} m off an even slope")));
        }
        let gate = match kit.seating {
            None => String::new(),
            Some(_) => format!(" · {} m of fall", kit.opening.rise),
        };
        facts.extend([
            (
                "Panels",
                format!(
                    "{shortest}–{longest} m long · {:.1} m thick",
                    kit.panel.thickness
                ),
            ),
            (
                "Tower",
                format!("{0:.1} × {0:.1} m · {word}", kit.tower.size),
            ),
            (
                "Gate",
                format!(
                    "{:.1} m wide · {:.1} m deep{gate}",
                    kit.opening.width, kit.opening.depth
                ),
            ),
        ]);
        let mut label = name.name().to_owned();
        label[..1].make_ascii_uppercase();
        let variant = crate::showcase::Variant {
            name: format!("{label}, {word} tower"),
            facts,
        };
        (name, top, variant)
    })
    .collect()
}

impl Barrier {
    pub(crate) fn top(&self) -> Top {
        self.top.unwrap_or(self.kit.kit().tower.top)
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum TowerForm {
    /// The dressed tower with a tiled spire, fitted to a 4 m plot.
    Masonry,
    /// The kit's own section wrapped round the plot, corner posts up to a
    /// deck with a breastwork, and a pyramid roof on the posts.
    Frame(TowerFrame),
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct TowerFrame {
    pub post: f32,
    pub deck: f32,
    /// Height of the roof eaves above the deck.
    pub eave: f32,
    /// Rise of the roof from the eaves to the apex.
    pub roof: f32,
    /// Layers along each face of the deck, from the deck up.
    pub breastwork: Vec<Layer>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Opening {
    /// Along the line.
    pub width: f64,
    /// Across the line, along the road.
    pub depth: f64,
    /// The most the ground may rise or fall within the bay, so that leaves
    /// hung level still meet the road.
    #[serde(default)]
    pub rise: f32,
    pub form: OpeningForm,
    pub parts: Parts,
    /// Lamps hung on both faces of either post, as the parts `lamp_a` and
    /// `lamp_b`. `at` is along the line from the middle of the road, up from
    /// the ground, and out along the road to the face it hangs on.
    #[serde(default)]
    pub lamps: Vec<crate::kit::parts::Fitting>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum OpeningForm {
    /// A vaulted stone bay, fitted to a 4 x 3 m plot.
    Arch,
    /// Two gate posts carrying a walk over flat leaves.
    Frame(OpeningFrame),
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct OpeningFrame {
    pub post: f32,
    pub height: f32,
    pub walk: f32,
    /// Layers along the walk, from the walk up.
    pub top: Vec<Layer>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Role {
    Footing,
    Body,
    Trim,
    Cap,
    Timber,
    Roof,
    Leaf,
    LeafShade,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Palette {
    footing: Pigment,
    body: Pigment,
    trim: Pigment,
    cap: Pigment,
    timber: Pigment,
    roof: Pigment,
    leaf: Pigment,
    leaf_shade: Pigment,
}

/// A colour and the finish it is painted on, by name.
#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct Pigment(u8, u8, u8, String);

impl Pigment {
    pub(crate) fn check(&self) -> Result<(), String> {
        crate::finish_code(&self.3).map(|_| ())
    }

    /// Only once checked.
    pub(crate) fn paint(&self) -> Paint {
        let finish = crate::finish_code(&self.3).expect("finish checked when the kit loads");
        [self.0, self.1, self.2, finish]
    }
}

/// Section layers in local metres, drawn in order along the panel.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Layer {
    /// A full-length block centred at height y.
    Course {
        y: f32,
        height: f32,
        depth: f32,
        paint: Role,
    },
    /// Sloped footing faces from the toe (height, half depth) up to the
    /// shoulder, closed at both ends.
    Batter {
        toe: [f32; 2],
        shoulder: [f32; 2],
        paint: Role,
    },
    /// Repeated pieces on bays of about `spacing` metres.
    Bays { spacing: f32, pieces: Vec<BayPiece> },
    /// Square posts about `spacing` apart, each shortened by up to `vary`
    /// metres and sharpened to a `point` in the `tip` paint.
    Stakes {
        spacing: f32,
        width: f32,
        height: f32,
        vary: f32,
        point: f32,
        paint: Role,
        tip: Role,
    },
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct BayPiece {
    pub y: f32,
    pub width: Width,
    pub height: f32,
    pub depth: f32,
    pub paint: Role,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Width {
    Metres(f32),
    /// A fraction of the bay.
    Share(f32),
}

/// Check that every part falls as rubble the kit describes.
pub(crate) fn check_rubble(parts: &Parts, rubble: &BTreeMap<String, Rubble>) -> Result<(), String> {
    let unknown = |n: &&str| parts.falls(n).is_some_and(|r| !rubble.contains_key(r));
    if let Some(name) = parts.names().find(unknown) {
        return Err(format!("part {name} falls as unknown rubble"));
    }
    for (name, r) in rubble {
        let sizes = r.chunk.iter().all(|m| (0.05..=2.).contains(m));
        let room = [r.bulk, r.height, r.way, r.spread, r.ragged]
            .iter()
            .all(|m| (0. ..=10.).contains(m));
        if !sizes || !room || r.most > 160 {
            return Err(format!("rubble {name} is out of range"));
        }
        if let Some(costs) = &r.costs {
            costs.check().map_err(|e| format!("rubble {name}: {e}"))?;
        }
    }
    Ok(())
}

impl Kit {
    /// The parts of one of its pieces, with what holds each up.
    pub(crate) fn parts(&self, piece: Piece) -> &Parts {
        match piece {
            Piece::Panel => &self.panel.parts,
            Piece::Tower => &self.tower.parts,
            Piece::Opening => &self.opening.parts,
        }
    }

    pub(crate) fn paint(&self, role: Role) -> Paint {
        let p = &self.palette;
        let pigment = match role {
            Role::Footing => &p.footing,
            Role::Body => &p.body,
            Role::Trim => &p.trim,
            Role::Cap => &p.cap,
            Role::Timber => &p.timber,
            Role::Roof => &p.roof,
            Role::Leaf => &p.leaf,
            Role::LeafShade => &p.leaf_shade,
        };
        pigment.paint()
    }

    fn check(&self) -> Result<(), String> {
        let p = &self.palette;
        for pigment in [
            &p.footing,
            &p.body,
            &p.trim,
            &p.cap,
            &p.timber,
            &p.roof,
            &p.leaf,
            &p.leaf_shade,
        ] {
            pigment.check()?;
        }
        let [short, long] = self.panel.length;
        // Every span from the shortest panel up must split into panels in
        // range, which needs the longest to be at least twice the shortest.
        if short < 2 || long < short * 2 {
            return Err(
                "panels must be at least 2 m, the longest at least twice the shortest".into(),
            );
        }
        let (thickness, width, depth) =
            (self.panel.thickness, self.opening.width, self.opening.depth);
        if [thickness, self.tower.size, width, depth]
            .into_iter()
            .any(|metres| metres < crate::MIN_SITE)
        {
            return Err(format!(
                "panel thickness, tower size and opening width and depth must be at least {} m, like every site",
                crate::MIN_SITE
            ));
        }
        if [f64::from(long), self.tower.size, width]
            .into_iter()
            .any(|metres| metres > MAX_PIECE)
        {
            return Err(format!(
                "panels, towers and openings must be at most {MAX_PIECE} m long"
            ));
        }
        // Joints along a line stay on the grid when halves of these are added.
        let grid = 2. * crate::wall::JOINT;
        if [self.tower.size, width]
            .into_iter()
            .any(|metres| (metres / grid).fract() != 0.)
        {
            return Err(format!(
                "tower size and opening width must be whole multiples of {grid} m"
            ));
        }
        // Pieces of both arms meet the tower's sides, not each other.
        if thickness > self.tower.size || depth > self.tower.size {
            return Err(
                "a tower must be at least as wide as the panels and openings meeting it".into(),
            );
        }
        // A plot records no orientation: its long side is the line.
        if thickness >= f64::from(short) {
            return Err("a panel must be thinner than the shortest panel is long, so its plot shows which way the line runs".into());
        }
        if depth >= width {
            return Err("an opening must be wider along the line than it is deep along the road, so its plot shows which way the road runs".into());
        }
        match &self.tower.form {
            TowerForm::Masonry if self.tower.size != 4. => {
                return Err("a masonry tower is fitted to a 4 m plot".into());
            }
            TowerForm::Frame(TowerFrame { post, deck, .. })
                if !(*post > 0. && f64::from(*post) * 2. < self.tower.size && *deck > 0.) =>
            {
                return Err("a frame tower needs posts narrower than half its plot".into());
            }
            _ => {}
        }
        for lamp in &self.opening.lamps {
            lamp.check().map_err(|e| format!("an opening {e}"))?;
        }
        match &self.opening.form {
            OpeningForm::Arch if (self.opening.width, self.opening.depth) != (4., 3.) => {
                return Err("an arch opening is fitted to a 4 x 3 m plot".into());
            }
            OpeningForm::Frame(OpeningFrame {
                post, height, walk, ..
            }) if !(*post > 0.
                && f64::from(*post) * 2. < self.opening.width
                && 0. < *walk
                && walk < height) =>
            {
                return Err("a frame opening needs posts narrower than half its width and a walk below their tops".into());
            }
            _ => {}
        }
        for (piece, draws) in crate::geometry::drawn_parts(self) {
            let parts = self.parts(piece);
            parts.check(&draws).map_err(|e| format!("{piece:?}: {e}"))?;
            check_rubble(parts, &self.rubble).map_err(|e| format!("{piece:?}: {e}"))?;
        }
        if let Some(part) = crate::geometry::blocked_passage(self) {
            return Err(format!(
                "the open opening's {part:?} stands within {} m of the {} m wide, {:.2} m high passage a road needs",
                crate::geometry::PASSAGE_MARGIN,
                2. * crate::routes::ROAD_RADIUS,
                crate::geometry::BODY_CLEARANCE + crate::traffic::BODY.y
            ));
        }
        // The reserved depth holds the leaves the geometry swings open.
        let sweep = f64::from(crate::geometry::leaf_sweep(self));
        if sweep > depth * 0.5 {
            return Err(format!(
                "open leaves reach {sweep:.2} m along the road but the opening reserves only {} m each side of the line",
                depth * 0.5
            ));
        }
        Ok(())
    }
}

static KITS: LazyLock<Result<Vec<(String, Kit)>, String>> =
    LazyLock::new(|| load(include_str!("../assets/barriers.json")));

/// Read and check a kit file.
pub(crate) fn load(text: &str) -> Result<Vec<(String, Kit)>, String> {
    let kits: BTreeMap<String, Kit> = serde_json::from_str(text).map_err(|e| e.to_string())?;
    if kits.len() > usize::from(u8::MAX) {
        return Err("at most 255 barrier kits".into());
    }
    for (name, kit) in &kits {
        kit.check().map_err(|e| format!("kit {name}: {e}"))?;
    }
    Ok(kits.into_iter().collect())
}

/// Every kit name, in the order a picker lists them.
pub fn kit_names() -> impl Iterator<Item = &'static str> {
    kits()
        .unwrap_or_default()
        .iter()
        .map(|(name, _)| name.as_str())
}

fn kits() -> Result<&'static [(String, Kit)], String> {
    KITS.as_deref()
        .map_err(|e| format!("assets/barriers.json: {e}"))
}
