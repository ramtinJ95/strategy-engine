use super::Finish;
use super::parts::{PartId, parts};
use super::rubble::{Rubble, check_rubble};
use crate::{
    basis::{Paint, finish},
    support::{Parts, WALL},
};
use glam::{Vec2, Vec3};
use serde::Deserialize;
use std::{collections::BTreeMap, ops::Range, sync::LazyLock};

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Item {
    name: String,
    part: Option<String>,
    size: [f32; 3],
    #[serde(default)]
    placed: [u8; 3],
    #[serde(default)]
    with: Vec<Fitted>,
    #[serde(default)]
    hangs: f32,
    swings: Option<Swings>,
    parts: Parts,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Swings {
    of: String,
    at: [f32; 3],
    along: [f32; 2],
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Fitted {
    part: String,
    from: [f32; 3],
    to: [f32; 3],
    of: String,
    finish: Option<Finish>,
}

#[derive(Debug)]
pub(crate) struct Fitting {
    pub part: PartId,
    pub center: Vec3,
    pub half: Vec3,
    pub placed: Paint,
    pub hinge: Option<Hinge>,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Hinge {
    pub at: Vec3,
    pub along: Vec3,
}

type Runs = Vec<(String, Range<usize>)>;

#[derive(Debug)]
pub(crate) struct Prop {
    pub name: String,
    pub fittings: Vec<Fitting>,
    pub runs: Runs,
    pub size: [f32; 3],
    pub hangs: f32,
    pub parts: Parts,
}

impl Prop {
    pub(crate) fn top(&self) -> f64 {
        f64::from(self.hangs + self.size[1])
    }
}

impl Item {
    fn fit(&self, only: &str) -> Result<(Vec<Fitting>, Runs), String> {
        let find = |part: &str| {
            let id = parts().find(part);
            id.ok_or_else(|| format!("uses an unknown part {part}"))
        };
        let [r, g, b] = self.placed;
        let placed = [r, g, b, finish::PLASTER];
        let (mut fittings, mut runs) = (Vec::new(), Runs::new());
        let mut start = 0;
        let hinge = (self.swings.as_ref()).map(|s| Hinge {
            at: s.at.into(),
            along: Vec3::new(s.along[0], 0., s.along[1]).normalize_or_zero(),
        });
        if hinge.is_some_and(|h| h.along == Vec3::ZERO) {
            return Err("swings about a hinge that runs nowhere".into());
        }
        let (mut swinging, mut mixed) = (0, false);
        let mut fit = |mut fitting: Fitting, of: Option<&str>| {
            let (mut swings, mut still) = (false, false);
            for (part, run) in parts().runs(fitting.part) {
                let of = of.or(part.as_deref()).unwrap_or(only);
                let moves = self.swings.as_ref().is_some_and(|s| s.of == of);
                (swings, still) = (swings || moves, still || !moves);
                let end = start + run.len();
                match runs.last_mut().filter(|(last, _)| last == of) {
                    Some((_, run)) => run.end = end,
                    None => runs.push((of.into(), start..end)),
                }
                start = end;
            }
            mixed |= swings && still;
            fitting.hinge = hinge.filter(|_| swings);
            swinging += usize::from(swings);
            fittings.push(fitting);
        };
        if let Some(part) = &self.part {
            let half = Vec3::from(self.size) * 0.5;
            let fitting = Fitting {
                part: find(part)?,
                center: Vec3::Y * half.y,
                half,
                placed,
                hinge: None,
            };
            fit(fitting, None);
        }
        for with in &self.with {
            let [from, to] = [with.from, with.to].map(Vec3::from);
            let half = Vec3::from(self.size) * 0.5;
            let [lo, hi] = [-half.with_y(0.), half.with_y(self.size[1])];
            if !(from.cmpge(lo).all() && from.cmplt(to).all() && to.cmple(hi).all()) {
                return Err(format!("has a {} outside its size", with.part));
            }
            let fitting = Fitting {
                part: find(&with.part)?,
                center: (from + to) * 0.5,
                half: (to - from) * 0.5,
                placed: with.finish.map_or(placed, Finish::paint),
                hinge: None,
            };
            fit(fitting, Some(&with.of));
        }
        if hinge.is_some() && swinging == 0 {
            return Err("swings an unknown part".into());
        }
        if mixed {
            return Err("swings a part whose recipe also draws one that stays".into());
        }
        Ok((fittings, runs))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct KitProp {
    place: u16,
    room: [i8; 4],
}

impl KitProp {
    pub(crate) fn find(name: &str) -> Self {
        let place = DRESSING.place(name);
        Self {
            place: place.expect("a prop the kit names") as u16,
            room: [0; 4],
        }
    }

    pub(crate) fn with_room(self, room: [i8; 4]) -> Self {
        Self { room, ..self }
    }

    pub(crate) fn room(self) -> [Vec2; 2] {
        let [w, _, d] = self.kit().size;
        let half = Vec2::new(w, d) * 0.5;
        let [left, back, right, front] = self.room.map(|cm| f32::from(cm) * 0.01);
        [
            -half - Vec2::new(left, back),
            half + Vec2::new(right, front),
        ]
    }

    pub(crate) fn kit(self) -> &'static Prop {
        &DRESSING.props[usize::from(self.place)].1
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Source {
    props: BTreeMap<String, Item>,
    rubble: BTreeMap<String, Rubble>,
    commons: Vec<String>,
}

pub(crate) struct DressingKit {
    props: Vec<(String, Prop)>,
    pub rubble: BTreeMap<String, Rubble>,
    pub commons: Vec<String>,
}

impl std::ops::Index<&str> for DressingKit {
    type Output = Prop;
    fn index(&self, name: &str) -> &Prop {
        self.prop(name).expect("a prop the kit names")
    }
}

pub(crate) static DRESSING: LazyLock<DressingKit> = LazyLock::new(|| {
    DressingKit::parse(include_str!("../../assets/props.json"))
        .unwrap_or_else(|e| panic!("assets/props.json: {e}"))
});

impl DressingKit {
    fn place(&self, name: &str) -> Option<usize> {
        (self.props)
            .binary_search_by(|(n, _)| n.as_str().cmp(name))
            .ok()
    }

    pub(crate) fn prop(&self, name: &str) -> Option<&Prop> {
        self.place(name).map(|i| &self.props[i].1)
    }

    pub(crate) fn names(&self) -> impl Iterator<Item = &str> {
        self.props.iter().map(|(n, _)| n.as_str())
    }

    pub(crate) fn parse(json: &str) -> Result<Self, String> {
        let source: Source = serde_json::from_str(json).map_err(|e| e.to_string())?;
        let mut props = BTreeMap::new();
        for (name, item) in source.props {
            crate::validate_id(&name).map_err(|e| format!("{name}: {e}"))?;
            if name.contains('-') {
                return Err(format!("{name}: a hyphen numbers a prop of a yard"));
            }
            if !item.size.iter().all(|s| *s > 0.) || !(0. ..=4.).contains(&item.hangs) {
                return Err(format!(
                    "{name} needs a positive size and a height to hang at"
                ));
            }
            let only = item.parts.names().next().unwrap_or_default();
            let (fittings, runs) = item.fit(only).map_err(|e| format!("{name} {e}"))?;
            let held = item.parts.hung();
            let hung = held.names().any(|n| n == WALL);
            let mut draws: Vec<&str> = runs.iter().map(|(of, _)| &**of).collect();
            draws.extend(hung.then_some(WALL));
            held.check(&draws).map_err(|e| format!("{name}: {e}"))?;
            let lights = fittings.iter().flat_map(|f| parts().lights(f.part));
            let mut goes = lights.filter_map(|l| l.of.as_deref());
            if let Some(of) = goes.find(|of| !held.names().any(|n| n == *of)) {
                return Err(format!("{name}: a light burns in an unknown part {of}"));
            }
            check_rubble(&held, &source.rubble).map_err(|e| format!("{name}: {e}"))?;
            if hung != (item.hangs > 0.) {
                return Err(format!("{name} hangs if and only if it rests on a wall"));
            }
            let prop = Prop {
                name: item.name,
                fittings,
                runs,
                size: item.size,
                hangs: item.hangs,
                parts: held,
            };
            props.insert(name, prop);
        }
        if let Some(name) = source.commons.iter().find(|n| !props.contains_key(*n)) {
            return Err(format!("the commons list an unknown prop {name}"));
        }
        Ok(Self {
            props: props.into_iter().collect(),
            rubble: source.rubble,
            commons: source.commons,
        })
    }
}
