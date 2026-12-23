//! Frame intervals are between focused UI updates; GPU times are per
//! scene pass, from timestamps where the adapter offers them.
use super::{GOLD, INK, MUTED};
use crate::DrawStats;
use eframe::egui::{self, Color32, Rect, Stroke, Ui};
use std::{collections::VecDeque, time::Duration};

const WINDOW: usize = 240;

#[derive(Default)]
pub(super) struct Profiler {
    enabled: bool,
    scripted: bool,
    last: Option<f64>,
    intervals: VecDeque<f64>,
}

#[derive(Default)]
pub(super) struct Sample {
    pub update: Duration,
    pub step: Duration,
    pub render: Duration,
    pub draws: DrawStats,
    pub rebuilt: bool,
    pub streaming: Option<(usize, usize)>,
    pub gpu: Option<crate::render::timestamps::GpuPasses>,
    /// The scene's samples per pixel, as the device runs them.
    pub msaa: Option<crate::render::Multisample>,
}

impl Profiler {
    pub fn scripted() -> Self {
        Self {
            scripted: true,
            ..Default::default()
        }
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }

    pub fn toggle(&mut self) {
        self.enabled = !self.enabled;
    }

    /// Statistics nobody can see (`shown` is false) keep their setting.
    pub fn begin(&mut self, ui: &Ui, shown: bool) -> bool {
        let (toggle, focused, now) = ui.input(|i| (super::hud::STATS.hit(i), i.focused, i.time));
        if toggle && shown && ui.ctx().current_pass_index() == 0 {
            self.toggle();
        }
        if !self.enabled || !focused {
            self.last = None;
            self.intervals.clear();
            return false;
        }
        if let Some(last) = self.last.replace(now)
            && now > last
        {
            if self.intervals.len() == WINDOW {
                self.intervals.pop_front();
            }
            self.intervals.push_back(now - last);
        }
        ui.ctx().request_repaint();
        true
    }

    fn rates(&self) -> String {
        if self.scripted {
            return "Virtual clock · 60 Hz".into();
        }
        let n = self.intervals.len();
        if n == 0 {
            return "Collecting frame intervals".into();
        }
        let fps = n as f64 / self.intervals.iter().sum::<f64>();
        let mut label = format!("{fps:.1} fps   1% low ");
        if n < 100 {
            label.push('…');
        } else {
            // Throughput over the slowest ceil(1%) of intervals.
            let mut times: Vec<_> = self.intervals.iter().copied().collect();
            let count = n.div_ceil(100);
            times.select_nth_unstable_by(count, |a, b| b.total_cmp(a));
            let low = count as f64 / times[..count].iter().sum::<f64>();
            label.push_str(&format!("{low:.1}"));
        }
        label
    }

    pub fn paint(&self, ui: &Ui, rect: Rect, sample: Sample) {
        let p = ui.painter_at(rect);
        let d = sample.draws;
        let mut header = gpu_lines(sample.gpu.as_ref());
        header.extend(sample.msaa.map(|m| m.label()));
        header.push(format!(
            "Sky map {} draws · {} tri",
            d.sky.draw_calls, d.sky.triangles
        ));
        header.push(format!(
            "Lamps {} of {} burning · limit {}",
            d.lamps.drawn, d.lamps.burning, d.lamps.budget
        ));
        // GPU and sky lines sit under the title. The panel grows upward to
        // fit them, so everything below keeps its place.
        let extra = 17. * header.len() as f32;
        let origin = rect.right_bottom() - egui::vec2(286., 241. + extra);
        let panel = Rect::from_min_size(origin, egui::vec2(274., 229. + extra));
        p.rect_filled(panel, 6., INK);
        let text = |y, label: String, color| {
            p.text(
                origin + egui::vec2(12., y),
                egui::Align2::LEFT_TOP,
                label,
                egui::FontId::monospace(super::hud::SMALL),
                color,
            );
        };
        text(
            10.,
            format!("{}   {}", super::hud::STATS.name(), self.rates()),
            GOLD,
        );
        for (i, line) in header.into_iter().enumerate() {
            text(27. + 17. * i as f32, line, Color32::WHITE);
        }
        let baseline = origin + egui::vec2(252., 72. + extra);
        let scale = 40. / 0.050;
        let line = baseline - egui::vec2(0., scale / 60.);
        p.line_segment(
            [line - egui::vec2(WINDOW as f32, 0.), line],
            Stroke::new(1., MUTED),
        );
        for (i, &interval) in self.intervals.iter().rev().enumerate() {
            let from = baseline - egui::vec2(i as f32, 0.);
            let height = (interval as f32 * scale).min(40.);
            let color = if interval > 1. / 30. {
                GOLD
            } else {
                Color32::from_rgb(99, 203, 183)
            };
            p.line_segment(
                [from, from - egui::vec2(0., height)],
                Stroke::new(1., color),
            );
        }
        let state = if sample.rebuilt {
            "rebuild"
        } else if d.draw_calls == 0 {
            "cached"
        } else {
            "redraw"
        };
        let ms = |d: Duration| d.as_secs_f64() * 1000.;
        let mib = |n: u64| n as f64 / 1048576.;
        text(
            80. + extra,
            format!("{} frames  ·  line 16.7 ms", self.intervals.len()),
            MUTED,
        );
        text(
            99. + extra,
            format!(
                "CPU update {:.2} incl step {:.2} ms",
                ms(sample.update),
                ms(sample.step)
            ),
            Color32::WHITE,
        );
        text(
            116. + extra,
            format!("CPU render {:.2} ms  ·  {state}", ms(sample.render)),
            Color32::WHITE,
        );
        text(
            133. + extra,
            format!(
                "{} draws · {} passes · {} tri",
                d.draw_calls, d.passes, d.triangles
            ),
            Color32::WHITE,
        );
        text(
            150. + extra,
            format!(
                "Dynamic {} B  ·  mesh {:.2} MiB",
                d.dynamic_upload_bytes + d.lamp_upload_bytes + d.smoke_upload_bytes,
                mib(d.scene_vertex_bytes + d.scene_index_bytes)
            ),
            Color32::WHITE,
        );
        text(
            167. + extra,
            format!(
                "Est. {:.2} MiB · atlas {:.2} MiB",
                mib(d.estimated_renderer_bytes),
                mib(d.atlas.estimated_resident_bytes)
            ),
            Color32::WHITE,
        );
        let last = d.last_static;
        let pct = |n: u32| 100. * f64::from(n) / f64::from(last.uploaded.max(1));
        text(
            184. + extra,
            format!(
                "Last mesh: view {:.0}%  shadow {:.0}%",
                pct(last.camera),
                pct(last.shadow)
            ),
            GOLD,
        );
        let line = match sample.streaming {
            Some((count, missing)) => format!("Streaming {count} loaded · {missing} needed"),
            None => "Streaming: n/a".into(),
        };
        text(201. + extra, line, MUTED);
    }
}

/// Mean GPU time of each scene pass drawn, in milliseconds, two a line.
fn gpu_lines(gpu: Option<&crate::render::timestamps::GpuPasses>) -> Vec<String> {
    use crate::render::timestamps::GpuPasses;
    use crate::render::timestamps::PassRun;
    match gpu {
        None | Some(GpuPasses::NotMeasured) => vec!["GPU passes: not measured".into()],
        Some(GpuPasses::Off) => vec!["GPU passes: off".into()],
        Some(GpuPasses::Measured { passes }) => passes
            .chunks(2)
            .enumerate()
            .map(|(i, two)| {
                let times: Vec<_> = two
                    .iter()
                    .map(|p| match p.run {
                        PassRun::Ran { mean_ms, .. } => format!("{} {mean_ms:.2}", p.pass),
                        PassRun::NotRun => format!("{} -", p.pass),
                    })
                    .collect();
                format!(
                    "{} {} ms",
                    if i == 0 { "GPU" } else { "   " },
                    times.join(" · ")
                )
            })
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Context, Event, RawInput};

    #[test]
    fn slow_frames_count_and_cached_scene_keeps_last_visibility() {
        let p = Profiler {
            intervals: std::iter::repeat_n(0.01, 198).chain([0.04, 0.06]).collect(),
            ..Default::default()
        };
        assert_eq!(p.rates(), "96.2 fps   1% low 20.0");
        let cached = DrawStats {
            draw_calls: 4,
            passes: 2,
            bind_group_sets: 2,
            triangles: 500,
            last_upload: Default::default(),
            last_static: crate::StaticTriangles {
                uploaded: 250,
                camera: 100,
                shadow: 184,
            },
            dynamic_upload_bytes: 144,
            lamp_upload_bytes: 72,
            smoke_upload_bytes: 32,
            scene_vertex_bytes: 12000,
            scene_index_bytes: 3000,
            atlas: crate::AtlasStats {
                estimated_resident_bytes: 567944,
                ..Default::default()
            },
            estimated_renderer_bytes: 26000000,
            sky: Default::default(),
            lamps: Default::default(),
        }
        .cached();
        assert_eq!(cached.last_static.shadow, 184);
        assert_eq!(cached.scene_index_bytes, 3000);
        assert_eq!(cached.bind_group_sets, 0);
        assert_eq!(cached.atlas.estimated_resident_bytes, 567944);
        assert_eq!(
            (
                cached.draw_calls,
                cached.triangles,
                cached.dynamic_upload_bytes
            ),
            (0, 0, 0)
        );
        assert_eq!(
            (cached.scene_vertex_bytes, cached.estimated_renderer_bytes),
            (12000, 26000000)
        );
    }

    #[test]
    fn f4_only_samples_focused_updates_and_resets_history() {
        let ctx = Context::default();
        let mut p = Profiler::default();
        let mut frame = |time, focused, toggle| {
            let input = RawInput {
                time: Some(time),
                focused,
                screen_rect: Some(Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(540., 590.),
                )),
                events: if toggle {
                    [true, false]
                        .map(|pressed| Event::Key {
                            key: egui::Key::F4,
                            physical_key: None,
                            pressed,
                            repeat: false,
                            modifiers: Default::default(),
                        })
                        .to_vec()
                } else {
                    vec![]
                },
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                if p.begin(ui, true) {
                    p.paint(ui, ui.available_rect_before_wrap(), Sample::default());
                }
            });
            out.textures_delta.clear();
            let shown = out.shapes.iter().any(
                |s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.text().starts_with("F4")),
            );
            (shown, p.intervals.len())
        };
        assert_eq!(frame(0., true, false), (false, 0));
        assert_eq!(frame(1., true, true), (true, 0));
        for n in 1..=250 {
            assert_eq!(
                frame(1. + n as f64 / 60., true, false),
                (true, n.min(WINDOW))
            );
        }
        assert_eq!(frame(10., false, false), (false, 0));
        assert_eq!(frame(20., true, false), (true, 0));
        assert_eq!(frame(21., true, true), (false, 0));
    }
}
