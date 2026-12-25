//! One credit each for presentation and simulation, held until publication.
//! Tagged requests share the exclusive storage owner. Each lane (and save)
//! has its own reply slot so neither can block the other on a full result.
use super::{
    Change, Chunk, Key, Probe, Reading,
    harm::Part,
    physical::{Answer, Owners, Prepared, Request, Simulation, Stats, Stood, Town},
    sight::{Asked, Ground, Watcher},
    storage::{Header, Store},
};
use crate::{render::RegionMeshes, sight::Tile, state::Held};
use glam::{DVec2, DVec3};
use std::{
    collections::BTreeSet,
    sync::Arc,
    sync::atomic::{AtomicUsize, Ordering::Relaxed},
    sync::mpsc::{self, Receiver, SyncSender, TryRecvError},
    thread,
};

type Saved = Result<(i64, BTreeSet<Key>), String>;
type Loaded = (u64, Result<(Chunk, Option<RegionMeshes>), String>);
pub(super) type LiveResult = Result<super::physical::Answer, String>;
pub(super) type FollowResult = Result<super::physical::Followed, String>;
type Setup = (Result<Prepared, String>, Stats);
#[cfg(test)]
type Run = Box<dyn FnOnce(&mut Simulation, &mut Store, &Header) + Send>;
enum Job {
    Stop,
    #[cfg(test)]
    Run(Run),
    Load(Key),
    Probe(i64, Probe, Option<Arc<super::Navigation>>),
    Copy(std::path::PathBuf, SyncSender<Result<(), String>>),
    Prepare(i64, Request, Arc<super::Navigation>, SyncSender<Setup>),
    /// A delivery that starts while frames go on.
    Start(
        i64,
        Request,
        super::Action,
        Arc<super::Navigation>,
        SyncSender<LiveResult>,
    ),
    Live(
        i64,
        super::Action,
        Arc<super::Navigation>,
        Option<Box<Prepared>>,
        SyncSender<LiveResult>,
    ),
    /// What follows from a tick, by the session itself.
    FollowUp(
        i64,
        super::physical::FollowUp,
        Arc<super::Navigation>,
        Option<Box<Prepared>>,
        SyncSender<FollowResult>,
    ),
    /// Ordered work that is done, and is to stand, as this edit.
    Stand(
        i64,
        usize,
        super::Action,
        Arc<super::Navigation>,
        Box<Prepared>,
        SyncSender<LiveResult>,
    ),
    /// What a tick brought, for the rule to hear.
    Hear(Box<Hearing>, SyncSender<Heard>),
    /// A road or a gate that the rule closed or opened then, and the session
    /// took.
    Publish(Box<super::physical::Closure>),
    Save(
        Vec<Change>,
        Option<Arc<Owners>>,
        Option<Arc<super::Navigation>>,
        SyncSender<Saved>,
    ),
    /// The town with this layout, for a save.
    Town(Arc<super::Navigation>, SyncSender<Result<Town, String>>),
    /// A saved town, to stand in place of the package's own.
    Settle(Box<Town>, SyncSender<Result<Stood, String>>),
    /// Whether what stands has these parts.
    Parts(Vec<Part>, SyncSender<Result<Vec<Part>, String>>),
    /// What stands in one region, for sight.
    Tile(
        Key,
        Arc<super::Navigation>,
        i64,
        SyncSender<Result<Arc<Tile>, String>>,
    ),
    Tower(
        String,
        i64,
        SyncSender<Result<Option<(DVec2, DVec2)>, String>>,
    ),
}

/// The queue of the storage owner, which knows whether anything waits in it.
#[derive(Clone)]
struct Jobs(SyncSender<Job>, Waiting);

/// How many jobs are not taken up yet.
pub(super) type Waiting = Arc<AtomicUsize>;

impl Jobs {
    fn send(&self, job: Job) -> Result<(), &'static str> {
        self.1.fetch_add(1, Relaxed);
        self.0.send(job).map_err(|_| "the region worker stopped")
    }

    fn try_send(&self, job: Job) -> Result<(), String> {
        self.1.fetch_add(1, Relaxed);
        self.0.try_send(job).map_err(|e| {
            self.1.fetch_sub(1, Relaxed);
            e.to_string()
        })
    }
}

/// The sight thread's way to the storage owner. It has one request out at a
/// time, for which the queue keeps a place.
pub(super) struct Stands(Jobs);

impl Ground for Stands {
    fn tile(&mut self, key: Key, asked: &Asked) -> Result<Arc<Tile>, String> {
        self.get(|tx| Job::Tile(key, asked.layout.clone(), asked.revision, tx))
    }

    fn tower(&mut self, id: &str, revision: i64) -> Result<Option<(DVec2, DVec2)>, String> {
        self.get(|tx| Job::Tower(id.into(), revision, tx))
    }
}

impl Stands {
    fn get<T>(&self, job: impl FnOnce(SyncSender<Result<T, String>>) -> Job) -> Result<T, String> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.0.send(job(tx)).map_err(|e| e.to_string())?;
        rx.recv().map_err(|e| e.to_string())?
    }
}

pub(super) type Heard = Result<super::physical::Heard, String>;

/// A tick with news, and the rule that is to hear it.
pub(super) struct Hearing {
    pub news: Vec<crate::script::News>,
    pub slot: crate::script::Slot,
    pub prepared: Prepared,
    pub people: crate::people::People,
    /// The valley's time, what it was told by then, and the layout and the
    /// air that anybody looks at.
    pub now: crate::sightings::Moment,
    pub book: crate::sightings::Book,
    pub tellers: crate::script::Tellers,
    pub harm: std::collections::BTreeMap<super::harm::Part, crate::harm::Condition>,
    pub asked: super::sight::Asked,
}

pub(super) struct Worker {
    /// Dropped before the storage owner it asks.
    watcher: Option<Watcher>,
    thread: Option<thread::JoinHandle<()>>,
    jobs: Jobs,
    ready: Receiver<Loaded>,
    physical: Receiver<(Result<Reading, String>, Stats)>,
    probing: Option<i64>,
    #[cfg(test)]
    pub stats: Stats,
    staged: Option<Loaded>,
    pub pending: Option<(Key, i64)>,
    pub navigation: Option<Arc<super::Navigation>>,
    /// The package's road beds and decks as baked. Navigation carries what
    /// play has laid since; a package without one keeps these.
    pub laid: Arc<super::navigation::Laid>,
    /// How far the widest plot of a loaded town reaches.
    pub reach: f32,
    /// How many edits can be undone.
    pub undos: usize,
    #[cfg(test)]
    pub requests: u64,
}

impl Held for Worker {
    type State = Town;

    fn fetch(&self) -> Result<Town, String> {
        let nav = (self.navigation.clone()).ok_or("package has no navigation section")?;
        self.ask(|tx| Job::Town(nav, tx))
    }

    fn give_back(&mut self, town: Town) -> Result<(), String> {
        let (nav, reach, undos) = self.ask(|tx| Job::Settle(Box::new(town), tx))?;
        (self.navigation, self.reach, self.undos) = (Some(nav), reach, undos);
        Ok(())
    }
}

// Each region paints the cells it owns from its own ground, so a ribbon or
// a deck across a seam survives eviction and reload of either side.
fn region_meshes(
    header: &Header,
    sim: &Simulation,
    key: Key,
    chunk: &Chunk,
) -> Result<RegionMeshes, String> {
    let side = i32::from(header.recipe.side);
    RegionMeshes::prepare_with::<false>(&chunk.grid, &chunk.sites, sim.surface())
        .with_roads(
            sim.laid.roads.iter(),
            sim.surface(),
            &sim.laid.legs,
            region_cell(side, key, &chunk.grid),
        )
        .map_err(str::to_owned)
}

pub(super) fn region_cell(
    side: i32,
    key: Key,
    grid: &crate::terrain::Lattice,
) -> impl Fn(DVec2) -> Option<[DVec3; 4]> + '_ {
    move |nw| {
        (super::owner(side, nw + 0.5) == key).then(|| {
            [nw, nw + DVec2::X, nw + 1., nw + DVec2::Y]
                .map(|q| DVec3::new(q.x, grid.map_height(side, q), q.y))
        })
    }
}

impl Worker {
    pub fn spawn(mut store: Store, render: bool, header: Header) -> Result<Self, String> {
        let (start, opened) = mpsc::sync_channel(1);
        // One load, one edit or probe, one read for sight, and the news of a
        // tick for a rule.
        let (jobs, rx) = mpsc::sync_channel(4);
        let waiting = Waiting::default();
        let jobs = Jobs(jobs, waiting.clone());
        let (send, ready) = mpsc::sync_channel(1);
        let (answer, physical) = mpsc::sync_channel(1);
        #[cfg(test)]
        let wider = crate::routes::WIDER.get();
        let thread = thread::Builder::new()
            .name("regions".into())
            .spawn(move || {
                #[cfg(test)]
                crate::routes::WIDER.set(wider);
                // Loads can be queued on either side of a live edit, at
                // the same save revision. Tag the layout actually read.
                let mut layout = 0;
                // The sweep in progress and the layout whose props it meets.
                let mut swept = None;
                let mut sim = match Simulation::new(&header) {
                    Ok(sim) => sim,
                    Err(e) => {
                        let _ = start.send(Err(e.to_string()));
                        return;
                    }
                };
                let mut navigation = store.navigation(&header).map_err(|e| e.to_string());
                // A pass alone cannot describe a second graded landing.
                // Snapping and authoritative edits share the baker's bench.
                if let Ok(Some(nav)) = &mut navigation {
                    if let Some(field) = sim.surface() {
                        nav.bench = field.bench;
                    }
                    nav.laid = sim.laid.clone();
                }
                let _ = start.send(navigation.map(|nav| (nav, sim.laid.clone())));
                loop {
                    // Between CPU pages service one pending load/save, then
                    // advance the cast even under sustained camera movement.
                    let job = if sim.busy() {
                        rx.try_recv().ok()
                    } else {
                        rx.recv().ok()
                    };
                    if job.is_some() {
                        waiting.fetch_sub(1, Relaxed);
                    }
                    match job {
                        None if !sim.busy() => break,
                        None => {}
                        Some(Job::Stop) => break,
                        #[cfg(test)]
                        Some(Job::Run(run)) => run(&mut sim, &mut store, &header),
                        Some(Job::Probe(revision, probe, nav)) => {
                            swept = match (&probe, nav) {
                                (Probe::Sweep { from, to, size }, Some(nav)) => {
                                    Some((revision, [*from, *to, *size], nav))
                                }
                                _ => None,
                            };
                            if let Err(e) = sim.start(&store, revision, probe) {
                                let _ = answer.send((Err(e.to_string()), sim.stats));
                            }
                        }
                        Some(Job::Copy(path, reply)) => {
                            let _ = reply.send(store.copy(&path).map_err(|e| e.to_string()));
                        }
                        Some(Job::Prepare(revision, request, nav, reply)) => {
                            let result = request.run(&mut sim, &store, &nav, revision);
                            let _ = reply.send((result, sim.stats));
                        }
                        Some(Job::Start(revision, request, action, nav, reply)) => {
                            let started = request.run(&mut sim, &store, &nav, revision);
                            let update = started.map(super::physical::Update::Delivery);
                            let _ = reply.send(update.map(|update| Answer { action, update }));
                        }
                        Some(Job::Live(revision, action, nav, trial, reply)) => {
                            sim.aim = action.aims().then(|| (waiting.clone(), false));
                            let update = super::physical::prepare(
                                action.clone(),
                                trial.map(|p| *p),
                                &mut sim,
                                &mut store,
                                &nav,
                                &header,
                                revision,
                            );
                            if let Some(nav) = update.as_ref().ok().and_then(|u| u.repaints()) {
                                layout += 1;
                                sim.laid = nav.laid.clone();
                            }
                            let gave_way = sim.aim.take().is_some_and(|(_, gave_way)| gave_way);
                            let _ = reply.send(match gave_way {
                                true => Err(super::GAVE_WAY.into()),
                                false => update.map(|update| Answer { action, update }),
                            });
                        }
                        Some(Job::FollowUp(revision, follow, nav, trial, reply)) => {
                            let followed = super::physical::follow_up(
                                follow,
                                trial.map(|p| *p),
                                &mut sim,
                                &mut store,
                                &nav,
                                &header,
                                revision,
                            );
                            let _ = reply.send(followed);
                        }
                        Some(Job::Stand(revision, build, action, nav, trial, reply)) => {
                            let update = super::physical::stand(
                                build, *trial, &mut sim, &mut store, &nav, &header, revision,
                            );
                            if let Some(nav) = update.as_ref().ok().and_then(|u| u.repaints()) {
                                layout += 1;
                                sim.laid = nav.laid.clone();
                            }
                            let _ = reply.send(update.map(|update| Answer { action, update }));
                        }
                        Some(Job::Hear(hearing, reply)) => {
                            let heard =
                                super::physical::hear(*hearing, &mut sim, &mut store, &header);
                            let _ = reply.send(heard);
                        }
                        Some(Job::Publish(closure)) => {
                            if !closure.dirty.is_empty() {
                                layout += 1;
                                sim.laid = closure.navigation.laid.clone();
                            }
                            closure.publish(&mut sim, &mut store);
                        }
                        Some(Job::Load(key)) => {
                            let result = store
                                .load(key)
                                .map_err(|e| e.to_string())
                                .and_then(|chunk| {
                                    let buffers = render
                                        .then(|| region_meshes(&header, &sim, key, &chunk))
                                        .transpose()?;
                                    Ok((chunk, buffers))
                                })
                                .map_err(|e| format!("region {key:?}: {e}"));
                            if send.send((layout, result)).is_err() {
                                break;
                            }
                        }
                        Some(Job::Tile(key, nav, revision, reply)) => {
                            let _ = reply.send(sim.tile(&store, &nav, revision, key));
                        }
                        Some(Job::Town(layout, reply)) => {
                            let _ = reply.send(Town::of(layout, &store));
                        }
                        Some(Job::Settle(town, reply)) => {
                            let stood = town.stand(&mut sim, &mut store, &header);
                            if let Ok((nav, ..)) = &stood {
                                sim.laid = nav.laid.clone();
                            }
                            let _ = reply.send(stood);
                        }
                        Some(Job::Parts(parts, reply)) => {
                            let gone = (parts.into_iter())
                                .filter_map(|at| match store.has_part(&at) {
                                    Ok(true) => None,
                                    Ok(false) => Some(Ok(at)),
                                    Err(e) => Some(Err(e)),
                                })
                                .collect();
                            let _ = reply.send(gone);
                        }
                        Some(Job::Tower(id, revision, reply)) => {
                            let _ = reply.send(sim.tower(&store, &id, revision));
                        }
                        Some(Job::Save(edits, active, nav, reply)) => {
                            let saved = store
                                .save(edits, active.as_deref(), nav.as_deref())
                                .map_err(|e| e.to_string());
                            if let Ok((revision, _)) = &saved {
                                sim.revision = *revision;
                            }
                            let _ = reply.send(saved);
                        }
                    }
                    if let Some(result) = sim.step(&store).transpose() {
                        let mut result = result.map_err(|e| e.to_string());
                        if let Ok(Reading::Sweep { impacts }) = &mut result
                            && let Some((revision, line, nav)) = swept.take()
                            && let Err(e) = super::physical::probe_props(
                                &mut sim, &store, &nav, revision, line, impacts,
                            )
                        {
                            result = Err(e);
                        }
                        let _ = answer.send((result, sim.stats));
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        let mut worker = Self {
            watcher: None,
            thread: Some(thread),
            jobs,
            ready,
            physical,
            probing: None,
            #[cfg(test)]
            stats: Stats::default(),
            staged: None,
            pending: None,
            navigation: None,
            laid: Arc::default(),
            reach: 0.,
            undos: 0,
            #[cfg(test)]
            requests: 0,
        };
        // Opening is a barrier. On rejection Drop joins the storage owner.
        let (navigation, laid) = opened.recv().map_err(|e| e.to_string())??;
        worker.navigation = navigation.map(Arc::new);
        worker.laid = laid;
        Ok(worker)
    }

    /// Ask the storage owner, and wait for the answer.
    fn ask<T>(&self, job: impl FnOnce(SyncSender<Result<T, String>>) -> Job) -> Result<T, String> {
        Stands(self.jobs.clone()).get(job)
    }

    /// Whoever works out what is seen, from the first question on.
    pub fn watcher(&mut self, side: i32) -> Result<&Watcher, String> {
        if self.watcher.is_none() {
            self.watcher = Some(Watcher::spawn(side, Stands(self.jobs.clone()))?);
        }
        Ok(self.watcher.as_ref().expect("just started"))
    }

    /// Where a tower stands. Waits for the storage owner.
    #[cfg(feature = "viewer")]
    pub fn tower(&self, id: &str, revision: i64) -> Result<Option<(DVec2, DVec2)>, String> {
        Stands(self.jobs.clone()).tower(id, revision)
    }

    pub fn navigation(&self) -> Result<&super::Navigation, String> {
        self.navigation
            .as_deref()
            .ok_or_else(|| "package has no navigation section".into())
    }

    pub fn request(&mut self, key: Key, revision: i64) -> Result<(), String> {
        debug_assert!(self.pending.is_none());
        self.jobs
            .try_send(Job::Load(key))
            .map_err(|e| e.to_string())?;
        self.pending = Some((key, revision));
        #[cfg(test)]
        {
            self.requests += 1;
        }
        Ok(())
    }

    // Explicit tool barriers only. Stage the one outstanding result
    // between frames; publication still goes through the normal pump.
    pub fn stage(&mut self, deadline: Option<std::time::Instant>) -> Result<(), String> {
        if self.pending.is_some() && self.staged.is_none() {
            self.staged = Some(match deadline {
                Some(end) => self
                    .ready
                    .recv_timeout(end.saturating_duration_since(std::time::Instant::now()))
                    .map_err(|e| format!("waiting for region: {e}"))?,
                None => self.ready.recv().map_err(|e| e.to_string())?,
            });
        }
        Ok(())
    }

    pub fn take(&mut self) -> Result<Option<(Key, i64, Loaded)>, String> {
        let Some((key, revision)) = self.pending else {
            return Ok(None);
        };
        let result = if let Some(result) = self.staged.take() {
            result
        } else {
            #[cfg(test)]
            if super::STAGED_ONLY.get() {
                return Ok(None);
            }
            match self.ready.try_recv() {
                Ok(data) => data,
                Err(TryRecvError::Empty) => return Ok(None),
                Err(e) => return Err(e.to_string()),
            }
        };
        self.pending = None;
        Ok(Some((key, revision, result)))
    }

    pub fn submit(&mut self, revision: i64, probe: Probe) -> Result<(), String> {
        if self.probing.is_some() {
            return Err("physical read already pending".into());
        }
        self.jobs
            .try_send(Job::Probe(revision, probe, self.navigation.clone()))
            .map_err(|e| e.to_string())?;
        self.probing = Some(revision);
        Ok(())
    }

    // Headless tool barrier only. A complete answer may still have been
    // overtaken by a save before publication.
    pub fn finish(&mut self, revision: i64) -> Result<Reading, String> {
        let issued = self.probing.take().ok_or("no physical read pending")?;
        let (answer, _stats) = self.physical.recv().map_err(|e| e.to_string())?;
        #[cfg(test)]
        {
            self.stats = _stats;
        }
        if revision != issued {
            return Err("stale physical read".into());
        }
        answer
    }

    // Tool barrier. The worker holds the only connection and this borrow
    // excludes publication of a new save revision until the answer returns.
    pub fn prepare(&mut self, revision: i64, request: Request) -> Result<Prepared, String> {
        let rx = self.request_setup(|nav, tx| Job::Prepare(revision, request, nav, tx))?;
        let (result, _stats) = rx.recv().map_err(|e| e.to_string())?;
        #[cfg(test)]
        {
            self.stats = _stats;
        }
        result
    }

    pub fn start(
        &self,
        revision: i64,
        request: Request,
        action: super::Action,
    ) -> Result<Receiver<LiveResult>, String> {
        self.request_setup(|nav, tx| Job::Start(revision, request, action, nav, tx))
    }

    pub fn live(
        &self,
        revision: i64,
        action: super::Action,
        prepared: Option<&Prepared>,
    ) -> Result<Receiver<LiveResult>, String> {
        self.request_setup(|nav, tx| {
            Job::Live(revision, action, nav, prepared.cloned().map(Box::new), tx)
        })
    }

    pub fn stand(
        &self,
        revision: i64,
        build: usize,
        prepared: Prepared,
        edit: super::Action,
    ) -> Result<Receiver<LiveResult>, String> {
        let prepared = Box::new(prepared);
        self.request_setup(|nav, tx| Job::Stand(revision, build, edit, nav, prepared, tx))
    }

    /// The answer to what follows from a tick, after all that was asked
    /// before it: a preview that is still out must not change what happens.
    pub fn follow_up(
        &self,
        revision: i64,
        action: super::Action,
        prepared: Option<&Prepared>,
    ) -> Result<Receiver<LiveResult>, String> {
        let prepared = prepared.cloned().map(Box::new);
        self.after_tick(|nav, tx| Job::Live(revision, action, nav, prepared, tx))
    }

    /// The same for what the session does by itself.
    pub fn derive(
        &self,
        revision: i64,
        follow: super::physical::FollowUp,
        prepared: Option<&Prepared>,
    ) -> Result<Receiver<FollowResult>, String> {
        let prepared = prepared.cloned().map(Box::new);
        self.after_tick(|nav, tx| Job::FollowUp(revision, follow, nav, prepared, tx))
    }

    fn after_tick<T>(
        &self,
        job: impl FnOnce(Arc<super::Navigation>, SyncSender<T>) -> Job,
    ) -> Result<Receiver<T>, String> {
        let nav = (self.navigation.clone()).ok_or("package has no navigation section")?;
        let (tx, rx) = mpsc::sync_channel(1);
        self.jobs.send(job(nav, tx)).map_err(|e| e.to_string())?;
        Ok(rx)
    }

    /// Do this where the land is.
    #[cfg(test)]
    pub fn run<T: Send + 'static>(
        &self,
        run: impl FnOnce(&mut Simulation, &mut Store, &Header) -> T + Send + 'static,
    ) -> T {
        let (tx, rx) = mpsc::sync_channel(1);
        let job = move |sim: &mut _, store: &mut _, header: &_| {
            let _ = tx.send(run(sim, store, header));
        };
        self.jobs.send(Job::Run(Box::new(job))).unwrap();
        rx.recv().unwrap()
    }

    /// Nothing asked after this is answered before what it returns is dropped.
    #[cfg(test)]
    pub fn hold(&self) -> impl Sized + use<> {
        // With no room for the answer, the worker waits for it to be taken.
        let (tx, rx) = mpsc::sync_channel(0);
        self.jobs.send(Job::Tower(String::new(), 0, tx)).unwrap();
        rx
    }

    pub fn hear(&self, hearing: Hearing) -> Result<Receiver<Heard>, String> {
        let (tx, rx) = mpsc::sync_channel(1);
        (self.jobs.try_send(Job::Hear(Box::new(hearing), tx))).map_err(|e| e.to_string())?;
        Ok(rx)
    }

    /// Everything asked after this finds it closed or opened.
    pub fn publish(&self, closure: super::physical::Closure) -> Result<(), String> {
        (self.jobs.send(Job::Publish(Box::new(closure)))).map_err(|e| e.to_string())
    }

    fn request_setup<T>(
        &self,
        job: impl FnOnce(Arc<super::Navigation>, SyncSender<T>) -> Job,
    ) -> Result<Receiver<T>, String> {
        if self.probing.is_some() {
            return Err("physical read already pending".into());
        }
        let nav = self
            .navigation
            .clone()
            .ok_or("package has no navigation section")?;
        let (tx, rx) = mpsc::sync_channel(1);
        self.jobs
            .try_send(job(nav, tx))
            .map_err(|e| e.to_string())?;
        Ok(rx)
    }

    /// Those of these parts under whose site's name nothing stands. A site
    /// that stands and has no such part, by its kit, is refused.
    pub fn gone(&self, parts: Vec<Part>) -> Result<Vec<Part>, String> {
        self.ask(|tx| Job::Parts(parts, tx))
    }

    /// Copy the package as saved to a new file. The worker holds the only
    /// connection to it, so nothing else can.
    pub fn copy(&self, path: std::path::PathBuf) -> Result<Receiver<Result<(), String>>, String> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.jobs
            .try_send(Job::Copy(path, tx))
            .map_err(|e| e.to_string())?;
        Ok(rx)
    }

    pub fn save(&self, changes: Vec<Change>, active: Option<Arc<Owners>>) -> Saved {
        let (reply, rx) = mpsc::sync_channel(1);
        self.jobs
            .send(Job::Save(changes, active, self.navigation.clone(), reply))
            .map_err(|e| e.to_string())?;
        rx.recv().map_err(|e| e.to_string())?
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.watcher = None;
        // Reopening immediately after drop must see the committed save
        // and must not race the old connection's exclusive lock.
        let _ = self.jobs.send(Job::Stop);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
