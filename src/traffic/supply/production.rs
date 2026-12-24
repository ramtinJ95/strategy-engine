//! Finite production jobs, independent of the carrier roster. Change the
//! ledger only at tick boundaries, never as a side effect of reading it.
use super::{Candidate, Stock, SupplyMap, Use, bin};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[cfg_attr(test, derive(PartialEq))]
#[derive(Clone, Debug, Deserialize, JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Amount {
    pub good: String,
    pub units: u32,
}

#[cfg_attr(test, derive(PartialEq))]
#[derive(Clone, Debug, Deserialize, JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Process {
    pub site: String,
    pub inputs: Vec<Amount>,
    pub output: Amount,
    pub batches: u32,
    pub ticks: u32,
    /// How many people it takes. It runs only while they are all at the site;
    /// with none it runs by itself.
    #[serde(default, skip_serializing_if = "unattended")]
    pub workers: u16,
}

fn unattended(workers: &u16) -> bool {
    *workers == 0
}

/// A batch whose inputs are used up and whose output is not there yet.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Batch {
    Runs {
        due: u64,
    },
    /// Not everyone it takes is there.
    Waits {
        ticks_left: u64,
    },
}

impl Batch {
    pub fn due(self) -> Option<u64> {
        match self {
            Self::Runs { due } => Some(due),
            Self::Waits { .. } => None,
        }
    }
}

/// A batch as replies show it: always when it is due, and what is left of it
/// while it waits.
fn clock<S: serde::Serializer>(batch: &Option<Batch>, out: S) -> Result<S::Ok, S::Error> {
    #[derive(Serialize)]
    struct Clock {
        due: Option<u64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        ticks_left: Option<u64>,
    }
    let ticks_left = batch.and_then(|batch| match batch {
        Batch::Runs { .. } => None,
        Batch::Waits { ticks_left } => Some(ticks_left),
    });
    let due = batch.and_then(Batch::due);
    Clock { due, ticks_left }.serialize(out)
}

#[cfg_attr(test, derive(PartialEq))]
#[derive(Clone, Debug, Serialize)]
pub struct Station {
    #[serde(flatten)]
    pub process: Process,
    pub finished: u32,
    #[serde(flatten, serialize_with = "clock")]
    pub batch: Option<Batch>,
    /// The lane of the people it takes.
    #[serde(skip)]
    pub(in crate::traffic) crew: Option<usize>,
    #[serde(skip)]
    pub(in crate::traffic) inputs: Vec<usize>,
    #[serde(skip)]
    pub(in crate::traffic) output: usize,
}

crate::state::state!(plain Process, Batch);
crate::state::state!(Station { kept: process, finished, batch, crew, inputs, output; });

// Whether a batch waits and how many people it takes are suffixes of their
// sections: a process that runs by itself has neither.
impl crate::fingerprint::Canonical for Station {
    fn feed(&self, out: &mut crate::fingerprint::Section) {
        let Self {
            process,
            finished,
            batch: _, // As its due tick.
            crew: _,  // The staffed processes in order, after the carriers.
            inputs,
            output,
        } = self;
        process.feed(out);
        finished.feed(out);
        self.due().feed(out);
        inputs.feed(out);
        output.feed(out);
    }
}

#[cfg(test)]
pub(super) const STATION_CASES: &[crate::fingerprint::tests::Case<Station>] = crate::fingerprint::tests::fields!(Station(v) {
    process ["initializer", "production"] => v.ticks += 1,
    finished ["production"] => *v += 1,
    batch ["production"] => *v = Some(Batch::Runs { due: 864 }),
    inputs ["production"] => v[0] = 2,
    output ["production"] => *v = 3,
    ; skip crew
});

impl Station {
    pub(super) fn compile(
        map: &mut impl SupplyMap,
        stock: &mut Vec<Stock>,
        process: Process,
    ) -> Result<Self, String> {
        let site = &process.site;
        if !map.building(site)? {
            return Err(format!("production requires a building at {site}"));
        }
        if !(1..=8).contains(&process.inputs.len()) || process.ticks == 0 {
            return Err("production needs 1..8 inputs and positive ticks".into());
        }
        for item in process.inputs.iter().chain([&process.output]) {
            crate::validate_id(&item.good)?;
            if item.units == 0 {
                return Err("production quantities must be positive".into());
            }
        }
        let mut inputs = vec![];
        for item in &process.inputs {
            let i = bin(stock, site, &item.good);
            if inputs.contains(&i) {
                return Err(format!("duplicate input {}", item.good));
            }
            inputs.push(i);
        }
        let output = bin(stock, site, &process.output.good);
        Ok(Self {
            process,
            finished: 0,
            batch: None,
            crew: None,
            inputs,
            output,
        })
    }

    pub(crate) fn missing(&self, stock: &[Stock]) -> Option<&Amount> {
        if self.batch.is_some() || self.finished == self.process.batches {
            return None;
        }
        self.shortage(|i| stock[i].units)
    }

    fn shortage(&self, free: impl Fn(usize) -> u32) -> Option<&Amount> {
        self.process
            .inputs
            .iter()
            .zip(&self.inputs)
            .find_map(|(a, &i)| (free(i) < a.units).then_some(a))
    }

    /// When the batch under way is finished, unless it waits.
    pub fn due(&self) -> Option<u64> {
        self.batch.and_then(Batch::due)
    }

    pub(super) fn remaining_output(&self) -> Option<u32> {
        self.process
            .output
            .units
            .checked_mul(self.process.batches - self.finished)
    }
}

impl Candidate {
    /// `hands` is how many of each lane's people are there and at work.
    pub(super) fn produce(
        &mut self,
        tick: u64,
        stations: &[Station],
        hands: &[u16],
        needs: &[Use],
    ) {
        let staffed = |s: &Station| (s.crew).is_none_or(|crew| hands[crew] == s.process.workers);
        // Nothing is finished by nobody, not even on its last tick.
        for (station, (_, batch)) in stations.iter().zip(&mut self.batches) {
            *batch = batch.map(|batch| match (batch, staffed(station)) {
                (Batch::Runs { due }, false) => Batch::Waits {
                    ticks_left: due - tick,
                },
                (Batch::Waits { ticks_left }, true) => Batch::Runs {
                    due: tick + ticks_left,
                },
                _ => batch,
            });
        }
        // Publish all completions before any machine claims a new batch:
        // same-tick transfer never depends on which producer was listed first.
        for (station, (finished, batch)) in stations.iter().zip(&mut self.batches) {
            if *batch == Some(Batch::Runs { due: tick }) {
                let n = station.process.output.units;
                self.free[station.output] += n;
                self.total += n;
                self.pending_output -= n;
                *finished += 1;
                *batch = None;
            }
        }
        self.use_up(tick, needs);
        for (station, (finished, batch)) in stations.iter().zip(&mut self.batches) {
            if *finished == station.process.batches {
                continue;
            }
            if batch.is_none() {
                if !staffed(station) || station.shortage(|i| self.free[i]).is_some() {
                    continue;
                }
                for (a, &i) in station.process.inputs.iter().zip(&station.inputs) {
                    self.free[i] -= a.units;
                    self.total -= a.units;
                }
                *batch = Some(Batch::Runs {
                    due: tick + u64::from(station.process.ticks),
                });
            }
            if let Some(due) = batch.and_then(Batch::due) {
                self.next_due = Some(self.next_due.map_or(due, |d| d.min(due)));
            }
        }
    }
}
