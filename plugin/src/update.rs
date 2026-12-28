//! AuxVI keeps itself up to date: once in each run of the game, well after loading, the project's own GitHub
//! releases are asked for the newest one, and a newer plugin is put in the place of this one. It is used from
//! the next start of the game on; the running one is not touched.
//!
//! - Switched off (Settings, or `updates = no` in the settings file) nothing is asked and nothing is changed.
//! - Only a build made for a release does it (`tools/release.py` says so when it builds): one built from the
//!   source is its builder's own and is never replaced.
//! - What comes is believed only when all of it fits: HTTPS, the release's own address, a later version, the
//!   size and the SHA-256 GitHub gives for the file, and in it one plugin for 64-bit Windows that says it is
//!   that version. Nothing else is taken out of the zip, and no name in it says where anything goes.
//! - Windows lets the file of a loaded plugin be renamed, not written to. The old one is moved into our own
//!   folder, under an ending the loader does not load, and the new one into its place, both in one step.
//! - Files a mod manager put there are the manager's: they are left alone.

use std::ffi::{c_char, c_void};
use std::io::{Read, Write};
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// The repository whose releases are asked, as `owner/name`: set by `tools/release.py` for a release.
const REPO: Option<&str> = option_env!("AUXVI_RELEASE_OF");
const VERSION: &str = env!("CARGO_PKG_VERSION");
/// What each plugin holds and says in the log. An older one looks for it in a newer one before it takes it: it
/// must stay as it is written here.
pub const MARK: &str = concat!("AuxVI plugin version ", env!("CARGO_PKG_VERSION"), ";");

const API: &str = "https://api.github.com";
const SITE: &str = "https://github.com";
/// Where GitHub keeps the files of its releases: its own address leads there.
const STORE: &str = ".githubusercontent.com";
/// The plugin in the zip of a release, and beside the game.
const IN_ZIP: &str = "plugins/spotify_radio.asi";
/// In our own folder: the file on its way, and the plugin that was replaced.
const FOLDER: &str = "update";
const NEXT: &str = "next.bin";
/// The list the set-up program keeps of what it installed, and the text by whose first line it knows the
/// version of a zip unpacked by hand.
const LIST: &str = "installed.json";
const NOTES: &str = "INSTALL.txt";
const TITLE: &str = "AuxVI ";

/// So long after the station's first frame: the game has loaded and is played.
const AFTER: Duration = Duration::from_secs(180);
const TIMEOUT: Duration = Duration::from_secs(120);
const ANSWER_MOST: u64 = 1024 * 1024;
/// A release is under 2 MB, its plugin under 4 MB.
const ZIP_MOST: u64 = 16 * 1024 * 1024;
const PLUGIN_MOST: u64 = 32 * 1024 * 1024;
const HOPS: usize = 4;

/// What can fetch an address. The tests have one of their own.
pub trait Fetch {
    /// The answer of `address`, which must be no longer than `most` bytes.
    fn get(&self, address: &str, most: u64) -> Result<Vec<u8>, String>;
}

pub struct Web {
    agent: ureq::Agent,
    /// The tests' server, in the place of GitHub.
    #[cfg(test)]
    local: Option<String>,
}

impl Web {
    pub fn new() -> Web {
        let tls = ureq::tls::TlsConfig::builder().provider(ureq::tls::TlsProvider::NativeTls).root_certs(ureq::tls::RootCerts::PlatformVerifier).build();
        let agent = ureq::Agent::config_builder().https_only(!cfg!(test)).max_redirects(0).timeout_global(Some(TIMEOUT)).tls_config(tls).build().into();
        Web {
            agent,
            #[cfg(test)]
            local: None,
        }
    }

    #[cfg(test)]
    fn reached(&self, address: &str) -> String {
        match &self.local {
            Some(local) => address.replacen(API, &format!("{local}/api"), 1).replacen(SITE, &format!("{local}/site"), 1).replacen("https://store.githubusercontent.com", &format!("{local}/store"), 1),
            None => address.to_string(),
        }
    }

    #[cfg(not(test))]
    fn reached(&self, address: &str) -> String {
        address.to_string()
    }
}

impl Default for Web {
    fn default() -> Web {
        Web::new()
    }
}

impl Fetch for Web {
    fn get(&self, address: &str, most: u64) -> Result<Vec<u8>, String> {
        let mut address = address.to_string();
        for hop in 0..HOPS {
            if !may_ask(&address, hop > 0) {
                return Err(format!("{address} is not GitHub's"));
            }
            let request = self.agent.get(self.reached(&address)).header("User-Agent", concat!("AuxVI/", env!("CARGO_PKG_VERSION")));
            let mut answer = request.call().map_err(|error| error.to_string())?;
            if answer.status().is_redirection() {
                address = answer.headers().get("location").and_then(|to| to.to_str().ok()).ok_or("it leads nowhere")?.to_string();
                continue;
            }
            return answer.body_mut().with_config().limit(most).read_to_vec().map_err(|error| error.to_string());
        }
        Err("it leads on and on".into())
    }
}

/// Whether `address` is one of GitHub's over HTTPS; one it led to is only ever where it keeps the files.
fn may_ask(address: &str, led: bool) -> bool {
    let Some(rest) = address.strip_prefix("https://") else {
        return false;
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let named = host.bytes().all(|byte| byte.is_ascii_alphanumeric() || b".-".contains(&byte));
    named && if led { host.ends_with(STORE) } else { address.starts_with(&format!("{API}/")) || address.starts_with(&format!("{SITE}/")) }
}

/// "v0.9.1" as numbers. None for anything written otherwise: such a release is not for us.
pub fn numbers(version: &str) -> Option<[u64; 3]> {
    let version = version.strip_prefix('v').unwrap_or(version);
    let mut parts = version.split('.').map(|part| part.parse::<u64>().ok().filter(|_| part.len() <= 6 && part.bytes().all(|byte| byte.is_ascii_digit())));
    let numbers = [parts.next()??, parts.next()??, parts.next()??];
    parts.next().is_none().then_some(numbers)
}

/// A release that is newer than what runs, and its file.
#[derive(Debug, Clone, PartialEq)]
pub struct Newer {
    pub version: String,
    address: String,
    size: u64,
    sha256: String,
}

/// What GitHub says of the latest release of `repo`: the file to fetch, or None when `running` is as new.
pub fn read(answer: &[u8], repo: &str, running: &str) -> Result<Option<Newer>, String> {
    let said: Value = serde_json::from_slice(answer).map_err(|_| "GitHub's answer cannot be read")?;
    let tag = said["tag_name"].as_str().ok_or("GitHub's answer names no release")?;
    if said["draft"] != false || said["prerelease"] != false {
        return Err(format!("{tag} is not a finished release"));
    }
    let (there, here) = (numbers(tag).ok_or_else(|| format!("{tag} is not a version"))?, numbers(running).ok_or("this plugin has no version")?);
    if there <= here {
        return Ok(None);
    }
    let version = there.map(|number| number.to_string()).join(".");
    let name = format!("auxvi-{version}.zip");
    let asset = said["assets"].as_array().and_then(|assets| assets.iter().find(|asset| asset["name"] == name.as_str())).ok_or_else(|| format!("{tag} has no {name}"))?;
    let address = format!("{SITE}/{repo}/releases/download/{tag}/{name}");
    if asset["browser_download_url"] != address.as_str() {
        return Err(format!("{name} is not at the release's own address"));
    }
    let size = asset["size"].as_u64().filter(|size| (1..=ZIP_MOST).contains(size)).ok_or_else(|| format!("{name} is of no size it could have"))?;
    let sha256 = asset["digest"].as_str().and_then(|digest| digest.strip_prefix("sha256:")).filter(|sum| sum.len() == 64 && sum.bytes().all(|byte| byte.is_ascii_hexdigit()));
    let sha256 = sha256.ok_or_else(|| format!("GitHub gives no SHA-256 for {name}"))?.to_ascii_lowercase();
    Ok(Some(Newer { version, address, size, sha256 }))
}

fn sum(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|byte| format!("{byte:02x}")).collect()
}

fn number(bytes: &[u8], at: usize, wide: usize) -> Option<usize> {
    Some(bytes.get(at..at.checked_add(wide)?)?.iter().rev().fold(0, |number, byte| number << 8 | usize::from(*byte)))
}

/// The one file named `wanted` in a zip. Every other is passed over, and no name is ever used as a place.
pub(crate) fn unpack(zip: &[u8], wanted: &str) -> Option<Vec<u8>> {
    // The list of what is in it is found from the end, where a remark may follow it.
    let end = (0..=zip.len().checked_sub(22)?).rev().take(66_000).find(|at| zip[*at..].starts_with(b"PK\x05\x06"))?;
    let (count, mut at) = (number(zip, end + 10, 2)?, number(zip, end + 16, 4)?);
    let mut found = None;
    for _ in 0..count {
        if !zip.get(at..)?.starts_with(b"PK\x01\x02") {
            return None;
        }
        let (name, extra, remark) = (number(zip, at + 28, 2)?, number(zip, at + 30, 2)?, number(zip, at + 32, 2)?);
        if zip.get(at + 46..at + 46 + name)? == wanted.as_bytes() && found.replace(at).is_some() {
            return None;
        }
        at += 46 + name + extra + remark;
    }
    let at = found?;
    let (flags, method, crc) = (number(zip, at + 8, 2)?, number(zip, at + 10, 2)?, number(zip, at + 16, 4)?);
    let (packed, size, from) = (number(zip, at + 20, 4)?, number(zip, at + 24, 4)?, number(zip, at + 42, 4)?);
    if flags & 1 != 0 || size as u64 > PLUGIN_MOST || !zip.get(from..)?.starts_with(b"PK\x03\x04") {
        return None;
    }
    let from = from + 30 + number(zip, from + 26, 2)? + number(zip, from + 28, 2)?;
    let packed = zip.get(from..from.checked_add(packed)?)?;
    let mut bytes = Vec::new();
    match method {
        0 => bytes.extend_from_slice(packed),
        8 => _ = flate2::read::DeflateDecoder::new(packed).take(size as u64 + 1).read_to_end(&mut bytes).ok()?,
        _ => return None,
    }
    let mut check = flate2::Crc::new();
    check.update(&bytes);
    (bytes.len() == size && check.sum() as usize == crc).then_some(bytes)
}

/// Whether these are the bytes of a whole DLL for 64-bit Windows.
fn is_dll(bytes: &[u8]) -> bool {
    let whole = || {
        let head = number(bytes, 60, 4)?;
        let (sections, optional) = (number(bytes, head + 6, 2)?, number(bytes, head + 20, 2)?);
        let fits = |section: usize| {
            let at = head + 24 + optional + section * 40;
            Some(number(bytes, at + 16, 4)? + number(bytes, at + 20, 4)? <= bytes.len())
        };
        let kind = (number(bytes, head + 4, 2)?, number(bytes, head + 22, 2)? & 0x2002, number(bytes, head + 24, 2)?);
        Some(bytes.starts_with(b"MZ") && bytes.get(head..head + 4)? == b"PE\0\0" && kind == (0x8664, 0x2002, 0x20b) && sections > 0 && (0..sections).all(|section| fits(section) == Some(true)))
    };
    whole() == Some(true)
}

/// The plugin `newer` promises, out of the zip that came for it.
fn plugin_in(zip: &[u8], newer: &Newer) -> Result<Vec<u8>, String> {
    if zip.len() as u64 != newer.size {
        return Err(format!("{} of {} bytes came", zip.len(), newer.size));
    }
    if sum(zip) != newer.sha256 {
        return Err("it is not the file GitHub gives the SHA-256 of".into());
    }
    let plugin = unpack(zip, IN_ZIP).ok_or("there is no whole plugin in the zip")?;
    if !is_dll(&plugin) {
        return Err("the plugin in the zip is no DLL for 64-bit Windows".into());
    }
    let mark = MARK.replace(VERSION, &newer.version);
    if !plugin.windows(mark.len()).any(|part| part == mark.as_bytes()) {
        return Err(format!("the plugin in the zip does not say it is {}", newer.version));
    }
    Ok(plugin)
}

/// The plugin's file, and its own folder.
struct Place {
    plugin: PathBuf,
    data: PathBuf,
}

impl Place {
    fn folder(&self) -> PathBuf {
        self.data.join(FOLDER)
    }

    /// Why the file is not ours to replace. Asked before anything is fetched.
    fn left_alone(&self) -> Option<String> {
        // Vice Mods VI, whose folder that is, checks its files at each start.
        if self.plugin.components().any(|part| part.as_os_str().eq_ignore_ascii_case("vicemods")) {
            return Some("Vice Mods VI looks after this plugin".into());
        }
        // aVIary goes by the hash of every file it placed, and going back a version there needs them unchanged.
        if std::env::var_os("LOCALAPPDATA").is_some_and(|local| of_aviary(&Path::new(&local).join("aviary"), &self.plugin)) {
            return Some("aVIary looks after this plugin".into());
        }
        // Mod managers keep the files in a folder of their own and link to them.
        if std::fs::symlink_metadata(&self.plugin).is_ok_and(|about| about.file_type().is_symlink()) || links(&self.plugin) != Some(1) {
            return Some("the plugin's file is a mod manager's".into());
        }
        let folder = self.plugin.parent().unwrap_or(Path::new(""));
        let probe = |folder: &Path| {
            let file = folder.join("auxvi-can-write.tmp");
            std::fs::write(&file, "").and_then(|()| std::fs::remove_file(&file))
        };
        std::fs::create_dir_all(self.folder()).and_then(|()| probe(&self.folder())).and_then(|()| probe(folder)).err().map(|error| format!("the folder {} cannot be written to: {error}", folder.display()))
    }

    /// Puts `new` in the plugin's place. Whatever fails, a whole plugin is there afterwards.
    fn put(&self, new: &[u8], version: &str) -> Result<(), String> {
        let (next, old) = (self.folder().join(NEXT), self.folder().join(format!("auxvi-{VERSION}.bin")));
        let write = || {
            let mut file = std::fs::File::create(&next)?;
            file.write_all(new)?;
            file.sync_all()
        };
        write().map_err(|error| format!("it could not be written: {error}"))?;
        let is_new = |file: &Path| std::fs::read(file).is_ok_and(|bytes| bytes == new);
        if !is_new(&next) {
            return Err("it was not written as it is".into());
        }
        if old.exists() {
            std::fs::remove_file(&old).map_err(|error| format!("the copy of an older plugin could not be cleared away: {error}"))?;
        }
        if !at_once(&[(&self.plugin, &old), (&next, &self.plugin)]) {
            one_by_one(&self.plugin, &old, &next)?;
        }
        if !is_new(&self.plugin) {
            // Something else had its hands on it (a virus scanner, say): the old one goes back.
            let _ = std::fs::remove_file(&next);
            let _ = std::fs::rename(&self.plugin, &next);
            back(&old, &self.plugin)?;
            return Err("the new plugin did not stay as it is: the old one is back".into());
        }
        // One older plugin is kept, to go back to by hand.
        for file in std::fs::read_dir(self.folder()).into_iter().flatten().flatten().map(|file| file.path()).filter(|file| *file != old) {
            let _ = std::fs::remove_file(file);
        }
        self.record(new, version);
        Ok(())
    }

    /// The set-up program goes by a list with the file's SHA-256, or by the first line of the text beside it:
    /// kept true, so that it still knows what is there. Without either nothing is lost.
    fn record(&self, new: &[u8], version: &str) {
        let save = |name: &str, text: String| {
            let spare = self.folder().join(name);
            let _ = std::fs::write(&spare, text).and_then(|()| std::fs::rename(&spare, self.data.join(name)));
        };
        let list = std::fs::read_to_string(self.data.join(LIST)).ok().and_then(|text| serde_json::from_str::<Value>(&text).ok());
        if let Some(mut list) = list {
            let ours = |file: &&mut Value| file["path"].as_str().is_some_and(|path| path.replace('\\', "/").eq_ignore_ascii_case(IN_ZIP));
            if let Some(file) = list["files"].as_array_mut().and_then(|files| files.iter_mut().find(ours)) {
                file["sha256"] = json!(sum(new));
                list["version"] = json!(version);
                return save(LIST, serde_json::to_string_pretty(&list).unwrap_or_default());
            }
        }
        if let Ok(text) = std::fs::read_to_string(self.data.join(NOTES))
            && let Some((first, rest)) = text.split_once('\n').filter(|(first, _)| first.starts_with(TITLE))
        {
            save(NOTES, format!("{TITLE}{version}{}\n{rest}", if first.ends_with('\r') { "\r" } else { "" }));
        }
    }
}

/// Whether aVIary placed the plugin: `config.json` in its folder names the installs it looks after with their id and
/// folder, `state/<id>.json` the files it put into each.
fn of_aviary(aviary: &Path, plugin: &Path) -> bool {
    let json = |file: PathBuf| std::fs::read(file).ok().and_then(|bytes| serde_json::from_slice::<Value>(bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes)).ok());
    let plain = |path: &str| path.replace('\\', "/").trim_end_matches('/').to_lowercase();
    let plugin = plain(&plugin.to_string_lossy());
    let Some(name) = plugin.rsplit('/').next().map(|name| format!("/plugins/{name}")) else {
        return false;
    };
    let Some(config) = json(aviary.join("config.json")) else {
        return false;
    };
    std::fs::read_dir(aviary.join("state")).into_iter().flatten().flatten().map(|file| file.path()).filter(|file| file.extension().is_some_and(|kind| kind == "json")).any(|file| {
        let id = file.file_stem().map(|id| id.to_string_lossy().to_string()).unwrap_or_default();
        folders_of(&config, &id).iter().any(|folder| plugin.starts_with(&format!("{}/", plain(folder)))) && json(file).is_some_and(|state| any_text(&state, &|text| plain(text).ends_with(&name)))
    })
}

/// Every text beside the id `id` in `config`: the folder is among them, whatever it is called there.
fn folders_of(config: &Value, id: &str) -> Vec<String> {
    match config {
        Value::Array(all) => all.iter().flat_map(|one| folders_of(one, id)).collect(),
        Value::Object(fields) => {
            let its = fields.values().any(|field| field.as_str() == Some(id));
            fields
                .iter()
                .flat_map(|(name, field)| match field {
                    Value::String(text) if (its || name == id) && text.len() > 3 => vec![text.clone()],
                    Value::Object(of) if name == id => of.values().filter_map(|field| field.as_str()).filter(|text| text.len() > 3).map(String::from).collect(),
                    field => folders_of(field, id),
                })
                .collect()
        }
        _ => Vec::new(),
    }
}

/// Whether any name or text in `value` is one `is` wants.
fn any_text(value: &Value, is: &dyn Fn(&str) -> bool) -> bool {
    match value {
        Value::String(text) => is(text),
        Value::Array(all) => all.iter().any(|one| any_text(one, is)),
        Value::Object(fields) => fields.iter().any(|(name, field)| is(name) || any_text(field, is)),
        _ => false,
    }
}

/// Two renames, where Windows cannot do both in one step (a disk that is not NTFS).
fn one_by_one(plugin: &Path, old: &Path, next: &Path) -> Result<(), String> {
    std::fs::rename(plugin, old).map_err(|error| format!("the plugin could not be moved aside: {error}"))?;
    if let Err(error) = std::fs::rename(next, plugin) {
        back(old, plugin)?;
        return Err(format!("the new plugin could not be put in place: {error}"));
    }
    Ok(())
}

/// The old plugin back into its place: moved, or else copied.
fn back(old: &Path, plugin: &Path) -> Result<(), String> {
    std::fs::rename(old, plugin).or_else(|_| std::fs::copy(old, plugin).map(|_| ())).map_err(|error| format!("THE OLD PLUGIN COULD NOT BE PUT BACK: rename {} to {}: {error}", old.display(), plugin.display()))
}

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain([0]).collect()
}

/// How many names the file has on its disk.
fn links(file: &Path) -> Option<u32> {
    use std::os::windows::io::AsRawHandle;
    let file = std::fs::File::open(file).ok()?;
    let mut about = [0u32; 13];
    // The eleventh number of what Windows tells of a file.
    (unsafe { GetFileInformationByHandle(file.as_raw_handle(), about.as_mut_ptr()) } != 0).then(|| about[10])
}

/// All of these renames or none, whatever happens meanwhile, the power going included: a transaction of
/// Windows' file system. False when nothing was done. Its library is asked for by name, so that a Windows
/// without it still loads the plugin.
fn at_once(moves: &[(&Path, &Path)]) -> bool {
    type Create = unsafe extern "system" fn(*const c_void, *const c_void, u32, u32, u32, u32, *const u16) -> *mut c_void;
    type Commit = unsafe extern "system" fn(*mut c_void) -> i32;
    const FROM_SYSTEM: u32 = 0x800;
    unsafe {
        let library = LoadLibraryExW(wide(Path::new("ktmw32.dll")).as_ptr(), std::ptr::null(), FROM_SYSTEM);
        if library.is_null() {
            return false;
        }
        let (create, commit) = (GetProcAddress(library, c"CreateTransaction".as_ptr()), GetProcAddress(library, c"CommitTransaction".as_ptr()));
        if create.is_null() || commit.is_null() {
            return false;
        }
        let (create, commit) = (std::mem::transmute::<*mut c_void, Create>(create), std::mem::transmute::<*mut c_void, Commit>(commit));
        let transaction = create(std::ptr::null(), std::ptr::null(), 0, 0, 0, 0, std::ptr::null());
        if transaction.is_null() || transaction as isize == -1 {
            return false;
        }
        let moved = moves.iter().all(|(from, to)| MoveFileTransactedW(wide(from).as_ptr(), wide(to).as_ptr(), std::ptr::null(), std::ptr::null(), 0, transaction) != 0);
        let done = moved && commit(transaction) != 0;
        // One that was not carried through is taken back when it is closed.
        CloseHandle(transaction);
        done
    }
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CloseHandle(handle: *mut c_void) -> i32;
    fn GetFileInformationByHandle(file: *mut c_void, about: *mut u32) -> i32;
    fn GetProcAddress(library: *mut c_void, name: *const c_char) -> *mut c_void;
    fn LoadLibraryExW(name: *const u16, file: *const c_void, how: u32) -> *mut c_void;
    fn MoveFileTransactedW(from: *const u16, to: *const u16, progress: *const c_void, data: *const c_void, how: u32, transaction: *mut c_void) -> i32;
}

/// How one look for a newer release ended.
#[derive(Debug, Clone, PartialEq)]
enum Came {
    /// It is in place for the next start.
    Ready(String),
    Newest,
    /// Nothing was changed.
    Not(String),
}

/// One look, from the question to the file in its place. `go`: whether it is still wanted.
fn look(web: &dyn Fetch, repo: &str, place: &Place, go: &dyn Fn() -> bool) -> Came {
    let run = || -> Result<Came, String> {
        if !go() {
            return Err("switched off".into());
        }
        if let Some(why) = place.left_alone() {
            return Err(why);
        }
        let answer = web.get(&format!("{API}/repos/{repo}/releases/latest"), ANSWER_MOST).map_err(|error| format!("GitHub did not answer: {error}"))?;
        let Some(newer) = read(&answer, repo, VERSION)? else {
            return Ok(Came::Newest);
        };
        if !go() {
            return Err("switched off".into());
        }
        let zip = web.get(&newer.address, newer.size).map_err(|error| format!("{} did not come: {error}", newer.version))?;
        let plugin = plugin_in(&zip, &newer).map_err(|error| format!("{} was not taken: {error}", newer.version))?;
        // Another game that runs beside this one was quicker.
        if std::fs::read(&place.plugin).is_ok_and(|there| there == plugin) {
            return Ok(Came::Ready(newer.version));
        }
        if !go() {
            return Err("switched off".into());
        }
        place.put(&plugin, &newer.version).map_err(|error| format!("{} was not put in place: {error}", newer.version))?;
        Ok(Came::Ready(newer.version))
    };
    let came = run().unwrap_or_else(Came::Not);
    // Never left lying about; the folder goes when nothing is kept in it.
    let _ = std::fs::remove_file(place.folder().join(NEXT));
    let _ = std::fs::remove_dir(place.folder());
    came
}

/// What would be made of the latest release of `repo` if `running` ran, step by step: for the check program. It
/// fetches and looks, and writes nothing.
pub fn told(repo: &str, running: &str, name: &str) -> Vec<String> {
    let web = Web::new();
    let newer = web.get(&format!("{API}/repos/{repo}/releases/latest"), ANSWER_MOST).and_then(|answer| read(&answer, repo, running));
    let mut lines = vec![format!("{running} runs; the latest release: {newer:?}")];
    if let Ok(Some(newer)) = newer {
        match web.get(&newer.address, newer.size) {
            Ok(zip) => {
                lines.push(format!("{} bytes came, the SHA-256 is GitHub's: {}", zip.len(), sum(&zip) == newer.sha256));
                let plugin = unpack(&zip, name);
                lines.push(format!("{name} in it: {:?} bytes, a DLL for 64-bit Windows: {}", plugin.as_ref().map(Vec::len), plugin.as_deref().is_some_and(is_dll)));
                lines.push(format!("taken by this build: {:?}", plugin_in(&zip, &newer).map(|plugin| plugin.len())));
            }
            Err(error) => lines.push(format!("the file did not come: {error}")),
        }
    }
    lines
}

/// The updates as the station has them: looked for once, when it is time and they are switched on.
#[derive(Default)]
pub struct Updates {
    on: AtomicBool,
    since: Mutex<Option<Instant>>,
    begun: AtomicBool,
    ready: Mutex<Option<String>>,
    told: AtomicBool,
}

fn held<T>(what: &Mutex<T>) -> MutexGuard<'_, T> {
    what.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Whether this build looks for newer ones at all.
pub fn possible() -> bool {
    REPO.is_some_and(|repo| repo.contains('/'))
}

impl Updates {
    /// Whether it is time to look: once, and only while `on`.
    fn due(&self, on: bool, now: Instant) -> bool {
        self.on.store(on, Ordering::SeqCst);
        let since = *held(&self.since).get_or_insert(now);
        on && now.duration_since(since) >= AFTER && !self.begun.swap(true, Ordering::SeqCst)
    }

    /// Each frame of the station. The looking is on a thread of its own.
    pub fn frame(self: &Arc<Updates>, on: bool, log: fn(&str)) {
        if !self.due(on && possible(), Instant::now()) {
            return;
        }
        let updates = self.clone();
        crate::plugin::work(move || {
            let place = Place { plugin: crate::folder::file(), data: crate::folder::data() };
            let go = || updates.on.load(Ordering::SeqCst) && !crate::plugin::SHUTDOWN.load(Ordering::SeqCst);
            let came = look(&Web::new(), REPO.unwrap_or_default(), &place, &go);
            log(&match &came {
                Came::Ready(version) => format!("updates: {version} is in place and starts with the next launch ({MARK} the plugin that runs)"),
                Came::Newest => format!("updates: {VERSION} is the newest"),
                Came::Not(why) => format!("updates: none this time: {why}"),
            });
            if let Came::Ready(version) = came {
                *held(&updates.ready) = Some(version);
            }
        });
    }

    /// What to say while a newer one waits for the next start.
    pub fn ready(&self) -> Option<String> {
        held(&self.ready).as_ref().map(|version| format!("AuxVI {version} is ready: it starts with the next launch."))
    }

    /// The same, once.
    pub fn take_news(&self) -> Option<String> {
        self.ready().filter(|_| !self.told.swap(true, Ordering::SeqCst)).map(|said| said.trim_end_matches('.').to_string())
    }
}

#[cfg(test)]
#[path = "update_tests.rs"]
mod tests;
