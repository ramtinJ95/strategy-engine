//! Answers what someone in the live valley sees, on a thread of its own. The
//! storage owner hands it one region at a time between its other work, so
//! neither a frame nor an edit ever waits for a view.
use super::{
    Cache, Navigation,
    sightings::{Round, Seen},
    worker::Stands as Source,
};
use crate::{
    At, PersonId,
    environment::Seeing,
    sight::{Eye, Look, Post, Sighting, Stands, View},
    sightings::Glimpse,
};
use glam::{DVec2, DVec3};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    sync::Arc,
    sync::mpsc::{self, Receiver, Sender},
    thread,
    time::{Duration, Instant},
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
pub(crate) struct Asked {
    pub air: Seeing,
    pub(super) layout: Arc<Navigation>,
    pub(super) revision: i64,
}

pub(crate) struct Question {
    pub(super) viewer: Viewer,
    /// Where a person's feet are. A tower is found by its id.
    pub(super) feet: Option<DVec2>,
    /// Whoever is out on the ground.
    people: Vec<(PersonId, DVec2)>,
    /// One point to look at, else all the ground around.
    at: Option<(DVec2, Option<f64>)>,
    asked: Asked,
}

impl Question {
    #[cfg(feature = "viewer")]
    pub fn viewer(&self) -> &Viewer {
        &self.viewer
    }

    /// Whether `self` can stand for what is asked now.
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
    pub fn stands(&self, now: &Self) -> bool {
        self.viewer == now.viewer && Arc::ptr_eq(&self.asked.layout, &now.asked.layout)
    }
}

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
type Reply = Result<Option<Answer>, String>;

enum Ask {
    View(Question, Sender<Reply>),
    Look(Round, Sender<Seen>),
}

pub(super) struct Watcher {
    ask: Option<Sender<Ask>>,
    thread: Option<thread::JoinHandle<()>>,
}

impl Watcher {
    pub fn spawn(side: i32, source: Source) -> Result<Self, String> {
        let (ask, questions) = mpsc::channel::<Ask>();
        let thread = thread::Builder::new()
            .name("sight".into())
            .spawn(move || {
                let mut held: Option<(Arc<Navigation>, Stands)> = None;
                for ask in questions {
                    let layout = match &ask {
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
                        Ask::View(question, reply) => {
                            let _ = reply.send(answer(question, stands, &source));
                        }
                        Ask::Look(round, reply) => {
                            let _ = reply.send(look(round, stands, &source));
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
    source: &Source,
    asked: &Asked,
    [at, step]: [DVec2; 2],
) -> Result<(), String> {
    for key in stands.missing(at, step) {
        stands.hold(key, source.tile(key, &asked.layout, asked.revision)?);
    }
    Ok(())
}

/// Whom and which squares of ground each of them sees from where they are.
fn look(round: Round, stands: &mut Stands, source: &Source) -> Seen {
    let began = Instant::now();
    let reach = crate::sightings::rules().reach;
    let mut glimpses = Vec::new();
    for (by, feet) in round.lookers {
        read(stands, source, &round.asked, [feet, DVec2::ZERO])?;
        let eye =
            (stands.eye(&Post::Afoot(feet.to_array()))).ok_or("point outside baked terrain")?;
        let sees = |at: DVec2| {
            feet.distance_squared(at) <= reach * reach
                && stands.sees(&eye, at, None, &round.asked.air).look == Look::Seen
        };
        let people: Vec<_> = (round.others.iter())
            .filter(|(who, at)| *who != by && sees(*at))
            .map(|(who, at)| (who.clone(), at.to_array()))
            .collect();
        let empty = (round.places.iter().copied())
            .filter(|place| {
                let there = |at: DVec2| at.distance(DVec2::from(*place)) < THERE;
                !people.iter().any(|(_, at)| there(DVec2::from(*at))) && sees(DVec2::from(*place))
            })
            .collect();
        let ground = (0..).zip(&round.squares).filter(|(_, at)| sees(**at));
        let ground = ground.map(|(i, _)| i).collect();
        glimpses.push(Glimpse {
            by,
            people,
            empty,
            ground,
        });
    }
    Ok((glimpses, began.elapsed()))
}

fn answer(question: Question, stands: &mut Stands, source: &Source) -> Reply {
    let began = Instant::now();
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
    let read = began.elapsed();
    let eye: Eye = stands.eye(&post).ok_or("point outside baked terrain")?;
    let air = &question.asked.air;
    let point = (question.at).map(|(at, height)| stands.sees(&eye, at, height, air));
    let view = question.at.is_none().then(|| stands.view(&eye, air));
    let me = match &question.viewer {
        Viewer::Person(id) => Some(id),
        Viewer::Tower(_) => None,
    };
    let people = (question.people.iter())
        .filter(|(id, _)| Some(id) != me)
        .map(|(id, at)| (id.clone(), stands.sees(&eye, *at, None, air).look))
        .filter(|(_, look)| *look != Look::Far)
        .collect();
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

impl Cache {
    /// What to ask now for `viewer`: all they see, or one point of it. None
    /// if they are not here.
    pub(crate) fn sight_question(
        &self,
        viewer: &Viewer,
        at: Option<(DVec2, Option<f64>)>,
    ) -> Result<Option<Question>, String> {
        let asked = self.asked()?;
        if let Viewer::Person(id) = viewer {
            match self.people.get(id) {
                None => return Ok(None),
                Some(p) if !p.kind.sees() => return Err(format!("{id} sees nothing")),
                Some(_) => {}
            }
        }
        let feet = match viewer {
            Viewer::Tower(_) => None,
            Viewer::Person(id) => Some(match self.person(id)?.at {
                At::Ground(at) => at.into(),
                At::Site(site) => {
                    let door = asked.layout.paths.get(&site);
                    let (door, outside) = door.ok_or("a building without a door")?.line;
                    door + (outside - door).normalize() * LEAN
                }
            }),
        };
        if let Some((at, _)) = at {
            super::check_point(self.side, at)?;
        }
        let out = |p: crate::Listed| match p.at {
            At::Ground(at) => Some((p.id, at.into())),
            At::Site(_) => None,
        };
        Ok(Some(Question {
            viewer: viewer.clone(),
            feet,
            people: self.listing()?.into_iter().filter_map(out).collect(),
            at,
            asked,
        }))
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
