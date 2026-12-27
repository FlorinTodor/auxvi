//! A DualShock 4 the runner reads by itself, as a HID device: neither Windows' XInput nor the loader shows it.
//! Its reports are looked at where the runner takes them (`ReadFile`, then `GetOverlappedResultEx`): the plugin
//! gets the buttons from there, and what `hold` keeps from the game is taken out of the report before the
//! runner sees it. Only pointers in the runner's import table are changed.

use std::cell::Cell;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

use crate::hold::{self, A, B, DOWN, LEFT, RIGHT, Stick, UP, X, Y};

/// Without a report for this long there is no pad.
const STALE: u64 = 500;
const LT: u16 = 0x04;
const RT: u16 = 0x08;
/// The first button byte's face buttons, and the second one's, as XInput's bits.
const FACE: [(u8, u16); 4] = [(0x10, X), (0x20, A), (0x40, B), (0x80, Y)];
const REST: [(u8, u16); 6] = [(0x01, 0x0100), (0x02, 0x0200), (0x10, 0x0020), (0x20, 0x0010), (0x40, 0x0040), (0x80, 0x0080)];
/// The D-pad's eight ways, clockwise from up; 8 is let go.
const HAT: [u16; 8] = [UP, UP | RIGHT, RIGHT, RIGHT | DOWN, DOWN, DOWN | LEFT, LEFT, LEFT | UP];

/// Buttons, triggers and the right stick (up is more), as XInput has them.
pub type Seen = (u16, u8, u8, [i16; 4]);

static SEEN: AtomicU64 = AtomicU64::new(0);
static SEEN_AT: AtomicU64 = AtomicU64::new(0);
static TRIED: AtomicBool = AtomicBool::new(false);
static READ_REAL: AtomicUsize = AtomicUsize::new(0);
static READ_AT: AtomicUsize = AtomicUsize::new(0);
static DONE_REAL: AtomicUsize = AtomicUsize::new(0);
static DONE_AT: AtomicUsize = AtomicUsize::new(0);

thread_local! {
    /// The read this thread waits for: its OVERLAPPED, the buffer and its length.
    static READING: Cell<(usize, usize, usize)> = const { Cell::new((0, 0, 0)) };
    /// The handle asked about last, and whether it is a DualShock 4.
    static KNOWN: Cell<(usize, bool)> = const { Cell::new((0, false)) };
}

/// The pad the listener uses is this one: the panel shows its signs, not an Xbox pad's.
pub static SHOWN: AtomicBool = AtomicBool::new(false);

/// What a button named as on an Xbox pad is called here.
pub fn name(button: &str) -> &str {
    if !SHOWN.load(Ordering::Relaxed) {
        return button;
    }
    match button {
        "A" => "Cross",
        "B" => "Circle",
        "X" => "Square",
        "Y" => "Triangle",
        "LT" => "L2",
        "RT" => "R2",
        other => other,
    }
}

type Read = unsafe extern "system" fn(*mut c_void, *mut u8, u32, *mut u32, *mut c_void) -> i32;
type Done = unsafe extern "system" fn(*mut c_void, *const c_void, *mut u32, u32, i32) -> i32;

/// Where the sticks, the triggers and the buttons are in a report.
fn places(report: &[u8]) -> Option<(usize, usize, usize)> {
    let places = match report.first()? {
        0x01 => (1, 8, 5),
        0x11 => (3, 10, 7),
        _ => return None,
    };
    (report.len() >= places.1 + 2).then_some(places)
}

fn parse(report: &[u8]) -> Option<Seen> {
    let (sticks, triggers, buttons) = places(report)?;
    let axis = |at: usize, sign: i32| ((i32::from(report[at]) - 128) * 256 * sign).clamp(-32768, 32767) as i16;
    let (first, second) = (report[buttons], report[buttons + 1]);
    let mut all = HAT.get(usize::from(first & 0xF)).copied().unwrap_or(0);
    all |= FACE.iter().filter(|(bit, _)| first & bit != 0).fold(0, |all, (_, button)| all | button);
    all |= REST.iter().filter(|(bit, _)| second & bit != 0).fold(0, |all, (_, button)| all | button);
    Some((all, report[triggers], report[triggers + 1], [axis(sticks, 1), axis(sticks + 1, -1), axis(sticks + 2, 1), axis(sticks + 3, -1)]))
}

/// The report as the game is to see it.
fn edit(report: &mut [u8], hidden: u16, menu: bool, kept: u8, no_triggers: bool) {
    let (Some((sticks, triggers, buttons)), Some((pressed, ..))) = (places(report), parse(report)) else {
        return;
    };
    let mut told = hold::edited(pressed, hidden, menu);
    if menu {
        told &= !RIGHT;
    }
    let way = told & (UP | DOWN | LEFT | RIGHT);
    let hat = HAT.iter().position(|one| *one == way).unwrap_or(8) as u8;
    report[buttons] = FACE.iter().filter(|(_, button)| told & button != 0).fold(hat, |all, (bit, _)| all | bit);
    // Down is more here.
    if kept == Stick::Hidden as u8 {
        report[sticks + 2] = 128;
        report[sticks + 3] = 128;
    } else if kept == Stick::NoDown as u8 {
        report[sticks + 3] = report[sticks + 3].min(128);
    }
    if no_triggers {
        report[triggers..triggers + 2].fill(0);
        report[buttons + 1] &= !((LT | RT) as u8);
    }
}

unsafe extern "system" fn read_file(file: *mut c_void, buffer: *mut u8, length: u32, got: *mut u32, overlapped: *mut c_void) -> i32 {
    if !overlapped.is_null() {
        READING.set((overlapped as usize, buffer as usize, length as usize));
    }
    let real: Read = unsafe { std::mem::transmute(READ_REAL.load(Ordering::Acquire)) };
    // Nothing after this: the caller asks for the last error.
    unsafe { real(file, buffer, length, got, overlapped) }
}

unsafe extern "system" fn read_done(file: *mut c_void, overlapped: *const c_void, got: *mut u32, wait: u32, alertable: i32) -> i32 {
    let real: Done = unsafe { std::mem::transmute(DONE_REAL.load(Ordering::Acquire)) };
    let done = unsafe { real(file, overlapped, got, wait, alertable) };
    let (reading, buffer, length) = READING.get();
    if done == 0 || reading != overlapped as usize || buffer == 0 || got.is_null() {
        return done;
    }
    READING.set((0, 0, 0));
    if !is_dualshock(file) {
        return done;
    }
    let report = unsafe { std::slice::from_raw_parts_mut(buffer as *mut u8, length.min(*got as usize)) };
    if let Some((buttons, lt, rt, [_, _, x, y])) = parse(report) {
        let packed = u64::from(buttons) | u64::from(lt) << 16 | u64::from(rt) << 24 | u64::from(x as u16) << 32 | u64::from(y as u16) << 48;
        SEEN.store(packed, Ordering::Relaxed);
        SEEN_AT.store(hold::now(), Ordering::Release);
        if let Some((hidden, menu, kept, no_triggers)) = hold::for_pad() {
            edit(report, hidden, menu, kept, no_triggers);
        }
    }
    done
}

fn is_dualshock(file: *mut c_void) -> bool {
    let (known, answer) = KNOWN.get();
    if known == file as usize {
        return answer;
    }
    let mut about = Attributes { size: size_of::<Attributes>() as u32, vendor: 0, product: 0, version: 0 };
    let answer = unsafe { HidD_GetAttributes(file, &mut about) } != 0 && about.vendor == 0x054C && [0x05C4, 0x09CC, 0x0BA0].contains(&about.product);
    KNOWN.set((file as usize, answer));
    answer
}

/// The pad as it is pressed, past what the game is told.
pub fn read() -> Option<Seen> {
    let at = SEEN_AT.load(Ordering::Acquire);
    if at == 0 || hold::now().saturating_sub(at) > STALE {
        return None;
    }
    let seen = SEEN.load(Ordering::Relaxed);
    Some((seen as u16, (seen >> 16) as u8, (seen >> 24) as u8, [0, 0, (seen >> 32) as u16 as i16, (seen >> 48) as u16 as i16]))
}

/// Puts both in, once. True when both stand.
pub fn install() -> bool {
    if !TRIED.swap(true, Ordering::SeqCst) {
        unsafe {
            if let (Some(read), Some(done)) = (hold::import(c"ReadFile"), hold::import(c"GetOverlappedResultEx")) {
                hold::put(read, read_file as Read as usize, &READ_REAL, &READ_AT);
                hold::put(done, read_done as Done as usize, &DONE_REAL, &DONE_AT);
            }
        }
    }
    READ_AT.load(Ordering::Acquire) != 0 && DONE_AT.load(Ordering::Acquire) != 0
}

/// Takes them out, and waits for a read that is still in ours (the runner waits half a second at most).
pub fn uninstall() {
    let out = unsafe { [hold::take_out(&READ_AT, read_file as Read as usize, &READ_REAL), hold::take_out(&DONE_AT, read_done as Done as usize, &DONE_REAL)] };
    if out.contains(&true) {
        std::thread::sleep(std::time::Duration::from_millis(600));
    }
}

#[repr(C)]
struct Attributes {
    size: u32,
    vendor: u16,
    product: u16,
    version: u16,
}

#[link(name = "hid")]
unsafe extern "system" {
    fn HidD_GetAttributes(file: *mut c_void, about: *mut Attributes) -> u8;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(id: u8, first: u8, second: u8, right: [u8; 2], triggers: [u8; 2]) -> Vec<u8> {
        let mut all = vec![0u8; 78];
        all[0] = id;
        let (sticks, at, buttons) = places(&all).unwrap();
        all[sticks..sticks + 4].copy_from_slice(&[128, 128, right[0], right[1]]);
        all[at..at + 2].copy_from_slice(&triggers);
        (all[buttons], all[buttons + 1]) = (first, second);
        all
    }

    #[test]
    fn a_report_is_read_as_xinput_has_it() {
        for id in [0x01, 0x11] {
            assert_eq!(parse(&report(id, 8, 0, [128, 128], [0, 0])), Some((0, 0, 0, [0; 4])));
            assert_eq!(parse(&report(id, 6 | 0x20, 0x01, [255, 0], [9, 200])), Some((LEFT | A | 0x0100, 9, 200, [0, 0, 32512, 32767])));
            assert_eq!(parse(&report(id, 3 | 0xD0, 0xF2, [0, 255], [0, 0])).unwrap().0, RIGHT | DOWN | X | B | Y | 0x02F0);
        }
        assert_eq!((parse(&[]), parse(&[1; 9]), parse(&[0x31; 78])), (None, None, None));
    }

    #[test]
    fn the_game_sees_the_menu_held_and_not_what_is_the_panels() {
        for id in [0x01, 0x11] {
            let mut all = report(id, 2 | 0x20 | 0x10, 0x0D, [200, 220], [90, 91]);
            edit(&mut all, UP | DOWN | RIGHT | A | B, true, Stick::Hidden as u8, true);
            assert_eq!(all, report(id, 6 | 0x10, 0x01, [128, 128], [0, 0]));
            let mut looked = report(id, 6, 0, [10, 220], [5, 6]);
            edit(&mut looked, DOWN, false, Stick::NoDown as u8, false);
            assert_eq!(looked, report(id, 6, 0, [10, 128], [5, 6]));
            let mut same = report(id, 1 | 0xF0, 0xFF, [1, 2], [3, 4]);
            edit(&mut same, 0, false, Stick::Seen as u8, false);
            assert_eq!(same, report(id, 1 | 0xF0, 0xFF, [1, 2], [3, 4]));
        }
    }
}
