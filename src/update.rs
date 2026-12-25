//! Updates: looks at the newest release, once a day or when asked to, and puts it in place of this
//! program while that keeps running. The new version takes over the next time Stipple starts.
//!
//! A release says what is in it in update.json. That file is signed with a key that only the release
//! workflow on GitHub can use, and only the public half is in here, so whoever can change nothing but
//! the files of a release can't put another program on people's computers. packaging/sign-update.sh
//! makes both files.
//!
//! The log may end up in a public report, so nothing in here logs a path.

use std::collections::HashMap;
use std::fmt;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::Thread;
use std::time::{Duration, Instant};

use serde::Deserialize;

use crate::settings::Updates;

pub const CURRENT: Version = Version::parse_or_zero(env!("CARGO_PKG_VERSION"));

const RELEASES: &str = "https://github.com/MagicInUse/stipple/releases";
/// The public half of the key that updates are signed with, in hexadecimal.
///
/// The file can hold more than one, each on a line of its own, and an update signed with any of
/// them counts. That is how the key gets replaced: a release adds the new one as a second line,
/// later releases are signed with it, and once everyone has had time to update the old line goes.
const KEY: &str = include_str!("../packaging/update-key.pub");
/// Builds for trying out updates look elsewhere. These are read while compiling, not while running.
const TEST_RELEASES: Option<&str> = option_env!("STIPPLE_TEST_RELEASES");
const TEST_KEY: Option<&str> = option_env!("STIPPLE_TEST_KEY");

/// The download for this system, and the program inside it.
const DOWNLOAD: Option<(&str, &str)> = if cfg!(all(windows, target_arch = "x86_64")) {
    Some(("Stipple-windows.zip", "Stipple/Stipple.exe"))
} else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
    Some(("Stipple-linux-x86_64.tar.gz", "stipple/stipple"))
} else {
    None
};
const LICENSES: &str = "THIRD-PARTY-LICENSES.txt";

/// Leaves starting up, and logging in, alone.
const FIRST_CHECK: Duration = Duration::from_secs(15);
const CHECK_EVERY: Duration = Duration::from_secs(24 * 60 * 60);
const RETRY_AFTER: Duration = Duration::from_secs(60 * 60);
const TRIAL: Duration = Duration::from_secs(30);

const MANIFEST_LIMIT: u64 = 16 << 10;
const DOWNLOAD_LIMIT: u64 = 100 << 20;
const UNPACKED_LIMIT: u64 = 300 << 20;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct Version([u32; 3]);

impl Version {
    /// Reads "1.2.3"; anything else is None.
    const fn parse(text: &str) -> Option<Self> {
        let bytes = text.as_bytes();
        let (mut parts, mut part, mut digits, mut i) = ([0u32; 3], 0, 0, 0);
        while i < bytes.len() {
            match bytes[i] {
                b'.' if digits > 0 && part < 2 => {
                    part += 1;
                    digits = 0;
                }
                digit @ b'0'..=b'9' if digits < 6 => {
                    parts[part] = parts[part] * 10 + (digit - b'0') as u32;
                    digits += 1;
                }
                _ => return None,
            }
            i += 1;
        }
        if part == 2 && digits > 0 { Some(Self(parts)) } else { None }
    }

    const fn parse_or_zero(text: &str) -> Self {
        match Self::parse(text) {
            Some(version) => version,
            None => Self([0; 3]),
        }
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let [major, minor, patch] = self.0;
        write!(f, "{major}.{minor}.{patch}")
    }
}

/// Where this program is. Asked for at the start, because Linux loses track of a replaced program.
pub fn program() -> Option<&'static Path> {
    static PROGRAM: OnceLock<Option<PathBuf>> = OnceLock::new();
    PROGRAM.get_or_init(|| std::env::current_exe().ok()).as_deref()
}

/// Starts the program again, which is the new version by now.
pub fn restart(args: &[String]) -> io::Result<()> {
    Command::new(program().ok_or(io::ErrorKind::NotFound)?).args(args).spawn().map(|_| ())
}

/// Shows the download page in the browser.
pub fn open_page() {
    crate::platform::open(format!("{RELEASES}/latest").as_ref());
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum News {
    /// In place, and starts next time.
    Installed(Version),
    /// It exists, but this program can't be replaced.
    Available(Version),
}

/// What came of looking when the user asked for it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Answer {
    /// There is news.
    Found,
    Newest,
    Failed,
}

pub struct Updater {
    shared: Arc<Shared>,
    thread: Thread,
}

#[derive(Default)]
struct Shared {
    /// Look once a day.
    by_itself: AtomicBool,
    /// Look now.
    asked: AtomicBool,
    answer: Mutex<Option<Answer>>,
    news: Mutex<Option<News>>,
    /// Held while files change places.
    swapping: Mutex<()>,
}

impl Updater {
    /// None if this build can't update itself.
    pub fn start(updates: Updates) -> Option<Self> {
        let (download, inside) = DOWNLOAD?;
        let keys = public_keys(TEST_KEY.unwrap_or(KEY))?;
        if cfg!(debug_assertions) && TEST_RELEASES.is_none() {
            return None;
        }
        let shared = Arc::new(Shared { by_itself: updates.by_itself().into(), ..Default::default() });
        let mut worker = Worker {
            shared: shared.clone(),
            keys,
            releases: TEST_RELEASES.unwrap_or(RELEASES),
            download,
            inside,
            seen: CURRENT,
        };
        let thread = std::thread::Builder::new()
            .name("updates".into())
            .spawn(move || worker.run())
            .inspect_err(|e| log::warn!("no automatic updates: {e}"))
            .ok()?;
        Some(Self { shared, thread: thread.thread().clone() })
    }

    pub fn turn(&self, updates: Updates) {
        self.shared.by_itself.store(updates.by_itself(), Ordering::Relaxed);
        if updates == Updates::Never {
            self.shared.asked.store(false, Ordering::Relaxed);
        }
        self.thread.unpark();
    }

    /// Looks for a new version now. The answer follows.
    pub fn look(&self) {
        self.shared.asked.store(true, Ordering::Relaxed);
        self.thread.unpark();
    }

    /// The answer to `look`, once.
    pub fn answer(&self) -> Option<Answer> {
        self.shared.answer.lock().unwrap().take()
    }

    pub fn news(&self) -> Option<News> {
        *self.shared.news.lock().unwrap()
    }

    /// Waits until the program is whole, so that closing Stipple can't leave it half replaced.
    pub fn settle(&self) {
        // Never given back: nothing may start changing places after this.
        std::mem::forget(self.shared.swapping.lock());
    }
}

/// What a release says about itself.
#[derive(Deserialize)]
struct Manifest {
    version: String,
    /// SHA-256 of each download, by file name.
    files: HashMap<String, String>,
}

struct Worker {
    shared: Arc<Shared>,
    keys: Vec<[u8; 32]>,
    releases: &'static str,
    download: &'static str,
    inside: &'static str,
    /// The newest version that is dealt with.
    seen: Version,
}

impl Worker {
    fn run(&mut self) {
        let start = Instant::now() + FIRST_CHECK;
        let mut next = start;
        let mut tidied = false;
        loop {
            let now = Instant::now();
            if !tidied && now >= start {
                // By now the version before this one, which may have started this one, has closed.
                tidied = true;
                tidy();
            }
            let by_itself = self.shared.by_itself.load(Ordering::Relaxed);
            let asked = self.shared.asked.load(Ordering::Relaxed);
            if !asked && !(by_itself && now >= next) {
                match (tidied, by_itself) {
                    (false, _) => std::thread::park_timeout(start - now),
                    (true, true) => std::thread::park_timeout(next - now),
                    (true, false) => std::thread::park(),
                }
                continue;
            }
            let result = self.check();
            next = Instant::now() + if result.is_ok() { CHECK_EVERY } else { RETRY_AFTER };
            if let Err(e) = &result {
                log::warn!("could not update: {e}");
            }
            // Whoever chose to stay offline meanwhile doesn't wait for an answer anymore.
            if asked && self.shared.asked.swap(false, Ordering::Relaxed) {
                let found = self.shared.news.lock().unwrap().is_some();
                *self.shared.answer.lock().unwrap() = Some(match result {
                    Err(_) => Answer::Failed,
                    Ok(()) if found => Answer::Found,
                    Ok(()) => Answer::Newest,
                });
            }
        }
    }

    fn may_go_online(&self) -> bool {
        self.shared.by_itself.load(Ordering::Relaxed) || self.shared.asked.load(Ordering::Relaxed)
    }

    fn check(&mut self) -> Result<(), String> {
        let agent = agent(self.releases.starts_with("https:"));
        let latest = format!("{}/latest/download/update.json", self.releases);
        let Some(text) = self.get(&agent, &latest, MANIFEST_LIMIT)? else {
            log::info!("the newest release has no automatic update");
            return Ok(());
        };
        let signature = self.get(&agent, &format!("{latest}.sig"), MANIFEST_LIMIT)?.ok_or("the update is not signed")?;
        let (version, hash) = read_manifest(&self.keys, &text, &signature, self.download)?;
        if version <= self.seen {
            return Ok(());
        }
        log::info!("Stipple {version} is out");

        // Two Stipples from the same folder should not do this at the same time.
        let lock = crate::settings::folder().and_then(|f| std::fs::File::create(f.join("update.lock")).ok());
        if lock.as_ref().is_some_and(|l| matches!(l.try_lock(), Err(std::fs::TryLockError::WouldBlock))) {
            return Err("another Stipple is updating".into());
        }
        let news = match New::create() {
            Ok(new) => {
                let from = format!("{}/download/v{version}/{}", self.releases, self.download);
                let archive = self.get(&agent, &from, DOWNLOAD_LIMIT)?.ok_or("the download is missing")?;
                if ring::digest::digest(&ring::digest::SHA256, &archive).as_ref() != hash {
                    return Err("the download is damaged".into());
                }
                let program = unpack(&archive, self.inside)?.ok_or("the download has no program in it")?;
                match self.install(new, &program, version) {
                    Ok(()) => {
                        refresh_licenses(&archive, self.inside);
                        News::Installed(version)
                    }
                    Err(e) => {
                        log::warn!("Stipple {version} could not be put in place: {e}");
                        News::Available(version)
                    }
                }
            }
            Err(e) => {
                log::info!("Stipple can't replace itself here: {e}");
                News::Available(version)
            }
        };
        if let News::Installed(version) = news {
            log::info!("Stipple {version} is in place and starts next time");
        }
        self.seen = version;
        *self.shared.news.lock().unwrap() = Some(news);
        Ok(())
    }

    /// Downloads a file. None if there is no such file.
    fn get(&self, agent: &ureq::Agent, url: &str, limit: u64) -> Result<Option<Vec<u8>>, String> {
        let explain = |e: &dyn fmt::Display| format!("{url}: {e}");
        let mut response = match agent.get(url).call() {
            Err(ureq::Error::StatusCode(404)) => return Ok(None),
            other => other.map_err(|e| explain(&e))?,
        };
        let mut body = response.body_mut().with_config().limit(limit).reader();
        let (mut all, mut chunk) = (Vec::new(), vec![0; 64 << 10]);
        loop {
            if !self.may_go_online() {
                return Err("updates were turned off".into());
            }
            match body.read(&mut chunk).map_err(|e| explain(&e))? {
                0 => return Ok(Some(all)),
                n => all.extend_from_slice(&chunk[..n]),
            }
        }
    }

    fn install(&self, mut new: New, program: &[u8], version: Version) -> Result<(), String> {
        new.fill(program).map_err(|e| e.to_string())?;
        // It may need a newer system than this one, or be blocked by it. Better to find out now.
        try_out(&new.path, version)?;
        let _swapping = self.shared.swapping.lock().unwrap();
        new.take_over().map_err(|e| e.to_string())
    }
}

// rustls would rather have secrets that quantum computers can't read later. There are none here:
// the downloads are public, and the signature is what keeps them honest.
#[allow(deprecated)]
fn agent(https_only: bool) -> ureq::Agent {
    let tls = ureq::tls::TlsConfig::builder()
        .unversioned_rustls_crypto_provider(Arc::new(rustls::crypto::ring::default_provider()))
        // What the system trusts, which includes the certificates of virus scanners and companies.
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .build();
    ureq::Agent::config_builder()
        .https_only(https_only)
        .user_agent(format!("Stipple/{CURRENT}"))
        .tls_config(tls)
        .timeout_connect(Some(Duration::from_secs(30)))
        .timeout_recv_response(Some(Duration::from_secs(30)))
        .timeout_recv_body(Some(Duration::from_secs(20 * 60)))
        .build()
        .into()
}

/// One key on each line. None if there is none, or if a line is something else.
fn public_keys(text: &str) -> Option<Vec<[u8; 32]>> {
    let keys: Vec<_> = text.lines().map(str::trim).filter(|line| !line.is_empty()).map(unhex).collect::<Option<_>>()?;
    (!keys.is_empty()).then_some(keys)
}

fn unhex(text: &str) -> Option<[u8; 32]> {
    let mut bytes = [0; 32];
    if text.len() != 64 || !text.is_ascii() {
        return None;
    }
    for (byte, pair) in bytes.iter_mut().zip(text.as_bytes().chunks(2)) {
        let digit = |c: u8| (c as char).to_digit(16);
        *byte = (digit(pair[0])? * 16 + digit(pair[1])?) as u8;
    }
    Some(bytes)
}

/// The version of a release and the hash of our download, if the owner of one of the keys really
/// said so.
fn read_manifest(keys: &[[u8; 32]], text: &[u8], signature: &[u8], download: &str) -> Result<(Version, [u8; 32]), String> {
    let signed_with = |key| ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, key).verify(text, signature).is_ok();
    if !keys.iter().any(signed_with) {
        return Err("the update has a wrong signature".into());
    }
    let manifest: Manifest = serde_json::from_slice(text).map_err(|e| e.to_string())?;
    let version = Version::parse(&manifest.version).ok_or("the update has no proper version")?;
    let hash = manifest.files.get(download).ok_or("the update is not for this system")?;
    Ok((version, unhex(hash).ok_or("the update has no proper hash")?))
}

#[cfg(windows)]
fn unpack(archive: &[u8], name: &str) -> Result<Option<Vec<u8>>, String> {
    let mut archive = zip::ZipArchive::new(io::Cursor::new(archive)).map_err(|e| e.to_string())?;
    let file = match archive.by_name(name) {
        Err(zip::result::ZipError::FileNotFound) => return Ok(None),
        other => other.map_err(|e| e.to_string())?,
    };
    read_limited(file).map(Some)
}

#[cfg(not(windows))]
fn unpack(archive: &[u8], name: &str) -> Result<Option<Vec<u8>>, String> {
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(archive));
    for file in archive.entries().map_err(|e| e.to_string())? {
        let file = file.map_err(|e| e.to_string())?;
        if file.path().is_ok_and(|p| p == Path::new(name)) {
            return read_limited(file).map(Some);
        }
    }
    Ok(None)
}

fn read_limited(from: impl Read) -> Result<Vec<u8>, String> {
    let mut all = Vec::new();
    from.take(UNPACKED_LIMIT).read_to_end(&mut all).map_err(|e| e.to_string())?;
    Ok(all)
}

/// Runs the new version just far enough to say who it is.
fn try_out(program: &Path, version: Version) -> Result<(), String> {
    let mut child = Command::new(program)
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("it doesn't start: {e}"))?;
    let end = Instant::now() + TRIAL;
    let status = loop {
        match child.try_wait().map_err(|e| e.to_string())? {
            Some(status) => break status,
            None if Instant::now() > end => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("it doesn't respond".into());
            }
            None => std::thread::sleep(Duration::from_millis(50)),
        }
    };
    let mut said = String::new();
    if let Some(mut out) = child.stdout.take() {
        let _ = out.read_to_string(&mut said);
    }
    if !status.success() || said.trim() != version.to_string() {
        return Err(format!("it doesn't work here ({status}, {:?})", said.trim()));
    }
    Ok(())
}

/// The path of a file next to the program, such as Stipple.new.exe next to Stipple.exe.
fn beside(program: &Path, mark: &str) -> PathBuf {
    let mut name = program.file_stem().unwrap_or_default().to_os_string();
    name.push(".");
    name.push(mark);
    if let Some(extension) = program.extension() {
        name.push(".");
        name.push(extension);
    }
    program.with_file_name(name)
}

const NEW: &str = "new";
/// Windows can't delete a running program, only rename it, so the old ones stay for a while.
const OLD: [&str; 4] = ["old1", "old2", "old3", "old4"];

/// Removes what earlier updates left behind.
fn tidy() {
    let Some(program) = program() else { return };
    for mark in OLD.iter().chain([&NEW]) {
        // One that is still running stays until next time.
        let _ = std::fs::remove_file(beside(program, mark));
    }
}

/// The new program, next to the current one until it takes over.
struct New {
    file: Option<std::fs::File>,
    path: PathBuf,
    program: PathBuf,
}

impl New {
    /// Fails if the program is somewhere its user can't change it.
    fn create() -> Result<Self, String> {
        if std::env::var_os("APPIMAGE").is_some() {
            return Err("it is an AppImage".into());
        }
        Self::next_to(program().ok_or("it can't be found")?).map_err(|e| e.to_string())
    }

    fn next_to(program: &Path) -> io::Result<Self> {
        let path = beside(program, NEW);
        let permissions = std::fs::metadata(program)?.permissions();
        let file = std::fs::File::create(&path)?;
        let new = Self { file: Some(file), path, program: program.to_path_buf() };
        std::fs::set_permissions(&new.path, permissions)?;
        Ok(new)
    }

    fn fill(&mut self, with: &[u8]) -> io::Result<()> {
        // Taking the file closes it afterwards, without which it can't be run.
        let mut file = self.file.take().ok_or(io::ErrorKind::NotFound)?;
        file.write_all(with)?;
        file.sync_all()
    }

    fn take_over(self) -> io::Result<()> {
        if !cfg!(windows) {
            return std::fs::rename(&self.path, &self.program);
        }
        let old = OLD
            .iter()
            .map(|mark| beside(&self.program, mark))
            .find(|old| std::fs::remove_file(old).map_or_else(|e| e.kind() == io::ErrorKind::NotFound, |()| true))
            .ok_or_else(|| io::Error::other("the versions before it are all still running"))?;
        std::fs::rename(&self.program, &old)?;
        std::fs::rename(&self.path, &self.program).inspect_err(|_| {
            if let Err(e) = std::fs::rename(&old, &self.program) {
                log::error!("could not put the old version back: {e}");
            }
        })
    }
}

impl Drop for New {
    fn drop(&mut self) {
        // Windows doesn't delete open files. After taking over there is nothing left to delete.
        self.file = None;
        let _ = std::fs::remove_file(&self.path);
    }
}

/// The list of licenses belongs to the program, so it changes along if it is still next to it.
fn refresh_licenses(archive: &[u8], inside: &str) {
    let Some(file) = program().map(|p| p.with_file_name(LICENSES)) else { return };
    if !std::fs::read(&file).is_ok_and(|old| old.starts_with(b"Stipple ")) {
        return;
    }
    let name = inside.rsplit_once('/').map_or(LICENSES.to_string(), |(folder, _)| format!("{folder}/{LICENSES}"));
    let result = unpack(archive, &name).and_then(|new| match new {
        Some(new) => std::fs::write(&file, new).map_err(|e| e.to_string()),
        None => Ok(()),
    });
    if let Err(e) = result {
        log::warn!("could not update {LICENSES}: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::signature::{Ed25519KeyPair, KeyPair};

    fn key() -> (Ed25519KeyPair, [u8; 32]) {
        let pair = Ed25519KeyPair::from_seed_unchecked(&[7; 32]).unwrap();
        let public = pair.public_key().as_ref().try_into().unwrap();
        (pair, public)
    }

    fn manifest(version: &str) -> Vec<u8> {
        format!(r#"{{"version":"{version}","files":{{"a.zip":"{}"}}}}"#, "0f".repeat(32)).into_bytes()
    }

    #[test]
    fn versions_are_in_order() {
        let v = |s| Version::parse(s).unwrap();
        assert!(v("0.10.0") > v("0.9.9"));
        assert!(v("1.0.0") > v("0.99.99"));
        assert_eq!(v("1.2.3").to_string(), "1.2.3");
        for bad in ["", "1", "1.2", "1.2.3.4", "1..2", ".1.2", "1.2.", "v1.2.3", "1.2.3-beta", "1.2.99999999999"] {
            assert_eq!(Version::parse(bad), None, "{bad}");
        }
        assert_eq!(CURRENT.to_string(), env!("CARGO_PKG_VERSION"));
    }

    #[test]
    fn a_signed_manifest_is_read() {
        let (pair, public) = key();
        let text = manifest("1.2.3");
        let signature = pair.sign(&text);
        let read = read_manifest(&[public], &text, signature.as_ref(), "a.zip").unwrap();
        assert_eq!(read, (Version([1, 2, 3]), [0x0f; 32]));
        assert!(read_manifest(&[public], &text, signature.as_ref(), "b.zip").is_err());
    }

    #[test]
    fn a_new_key_can_take_over_from_the_old_one() {
        let (old, new) = (key(), Ed25519KeyPair::from_seed_unchecked(&[9; 32]).unwrap());
        let hex = |key: &[u8]| key.iter().map(|byte| format!("{byte:02x}")).collect::<String>();
        let both = public_keys(&format!("{}\n{}\n", hex(&old.1), hex(new.public_key().as_ref()))).unwrap();
        let text = manifest("1.2.3");
        for signature in [old.0.sign(&text), new.sign(&text)] {
            assert!(read_manifest(&both, &text, signature.as_ref(), "a.zip").is_ok());
        }
        assert!(read_manifest(&both[..1], &text, new.sign(&text).as_ref(), "a.zip").is_err());
        assert!(read_manifest(&[], &text, old.0.sign(&text).as_ref(), "a.zip").is_err());
        // A file with a broken line in it holds no keys at all, rather than fewer.
        assert_eq!(public_keys(&format!("{}\nnot a key\n", hex(&old.1))), None);
        assert_eq!(public_keys(" \n"), None);
    }

    #[test]
    fn anything_not_signed_with_the_key_is_refused() {
        let (pair, public) = key();
        let text = manifest("1.2.3");
        let signature = pair.sign(&text);
        assert!(read_manifest(&[public], &manifest("1.2.4"), signature.as_ref(), "a.zip").is_err());
        assert!(read_manifest(&[public], &text, &[], "a.zip").is_err());
        let other = Ed25519KeyPair::from_seed_unchecked(&[8; 32]).unwrap();
        assert!(read_manifest(&[public], &text, other.sign(&text).as_ref(), "a.zip").is_err());
    }

    /// Needs the internet: `cargo test -- --ignored github`.
    #[test]
    #[ignore]
    fn github_hands_out_downloads() {
        let shared = Arc::new(Shared { asked: true.into(), ..Default::default() });
        let worker = Worker { shared, keys: vec![key().1], releases: RELEASES, download: "", inside: "", seen: CURRENT };
        let get = |file: &str| worker.get(&agent(true), &format!("{RELEASES}/latest/download/{file}"), MANIFEST_LIMIT).unwrap();
        assert!(get("Stipple-windows.zip.sha256").unwrap().ends_with(b"Stipple-windows.zip\n"));
        assert_eq!(get("not-there.txt"), None);
    }

    #[test]
    fn the_key_is_whole_or_absent() {
        assert!(KEY.trim().is_empty() || public_keys(KEY).is_some());
    }

    #[test]
    fn the_new_program_takes_over() {
        let folder = std::env::temp_dir().join(format!("stipple-update-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let program = folder.join("Stipple.exe");
        std::fs::write(&program, "old").unwrap();

        // Giving up halfway leaves everything as it was.
        let mut new = New::next_to(&program).unwrap();
        new.fill(b"broken").unwrap();
        drop(new);
        assert_eq!(std::fs::read(&program).unwrap(), b"old");
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 1);

        let mut new = New::next_to(&program).unwrap();
        assert_eq!(new.path, folder.join("Stipple.new.exe"));
        new.fill(b"new").unwrap();
        new.take_over().unwrap();
        assert_eq!(std::fs::read(&program).unwrap(), b"new");
        std::fs::remove_dir_all(folder).unwrap();
    }
}
