//! The panel for changing how scenes move and which colours they have. The picture behind it shows
//! every change right away.

use egui::{Color32, Mesh, Pos2, Rect, Response, Sense, Shape, Slider, Stroke, TextEdit, Ui, pos2, vec2};

use crate::settings::Settings;
use crate::style::{Colors, Harmony, LONGEST_NAME, MOST_PALETTES, Motion, Paint, Palette, Pick, STOPS, Tone, ready};

const WIDTH: f32 = 272.0;
const WHEEL: f32 = 150.0;

/// What the panel remembers while the program runs.
#[derive(Default)]
pub struct Panel {
    pub open: bool,
    /// Which colour of a palette the wheel changes.
    stop: usize,
    /// The colour code while it is being typed.
    code: Option<String>,
    /// Delete was clicked once.
    deleting: bool,
}

impl Panel {
    pub fn show(&mut self, ui: &mut Ui, settings: &mut Settings, still: bool, preview: bool) {
        let room = ui.max_rect().shrink(10.0);
        let mut open = self.open;
        egui::Window::new("Customize")
            .open(&mut open)
            .collapsible(false)
            .constrain_to(ui.max_rect())
            .pivot(egui::Align2::RIGHT_TOP)
            .default_pos(room.right_top())
            .auto_sized()
            .show(ui.ctx(), |ui| {
                ui.set_width(WIDTH.min(room.width() - 30.0).max(100.0));
                let height = (room.height() - 50.0).max(40.0);
                egui::ScrollArea::vertical().max_height(height).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    if preview {
                        ui.weak("Nothing is playing, so this is a silent preview.");
                    }
                    motion(ui, &mut settings.motion, still);
                    ui.separator();
                    self.colors(ui, &mut settings.colors);
                });
            });
        self.open = open;
    }

    fn colors(&mut self, ui: &mut Ui, colors: &mut Colors) {
        // Own palettes are work, so they stay.
        let fresh = Colors { own: colors.own.clone(), ..Colors::default() };
        if heading(ui, "Colors", *colors != fresh) {
            *colors = fresh;
            self.code = None;
        }
        let before = (colors.paint, colors.pick.clone());
        ui.horizontal_wrapped(|ui| {
            for (paint, label, hover) in Paint::ALL {
                ui.selectable_value(&mut colors.paint, paint, label).on_hover_text(hover);
            }
        });
        ui.add_space(4.0);
        match colors.paint {
            Paint::Scene => {}
            Paint::Single => {
                self.wheel(ui, &mut [colors.tone], 0, |tones, _| colors.tone = tones[0]);
                self.fine_tune(ui, &mut colors.tone);
            }
            Paint::Harmony => {
                let mut corners = colors.harmony.corners(colors.tone);
                self.wheel(ui, &mut corners, 0, |tones, moved| {
                    // Any of them turns the lot.
                    let by = tones[moved].hue - colors.harmony.corners(colors.tone)[moved].hue;
                    colors.tone.hue = (colors.tone.hue + by).rem_euclid(1.0);
                    colors.tone.saturation = tones[moved].saturation;
                });
                ui.horizontal_wrapped(|ui| {
                    for (harmony, label) in Harmony::ALL {
                        ui.selectable_value(&mut colors.harmony, harmony, label);
                    }
                });
                self.fine_tune(ui, &mut colors.tone);
            }
            Paint::Rainbow => {}
            Paint::Palette => self.palettes(ui, colors),
        }
        if before != (colors.paint, colors.pick.clone()) {
            (self.stop, self.code) = (0, None);
        }
        if let Some(tones) = colors.tones().filter(|_| matches!(colors.paint, Paint::Single | Paint::Harmony | Paint::Rainbow)) {
            strip(ui, &tones, ui.available_width(), 10.0);
        }
        ui.add_space(4.0);
        if colors.can_turn() {
            slider(ui, "Hue", "Turns all colors around the wheel", |ui| {
                let mut degrees = colors.turn * 360.0;
                let slider = Slider::new(&mut degrees, -180.0..=180.0).fixed_decimals(0).suffix("°");
                if ui.add(slider).changed() && moved(degrees, colors.turn * 360.0) {
                    colors.turn = snap(degrees, 0.0, 4.0) / 360.0;
                }
            });
        }
        slider(ui, "Vividness", "0% is black and white", |ui| percent(ui, &mut colors.vividness, 0.0..=Colors::MOST_VIVID, false));
        slider(ui, "Color speed", "How fast colors change by themselves. 0% stands still.", |ui| {
            percent(ui, &mut colors.speed, 0.0..=Colors::FASTEST, false);
        });
    }

    fn palettes(&mut self, ui: &mut Ui, colors: &mut Colors) {
        const COLUMNS: f32 = 3.0;
        let width = ((ui.available_width() - ui.spacing().item_spacing.x * (COLUMNS - 1.0)) / COLUMNS).floor();
        let offer = |ui: &mut Ui, pick: Pick, palette: &Palette, picked: &mut Pick| {
            if swatch(ui, palette, width, *picked == pick).clicked() {
                *picked = pick;
            }
        };
        // Own ones come first, with what changes them, so that the wheel stays close to its colours.
        if !colors.own.is_empty() {
            ui.weak("Your own");
            ui.horizontal_wrapped(|ui| {
                for (i, palette) in colors.own.iter().enumerate() {
                    offer(ui, Pick::Own(i), palette, &mut colors.pick);
                }
            });
        }
        let mut copy = false;
        let mut remove = None;
        if let Pick::Own(i) = colors.pick
            && let Some(palette) = colors.own.get_mut(i)
        {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.add(TextEdit::singleline(&mut palette.name).char_limit(LONGEST_NAME).hint_text("Name").desired_width(120.0));
                copy = ui.button("Copy").clicked();
                let delete = ui.button(if self.deleting { "Really?" } else { "Delete" });
                if delete.clicked() {
                    remove = self.deleting.then_some(i);
                    self.deleting = !self.deleting;
                } else if delete.clicked_elsewhere() {
                    self.deleting = false;
                }
            });
            self.stop = self.stop.min(STOPS - 1);
            let mut stop = self.stop;
            self.wheel(ui, &mut palette.tones.clone(), stop, |tones, moved| {
                palette.tones = tones.try_into().unwrap_or(palette.tones);
                stop = moved;
            });
            ui.horizontal(|ui| {
                for (n, tone) in palette.tones.iter().enumerate() {
                    if chip(ui, *tone, n == stop).clicked() {
                        stop = n;
                    }
                }
            });
            if stop != self.stop {
                (self.stop, self.code) = (stop, None);
            }
            self.fine_tune(ui, &mut palette.tones[stop]);
        }
        ui.weak("Ready-made");
        ui.horizontal_wrapped(|ui| {
            for palette in ready() {
                offer(ui, Pick::Ready(palette.name.clone()), &palette, &mut colors.pick);
            }
        });
        if matches!(colors.pick, Pick::Ready(_)) {
            copy |= ui.button("Make my own from this").on_hover_text("A copy with colors you can change").clicked();
        }
        if copy && colors.own.len() < MOST_PALETTES {
            let from = colors.palette();
            colors.own.push(Palette { name: free_name(&from.name, &colors.own), tones: from.tones });
            colors.pick = Pick::Own(colors.own.len() - 1);
        }
        if let Some(i) = remove {
            colors.own.remove(i);
            colors.pick = if colors.own.is_empty() { Pick::default() } else { Pick::Own(i.min(colors.own.len() - 1)) };
        }
    }

    /// A colour wheel with a handle for every tone. `change` gets them after one has moved, and which.
    fn wheel(&mut self, ui: &mut Ui, tones: &mut [Tone], chosen: usize, change: impl FnOnce(&[Tone], usize)) {
        let size = WHEEL.min(ui.available_width());
        let (rect, response) = ui
            .vertical_centered(|ui| ui.allocate_exact_size(vec2(size, size), Sense::click_and_drag()))
            .inner;
        let radius = size * 0.5 - 8.0;
        let place = |tone: &Tone| rect.center() + egui::Vec2::angled(-tone.hue * std::f32::consts::TAU) * tone.saturation * radius;

        let held = response.id.with("handle");
        if let Some(pointer) = response.interact_pointer_pos()
            && response.is_pointer_button_down_on()
        {
            // The handle that is closest where the press began stays in hand until it ends.
            let nearest = || {
                let far = |i: &usize| place(&tones[*i]).distance(pointer) - if *i == chosen { 2.0 } else { 0.0 };
                (0..tones.len()).min_by(|a, b| far(a).total_cmp(&far(b))).unwrap_or(0)
            };
            let handle = ui.data(|d| d.get_temp(held)).unwrap_or_else(nearest).min(tones.len() - 1);
            ui.data_mut(|d| d.insert_temp(held, handle));
            let from = pointer - rect.center();
            // In the very middle there is no direction, so keep the one there was.
            if from.length() > 1.0 {
                tones[handle].hue = (-from.angle() / std::f32::consts::TAU).rem_euclid(1.0);
            }
            tones[handle].saturation = (from.length() / radius).min(1.0);
            self.code = None;
            change(tones, handle);
        } else {
            ui.data_mut(|d| d.remove::<usize>(held));
        }

        let painter = ui.painter_at(rect);
        painter.add(disc(rect.center(), radius));
        if tones.len() > 1 {
            for tone in tones.iter() {
                painter.line_segment([rect.center(), place(tone)], Stroke::new(1.0, Color32::from_black_alpha(110)));
            }
        }
        for (i, tone) in tones.iter().enumerate().filter(|(i, _)| *i != chosen).chain(tones.iter().enumerate().filter(|(i, _)| *i == chosen)) {
            let r = if i == chosen { 7.0 } else { 5.0 };
            painter.circle(place(tone), r, paint(*tone), Stroke::new(2.0, Color32::WHITE));
            painter.circle_stroke(place(tone), r + 1.5, Stroke::new(1.0, Color32::from_black_alpha(180)));
        }
    }

    /// What the wheel leaves open: how bright the colour is, and its exact code.
    fn fine_tune(&mut self, ui: &mut Ui, tone: &mut Tone) {
        slider(ui, "Lightness", "Darker or lighter", |ui| percent(ui, &mut tone.value, 0.0..=1.0, false));
        slider(ui, "Code", "The color as #rrggbb, to copy or paste", |ui| {
            let mut text = self.code.clone().unwrap_or_else(|| tone.hex());
            let edit = ui.add(TextEdit::singleline(&mut text).char_limit(9).desired_width(80.0));
            if edit.changed() {
                if let Some(typed) = Tone::from_hex(&text) {
                    *tone = typed;
                }
                self.code = Some(text);
            }
            if edit.lost_focus() {
                self.code = None;
            }
        });
    }
}

fn motion(ui: &mut Ui, motion: &mut Motion, still: bool) {
    if heading(ui, "Motion", *motion != Motion::default()) {
        *motion = Motion::default();
    }
    slider(ui, "Speed", "Slow motion or fast forward", |ui| percent(ui, &mut motion.speed, Motion::RANGE, true));
    ui.add_enabled_ui(!still, |ui| {
        slider(ui, "Distance", "How far shapes and trails travel before they fade", |ui| percent(ui, &mut motion.distance, Motion::RANGE, true));
    })
    .response
    .on_disabled_hover_text("Nothing travels in this scene");
    slider(ui, "Force", "How hard the music pushes the shapes", |ui| percent(ui, &mut motion.force, Motion::RANGE, true));
    // Measured: with either at its highest, the tunnel flashes over most of the picture.
    if motion.speed > 1.0 || motion.force > 1.0 {
        ui.weak("More speed or force makes scenes flash more.");
    }
}

/// A title, with a button to undo what is below it. Returns whether that was clicked.
fn heading(ui: &mut Ui, title: &str, changed: bool) -> bool {
    ui.horizontal(|ui| {
        ui.strong(title);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add_enabled(changed, egui::Button::new("Reset").small()).clicked()
        })
        .inner
    })
    .inner
}

fn slider(ui: &mut Ui, label: &str, hover: &str, add: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        let height = ui.spacing().interact_size.y;
        ui.allocate_ui_with_layout(vec2(76.0, height), egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.set_min_width(76.0);
            ui.label(label).on_hover_text(hover);
        });
        ui.spacing_mut().slider_width = (ui.available_width() - 62.0).max(40.0);
        add(ui);
    });
}

fn percent(ui: &mut Ui, value: &mut f32, range: std::ops::RangeInclusive<f32>, logarithmic: bool) {
    let mut percent = *value * 100.0;
    let slider = Slider::new(&mut percent, *range.start() * 100.0..=*range.end() * 100.0).logarithmic(logarithmic).fixed_decimals(0).suffix("%");
    let response = ui.add(slider);
    if response.changed() && moved(percent, *value * 100.0) {
        // Close to normal means normal, which is hard to hit otherwise. Typing can still get there.
        let near = if response.dragged() { 4.0 } else { 0.0 };
        *value = snap(percent, 100.0, near) / 100.0;
    }
}

/// A slider also rounds what it only shows, which must not change it.
fn moved(to: f32, from: f32) -> bool {
    (to - from).abs() > 0.51
}

fn snap(value: f32, to: f32, near: f32) -> f32 {
    if (value - to).abs() <= near { to } else { value }
}

/// "Sunset 2", or whatever number is still free.
fn free_name(from: &str, own: &[Palette]) -> String {
    let base = from.trim_end_matches(|c: char| c.is_ascii_digit()).trim_end();
    let base = if base.is_empty() { "My palette" } else { base };
    let base: String = base.chars().take(LONGEST_NAME - 4).collect();
    (2..).map(|n| format!("{base} {n}")).find(|name| own.iter().all(|p| p.name != *name)).unwrap_or(base)
}

fn paint(tone: Tone) -> Color32 {
    let [r, g, b] = tone.rgb().map(|c| (c * 255.0).round() as u8);
    Color32::from_rgb(r, g, b)
}

/// All hues around, and paler towards the middle.
fn disc(centre: Pos2, radius: f32) -> Shape {
    const SLICES: u32 = 96;
    let mut mesh = Mesh::default();
    mesh.colored_vertex(centre, Color32::WHITE);
    for i in 0..SLICES {
        let hue = i as f32 / SLICES as f32;
        let out = egui::Vec2::angled(-hue * std::f32::consts::TAU);
        let color = paint(Tone { hue, saturation: 1.0, value: 1.0 });
        mesh.colored_vertex(centre + out * (radius - 0.5), color);
        // A see-through rim keeps the edge smooth.
        mesh.colored_vertex(centre + out * (radius + 0.7), Color32::TRANSPARENT);
        let (a, b) = (1 + i * 2, 1 + (i + 1) % SLICES * 2);
        mesh.add_triangle(0, a, b);
        mesh.add_triangle(a, a + 1, b);
        mesh.add_triangle(b, a + 1, b + 1);
    }
    Shape::mesh(mesh)
}

/// The colours side by side, running into each other as they do in the picture.
fn strip(ui: &mut Ui, tones: &[Tone], width: f32, height: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    draw_strip(ui, tones, rect);
}

fn draw_strip(ui: &Ui, tones: &[Tone], rect: Rect) {
    let mut mesh = Mesh::default();
    for (i, tone) in tones.iter().enumerate() {
        let x = rect.left() + rect.width() * i as f32 / (tones.len() - 1) as f32;
        mesh.colored_vertex(pos2(x, rect.top()), paint(*tone));
        mesh.colored_vertex(pos2(x, rect.bottom()), paint(*tone));
        if i > 0 {
            let at = i as u32 * 2;
            mesh.add_triangle(at - 2, at - 1, at);
            mesh.add_triangle(at - 1, at, at + 1);
        }
    }
    ui.painter().add(Shape::mesh(mesh));
}

/// A palette to choose, with its name.
fn swatch(ui: &mut Ui, palette: &Palette, width: f32, chosen: bool) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(width, 32.0), Sense::click());
    let visuals = ui.style().interact_selectable(&response, chosen);
    if chosen || response.hovered() {
        ui.painter().rect_filled(rect, 3.0, visuals.weak_bg_fill);
    }
    let inside = rect.shrink(3.0);
    draw_strip(ui, &palette.tones, Rect::from_min_size(inside.min, vec2(inside.width(), 9.0)));
    let font = egui::FontId::proportional(12.0);
    ui.painter().with_clip_rect(inside).text(inside.left_bottom(), egui::Align2::LEFT_BOTTOM, &palette.name, font, visuals.text_color());
    response
}

/// One colour of a palette, to choose for the wheel.
fn chip(ui: &mut Ui, tone: Tone, chosen: bool) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(36.0, 20.0), Sense::click());
    ui.painter().rect_filled(rect.shrink(2.0), 3.0, paint(tone));
    if chosen || response.hovered() {
        let color = if chosen { Color32::WHITE } else { Color32::GRAY };
        ui.painter().rect_stroke(rect, 4.0, Stroke::new(1.5, color), egui::StrokeKind::Inside);
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copies_get_names_of_their_own() {
        let own = |names: &[&str]| names.iter().map(|n| Palette { name: (*n).into(), ..Default::default() }).collect::<Vec<_>>();
        assert_eq!(free_name("Sunset", &own(&[])), "Sunset 2");
        assert_eq!(free_name("Sunset 2", &own(&["Sunset 2"])), "Sunset 3");
        assert_eq!(free_name("", &own(&[])), "My palette 2");
        assert!(free_name(&"é".repeat(LONGEST_NAME), &[]).chars().count() <= LONGEST_NAME);
    }
}
