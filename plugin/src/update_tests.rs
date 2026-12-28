//! The whole way of an update against a GitHub of our own on this PC, in a folder of our own.

use super::*;

use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::net::{TcpListener, TcpStream};

const OWNER: &str = "ada/auxvi";
/// Rights to write into and to delete from a folder, as `icacls` names them.
const WRITING: &str = "*S-1-1-0:(WD,AD,DC)";

fn later() -> String {
    let [major, minor, patch] = numbers(VERSION).unwrap();
    format!("{major}.{minor}.{}", patch + 1)
}

/// The least that is a DLL for 64-bit Windows, and says which version it is.
fn dll(version: &str) -> Vec<u8> {
    let mut bytes = vec![0u8; 1024];
    let mut put = |at: usize, what: &[u8]| bytes[at..at + what.len()].copy_from_slice(what);
    put(0, b"MZ");
    put(60, &0x80u32.to_le_bytes());
    put(0x80, b"PE\0\0");
    put(0x84, &0x8664u16.to_le_bytes());
    put(0x86, &1u16.to_le_bytes());
    put(0x94, &240u16.to_le_bytes());
    put(0x96, &0x2022u16.to_le_bytes());
    put(0x98, &0x20bu16.to_le_bytes());
    let section = 0x98 + 240;
    put(section + 16, &512u32.to_le_bytes());
    put(section + 20, &512u32.to_le_bytes());
    put(600, format!("AuxVI plugin version {version};").as_bytes());
    bytes
}

fn zip(files: &[(&str, &[u8])]) -> Vec<u8> {
    let (mut out, mut list) = (Vec::new(), Vec::new());
    for (name, bytes) in files {
        let mut packed = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::best());
        packed.write_all(bytes).unwrap();
        let packed = packed.finish().unwrap();
        let mut crc = flate2::Crc::new();
        crc.update(bytes);
        let mut about = vec![20, 0, 0, 0, 8, 0, 0, 0, 0, 0];
        for number in [crc.sum(), packed.len() as u32, bytes.len() as u32] {
            about.extend(number.to_le_bytes());
        }
        about.extend((name.len() as u16).to_le_bytes());
        about.extend([0, 0]);
        list.extend(b"PK\x01\x02\x14\x00");
        list.extend(&about);
        list.extend([0; 10]);
        list.extend((out.len() as u32).to_le_bytes());
        list.extend(name.as_bytes());
        out.extend(b"PK\x03\x04");
        out.extend(&about);
        out.extend(name.as_bytes());
        out.extend(packed);
    }
    let from = out.len() as u32;
    out.extend(&list);
    out.extend(b"PK\x05\x06\0\0\0\0");
    out.extend((files.len() as u16).to_le_bytes());
    out.extend((files.len() as u16).to_le_bytes());
    out.extend((list.len() as u32).to_le_bytes());
    out.extend(from.to_le_bytes());
    out.extend([0, 0]);
    out
}

/// A release's zip as `tools/release.py` packs it.
fn packed(plugin: &[u8]) -> Vec<u8> {
    zip(&[(IN_ZIP, plugin), ("plugins/spotify_radio/LICENSE.txt", b"licence"), ("plugins/spotify_radio/INSTALL.txt", b"notes")])
}

fn answer(version: &str, zip: &[u8]) -> Value {
    let name = format!("auxvi-{version}.zip");
    json!({ "tag_name": format!("v{version}"), "draft": false, "prerelease": false, "assets": [
        { "name": "AuxVI-Setup.exe", "size": 5, "digest": "sha256:00", "browser_download_url": "https://github.com/x" },
        { "name": name, "size": zip.len(), "digest": format!("sha256:{}", sum(zip)), "browser_download_url": format!("https://github.com/{OWNER}/releases/download/v{version}/{name}") },
    ] })
}

/// What an address is answered with.
#[derive(Clone)]
struct Reply {
    status: &'static str,
    leads_to: Option<String>,
    bytes: Vec<u8>,
    /// How many bytes it says will come, when that is not what comes.
    says: Option<usize>,
}

fn reply(bytes: &[u8]) -> Reply {
    Reply { status: "200 OK", leads_to: None, bytes: bytes.to_vec(), says: None }
}

/// A server on this PC in GitHub's place, and what it was asked for.
struct Hub {
    web: Web,
    asked: Arc<Mutex<Vec<String>>>,
}

fn hub(replies: Vec<(String, Reply)>) -> Hub {
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let local = format!("http://{}", server.local_addr().unwrap());
    let (replies, asked) = (replies.into_iter().collect::<HashMap<_, _>>(), Arc::new(Mutex::new(Vec::new())));
    let noted = asked.clone();
    std::thread::spawn(move || {
        for stream in server.incoming().flatten() {
            serve(stream, &replies, &noted);
        }
    });
    Hub { web: Web { local: Some(local), ..Web::new() }, asked }
}

fn serve(mut stream: TcpStream, replies: &HashMap<String, Reply>, asked: &Mutex<Vec<String>>) {
    let mut lines = BufReader::new(stream.try_clone().unwrap()).lines().map_while(Result::ok);
    let Some(path) = lines.next().and_then(|line| line.split(' ').nth(1).map(str::to_string)) else {
        return;
    };
    let _ = lines.find(String::is_empty);
    held(asked).push(path.clone());
    let reply = replies.get(&path).cloned().unwrap_or(Reply { status: "404 Not Found", ..reply(b"") });
    let leads = reply.leads_to.map(|to| format!("Location: {to}\r\n")).unwrap_or_default();
    let _ = write!(stream, "HTTP/1.1 {}\r\n{leads}Content-Length: {}\r\nConnection: close\r\n\r\n", reply.status, reply.says.unwrap_or(reply.bytes.len()));
    let _ = stream.write_all(&reply.bytes);
}

/// A GitHub with this answer about the latest release and this file behind its address, kept where GitHub
/// keeps them.
fn github(version: &str, said: &Value, file: Reply) -> Hub {
    let at = format!("/site/{OWNER}/releases/download/v{version}/auxvi-{version}.zip");
    let led = Reply { status: "302 Found", leads_to: Some("https://store.githubusercontent.com/file?signed=1".into()), ..reply(b"") };
    hub(vec![(format!("/api/repos/{OWNER}/releases/latest"), reply(said.to_string().as_bytes())), (at, led), ("/store/file?signed=1".into(), file)])
}

/// The plugins folder of a game, with the plugin that runs and what it keeps.
struct Game(PathBuf);

impl Game {
    fn new(name: &str) -> Game {
        let folder = std::env::temp_dir().join(format!("auxvi-update-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(folder.join("plugins/spotify_radio")).unwrap();
        let game = Game(folder);
        std::fs::write(game.place().plugin, dll(VERSION)).unwrap();
        for (file, text) in KEPT {
            std::fs::write(game.0.join("plugins").join(file), text).unwrap();
        }
        game
    }

    fn place(&self) -> Place {
        Place { plugin: self.0.join(IN_ZIP), data: self.0.join("plugins/spotify_radio") }
    }

    fn look(&self, hub: &Hub) -> Came {
        look(&hub.web, OWNER, &self.place(), &|| true)
    }

    fn plugin(&self) -> Vec<u8> {
        std::fs::read(self.place().plugin).unwrap()
    }

    /// Every file there is, by its place in the plugins folder.
    fn files(&self) -> Vec<String> {
        fn walk(folder: &Path, under: &str, found: &mut Vec<String>) {
            for entry in std::fs::read_dir(folder).unwrap().flatten() {
                let name = format!("{under}{}", entry.file_name().to_string_lossy());
                if entry.path().is_dir() { walk(&entry.path(), &format!("{name}/"), found) } else { found.push(name) }
            }
        }
        let mut found = Vec::new();
        walk(&self.0.join("plugins"), "", &mut found);
        found.sort();
        found
    }

    /// Nothing at all is other than it was.
    fn untouched(&self) {
        assert_eq!(self.plugin(), dll(VERSION));
        assert_eq!(self.files(), ["spotify_radio.asi", "spotify_radio.ini", "spotify_radio/library.json", "spotify_radio/spotify-settings.txt"]);
        self.kept();
    }

    fn kept(&self) {
        for (file, text) in KEPT {
            assert_eq!(std::fs::read_to_string(self.0.join("plugins").join(file)).unwrap(), text);
        }
    }
}

impl Drop for Game {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const KEPT: [(&str, &str); 3] = [("spotify_radio.ini", "volume = 3"), ("spotify_radio/library.json", "a login"), ("spotify_radio/spotify-settings.txt", "glass = Solid")];

fn not(came: &Came, why: &str) {
    assert!(matches!(came, Came::Not(said) if said.contains(why)), "{came:?} is not {why:?}");
}

#[test]
fn a_newer_release_is_in_place_for_the_next_start_and_the_old_plugin_is_kept() {
    let (game, version) = (Game::new("newer"), later());
    let file = packed(&dll(&version));
    let hub = github(&version, &answer(&version, &file), reply(&file));
    assert_eq!(game.look(&hub), Came::Ready(version.clone()));
    assert_eq!(game.plugin(), dll(&version));
    let old = format!("spotify_radio/update/auxvi-{VERSION}.bin");
    assert_eq!(std::fs::read(game.0.join("plugins").join(&old)).unwrap(), dll(VERSION));
    // Nothing else came out of the zip, and only the plugin has the ending that is loaded.
    assert_eq!(game.files(), ["spotify_radio.asi", "spotify_radio.ini", "spotify_radio/library.json", "spotify_radio/spotify-settings.txt", &old]);
    game.kept();
    assert_eq!(held(&hub.asked).len(), 3);
    // A second game that ran beside the first finds it done, and does not take the new one for the old.
    assert_eq!(game.look(&hub), Came::Ready(version.clone()));
    assert_eq!(std::fs::read(game.0.join("plugins").join(&old)).unwrap(), dll(VERSION));
}

/// With a zip `tools/release.py` packed of the next version: `AUXVI_TRY_ZIP=<file> cargo test -- --ignored`.
#[test]
#[ignore = "needs a release's zip"]
fn a_release_as_it_is_packed_is_put_in_place() {
    let (game, version) = (Game::new("packed"), later());
    let file = std::fs::read(std::env::var("AUXVI_TRY_ZIP").unwrap()).unwrap();
    assert_eq!(game.look(&github(&version, &answer(&version, &file), reply(&file))), Came::Ready(version));
    assert!(game.plugin().len() > 1_000_000 && is_dll(&game.plugin()));
    game.kept();
}

#[test]
fn the_same_and_an_older_release_are_left_where_they_are() {
    for version in [VERSION, "0.0.9"] {
        let game = Game::new(&format!("not-newer-{version}"));
        let file = packed(&dll(version));
        let hub = github(version, &answer(version, &file), reply(&file));
        assert_eq!(game.look(&hub), Came::Newest);
        assert_eq!(held(&hub.asked).len(), 1, "the file is not fetched");
        game.untouched();
    }
}

#[test]
fn what_does_not_fit_what_github_says_is_not_taken() {
    let version = later();
    let good = packed(&dll(&version));
    let mut other = good.clone();
    other[40] ^= 1;
    let half = Reply { says: Some(good.len()), ..reply(&good[..good.len() / 2]) };
    let with = |name: &str, value: Value| {
        let mut said = answer(&version, &good);
        said["assets"][1][name] = value;
        said
    };
    let without = |name: &str| {
        let mut said = answer(&version, &good);
        said["assets"][1].as_object_mut().unwrap().remove(name);
        said
    };
    let of = |file: &[u8]| (answer(&version, file), reply(file));
    let cases: Vec<(&str, (Value, Reply), &str)> = vec![
        ("wrong hash", (answer(&version, &good), reply(&other)), "SHA-256"),
        ("missing hash", (without("digest"), reply(&good)), "no SHA-256"),
        ("empty hash", (with("digest", Value::Null), reply(&good)), "no SHA-256"),
        ("another kind of hash", (with("digest", json!("md5:00")), reply(&good)), "no SHA-256"),
        ("cut off", (answer(&version, &good), half), "did not come"),
        ("shorter than said", (answer(&version, &good), reply(&good[..100])), "bytes came"),
        ("longer than said", (with("size", json!(50)), reply(&good)), "did not come"),
        ("too large", (with("size", json!(ZIP_MOST + 1)), reply(&good)), "size"),
        ("elsewhere", (with("browser_download_url", json!("https://example.com/auxvi.zip")), reply(&good)), "own address"),
        ("no zip", (with("name", json!("other.zip")), reply(&good)), "has no auxvi-"),
        ("a broken zip", of(b"PK\x03\x04 this is no zip"), "no whole plugin"),
        ("a zip cut before it was hashed", of(&good[..good.len() - 30]), "no whole plugin"),
        ("no plugin in it", of(&zip(&[("readme.txt", b"hello")])), "no whole plugin"),
        ("a plugin with another path", of(&zip(&[("../plugins/spotify_radio.asi", &dll(&version))])), "no whole plugin"),
        ("two plugins", of(&zip(&[(IN_ZIP, &dll(&version)), (IN_ZIP, &dll(&version))])), "no whole plugin"),
        ("no DLL", of(&packed(b"MZ and nothing more")), "no DLL"),
        ("half a DLL", of(&packed(&dll(&version)[..900])), "no DLL"),
        ("another version's plugin", of(&packed(&dll("0.0.9"))), "does not say"),
    ];
    for (name, (said, file), why) in cases {
        let game = Game::new(&name.replace(' ', "-"));
        let came = game.look(&github(&version, &said, file));
        assert!(matches!(&came, Came::Not(said) if said.contains(why)), "{name}: {came:?}");
        game.untouched();
    }
}

#[test]
fn an_answer_that_is_none_changes_nothing() {
    let version = later();
    let file = packed(&dll(&version));
    let mut early = answer(&version, &file);
    early["prerelease"] = json!(true);
    let mut unnamed = answer(&version, &file);
    unnamed["tag_name"] = json!("nightly");
    for (name, said, why) in [("early", early, "not a finished"), ("unnamed", unnamed, "not a version"), ("nothing", json!({}), "names no release")] {
        let game = Game::new(name);
        not(&game.look(&github(&version, &said, reply(&file))), why);
        game.untouched();
    }
    // Asked too often, and led to where GitHub keeps nothing.
    let game = Game::new("refused");
    let latest = format!("/api/repos/{OWNER}/releases/latest");
    not(&game.look(&hub(vec![(latest.clone(), Reply { status: "403 Forbidden", ..reply(b"") })])), "did not answer");
    let astray = |to: &str| Reply { status: "302 Found", leads_to: Some(to.into()), ..reply(b"") };
    for to in ["https://example.com/x", "http://store.githubusercontent.com/x", "https://store.githubusercontent.com.example.com/x", "https://github.com/ada/other"] {
        let hub = hub(vec![(latest.clone(), astray(to))]);
        not(&game.look(&hub), "is not GitHub's");
        assert_eq!(held(&hub.asked).len(), 1);
    }
    // No one there at all.
    let nobody = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
    not(&game.look(&Hub { web: Web { local: Some(format!("http://{nobody}")), ..Web::new() }, asked: Arc::default() }), "did not answer");
    game.untouched();
}

#[test]
fn switched_off_nothing_is_asked_and_switched_off_meanwhile_nothing_is_changed() {
    let (game, version) = (Game::new("off"), later());
    let file = packed(&dll(&version));
    let hub = github(&version, &answer(&version, &file), reply(&file));
    not(&look(&hub.web, OWNER, &game.place(), &|| false), "switched off");
    assert!(held(&hub.asked).is_empty());
    for asks in 1..3 {
        let left = std::cell::Cell::new(asks);
        not(&look(&hub.web, OWNER, &game.place(), &|| left.replace(left.get() - 1) > 0), "switched off");
        game.untouched();
    }
    // When it is time: once, after the game was played for a while, and never while it is off.
    let (updates, start) = (Updates::default(), Instant::now());
    assert!(!updates.due(true, start) && !updates.due(true, start + AFTER / 2));
    assert!(!updates.due(false, start + AFTER * 2) && !updates.due(false, start + AFTER * 9));
    assert!(updates.due(true, start + AFTER * 10) && !updates.due(true, start + AFTER * 20));
    // A build from the source is its builder's.
    assert_eq!(possible(), REPO.is_some());
}

#[test]
fn a_folder_that_cannot_be_written_to_is_left_before_anything_is_asked() {
    let (game, version) = (Game::new("locked"), later());
    let file = packed(&dll(&version));
    let hub = github(&version, &answer(&version, &file), reply(&file));
    let rights = |how: &[&str]| assert!(std::process::Command::new("icacls").arg(game.0.join("plugins")).args(how).output().unwrap().status.success());
    rights(&["/deny", WRITING]);
    let came = game.look(&hub);
    rights(&["/remove:d", "*S-1-1-0"]);
    not(&came, "cannot be written to");
    assert!(held(&hub.asked).is_empty());
    game.untouched();
}

#[test]
fn a_mod_managers_files_are_its_own() {
    let version = later();
    let file = packed(&dll(&version));
    let hub = github(&version, &answer(&version, &file), reply(&file));
    let game = Game::new("linked");
    let kept = game.0.join("staged.asi");
    std::fs::hard_link(game.place().plugin, &kept).unwrap();
    not(&game.look(&hub), "a mod manager's");
    game.untouched();
    let vice = Game::new("ViceMods");
    let place = Place { plugin: vice.0.join("ViceMods/vise/plugins/spotify_radio.asi"), data: vice.place().data };
    not(&look(&hub.web, OWNER, &place, &|| true), "Vice Mods VI");
    assert!(held(&hub.asked).is_empty());
}

#[test]
fn the_file_of_a_loaded_plugin_is_replaced_both_ways_and_an_unfinished_change_is_taken_back() {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn LoadLibraryW(name: *const u16) -> *mut c_void;
        fn FreeLibrary(library: *mut c_void) -> i32;
    }
    let real = std::fs::read(r"C:\Windows\System32\version.dll").unwrap();
    assert!(is_dll(&real));
    let version = later();
    let file = packed(&dll(&version));
    let game = Game::new("loaded");
    let place = game.place();
    std::fs::write(&place.plugin, &real).unwrap();
    let library = unsafe { LoadLibraryW(wide(&place.plugin).as_ptr()) };
    assert!(!library.is_null());
    // As it is in the game: it cannot be written to, nor another file be moved over it.
    let next = game.0.join("next.bin");
    std::fs::write(&next, "new").unwrap();
    assert!(std::fs::write(&place.plugin, "x").is_err() && std::fs::rename(&next, &place.plugin).is_err());
    // One step that cannot be finished is not begun.
    let old = game.0.join("old.bin");
    assert!(!at_once(&[(&place.plugin, &old), (&game.0.join("missing.bin"), &place.plugin)]));
    assert!(game.plugin() == real && !old.exists());
    // The other way: its second half fails, and the first is taken back.
    assert!(one_by_one(&place.plugin, &old, &game.0.join("missing.bin")).is_err());
    assert!(game.plugin() == real && !old.exists());
    assert_eq!(one_by_one(&place.plugin, &old, &next), Ok(()));
    assert_eq!((game.plugin(), std::fs::read(&old).unwrap() == real), (b"new".to_vec(), true));
    std::fs::rename(&place.plugin, &next).unwrap();
    assert!(at_once(&[(&old, &place.plugin)]));
    // And the whole way.
    assert_eq!(game.look(&github(&version, &answer(&version, &file), reply(&file))), Came::Ready(version.clone()));
    assert_eq!(game.plugin(), dll(&version));
    assert!(std::fs::read(place.folder().join(format!("auxvi-{VERSION}.bin"))).unwrap() == real);
    unsafe { FreeLibrary(library) };
}

#[test]
fn the_set_up_program_still_knows_what_is_there() {
    let version = later();
    let file = packed(&dll(&version));
    let hub = github(&version, &answer(&version, &file), reply(&file));
    // As the set-up program lists it.
    let game = Game::new("listed");
    let data = game.place().data;
    let list = json!({ "app": "D:\\Game", "version": VERSION, "disclaimer_accepted": true, "files": [{ "path": "xinput1_4.dll", "sha256": "aa" }, { "path": "plugins/spotify_radio.asi", "sha256": "bb", "backup": "x" }] });
    std::fs::write(data.join(LIST), list.to_string()).unwrap();
    std::fs::write(data.join(NOTES), "AuxVI 0.1.0\r\nrest").unwrap();
    assert_eq!(game.look(&hub), Came::Ready(version.clone()));
    let now: Value = serde_json::from_str(&std::fs::read_to_string(data.join(LIST)).unwrap()).unwrap();
    assert_eq!(now, json!({ "app": "D:\\Game", "version": version, "disclaimer_accepted": true, "files": [{ "path": "xinput1_4.dll", "sha256": "aa" }, { "path": "plugins/spotify_radio.asi", "sha256": sum(&dll(&version)), "backup": "x" }] }));
    assert_eq!(std::fs::read_to_string(data.join(NOTES)).unwrap(), "AuxVI 0.1.0\r\nrest");
    // Unpacked by hand there is no list, only the text.
    let game = Game::new("unpacked");
    let notes = game.place().data.join(NOTES);
    std::fs::write(&notes, "AuxVI 0.1.0\r\nhttps://x\r\n").unwrap();
    assert_eq!(game.look(&hub), Came::Ready(version.clone()));
    assert_eq!(std::fs::read_to_string(&notes).unwrap(), format!("AuxVI {version}\r\nhttps://x\r\n"));
}

#[test]
fn versions_are_numbers_and_addresses_are_githubs() {
    assert_eq!((numbers("v0.9.1"), numbers("0.10.0"), numbers("12.0.3")), (Some([0, 9, 1]), Some([0, 10, 0]), Some([12, 0, 3])));
    assert!(numbers("0.10.0") > numbers("0.9.9") && numbers("1.0.0") > numbers("0.99.99"));
    for text in ["", "v", "0.9", "0.9.1.2", "0.9.1-rc1", "0.9.+1", "vv0.9.1", "0..1", "0.9.1 ", "0.9.99999999999999999999"] {
        assert_eq!(numbers(text), None, "{text}");
    }
    assert!(may_ask("https://api.github.com/repos/a/b/releases/latest", false) && may_ask("https://github.com/a/b/releases/download/v1/x", false) && may_ask("https://release-assets.githubusercontent.com/x?y", true));
    for (address, led) in [("http://api.github.com/x", false), ("https://api.github.com.example.com/x", false), ("https://release-assets.githubusercontent.com/x", false), ("https://github.com/x", true), ("https://example.com/.githubusercontent.com", true), ("https://example.com?.githubusercontent.com", true), ("https://me@x.githubusercontent.com/", true), ("https://example.com\\.githubusercontent.com/", true)] {
        assert!(!may_ask(address, led), "{address}");
    }
    let ready = Updates { ready: Mutex::new(Some("0.9.1".into())), ..Updates::default() };
    assert_eq!((ready.take_news().as_deref(), ready.take_news()), (Some("AuxVI 0.9.1 is ready: it starts with the next launch"), None));
    assert!(ready.ready().is_some() && Updates::default().ready().is_none());
}

#[test]
fn an_install_of_aviarys_is_left_to_it_and_any_other_is_not() {
    let folder = std::env::temp_dir().join(format!("radio-aviary-{}", std::process::id()));
    let put = |name: &str, text: &str| {
        let file = folder.join(name);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    };
    let (theirs, other) = (Path::new(r"D:\Games\VI One\bin\plugins\spotify_radio.asi"), Path::new(r"D:\Games\VI Two\plugins\spotify_radio.asi"));
    assert!(!of_aviary(&folder, theirs), "no aVIary here");
    put("config.json", r#"{"installs": [{"id": "one", "folder": "D:\\Games\\VI One"}, {"id": "two", "folder": "D:/Games/VI Two/"}]}"#);
    assert!(!of_aviary(&folder, theirs), "it placed nothing yet");
    put("state/one.json", r#"{"files": {"{exe}/plugins/spotify_radio.asi": {"sha256": "00"}}}"#);
    put("state/two.json", r#"{"files": [{"path": "{exe}/plugins/another.asi"}]}"#);
    assert!(of_aviary(&folder, theirs) && !of_aviary(&folder, other));
    // Another folder that only begins alike, the installs by their id, and a spoilt file.
    assert!(!of_aviary(&folder, Path::new(r"D:\Games\VI One More\plugins\spotify_radio.asi")));
    put("config.json", r#"{"installs": {"one": {"path": "D:/Games/VI One"}}}"#);
    assert!(of_aviary(&folder, theirs) && !of_aviary(&folder, other));
    put("config.json", "{");
    assert!(!of_aviary(&folder, theirs));
    let _ = std::fs::remove_dir_all(&folder);
}
