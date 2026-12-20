//! One credit each for presentation and simulation, held until publication.
//! Tagged requests share the exclusive storage owner. Each lane (and save)
//! has its own reply slot so neither can block the other on a full result.
use super::{
    Change, Chunk, Key, Probe, Reading,
    physical::{Simulation, Stats},
    storage::{Header, Store},
};
use crate::render::RegionMeshes;
use std::{
    collections::BTreeSet,
    sync::mpsc::{self, Receiver, SyncSender, TryRecvError},
    thread,
};

type Saved = Result<(i64, BTreeSet<Key>), String>;
type Loaded = Result<(Chunk, Option<RegionMeshes>), String>;
enum Job {
    Stop,
    Load(Key),
    Probe(i64, Probe),
    Save(Vec<Change>, SyncSender<Saved>),
}

pub(super) struct Worker {
    thread: Option<thread::JoinHandle<()>>,
    jobs: SyncSender<Job>,
    ready: Receiver<Loaded>,
    physical: Receiver<(Result<Reading, String>, Stats)>,
    probing: Option<i64>,
    #[cfg(test)]
    pub stats: Stats,
    staged: Option<Loaded>,
    pub pending: Option<(Key, i64)>,
    pub navigation: Option<super::Navigation>,
    #[cfg(test)]
    pub requests: u64,
}

impl Worker {
    pub fn spawn(mut store: Store, render: bool, header: Header) -> Result<Self, String> {
        let (start, opened) = mpsc::sync_channel(1);
        let (jobs, rx) = mpsc::sync_channel(2);
        let (send, ready) = mpsc::sync_channel(1);
        let (answer, physical) = mpsc::sync_channel(1);
        let thread = thread::Builder::new()
            .name("regions".into())
            .spawn(move || {
                let mut sim = Simulation::new(header.recipe.side.into(), header.revision);
                let _ = start.send(store.navigation(&header).map_err(|e| e.to_string()));
                loop {
                    // Between CPU pages service one pending load/save, then
                    // advance the cast even under sustained camera movement.
                    let job = if sim.busy() {
                        rx.try_recv().ok()
                    } else {
                        rx.recv().ok()
                    };
                    match job {
                        None if !sim.busy() => break,
                        None => {}
                        Some(Job::Stop) => break,
                        Some(Job::Probe(revision, probe)) => {
                            if let Err(e) = sim.start(&store, revision, probe) {
                                let _ = answer.send((Err(e.to_string()), sim.stats));
                            }
                        }
                        Some(Job::Load(key)) => {
                            let result = store
                                .load(key)
                                .map(|chunk| {
                                    let buffers = render
                                        .then(|| RegionMeshes::prepare(&chunk.grid, &chunk.sites));
                                    (chunk, buffers)
                                })
                                .map_err(|e| format!("region {key:?}: {e}"));
                            if send.send(result).is_err() {
                                break;
                            }
                        }
                        Some(Job::Save(edits, reply)) => {
                            let saved = store.save(edits).map_err(|e| e.to_string());
                            if let Ok((revision, _)) = &saved {
                                sim.revision = *revision;
                            }
                            let _ = reply.send(saved);
                        }
                    }
                    if let Some(result) = sim.step(&store).transpose() {
                        let _ = answer.send((result.map_err(|e| e.to_string()), sim.stats));
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        let mut worker = Self {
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
            #[cfg(test)]
            requests: 0,
        };
        // Opening is a barrier. On rejection Drop joins the storage owner.
        worker.navigation = opened.recv().map_err(|e| e.to_string())??;
        Ok(worker)
    }

    pub fn navigation(&self) -> Result<&super::Navigation, String> {
        self.navigation
            .as_ref()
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
            .try_send(Job::Probe(revision, probe))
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

    pub fn save(&self, changes: Vec<Change>) -> Saved {
        let (reply, rx) = mpsc::sync_channel(1);
        self.jobs
            .send(Job::Save(changes, reply))
            .map_err(|e| e.to_string())?;
        rx.recv().map_err(|e| e.to_string())?
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        // Reopening immediately after drop must see the committed save
        // and must not race the old connection's exclusive lock.
        let _ = self.jobs.send(Job::Stop);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
