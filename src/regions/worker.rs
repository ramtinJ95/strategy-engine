//! Only one read can be in flight, including completed but unpublished work.
//! A save has its own reply channel so it cannot deadlock behind that result.
use super::{Change, Chunk, Key, storage::Store};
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
    pub pending: Option<(Key, i64)>,
}

impl Worker {
    pub fn spawn(mut store: Store, render: bool) -> Result<Self, String> {
        let (jobs, rx) = mpsc::sync_channel(2);
        let (send, ready) = mpsc::sync_channel(1);
        let thread = thread::Builder::new()
            .name("regions".into())
            .spawn(move || {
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
        Ok(Self {
            thread: Some(thread),
            jobs,
            ready,
            pending: None,
        })
    }

    pub fn request(&mut self, key: Key, revision: i64) -> Result<(), String> {
        debug_assert!(self.pending.is_none());
        self.jobs
            .try_send(Job::Load(key))
            .map_err(|e| e.to_string())?;
        self.pending = Some((key, revision));
        Ok(())
    }

    pub fn take(&mut self, wait: bool) -> Result<Option<(Key, i64, Loaded)>, String> {
        let Some((key, revision)) = self.pending else {
            return Ok(None);
        };
        let result = if wait {
            self.ready.recv().map_err(|e| e.to_string())?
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
