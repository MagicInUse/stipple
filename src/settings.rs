//! Choices remembered between runs, stored as JSON in the user's config folder.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::audio::Source;
use crate::scenes::Scene;
use crate::style::{self, Colors, Motion};

/// How long a scene stays until the user chooses.
const SHUFFLE_SECONDS: u32 = 60;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Quality {
    Saver,
    Balanced,
    Best,
}

impl Quality {
    pub const ALL: [(Quality, &str); 3] = [
        (Quality::Saver, "Power saver (30 fps)"),
        (Quality::Balanced, "Balanced (60 fps)"),
        (Quality::Best, "Best (display rate)"),
    ];

    pub fn fps_limit(self) -> Option<f32> {
        match self {
            Quality::Saver => Some(30.0),
            Quality::Balanced => Some(60.0),
            Quality::Best => None,
        }
    }

    /// Rows the moving picture is computed at.
    pub fn lines(self) -> u32 {
        match self {
            Quality::Saver => 540,
            Quality::Balanced => 1080,
            Quality::Best => 2160,
        }
    }
}

/// Which graphics card draws the picture, on computers that have two.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum Card {
    /// Stipple chooses. For now that is the frugal one, because it draws all day.
    #[default]
    Auto,
    Frugal,
    Fast,
}

impl Card {
    pub const ALL: [(Card, &str); 3] =
        [(Card::Auto, "Automatic"), (Card::Frugal, "Power saving"), (Card::Fast, "High performance")];

    /// What to try, in this order: whoever picks a card that can't draw still gets a picture.
    pub fn order(self) -> &'static [Card] {
        match self {
            Card::Auto => &[Card::Auto],
            Card::Frugal => &[Card::Frugal, Card::Fast],
            Card::Fast => &[Card::Fast, Card::Frugal],
        }
    }
}

/// How new versions get here.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Updates {
    /// Looks by itself, and starts the new version at a quiet moment.
    Full,
    /// Looks by itself, and leaves starting the new version to the user.
    Semi,
    /// Only looks when asked to.
    Manual,
    /// Never goes online.
    Never,
}

impl Updates {
    pub const ALL: [(Updates, &str); 4] = [
        (Updates::Full, "Full auto: installs and restarts at a quiet moment"),
        (Updates::Semi, "Semi auto: installs, and you choose when to restart"),
        (Updates::Manual, "Manual: only when you check in the menu"),
        (Updates::Never, "No internet: never goes online"),
    ];

    pub fn by_itself(self) -> bool {
        matches!(self, Updates::Full | Updates::Semi)
    }
}

/// What random scenes are picked from.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum Pool {
    #[default]
    All,
    Favorites,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub source: Source,
    #[serde(deserialize_with = "known_scene")]
    pub scene: Scene,
    /// In the order they were added.
    #[serde(deserialize_with = "known_scenes")]
    pub favorites: Vec<Scene>,
    /// Seconds between automatic scene changes; 0 stays on one scene.
    pub shuffle_seconds: u32,
    /// What that was before it was turned off.
    pub shuffle_before: u32,
    #[serde(deserialize_with = "lenient")]
    pub shuffle_from: Pool,
    pub quality: Quality,
    pub card: Card,
    /// A card that was picked in the menu and has not drawn a picture yet, and whether a start
    /// with it has begun. One that is still here at the start after that brought Stipple down, so
    /// the card that worked stays.
    pub card_on_trial: Option<(Card, bool)>,
    pub brightness: f32,
    pub motion: Motion,
    pub colors: Colors,
    pub fade_when_quiet: bool,
    /// Stop drawing while other windows hide all of the picture.
    pub pause_when_covered: bool,
    pub keep_awake: bool,
    pub always_on_top: bool,
    pub title_bar: bool,
    pub menu_bar: bool,
    pub fullscreen: bool,
    /// None until the user has chosen, which counts as never.
    pub updates: Option<Updates>,
    /// Has seen the warning about scenes that flash.
    pub knows_flashing: bool,
    pub position: Option<[i32; 2]>,
    pub size: [u32; 2],
    pub maximized: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            source: Source::Everything,
            scene: Scene::Equalizer,
            favorites: Vec::new(),
            shuffle_seconds: 0,
            shuffle_before: SHUFFLE_SECONDS,
            shuffle_from: Pool::All,
            quality: Quality::Balanced,
            card: Card::Auto,
            card_on_trial: None,
            brightness: 1.0,
            motion: Motion::default(),
            colors: Colors::default(),
            fade_when_quiet: true,
            pause_when_covered: true,
            keep_awake: false,
            always_on_top: false,
            title_bar: true,
            menu_bar: true,
            fullscreen: false,
            updates: None,
            knows_flashing: false,
            position: None,
            size: [960, 540],
            maximized: false,
        }
    }
}

/// A scene this version does not have, for example after a rename, must not cost the other settings.
fn known_scene<'de, D: serde::Deserializer<'de>>(from: D) -> Result<Scene, D::Error> {
    let value = serde_json::Value::deserialize(from)?;
    Ok(serde_json::from_value(value).unwrap_or(Settings::default().scene))
}

fn known_scenes<'de, D: serde::Deserializer<'de>>(from: D) -> Result<Vec<Scene>, D::Error> {
    let values: Vec<serde_json::Value> = lenient(from)?;
    let mut scenes = Vec::new();
    for scene in values.into_iter().filter_map(|v| serde_json::from_value(v).ok()) {
        if !scenes.contains(&scene) {
            scenes.push(scene);
        }
    }
    Ok(scenes)
}

/// The same for any choice that a later version may know more of.
pub fn lenient<'de, D: serde::Deserializer<'de>, T: serde::de::DeserializeOwned + Default>(from: D) -> Result<T, D::Error> {
    let value = serde_json::Value::deserialize(from)?;
    Ok(serde_json::from_value(value).unwrap_or_default())
}

/// The folder programs keep their settings in.
pub fn config_home() -> Option<PathBuf> {
    if cfg!(windows) {
        return std::env::var_os("APPDATA").map(PathBuf::from);
    }
    let set = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).filter(|p| p.is_absolute());
    set.or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
}

pub fn folder() -> Option<PathBuf> {
    Some(config_home()?.join(if cfg!(target_os = "linux") { "stipple" } else { "Stipple" }))
}

/// That folder the way people type it.
pub fn folder_hint() -> Option<String> {
    if cfg!(windows) {
        return Some(r"%APPDATA%\Stipple".into());
    }
    Some(from_home(&folder()?, std::env::var_os("HOME").map(PathBuf::from).as_deref()))
}

fn from_home(folder: &Path, home: Option<&Path>) -> String {
    match home.and_then(|h| folder.strip_prefix(h).ok()) {
        Some(inside) => format!("~/{}", inside.display()),
        None => folder.display().to_string(),
    }
}

impl Settings {
    /// Adds a scene to the favorites, or takes it out.
    pub fn toggle_favorite(&mut self, scene: Scene) {
        if self.favorites.contains(&scene) {
            self.favorites.retain(|&s| s != scene);
        } else {
            self.favorites.push(scene);
        }
        self.tidy_shuffle();
    }

    /// How long a scene stays when they change by themselves, also while they don't.
    pub fn shuffle_every(&self) -> u32 {
        if self.shuffle_seconds > 0 { self.shuffle_seconds } else { self.shuffle_before }
    }

    /// Changes scenes by itself from now on, or stops doing so.
    pub fn shuffle(&mut self, from: Option<Pool>) {
        let every = self.shuffle_every();
        self.shuffle_before = every;
        self.shuffle_seconds = if from.is_some() { every } else { 0 };
        self.shuffle_from = from.unwrap_or(self.shuffle_from);
    }

    /// What it is picking scenes from by itself, if it does.
    pub fn shuffles(&self) -> Option<Pool> {
        (self.shuffle_seconds > 0).then_some(self.shuffle_from)
    }

    /// Without favorites there is nothing to pick from them.
    fn tidy_shuffle(&mut self) {
        if self.favorites.is_empty() {
            self.shuffle_from = Pool::All;
        }
        if self.shuffle_before == 0 {
            self.shuffle_before = SHUFFLE_SECONDS;
        }
    }

    pub fn updates(&self) -> Updates {
        self.updates.unwrap_or(Updates::Never)
    }

    pub fn load() -> Self {
        let Some(path) = folder().map(|f| f.join("settings.json")) else { return Self::default() };
        let Ok(text) = std::fs::read_to_string(&path) else { return Self::default() };
        Self::read(&text)
    }

    pub fn read(text: &str) -> Self {
        let mut settings: Settings = serde_json::from_str(text).unwrap_or_else(|e| {
            log::warn!("ignoring settings.json: {e}");
            Self::default()
        });
        settings.tidy_shuffle();
        style::tidy(&mut settings.motion, &mut settings.colors);
        settings.size = settings.size.map(|s| s.clamp(160, 16_384));
        settings.brightness = settings.brightness.clamp(0.1, 1.0);
        settings
    }

    pub fn save(&self) {
        let Some(folder) = folder() else { return };
        let result = std::fs::create_dir_all(&folder)
            .and_then(|()| std::fs::write(folder.join("settings.json"), serde_json::to_string_pretty(self).unwrap()));
        if let Err(e) = result {
            log::warn!("could not save settings: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(unix)]
    fn the_folder_is_shown_from_home() {
        let shown = |folder: &str, home: Option<&str>| from_home(Path::new(folder), home.map(Path::new));
        assert_eq!(shown("/home/ada/.config/stipple", Some("/home/ada")), "~/.config/stipple");
        assert_eq!(shown("/srv/config/stipple", Some("/home/ada")), "/srv/config/stipple");
        assert_eq!(shown("/home/adam/stipple", Some("/home/ada")), "/home/adam/stipple");
        assert_eq!(shown("/srv/config/stipple", None), "/srv/config/stipple");
    }

    #[test]
    fn missing_fields_use_defaults() {
        let s: Settings = serde_json::from_str(r#"{"scene":"Loops"}"#).unwrap();
        assert_eq!(s, Settings { scene: Scene::Loops, ..Settings::default() });
    }

    #[test]
    fn an_unknown_scene_keeps_the_other_settings() {
        let s: Settings = serde_json::from_str(r#"{"scene":"Gone","brightness":0.5}"#).unwrap();
        assert_eq!(s, Settings { brightness: 0.5, ..Settings::default() });
    }

    #[test]
    fn unknown_favorites_keep_the_others() {
        let s = Settings::read(r#"{"favorites":["Loops","Gone",3,"Tunnel","Loops"],"shuffle_from":"Favorites","brightness":0.5}"#);
        assert_eq!((s.favorites, s.shuffle_from, s.brightness), (vec![Scene::Loops, Scene::Tunnel], Pool::Favorites, 0.5));
        let s = Settings::read(r#"{"favorites":["Gone"],"shuffle_from":"Favorites","shuffle_before":0,"brightness":0.5}"#);
        assert_eq!(s, Settings { brightness: 0.5, ..Settings::default() });
        let s = Settings::read(r#"{"favorites":"Loops","shuffle_from":"Neither","brightness":0.5}"#);
        assert_eq!(s, Settings { brightness: 0.5, ..Settings::default() });
    }

    #[test]
    fn shuffling_goes_on_after_an_update() {
        let s = Settings::read(r#"{"shuffle_seconds":180}"#);
        assert_eq!((s.shuffles(), s.shuffle_every()), (Some(Pool::All), 180));
        assert_eq!(Settings::read(r#"{"shuffle_seconds":0}"#).shuffles(), None);
    }

    #[test]
    fn shuffling_remembers_how_often() {
        let mut s = Settings { shuffle_seconds: 600, ..Settings::default() };
        s.shuffle(None);
        assert_eq!((s.shuffles(), s.shuffle_every()), (None, 600));
        s.shuffle(Some(Pool::All));
        assert_eq!((s.shuffles(), s.shuffle_seconds), (Some(Pool::All), 600));
    }

    #[test]
    fn without_favorites_it_picks_from_all() {
        let mut s = Settings::default();
        s.toggle_favorite(Scene::Loops);
        s.toggle_favorite(Scene::Tunnel);
        s.shuffle(Some(Pool::Favorites));
        s.toggle_favorite(Scene::Loops);
        assert_eq!((&s.favorites[..], s.shuffles()), (&[Scene::Tunnel][..], Some(Pool::Favorites)));
        s.toggle_favorite(Scene::Tunnel);
        assert_eq!((s.favorites.len(), s.shuffles()), (0, Some(Pool::All)));
    }

    #[test]
    fn strange_colors_keep_the_other_settings() {
        let s = Settings::read(
            r#"{"motion":{"speed":99,"force":0},
                "colors":{"paint":"Plaid","harmony":7,"pick":{"Borrowed":1},"turn":9,"own":[{"name":"Mine"}]},"brightness":0.5}"#,
        );
        assert_eq!((s.motion.speed, s.motion.distance, s.motion.force), (4.0, 1.0, 0.25));
        assert_eq!((s.colors.paint, s.colors.harmony, s.colors.turn), (Default::default(), Default::default(), 0.5));
        assert_eq!((s.colors.own[0].name.as_str(), s.colors.pick, s.brightness), ("Mine", Default::default(), 0.5));
    }

    #[test]
    fn the_source_survives_saving() {
        for source in [
            Source::Everything,
            Source::EverythingAndVoice,
            Source::Input(crate::audio::Device { id: "wasapi:{0.0.1}".into(), name: "Microphone".into() }),
            Source::App { exe: "Spotify.exe".into(), name: "Spotify".into() },
        ] {
            let s = Settings { source, ..Settings::default() };
            assert_eq!(serde_json::from_str::<Settings>(&serde_json::to_string(&s).unwrap()).unwrap(), s);
        }
    }
}
