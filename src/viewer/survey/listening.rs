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
    contacts: BTreeMap<Target, (DVec3, std::sync::Arc<crate::geometry::Model>, u64)>,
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
                self.contacts.clear();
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
        let share = self.environment().river() * crate::sound::perspective(height);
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
        let shelter = cache.sound_shelter(ear.xz());
        levels.weather(self.environment(), shelter, height);
        let activity = &mut derived.listening;
        let Some(t) = cache.delivery().filter(|_| self.live.locked.is_none()) else {
            activity.stamp = None;
            return levels;
        };
        let before = activity.advances(cache.cache_id(), t.tick);
        activity
            .contacts
            .retain(|_, (_, _, tick)| t.tick.saturating_sub(*tick) <= 120);
        // Keep the actual physical strike point and intact geometry through
        // page replacement, so a visible failure neither vanishes nor exposes
        // a different hidden part of the same building.
        for strike in t.agents.iter().filter_map(|a| a.strike.as_deref()) {
            if let Some(target @ Target::Part { site, part }) = strike.now()
                && let Some(at) = strike.contact()
                && let Some(model) = cache.sound_model(site)
                && model.spans.iter().any(|s| s.name == part)
            {
                activity
                    .contacts
                    .insert(target.clone(), (at, model.clone(), t.tick));
            }
        }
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
                    Target::Part { .. } => activity.contacts.get(&blow.target).map(|p| p.0),
                    Target::Kinds(_) => None,
                };
                if let Some(at) = at {
                    // A visible wall contact reveals only the part that was
                    // visibly hit, not the assailant behind it. Offscreen or
                    // occluded contacts on unknown enemies remain silent.
                    let visible = matches!(&blow.target, Target::Part { part, .. }
                        if activity.contacts.get(&blow.target).is_some_and(|(_, model, _)|
                            cache.sound_contact_seen(camera, at, model, part)));
                    if matches!(blow.target, Target::Part { .. }) && !visible
                        || matches!(blow.target, Target::Person(_)) && !ours && !hurt
                    {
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
    // A front part cannot make an obscured part of the same model audible.
    use crate::geometry::{Cast, Model, Section, Shape, Span};
    let mut model = Model::default();
    for z in [3., 6.] {
        model.pieces.push((
            Shape::Block {
                center: glam::vec3(0., 0., z),
                axes: [glam::Vec3::X, glam::Vec3::Y, glam::Vec3::Z].map(|a| a * 0.5),
            },
            [0; 4],
        ));
    }
    model.sections.push(Section {
        part: crate::Part::Wall,
        range: 0..2,
    });
    model.spans = vec![
        Span {
            name: "near",
            range: 0..1,
        },
        Span {
            name: "far",
            range: 1..2,
        },
    ];
    let ray = Cast::segment(DVec3::ZERO, DVec3::Z * 10., DVec3::ZERO);
    assert!(crate::regions::view::sound_ray(ray, &model, "near").is_some());
    assert!(crate::regions::view::sound_ray(ray, &model, "far").is_none());
    assert!(
        crate::regions::view::sound_ray(
            Cast {
                start: DVec3::X * 5.,
                ..ray
            },
            &model,
            "near"
        )
        .is_none()
    );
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
