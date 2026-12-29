//! The help and the About window. Both are part of the program, so they are there without internet.

use egui::{Color32, RichText, Ui, vec2};

use crate::menu::readable;
use crate::platform;
use crate::settings::{folder, folder_hint};
use crate::update;

const MAKER: &str = "https://magicapps.dev";
const REPOSITORY: &str = env!("CARGO_PKG_REPOSITORY");
const NEW_ISSUE: &str = concat!(env!("CARGO_PKG_REPOSITORY"), "/issues/new");
/// Below this width the list of topics goes on top.
const WIDE: f32 = 430.0;

const LIST: f32 = 165.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Topic {
    #[default]
    Start,
    Still,
    Listen,
    Looks,
    Window,
    Keys,
    Updates,
    Flashing,
    Trouble,
}

/// Text between `**` is emphasized.
const TOPICS: [(Topic, &str, &[&str]); 9] = [
    (
        Topic::Start,
        "Getting started",
        &[
            "Play something in any program, and the picture moves with it. There is nothing to connect: Stipple listens to what your computer plays.",
            "Pick another picture under **Scene**, or press the left and right arrow keys.",
            "**View > Customize…** changes speed, colors and more. Double-click the picture for full screen.",
            "Every setting is in the menu bar. Right-clicking the picture brings up the same menus.",
        ],
    ),
    (
        Topic::Still,
        "If nothing moves",
        &[
            "Check that something is playing and that you can hear it. After a few seconds of silence the picture fades to black, and it comes back with the sound.",
            "Look under **Listen**. With **Only this app** or an output device, everything else is ignored. **Everything you hear** is the safe choice.",
            "If the app you want isn't listed, start playing in it first and open the menu again.",
            "The picture also pauses while other windows cover it. If you record or share it from behind other windows, turn off **View > Pause when covered**.",
        ],
    ),
    (
        Topic::Listen,
        "What it listens to",
        &[
            "**Everything you hear** is all the sound your computer plays.",
            "**Everything you hear & say** adds your default microphone. With a Bluetooth headset that can make music sound worse. If it does, choose another default microphone in your system's sound settings.",
            "**Only this app** follows one program.",
            "**Output device** stays with one set of speakers or headphones.",
            "**Microphone or other input** reacts to a microphone or line in.",
            "Stipple never records or saves sound, and it sends nothing about what you play or say anywhere. It only opens a microphone if you choose an entry that uses one.",
        ],
    ),
    (
        Topic::Looks,
        "Scenes and colors",
        &[
            "The scenes are under **Scene**. Click the star next to a scene to add it to your favorites, or press S while it is on. **Scene > Favorites** lists them.",
            "**Scene > Random play** moves on by itself after a while, on a beat. **Random all** picks from all scenes, and **Random favorites** only from your favorites. Below that you choose how often.",
            "**View > Customize…** has these for all scenes at once:",
            "**Speed**, **Distance** and **Force** set how fast shapes move, how far they travel, and how hard the music pushes them.",
            "**Colors** goes from the scene's own to one color, colors that go together, a rainbow, or a palette. You can make your own palettes.",
            "**Reset** brings back the original look and keeps your palettes.",
        ],
    ),
    (
        Topic::Window,
        "Window and screen",
        &[
            "**Full screen** and **Always on top** are under **View**. Drag the picture to move the window.",
            "You can hide the title bar and the menu bar there too. Press Alt to get the menu bar back for a moment, or right-click the picture.",
            "In full screen, without a title bar and in very low windows, the menu bar shows while you move the mouse.",
            "**File** has starting Stipple when you log in, and keeping the display awake.",
            "If it uses too much power, choose **Power saver** under **View > Quality**.",
        ],
    ),
    (Topic::Keys, "Keyboard and mouse", &[]),
    (
        Topic::Updates,
        "Updates",
        &[
            "Choose under **Help > Updates** how new versions get here:",
            "**Full auto** installs them and restarts once nothing has played for a minute, or after a day.",
            "**Semi auto** installs them, and you choose when to restart.",
            "**Manual** only looks when you click **Check for updates**.",
            "**No internet** never goes online. This applies until you choose something else.",
            "Updates come from GitHub, which sees your internet address then, as with any download. Stipple goes online for nothing else.",
        ],
    ),
    (
        Topic::Flashing,
        "Flashing lights",
        &[
            "Some scenes, among them Tunnel, Whirlpool and Waveform, can flash quickly with the music. That can trigger seizures in people with photosensitive epilepsy.",
            "More **Speed** or **Force** under **View > Customize…** makes scenes flash more, and others start to as well.",
        ],
    ),
    (
        Topic::Trouble,
        "If something goes wrong",
        &[
            "If the picture is broken or Stipple closes by itself, update your graphics driver first.",
            "On a computer with two graphics cards, try the other one under **View > Graphics card**.",
            "If that doesn't help, report the problem on GitHub and attach stipple.log. If you have started Stipple again since, attach stipple.previous.log too. The logs leave out the names of your apps and audio devices.",
        ],
    ),
];

const KEYS: [(&str, &str); 13] = [
    ("Right-click", "All settings"),
    ("Double-click", "Full screen"),
    ("Drag the picture", "Move the window"),
    ("Left, Right", "Previous or next scene"),
    ("Space", "Random scene, or random favorite"),
    ("S", "Add the scene to your favorites, or remove it"),
    ("F11, F or Enter", "Full screen"),
    ("Esc", "Close a panel, or leave full screen"),
    ("C", "Customize"),
    ("F1", "Help"),
    ("Alt", "Go to the menu bar"),
    ("Alt+F, L, S, V, H", "Open a menu"),
    ("Arrows, Enter", "Move around in a menu, and choose"),
];

#[derive(Default)]
pub struct Help {
    pub open: bool,
    pub topic: Topic,
}

impl Help {
    pub fn show(&mut self, ui: &mut Ui) {
        let room = ui.max_rect().shrink(10.0);
        let wide = room.width() >= WIDE;
        let mut open = self.open;
        window(ui, "Stipple Help", &mut open, |ui| {
            let height = (room.height() - 60.0).clamp(60.0, 330.0);
            if !wide {
                ui.set_width((room.width() - 30.0).max(100.0));
                let title = TOPICS.iter().find(|t| t.0 == self.topic).map_or("", |t| t.1);
                egui::ComboBox::from_id_salt("topic").selected_text(title).width(ui.available_width()).show_ui(ui, |ui| self.list(ui));
                ui.add_space(4.0);
                self.text(ui, height - 30.0);
                return;
            }
            ui.set_width((room.width() - 30.0).min(560.0));
            ui.allocate_ui_with_layout(vec2(ui.available_width(), height), egui::Layout::left_to_right(egui::Align::Min), |ui| {
                ui.allocate_ui(vec2(LIST, height), |ui| {
                    egui::ScrollArea::vertical().id_salt("topics").max_height(height).show(ui, |ui| {
                        ui.set_width(LIST);
                        ui.with_layout(egui::Layout::top_down_justified(egui::Align::Min), |ui| self.list(ui));
                    });
                });
                ui.separator();
                ui.vertical(|ui| self.text(ui, height));
            });
        });
        self.open = open;
    }

    fn list(&mut self, ui: &mut Ui) {
        for (topic, title, _) in TOPICS {
            ui.selectable_value(&mut self.topic, topic, title);
        }
    }

    fn text(&self, ui: &mut Ui, height: f32) {
        let Some((topic, title, paragraphs)) = TOPICS.iter().find(|t| t.0 == self.topic) else { return };
        // Each topic starts at its top, and the window keeps its size.
        egui::ScrollArea::vertical().id_salt(title).max_height(height).min_scrolled_height(height).auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            ui.label(RichText::new(*title).size(17.0).strong());
            for paragraph in *paragraphs {
                ui.label(emphasized(ui, paragraph));
            }
            match topic {
                Topic::Keys => keys(ui),
                Topic::Trouble => {
                    ui.horizontal_wrapped(|ui| {
                        report(ui);
                        show_log(ui);
                    });
                    if let Some(hint) = folder_hint() {
                        ui.weak(format!("Settings and logs are in {hint}."));
                    }
                }
                _ => {}
            }
        });
    }
}

/// `drawn_with` names the graphics card.
pub fn about(ui: &mut Ui, open: &mut bool, icon: &mut Option<egui::TextureHandle>, drawn_with: &str) {
    let icon = icon.get_or_insert_with(|| ui.ctx().load_texture("icon", icon_image(1), egui::TextureOptions::LINEAR)).clone();
    let room = ui.max_rect().shrink(10.0);
    window(ui, "About Stipple", open, |ui| {
        ui.set_width((room.width() - 30.0).clamp(100.0, 330.0));
        egui::ScrollArea::vertical().max_height((room.height() - 60.0).max(60.0)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.image((icon.id(), vec2(64.0, 64.0)));
                ui.add_space(6.0);
                ui.vertical(|ui| {
                    ui.label(RichText::new("Stipple").size(22.0).strong());
                    ui.label(format!("Version {}", update::CURRENT));
                    link(ui, "by MagicApps", MAKER);
                });
            });
            ui.add_space(6.0);
            ui.label("A music visualizer that reacts to anything your computer plays.");
            ui.weak(format!("Drawn with {drawn_with}"));
            ui.separator();
            ui.label("Free and open source under the MIT license. Copyright © 2026 MagicInUse.");
            ui.horizontal_wrapped(|ui| {
                link(ui, "Stipple on GitHub", REPOSITORY);
                ui.weak("·");
                link(ui, "Licenses of its parts", &format!("{REPOSITORY}/blob/v{}/licenses/THIRD-PARTY.txt", update::CURRENT));
            });
            ui.separator();
            if let (Some(folder), Some(hint)) = (folder(), folder_hint()) {
                ui.label("Your favorites and settings stay on this computer:");
                if ui.link(hint).on_hover_text(format!("Opens {}", folder.display())).clicked() {
                    platform::open(folder.as_os_str());
                }
                ui.separator();
            }
            ui.weak("Some scenes flash quickly, which can trigger seizures in people with photosensitive epilepsy.");
            ui.add_space(2.0);
            ui.horizontal_wrapped(|ui| {
                report(ui);
                show_log(ui);
            });
        });
    });
}

fn window(ui: &Ui, title: &str, open: &mut bool, content: impl FnOnce(&mut Ui)) {
    let room = ui.max_rect();
    egui::Window::new(title)
        .open(open)
        .collapsible(false)
        .constrain_to(room)
        .pivot(egui::Align2::CENTER_CENTER)
        .default_pos(room.center())
        .auto_sized()
        .show(ui.ctx(), |ui| {
            readable(ui);
            content(ui);
        });
}

fn keys(ui: &mut Ui) {
    egui::Grid::new("keys").num_columns(2).striped(true).spacing([16.0, 6.0]).show(ui, |ui| {
        for (keys, does) in KEYS {
            ui.strong(keys);
            ui.add(egui::Label::new(does).wrap());
            ui.end_row();
        }
    });
}

fn link(ui: &mut Ui, label: &str, target: &str) {
    if ui.link(label).on_hover_text(target).clicked() {
        platform::open(target.as_ref());
    }
}

fn report(ui: &mut Ui) {
    if ui.button("Report a problem…").on_hover_text("Opens GitHub in your browser").clicked() {
        platform::open(NEW_ISSUE.as_ref());
    }
}

fn show_log(ui: &mut Ui) {
    if let Some(folder) = folder()
        && ui.button("Show the log…").on_hover_text("Opens the folder with stipple.log").clicked()
    {
        platform::open(folder.as_os_str());
    }
}

fn emphasized(ui: &Ui, text: &str) -> egui::text::LayoutJob {
    let font = egui::TextStyle::Body.resolve(ui.style());
    let mut job = egui::text::LayoutJob::default();
    for (i, part) in text.split("**").enumerate() {
        let color = if i % 2 == 1 { ui.visuals().strong_text_color() } else { ui.visuals().text_color() };
        job.append(part, 0.0, egui::TextFormat { font_id: font.clone(), color, ..Default::default() });
    }
    job
}

/// Made smaller by half so many times. Drawn at a fraction of its size it would look jagged.
pub fn icon_image(halvings: u32) -> egui::ColorImage {
    let Some((pixels, width, height)) = platform::icon_pixels() else { return egui::ColorImage::filled([1, 1], Color32::TRANSPARENT) };
    let whole = egui::ColorImage::from_rgba_unmultiplied([width as usize, height as usize], &pixels);
    (0..halvings).fold(whole, |image, _| half(&image))
}

fn half(image: &egui::ColorImage) -> egui::ColorImage {
    let [width, height] = image.resolution();
    let at = |x: usize, y: usize| image.pixels()[y * width + x].to_array().map(u32::from);
    let half = (0..height / 2).flat_map(|y| (0..width / 2).map(move |x| (x * 2, y * 2))).map(|(x, y)| {
        let four = [at(x, y), at(x + 1, y), at(x, y + 1), at(x + 1, y + 1)];
        let [r, g, b, a] = std::array::from_fn(|c| (four.iter().map(|p| p[c]).sum::<u32>() / 4) as u8);
        Color32::from_rgba_premultiplied(r, g, b, a)
    });
    egui::ColorImage::new([width / 2, height / 2], half.collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_help_is_well_formed() {
        for (topic, title, paragraphs) in TOPICS {
            assert_eq!(TOPICS.iter().filter(|t| t.0 == topic).count(), 1, "{title}");
            assert!(paragraphs.iter().all(|p| p.matches("**").count() % 2 == 0), "{title}");
        }
    }

    #[test]
    fn the_icon_is_there() {
        assert_eq!(icon_image(1).resolution(), [128, 128]);
        assert_eq!(icon_image(3).resolution(), [32, 32]);
    }
}
