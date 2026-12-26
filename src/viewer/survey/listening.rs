//! Presentation only: consume accepted ticks, never infer motion from camera
//! movement or play back the delivery's history after loading/seeking.
use super::{Survey, controls::Stage};
use crate::{
    PersonId,
    harm::{Outcome, Target},
    sound::{Cue, Levels},
    traffic::build::Phase,
};
use glam::{DVec3, Vec3Swizzles};
use std::collections::BTreeMap;

#[derive(Default)]
pub(super) struct Activity {
    stamp: Option<(u64, u64)>,
    feet: BTreeMap<PersonId, (DVec3, f64)>,
    cues: [Cue; 4],
    serial: u64,
}

impl Activity {
    fn emit(&mut self, slot: usize, gain: f32) {
        if gain > 0.015 {
            self.serial += 1;
            self.cues[slot] = Cue {
                serial: self.serial,
                gain,
            };
        }
    }

    fn advances(&mut self, id: u64, tick: u64) -> Option<u64> {
        let previous = self.stamp.replace((id, tick));
        match previous {
            Some((old, before)) if old == id && tick > before && tick - before <= 120 => {
                Some(before)
            }
            Some((old, before)) if old == id && tick == before => None,
            _ => {
                self.feet.clear();
                self.cues = [Cue::default(); 4];
                None
            }
        }
    }
}

impl Survey {
    pub(super) fn listening(&self) -> Levels {
        let camera = self.navigation.camera();
        let height = camera.span * crate::sound::EAR;
        let ear = DVec3::new(
            camera.target[0].into(),
            f64::from(camera.target_y + height),
            camera.target[1].into(),
        );
        let cache = &self.live.cache;
        let share = self.environment().river();
        let key = (
            ear.as_vec3().to_array().map(f32::to_bits),
            cache.cache_id(),
            cache.revision(),
            cache.layout_gen(),
            share.to_bits(),
        );
        let mut derived = self.derived.borrow_mut();
        // Only solved water is cached. Weather, shelter and activities below
        // are always sampled anew, even with a stationary camera and hidden HUD.
        let mut levels = match derived.levels {
            Some((old, levels)) if old == key => levels,
            _ => {
                let levels = Levels::at(ear, &cache.overview().water, share);
                derived.levels = Some((key, levels));
                levels
            }
        };
        let ground = ear.xz();
        let shelter = cache.rest(ground).is_some_and(|y| {
            cache.sound_shelter(DVec3::new(ground.x, f64::from(y) + 1., ground.y))
        });
        levels.weather(self.environment(), shelter, height);
        let activity = &mut derived.listening;
        let Some(t) = cache.delivery().filter(|_| self.live.locked.is_none()) else {
            activity.stamp = None;
            return levels;
        };
        let before = activity.advances(cache.cache_id(), t.tick);
        let attenuation = |at: DVec3| (1. / (1. + ear.distance_squared(at) / 144.)) as f32;
        // Kinds that report to the valley are its own people. Never sonify an
        // enemy's current position from a dated report or the hidden census.
        for (seat, at, _) in t.figures().filter(|(i, _, _)| t.agents[*i].kind.tells()) {
            let a = &t.agents[seat];
            let Some(who) = &a.person else { continue };
            let previous = activity.feet.get(who).copied();
            let mut stride = previous.map_or(0., |p| p.1);
            if before.is_some()
                && let Some((from, _)) = previous
            {
                let distance = at.distance(from);
                if distance < 4. {
                    stride += distance;
                    if stride >= 0.95 {
                        activity.emit(0, attenuation(at));
                        stride %= 0.95;
                    }
                } else {
                    stride = 0.;
                }
            }
            activity.feet.insert(who.clone(), (at, stride));
        }
        if let Some(before) = before {
            // Effort only while construction/repair actually runs, with a
            // worker present. Slow, offset cadence; mixer bounds real-time rate.
            for work in t
                .builds()
                .iter()
                .filter(|w| matches!(w.phase, Phase::Runs { .. }))
            {
                let Some(seat) = work.worker.as_ref().and_then(|p| t.seat(p)) else {
                    continue;
                };
                let period = 95 + work.worker.as_ref().map_or(0, |p| p.look() as u64 % 53);
                if t.tick / period > before / period
                    && let Some(at) = t.body(seat)
                {
                    activity.emit(1, attenuation(at));
                }
            }
            let own = |who: &PersonId| cache.person(who).is_ok_and(|p| p.kind.tells());
            for blow in cache
                .sound_blows()
                .filter(|b| b.tick > before && b.tick <= t.tick)
            {
                let ours = own(&blow.by);
                let hurt = match &blow.target {
                    Target::Person(p) => own(p),
                    _ => false,
                };
                let at = match &blow.target {
                    Target::Person(p) => t.seat(p).and_then(|seat| t.body(seat)),
                    // A broken page is being replaced. The layout still knows
                    // where its part stood while that page is absent.
                    Target::Part { site, .. } => self
                        .stands_at(site)
                        .map(|p| DVec3::new(p.x, f64::from(cache.rest(p).unwrap_or(0.)) + 1., p.y)),
                    Target::Kinds(_) => None,
                };
                if let Some(at) = at {
                    // A visible wall contact reveals only the part that was
                    // visibly hit, not the assailant behind it. Offscreen or
                    // occluded contacts on unknown enemies remain silent.
                    let visible = matches!(&blow.target, Target::Part { site, .. } if cache.sound_contact_seen(camera, at, site));
                    if !ours && !hurt && !visible {
                        continue;
                    }
                    activity.emit(
                        if matches!(blow.outcome, Outcome::Breaks) {
                            3
                        } else {
                            2
                        },
                        attenuation(at),
                    );
                }
            }
        }
        levels.cues = activity.cues;
        levels
    }
}

#[test]
fn activity_consumes_only_new_contiguous_ticks() {
    let mut a = Activity::default();
    assert_eq!(a.advances(1, 600), None);
    assert_eq!(a.advances(1, 601), Some(600));
    a.emit(0, 0.5);
    let cue = a.cues[0];
    assert_eq!(a.advances(1, 601), None);
    assert_eq!(a.cues[0], cue);
    assert_eq!(a.advances(1, 10), None);
    assert_eq!(a.cues[0], Cue::default());
    assert_eq!(a.advances(2, 11), None);
    assert_eq!(a.advances(2, 1000), None);
}
