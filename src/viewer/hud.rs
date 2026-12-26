use super::{Color32, Key, Ui, egui, pressed_once};

pub(super) const MARGIN: f32 = 16.;
pub(super) const ACCENT: Color32 = Color32::from_rgb(89, 190, 166);
pub(super) const BODY: f32 = 14.;
pub(super) const SMALL: f32 = 12.;
pub(super) const PARCHMENT: Color32 = Color32::from_rgb(225, 215, 194);
pub(super) const QUIET: Color32 = Color32::from_rgb(178, 181, 169);
pub(super) const RULE: Color32 = Color32::from_rgb(72, 81, 77);
pub(super) const PIN_INK: Color32 = Color32::from_rgb(34, 41, 40);

#[derive(Clone, Copy)]
pub(super) struct Binding {
    key: Key,
    alternate: Option<Key>,
    command: bool,
    shift: bool,
}

impl Binding {
    const fn new(key: Key) -> Self {
        Self {
            key,
            alternate: None,
            command: false,
            shift: false,
        }
    }

    pub fn held(self, i: &egui::InputState) -> bool {
        i.key_down(self.key)
    }

    pub fn hit(self, i: &egui::InputState) -> bool {
        (pressed_once(i, self.key) || self.alternate.is_some_and(|k| pressed_once(i, k)))
            && (!self.command || (i.modifiers.ctrl || i.modifiers.command) && !i.modifiers.shift)
            && (!self.shift || i.modifiers.shift)
    }

    pub fn name(self) -> String {
        let key = match self.key {
            Key::Escape => "Esc",
            _ => self.key.name(),
        };
        if self.command {
            let modifier = if cfg!(target_os = "macos") {
                "Cmd"
            } else {
                "Ctrl"
            };
            format!("{modifier}+{key}")
        } else if self.shift {
            format!("Shift+{key}")
        } else {
            key.into()
        }
    }

    pub fn label(self, verb: &str) -> String {
        format!("{verb}  {}", self.name())
    }
}

pub(super) const REPEAT: (&str, egui::Modifiers) = ("Shift", egui::Modifiers::SHIFT);
pub(super) const CANCEL: Binding = Binding::new(Key::Escape);
pub(super) const ROTATE: Binding = Binding::new(Key::R);
pub(super) const TURN: Binding = Binding {
    shift: true,
    ..ROTATE
};
pub(super) const MOVE: Binding = Binding::new(Key::M);
pub(super) const VACATE: Binding = Binding {
    alternate: Some(Key::Backspace),
    ..Binding::new(Key::Delete)
};
pub(super) const APPLY: Binding = Binding::new(Key::Enter);
pub(super) const BACK: Binding = Binding::new(Key::Backspace);
pub(super) const UNDO: Binding = Binding {
    command: true,
    ..Binding::new(Key::Z)
};
pub(super) const ROOF: Binding = Binding::new(Key::L);
pub(super) const CUSTODY: Binding = Binding::new(Key::F7);
pub(super) const PAN: [Binding; 4] = [
    Binding::new(Key::W),
    Binding::new(Key::A),
    Binding::new(Key::S),
    Binding::new(Key::D),
];
pub(super) const ORBIT: [Binding; 2] = [Binding::new(Key::Q), Binding::new(Key::E)];
pub(super) const PLAY: Binding = Binding {
    alternate: Some(Key::P),
    ..Binding::new(Key::Space)
};
pub(super) const STEP: Binding = Binding::new(Key::N);
pub(super) const CLOCK: Binding = Binding::new(Key::F6);
pub(super) const VIEW: Binding = Binding::new(Key::F8);
pub(super) const STATS: Binding = Binding::new(Key::F4);
pub(super) const SCENES: Binding = Binding::new(Key::F9);
pub(super) const HOME: Binding = Binding::new(Key::Home);
pub(super) const INTERFACE: Binding = Binding::new(Key::H);

pub(super) fn style(ui: &mut Ui) {
    use egui::{FontId, TextStyle};
    let s = ui.style_mut();
    for (text, font) in [
        (TextStyle::Small, FontId::proportional(SMALL)),
        (TextStyle::Body, FontId::proportional(BODY)),
        (TextStyle::Button, FontId::proportional(BODY)),
        (TextStyle::Heading, FontId::proportional(18.)),
        (TextStyle::Monospace, FontId::monospace(BODY)),
    ] {
        s.text_styles.insert(text, font);
    }
    s.visuals.widgets.active.bg_stroke.width = 2.;
    s.visuals.widgets.hovered.bg_stroke = egui::Stroke::new(1., ACCENT);
    s.visuals.selection.stroke = egui::Stroke::new(2., ACCENT);
    s.visuals.override_text_color = Some(PARCHMENT);
    s.visuals.widgets.inactive.weak_bg_fill = Color32::from_rgb(42, 56, 59);
    s.visuals.widgets.hovered.weak_bg_fill = Color32::from_rgb(60, 83, 85);
    s.visuals.selection.bg_fill = Color32::from_rgb(32, 99, 90);
    s.spacing.button_padding = egui::vec2(9., 5.);
    s.spacing.item_spacing = egui::vec2(6., 6.);
}

/// Edge strips share the same quiet action treatment; hover, selection and
/// keyboard focus retain the ordinary egui widget states and hit geometry.
pub(super) fn strip_style(ui: &mut Ui) {
    let s = ui.style_mut();
    s.visuals.widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
    s.visuals.widgets.inactive.bg_stroke = egui::Stroke::NONE;
    s.visuals.widgets.inactive.fg_stroke.color = QUIET;
    s.visuals.widgets.hovered.weak_bg_fill = PIN_INK;
    s.visuals.widgets.hovered.bg_stroke = egui::Stroke::new(1., QUIET);
    s.visuals.widgets.active.weak_bg_fill = Color32::from_rgb(49, 73, 65);
    s.visuals.widgets.active.bg_stroke = egui::Stroke::new(1.5, ACCENT);
    for w in [
        &mut s.visuals.widgets.inactive,
        &mut s.visuals.widgets.hovered,
        &mut s.visuals.widgets.active,
    ] {
        w.corner_radius = egui::CornerRadius::same(2);
    }
    s.visuals.widgets.noninteractive.bg_stroke = egui::Stroke::new(1., RULE);
    s.visuals.selection.bg_fill = Color32::from_rgb(49, 73, 65);
}
