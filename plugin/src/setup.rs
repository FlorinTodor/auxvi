//! Connecting a Spotify account from inside the game: what is still missing, what the two account rows of
//! the Settings page say about it, and what taking a row does next. Nothing is drawn or asked of Spotify
//! here; `connect` carries the steps out.
//!
//! Two things have to be there, each made once:
//! - the player (Spotify's Soloist): its program in the folder, the listener's own key for it, and the
//!   car picked once in the Spotify app's device list;
//! - the library: a login in the browser for an app of the listener's own, named by its client id.
//!
//! A row has one button. Where a step needs something copied from a web page, the first press opens the
//! page and the next one takes what was copied.

/// Where the listener gets a key for the player, makes their app, and gets the player itself.
pub const KEY_PAGE: &str = "https://developer.spotify.com/dashboard/soloist";
pub const APP_PAGE: &str = "https://developer.spotify.com/dashboard";
pub const PLAYER_DOWNLOAD: &str = "https://soloist-builds.spotifycdn.com/soloist_release_windows_x86_64.zip";
/// Where the browser comes back to after the login: the listener's app has to name it.
pub const REDIRECT: &str = "http://127.0.0.1:5588/login";

#[derive(Debug, Clone, PartialEq)]
pub enum Player {
    /// The folder has no player program in it.
    Missing,
    NeedsKey,
    Starting,
    /// It runs and waits to be picked in the Spotify app.
    NeedsPairing,
    Ready,
    Down,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Login {
    /// The library can be read: whose it is.
    Connected(String),
    /// The same, with a login made before something that is asked for now: logging in again mends it.
    Older(String),
    /// Connected, and all is well, but for saving songs heard on the game's stations: logging in again, for
    /// whoever wants that, adds it.
    NoSaving(String),
    /// The browser was opened; the listener has not agreed there yet.
    Waiting,
    Failed(String),
    /// The id of the listener's app is known; no login was made with it yet.
    HasClient,
    NoClient,
}

/// What taking a row does.
#[derive(Debug, Clone, PartialEq)]
pub enum Step {
    /// Nothing to do here: what to tell the listener instead.
    Nothing(&'static str),
    DownloadPlayer,
    OpenKeyPage,
    /// The key the listener copied on the key page.
    TakeKey(String),
    /// The page with the two ways of making the listener's app is shown: by themselves, or filled in.
    OpenAppPage,
    /// They chose, on that page, to have the developer page's form filled in for them.
    FillAppForm,
    /// The client id the listener copied on their app's page: it is kept and the login begins.
    TakeClient(String),
    LogIn,
}

/// What the button "Fill it in for me" of the page of the two ways puts on the clipboard: how the choice
/// made in the browser reaches the game. Several words, so that it is never taken for a key.
pub const FILL: &str = "car radio: fill in my app form";

/// Said when something is picked here while the own player is not set up: the library shows without it,
/// but only it can play what is picked. Short: the phone shows about 44 letters.
pub const PLAYER_LEFT: &str = "Not finished: Settings, Spotify Premium";

/// A row of the page: what it is called, where it stands, and what to do about it.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub title: &'static str,
    pub state: String,
    pub about: String,
    /// It is as it should be.
    pub good: bool,
}

/// How many steps the row leads through.
const STEPS: usize = 4;

/// The one row for Spotify Premium: the next thing to do, whichever of the two sides it belongs to, and
/// good only when both are there: a library without the player shows songs that cannot be played. `app`:
/// whether the Spotify app is open, while its sound is what is heard. `take` is the name of the button
/// that takes a row, `device` the car's name in the Spotify app.
pub fn premium_row(player: &Player, login: &Login, app: Option<bool>, take: &str, device: &str) -> Row {
    let step = |number: usize, what: &str| format!("Step {number} of {STEPS}: {what}");
    let (state, about, good) = match (player, login) {
        (Player::Missing, _) => {
            let until = match app {
                Some(true) => " Until then you hear what the Spotify app plays.",
                Some(false) => " Or open the Spotify app: the station plays what it plays.",
                None => "",
            };
            (step(1, "the player"), format!("{take} gets Spotify's own player, about 10 MB.{until}"), false)
        }
        (Player::NeedsKey, _) => (step(2, "your key"), format!("{take} opens Spotify's key page. Make a key, copy it, come back and press {take} again."), false),
        (_, Login::NoClient) => (step(3, "your library"), format!("{take} opens the steps in your browser: have them filled in or do them yourself, then {take} again."), false),
        (_, Login::HasClient) => (step(3, "your library"), format!("{take} opens your browser: press Continue to Spotify there, then Agree."), false),
        (_, Login::Waiting) => (step(3, "waiting for you in the browser"), "Press Continue to Spotify there, then Agree, and come back.".to_string(), false),
        (_, Login::Failed(why)) => (step(3, "the login did not work"), format!("{why}. {take} tries again."), false),
        (Player::NeedsPairing, _) => (step(4, "pick the car once"), format!("In the Spotify app on your phone or PC, pick {device} in the device list."), false),
        (Player::Starting, _) => ("Starting".to_string(), "One moment.".to_string(), false),
        (Player::Down, _) => ("Not answering".to_string(), format!("It is started again every few seconds. {take} takes a new key, if you copied one."), false),
        (Player::Ready, Login::Older(user)) => (format!("Connected as {user}: log in once more"), format!("Home's recently played needs your word for it. {take} opens your browser: press Continue to Spotify there, then Agree."), false),
        (Player::Ready, Login::NoSaving(user)) => (format!("Connected as {user}"), format!("To save songs from the game's own stations too, log in once more: {take} opens your browser."), true),
        (Player::Ready, Login::Connected(user)) => (format!("Connected as {user}"), format!("Ready: your music plays through the car radio as {device}."), true),
    };
    Row { title: "Spotify Premium", state, about, good }
}

/// What taking the row does: the first step that is not done yet.
pub fn premium_step(player: &Player, login: &Login, copied: Option<&str>) -> Step {
    let linked = matches!(login, Login::Connected(_) | Login::Older(_) | Login::NoSaving(_));
    match (player, player_step(player, copied)) {
        (Player::Missing | Player::NeedsKey, step) => step,
        // A key the player was given and does not run with is given anew at any time.
        (Player::Down, step @ Step::TakeKey(_)) => step,
        (Player::Ready, _) => library_step(login, copied),
        (_, waits) => if linked { waits } else { library_step(login, copied) },
    }
}

/// What taking the player's row does, with `copied` on the clipboard.
pub fn player_step(player: &Player, copied: Option<&str>) -> Step {
    let copied_key = || copied.and_then(|copied| key(copied).ok());
    match player {
        Player::Missing => Step::DownloadPlayer,
        Player::NeedsKey => copied_key().map_or(Step::OpenKeyPage, Step::TakeKey),
        Player::Down => copied_key().map_or(Step::Nothing("The player is started again every few seconds"), Step::TakeKey),
        Player::Starting => Step::Nothing("The player is starting"),
        Player::NeedsPairing => Step::Nothing("Pick the car in the Spotify app's device list"),
        Player::Ready => Step::Nothing("The player is connected"),
    }
}

/// What taking the library's row does, with `copied` on the clipboard.
pub fn library_step(login: &Login, copied: Option<&str>) -> Step {
    let copied_id = copied.and_then(client_id);
    if *login == Login::NoClient && copied.map(str::trim) == Some(FILL) {
        return Step::FillAppForm;
    }
    match (login, copied_id) {
        (Login::Waiting, _) => Step::Nothing("Go on in your browser: Continue to Spotify, then Agree"),
        (Login::Connected(_), None) => Step::Nothing("Spotify Premium is connected"),
        (Login::Older(_) | Login::NoSaving(_), None) => Step::LogIn,
        (_, Some(id)) => Step::TakeClient(id),
        (Login::NoClient, None) => Step::OpenAppPage,
        (Login::HasClient | Login::Failed(_), None) => Step::LogIn,
    }
}

/// The client id in what was copied: 32 letters a to f and digits, as Spotify's page shows it.
pub fn client_id(copied: &str) -> Option<String> {
    let id = copied.trim();
    (id.len() == 32 && id.bytes().all(|byte| byte.is_ascii_hexdigit())).then(|| id.to_ascii_lowercase())
}

/// The player's key in what was copied: one word of some length that is not a client id nor an address.
/// The player takes any text for a key and Spotify only refuses a wrong one later, so the shape is all
/// that can be told here.
pub fn key(copied: &str) -> Result<String, &'static str> {
    let key = copied.trim();
    if key.is_empty() {
        Err("Nothing is copied yet")
    } else if client_id(key).is_some() {
        Err("That is a Client ID, not a key")
    } else if !(20..=1024).contains(&key.len()) || !key.bytes().all(|byte| byte.is_ascii_graphic()) || key.contains("://") {
        Err("What is copied does not look like a key")
    } else {
        Ok(key.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "a-made-up-key_0123456789ABCDEFGH";
    const ID: &str = "0123456789abcdef0123456789abcdef";

    #[test]
    fn the_players_row_opens_the_page_first_and_then_takes_what_was_copied() {
        assert_eq!(player_step(&Player::Missing, Some(KEY)), Step::DownloadPlayer);
        assert_eq!(player_step(&Player::NeedsKey, None), Step::OpenKeyPage);
        // Something else is on the clipboard: an address, the id of the app.
        assert_eq!(player_step(&Player::NeedsKey, Some(KEY_PAGE)), Step::OpenKeyPage);
        assert_eq!(player_step(&Player::NeedsKey, Some(ID)), Step::OpenKeyPage);
        assert_eq!(player_step(&Player::NeedsKey, Some(KEY)), Step::TakeKey(KEY.into()));
        assert_eq!(player_step(&Player::Down, Some(KEY)), Step::TakeKey(KEY.into()));
        for player in [Player::Down, Player::Starting, Player::NeedsPairing, Player::Ready] {
            assert!(matches!(player_step(&player, None), Step::Nothing(_)));
        }
        // A connected player is not given another key by a stray press.
        assert!(matches!(player_step(&Player::Ready, Some(KEY)), Step::Nothing(_)));
    }

    #[test]
    fn the_librarys_row_goes_from_the_apps_page_to_the_id_to_the_login() {
        assert_eq!(library_step(&Login::NoClient, None), Step::OpenAppPage);
        assert_eq!(library_step(&Login::NoClient, Some(KEY)), Step::OpenAppPage);
        assert_eq!(library_step(&Login::NoClient, Some(ID)), Step::TakeClient(ID.into()));
        // The choice made on the page of the two ways; it means nothing once there is an app, nor to the player's row.
        assert_eq!(library_step(&Login::NoClient, Some(" car radio: fill in my app form\r\n")), Step::FillAppForm);
        assert_eq!(library_step(&Login::HasClient, Some(FILL)), Step::LogIn);
        assert_eq!(player_step(&Player::NeedsKey, Some(FILL)), Step::OpenKeyPage);
        assert_eq!(library_step(&Login::HasClient, None), Step::LogIn);
        assert_eq!(library_step(&Login::Failed("refused".into()), None), Step::LogIn);
        assert!(matches!(library_step(&Login::Waiting, Some(ID)), Step::Nothing(_)));
        assert!(matches!(library_step(&Login::Connected("ada".into()), None), Step::Nothing(_)));
        // Another app's id copied on purpose: the login is made anew with it.
        assert_eq!(library_step(&Login::Connected("ada".into()), Some(ID)), Step::TakeClient(ID.into()));
    }

    #[test]
    fn the_one_row_leads_through_the_four_steps_and_is_good_only_at_the_end() {
        let row = |player: Player, login: Login| premium_row(&player, &login, None, "X", "GTA VI car radio");
        let ada = || Login::Connected("ada".into());
        // A library that is connected already changes nothing about the player still missing.
        for login in [Login::NoClient, ada()] {
            assert_eq!(row(Player::Missing, login.clone()).state, "Step 1 of 4: the player");
            let key = row(Player::NeedsKey, login);
            assert!(key.state == "Step 2 of 4: your key" && !key.good && key.about.contains("press X again"));
        }
        for player in [Player::Starting, Player::NeedsPairing, Player::Ready, Player::Down] {
            assert_eq!(row(player, Login::NoClient).state, "Step 3 of 4: your library");
        }
        assert_eq!(row(Player::Ready, Login::Failed("Spotify refused the login".into())).about, "Spotify refused the login. X tries again.");
        let pick = row(Player::NeedsPairing, ada());
        assert!(pick.state.starts_with("Step 4 of 4") && pick.about.contains("GTA VI car radio") && !pick.good);
        let done = row(Player::Ready, ada());
        assert!(done.good && done.state == "Connected as ada");
        assert!(row(Player::Ready, Login::NoSaving("ada".into())).good && !row(Player::Ready, Login::Older("ada".into())).good);
        // With the Spotify app as the sound until then, the row says that this is what is heard.
        assert!(premium_row(&Player::Missing, &Login::NoClient, Some(true), "X", "car").about.ends_with("what the Spotify app plays."));
    }

    #[test]
    fn taking_the_one_row_does_the_first_step_that_is_left() {
        let ada = Login::Connected("ada".into());
        assert_eq!(premium_step(&Player::Missing, &ada, None), Step::DownloadPlayer);
        assert_eq!(premium_step(&Player::NeedsKey, &ada, Some(KEY)), Step::TakeKey(KEY.into()));
        assert_eq!(premium_step(&Player::NeedsKey, &Login::NoClient, Some(ID)), Step::OpenKeyPage);
        // The library does not wait for the player to be up or picked.
        for player in [Player::Starting, Player::NeedsPairing, Player::Ready, Player::Down] {
            assert_eq!(premium_step(&player, &Login::NoClient, None), Step::OpenAppPage);
            assert_eq!(premium_step(&player, &Login::NoClient, Some(ID)), Step::TakeClient(ID.into()));
        }
        assert_eq!(premium_step(&Player::Down, &ada, Some(KEY)), Step::TakeKey(KEY.into()));
        for player in [Player::Starting, Player::NeedsPairing, Player::Down, Player::Ready] {
            assert!(matches!(premium_step(&player, &ada, None), Step::Nothing(_)));
        }
        assert_eq!(premium_step(&Player::Ready, &Login::Older("ada".into()), None), Step::LogIn);
    }

    #[test]
    fn what_was_copied_is_told_apart() {
        assert_eq!(client_id("  0123456789ABCDEF0123456789abcdef\r\n").as_deref(), Some(ID));
        assert_eq!(client_id("0123456789abcdef0123456789abcde"), None);
        assert_eq!(client_id("0123456789abcdef0123456789abcdeg"), None);
        assert_eq!(key(&format!(" {KEY} \n")).as_deref(), Ok(KEY));
        assert_eq!(key("   "), Err("Nothing is copied yet"));
        assert_eq!(key(ID), Err("That is a Client ID, not a key"));
        assert_eq!(key("two words that are long enough"), Err("What is copied does not look like a key"));
        assert_eq!(key("short"), Err("What is copied does not look like a key"));
        assert_eq!(key(APP_PAGE), Err("What is copied does not look like a key"));
    }
}
