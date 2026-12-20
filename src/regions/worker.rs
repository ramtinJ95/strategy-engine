//! Only one read can be in flight, including completed but unpublished work.
//! A save has its own reply channel so it cannot deadlock behind that result.
use super::{
    Change, Chunk, Key,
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
    Save(Vec<Change>, SyncSender<Saved>),
}

pub(super) struct Worker {
    thread: Option<thread::JoinHandle<()>>,
    jobs: SyncSender<Job>,
    ready: Receiver<Loaded>,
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
        let thread = thread::Builder::new()
            .name("regions".into())
            .spawn(move || {
                let _ = start.send(store.navigation(&header).map_err(|e| e.to_string()));
                while let Ok(job) = rx.recv() {
                    match job {
                        Job::Stop => break,
                        Job::Load(key) => {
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
                        Job::Save(edits, reply) => {
                            let _ = reply.send(store.save(edits).map_err(|e| e.to_string()));
                        }
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        let mut worker = Self {
            thread: Some(thread),
            jobs,
            ready,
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
