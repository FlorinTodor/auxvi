use super::*;

/// A WAV of one level all through, so that what is heard tells which song it is.
fn wav(path: &Path, level: i16, seconds: f64, rate: u32) {
    let frames = (seconds * f64::from(rate)) as u32;
    let mut file = Vec::new();
    file.extend(b"RIFF");
    file.extend((36 + frames * 4).to_le_bytes());
    file.extend(b"WAVEfmt ");
    file.extend(16u32.to_le_bytes());
    file.extend([1, 0, 2, 0]);
    file.extend(rate.to_le_bytes());
    file.extend((rate * 4).to_le_bytes());
    file.extend([4, 0, 16, 0]);
    file.extend(b"data");
    file.extend((frames * 4).to_le_bytes());
    for _ in 0..frames * 2 {
        file.extend(level.to_le_bytes());
    }
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, file).unwrap();
}

struct Case {
    folder: PathBuf,
    local: Arc<Local>,
    stop: Arc<AtomicBool>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl Case {
    fn new(name: &str) -> Case {
        let folder = std::env::temp_dir().join(format!("radio-local-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        for (at, file) in ["Drive/1 one.wav", "Drive/2 two.wav", "Drive/3 three.wav", "Night/4 four.wav", "loose.wav"].iter().enumerate() {
            wav(&folder.join("music").join(file), 1000 * (at as i16 + 1), 1.0, if at == 1 { 44_100 } else { 48_000 });
        }
        std::fs::write(folder.join("music/Drive/cover.jpg"), b"a picture").unwrap();
        std::fs::write(folder.join("music/Drive/broken.mp3"), b"no song").unwrap();
        std::fs::write(folder.join("music/Drive/notes.txt"), b"no song").unwrap();
        let mut case = Case { local: Arc::new(Local::new(folder.join("music"), &folder, |_| {})), folder, stop: Arc::default(), worker: None };
        case.start();
        case
    }

    fn start(&mut self) {
        let (local, stop) = (self.local.clone(), self.stop.clone());
        self.worker = Some(std::thread::spawn(move || local.run(&stop)));
        let began = Instant::now();
        while self.local.count().is_none() || self.local.inner().unnamed {
            assert!(began.elapsed().as_secs() < 10);
            std::thread::yield_now();
        }
    }

    fn end(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        self.local.wake();
        self.worker.take().unwrap().join().unwrap();
    }

    /// The song that is heard next, by its level; the game asks as it does, a little at a time.
    fn heard(&self) -> i16 {
        let began = Instant::now();
        loop {
            let mut out = [0i16; 512];
            self.local.fill(&mut out, true);
            // The last of a full piece: a converted song comes in over its first few samples.
            if out[511] != 0 && self.local.now().seconds > 0.03 {
                return (f32::from(out[511]) / 1000.0).round() as i16;
            }
            assert!(began.elapsed().as_secs() < 10, "nothing is heard");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// The songs heard from here on, `count` of them.
    fn row(&self, count: usize) -> Vec<String> {
        let mut titles: Vec<String> = Vec::new();
        let began = Instant::now();
        while titles.len() < count {
            assert!(began.elapsed().as_secs() < 20, "only {titles:?}");
            let mut out = [0i16; 4096];
            self.local.fill(&mut out, true);
            let title = self.local.now().title;
            if out.iter().any(|sample| *sample != 0) && titles.last() != Some(&title) {
                titles.push(title);
            }
            std::thread::sleep(Duration::from_micros(300));
        }
        titles
    }
}

impl Drop for Case {
    fn drop(&mut self) {
        if self.worker.is_some() && !std::thread::panicking() {
            self.end();
        }
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

#[test]
fn folders_are_playlists_and_what_is_no_song_is_left_out() {
    let case = Case::new("lists");
    let lists = case.local.playlists();
    assert_eq!(lists.iter().map(|list| (list.title.as_str(), list.count)).collect::<Vec<_>>(), [("All songs", 5), ("Drive", 3), ("Night", 1)]);
    let songs = case.local.tracks(&lists[1].uri);
    assert_eq!(songs.iter().map(|song| song.title.as_str()).collect::<Vec<_>>(), ["1 one", "2 two", "3 three"]);
    assert!((songs[1].seconds - 1.0).abs() < 0.01);
    assert_eq!(cover(&lists[1].image).unwrap(), b"a picture");
    assert!(lists[2].image.is_empty() && case.local.albums().is_empty() && case.local.tracks("local:playlist:none").is_empty());
}

#[test]
fn a_list_plays_in_its_order_and_a_picked_song_goes_on_from_there() {
    let case = Case::new("order");
    let drive = case.local.playlists()[1].uri.clone();
    assert!(case.local.now().paused && case.local.now().uri.is_empty());
    assert!(case.local.play(&drive, None));
    assert_eq!(case.row(4), ["1 one", "2 two", "3 three", "1 one"]);
    let second = case.local.tracks(&drive)[1].uri.clone();
    assert!(case.local.play(&second, Some(&drive)));
    assert_eq!(case.heard(), 2);
    case.local.skip(true);
    assert_eq!(case.heard(), 3);
    // Near its start: the one before.
    case.local.skip(false);
    assert_eq!(case.heard(), 2);
    assert!(!case.local.play("local:track:99", None) && !case.local.play("spotify:track:1", None));
}

#[test]
fn shuffled_every_song_comes_once_and_in_order_again_it_goes_on_from_the_one_that_plays() {
    let case = Case::new("shuffle");
    assert!(case.local.toggle_shuffle());
    assert!(case.local.play(ALL, None));
    let mut row = case.row(5);
    row.sort();
    assert_eq!(row, ["1 one", "2 two", "3 three", "4 four", "loose"]);
    let drive = case.local.playlists()[1].uri.clone();
    let first = case.local.tracks(&drive)[0].uri.clone();
    case.local.play(&first, Some(&drive));
    assert_eq!(case.local.now().title, "1 one");
    assert!(!case.local.toggle_shuffle());
    assert_eq!(case.local.now().title, "1 one");
    assert_eq!(case.local.coming(5).iter().map(|song| song.title.as_str()).collect::<Vec<_>>(), ["2 two", "3 three"]);
    // On the last one the list goes around.
    case.local.play(&case.local.tracks(&drive)[2].uri, Some(&drive));
    assert_eq!(case.local.coming(5).iter().map(|song| song.title.as_str()).collect::<Vec<_>>(), ["1 one", "2 two"]);
}

#[test]
fn a_queued_song_comes_first_and_the_list_goes_on_after_it() {
    let case = Case::new("queue");
    let lists = case.local.playlists();
    case.local.play(&lists[1].uri, None);
    assert!(case.local.add(&case.local.tracks(&lists[2].uri)[0].uri));
    assert_eq!(case.row(3), ["1 one", "4 four", "2 two"]);
}

#[test]
fn repeated_or_not_at_the_end_of_the_list() {
    let case = Case::new("repeat");
    let night = case.local.playlists()[2].uri.clone();
    // All, then one, then off.
    assert_eq!(case.local.step_repeat(), Repeat::One);
    assert_eq!(case.local.step_repeat(), Repeat::Off);
    case.local.play(&night, None);
    assert_eq!(case.heard(), 4);
    let began = Instant::now();
    while !case.local.now().paused {
        assert!(began.elapsed().as_secs() < 10);
        case.local.fill(&mut [0; 4096], true);
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(case.local.now().seconds < 0.1);
}

#[test]
fn nothing_moves_on_while_paused_or_while_only_another_car_is_on_the_station() {
    let case = Case::new("pause");
    case.local.play(ALL, None);
    case.heard();
    let at = case.local.now().seconds;
    for own in [false, true] {
        if own {
            assert!(case.local.toggle_pause());
        }
        let mut out = [7i16; 512];
        case.local.fill(&mut out, own);
        assert!(out.iter().all(|sample| *sample == 0));
        assert_eq!(case.local.now().seconds, at);
    }
    assert!(!case.local.toggle_pause());
    case.heard();
    assert!(case.local.now().seconds > at);
    case.local.seek_by(0.3);
    assert!(case.local.now().seconds > at + 0.3);
}

#[test]
fn it_is_where_it_was_left_at_the_next_start_and_a_folder_read_again_keeps_the_song() {
    let mut case = Case::new("again");
    let drive = case.local.playlists()[1].uri.clone();
    let second = case.local.tracks(&drive)[1].uri.clone();
    case.local.play(&second, Some(&drive));
    case.heard();
    case.local.step_volume(false);
    // A song that sorts before it is put into the folder.
    wav(&case.folder.join("music/Drive/0 zero.wav"), 9000, 1.0, 48_000);
    case.local.read_again();
    while case.local.count().is_none() {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!((case.local.now().title.as_str(), case.local.now().paused), ("2 two", false));
    case.end();
    case.stop = Arc::default();
    case.local = Arc::new(Local::new(case.folder.join("music"), &case.folder, |_| {}));
    case.start();
    let now = case.local.now();
    assert_eq!((now.title.as_str(), now.paused, now.volume), ("2 two", true, 92));
}

#[test]
fn a_folder_that_is_not_there_is_an_empty_station() {
    let local = Local::new("Z:/no/such/folder".into(), &std::env::temp_dir().join("radio-local-none"), |_| {});
    local.read_folder(&AtomicBool::new(false), &mut Some(String::new()));
    assert_eq!((local.count(), local.playlists().len()), (Some(0), 0));
    assert!(local.toggle_pause());
    local.skip(true);
    local.fill(&mut [0; 64], true);
}

#[test]
fn what_the_songs_say_of_themselves_is_read_once_and_again_when_a_file_changed() {
    let mut case = Case::new("names");
    case.end();
    let note = case.folder.join(NAMES);
    let text = std::fs::read_to_string(&note).unwrap();
    // The one that is no song is known as such, so that it is not opened at every start.
    assert_eq!((text.lines().count(), text.lines().filter(|line| line.split('\t').count() == 3).count()), (7, 1));
    let named = text.replace("\t0\t0\t\t\t", "\t0\t0\tNoted\tSomebody\tAn album");
    std::fs::write(&note, named).unwrap();
    case.stop = Arc::default();
    case.local = Arc::new(Local::new(case.folder.join("music"), &case.folder, |_| {}));
    case.start();
    let titles = |case: &Case| case.local.tracks(ALL).into_iter().map(|song| song.title).collect::<Vec<_>>();
    assert_eq!((titles(&case), case.local.albums().len()), (vec!["Noted".to_string(); 5], 1));
    wav(&case.folder.join("music/Night/4 four.wav"), 4000, 2.0, 48_000);
    case.local.read_again();
    while case.local.count().is_none() || case.local.inner().unnamed {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(titles(&case).iter().filter(|title| *title == "Noted").count(), 4);
    assert!(titles(&case).contains(&"4 four".to_string()));
}

#[test]
fn songs_play_before_their_names_are_read() {
    let case = Case::new("early");
    let songs = vec![Found { path: case.folder.join("music/loose.wav"), stamp: [1, 1], beside: None }.song(None)];
    case.local.put(Shelf::of(&case.folder.join("music"), songs), &mut None, true);
    assert_eq!((case.local.count(), case.local.rows("A")[1].state.as_str()), (Some(1), "1 song, reading names"));
    assert!(case.local.play(ALL, None));
    assert_eq!(case.heard(), 5);
}

/// By hand, over a folder of real songs: `MUSIC=<folder> cargo test --release how_loud -- --ignored --nocapture`.
#[test]
#[ignore]
fn how_loud_real_songs_are_made() {
    let mut found = Vec::new();
    files(Path::new(&std::env::var("MUSIC").unwrap()), 0, &mut found);
    for file in found {
        let began = Instant::now();
        println!("{:+.1} dB in {} ms: {}", 20.0 * level(&file.path).log10(), began.elapsed().as_millis(), file.path.display());
    }
}
