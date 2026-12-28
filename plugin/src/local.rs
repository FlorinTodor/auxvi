//! The listener's own music files on a station of their own: a folder of theirs is read, each folder in it that
//! holds songs is a playlist, each album their tags name an album, and the songs are decoded here and played in
//! order or shuffled. No account and no network. It plays only while the listener's own radio asks for it.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::{MetadataOptions, MetadataRevision, StandardTagKey};
use symphonia::core::probe::Hint;

use crate::audio::{CHANNELS, RATE};
use crate::decoder::Decoder;
use crate::modes::{Modes, Repeat};
use crate::paint::{Canvas, Color};
use crate::remote::{Needs, View};
use crate::setup::Row;
use crate::soloist::{App, Now};
use crate::webapi::Entry;

pub const STATION: &str = "My music";
/// What a cover of ours is asked for by: this, then the file it is in (a picture, or a song that carries one).
pub const COVER: &str = "local-cover:";
const TRACK: &str = "local:track:";
const PLAYLIST: &str = "local:playlist:";
const ALBUM: &str = "local:album:";
const ON_PC: &str = "On this PC";
const ALL: &str = "local:playlist:all";
const KINDS: [&str; 7] = ["mp3", "flac", "wav", "ogg", "oga", "m4a", "aac"];
const PICTURES: [&str; 8] = ["cover.jpg", "folder.jpg", "front.jpg", "cover.png", "folder.png", "front.png", "cover.jpeg", "folder.jpeg"];
const SONGS_MOST: usize = 20_000;
const DEEPEST: usize = 8;
const STATE: &str = "my-music.txt";
const FOLDER: &str = "my-music-folder.txt";
/// What the songs say of themselves, kept from one start to the next: reading it out of the files takes minutes for many.
const NAMES: &str = "my-music-names.txt";
const NAMES_KIND: &str = "names 1";
pub const COPY_FIRST: &str = "Copy your music folder's path in Windows first (Shift + right click, Copy as path), then press this again";

/// How loud `path` has to be made to sound like Spotify's songs beside it.
fn level(path: &Path) -> f32 {
    let Some(length) = Decoder::open(path, 0).map(|decoder| decoder.length()) else {
        return 1.0;
    };
    crate::even::file_level(length, |from, frames| {
        let (mut decoder, mut samples) = (Decoder::open(path, from)?, Vec::new());
        while samples.len() < frames * CHANNELS {
            samples.extend(decoder.next()?);
        }
        Some(samples)
    })
}

/// Decoded ahead of the game.
const AHEAD: usize = RATE as usize * 3 / 4;
const BUSY: Duration = Duration::from_millis(8);
const IDLE: Duration = Duration::from_millis(200);
const LISTENING: Duration = Duration::from_millis(400);
const RESTART_AFTER: f64 = 4.0;
const SAVE_EVERY: Duration = Duration::from_secs(5);
const VOLUME_STEP: u32 = 8;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Song {
    pub path: PathBuf,
    pub title: String,
    pub by: String,
    pub album: String,
    pub seconds: f64,
    /// Its place on its album.
    pub number: u32,
    pub cover: String,
}

/// A playlist (a folder) or an album: its songs by their numbers.
#[derive(Debug, Clone, PartialEq)]
struct Group {
    uri: String,
    title: String,
    by: String,
    cover: String,
    songs: Vec<usize>,
}

#[derive(Debug, Default)]
pub struct Shelf {
    songs: Vec<Song>,
    folders: Vec<Group>,
    albums: Vec<Group>,
}

fn is_song(path: &Path) -> bool {
    path.extension().and_then(|kind| kind.to_str()).is_some_and(|kind| KINDS.contains(&kind.to_ascii_lowercase().as_str()))
}

fn name(path: &Path) -> String {
    path.file_stem().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default()
}

fn name_of(folder: &Path) -> String {
    folder.file_name().map_or_else(|| folder.display().to_string(), |name| name.to_string_lossy().into_owned())
}

/// The station's sign: a note on a disc.
pub fn draw_sign(canvas: &mut Canvas, x: f32, y: f32, size: f32) {
    const DISC: Color = [255, 176, 46, 255];
    const NOTE: Color = [18, 18, 18, 255];
    canvas.circle(x + size * 0.5, y + size * 0.5, size * 0.49, DISC);
    let bar = |canvas: &mut Canvas, [bx, by, w, h]: [f32; 4]| canvas.fill([(x + size * bx).round() as i32, (y + size * by).round() as i32, (size * w).round().max(1.0) as i32, (size * h).round().max(1.0) as i32], NOTE);
    bar(canvas, [0.385, 0.27, 0.05, 0.42]);
    bar(canvas, [0.645, 0.27, 0.05, 0.36]);
    bar(canvas, [0.385, 0.27, 0.31, 0.1]);
    canvas.circle(x + size * 0.345, y + size * 0.69, size * 0.09, NOTE);
    canvas.circle(x + size * 0.605, y + size * 0.63, size * 0.09, NOTE);
}

/// The station's tile on the radio menu, as a PNG.
pub fn tile() -> Option<Vec<u8>> {
    const SIDE: u32 = crate::logo::SIZE;
    // Drawn large and made small: smooth edges.
    let mut canvas = Canvas::new(SIDE * 4, SIDE * 4);
    let side = SIDE as f32 * 4.0;
    canvas.fill([0, 0, side as i32, side as i32], [16, 16, 16, 255]);
    draw_sign(&mut canvas, side * 0.14, side * 0.14, side * 0.72);
    let large = image::RgbaImage::from_raw(canvas.width, canvas.height, canvas.pixels)?;
    let small = image::imageops::resize(&large, SIDE, SIDE, image::imageops::FilterType::Triangle);
    let mut png = std::io::Cursor::new(Vec::new());
    small.write_to(&mut png, image::ImageFormat::Png).ok()?;
    Some(png.into_inner())
}

fn probe(path: &Path) -> Option<symphonia::core::probe::ProbeResult> {
    let stream = MediaSourceStream::new(Box::new(std::fs::File::open(path).ok()?), Default::default());
    let mut hint = Hint::new();
    if let Some(kind) = path.extension().and_then(|kind| kind.to_str()) {
        hint.with_extension(&kind.to_ascii_lowercase());
    }
    symphonia::default::get_probe().format(&hint, stream, &FormatOptions::default(), &MetadataOptions::default()).ok()
}

/// What the file says of itself, from its head and from before it: both are looked at.
fn revisions<T>(probed: &mut symphonia::core::probe::ProbeResult, mut look: impl FnMut(&MetadataRevision) -> Option<T>) -> Option<T> {
    if let Some(found) = probed.format.metadata().current().and_then(&mut look) {
        return Some(found);
    }
    probed.metadata.get().as_ref().and_then(|metadata| metadata.current()).and_then(look)
}

/// What a song file says of itself.
#[derive(Debug, Clone, PartialEq, Default)]
struct Tags {
    title: String,
    by: String,
    album: String,
    seconds: f64,
    number: u32,
    /// Whether it carries a picture.
    pictured: bool,
}

/// None when it is no song this can play.
fn read(path: &Path) -> Option<Tags> {
    let mut probed = probe(path)?;
    let track = probed.format.default_track()?;
    let rate = f64::from(track.codec_params.sample_rate.filter(|rate| *rate > 0)?);
    let seconds = track.codec_params.n_frames.map_or(0.0, |frames| frames as f64 / rate);
    let mut tag = |key: StandardTagKey| revisions(&mut probed, |tags| tags.tags().iter().find(|tag| tag.std_key == Some(key)).map(|tag| tag.value.to_string().replace(char::is_control, "").trim().to_string())).filter(|text| !text.is_empty());
    let title = tag(StandardTagKey::TrackTitle).unwrap_or_default();
    let by = tag(StandardTagKey::Artist).or_else(|| tag(StandardTagKey::AlbumArtist)).unwrap_or_default();
    let album = tag(StandardTagKey::Album).unwrap_or_default();
    let number = tag(StandardTagKey::TrackNumber).and_then(|text| text.split('/').next().and_then(|first| first.trim().parse().ok())).unwrap_or(0);
    let pictured = revisions(&mut probed, |tags| (!tags.visuals().is_empty()).then_some(())).is_some();
    Some(Tags { title, by, album, seconds, number, pictured })
}

/// Per file, by its path: its size and time when it was read, and what it said (None: no song).
type Names = HashMap<PathBuf, ([u64; 2], Option<Tags>)>;

fn names_of(text: &str) -> Names {
    let mut lines = text.lines();
    if lines.next() != Some(NAMES_KIND) {
        return Names::new();
    }
    lines.filter_map(|line| {
        let parts: Vec<&str> = line.split('\t').collect();
        let stamp = [parts.get(1)?.parse().ok()?, parts.get(2)?.parse().ok()?];
        let tags = match parts[3..] {
            [] => None,
            [seconds, number, pictured, title, by, album] => Some(Tags { title: title.into(), by: by.into(), album: album.into(), seconds: seconds.parse().ok()?, number: number.parse().ok()?, pictured: pictured == "1" }),
            _ => return None,
        };
        Some((PathBuf::from(parts[0]), (stamp, tags)))
    }).collect()
}

fn names_text(names: &Names, found: &[Found]) -> String {
    let mut text = format!("{NAMES_KIND}\n");
    for (path, (stamp, tags)) in found.iter().filter_map(|file| Some((file.path.to_str()?, names.get(&file.path)?))) {
        text += &format!("{path}\t{}\t{}", stamp[0], stamp[1]);
        if let Some(tags) = tags {
            text += &format!("\t{}\t{}\t{}\t{}\t{}\t{}", tags.seconds, tags.number, u8::from(tags.pictured), tags.title, tags.by, tags.album);
        }
        text.push('\n');
    }
    text
}

/// The picture a cover of ours is: the file's own bytes, or what the song carries.
pub fn cover(url: &str) -> Option<Vec<u8>> {
    let path = Path::new(url.strip_prefix(COVER)?);
    if !is_song(path) {
        return std::fs::read(path).ok();
    }
    revisions(&mut probe(path)?, |tags| tags.visuals().first().map(|visual| visual.data.to_vec()))
}

/// A song file: its size and time, and the picture that lies beside it.
struct Found {
    path: PathBuf,
    stamp: [u64; 2],
    beside: Option<PathBuf>,
}

impl Found {
    /// The song it is, by what is known of it; before that by the file's own name.
    fn song(&self, tags: Option<&Tags>) -> Song {
        let tags = tags.cloned().unwrap_or_default();
        let picture = if tags.pictured { Some(&self.path) } else { self.beside.as_ref() };
        let title = if tags.title.is_empty() { name(&self.path) } else { tags.title };
        Song { path: self.path.clone(), title, by: tags.by, album: tags.album, seconds: tags.seconds, number: tags.number, cover: picture.map(|file| format!("{COVER}{}", file.display())).unwrap_or_default() }
    }
}

/// Song files under `folder`, folder by folder, each in the order of its names. No file is opened.
fn files(folder: &Path, deep: usize, found: &mut Vec<Found>) {
    let Ok(inside) = std::fs::read_dir(folder) else {
        return;
    };
    let (mut folders, mut songs, mut pictures) = (Vec::new(), Vec::new(), Vec::new());
    for entry in inside.flatten() {
        let path = entry.path();
        let kind = entry.file_type();
        if kind.as_ref().is_ok_and(|kind| kind.is_dir()) || (kind.is_ok_and(|kind| kind.is_symlink()) && path.is_dir()) {
            folders.push(path);
        } else if is_song(&path) {
            let stamp = entry.metadata().map_or([0; 2], |about| [about.len(), about.modified().ok().and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |at| at.as_millis() as u64)]);
            songs.push((path, stamp));
        } else {
            pictures.push(path);
        }
    }
    let low = |path: &Path| path.to_string_lossy().to_lowercase();
    folders.sort_by_key(|path| low(path));
    songs.sort_by_key(|(path, _)| low(path));
    let named = |path: &PathBuf, wanted: &str| path.file_name().is_some_and(|name| name.to_string_lossy().eq_ignore_ascii_case(wanted));
    let beside = PICTURES.iter().find_map(|wanted| pictures.iter().find(|path| named(path, wanted))).cloned();
    let room = SONGS_MOST.saturating_sub(found.len());
    found.extend(songs.into_iter().take(room).map(|(path, stamp)| Found { path, stamp, beside: beside.clone() }));
    if deep < DEEPEST {
        folders.iter().for_each(|inner| files(inner, deep + 1, found));
    }
}

/// Stays the same from one start to the next.
fn mark(text: &str) -> String {
    let sum = text.to_lowercase().bytes().fold(0xcbf2_9ce4_8422_2325u64, |sum, byte| (sum ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3));
    format!("{sum:016x}")
}

impl Shelf {
    fn of(folder: &Path, songs: Vec<Song>) -> Shelf {
        let picture = |members: &[usize]| members.iter().map(|at| songs[*at].cover.clone()).find(|cover| !cover.is_empty()).unwrap_or_default();
        let mut by_folder: BTreeMap<String, Vec<usize>> = BTreeMap::new();
        let mut by_album: BTreeMap<String, Vec<usize>> = BTreeMap::new();
        for (at, song) in songs.iter().enumerate() {
            let inner = song.path.parent().and_then(|parent| parent.strip_prefix(folder).ok()).map(|inner| inner.to_string_lossy().into_owned()).unwrap_or_default();
            // Songs that lie in the folder itself are in "All songs".
            if !inner.is_empty() {
                by_folder.entry(inner).or_default().push(at);
            }
            if !song.album.is_empty() {
                by_album.entry(song.album.to_lowercase()).or_default().push(at);
            }
        }
        let all: Vec<usize> = (0..songs.len()).collect();
        let mut folders = Vec::new();
        if !all.is_empty() {
            folders.push(Group { uri: ALL.into(), title: "All songs".into(), by: ON_PC.into(), cover: picture(&all), songs: all });
        }
        folders.extend(by_folder.into_iter().map(|(inner, members)| {
            let title = Path::new(&inner).file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
            Group { uri: format!("{PLAYLIST}{}", mark(&inner)), title, by: ON_PC.into(), cover: picture(&members), songs: members }
        }));
        let albums = by_album.into_iter().map(|(key, mut members)| {
            members.sort_by_key(|at| songs[*at].number);
            let first = &songs[members[0]];
            let one = members.iter().all(|at| songs[*at].by == first.by);
            Group { uri: format!("{ALBUM}{}", mark(&key)), title: first.album.clone(), by: if one { first.by.clone() } else { "Various artists".into() }, cover: picture(&members), songs: members }
        }).collect();
        Shelf { songs, folders, albums }
    }

    fn entry(group: &Group) -> Entry {
        Entry { title: group.title.clone(), by: group.by.clone(), uri: group.uri.clone(), image: group.cover.clone(), thumb: group.cover.clone(), count: group.songs.len() as u64, ..Entry::default() }
    }

    fn song(&self, at: usize) -> Entry {
        let song = &self.songs[at];
        Entry { title: song.title.clone(), by: song.by.clone(), uri: format!("{TRACK}{at}"), image: song.cover.clone(), thumb: song.cover.clone(), seconds: song.seconds, ..Entry::default() }
    }

    fn group(&self, uri: &str) -> Option<&Group> {
        self.folders.iter().chain(&self.albums).find(|group| group.uri == uri)
    }
}

/// What the panel's view of the player was put together from.
type ViewOf = (u64, bool, Repeat, usize, u32);

static CHOSEN: AtomicBool = AtomicBool::new(false);

/// The panel is this station's.
pub fn chosen() -> bool {
    CHOSEN.load(Ordering::Relaxed)
}

pub fn choose(on: bool) {
    CHOSEN.store(on, Ordering::Relaxed);
}

struct Piece {
    samples: Vec<i16>,
    taken: usize,
}

struct Inner {
    shelf: Arc<Shelf>,
    /// Being read for the first time, or again.
    reading: bool,
    /// What the songs are called is still being read out of their files; they can be played.
    unnamed: bool,
    /// The list that plays, as it stands in its folder, and the order it is played in; `at` counts in `order`.
    list: Vec<usize>,
    uri: String,
    order: Vec<usize>,
    at: usize,
    /// Songs to come before the list goes on; and the one of them that plays.
    next: VecDeque<usize>,
    between: Option<usize>,
    shuffle: bool,
    repeat: Repeat,
    paused: bool,
    volume: u32,
    /// Goes up when what is decoded is no longer wanted.
    generation: u64,
    from: u64,
    heard: u64,
    length: u64,
    pieces: VecDeque<Piece>,
    queued: usize,
    ended: bool,
    /// Songs in a row that could not be opened.
    broken: usize,
    asked_at: Option<Instant>,
    sounds: bool,
}

pub struct Local {
    folder: Mutex<PathBuf>,
    /// Where a folder the listener chose in the game is noted.
    note: PathBuf,
    view: Mutex<(ViewOf, Arc<View>)>,
    state: PathBuf,
    names: PathBuf,
    inner: Mutex<Inner>,
    thread: OnceLock<std::thread::Thread>,
    /// Goes up when the lists were read anew.
    version: AtomicU32,
    again: AtomicBool,
    log: fn(&str),
}

/// `list` in an order of chance, by `random`.
fn mix(list: &mut [usize], mut random: impl FnMut() -> u32) {
    for at in (1..list.len()).rev() {
        list.swap(at, random() as usize % (at + 1));
    }
}

fn chance() -> u32 {
    let mut bytes = [0; 4];
    let _ = getrandom::fill(&mut bytes);
    u32::from_le_bytes(bytes)
}

impl Inner {
    fn song(&self) -> Option<usize> {
        self.between.or_else(|| self.order.get(self.at).copied())
    }

    fn restart(&mut self, frame: u64) {
        self.pieces.clear();
        (self.queued, self.from, self.heard, self.ended) = (0, frame, frame, false);
        self.generation += 1;
    }

    fn begin(&mut self) {
        self.length = 0;
        self.restart(0);
    }

    /// The order of the list, with `song` as the one that plays.
    fn arrange(&mut self, song: Option<usize>) {
        self.order = self.list.clone();
        if self.shuffle {
            mix(&mut self.order, chance);
            if let Some(at) = song.and_then(|song| self.order.iter().position(|known| *known == song)) {
                self.order.swap(0, at);
            }
            self.at = 0;
        } else {
            self.at = song.and_then(|song| self.order.iter().position(|known| *known == song)).unwrap_or(0);
        }
    }

    /// On to the next song. `asked`: the listener wants another one, also when one is repeated.
    fn forward(&mut self, asked: bool) {
        if !asked && self.repeat == Repeat::One {
            return self.restart(0);
        }
        self.between = None;
        if let Some(song) = self.next.pop_front() {
            self.between = Some(song);
        } else if self.at + 1 < self.order.len() {
            self.at += 1;
        } else {
            // Around again; a list that is not repeated stands still at its first song.
            if self.shuffle {
                self.arrange(None);
            }
            self.at = 0;
            self.paused |= !asked && self.repeat == Repeat::Off;
        }
        self.begin();
    }

    fn back(&mut self) {
        if self.heard as f64 / RATE as f64 > RESTART_AFTER || (self.between.is_none() && self.at == 0) {
            return self.restart(0);
        }
        if self.between.take().is_none() {
            self.at -= 1;
        }
        self.begin();
    }
}

impl Local {
    pub fn new(folder: PathBuf, data: &Path, log: fn(&str)) -> Local {
        let inner = Inner { shelf: Arc::default(), reading: true, unnamed: false, list: Vec::new(), uri: String::new(), order: Vec::new(), at: 0, next: VecDeque::new(), between: None, shuffle: false, repeat: Repeat::All, paused: true, volume: 100, generation: 1, from: 0, heard: 0, length: 0, pieces: VecDeque::new(), queued: 0, ended: false, broken: 0, asked_at: None, sounds: false };
        let note = data.join(FOLDER);
        let folder = std::fs::read_to_string(&note).ok().map(|text| PathBuf::from(text.trim())).filter(|chosen| !chosen.as_os_str().is_empty()).unwrap_or(folder);
        let view = Mutex::new(((0, false, Repeat::Off, 0, 0), Arc::default()));
        Local { folder: Mutex::new(folder), note, view, state: data.join(STATE), names: data.join(NAMES), inner: Mutex::new(inner), thread: OnceLock::new(), version: AtomicU32::new(0), again: AtomicBool::new(true), log }
    }

    fn inner(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn wake(&self) {
        if let Some(thread) = self.thread.get() {
            thread.unpark();
        }
    }

    pub fn folder(&self) -> PathBuf {
        self.folder.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).clone()
    }

    /// The folder whose path was copied is the music from now on. Gives what to tell the listener.
    pub fn take_folder(&self, copied: Option<&str>) -> String {
        let folder = PathBuf::from(copied.unwrap_or_default().trim().trim_matches('"'));
        if !folder.is_absolute() || !folder.is_dir() {
            return COPY_FIRST.to_string();
        }
        let said = format!("Reading {}", folder.display());
        let _ = std::fs::write(&self.note, folder.to_string_lossy().as_bytes());
        *self.folder.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = folder;
        self.read_again();
        said
    }

    /// The two first rows of the Settings page on this station.
    pub fn rows(&self, take: &str) -> [Row; 2] {
        let count = self.count();
        let unnamed = self.inner().unnamed;
        let state = match count {
            Some(many) if unnamed => format!("{many} song{}, reading names", if many == 1 { "" } else { "s" }),
            None => "Reading".to_string(),
            Some(1) => "1 song".to_string(),
            Some(many) => format!("{many} songs"),
        };
        [
            Row { title: "Music folder", state: name_of(&self.folder()), about: format!("Copy another folder's path in Windows, then {take} uses it. Each folder in it is a playlist."), good: true },
            Row { title: "Songs", state, about: format!("MP3, FLAC, WAV, OGG and M4A. {take} looks through the folder again."), good: count != Some(0) },
        ]
    }

    /// Shuffle, repeat and what comes next, for the panel.
    pub fn view(&self) -> Arc<View> {
        let of = {
            let inner = self.inner();
            (inner.generation, inner.shuffle, inner.repeat, inner.next.len(), self.version())
        };
        let mut view = self.view.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if view.0 != of || view.1.version == 0 {
            let car = crate::devices::Device { id: "car".into(), name: "This car".into(), kind: "Speaker".into(), active: true, restricted: false, ours: true };
            let version = view.1.version.wrapping_add(1).max(1);
            *view = (of, Arc::new(View { version, modes: Some(self.modes()), needs: Needs::Nothing, queue: self.coming(12), queue_known: true, devices: vec![car], devices_known: true, elsewhere: None }));
        }
        view.1.clone()
    }

    pub fn version(&self) -> u32 {
        self.version.load(Ordering::Relaxed)
    }

    /// How many songs there are; None while they are still being read.
    pub fn count(&self) -> Option<usize> {
        let inner = self.inner();
        (!inner.reading).then_some(inner.shelf.songs.len())
    }

    /// The folder is looked through again.
    pub fn read_again(&self) {
        self.inner().reading = true;
        self.again.store(true, Ordering::SeqCst);
        self.wake();
    }

    pub fn playlists(&self) -> Vec<Entry> {
        self.inner().shelf.folders.iter().map(Shelf::entry).collect()
    }

    pub fn albums(&self) -> Vec<Entry> {
        self.inner().shelf.albums.iter().map(Shelf::entry).collect()
    }

    pub fn tracks(&self, uri: &str) -> Vec<Entry> {
        let shelf = self.inner().shelf.clone();
        shelf.group(uri).map(|group| group.songs.iter().map(|at| shelf.song(*at)).collect()).unwrap_or_default()
    }

    /// The game wants `out.len() / 2` frames now. Never waits: what is not ready is silence.
    pub fn fill(&self, out: &mut [i16], own: bool) {
        out.fill(0);
        // Another car on the station does not move the listener's song on.
        if !own {
            return;
        }
        let mut inner = self.inner();
        inner.asked_at = Some(Instant::now());
        let mut written = 0;
        while !inner.paused && written < out.len() {
            let Some(piece) = inner.pieces.front_mut() else {
                break;
            };
            let count = (piece.samples.len() - piece.taken).min(out.len() - written);
            out[written..written + count].copy_from_slice(&piece.samples[piece.taken..piece.taken + count]);
            piece.taken += count;
            written += count;
            if piece.taken == piece.samples.len() {
                inner.pieces.pop_front();
            }
        }
        inner.queued -= written / CHANNELS;
        inner.heard += (written / CHANNELS) as u64;
        inner.sounds = written > 0;
        if inner.volume < 100 {
            let gain = (inner.volume as f32 / 100.0).powi(2);
            out[..written].iter_mut().for_each(|sample| *sample = (f32::from(*sample) * gain) as i16);
        }
        drop(inner);
        self.wake();
    }

    pub fn now(&self) -> Now {
        let inner = self.inner();
        let heard = inner.asked_at.is_some_and(|at| at.elapsed() < LISTENING);
        let Some(at) = inner.song().filter(|at| *at < inner.shelf.songs.len()) else {
            return Now { paused: true, volume: inner.volume, shuffle: inner.shuffle, heard, ready: true, app: App::NotUsed, ..Now::default() };
        };
        let song = &inner.shelf.songs[at];
        let length = if inner.length != 0 { inner.length as f64 / RATE as f64 } else { song.seconds };
        Now { uri: format!("{TRACK}{at}"), title: song.title.clone(), by: song.by.clone(), episode: false, seconds: inner.heard as f64 / RATE as f64, length, paused: inner.paused, shuffle: inner.shuffle, volume: inner.volume, cover: song.cover.clone(), heard, ready: true, album: song.album.clone(), app: App::NotUsed }
    }

    pub fn hearing(&self) -> (bool, bool) {
        let inner = self.inner();
        (inner.asked_at.is_some_and(|at| at.elapsed() < LISTENING), inner.sounds)
    }

    pub fn modes(&self) -> Modes {
        let inner = self.inner();
        Modes { shuffle: inner.shuffle, repeat: inner.repeat, can_shuffle: true, can_repeat: true }
    }

    /// What plays after this one.
    pub fn coming(&self, most: usize) -> Vec<Entry> {
        let inner = self.inner();
        // Around again, where that is known: mixed, the next round is mixed anew.
        let round = if inner.repeat == Repeat::All && !inner.shuffle { inner.at.min(inner.order.len()) } else { 0 };
        inner.next.iter().chain(inner.order.iter().skip(inner.at + 1)).chain(&inner.order[..round]).take(most).map(|at| inner.shelf.song(*at)).collect()
    }

    /// Plays the song `uri` in the list `context`, or the list `uri` from its start (shuffled: from any song).
    pub fn play(&self, uri: &str, context: Option<&str>) -> bool {
        let mut inner = self.inner();
        let shelf = inner.shelf.clone();
        let song = uri.strip_prefix(TRACK).and_then(|number| number.parse::<usize>().ok()).filter(|at| *at < shelf.songs.len());
        let whole = if song.is_some() { context.unwrap_or(ALL) } else { uri };
        let Some(group) = shelf.group(whole).filter(|group| song.is_none_or(|song| group.songs.contains(&song))) else {
            return false;
        };
        inner.list.clone_from(&group.songs);
        inner.uri = whole.to_string();
        inner.arrange(song);
        (inner.between, inner.paused, inner.broken) = (None, false, 0);
        inner.begin();
        drop(inner);
        self.wake();
        true
    }

    /// The song plays after this one.
    pub fn add(&self, uri: &str) -> bool {
        let mut inner = self.inner();
        let song = uri.strip_prefix(TRACK).and_then(|number| number.parse::<usize>().ok()).filter(|at| *at < inner.shelf.songs.len());
        inner.next.extend(song);
        song.is_some()
    }

    /// Gives whether it is paused now. With nothing picked yet, all songs play.
    pub fn toggle_pause(&self) -> bool {
        let mut inner = self.inner();
        if inner.song().is_none() {
            drop(inner);
            return !self.play(ALL, None);
        }
        inner.paused = !inner.paused;
        inner.paused
    }

    pub fn skip(&self, forward: bool) {
        let mut inner = self.inner();
        if inner.song().is_none() {
            return;
        }
        inner.broken = 0;
        if forward { inner.forward(true) } else { inner.back() }
        drop(inner);
        self.wake();
    }

    pub fn seek_by(&self, seconds: f64) {
        let mut inner = self.inner();
        let to = (inner.heard as f64 / RATE as f64 + seconds).max(0.0);
        if inner.length != 0 && to >= inner.length as f64 / RATE as f64 - 0.5 {
            inner.forward(false);
        } else {
            inner.restart((to * RATE as f64) as u64);
        }
        drop(inner);
        self.wake();
    }

    pub fn step_volume(&self, up: bool) -> u32 {
        let mut inner = self.inner();
        inner.volume = if up { (inner.volume + VOLUME_STEP).min(100) } else { inner.volume.saturating_sub(VOLUME_STEP) };
        inner.volume
    }

    /// The song that plays goes on; what follows it is mixed, or as it stands in the folder again.
    pub fn toggle_shuffle(&self) -> bool {
        let mut inner = self.inner();
        inner.shuffle = !inner.shuffle;
        let song = inner.order.get(inner.at).copied();
        inner.arrange(song);
        inner.shuffle
    }

    pub fn step_repeat(&self) -> Repeat {
        let mut inner = self.inner();
        inner.repeat = inner.repeat.next();
        inner.repeat
    }

    fn save(&self) {
        let inner = self.inner();
        let Some(song) = inner.order.get(inner.at).and_then(|at| inner.shelf.songs.get(*at)) else {
            return;
        };
        let seconds = if inner.between.is_none() { inner.heard / RATE } else { 0 };
        let text = format!("list\t{}\nsong\t{}\nseconds\t{seconds}\nshuffle\t{}\nrepeat\t{}\nvolume\t{}\n", inner.uri, song.path.display(), inner.shuffle, inner.repeat.api(), inner.volume);
        drop(inner);
        let _ = std::fs::write(&self.state, text);
    }

    /// Where the listener left off, as noted in `text`, once the songs are known. It waits to be started.
    fn restore(inner: &mut Inner, text: &str) -> bool {
        let value = |name: &str| text.lines().find_map(|line| line.split_once('\t').filter(|(known, _)| *known == name)).map(|(_, value)| value);
        inner.shuffle = value("shuffle") == Some("true");
        inner.repeat = value("repeat").and_then(Repeat::from_api).unwrap_or(Repeat::All);
        inner.volume = value("volume").and_then(|text| text.parse().ok()).unwrap_or(100).min(100);
        let shelf = inner.shelf.clone();
        let song = value("song").and_then(|path| shelf.songs.iter().position(|song| song.path == Path::new(path)));
        let Some((group, song)) = value("list").and_then(|uri| shelf.group(uri)).zip(song).filter(|(group, song)| group.songs.contains(song)) else {
            return false;
        };
        inner.list.clone_from(&group.songs);
        inner.uri.clone_from(&group.uri);
        inner.arrange(Some(song));
        inner.restart(value("seconds").and_then(|text| text.parse::<u64>().ok()).unwrap_or(0) * RATE);
        true
    }

    /// The songs of the folder: there at once by what is known of them, then by what their files say.
    /// `left_off`: where the listener was last time, until it is found.
    fn read_folder(&self, stop: &AtomicBool, left_off: &mut Option<String>) {
        let began = Instant::now();
        let folder = self.folder();
        let mut found = Vec::new();
        files(&folder, 0, &mut found);
        let mut names = std::fs::read_to_string(&self.names).map(|text| names_of(&text)).unwrap_or_default();
        names.retain(|_, (stamp, _)| *stamp != [0; 2]);
        let shelf = |names: &Names| {
            let songs = found.iter().filter_map(|file| match names.get(&file.path) {
                Some((stamp, tags)) if *stamp == file.stamp => tags.as_ref().map(|tags| file.song(Some(tags))),
                _ => Some(file.song(None)),
            });
            Shelf::of(&folder, songs.collect())
        };
        let new: Vec<&Found> = found.iter().filter(|file| names.get(&file.path).is_none_or(|(stamp, _)| *stamp != file.stamp)).collect();
        self.put(shelf(&names), left_off, !new.is_empty());
        (self.log)(&format!("My music: {} song files, there after {:.1} s; {} of them are new", found.len(), began.elapsed().as_secs_f64(), new.len()));
        if new.is_empty() {
            return;
        }
        let mut left = false;
        for file in new {
            if stop.load(Ordering::Relaxed) || self.again.load(Ordering::Relaxed) {
                left = true;
                break;
            }
            let tags = read(&file.path);
            // One that cannot be opened now may be a song another time.
            if tags.is_some() || std::fs::File::open(&file.path).is_ok() {
                names.insert(file.path.clone(), (file.stamp, tags));
            }
        }
        let _ = std::fs::write(&self.names, names_text(&names, &found));
        if left {
            return;
        }
        let shelf = shelf(&names);
        (self.log)(&format!("My music: {} songs in {} folders, {} albums, their names read after {:.1} s", shelf.songs.len(), shelf.folders.len().saturating_sub(1), shelf.albums.len(), began.elapsed().as_secs_f64()));
        self.put(shelf, left_off, false);
    }

    /// `shelf` in the place of the one before it; what plays goes on.
    fn put(&self, shelf: Shelf, left_off: &mut Option<String>, unnamed: bool) {
        let shelf = Arc::new(shelf);
        let places: HashMap<&Path, usize> = shelf.songs.iter().enumerate().map(|(at, song)| (song.path.as_path(), at)).collect();
        let mut inner = self.inner();
        // The songs have other numbers now: what plays is found again by its file.
        let old = inner.shelf.clone();
        let place = |at: &usize| old.songs.get(*at).and_then(|song| places.get(song.path.as_path()).copied());
        let was = inner.song();
        inner.list = inner.list.iter().filter_map(place).collect();
        let playing = inner.order.get(inner.at).and_then(place);
        inner.order = inner.order.iter().filter_map(place).collect();
        inner.at = playing.and_then(|song| inner.order.iter().position(|known| *known == song)).unwrap_or(0);
        inner.next = inner.next.iter().filter_map(place).collect();
        inner.between = inner.between.as_ref().and_then(place);
        let lost = was.is_some_and(|was| place(&was).is_none());
        inner.shelf = shelf.clone();
        if lost {
            inner.begin();
        }
        // In one step with the songs: nobody sees them there and the song of last time not yet. An album is only
        // known with the names; whoever picked something meanwhile keeps that.
        if inner.song().is_some() || left_off.as_ref().is_some_and(|text| Local::restore(&mut inner, text)) || !unnamed {
            *left_off = None;
        }
        (inner.reading, inner.unnamed) = (false, unnamed);
        drop(inner);
        self.version.fetch_add(1, Ordering::Relaxed);
    }

    /// The two workers, until `stop` is set: one looks through the folder, one keeps the sound ready.
    pub fn run(&self, stop: &AtomicBool) {
        std::thread::scope(|scope| {
            scope.spawn(|| {
                let mut left_off = Some(std::fs::read_to_string(&self.state).unwrap_or_default());
                while !stop.load(Ordering::SeqCst) {
                    if self.again.swap(false, Ordering::SeqCst) {
                        self.read_folder(stop, &mut left_off);
                    }
                    std::thread::park_timeout(IDLE);
                }
            });
            self.keep_ready(stop);
        });
    }

    /// Keeps sound ready ahead of the game.
    fn keep_ready(&self, stop: &AtomicBool) {
        self.thread.get_or_init(std::thread::current);
        let mut source: Option<(u64, Decoder)> = None;
        // Of the song that plays: its file and what it is multiplied by.
        let mut loud: (PathBuf, f32) = (PathBuf::new(), 1.0);
        let mut saved_at = Instant::now();
        let mut saved = (0, 0, false, Repeat::All, 0);
        while !stop.load(Ordering::SeqCst) {
            if saved_at.elapsed() >= SAVE_EVERY {
                saved_at = Instant::now();
                let inner = self.inner();
                let state = (inner.generation, inner.heard, inner.shuffle, inner.repeat, inner.volume);
                drop(inner);
                if std::mem::replace(&mut saved, state) != state {
                    self.save();
                }
            }
            let (generation, path, from, wanted, listening) = {
                let mut inner = self.inner();
                if inner.ended && inner.pieces.is_empty() && !inner.paused {
                    inner.forward(false);
                }
                let path = inner.song().and_then(|at| inner.shelf.songs.get(at)).map(|song| song.path.clone());
                (inner.generation, path, inner.from, !inner.paused && inner.queued < AHEAD && !inner.ended, inner.asked_at.is_some_and(|at| at.elapsed() < 4 * LISTENING))
            };
            // Nothing of a file is held open while nobody listens.
            let Some(path) = path.filter(|_| wanted) else {
                if !listening {
                    source = None;
                    let mut inner = self.inner();
                    if inner.queued > 0 {
                        let heard = inner.heard;
                        inner.restart(heard);
                    }
                }
                std::thread::park_timeout(if listening { BUSY } else { IDLE });
                continue;
            };
            if !listening {
                std::thread::park_timeout(IDLE);
                continue;
            }
            if source.as_ref().is_none_or(|(of, _)| *of != generation) {
                source = Decoder::open(&path, from).map(|decoder| (generation, decoder));
                if loud.0 != path {
                    let began = Instant::now();
                    loud = (path.clone(), level(&path));
                    (self.log)(&format!("My music: this song by {:+.1} dB, to be as loud as the others (found in {} ms)", 20.0 * loud.1.log10(), began.elapsed().as_millis()));
                }
                let mut inner = self.inner();
                if inner.generation == generation {
                    match &source {
                        Some((_, decoder)) => (inner.length, inner.broken) = (decoder.length(), 0),
                        None => {
                            (self.log)(&format!("My music: cannot play {}", path.display()));
                            inner.broken += 1;
                            // None of them can be: it does not go round for ever.
                            if inner.broken >= inner.order.len().max(1) {
                                inner.paused = true;
                            }
                            inner.forward(true);
                        }
                    }
                }
                continue;
            }
            let samples = source.as_mut().and_then(|(_, decoder)| decoder.next());
            let mut inner = self.inner();
            if inner.generation != generation {
                continue;
            }
            match samples {
                Some(mut samples) => {
                    if loud.1 != 1.0 {
                        samples.iter_mut().for_each(|sample| *sample = (f32::from(*sample) * loud.1) as i16);
                    }
                    inner.queued += samples.len() / CHANNELS;
                    inner.pieces.push_back(Piece { samples, taken: 0 });
                }
                None => inner.ended = true,
            }
        }
        self.save();
    }
}

#[cfg(test)]
#[path = "local_tests.rs"]
mod tests;
