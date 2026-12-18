//! Lighting tab. Port of `LightingView.tsx`.

use crate::colour_picker::{self, colour_button, PickerState};
use crate::keyboard::{Keyboard, ShowOpts};
use crate::light_preview;
use crate::lighting_tools::{self, Quick};
use crate::theme::{self, MUTED};
use crate::worker::Cmd;
use eframe::egui::{self, Color32, RichText, Ui};
use nd75_data::layout::LayoutDef;
use nd75_data::legends::LegendSet;
use nd75_protocol::keymap::Layer9;
use nd75_protocol::perkey::{decode_perkey, led_slot, LED_SLOTS};
use nd75_protocol::rgb::{
    mode_directions, mode_uses_color, Color, RgbState, DEFAULT_RGB_STATE, LIGHTING_MODE_NAMES,
    MODE_PER_KEY,
};
use std::collections::{BTreeMap, HashMap, HashSet};

pub const STORAGE_KEY: &str = "lighting";
/// Per-key colours, remembered between runs.
pub const PERKEY_KEY: &str = "perkey";

/// The swatches offered for painting.
const PRESETS: [[u8; 3]; 9] = [
    [255, 255, 255],
    [255, 0, 0],
    [255, 96, 0],
    [255, 200, 0],
    [0, 200, 60],
    [0, 180, 255],
    [40, 60, 255],
    [170, 0, 255],
    [255, 0, 140],
];

/// Colours by LED slot (the per-key page's slot numbers).
type PerKeyMap = BTreeMap<usize, [u8; 3]>;

fn mode_name(mode: u8) -> &'static str {
    if mode == MODE_PER_KEY {
        "Per key"
    } else {
        LIGHTING_MODE_NAMES[mode as usize % 20]
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Favourite {
    name: String,
    state: RgbState,
    /// The per-key colours, for a Per key favourite.
    perkey: Option<PerKeyMap>,
}

pub struct LightingTab {
    state: RgbState,
    pub status: Option<Result<(), String>>,
    pub sending: bool,
    favourites: Vec<Favourite>,
    fav_name: String,
    picking: bool,
    picker: PickerState,
    /// Per-key colours by LED slot.
    perkey: PerKeyMap,
    /// Selected keys (keymap slots).
    selection: HashSet<usize>,
    /// Read the keyboard's per-key page on the next frame.
    pub need_read: bool,
    /// Read the keyboard's lighting on the next frame.
    need_rgb: bool,
    /// The user changed a control since connecting; a late read won't overwrite it.
    touched: bool,
    /// Paint the selection with the current colour on the next frame.
    paint: bool,
    /// The effect to return to when leaving Per key.
    last_effect: u8,
    /// Per-key colour history for undo and redo.
    undo: Vec<PerKeyMap>,
    redo: Vec<PerKeyMap>,
    /// The last colours painted, newest first.
    recent: Vec<[u8; 3]>,
    pending_recent: Option<[u8; 3]>,
    /// A colour change is in progress (one undo step per drag).
    paint_open: bool,
    /// Named selections.
    groups: Vec<(String, Vec<usize>)>,
    group_name: String,
    /// The colour a gradient ends on.
    grad_end: [u8; 3],
}

impl LightingTab {
    pub fn new(stored: Option<String>, perkey: Option<String>) -> Self {
        let (state, favourites) = stored
            .as_deref()
            .and_then(parse_stored)
            .unwrap_or((DEFAULT_RGB_STATE, Vec::new()));
        let (recent, groups) = stored.as_deref().map(parse_extras).unwrap_or_default();
        Self {
            picker: PickerState::new([state.color.r, state.color.g, state.color.b]),
            state,
            status: None,
            sending: false,
            favourites,
            fav_name: String::new(),
            picking: false,
            perkey: perkey.as_deref().and_then(parse_perkey).unwrap_or_default(),
            selection: HashSet::new(),
            need_read: state.mode == MODE_PER_KEY,
            need_rgb: false,
            touched: false,
            paint: false,
            last_effect: 0,
            undo: Vec::new(),
            redo: Vec::new(),
            recent,
            pending_recent: None,
            paint_open: false,
            groups,
            group_name: String::new(),
            grad_end: [0, 120, 255],
        }
    }

    /// Remember the per-key colours before a change.
    fn snapshot(&mut self) {
        if self.undo.last() != Some(&self.perkey) {
            self.undo.push(self.perkey.clone());
            if self.undo.len() > 60 {
                self.undo.remove(0);
            }
        }
        self.redo.clear();
    }

    fn undo_step(&mut self) {
        if let Some(prev) = self.undo.pop() {
            self.redo.push(std::mem::replace(&mut self.perkey, prev));
        }
    }

    fn redo_step(&mut self) {
        if let Some(next) = self.redo.pop() {
            self.undo.push(std::mem::replace(&mut self.perkey, next));
        }
    }

    fn remember(&mut self, c: [u8; 3]) {
        self.recent.retain(|x| *x != c);
        self.recent.insert(0, c);
        self.recent.truncate(8);
    }

    /// A keyboard connected: load its lighting when the tab is shown.
    pub fn on_connect(&mut self) {
        self.need_rgb = true;
        self.touched = false;
    }

    /// The keyboard's current lighting; ignored once the user has changed something.
    pub fn on_rgb(&mut self, r: Result<RgbState, String>) {
        let Ok(s) = r else { return }; // keep the remembered settings
        if self.touched {
            return;
        }
        if s.mode == MODE_PER_KEY {
            self.need_read = true;
        }
        self.picker = PickerState::new([s.color.r, s.color.g, s.color.b]);
        self.state = s;
    }

    /// The per-key colours as JSON for storage.
    pub fn perkey_json(&self) -> String {
        perkey_json(&self.perkey).to_string()
    }

    /// The keyboard's per-key page. An empty page keeps what the app remembers.
    pub fn on_perkey(&mut self, r: Result<Box<Layer9>, String>) {
        match r {
            Ok(page) => {
                let read: PerKeyMap = decode_perkey(&page)
                    .into_iter()
                    .enumerate()
                    .filter(|(s, _)| LED_SLOTS.contains(s))
                    .filter_map(|(s, c)| Some((s, c?)))
                    .filter(|(_, c)| *c != [0, 0, 0])
                    .collect();
                if !read.is_empty() {
                    self.perkey = read;
                }
            }
            Err(e) => self.status = Some(Err(format!("Couldn't read the key colours: {e}"))),
        }
    }

    /// Settings and favourites as JSON for storage.
    pub fn to_json(&self) -> String {
        serde_json::json!({
            "state": state_json(&self.state),
            "favourites": self.favourites.iter().map(|f| {
                let mut v = serde_json::json!({
                    "name": f.name,
                    "state": state_json(&f.state),
                });
                if let Some(p) = &f.perkey {
                    v["perkey"] = perkey_json(p);
                }
                v
            }).collect::<Vec<_>>(),
            "recent": self.recent,
            "groups": self.groups.iter()
                .map(|(n, s)| serde_json::json!({"name": n, "slots": s}))
                .collect::<Vec<_>>(),
        })
        .to_string()
    }

    pub fn ui(&mut self, ui: &mut Ui, layout: &LayoutDef, legends: LegendSet, send: &dyn Fn(Cmd)) {
        if self.need_rgb {
            self.need_rgb = false;
            send(Cmd::ReadRgb);
        }
        let before = self.state;
        self.ui_inner(ui, layout, legends, send);
        if self.state != before {
            self.touched = true;
        }
    }

    fn ui_inner(
        &mut self,
        ui: &mut Ui,
        layout: &LayoutDef,
        legends: LegendSet,
        send: &dyn Fn(Cmd),
    ) {
        let mut go = false;
        theme::page_header(ui, "Lighting", "", |ui| {
            if theme::primary(ui, "Write to keyboard", !self.sending).clicked() {
                go = true;
            }
        });
        let mut per_key = self.state.mode == MODE_PER_KEY;
        let mut mode_tab = per_key;
        ui.add_space(4.0);
        if theme::segmented(
            ui,
            "",
            &mut mode_tab,
            &[(false, "Effects"), (true, "Per key")],
        ) {
            if mode_tab {
                self.last_effect = self.state.mode;
                self.state.mode = MODE_PER_KEY;
                self.need_read = true;
            } else {
                self.state.mode = self.last_effect;
            }
            self.touched = true;
            per_key = mode_tab;
        }
        if go {
            self.sending = true;
            self.status = None;
            if per_key {
                send(Cmd::WritePerKey {
                    changes: LED_SLOTS
                        .iter()
                        .map(|s| (*s, self.perkey.get(s).copied()))
                        .collect(),
                    state: self.state,
                });
            } else {
                send(Cmd::SetRgb(self.state));
            }
        }
        if per_key && self.need_read {
            self.need_read = false;
            send(Cmd::ReadPerKey);
        }
        match &self.status {
            Some(Ok(())) => theme::note(ui, true, "Saved to the keyboard."),
            Some(Err(e)) => theme::note(ui, false, &format!("Couldn't send: {e}")),
            None => {}
        }
        ui.add_space(12.0);

        let s = self.state;
        let off = mode_name(s.mode).eq_ignore_ascii_case("off");
        let t = ui.input(|i| i.time) as f32;
        let a = 60.0 + 195.0 * (s.brightness as f32 / 5.0);
        let colors: Option<HashMap<usize, Color32>> = if per_key {
            Some(
                layout
                    .keys
                    .iter()
                    .filter_map(|k| {
                        let [r, g, b] = *self.perkey.get(&led_slot(k.slot)?)?;
                        Some((k.slot, Color32::from_rgba_unmultiplied(r, g, b, a as u8)))
                    })
                    .collect(),
            )
        } else {
            (!off).then(|| {
                light_preview::positions(layout)
                    .iter()
                    .map(|k| {
                        let g = light_preview::glow(&s, k, t);
                        let [r, gr, b] = g.rgb;
                        (
                            k.slot,
                            Color32::from_rgba_unmultiplied(r, gr, b, (a * g.level) as u8),
                        )
                    })
                    .collect()
            })
        };
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(if per_key {
                500
            } else {
                33
            }));
        let empty = HashMap::new();
        let clicked = Keyboard {
            layout,
            legends,
            selected: None,
            overrides: &empty,
            built_in: &empty,
            fn_layer: false,
            colors: colors.as_ref(),
            clickable: per_key,
            swappable: None,
        }
        .show_with(
            ui,
            ShowOpts {
                selection: per_key.then_some(&self.selection),
                click_lit: true,
                enabled: |slot| led_slot(slot).is_some(),
                brush: per_key,
            },
        );
        let m = ui.input(|i| i.modifiers);
        let (hits, began) = crate::keyboard::take_brush(ui.ctx());
        if m.shift || m.command || m.ctrl {
            if let Some(slot) = clicked {
                if !self.selection.remove(&slot) {
                    self.selection.insert(slot);
                }
            }
        } else if !hits.is_empty() {
            // Pressing and dragging paints the keys passed over.
            if began {
                self.selection.clear();
                self.snapshot();
            }
            let c = [self.state.color.r, self.state.color.g, self.state.color.b];
            self.pending_recent = Some(c);
            for slot in hits {
                self.selection.insert(slot);
                if let Some(led) = led_slot(slot) {
                    self.perkey.insert(led, c);
                }
            }
            self.touched = true;
        }
        if per_key {
            if let Some(slot) = crate::keyboard::take_secondary(ui.ctx()) {
                if let Some(c) = led_slot(slot).and_then(|l| self.perkey.get(&l)).copied() {
                    self.state.color = Color {
                        r: c[0],
                        g: c[1],
                        b: c[2],
                    };
                    self.picker.set(c);
                }
            }
            let (undo_key, redo_key) = ui.input(|i| {
                let cmd = i.modifiers.command;
                (
                    cmd && !i.modifiers.shift && i.key_pressed(egui::Key::Z),
                    cmd && (i.key_pressed(egui::Key::Y)
                        || (i.modifiers.shift && i.key_pressed(egui::Key::Z))),
                )
            });
            if undo_key {
                self.undo_step();
            }
            if redo_key {
                self.redo_step();
            }
            self.selection_row(ui, layout);
        }
        ui.add_space(16.0);

        if !per_key {
            theme::panel(ui, |ui| {
                theme::heading(ui, "Effect");
                ui.add_space(8.0);
                let cols = 7usize;
                let gap = 8.0;
                let w = ((ui.available_width() - gap * (cols as f32 - 1.0)) / cols as f32).floor();
                egui::Grid::new("effects")
                    .spacing([gap, gap])
                    .show(ui, |ui| {
                        for (i, name) in LIGHTING_MODE_NAMES.iter().enumerate() {
                            if theme::tile(ui, name, self.state.mode == i as u8, w).clicked() {
                                if i as u8 == MODE_PER_KEY && self.state.mode != MODE_PER_KEY {
                                    self.need_read = true;
                                }
                                self.state.mode = i as u8;
                                let dirs = mode_directions(i as u8);
                                if !dirs.is_empty()
                                    && !dirs.iter().any(|(d, _)| *d == self.state.direction)
                                {
                                    // The official tool's defaults: Down for
                                    // Scrolling, Left for the others.
                                    self.state.direction = if i == 9 { 3 } else { 0 };
                                }
                            }
                            if (i + 1) % cols == 0 {
                                ui.end_row();
                            }
                        }
                    });
            });
        }
        ui.add_space(12.0);

        ui.columns(2, |cols| {
            let [c0, c1] = cols else { return };
            theme::panel(c0, |ui| {
                theme::heading(ui, "Colour");
                ui.add_space(4.0);
                let uses_color = mode_uses_color(self.state.mode);
                if !per_key {
                    ui.add_enabled_ui(uses_color && !per_key, |ui| {
                        theme::segmented(
                            ui,
                            "",
                            &mut self.state.rainbow,
                            &[(false, "Single colour"), (true, "Rainbow")],
                        );
                        ui.add_space(10.0);
                    });
                }
                let rainbow = (self.state.rainbow && !per_key) || !uses_color;
                ui.add_enabled_ui(!rainbow, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
                        for (r, g, b) in [
                            (255, 255, 255),
                            (255, 0, 0),
                            (255, 96, 0),
                            (255, 200, 0),
                            (0, 200, 60),
                            (0, 180, 255),
                            (40, 60, 255),
                            (170, 0, 255),
                            (255, 0, 140),
                        ] {
                            let (rect, resp) = ui
                                .allocate_exact_size(egui::vec2(30.0, 30.0), egui::Sense::click());
                            let chosen = self.state.color == Color { r, g, b };
                            let p = ui.painter();
                            if chosen {
                                p.rect_stroke(
                                    rect.expand(1.0),
                                    5.0,
                                    egui::Stroke::new(2.0_f32, theme::TEXT),
                                    egui::StrokeKind::Outside,
                                );
                            }
                            p.rect(
                                rect,
                                4.0,
                                Color32::from_rgb(r, g, b),
                                egui::Stroke::new(1.0_f32, Color32::from_black_alpha(40)),
                                egui::StrokeKind::Inside,
                            );
                            if resp
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .clicked()
                            {
                                self.state.color = Color { r, g, b };
                                self.picker.set([r, g, b]);
                                self.paint = true;
                            }
                        }
                    });
                    if per_key && !self.recent.is_empty() {
                        ui.add_space(8.0);
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new("Recent").color(MUTED).size(13.5));
                            for c in self.recent.clone() {
                                let (rect, resp) = ui.allocate_exact_size(
                                    egui::vec2(24.0, 24.0),
                                    egui::Sense::click(),
                                );
                                ui.painter().rect(
                                    rect,
                                    4.0,
                                    Color32::from_rgb(c[0], c[1], c[2]),
                                    egui::Stroke::new(1.0_f32, Color32::from_black_alpha(40)),
                                    egui::StrokeKind::Inside,
                                );
                                if resp
                                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                                    .clicked()
                                {
                                    self.state.color = Color {
                                        r: c[0],
                                        g: c[1],
                                        b: c[2],
                                    };
                                    self.picker.set(c);
                                    self.paint = true;
                                }
                            }
                        });
                    }
                    ui.add_space(10.0);
                    let mut rgb = [self.state.color.r, self.state.color.g, self.state.color.b];
                    if colour_button(ui, "Custom", rgb, self.picking).clicked() {
                        self.picking = !self.picking;
                        self.picker.set(rgb);
                    }
                    if self.picking {
                        ui.add_space(8.0);
                        let (changed, done) = colour_picker::picker(ui, &mut self.picker, &mut rgb);
                        if changed {
                            self.state.color = Color {
                                r: rgb[0],
                                g: rgb[1],
                                b: rgb[2],
                            };
                            self.paint = true;
                        }
                        if done {
                            self.picking = false;
                        }
                    }
                });
                if !uses_color {
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new("This effect has its own colours.")
                            .color(MUTED)
                            .size(13.5),
                    );
                } else if rainbow {
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new("Rainbow ignores the colour above.")
                            .color(MUTED)
                            .size(13.5),
                    );
                }
            });

            theme::panel(c1, |ui| {
                let left = egui::Layout::top_down(egui::Align::Min);
                ui.with_layout(left, |ui| {
                    theme::heading(ui, "Brightness");
                    let mut b = self.state.brightness;
                    if steps(ui, "brightness", &mut b) {
                        self.state.brightness = b;
                    }
                    if !per_key {
                        ui.add_space(10.0);
                        theme::heading(ui, "Speed");
                        let mut sp = self.state.speed;
                        ui.add_enabled_ui(!per_key, |ui| {
                            if steps(ui, "speed", &mut sp) {
                                self.state.speed = sp;
                            }
                        });
                        ui.add_space(10.0);
                        theme::heading(ui, "Direction");
                        let dirs = mode_directions(self.state.mode);
                        if dirs.is_empty() {
                            ui.label(
                                RichText::new("This effect has no direction.")
                                    .color(MUTED)
                                    .size(13.5),
                            );
                        } else {
                            theme::segmented(ui, "", &mut self.state.direction, dirs);
                        }
                    }
                });
            });
        });
        if std::mem::take(&mut self.paint) && per_key {
            let c = [self.state.color.r, self.state.color.g, self.state.color.b];
            if !self.paint_open {
                self.snapshot();
                self.paint_open = true;
            }
            for led in self.selection.iter().filter_map(|s| led_slot(*s)) {
                self.perkey.insert(led, c);
            }
            self.pending_recent = Some(c);
        }
        if !ui.input(|i| i.pointer.primary_down()) {
            self.paint_open = false;
            if let Some(c) = self.pending_recent.take() {
                self.remember(c);
            }
        }
        if per_key {
            self.group_and_gradient_ui(ui, layout);
        }
        ui.add_space(12.0);
        self.favourites_ui(ui);
    }

    /// Select, undo and clear controls under the board.
    fn selection_row(&mut self, ui: &mut Ui, layout: &LayoutDef) {
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            if theme::secondary(ui, "Select all", true).clicked() {
                self.selection = lighting_tools::all_keys(layout);
            }
            if theme::secondary(ui, "Select none", !self.selection.is_empty()).clicked() {
                self.selection.clear();
            }
            if theme::secondary(ui, "Invert", true).clicked() {
                self.selection = lighting_tools::invert(layout, &self.selection);
            }
            for q in Quick::ALL {
                if theme::secondary(ui, q.name(), true).clicked() {
                    self.selection = lighting_tools::quick_select(layout, q);
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            if theme::secondary(ui, "Undo", !self.undo.is_empty()).clicked() {
                self.undo_step();
            }
            if theme::secondary(ui, "Redo", !self.redo.is_empty()).clicked() {
                self.redo_step();
            }
            if theme::secondary(ui, "Clear colour", !self.selection.is_empty()).clicked() {
                self.snapshot();
                for led in self.selection.iter().filter_map(|s| led_slot(*s)) {
                    self.perkey.remove(&led);
                }
            }
            if theme::secondary(ui, "Clear all", !self.perkey.is_empty()).clicked() {
                self.snapshot();
                self.perkey.clear();
            }
            let n = self.selection.len();
            let text = match n {
                0 => "Click or drag over keys to paint. Right-click copies a key's colour."
                    .to_owned(),
                n => format!("{n} selected"),
            };
            ui.label(RichText::new(text).color(MUTED).size(13.5));
        });
    }

    /// Recent colours, named groups and gradients.
    fn group_and_gradient_ui(&mut self, ui: &mut Ui, layout: &LayoutDef) {
        ui.add_space(12.0);
        theme::panel(ui, |ui| {
            theme::heading(ui, "Groups");
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.group_name)
                        .hint_text("Name")
                        .char_limit(24),
                );
                let ok = !self.group_name.trim().is_empty() && !self.selection.is_empty();
                if theme::secondary(ui, "Save selection", ok).clicked() {
                    let name = self.group_name.trim().to_owned();
                    let mut slots: Vec<usize> = self.selection.iter().copied().collect();
                    slots.sort_unstable();
                    self.groups.retain(|(n, _)| *n != name);
                    self.groups.push((name, slots));
                    self.group_name.clear();
                }
                let mut remove = None;
                for (i, (name, slots)) in self.groups.iter().enumerate() {
                    if theme::secondary(ui, name, true).clicked() {
                        self.selection = slots.iter().copied().collect();
                    }
                    if theme::link(ui, "\u{d7}").clicked() {
                        remove = Some(i);
                    }
                }
                if let Some(i) = remove {
                    self.groups.remove(i);
                }
            });
        });
        ui.add_space(12.0);
        theme::panel(ui, |ui| {
            theme::heading(ui, "Gradient");
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("From the colour above to").color(MUTED));
                for rgb in PRESETS {
                    let (rect, resp) =
                        ui.allocate_exact_size(egui::vec2(24.0, 24.0), egui::Sense::click());
                    let chosen = self.grad_end == rgb;
                    if chosen {
                        ui.painter().rect_stroke(
                            rect.expand(1.0),
                            5.0,
                            egui::Stroke::new(2.0_f32, theme::TEXT),
                            egui::StrokeKind::Outside,
                        );
                    }
                    ui.painter().rect(
                        rect,
                        4.0,
                        Color32::from_rgb(rgb[0], rgb[1], rgb[2]),
                        egui::Stroke::new(1.0_f32, Color32::from_black_alpha(40)),
                        egui::StrokeKind::Inside,
                    );
                    if resp
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                    {
                        self.grad_end = rgb;
                    }
                }
            });
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let from = [self.state.color.r, self.state.color.g, self.state.color.b];
                for (text, horizontal) in [("Left to right", true), ("Top to bottom", false)] {
                    if theme::secondary(ui, text, !self.selection.is_empty()).clicked() {
                        self.snapshot();
                        for (slot, c) in lighting_tools::gradient(
                            layout,
                            &self.selection,
                            from,
                            self.grad_end,
                            horizontal,
                        ) {
                            if let Some(led) = led_slot(slot) {
                                self.perkey.insert(led, c);
                            }
                        }
                    }
                }
            });
        });
    }

    fn favourites_ui(&mut self, ui: &mut Ui) {
        theme::panel(ui, |ui| {
            theme::heading(ui, "Favourites");
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.fav_name)
                        .hint_text("Name")
                        .char_limit(40)
                        .desired_width(200.0),
                );
                let name = self.fav_name.trim().to_owned();
                if theme::secondary(ui, "Save", !name.is_empty()).clicked() {
                    let pk = (self.state.mode == MODE_PER_KEY).then(|| self.perkey.clone());
                    save_favourite(&mut self.favourites, &name, self.state, pk);
                    self.fav_name.clear();
                }
            });
            let mut apply = None;
            let mut delete = None;
            for (i, f) in self.favourites.iter().enumerate() {
                ui.horizontal(|ui| {
                    let c = f.state.color;
                    let (rect, _) =
                        ui.allocate_exact_size(egui::vec2(18.0, 18.0), egui::Sense::hover());
                    ui.painter().rect(
                        rect,
                        3.0,
                        Color32::from_rgb(c.r, c.g, c.b),
                        egui::Stroke::new(1.0_f32, Color32::from_black_alpha(40)),
                        egui::StrokeKind::Inside,
                    );
                    ui.label(RichText::new(&f.name).color(theme::TEXT));
                    ui.label(RichText::new(mode_name(f.state.mode)).color(MUTED));
                    if theme::link(ui, "Use").clicked() {
                        apply = Some(i);
                    }
                    if theme::link(ui, "Delete").clicked() {
                        delete = Some(i);
                    }
                });
            }
            if let Some(i) = apply {
                self.state = self.favourites[i].state;
                if let Some(p) = &self.favourites[i].perkey {
                    self.perkey = p.clone();
                }
                let c = self.state.color;
                self.picker.set([c.r, c.g, c.b]);
            }
            if let Some(i) = delete {
                self.favourites.remove(i);
            }
        });
    }
}

fn save_favourite(
    list: &mut Vec<Favourite>,
    name: &str,
    state: RgbState,
    perkey: Option<PerKeyMap>,
) {
    match list.iter_mut().find(|f| f.name == name) {
        Some(f) => {
            f.state = state;
            f.perkey = perkey;
        }
        None => list.push(Favourite {
            name: name.to_owned(),
            state,
            perkey,
        }),
    }
}

fn perkey_json(m: &PerKeyMap) -> serde_json::Value {
    serde_json::Value::Array(
        m.iter()
            .map(|(s, c)| serde_json::json!([s, colour_picker::hex(*c)]))
            .collect(),
    )
}

fn perkey_from_json(v: &serde_json::Value) -> Option<PerKeyMap> {
    let mut out = PerKeyMap::new();
    for e in v.as_array()? {
        let slot = e.get(0)?.as_u64()? as usize;
        let c = colour_picker::parse_hex(e.get(1)?.as_str()?)?;
        if LED_SLOTS.contains(&slot) {
            out.insert(slot, c);
        }
    }
    Some(out)
}

fn parse_perkey(s: &str) -> Option<PerKeyMap> {
    perkey_from_json(&serde_json::from_str(s).ok()?)
}

fn state_json(s: &RgbState) -> serde_json::Value {
    serde_json::json!({
        "mode": s.mode,
        "color": format!("#{:02x}{:02x}{:02x}", s.color.r, s.color.g, s.color.b),
        "rainbow": s.rainbow,
        "brightness": s.brightness,
        "speed": s.speed,
        "direction": s.direction,
    })
}

fn state_from_json(v: &serde_json::Value) -> Option<RgbState> {
    let n = |k: &str| v.get(k).and_then(|x| x.as_u64());
    let [r, g, b] = colour_picker::parse_hex(v.get("color")?.as_str()?)?;
    let mode = n("mode")? as u8;
    if mode > MODE_PER_KEY {
        return None;
    }
    let direction = n("direction")? as u8;
    // Keep only directions the effect offers.
    let dirs = mode_directions(mode);
    let direction = if dirs.is_empty() || dirs.iter().any(|(d, _)| *d == direction) {
        direction
    } else {
        dirs[0].0
    };
    Some(RgbState {
        mode,
        color: Color { r, g, b },
        rainbow: v.get("rainbow")?.as_bool()?,
        brightness: (n("brightness")? as u8).clamp(1, 5),
        speed: (n("speed")? as u8).clamp(1, 5),
        direction,
    })
}

fn parse_stored(s: &str) -> Option<(RgbState, Vec<Favourite>)> {
    let v: serde_json::Value = serde_json::from_str(s).ok()?;
    let state = state_from_json(v.get("state")?)?;
    let favs = v
        .get("favourites")
        .and_then(|f| f.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|f| {
                    Some(Favourite {
                        name: f.get("name")?.as_str()?.to_owned(),
                        state: state_from_json(f.get("state")?)?,
                        perkey: f.get("perkey").and_then(perkey_from_json),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Some((state, favs))
}

type Groups = Vec<(String, Vec<usize>)>;

fn parse_extras(s: &str) -> (Vec<[u8; 3]>, Groups) {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(s) else {
        return Default::default();
    };
    let recent = v
        .get("recent")
        .and_then(|r| serde_json::from_value::<Vec<[u8; 3]>>(r.clone()).ok())
        .unwrap_or_default();
    let groups = v
        .get("groups")
        .and_then(|g| g.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|g| {
                    let name = g.get("name")?.as_str()?.to_owned();
                    let slots = serde_json::from_value(g.get("slots")?.clone()).ok()?;
                    Some((name, slots))
                })
                .collect()
        })
        .unwrap_or_default();
    (recent, groups)
}

/// Levels 1 to 5 as joined boxes, like the keyboard's own five steps.
fn steps(ui: &mut Ui, id: &str, value: &mut u8) -> bool {
    let opts: Vec<(u8, String)> = (1..=5).map(|v| (v, v.to_string())).collect();
    let refs: Vec<(u8, &str)> = opts.iter().map(|(v, t)| (*v, t.as_str())).collect();
    ui.push_id(id, |ui| theme::segmented(ui, "", value, &refs))
        .inner
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_and_favourites_round_trip() {
        let mut t = LightingTab::new(None, None);
        t.state = RgbState {
            mode: 9,
            color: Color { r: 1, g: 2, b: 3 },
            rainbow: true,
            brightness: 2,
            speed: 4,
            direction: 2,
        };
        save_favourite(&mut t.favourites, "Night", t.state, None);
        let back = LightingTab::new(Some(t.to_json()), Some(t.perkey_json()));
        assert_eq!(back.state, t.state);
        assert_eq!(back.favourites, t.favourites);
    }

    #[test]
    fn saving_under_an_existing_name_replaces_it() {
        let mut l = Vec::new();
        save_favourite(&mut l, "A", DEFAULT_RGB_STATE, None);
        let other = RgbState {
            mode: 3,
            ..DEFAULT_RGB_STATE
        };
        save_favourite(&mut l, "A", other, None);
        assert_eq!(l.len(), 1);
        assert_eq!(l[0].state, other);
    }

    #[test]
    fn bad_storage_falls_back_to_defaults() {
        for bad in ["", "nope", "{}", r#"{"state":{"mode":99}}"#] {
            let t = LightingTab::new(Some(bad.into()), None);
            assert_eq!(t.state, DEFAULT_RGB_STATE);
            assert!(t.favourites.is_empty());
        }
    }

    #[test]
    fn stored_values_are_clamped() {
        let j = r##"{"state":{"mode":9,"color":"#ffffff","rainbow":false,"brightness":0,"speed":99,"direction":0}}"##;
        let t = LightingTab::new(Some(j.into()), None);
        assert_eq!(t.state.brightness, 1);
        assert_eq!(t.state.speed, 5);
        assert_eq!(t.state.direction, 2);
    }

    #[test]
    fn perkey_colours_and_favourites_round_trip() {
        let mut t = LightingTab::new(None, None);
        t.state.mode = MODE_PER_KEY;
        t.perkey.insert(1, [255, 0, 0]);
        t.perkey.insert(121, [1, 2, 3]);
        save_favourite(&mut t.favourites, "Mine", t.state, Some(t.perkey.clone()));
        let back = LightingTab::new(Some(t.to_json()), Some(t.perkey_json()));
        assert_eq!(back.perkey, t.perkey);
        assert_eq!(back.favourites, t.favourites);
        assert!(back.need_read);
    }

    #[test]
    fn stored_perkey_drops_slots_without_an_led() {
        let m = parse_perkey(r##"[[1,"#ff0000"],[0,"#00ff00"],[200,"#0000ff"],[107,"#ffffff"]]"##)
            .unwrap();
        assert_eq!(m.keys().copied().collect::<Vec<_>>(), vec![1]);
        assert!(parse_perkey("nope").is_none());
    }

    #[test]
    fn a_read_page_replaces_the_map_unless_it_is_empty() {
        use nd75_protocol::perkey::{blank_perkey, patch_perkey};
        let mut t = LightingTab::new(None, None);
        t.perkey.insert(5, [9, 9, 9]);
        t.on_perkey(Ok(Box::new(blank_perkey())));
        assert_eq!(t.perkey.get(&5), Some(&[9, 9, 9]));
        let page = patch_perkey(
            &blank_perkey(),
            &[(2, Some([1, 2, 3])), (14, Some([4, 4, 4]))],
        );
        t.on_perkey(Ok(Box::new(page)));
        // Slot 14 has no LED, slot 5 is gone.
        assert_eq!(
            t.perkey.into_iter().collect::<Vec<_>>(),
            vec![(2, [1, 2, 3])]
        );
    }

    #[test]
    fn keyboard_state_loads_until_the_user_changes_something() {
        let mut t = LightingTab::new(None, None);
        t.on_connect();
        let read = RgbState {
            mode: 6,
            brightness: 2,
            ..DEFAULT_RGB_STATE
        };
        t.on_rgb(Ok(read));
        assert_eq!(t.state, read);
        t.touched = true;
        t.on_rgb(Ok(DEFAULT_RGB_STATE));
        assert_eq!(t.state, read);
        t.on_connect();
        assert!(!t.touched);
        t.on_rgb(Ok(RgbState {
            mode: MODE_PER_KEY,
            ..read
        }));
        assert!(t.need_read && t.state.mode == MODE_PER_KEY);
    }

    #[test]
    fn undo_and_redo_restore_per_key_colours() {
        let mut t = LightingTab::new(None, None);
        t.snapshot();
        t.perkey.insert(1, [1, 2, 3]);
        t.snapshot();
        t.perkey.insert(2, [4, 5, 6]);
        t.undo_step();
        assert_eq!(t.perkey.len(), 1);
        t.undo_step();
        assert!(t.perkey.is_empty());
        t.redo_step();
        assert_eq!(t.perkey.get(&1), Some(&[1, 2, 3]));
        t.snapshot();
        assert!(t.redo.is_empty());
    }

    #[test]
    fn recent_colours_keep_eight_newest_first_and_round_trip() {
        let mut t = LightingTab::new(None, None);
        for i in 0..10u8 {
            t.remember([i, 0, 0]);
        }
        t.remember([5, 0, 0]);
        assert_eq!(t.recent.len(), 8);
        assert_eq!(t.recent[0], [5, 0, 0]);
        t.groups.push(("WASD".into(), vec![1, 2, 3]));
        let back = LightingTab::new(Some(t.to_json()), None);
        assert_eq!(back.recent, t.recent);
        assert_eq!(back.groups, t.groups);
    }
}
