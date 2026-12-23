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
}

#[cfg_attr(test, derive(PartialEq))]
#[derive(Clone, Debug, Serialize)]
pub struct Station {
    #[serde(flatten)]
    pub process: Process,
    pub finished: u32,
    pub due: Option<u64>,
    #[serde(skip)]
    pub(super) inputs: Vec<usize>,
    #[serde(skip)]
    pub(super) output: usize,
}

crate::fingerprint::record!(Station: process, finished, due, inputs, output);

#[cfg(test)]
pub(super) const STATION_CASES: &[crate::fingerprint::tests::Case<Station>] = crate::fingerprint::tests::fields!(Station(v) {
    process ["initializer", "production"] => v.ticks += 1,
    finished ["production"] => *v += 1,
    due ["production"] => *v = Some(864),
    inputs ["production"] => v[0] = 2,
    output ["production"] => *v = 3,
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
            due: None,
            inputs,
            output,
        })
    }

    #[cfg(feature = "viewer")]
    pub(crate) fn missing(&self, stock: &[Stock]) -> Option<&Amount> {
        if self.due.is_some() || self.finished == self.process.batches {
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

    pub(super) fn remaining_output(&self) -> Option<u32> {
        self.process
            .output
            .units
            .checked_mul(self.process.batches - self.finished)
    }
}

impl Candidate {
    pub(super) fn produce(&mut self, tick: u64, stations: &[Station], needs: &[Use]) {
        // Publish all completions before any machine claims a new batch:
        // same-tick transfer never depends on which producer was listed first.
        for (station, (finished, due)) in stations.iter().zip(&mut self.batches) {
            if *due == Some(tick) {
                let n = station.process.output.units;
                self.free[station.output] += n;
                self.total += n;
                self.pending_output -= n;
                *finished += 1;
                *due = None;
            }
        }
        self.use_up(tick, needs);
        for (station, (finished, due)) in stations.iter().zip(&mut self.batches) {
            if *finished == station.process.batches {
                continue;
            }
            if due.is_none() {
                if station.shortage(|i| self.free[i]).is_some() {
                    continue;
                }
                for (a, &i) in station.process.inputs.iter().zip(&station.inputs) {
                    self.free[i] -= a.units;
                    self.total -= a.units;
                }
                *due = Some(tick + u64::from(station.process.ticks));
            }
            let due = due.expect("active batch");
            self.next_due = Some(self.next_due.map_or(due, |d| d.min(due)));
        }
    }
}
