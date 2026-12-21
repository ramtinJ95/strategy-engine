//! Evaluate one hypothetical edit without changing the resident layout or trial.
use crate::{Command, Motion, Route, Site, Waypoint, World, network::Routing};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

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
        site: Site,
    },
    Remove {
        id: String,
    },
}

impl TryFrom<Command> for CandidateEdit {
    type Error = &'static str;

    fn try_from(command: Command) -> Result<Self, Self::Error> {
        match command {
            Command::Site { id, site } => Ok(Self::Site { id, site }),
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

impl World {
    pub(crate) fn with_candidate<T>(
        &self,
        edit: CandidateEdit,
        invalid: fn(String) -> T,
        inspect: impl FnOnce(&World) -> T,
    ) -> Result<T, String> {
        let mut scratch = self.clone();
        let applied = match edit {
            CandidateEdit::Site { id, site } => {
                if !self.sites.contains_key(&id) {
                    return Err("candidate edit requires an existing site to replace".into());
                }
                scratch.place(id, site)
            }
            CandidateEdit::Remove { id } => {
                if self.sites.contains_key(&id) {
                    return Err("candidate edit can only remove a road".into());
                }
                scratch.remove(&id)
            }
        };
        Ok(match applied {
            Ok(()) => inspect(&scratch),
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
            |scratch| {
                scratch
                    .trip(from, to, speed, width, height)
                    .unwrap_or_else(|error| CandidateRoute::RouteError { error })
            },
        )
    }

    fn trip(
        &self,
        from: String,
        to: String,
        speed: f64,
        width: f64,
        height: f64,
    ) -> Result<CandidateRoute, String> {
        let map = self.snapshot();
        let via = map.route(&from, &to)?;
        let route = Route::Between { from, to };
        let forecast = Motion::forecast_on(self, route, speed, width, height, Some(&map))?;
        // The scratch map owns the level names. Only the reply outlives it.
        Ok(CandidateRoute::Routed {
            via: via
                .into_iter()
                .map(|p| Waypoint {
                    at: p.at.to_array(),
                    level: Some(p.level.to_owned()),
                })
                .collect(),
            forecast: Box::new(forecast),
        })
    }
}
