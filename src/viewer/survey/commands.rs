//! The live valley's own typed commands: every control only the streamed
//! valley takes. The shared view controls reach it first through `Stage`.
use super::{
    Action, Navigation, Survey,
    controls::{Control, Stage},
};
use crate::regions::RefitSite;

impl Survey {
    /// Run one live-valley control. A refusal leaves the valley as it was.
    pub(in crate::viewer) fn live_control(&mut self, control: Control) -> Result<(), String> {
        let action = match control {
            Control::Interface { shown } => {
                self.hud.hidden = !shown;
                self.hud.hint_start = None;
                return Ok(());
            }
            Control::Home {} => return self.home(),
            Control::GoTo { place } => return self.visit(&place),
            Control::SelectRoad { id } => {
                if !self.live.roads.lines.contains_key(&id) {
                    return Err("unknown road".into());
                }
                self.set_selected(None);
                self.live.roads.selected = Some(id);
                return Ok(());
            }
            Control::Sight { viewer } => return self.watch(viewer),
            Control::Reports { shown } => {
                self.reports.shown = shown;
                return Ok(());
            }
            Control::ReadParted {} => {
                self.read_parted();
                self.read_left();
                return Ok(());
            }
            Control::Save { slot } => return self.save(&slot),
            Control::Load { slot } => return self.load(&slot),
            Control::NewGame { revision } => return self.new_game(revision),
            Control::ApplyScript { script } => return self.apply_script(script),
            Control::Speed { rate } => {
                if let Some(why) = self.live.locked {
                    return Err(why.into());
                }
                self.playback.set_rate(rate)?;
                self.autoplay = false;
                return Ok(());
            }
            Control::SelectCarrier { id } => return self.pick_carrier(id).map(drop),
            Control::Follow { carrier } => return self.follow_carrier(carrier),
            Control::ChoosePeople { people } => return self.choose(people),
            Control::ChooseInside { site } => return self.choose_inside(&site),
            Control::ShowLosses { since } => Action::ShowLosses { since },
            Control::BuildAs { work } => {
                self.live.build_as(work);
                return Ok(());
            }
            Control::LayRoad { points, width } => Action::Road {
                id: self.live.new_road_id(),
                level: None,
                points,
                width,
                deck: Some(self.live.roads.crossing.clone()),
            },
            Control::RoadWidth { id, width } => Action::RoadWidth { id, width },
            Control::CloseRoad { id, action } => Action::RoadClosure { id, action },
            Control::PinRoad { id, pinned } => Action::PinRoad { id, pinned },
            Control::ConnectSite { id, connected } => Action::ConnectSite { id, connected },
            Control::SetRole { id, role } => Action::RefitSite(RefitSite {
                id,
                door: None,
                turn: None,
                size: None,
                role: Some(role),
            }),
            Control::TurnSite { id, turn } => Action::RefitSite(RefitSite {
                turn: turn.or_else(|| self.live.cache.facing(&id, None)),
                id,
                door: None,
                size: None,
                role: None,
            }),
            Control::LayWall {
                points,
                openings,
                kit,
            } => Action::Wall {
                id: self.live.new_wall_id(),
                points,
                openings,
                kit: kit.unwrap_or_else(crate::barrier::default_kit),
                top: None,
            },
            Control::FitGate { wall, at } => Action::FitOpening { wall, at },
            Control::RemoveWall { id, line } => Action::RemoveBarrier { id, line },
            Control::Gate { id, action } => Action::GateClosure { id, action },
            Control::Break { id, part } => Action::Break { id, part },
            Control::OrderWork { work, worker } => Action::OrderWork {
                work,
                worker,
                takes: None,
                from: None,
            },
            Control::CancelWork { order } => Action::CancelWork { order },
            Control::StartWork {} => Action::StartWork {},
            Control::Supply { plan } => Action::Supply { plan },
            Control::EndDelivery {} => Action::ClearMotion {},
            Control::Duty { carrier, on } => {
                if on && self.sends(&carrier) {
                    self.stop_sending();
                }
                Action::Duty {
                    resident: carrier,
                    on,
                }
            }
            Control::SetNeed {
                site,
                good,
                schedule,
            } => {
                if schedule.is_some() {
                    crate::roles::good(&good)?;
                }
                Action::SetNeed {
                    site,
                    good,
                    schedule,
                }
            }
            Control::AimPut { kind, at } => Action::PreviewPut { kind, at },
            Control::AimSend { carrier, to } => Action::PreviewSend {
                resident: carrier,
                to,
            },
            Control::AimGroup { people, order } => Action::PreviewGroup { people, order },
            Control::Mark {
                mark,
                set,
                people,
                sites,
            } => Action::Mark {
                mark,
                set,
                people,
                sites,
            },
            control => return self.order(control),
        };
        self.live.execute(action)
    }

    /// The orders that replace a preview the player was looking at.
    fn order(&mut self, control: Control) -> Result<(), String> {
        let (action, ordered) = match control {
            Control::Employ {
                carrier,
                site,
                makes,
                instead_of,
            } => {
                if self.sends(&carrier) {
                    self.stop_sending();
                }
                let action = Action::Employ {
                    resident: carrier,
                    site,
                    makes,
                    instead_of,
                };
                (action, false)
            }
            Control::OrderGood { site, good, units } => {
                (Action::OrderGood { site, good, units }, false)
            }
            Control::Send { carrier, to } => (
                Action::Send {
                    resident: carrier,
                    to,
                },
                true,
            ),
            Control::Strike { carrier, target } => (
                Action::Strike {
                    resident: carrier,
                    target,
                },
                true,
            ),
            Control::Group { people, order } => (Action::Group { people, order }, true),
            Control::PutPerson { kind, at } => (Action::PutPerson { kind, at }, false),
            Control::RemovePerson { carrier } => {
                (Action::RemovePerson { resident: carrier }, false)
            }
            Control::TakeLoad { carrier, load } => (
                Action::TakeLoad {
                    resident: carrier,
                    load,
                },
                false,
            ),
            control => return Err(format!("{control:?} is no order of the live valley")),
        };
        self.live.after_preview(action)?;
        self.ordered |= ordered;
        Ok(())
    }

    /// Whether the Send tool is in hand for them.
    fn sends(&self, carrier: &crate::PersonId) -> bool {
        matches!(&self.tool, super::Tool::Send { who, .. } if who == carrier)
    }

    /// Back to the settlement, or round the kits of a comparison.
    pub(super) fn home(&mut self) -> Result<(), String> {
        if !self.kits.is_empty() {
            let extent = self.extent();
            self.navigation.frame_from(extent, super::KITS_YAW);
        } else {
            let settlement = Navigation::survey(&self.live, self.entrances.len() >= 2);
            self.navigation.travel(settlement.goal());
        }
        self.set_drawer(None)
    }
}
