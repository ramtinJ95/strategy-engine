//! Answers what someone in the live valley sees, on a thread of its own. The
//! storage owner hands it one region at a time between its other work, so
//! neither a frame nor an edit ever waits for a view. A rule is heard by the
//! storage owner itself, which reads the ground for it there.
#[cfg(any(feature = "viewer", test))]
use super::Cache;
use super::{
    Key, Navigation,
    sightings::{Round, Seen},
    worker::Stands as Source,
};
#[cfg(any(feature = "viewer", test))]
use crate::sight::View;
use crate::{
    At, Listed, PersonId,
    environment::Seeing,
    sight::{Eye, Look, Post, Sighting, Stands, Tile},
    sightings::Glimpse,
};
use glam::DVec2;
#[cfg(any(feature = "viewer", test))]
use glam::{DVec3, Vec3Swizzles};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
#[cfg(any(feature = "viewer", test))]
use std::collections::BTreeMap;
#[cfg(any(feature = "viewer", test))]
use std::time::Duration;
use std::{
    sync::Arc,
    sync::mpsc::{self, Receiver, Sender},
    thread,
    time::Instant,
};

/// Someone who looks: a person where the census has them, or a lookout on
/// top of a tower. Whoever is in a building looks out of its door.
#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Viewer {
    Person(PersonId),
    Tower(String),
}

impl Viewer {
    /// A person by their id, or else a tower.
    #[cfg_attr(not(feature = "luau-dispatch"), allow(dead_code))]
    pub fn named(id: &str) -> Self {
        match id.parse() {
            Ok(person) => Self::Person(person),
            Err(_) => Self::Tower(id.into()),
        }
    }

    pub fn missing(&self) -> String {
        match self {
            Self::Person(id) => format!("nobody here is {id}"),
            Self::Tower(id) => format!("no tower here is {id}"),
        }
    }
}

/// How far out of a door someone leans to look.
const LEAN: f64 = 0.3;

/// Whoever is seen this close to a place, in metres, is still there.
const THERE: f64 = 1.;

/// The layout and the air that somebody looks at.
#[derive(Clone)]
pub(crate) struct Asked {
    pub air: Seeing,
    pub(super) layout: Arc<Navigation>,
    pub(super) revision: i64,
}

/// Where the ground that somebody looks at is read.
pub(super) trait Ground {
    fn tile(&mut self, key: Key, asked: &Asked) -> Result<Arc<Tile>, String>;
    /// Where a wall's tower stands, and its plan. None if it does not.
    fn tower(&mut self, id: &str, revision: i64) -> Result<Option<(DVec2, DVec2)>, String>;
}

pub(crate) struct Question {
    pub(super) viewer: Viewer,
    /// Where a person's feet are. A tower is found by its id.
    pub(super) feet: Option<DVec2>,
    /// Whoever is out on the ground.
    #[cfg(any(feature = "viewer", test))]
    people: Vec<(PersonId, DVec2)>,
    /// One point to look at, else all the ground around.
    at: Option<(DVec2, Option<f64>)>,
    asked: Asked,
}

impl Question {
    /// What `viewer` is to look at on a land `side` metres across, with
    /// everyone where the `census` has them. None if they are not here.
    pub fn new(
        viewer: Viewer,
        census: Vec<Listed>,
        at: Option<(DVec2, Option<f64>)>,
        side: i32,
        asked: Asked,
    ) -> Result<Option<Self>, String> {
        let feet = match &viewer {
            Viewer::Tower(_) => None,
            Viewer::Person(id) => {
                let Some(person) = census.iter().find(|p| p.id == *id) else {
                    return Ok(None);
                };
                if !person.kind.sees() {
                    return Err(format!("{id} sees nothing"));
                }
                Some(match &person.at {
                    At::Ground(at) => (*at).into(),
                    At::Site(site) => {
                        let door = asked.layout.paths.get(site);
                        let (door, outside) = door.ok_or("a building without a door")?.line;
                        door + (outside - door).normalize() * LEAN
                    }
                })
            }
        };
        if let Some((at, _)) = at {
            super::check_point(side, at)?;
        }
        #[cfg(any(feature = "viewer", test))]
        let out = |p: Listed| match p.at {
            At::Ground(at) => Some((p.id, at.into())),
            At::Site(_) => None,
        };
        Ok(Some(Self {
            viewer,
            feet,
            #[cfg(any(feature = "viewer", test))]
            people: census.into_iter().filter_map(out).collect(),
            at,
            asked,
        }))
    }

    #[cfg(feature = "viewer")]
    pub fn viewer(&self) -> &Viewer {
        &self.viewer
    }

    /// Whether `self` can stand for what is asked now.
    #[cfg(any(feature = "viewer", test))]
    pub fn covers(&self, now: &Self) -> bool {
        /// A walker's view is drawn anew after each such step.
        const STEP: f64 = 0.25;
        let near = match (self.feet, now.feet) {
            (Some(a), Some(b)) => a.distance(b) < STEP,
            (a, b) => a == b,
        };
        near && self.stands(now) && self.asked.air == now.asked.air
    }

    /// Whether both look the same way at the same layout.
    #[cfg(any(feature = "viewer", test))]
    pub fn stands(&self, now: &Self) -> bool {
        self.viewer == now.viewer && Arc::ptr_eq(&self.asked.layout, &now.asked.layout)
    }
}

#[cfg(any(feature = "viewer", test))]
pub(crate) struct Answer {
    pub question: Question,
    pub eye: DVec3,
    pub point: Option<Sighting>,
    pub view: Option<View>,
    /// Who is in reach, and whether they are seen.
    pub people: BTreeMap<PersonId, Look>,
    /// What reading the ground took, and what the looking did.
    pub took: [Duration; 2],
}

/// None if whoever was to look is not here any more.
#[cfg(any(feature = "viewer", test))]
type Reply = Result<Option<Answer>, String>;

enum Ask {
    #[cfg(any(feature = "viewer", test))]
    View(Question, Sender<Reply>),
    Look(Round, Sender<Seen>),
}

pub(super) struct Watcher {
    ask: Option<Sender<Ask>>,
    thread: Option<thread::JoinHandle<()>>,
}

impl Watcher {
    pub fn spawn(side: i32, mut source: Source) -> Result<Self, String> {
        let (ask, questions) = mpsc::channel::<Ask>();
        let thread = thread::Builder::new()
            .name("sight".into())
            .spawn(move || {
                let mut held: Option<(Arc<Navigation>, Stands)> = None;
                for ask in questions {
                    let layout = match &ask {
                        #[cfg(any(feature = "viewer", test))]
                        Ask::View(question, _) => &question.asked.layout,
                        Ask::Look(round, _) => &round.asked.layout,
                    };
                    // Any edit may change what stands anywhere: a road can
                    // move a stall two regions off.
                    if held.as_ref().is_none_or(|(l, _)| !Arc::ptr_eq(l, layout)) {
                        held = Some((layout.clone(), Stands::new(side)));
                    }
                    let (_, stands) = held.as_mut().expect("just held");
                    // Nobody listens once the player has moved on.
                    match ask {
                        #[cfg(any(feature = "viewer", test))]
                        Ask::View(question, reply) => {
                            let _ = reply.send(answer(question, stands, &mut source));
                        }
                        Ask::Look(round, reply) => {
                            let _ = reply.send(look(round, stands, &mut source));
                        }
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Self {
            ask: Some(ask),
            thread: Some(thread),
        })
    }

    #[cfg(any(feature = "viewer", test))]
    pub fn ask(&self, question: Question) -> Result<Receiver<Reply>, String> {
        let (tx, rx) = mpsc::channel();
        self.send(Ask::View(question, tx))?;
        Ok(rx)
    }

    pub fn look(&self, round: Round) -> Result<Receiver<Seen>, String> {
        let (tx, rx) = mpsc::channel();
        self.send(Ask::Look(round, tx))?;
        Ok(rx)
    }

    fn send(&self, ask: Ask) -> Result<(), String> {
        let to = self.ask.as_ref().expect("open until dropped");
        to.send(ask).map_err(|e| e.to_string())
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        self.ask = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Read the ground in reach of an eye before anyone looks, so the answer
/// never depends on which of it something else had loaded.
fn read(
    stands: &mut Stands,
    source: &mut impl Ground,
    asked: &Asked,
    [at, step]: [DVec2; 2],
) -> Result<(), String> {
    for key in stands.missing(at, step) {
        stands.hold(key, source.tile(key, asked)?);
    }
    Ok(())
}

/// Whom and which squares of ground each of them sees from where they are.
fn look(round: Round, stands: &mut Stands, source: &mut Source) -> Seen {
    let began = Instant::now();
    let reach = crate::sightings::rules().reach;
    let reach2 = reach * reach;
    let mut glimpses = Vec::new();
    for looker in round.lookers {
        let (by, feet) = (looker.who, looker.feet);
        read(stands, source, &round.asked, [feet, DVec2::ZERO])?;
        let eye =
            (stands.eye(&Post::Afoot(feet.to_array()))).ok_or("point outside baked terrain")?;
        let mut lamps = None;
        let mut sees = |at: DVec2| {
            feet.distance_squared(at) <= reach2
                && stands.sees_only(&eye, at, None, &round.asked.air, &mut lamps, feet, reach)
                    == Look::Seen
        };
        let seen = |all: &[(PersonId, DVec2)], sees: &mut dyn FnMut(DVec2) -> bool| -> Vec<_> {
            all.iter()
                .filter(|(who, at)| *who != by && sees(*at))
                .map(|(who, at)| (who.clone(), at.to_array()))
                .collect()
        };
        let sought = seen(&looker.seeks, &mut sees);
        if !looker.tells {
            glimpses.push(Glimpse {
                by,
                people: Vec::new(),
                empty: Vec::new(),
                ground: Vec::new(),
                sought,
            });
            continue;
        }
        let people = seen(&round.others, &mut sees);
        let empty = (round.places.iter().copied())
            .filter(|place| {
                let there = |at: DVec2| at.distance(DVec2::from(*place)) < THERE;
                !people.iter().any(|(_, at)| there(DVec2::from(*at))) && sees(DVec2::from(*place))
            })
            .collect();
        let mut ground = Vec::new();
        if let Some(grid) = &round.ground
            && grid.across > 0
        {
            let sq = f64::from(grid.square);
            let last = (grid.across - 1) as f64;
            let min_x = ((feet.x - reach - grid.corner) / sq - 0.5).floor().max(0.);
            let max_x = ((feet.x + reach - grid.corner) / sq - 0.5).ceil().min(last);
            let min_z = ((feet.y - reach - grid.corner) / sq - 0.5).floor().max(0.);
            let max_z = ((feet.y + reach - grid.corner) / sq - 0.5).ceil().min(last);
            if min_x <= max_x && min_z <= max_z {
                let (x0, x1) = (min_x as usize, max_x as usize);
                let (z0, z1) = (min_z as usize, max_z as usize);
                for z in z0..=z1 {
                    let row = z * grid.across;
                    for x in x0..=x1 {
                        let at = (DVec2::new(x as f64, z as f64) + 0.5) * sq + grid.corner;
                        if sees(at) {
                            ground.push((row + x) as u32);
                        }
                    }
                }
            }
        }
        glimpses.push(Glimpse {
            by,
            people,
            empty,
            ground,
            sought,
        });
    }
    Ok((glimpses, began.elapsed()))
}

/// The eye of whoever is to look, over ground that is read by then. None if
/// they are not here.
pub(super) fn eye(
    question: &Question,
    stands: &mut Stands,
    source: &mut impl Ground,
) -> Result<Option<Eye>, String> {
    let post = match (&question.viewer, question.feet) {
        (Viewer::Tower(id), _) => {
            let Some((center, size)) = source.tower(id, question.asked.revision)? else {
                return Ok(None);
            };
            Post::Atop {
                id: id.clone(),
                center: center.to_array(),
                half: (size * 0.5).to_array(),
            }
        }
        (_, feet) => Post::Afoot(feet.ok_or("a person stands somewhere")?.to_array()),
    };
    let (at, step) = match &post {
        Post::Afoot(at) => (DVec2::from(*at), DVec2::ZERO),
        Post::Atop { center, half, .. } => (DVec2::from(*center), DVec2::from(*half)),
    };
    read(stands, source, &question.asked, [at, step])?;
    Ok(Some(
        stands.eye(&post).ok_or("point outside baked terrain")?,
    ))
}

impl Question {
    /// Who else is in reach of `eye`, and whether they are seen.
    #[cfg(any(feature = "viewer", test))]
    pub(super) fn people(&self, stands: &Stands, eye: &Eye) -> BTreeMap<PersonId, Look> {
        let me = match &self.viewer {
            Viewer::Person(id) => Some(id),
            Viewer::Tower(_) => None,
        };
        let center = eye.at.xz();
        let reach = crate::sight::tune::REACH + eye.step.max_element();
        let mut lamps = None;
        (self.people.iter())
            .filter(|(id, _)| Some(id) != me)
            .map(|(id, at)| {
                let look =
                    stands.sees_only(eye, *at, None, &self.asked.air, &mut lamps, center, reach);
                (id.clone(), look)
            })
            .filter(|(_, look)| *look != Look::Far)
            .collect()
    }

    /// The one point asked about.
    pub(super) fn point(&self, stands: &Stands, eye: &Eye) -> Option<Sighting> {
        (self.at).map(|(at, height)| stands.sees(eye, at, height, &self.asked.air))
    }
}

#[cfg(any(feature = "viewer", test))]
fn answer(question: Question, stands: &mut Stands, source: &mut Source) -> Reply {
    let began = Instant::now();
    let Some(eye) = eye(&question, stands, source)? else {
        return Ok(None);
    };
    let read = began.elapsed();
    let air = &question.asked.air;
    let point = question.point(stands, &eye);
    let all = crate::sight::tune::REACH;
    let view = question.at.is_none().then(|| stands.view(&eye, air, all));
    let people = question.people(stands, &eye);
    let took = [read, began.elapsed() - read];
    Ok(Some(Answer {
        question,
        eye: eye.at,
        point,
        view,
        people,
        took,
    }))
}

#[cfg(any(feature = "viewer", test))]
impl Cache {
    /// What to ask now for `viewer`: all they see, or one point of it. None
    /// if they are not here.
    pub(crate) fn sight_question(
        &self,
        viewer: &Viewer,
        at: Option<(DVec2, Option<f64>)>,
    ) -> Result<Option<Question>, String> {
        Question::new(
            viewer.clone(),
            self.listing()?,
            at,
            self.side,
            self.asked()?,
        )
    }

    #[cfg(feature = "viewer")]
    pub(crate) fn has_tower(&self, id: &str) -> Result<bool, String> {
        Ok(self.worker.tower(id, self.revision)?.is_some())
    }

    pub(crate) fn ask_sight(&mut self, question: Question) -> Result<Receiver<Reply>, String> {
        self.worker.watcher(self.side)?.ask(question)
    }

    /// Ask and wait. For a typed query, never within a frame.
    pub(crate) fn sight(
        &mut self,
        viewer: &Viewer,
        at: Option<(DVec2, Option<f64>)>,
    ) -> Result<Answer, String> {
        let missing = || viewer.missing();
        let question = self.sight_question(viewer, at)?.ok_or_else(missing)?;
        let reply = self.ask_sight(question)?.recv();
        reply.map_err(|e| e.to_string())??.ok_or_else(missing)
    }
}
