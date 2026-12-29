//! The menu bar and the right-click menu. Both are made of the same entries.

use egui::{Button, Color32, FocusDirection, Frame, Id, Key, Pos2, Popup, PopupCloseBehavior, Rect, Sense, Stroke, StrokeKind, Ui, UiBuilder, containers::menu, pos2, vec2};

use crate::audio::{Available, Source};
use crate::help::Topic;
use crate::platform;
use crate::scenes::{GROUPS, Scene};
use crate::settings::{Card, Pool, Quality, Settings, Updates};
use crate::update::{self, News};

/// Whether the menus are in the title bar, which Stipple then draws itself, with its buttons. On
/// Linux the title bar belongs to the desktop, and each has its own buttons and habits.
///
/// Building with STIPPLE_TEST_ONE_ROW has it everywhere, for trying it out on Linux.
pub const ONE_ROW: bool = cfg!(windows) || option_env!("STIPPLE_TEST_ONE_ROW").is_some();
/// Height of the bar.
pub const HEIGHT: f32 = 26.0;
/// Height of the bar when it is the title bar too.
pub const TITLE_HEIGHT: f32 = 32.0;
/// A window that is lower than this has no room to spare, so the bar only shows with the pointer.
pub const ROOM: f32 = 170.0;
/// Below this width the titles don't fit, so there is one for everything.
const WIDE: f32 = 236.0;
/// A submenu gets at least this much, even if it then has to cover a part of its menu.
const NARROW: f32 = 170.0;
/// Between a menu and its submenu.
const GAP: f32 = 2.0;
/// Names of devices can be long.
const SOURCES: f32 = 380.0;
const ICON: f32 = 34.0;
const NAME: f32 = 66.0;

const STAR: f32 = 24.0;

const SHUFFLE: [(u32, &str); 5] =
    [(30, "Every 30 seconds"), (60, "Every minute"), (180, "Every 3 minutes"), (600, "Every 10 minutes"), (1800, "Every 30 minutes")];

/// What the menu asked for, applied once egui is done borrowing.
pub enum Action {
    Go(Scene),
    /// So many scenes further.
    Step(isize),
    Random,
    Fullscreen,
    Customize,
    Help(Topic),
    About,
    LookForUpdates,
    Restart,
    /// Moves the window along with the pointer.
    Drag,
    Minimize,
    Maximize,
    /// The menu that Windows has for every window, at this place.
    WindowMenu(Pos2),
    Quit,
}

/// What the entries show and change.
pub struct Menu<'a> {
    pub settings: &'a mut Settings,
    pub starts_with_system: &'a mut bool,
    /// None when it plays the demo, which listens to nothing.
    pub available: Option<&'a Available>,
    pub scene: Scene,
    pub can_update: bool,
    pub news: Option<News>,
    pub actions: Vec<Action>,
    /// Something was chosen with the keyboard, which is done with the menu then.
    pub chosen: bool,
}

type Entries = fn(&mut Menu, &mut Ui);

/// Each title starts with the letter that opens it together with Alt.
const TITLES: [(&str, Entries); 5] = [
    ("File", |menu, ui| menu.file(ui)),
    ("Listen", |menu, ui| menu.listen(ui, SOURCES)),
    ("Scene", |menu, ui| menu.scene(ui)),
    ("View", |menu, ui| menu.view(ui)),
    ("Help", |menu, ui| menu.help(ui)),
];
const EVERYTHING: [(&str, Entries); 1] = [("Menu", |menu, ui| menu.everything(ui))];

/// What the bar needs to be the title bar too.
#[derive(Clone, Copy)]
pub struct Title {
    pub icon: egui::TextureId,
    pub maximized: bool,
}

/// Using the bar with the keyboard, as Windows programs have it: Alt goes there and back, and Alt
/// with a letter opens a menu.
#[derive(Default)]
pub struct Bar {
    /// It has the keyboard, and shows even where it is hidden otherwise.
    pub active: bool,
    /// Alt went down and nothing else has happened since.
    alt_alone: bool,
    alt: bool,
    /// Alt was let go, or pressed with this letter.
    enter: bool,
    letter: Option<char>,
}

impl Bar {
    pub fn alt(&mut self, down: bool) {
        self.alt = down;
        if down {
            self.alt_alone = true;
        } else if std::mem::take(&mut self.alt_alone) {
            self.enter = !self.active;
            self.active = self.enter;
        }
    }

    pub fn alt_is_down(&self) -> bool {
        self.alt
    }

    /// Another key or a click, so Alt was not meant for the bar.
    pub fn other_input(&mut self) {
        self.alt_alone = false;
    }

    /// The window lost the keyboard, and Alt may be let go elsewhere.
    pub fn leave(&mut self) {
        *self = Self::default();
    }

    /// A key while Alt is down. Returns whether it opens a menu.
    pub fn letter(&mut self, key: &str) -> bool {
        let letter = TITLES.iter().map(|(title, _)| &title[..1]).find(|first| self.alt && first.eq_ignore_ascii_case(key)).and_then(|first| first.chars().next());
        self.letter = letter.or(self.letter);
        self.active |= letter.is_some();
        letter.is_some()
    }

    /// Returns whether one of its menus is open.
    pub fn show(&mut self, ui: &mut Ui, rect: Rect, opacity: f32, title: Option<Title>, menu: &mut Menu) -> bool {
        let mut ui = ui.new_child(UiBuilder::new().max_rect(rect).id_salt("menu bar"));
        ui.set_opacity(opacity);
        ui.painter().rect_filled(rect, 0.0, Color32::from_gray(32));
        let mut room = rect;
        if let Some(title) = title {
            room = title_bar(&mut ui, rect, title, &mut menu.actions);
        }
        let titles: &[(&str, Entries)] = if room.width() < WIDE { &EVERYTHING } else { &TITLES };
        let mut ui = ui.new_child(UiBuilder::new().max_rect(room).id_salt("menus"));
        let underline = self.alt || self.active;
        menu::MenuBar::new().ui(&mut ui, |ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.spacing_mut().button_padding = vec2(9.0, 4.0);
            ui.spacing_mut().interact_size.y = room.height();
            ui.add_space(3.0);
            let shown: Vec<_> = titles
                .iter()
                .map(|(title, entries)| {
                    let (response, inner) = menu::MenuButton::new(label(title, underline)).ui(ui, |ui| menu.show(ui, *entries));
                    (response, inner.is_some())
                })
                .collect();
            self.active &= !menu.chosen;
            self.keys(ui, titles, &shown)
        })
        .inner
    }

    fn keys(&mut self, ui: &mut Ui, titles: &[(&str, Entries)], shown: &[(egui::Response, bool)]) -> bool {
        let popup = |i: usize| Popup::default_response_id(&shown[i].0);
        let go = |i: usize, open: bool| {
            shown[i].0.request_focus();
            if open {
                Popup::open_id(ui.ctx(), popup(i));
            }
        };
        if std::mem::take(&mut self.enter) {
            go(0, false);
        }
        if let Some(letter) = self.letter.take() {
            go(titles.iter().position(|(title, _)| title.starts_with(letter)).unwrap_or(0), true);
        }
        let (left, right, down) = ui.input(|i| (i.key_pressed(Key::ArrowLeft), i.key_pressed(Key::ArrowRight), i.key_pressed(Key::ArrowDown)));
        let open = shown.iter().position(|(_, open)| *open);
        // Left and right go to the next title, except where they belong to a submenu.
        let submenu = |i: usize| menu::MenuState::from_id(ui.ctx(), popup(i), |state| state.open_item);
        let was_in_submenu = self.in_submenu(ui, open.and_then(submenu));
        let here = open.or_else(|| shown.iter().position(|(response, _)| response.has_focus()));
        if let Some(here) = here {
            let step = right as usize + (shown.len() - 1) * left as usize;
            if step > 0 && !was_in_submenu && open.and_then(submenu).is_none() {
                go((here + step) % shown.len(), open.is_some());
                ui.memory_mut(|m| m.move_focus(FocusDirection::None));
            } else if down && open.is_none() {
                go(here, true);
                ui.memory_mut(|m| m.move_focus(FocusDirection::None));
            }
        }
        let any_open = (0..shown.len()).any(|i| Popup::is_id_open(ui.ctx(), popup(i)));
        self.active &= any_open || shown.iter().any(|(response, _)| response.has_focus());
        if !self.active && !any_open {
            // The arrows and Space are for the picture again.
            shown.iter().filter(|(response, _)| response.has_focus()).for_each(|(response, _)| response.surrender_focus());
        }
        any_open
    }

    /// Whether a submenu was open the last time, because the key that closes it already has by now.
    fn in_submenu(&self, ui: &Ui, now: Option<Id>) -> bool {
        let id = Id::unique("menu bar submenu");
        ui.data_mut(|d| {
            let before = d.get_temp(id).unwrap_or(false);
            d.insert_temp(id, now.is_some());
            before
        })
    }
}

/// The icon, the name and the buttons of the window. Returns the room between them for the menus.
fn title_bar(ui: &mut Ui, rect: Rect, title: Title, actions: &mut Vec<Action>) -> Rect {
    let whole = ui.interact(rect, ui.scope_id().with("title"), Sense::click_and_drag());
    if whole.double_clicked() {
        actions.push(Action::Maximize);
    } else if whole.drag_started_by(egui::PointerButton::Primary) {
        actions.push(Action::Drag);
    } else if whole.secondary_clicked() {
        actions.push(Action::WindowMenu(whole.interact_pointer_pos().unwrap_or(rect.left_bottom())));
    }

    // In a narrow window everything makes way for the menus and the buttons.
    let width = if rect.width() >= 480.0 { 46.0 } else if rect.width() >= 330.0 { 34.0 } else { 30.0 };
    let mut right = rect.right();
    for (name, action) in [("Close", Action::Quit), (if title.maximized { "Restore" } else { "Maximize" }, Action::Maximize), ("Minimize", Action::Minimize)] {
        let place = Rect::from_min_max(pos2(right - width, rect.top()), pos2(right, rect.bottom()));
        right -= width;
        let button = ui.interact(place, ui.scope_id().with(width as u32).with(right as i32), Sense::click());
        button.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
        let closes = matches!(action, Action::Quit);
        let fill = match (button.is_pointer_button_down_on(), button.hovered(), closes) {
            (true, _, true) => Color32::from_rgb(200, 64, 49),
            (_, true, true) => Color32::from_rgb(196, 43, 28),
            (true, ..) => Color32::from_gray(42),
            (_, true, _) => Color32::from_gray(52),
            _ => Color32::TRANSPARENT,
        };
        ui.painter().rect_filled(place, 0.0, fill);
        sign(ui, place.center(), name);
        if button.clicked() {
            actions.push(action);
        }
    }

    let mut left = rect.left();
    let spare = right - left - ICON;
    if spare >= 60.0 {
        let place = Rect::from_center_size(pos2(left + 18.0, rect.center().y), vec2(16.0, 16.0));
        ui.painter().image(title.icon, place, Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)), Color32::WHITE);
        let icon = ui.interact(place.expand(6.0), ui.scope_id().with("icon"), Sense::click());
        if icon.double_clicked() {
            actions.push(Action::Quit);
        } else if icon.clicked() || icon.secondary_clicked() {
            actions.push(Action::WindowMenu(rect.left_bottom()));
        }
        left += ICON;
    }
    if spare >= WIDE + NAME {
        let color = if ui.input(|i| i.focused) { Color32::WHITE } else { Color32::from_gray(140) };
        ui.painter().text(pos2(left, rect.center().y), egui::Align2::LEFT_CENTER, "Stipple", egui::FontId::proportional(13.0), color);
        left += NAME - 10.0;
    }
    Rect::from_min_max(pos2(left, rect.top()), pos2(right, rect.bottom()))
}

/// What is on the buttons of the window, sharp at any scaling.
fn sign(ui: &Ui, center: Pos2, name: &str) {
    let scale = ui.pixels_per_point();
    let stroke = Stroke::new(scale.round().max(1.0) / scale, Color32::from_gray(235));
    let half = (5.0 * scale).round() / scale;
    let center = pos2(((center.x * scale).floor() + 0.5) / scale, ((center.y * scale).floor() + 0.5) / scale);
    let square = Rect::from_center_size(center, vec2(half, half) * 2.0);
    let painter = ui.painter();
    match name {
        "Minimize" => _ = painter.line_segment([square.left_center(), square.right_center()], stroke),
        "Maximize" => _ = painter.rect_stroke(square, 1.0, stroke, StrokeKind::Middle),
        "Restore" => {
            let step = (2.0 * scale).round() / scale;
            let front = Rect::from_min_max(square.min + vec2(0.0, step), square.max - vec2(step, 0.0));
            painter.rect_stroke(front, 1.0, stroke, StrokeKind::Middle);
            painter.line(vec![square.left_top() + vec2(step, 0.0), square.right_top(), square.right_bottom() - vec2(0.0, step)], stroke);
        }
        _ => {
            painter.line_segment([square.left_top(), square.right_bottom()], stroke);
            painter.line_segment([square.right_top(), square.left_bottom()], stroke);
        }
    }
}

/// The font has no stars.
fn draw_star(ui: &Ui, center: Pos2, color: Color32, filled: bool) {
    let corner = |i: usize| {
        let angle = std::f32::consts::PI * (i as f32 / 5.0 - 0.5);
        center + egui::Vec2::angled(angle) * if i.is_multiple_of(2) { 6.0 } else { 2.7 }
    };
    if filled {
        let mut inside = egui::Mesh::default();
        inside.colored_vertex(center, color);
        for i in 0..10 {
            inside.colored_vertex(corner(i), color);
            inside.add_triangle(0, i as u32 + 1, (i as u32 + 1) % 10 + 1);
        }
        ui.painter().add(inside);
    }
    ui.painter().add(egui::Shape::closed_line((0..10).map(corner).collect(), Stroke::new(1.0, color)));
}

/// A title, with a line under the letter that opens it.
fn label(title: &str, underline: bool) -> egui::text::LayoutJob {
    let format = egui::TextFormat { color: Color32::from_gray(225), font_id: egui::FontId::proportional(13.0), ..Default::default() };
    let first = egui::TextFormat { underline: egui::Stroke::new(if underline { 1.0 } else { 0.0 }, format.color), ..format.clone() };
    let mut job = egui::text::LayoutJob::default();
    job.append(&title[..1], 0.0, first);
    job.append(&title[1..], 0.0, format);
    job
}

/// In a small window a menu can be longer than the window.
fn scrolling(ui: &mut Ui, entries: impl FnOnce(&mut Ui)) {
    let room = (ui.ctx().content_rect().height() - TITLE_HEIGHT - 14.0).max(60.0);
    // Only the window sets a limit: a menu that doesn't fit below its title or the pointer moves up.
    egui::ScrollArea::vertical().max_height(room).min_scrolled_height(room).show(ui, |ui| {
        readable(ui);
        entries(ui);
    });
}

/// An entry that opens a menu beside its own, whose entries get to know how wide they can be.
///
/// Where there is no room beside it, egui's own submenus open below their entry, on top of the ones
/// that follow. This one gets narrower instead.
fn submenu(ui: &mut Ui, text: &str, entries: impl FnOnce(&mut Ui, f32)) {
    submenu_with(ui, text, PopupCloseBehavior::CloseOnClick, entries);
}

/// One that says itself which clicks close it.
fn submenu_with(ui: &mut Ui, text: &str, closing: PopupCloseBehavior, entries: impl FnOnce(&mut Ui, f32)) {
    let id = menu::SubMenu::id_from_widget_id(ui.next_auto_id());
    let (open, menu) = menu::MenuState::from_ui(ui, |state, stack| (state.open_item == Some(id), stack.unique_id));
    let inactive = ui.visuals().widgets.inactive;
    if open {
        ui.visuals_mut().widgets.inactive = ui.visuals().widgets.open;
    }
    let mut button = ui.add(Button::new(text).right_text(menu::SubMenuButton::arrow_atom(None)));
    ui.visuals_mut().widgets.inactive = inactive;

    let margin = Frame::menu(ui.style()).total_margin().sum();
    let window = ui.ctx().content_rect().shrink(1.0);
    let menu = ui.ctx().read_response(menu).map_or(button.rect, |menu| menu.rect);
    let widest = widest_beside(window, menu);
    // Its size is known once it has been laid out, which egui does before it shows it.
    if let Some(size) = ui.ctx().memory(|m| m.area_rect(id)).map(|area| area.size()) {
        let place = beside(window, menu, button.rect.top() - margin.y * 0.5, size);
        // Egui puts it to the right of this, with its frame around it.
        let anchor = pos2(place.x - margin.x * 0.5 - GAP, place.y + margin.y * 0.5);
        button.interact_rect = Rect::from_min_max(anchor - vec2(1.0, 0.0), anchor + vec2(0.0, 1.0));
    }
    menu::SubMenu::new().config(menu::MenuConfig::new().submenu_gap(GAP).close_behavior(closing)).show(ui, &button, |ui| {
        let widest = widest - margin.x;
        // Any wider than it already is, and its entries would fill that.
        if ui.available_width() > widest {
            ui.set_max_width(widest);
        }
        scrolling(ui, |ui| entries(ui, widest));
    });
}

fn widest_beside(window: Rect, menu: Rect) -> f32 {
    let (left, right) = (menu.left() - window.left(), window.right() - menu.right());
    (left.max(right) - GAP).max(NARROW)
}

/// Where a submenu of this size goes: right of its menu, else left of it, else over as little of it as possible.
fn beside(window: Rect, menu: Rect, top: f32, size: egui::Vec2) -> Pos2 {
    let (left, right) = (menu.left() - GAP - size.x, menu.right() + GAP);
    let x = if right + size.x <= window.right() {
        right
    } else if left >= window.left() {
        left
    } else if menu.left() - window.left() > window.right() - menu.right() {
        window.left()
    } else {
        window.right() - size.x
    };
    pos2(x.max(window.left()), top.min(window.bottom() - size.y).max(window.top()))
}

/// Plain text in egui's dark look is rather dim.
pub fn readable(ui: &mut Ui) {
    ui.visuals_mut().widgets.noninteractive.fg_stroke.color = Color32::from_gray(185);
}

pub fn news_text(news: News, bar: bool) -> String {
    let place = if bar { "Open the Help menu" } else { "Right-click" };
    match news {
        News::Installed(version) => format!("Stipple {version} is ready. {place} to restart."),
        News::Available(version) => format!("Stipple {version} is out. {place} to get it."),
    }
}

/// An entry that does something and closes the menu.
fn entry(ui: &mut Ui, text: impl Into<String>, keys: &str) -> egui::Response {
    let button = Button::new(text.into());
    ui.add(if keys.is_empty() { button } else { button.shortcut_text(keys) })
}

impl Menu<'_> {
    fn show(&mut self, ui: &mut Ui, entries: Entries) {
        let by_key = ui.input(|i| i.key_pressed(Key::Enter) || i.key_pressed(Key::Space));
        let before = by_key.then(|| (self.settings.clone(), *self.starts_with_system, self.actions.len()));
        scrolling(ui, |ui| entries(self, ui));
        // egui closes a menu after a click, but not after a key.
        if before.is_some_and(|before| before != (self.settings.clone(), *self.starts_with_system, self.actions.len())) {
            self.chosen = true;
            ui.close();
        }
    }

    pub fn right_click(&mut self, ui: &mut Ui) {
        self.show(ui, |menu, ui| menu.everything(ui));
    }

    /// The right-click menu. It has what people change most at hand, and fits in a small window.
    fn everything(&mut self, ui: &mut Ui) {
        ui.set_min_width(190.0);
        self.update_ready(ui);
        if self.available.is_some() {
            submenu(ui, "Listen to", |ui, widest| self.listen(ui, widest));
            ui.separator();
        }
        self.scenes(ui);
        ui.separator();
        self.favorites(ui);
        self.shuffle(ui);
        self.customize(ui);
        self.full_screen(ui);
        ui.separator();
        submenu(ui, "View", |ui, _| self.window_and_drawing(ui));
        self.at_login(ui);
        self.keep_awake(ui);
        self.updates(ui);
        ui.separator();
        self.help_and_about(ui);
        self.quit(ui);
    }

    fn file(&mut self, ui: &mut Ui) {
        ui.set_min_width(190.0);
        self.at_login(ui);
        self.keep_awake(ui);
        ui.separator();
        self.quit(ui);
    }

    fn listen(&mut self, ui: &mut Ui, widest: f32) {
        ui.set_min_width(230.0_f32.min(widest));
        match self.available {
            Some(available) => sources(ui, widest, &mut self.settings.source, available),
            None => _ = ui.weak("This is the demo, which plays a silent track."),
        }
    }

    fn scene(&mut self, ui: &mut Ui) {
        ui.set_min_width(190.0);
        self.scenes(ui);
        ui.separator();
        self.favorites(ui);
        self.shuffle(ui);
        ui.separator();
        for (text, keys, action) in [("Next", "Right", Action::Step(1)), ("Previous", "Left", Action::Step(-1)), ("Random", "Space", Action::Random)] {
            if entry(ui, text, keys).clicked() {
                self.actions.push(action);
            }
        }
    }

    fn view(&mut self, ui: &mut Ui) {
        self.customize(ui);
        self.full_screen(ui);
        ui.separator();
        self.window_and_drawing(ui);
    }

    fn window_and_drawing(&mut self, ui: &mut Ui) {
        ui.set_min_width(210.0_f32.min(ui.available_width()));
        self.window(ui);
        ui.separator();
        self.resting(ui);
        ui.separator();
        self.drawing(ui);
    }

    fn help(&mut self, ui: &mut Ui) {
        ui.set_min_width(190.0);
        self.update_ready(ui);
        if entry(ui, "Stipple Help", "F1").clicked() {
            self.actions.push(Action::Help(Topic::Start));
        }
        if entry(ui, "Keyboard and mouse", "").clicked() {
            self.actions.push(Action::Help(Topic::Keys));
        }
        if entry(ui, "If something goes wrong", "").clicked() {
            self.actions.push(Action::Help(Topic::Trouble));
        }
        ui.separator();
        if self.can_update {
            self.updates(ui);
            ui.separator();
        }
        if entry(ui, "About Stipple", "").clicked() {
            self.actions.push(Action::About);
        }
    }

    fn help_and_about(&mut self, ui: &mut Ui) {
        if entry(ui, "Help", "F1").clicked() {
            self.actions.push(Action::Help(Topic::Start));
        }
        if entry(ui, "About Stipple", "").clicked() {
            self.actions.push(Action::About);
        }
    }

    fn update_ready(&mut self, ui: &mut Ui) {
        match self.news {
            Some(News::Installed(version)) => {
                if ui.button(format!("Restart as Stipple {version}")).on_hover_text("The new version is in place and starts next time").clicked() {
                    self.actions.push(Action::Restart);
                }
            }
            Some(News::Available(version)) => {
                if ui.button(format!("Get Stipple {version}…")).on_hover_text("Opens the download page: Stipple can't replace itself here").clicked() {
                    update::open_page();
                }
            }
            None => return,
        }
        ui.separator();
    }

    fn scenes(&mut self, ui: &mut Ui) {
        for (group, scenes) in GROUPS {
            if let [only] = scenes {
                self.scene_and_star(ui, *only);
                continue;
            }
            submenu_with(ui, group, PopupCloseBehavior::CloseOnClickOutside, |ui, _| {
                for &scene in scenes {
                    self.scene_and_star(ui, scene);
                }
            });
        }
    }

    /// An entry for a scene, with a star that adds it to the favorites. Submenus stay open
    /// after a click on the star, so that several can be added in one go.
    fn scene_and_star(&mut self, ui: &mut Ui, scene: Scene) {
        // The spaces keep room for the star.
        let entry = ui.add(Button::selectable(scene == self.scene, scene.name()).right_text("       "));
        if entry.clicked() {
            self.actions.push(Action::Go(scene));
            ui.close();
        }
        let is_favorite = self.settings.favorites.contains(&scene);
        let place = Rect::from_min_max(pos2(entry.rect.right() - STAR, entry.rect.top()), entry.rect.max);
        // Not a stop for the arrow keys, which have S and the Favorites menu.
        let star = ui.interact(place, entry.id.with("star"), Sense::CLICK);
        star.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, true, is_favorite, format!("{} is a favorite", scene.name())));
        let color = match (is_favorite, star.hovered()) {
            (true, _) => Color32::from_rgb(255, 200, 60),
            (_, true) => Color32::WHITE,
            _ => Color32::from_gray(110),
        };
        draw_star(ui, pos2(place.right() - 8.0, place.center().y), color, is_favorite);
        if star.on_hover_text(if is_favorite { "Remove from favorites" } else { "Add to favorites" }).clicked() {
            self.settings.toggle_favorite(scene);
        }
    }

    fn favorites(&mut self, ui: &mut Ui) {
        submenu_with(ui, "Favorites", PopupCloseBehavior::CloseOnClickOutside, |ui, widest| {
            ui.set_min_width(190.0_f32.min(widest));
            let is_favorite = self.settings.favorites.contains(&self.scene);
            let text = if is_favorite { format!("Remove {}", self.scene.name()) } else { format!("Add {}", self.scene.name()) };
            if entry(ui, text, "S").clicked() {
                self.settings.toggle_favorite(self.scene);
                ui.close();
            }
            ui.separator();
            for scene in self.settings.favorites.clone() {
                self.scene_and_star(ui, scene);
            }
            if self.settings.favorites.is_empty() {
                ui.weak("Or click a scene's star.");
            }
        });
    }

    fn shuffle(&mut self, ui: &mut Ui) {
        submenu(ui, "Random play", |ui, _| {
            let now = self.settings.shuffles();
            for (from, label) in [(None, "Off"), (Some(Pool::All), "Random all"), (Some(Pool::Favorites), "Random favorites")] {
                let possible = from != Some(Pool::Favorites) || !self.settings.favorites.is_empty();
                let choice = ui.add_enabled(possible, egui::RadioButton::new(now == from, label));
                if choice.on_disabled_hover_text("Add a scene to your favorites first").clicked() {
                    self.settings.shuffle(from);
                    if from.is_some() {
                        self.actions.push(Action::Random);
                    }
                }
            }
            ui.separator();
            for (seconds, label) in SHUFFLE {
                if ui.selectable_label(self.settings.shuffle_every() == seconds, label).clicked() {
                    self.settings.shuffle_seconds = seconds;
                }
            }
        });
    }

    fn customize(&mut self, ui: &mut Ui) {
        if entry(ui, "Customize…", "C").on_hover_text("Speed, colors and more").clicked() {
            self.actions.push(Action::Customize);
        }
    }

    fn full_screen(&mut self, ui: &mut Ui) {
        let text = if self.settings.fullscreen { "Leave full screen" } else { "Full screen" };
        if entry(ui, text, "F11").on_hover_text("Or double-click the picture").clicked() {
            self.actions.push(Action::Fullscreen);
        }
    }

    fn window(&mut self, ui: &mut Ui) {
        ui.checkbox(&mut self.settings.always_on_top, "Always on top");
        ui.checkbox(&mut self.settings.title_bar, "Title bar");
        ui.checkbox(&mut self.settings.menu_bar, "Menu bar").on_hover_text("Without it, press Alt or right-click the picture");
    }

    fn resting(&mut self, ui: &mut Ui) {
        ui.checkbox(&mut self.settings.fade_when_quiet, "Fade to black when quiet");
        if cfg!(any(windows, target_os = "linux")) {
            ui.checkbox(&mut self.settings.pause_when_covered, "Pause when covered")
                .on_hover_text("Turn this off if you record or share this window while it is behind others");
        }
    }

    fn keep_awake(&mut self, ui: &mut Ui) {
        ui.checkbox(&mut self.settings.keep_awake, "Keep the display awake");
    }

    fn at_login(&mut self, ui: &mut Ui) {
        if cfg!(any(windows, target_os = "linux")) {
            let mut on = *self.starts_with_system;
            let label = if cfg!(windows) { "Start with Windows" } else { "Start when I log in" };
            if ui.checkbox(&mut on, label).changed() {
                match platform::set_starts_with_system(on) {
                    Ok(()) => *self.starts_with_system = on,
                    Err(e) => log::warn!("could not change starting at login: {e}"),
                }
            }
        }
    }

    fn updates(&mut self, ui: &mut Ui) {
        if !self.can_update {
            return;
        }
        submenu(ui, "Updates", |ui, _| {
            for (updates, label) in Updates::ALL {
                if ui.radio(self.settings.updates() == updates, label).clicked() {
                    self.settings.updates = Some(updates);
                }
            }
            ui.separator();
            let online = self.settings.updates() != Updates::Never;
            let look = ui.add_enabled(online, Button::new("Check for updates"));
            if look.on_disabled_hover_text("Choose something other than \"No internet\" first").clicked() {
                self.actions.push(Action::LookForUpdates);
            }
        });
    }

    fn drawing(&mut self, ui: &mut Ui) {
        submenu(ui, "Quality", |ui, _| {
            for (quality, label) in Quality::ALL {
                ui.selectable_value(&mut self.settings.quality, quality, label);
            }
        });
        submenu(ui, "Graphics card", |ui, _| {
            let mut card = self.settings.card;
            for (choice, label) in Card::ALL {
                ui.selectable_value(&mut card, choice, label).on_hover_text("For computers with two. Stipple starts again to change it.");
            }
            if card != self.settings.card {
                self.settings.card_on_trial = Some((card, false));
            }
        });
        ui.horizontal(|ui| {
            ui.label("Brightness");
            ui.add(egui::Slider::new(&mut self.settings.brightness, 0.1..=1.0).show_value(false));
        });
    }

    fn quit(&mut self, ui: &mut Ui) {
        if entry(ui, "Quit", if cfg!(windows) { "Alt+F4" } else { "" }).clicked() {
            self.actions.push(Action::Quit);
        }
    }
}

fn sources(ui: &mut Ui, widest: f32, source: &mut Source, available: &Available) {
    ui.set_max_width(widest.min(SOURCES));
    ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
    ui.selectable_value(source, Source::Everything, "Everything you hear");
    ui.selectable_value(source, Source::EverythingAndVoice, "Everything you hear & say").on_hover_text("Adds your default microphone");
    if !available.ready {
        ui.weak("Looking for apps and devices…");
        return;
    }
    let (is_app, is_output, is_input) =
        (matches!(source, Source::App { .. }), matches!(source, Source::Output(_)), matches!(source, Source::Input(_)));
    // Keep the current choice in view even when it is closed or unplugged.
    let mut group = |ui: &mut Ui, title: &str, mut listed: Vec<Source>, belongs: bool, gone: &str| {
        let absent = belongs && !listed.contains(source);
        if absent {
            listed.push(source.clone());
        }
        if listed.is_empty() {
            return;
        }
        ui.add_space(6.0);
        ui.weak(title);
        for (i, item) in listed.iter().enumerate() {
            let label = if absent && i + 1 == listed.len() { format!("{} ({gone})", item.name()) } else { item.name().to_string() };
            ui.selectable_value(source, item.clone(), label);
        }
    };
    let apps = available.apps.iter().map(|a| Source::App { exe: a.exe.clone(), name: a.name.clone() }).collect();
    group(ui, "Only this app", apps, is_app, "closed or silent");
    group(ui, "Output device", available.outputs.iter().cloned().map(Source::Output).collect(), is_output, "not connected");
    group(ui, "Microphone or other input", available.inputs.iter().cloned().map(Source::Input).collect(), is_input, "not connected");
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Places a submenu that would like to be this wide.
    fn place(window: f32, menu: (f32, f32), wish: f32) -> (Rect, Rect) {
        let window = Rect::from_min_size(Pos2::ZERO, vec2(window, 400.0));
        let menu = Rect::from_min_max(pos2(menu.0, 32.0), pos2(menu.1, 180.0));
        let size = vec2(wish.min(widest_beside(window, menu)), 140.0);
        let place = Rect::from_min_size(beside(window, menu, 110.0, size), size);
        assert!(window.contains_rect(place), "{place} is not in the window");
        (menu, place)
    }

    #[test]
    fn a_submenu_leaves_its_menu_uncovered() {
        for window in (460..1400).step_by(7) {
            let (menu, place) = place(window as f32, (283.0, 487.0_f32.min(window as f32)), 324.0);
            assert!(!menu.intersects(place), "covered in a window {window} wide");
        }
        // On the right if there is a choice.
        assert_eq!(place(1400.0, (500.0, 700.0), 324.0).1.left(), 702.0);
    }

    #[test]
    fn without_room_a_submenu_leaves_a_strip_of_its_menu() {
        for left in (0..=200).step_by(5) {
            let (menu, place) = place(400.0, (left as f32, left as f32 + 200.0), 324.0);
            assert!((menu.left() - place.left()).abs() >= 25.0 || !menu.intersects(place), "nothing left of a menu at {left}");
        }
    }

    #[test]
    fn alt_alone_goes_to_the_bar_and_back() {
        let mut bar = Bar::default();
        bar.alt(true);
        assert!(!bar.active);
        bar.alt(false);
        assert!(bar.active && bar.enter);
        bar.alt(true);
        bar.alt(false);
        assert!(!bar.active && !bar.enter);
    }

    #[test]
    fn alt_with_something_else_leaves_the_bar_alone() {
        let mut bar = Bar::default();
        bar.alt(true);
        bar.other_input();
        bar.alt(false);
        assert!(!bar.active);
        // Alt was let go in another window.
        bar.alt(true);
        bar.leave();
        bar.alt(false);
        assert!(!bar.active);
    }

    #[test]
    fn only_letters_of_titles_open_menus() {
        let mut bar = Bar::default();
        assert!(!bar.letter("f"));
        bar.alt(true);
        assert!(!bar.letter("c"));
        assert!(!bar.letter("F11"));
        assert!(bar.letter("f"));
        assert_eq!(bar.letter, Some('F'));
    }

    #[test]
    fn every_title_has_its_own_letter() {
        let letters: std::collections::HashSet<_> = TITLES.iter().map(|(title, _)| title.chars().next()).collect();
        assert_eq!(letters.len(), TITLES.len());
    }
}
