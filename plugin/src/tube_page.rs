//! The page a listener without an account hears YouTube through: YouTube's own player for other people's pages
//! (the IFrame Player API), whole and with its adverts, on a page this PC gives to itself. It is steered with that
//! player's own commands: the page asks here what to do, and says with it how it stands. No debugging port.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

/// 200 by 200 is the smallest the player may be. `E` is what it last refused with.
const PAGE: &str = r#"<!doctype html><meta charset="utf-8"><meta name="referrer" content="strict-origin-when-cross-origin">
<title>AuxVI</title><body style="margin:0;background:#000"><div id="p"></div><script>
let P = null, E = null;
function onYouTubeIframeAPIReady() {
  new YT.Player('p', { width: 200, height: 200, playerVars: { autoplay: 1, playsinline: 1, origin: location.origin },
    events: { onReady: e => { P = e.target; talk(); }, onError: e => { E = e.data; } } });
}
const does = {
  load: d => { E = null; P.unMute(); P.setVolume(d.volume); P.loadVideoById({ videoId: d.id, startSeconds: d.from }); },
  play: () => P.playVideo(), pause: () => P.pauseVideo(), seek: d => P.seekTo(d.to, true), volume: d => P.setVolume(d.volume),
};
async function talk() {
  for (;;) {
    try {
      const v = P.getVideoData() || {};
      const how = { id: v.video_id || '', state: P.getPlayerState(), at: P.getCurrentTime() || 0, long: P.getDuration() || 0, no: E !== null };
      const answer = await fetch(location.pathname + '/next', { method: 'POST', body: JSON.stringify(how) });
      for (const d of await answer.json()) does[d.do](d);
    } catch (e) { await new Promise(r => setTimeout(r, 500)); }
  }
}
</script><script src="https://www.youtube.com/iframe_api"></script>"#;
/// The same with Spotify's own player for others' pages (its iFrame API). It plays whole songs once the listener
/// signed in to Spotify in this browser, and thirty seconds of each before. A start is asked for until it is one.
const SPOTIFY: &str = r#"<!doctype html><meta charset="utf-8"><title>AuxVI</title><body style="margin:0;background:#000"><div id="p"></div><script>
let A = null, C = null, ready = false, want = null, last = null, from = 0, plays = false, tries = 0, asked = 0, at = 0, long = 0, still = true, over = false, ad = false, adAt = 0, adStill = false, told = [], stood = '';
// What Spotify's player says, only when it changes: for the log.
const tell = d => { const now = (d.playingURI || '-') + (d.isPaused ? ' stands' : ' plays') + (d.isBuffering ? ' (loading)' : ''); if (now !== stood) { stood = now; if (told.length < 40) told.push(now + ' at ' + (d.position / 1000).toFixed(1) + ' of ' + (d.duration / 1000).toFixed(0)); } };
window.onSpotifyIframeApiReady = api => { A = api; talk(); };
// Made with its first song: one made with none does not begin.
const make = () => A.createController(document.getElementById('p'), { uri: want, width: 300, height: 152 }, c => {
  C = c;
  c.addListener('ready', () => { if (!ready && plays) { asked = Date.now(); C.play(); } ready = true; });
  c.addListener('playback_update', e => {
    const d = e.data || {}, uri = d.playingURI || '';
    tell(d);
    if (!want) return;
    // An advert: whatever plays that is neither a song nor an episode.
    if (uri ? !/^spotify:(track|episode):/.test(uri) : d.duration > 0) { ad = true; adAt = Date.now(); adStill = !!d.isPaused; return; }
    if (ad) advertOver();
    if (uri && uri !== want && uri === last) return;
    if (at > 1 && d.isPaused && d.position === 0 && plays) over = true;
    if (d.position > 0) { at = d.position / 1000; long = d.duration / 1000; }
    still = !!d.isPaused;
    if (from > 1 && at > 0) { const to = from; from = 0; C.seek(to); }
  });
});
// The song it stood before does not always begin by itself: it is started in a moment.
const advertOver = () => { ad = false; tries = 0; asked = Date.now() - 4500; };
// A start that was not one is not mended by asking again alone: the song is given anew first.
const again = () => { const song = want; if (tries > 1) C.loadUri(want); setTimeout(() => { if (want === song && plays && at <= 0) C.play(); }, tries > 1 ? 1500 : 0); };
const does = {
  load: d => {
    // Back to its start: the same song given anew stays silent for a long while.
    if (C && want === 'spotify:track:' + d.id && d.from < 1 && at > 0 && !still && !over && !ad) { plays = true; tries = 0; at = 0; asked = Date.now(); C.seek(0); return; }
    last = want; want = 'spotify:track:' + d.id; from = d.from; plays = true; over = false; tries = 0; at = long = 0; still = true; asked = Date.now() - 4500; ad = false; C ? C.loadUri(want) : make(); },
  play: () => { plays = true; tries = 0; C && C.resume(); asked = Date.now(); }, pause: () => { plays = false; C && C.pause(); }, seek: d => C && C.seek(d.to), volume: () => {},
};
async function talk() {
  for (;;) {
    try {
      // Nothing more is said of an advert: it is over.
      if (ad && !adStill && Date.now() - adAt > 15000) advertOver();
      if (C && want && plays && !over && (ad ? adStill : at <= 0 || still) && Date.now() - asked > 6000 && tries < 9) { tries++; asked = Date.now(); ad || at > 0 ? C.resume() : again(); }
      if (long > 1 && at >= long - 0.4) over = true;
      const how = { id: want ? want.slice(14) : '', state: over ? 0 : at > 0 && !still ? 1 : 2, at, long, no: tries >= 9 && at <= 0 && !ad, ad, told };
      told = [];
      const answer = await fetch(location.pathname + '/next', { method: 'POST', body: JSON.stringify(how) });
      for (const d of await answer.json()) does[d.do](d);
    } catch (e) { await new Promise(r => setTimeout(r, 500)); }
  }
}
</script><script src="https://open.spotify.com/embed/iframe-api/v1"></script>"#;
/// The page is held this long for something to do, and says how it stands as often.
const HOLD: Duration = Duration::from_millis(400);
/// The same while a song plays along: each answer wakes the whole browser, which was most of its work. What is to be
/// done still gets there at once.
const HOLD_LONG: Duration = Duration::from_secs(5);
/// A song's first seconds and its last are watched closely.
const CLOSELY: f64 = 7.0;
/// Not heard of for this long: the page is gone.
const GONE: Duration = Duration::from_secs(12);

#[derive(Default)]
struct Talk {
    /// What the page is to do.
    due: Vec<Value>,
    /// How it stood, and when it said so.
    how: Option<(Value, Instant)>,
    /// What the service's player said since it was last asked for: for the log.
    told: Vec<String>,
}

struct Shared {
    talk: Mutex<Talk>,
    bell: Condvar,
    over: AtomicBool,
    page: &'static str,
}

/// How long a page that stands like `how` is held.
fn hold(how: Option<&Value>) -> Duration {
    let number = |name: &str| how.and_then(|how| how[name].as_f64()).unwrap_or(0.0);
    let (at, long) = (number("at"), number("long"));
    if number("state") == 1.0 && at > CLOSELY && long - at > CLOSELY { HOLD_LONG } else { HOLD }
}

impl Shared {
    fn talk(&self) -> MutexGuard<'_, Talk> {
        self.talk.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn answer(&self, stream: &mut TcpStream, path: &str) -> std::io::Result<()> {
        stream.set_nonblocking(false)?;
        stream.set_read_timeout(Some(Duration::from_millis(800)))?;
        let (mut asked, mut piece) = (Vec::new(), [0; 2048]);
        let (line, body) = loop {
            let read = stream.read(&mut piece)?;
            asked.extend_from_slice(&piece[..read]);
            let text = String::from_utf8_lossy(&asked);
            if let Some((head, body)) = text.split_once("\r\n\r\n") {
                let long: usize = head.lines().find_map(|line| line.to_ascii_lowercase().strip_prefix("content-length:")?.trim().parse().ok()).unwrap_or(0);
                if body.len() >= long {
                    break (head.lines().next().unwrap_or_default().to_string(), body.to_string());
                }
            }
            if read == 0 || asked.len() > 16 * 1024 {
                return Ok(());
            }
        };
        let (kind, sort, said) = if line.starts_with(&format!("GET {path} ")) {
            ("200 OK", "text/html; charset=utf-8", self.page.to_string())
        } else if line.starts_with(&format!("POST {path}/next ")) {
            let mut talk = self.talk();
            talk.how = serde_json::from_str(&body).ok().map(|how| (how, Instant::now()));
            let told: Vec<String> = talk.how.as_ref().and_then(|(how, _)| how["told"].as_array()).into_iter().flatten().filter_map(|word| word.as_str()).map(|word| word.chars().filter(|letter| !letter.is_control()).take(120).collect()).collect();
            if talk.told.len() < 100 {
                talk.told.extend(told);
            }
            let held = hold(talk.how.as_ref().map(|(how, _)| how));
            if talk.due.is_empty() {
                talk = self.bell.wait_timeout(talk, held).unwrap_or_else(|poisoned| poisoned.into_inner()).0;
            }
            ("200 OK", "application/json", Value::Array(std::mem::take(&mut talk.due)).to_string())
        } else {
            ("404 Not Found", "text/plain", String::new())
        };
        write!(stream, "HTTP/1.1 {kind}\r\nContent-Type: {sort}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{said}", said.len())
    }
}

/// Gives the page, and talks with it, for as long as it lives.
pub struct Given {
    pub address: String,
    shared: Arc<Shared>,
}

impl Given {
    /// `key` is part of the address, so that no other page on this PC can talk here.
    pub fn new(key: &str, spotify: bool) -> std::io::Result<Given> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let path = format!("/{key}");
        let address = format!("http://localhost:{}{path}", listener.local_addr()?.port());
        let shared = Arc::new(Shared { talk: Mutex::default(), bell: Condvar::new(), over: AtomicBool::new(false), page: if spotify { SPOTIFY } else { PAGE } });
        let ours = shared.clone();
        std::thread::Builder::new().stack_size(128 * 1024).spawn(move || {
            while !ours.over.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok(_) if ours.over.load(Ordering::SeqCst) => break,
                    Ok((mut stream, _)) => drop(ours.answer(&mut stream, &path)),
                    Err(_) => std::thread::sleep(Duration::from_millis(50)),
                }
            }
        })?;
        Ok(Given { address, shared })
    }

    pub fn tell(&self, what: Value) {
        self.shared.talk().due.push(what);
        self.shared.bell.notify_all();
    }

    pub fn load(&self, id: &str, from: f64, volume: u32) {
        self.tell(json!({ "do": "load", "id": id, "from": from, "volume": volume }));
    }

    /// What the service's player said since the last time this was asked.
    pub fn told(&self) -> Vec<String> {
        std::mem::take(&mut self.shared.talk().told)
    }

    /// How the page last said it stands; None before its first word, an error when it fell silent.
    pub fn how(&self) -> Result<Option<Value>, String> {
        match &self.shared.talk().how {
            Some((_, at)) if at.elapsed() > GONE => Err("its page fell silent".into()),
            // It has played on since it said so.
            how => Ok(how.as_ref().map(|(how, at)| {
                let mut how = how.clone();
                if let (Some(1), Some(from)) = (how["state"].as_i64(), how["at"].as_f64().filter(|from| *from > 0.0)) {
                    how["at"] = json!(from + at.elapsed().as_secs_f64());
                }
                how
            })),
        }
    }
}

impl Drop for Given {
    fn drop(&mut self) {
        self.shared.over.store(true, Ordering::SeqCst);
        self.shared.bell.notify_all();
        // Its thread waits for a caller: this is the last one.
        if let Some(port) = self.address.split(':').nth(2).and_then(|rest| rest.split('/').next()?.parse::<u16>().ok()) {
            let _ = TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), Duration::from_millis(200));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_song_in_its_middle_is_left_alone_for_long() {
        let how = |state: i32, at: f64| hold(Some(&json!({ "state": state, "at": at, "long": 200.0 })));
        assert_eq!((how(1, 60.0), how(1, 2.0), how(1, 196.0), how(2, 60.0), hold(None)), (HOLD_LONG, HOLD, HOLD, HOLD, HOLD));
    }

    #[test]
    fn the_page_is_given_told_what_to_do_and_heard_and_nobody_else_is() {
        let given = Given::new("key", false).unwrap();
        let ask = |what: &str, body: &str| {
            let mut stream = TcpStream::connect(given.address.replace("http://localhost", "127.0.0.1").trim_end_matches("/key")).unwrap();
            write!(stream, "{what} HTTP/1.1\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
            let mut said = String::new();
            let _ = stream.read_to_string(&mut said);
            said
        };
        assert!(ask("GET /key", "").contains("youtube.com/iframe_api"));
        assert!(given.how().unwrap().is_none());
        given.load("abc", 3.0, 1);
        assert!(ask("POST /key/next", r#"{"id":"","state":-1}"#).contains(r#""id":"abc""#));
        assert!(ask("POST /key/next", r#"{"id":"abc","state":1}"#).ends_with("[]"));
        assert_eq!(given.how().unwrap().unwrap()["state"], 1);
        for other in ["GET /", "GET /other", "POST /next"] {
            assert!(ask(other, "{}").starts_with("HTTP/1.1 404"));
        }
    }
}
