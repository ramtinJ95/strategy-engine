//! Evaluate one hypothetical edit without changing the resident layout or trial.
use crate::{
    Command, Motion, Route, Session, Site, Snapshot, Waypoint, motion::Between, network::Routing,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[cfg(test)]
pub(crate) mod tests;

/// Decode with the live command decoder, but expose only these two edits.
#[derive(Clone, Debug, Deserialize, JsonSchema, Serialize)]
#[serde(
    tag = "op",
    rename_all = "snake_case",
    deny_unknown_fields,
    try_from = "Command"
)]
#[schemars(inline, !try_from)]
pub enum CandidateEdit {
    Site {
        id: String,
        #[serde(flatten)]
        site: Box<Site>,
    },
    Remove {
        id: String,
    },
}

impl TryFrom<Command> for CandidateEdit {
    type Error = &'static str;

    fn try_from(command: Command) -> Result<Self, Self::Error> {
        match command {
            Command::Site { id, site } => Ok(Self::Site {
                id,
                site: Box::new(site),
            }),
            Command::Remove { id } => Ok(Self::Remove { id }),
            _ => Err("candidate edit must be site or remove"),
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum CandidateRoute {
    Routed {
        via: Vec<Waypoint>,
        forecast: Box<Motion>,
    },
    InvalidEdit {
        error: String,
    },
    RouteError {
        error: String,
    },
}

impl Session {
    pub(crate) fn with_candidate<T>(
        &self,
        edit: CandidateEdit,
        invalid: fn(String) -> T,
        inspect: impl FnOnce(&crate::World, Option<&str>) -> T,
    ) -> Result<T, String> {
        match &edit {
            CandidateEdit::Site { id, .. } if !self.world.sites.contains_key(id) => {
                return Err("candidate edit requires an existing site to replace".into());
            }
            CandidateEdit::Remove { id } if self.world.sites.contains_key(id) => {
                return Err("candidate edit can only remove a road".into());
            }
            _ => {}
        }
        // Commit the edit on a scratch session through the same layer rule,
        // so the preview answers exactly what the commit would do.
        let mut scratch = Session {
            world: self.world.clone(),
            closed_road: self.closed_road.clone(),
            ..Session::default()
        };
        let command = match edit {
            CandidateEdit::Site { id, site } => Command::Site { id, site: *site },
            CandidateEdit::Remove { id } => Command::Remove { id },
        };
        Ok(match scratch.apply(command) {
            Ok(_) => inspect(&scratch.world, scratch.closed_road.as_deref()),
            Err(error) => invalid(error),
        })
    }

    pub(super) fn candidate_route(
        &self,
        edit: CandidateEdit,
        from: String,
        to: String,
        speed: f64,
        width: f64,
        height: f64,
    ) -> Result<CandidateRoute, String> {
        // Bad probe arguments are command errors, not failures of the new route.
        Motion::body(speed, width, height)?;
        self.with_candidate(
            edit,
            |error| CandidateRoute::InvalidEdit { error },
            |scratch, closed| {
                scratch
                    .snapshot_with(closed)
                    .trip(from, to, speed, width, height)
                    .unwrap_or_else(|error| CandidateRoute::RouteError { error })
            },
        )
    }
}

impl Snapshot<'_> {
    fn trip(
        &self,
        from: String,
        to: String,
        speed: f64,
        width: f64,
        height: f64,
    ) -> Result<CandidateRoute, String> {
        // The wire itinerary omits the native-road flags needed to lift
        // the forecast onto relief. Keep both from the same solve.
        let path = self.between_with(&from, &to, width, |p, native| (p, native))?;
        crate::network::check_route(path.iter().map(|(p, _)| p.at))?;
        let via = path
            .iter()
            .map(|(p, _)| Waypoint {
                at: p.at.to_array(),
                level: Some(p.level.to_owned()),
            })
            .collect();
        let route = Route::Between { from, to };
        let forecast = Motion::forecast_on(
            self.world,
            route,
            speed,
            width,
            height,
            Between::Solved(path),
        )?;
        Ok(CandidateRoute::Routed {
            via,
            forecast: Box::new(forecast),
        })
    }
}
