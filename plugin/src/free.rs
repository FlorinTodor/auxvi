//! Spotify without Premium: playlists the listener picks in the game, played by Spotify's own web player in the
//! unseen browser (`tube`). A few playlists are there from the start; more are added by their link, copied in
//! Spotify beforehand. What is in one is read off its public page.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use serde_json::Value;

use crate::webapi::Entry;

/// The songs of a public playlist, off its page.
pub fn on_its_page(uri: &str) -> Result<Vec<Entry>, String> {
    Free::new(std::env::temp_dir(), |_| {}).tracks(uri)
}

/// The card that adds what was copied.
pub const ADD: &str = "add:playlist";
/// Those there from the start: Spotify's own.
const STARTERS: [(&str, &str); 6] = [
    ("37i9dQZF1DXcBWIGoYBM5M", "Today's Top Hits"),
    ("37i9dQZF1DWWMOmoXKqHTD", "Songs to Sing in the Car"),
    ("37i9dQZF1DX0XUsuxWHRQd", "RapCaviar"),
    ("37i9dQZF1DX4UtSsGT1Sbe", "All Out 80s"),
    ("37i9dQZF1DWXRqgorJj26U", "Rock Classics"),
    ("37i9dQZF1DX10zKzsJ2jva", "Viva Latino"),
];
const FILE: &str = "my-playlists.txt";
const SITE: &str = "https://open.spotify.com";
const AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64)";
const TIMEOUT: Duration = Duration::from_secs(15);
pub const COPY_FIRST: &str = "Copy a playlist's link in Spotify first (Share, Copy link), then press this again";

static CHOSEN: AtomicBool = AtomicBool::new(false);

/// Whether this is the station's source.
pub fn chosen() -> bool {
    CHOSEN.load(Ordering::Relaxed)
}

pub fn choose(on: bool) {
    CHOSEN.store(on, Ordering::Relaxed);
}

pub fn add_card() -> Entry {
    Entry { title: "+ Add playlist".into(), by: "Copy its link first".into(), uri: ADD.into(), ..Entry::default() }
}

/// The playlist or album in what was copied: its address on the web, or as Spotify writes it.
pub fn link(copied: &str) -> Option<String> {
    let copied = copied.trim();
    let after = |mark: &str| copied.find(mark).map(|at| &copied[at + mark.len()..]);
    let ours = copied.starts_with("spotify:") || after("open.spotify.com/").is_some();
    ["playlist", "album"].iter().filter(|_| ours).find_map(|kind| {
        let id: String = after(&format!("/{kind}/")).or_else(|| after(&format!(":{kind}:")))?.chars().take_while(char::is_ascii_alphanumeric).collect();
        (id.len() == 22).then(|| format!("spotify:{kind}:{id}"))
    })
}

/// Where Spotify tells the cover of the song `address` names. A playlist's page has none for its songs: they carry
/// their own address for a cover, and `covers` asks here for those that are shown, once.
pub fn cover_at(address: &str) -> Option<String> {
    let id = address.strip_prefix("spotify:track:")?;
    (!id.is_empty() && id.bytes().all(|letter| letter.is_ascii_alphanumeric())).then(|| format!("{SITE}/oembed?url={address}"))
}

/// The cover's address in what is answered there.
pub fn cover_in(answer: &[u8]) -> Option<String> {
    let said: Value = serde_json::from_slice(answer).ok()?;
    said["thumbnail_url"].as_str().filter(|address| address.starts_with("https://")).map(str::to_string)
}

/// What a playlist's public page holds: itself, and its songs (Spotify puts the first ones there).
pub fn read(page: &str) -> Option<(Entry, Vec<Entry>)> {
    let from = page.find("id=\"__NEXT_DATA__\"")?;
    let from = from + page[from..].find('>')? + 1;
    let data: Value = serde_json::from_str(&page[from..from + page[from..].find("</script>")?]).ok()?;
    let entity = &data["props"]["pageProps"]["state"]["data"]["entity"];
    let text = |value: &Value| value.as_str().unwrap_or_default().replace('\u{a0}', " ");
    let pictures = entity["coverArt"]["sources"].as_array().or_else(|| entity["visualIdentity"]["image"].as_array());
    let image = pictures.and_then(|all| all.first()).map(|picture| text(&picture["url"])).unwrap_or_default();
    let songs: Vec<Entry> = entity["trackList"].as_array()?.iter().filter(|song| song["isPlayable"] != Value::Bool(false)).map(|song| Entry { title: text(&song["title"]), by: text(&song["subtitle"]), uri: text(&song["uri"]), image: text(&song["uri"]), seconds: song["duration"].as_f64().unwrap_or(0.0) / 1000.0, ..Entry::default() }).collect();
    let head = Entry { title: text(&entity["name"]), by: text(&entity["subtitle"]), uri: text(&entity["uri"]), image, count: songs.len() as u64, ..Entry::default() };
    (!head.title.is_empty()).then_some((head, songs))
}

pub struct Free {
    file: PathBuf,
    added: Mutex<Vec<Entry>>,
    news: Mutex<Vec<String>>,
    /// The playlists are others than they were: `library` reads them anew.
    changed: AtomicBool,
    agent: ureq::Agent,
    log: fn(&str),
}

fn held<T>(what: &Mutex<T>) -> MutexGuard<'_, T> {
    what.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl Free {
    pub fn new(folder: PathBuf, log: fn(&str)) -> Free {
        let file = folder.join(FILE);
        let added = std::fs::read_to_string(&file).unwrap_or_default().lines().filter_map(kept).collect();
        let tls = ureq::tls::TlsConfig::builder().provider(ureq::tls::TlsProvider::NativeTls).root_certs(ureq::tls::RootCerts::PlatformVerifier).build();
        let agent = ureq::Agent::config_builder().timeout_global(Some(TIMEOUT)).tls_config(tls).build().into();
        Free { file, added: Mutex::new(added), news: Mutex::default(), changed: AtomicBool::new(false), agent, log }
    }

    pub fn count(&self) -> usize {
        held(&self.added).len()
    }

    pub fn take_news(&self) -> Option<String> {
        let mut news = held(&self.news);
        (!news.is_empty()).then(|| news.remove(0))
    }

    pub fn take_changed(&self) -> bool {
        self.changed.swap(false, Ordering::SeqCst)
    }

    fn fetch(&self, address: &str) -> Result<String, String> {
        let mut answer = self.agent.get(address).header("User-Agent", AGENT).call().map_err(|error| error.to_string())?;
        answer.body_mut().with_config().limit(4 * 1024 * 1024).read_to_string().map_err(|error| error.to_string())
    }

    /// The listener's own, the last one added first, then those there from the start.
    pub fn playlists(&self) -> Vec<Entry> {
        let mut rows = held(&self.added).clone();
        for (id, name) in STARTERS {
            let uri = format!("spotify:playlist:{id}");
            if rows.iter().any(|row| row.uri == uri) {
                continue;
            }
            // Its cover changes now and then: it is asked for by name.
            let said = self.fetch(&format!("{SITE}/oembed?url={uri}")).ok().and_then(|text| serde_json::from_str::<Value>(&text).ok()).unwrap_or_default();
            rows.push(Entry { title: name.into(), by: "Spotify".into(), uri, image: said["thumbnail_url"].as_str().unwrap_or_default().into(), ..Entry::default() });
        }
        rows
    }

    /// `rows` with what was added or taken away since. The rest keep their covers: nothing is asked.
    pub fn with_added(&self, rows: &[Entry]) -> Vec<Entry> {
        let mut now = held(&self.added).clone();
        for (id, name) in STARTERS {
            let uri = format!("spotify:playlist:{id}");
            if !now.iter().any(|row| row.uri == uri) {
                let image = rows.iter().find(|row| row.uri == uri).map(|row| row.image.clone()).unwrap_or_default();
                now.push(Entry { title: name.into(), by: "Spotify".into(), uri, image, ..Entry::default() });
            }
        }
        now
    }

    pub fn tracks(&self, uri: &str) -> Result<Vec<Entry>, String> {
        Ok(self.whole(uri)?.1)
    }

    fn whole(&self, uri: &str) -> Result<(Entry, Vec<Entry>), String> {
        let mut parts = uri.split(':').skip(1);
        let (kind, id) = (parts.next().unwrap_or_default(), parts.next().unwrap_or_default());
        read(&self.fetch(&format!("{SITE}/embed/{kind}/{id}"))?).ok_or_else(|| "its page holds no songs".to_string())
    }

    /// Adds the playlist whose link was copied. What came of it is told as news.
    pub fn add(self: &Arc<Free>, copied: Option<&str>) -> String {
        let Some(uri) = copied.and_then(link) else {
            return COPY_FIRST.to_string();
        };
        if held(&self.added).iter().any(|row| row.uri == uri) {
            return "That playlist is here already".to_string();
        }
        let free = self.clone();
        std::thread::spawn(move || {
            let said = match free.whole(&uri) {
                Ok((head, songs)) if !songs.is_empty() => {
                    let title = head.title.clone();
                    let mut added = held(&free.added);
                    if !added.iter().any(|row| row.uri == uri) {
                        added.insert(0, Entry { uri, ..head });
                    }
                    free.keep(&added);
                    format!("Playlist added: {title}")
                }
                Ok(_) => "That playlist is empty".to_string(),
                Err(error) => {
                    (free.log)(&format!("Spotify: free: a playlist could not be added: {error}"));
                    "That playlist could not be read: is it public?".to_string()
                }
            };
            held(&free.news).push(said);
        });
        "Adding the playlist...".to_string()
    }

    /// Takes one that was added away again.
    pub fn remove(&self, uri: &str) -> Option<String> {
        let mut added = held(&self.added);
        let at = added.iter().position(|row| row.uri == uri)?;
        let gone = added.remove(at);
        self.keep(&added);
        Some(format!("Removed: {}", gone.title))
    }

    fn keep(&self, added: &[Entry]) {
        let text: String = added.iter().map(|row| format!("{}\t{}\t{}\t{}\n", row.uri, bare(&row.title), bare(&row.by), row.image)).collect();
        if let Err(error) = std::fs::write(&self.file, text) {
            (self.log)(&format!("Spotify: free: {} could not be written: {error}", self.file.display()));
        }
        self.changed.store(true, Ordering::SeqCst);
    }

}

/// The two first rows of the Settings page while this is the source.
pub fn rows(added: usize, signed_in: bool, take: &str) -> [crate::setup::Row; 2] {
    let state = match added {
        0 => "None added yet".to_string(),
        1 => "1 added".to_string(),
        many => format!("{many} added"),
    };
    [
        crate::setup::Row { title: "Your playlists", state, about: format!("Copy a playlist's link in Spotify, then {take} adds it. Hold {take} on one you added to remove it."), good: true },
        crate::setup::Row { title: "Spotify account", state: if signed_in { "Signed in" } else { "Not signed in" }.to_string(), about: format!("A free account will do, and no Spotify app is needed. {take} opens a window to sign in, once. Without it only 30 seconds of a song play."), good: signed_in },
    ]
}

fn bare(text: &str) -> String {
    text.replace(['\t', '\n', '\r'], " ")
}

fn kept(line: &str) -> Option<Entry> {
    let mut parts = line.split('\t');
    let uri = link(parts.next()?)?;
    let mut next = || parts.next().unwrap_or_default().to_string();
    Some(Entry { uri, title: next(), by: next(), image: next(), ..Entry::default() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_song_s_cover_is_asked_for_by_its_own_address() {
        assert_eq!(cover_at("spotify:track:7Dm3dV3WPNdTgxoNY7YFnc").as_deref(), Some("https://open.spotify.com/oembed?url=spotify:track:7Dm3dV3WPNdTgxoNY7YFnc"));
        assert!(["", "spotify:track:", "spotify:track:a&b", "https://x/1", "appcover:1"].iter().all(|other| cover_at(other).is_none()));
        assert_eq!(cover_in(br#"{"thumbnail_url":"https://x/1"}"#).as_deref(), Some("https://x/1"));
        assert!(cover_in(br#"{"thumbnail_url":"file:///x"}"#).is_none() && cover_in(b"<html>").is_none());
    }

    #[test]
    fn a_copied_link_is_read_in_each_of_its_forms_and_nothing_else_is_taken_for_one() {
        let id = "37i9dQZF1DXcBWIGoYBM5M";
        for copied in [format!("https://open.spotify.com/playlist/{id}?si=abc"), format!(" https://open.spotify.com/intl-de/playlist/{id}\r\n"), format!("spotify:playlist:{id}")] {
            assert_eq!(link(&copied), Some(format!("spotify:playlist:{id}")));
        }
        assert_eq!(link(&format!("https://open.spotify.com/album/{id}")), Some(format!("spotify:album:{id}")));
        for copied in ["", "a song", "https://open.spotify.com/track/37i9dQZF1DXcBWIGoYBM5M", "https://example.com/playlist/37i9dQZF1DXcBWIGoYBM5M", "https://open.spotify.com/playlist/short"] {
            assert_eq!(link(copied), None, "{copied}");
        }
    }

    #[test]
    fn a_playlists_page_gives_its_name_its_cover_and_its_songs() {
        let page = r#"<script id="__NEXT_DATA__" type="application/json">{"props":{"pageProps":{"state":{"data":{"entity":{"name":"Night Drive","subtitle":"ada","uri":"spotify:playlist:1","coverArt":{"sources":[{"url":"https://x/1"}]},"trackList":[{"uri":"spotify:track:a","title":"One","subtitle":"Her","duration":61000,"isPlayable":true},{"uri":"spotify:track:b","title":"Two","subtitle":"Him","duration":1,"isPlayable":false}]}}}}}}</script>"#;
        let (head, songs) = read(page).unwrap();
        assert_eq!((head.title.as_str(), head.image.as_str(), songs.len()), ("Night Drive", "https://x/1", 1));
        assert_eq!((songs[0].title.as_str(), songs[0].seconds), ("One", 61.0));
        assert!(read("<html></html>").is_none());
    }

    #[test]
    fn what_was_added_is_there_the_next_time_and_can_be_taken_away() {
        let folder = std::env::temp_dir().join(format!("radio-free-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let free = Free::new(folder.clone(), |_| {});
        let uri = "spotify:playlist:37i9dQZF1DXcBWIGoYBM5M".to_string();
        free.keep(&[Entry { uri: uri.clone(), title: "Night\tDrive".into(), by: "ada".into(), image: "https://x/1".into(), ..Entry::default() }]);
        let again = Free::new(folder.clone(), |_| {});
        assert_eq!((again.count(), held(&again.added)[0].title.clone()), (1, "Night Drive".to_string()));
        // It is one of those there from the start: in its place while it is added, with the others' covers kept.
        let before: Vec<Entry> = STARTERS.iter().map(|(id, _)| Entry { uri: format!("spotify:playlist:{id}"), image: format!("https://x/{id}"), ..Entry::default() }).collect();
        let rows = again.with_added(&before);
        assert_eq!((rows.len(), rows[0].title.as_str()), (STARTERS.len(), "Night Drive"));
        assert!(rows[1..].iter().all(|row| row.image.starts_with("https://x/37") && row.by == "Spotify"));
        assert!(again.remove(&uri).is_some() && again.remove(&uri).is_none() && again.take_changed());
        assert_eq!(Free::new(folder.clone(), |_| {}).count(), 0);
        let _ = std::fs::remove_dir_all(folder);
    }
}
