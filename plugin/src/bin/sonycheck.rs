//! `sony` tried without the game on a real DualShock 4 or DualSense: opened to be read only, as the runner does.
//!
//!   sonycheck <HID device path> [dualsense [<seconds to watch what is pressed>]]
use std::ffi::c_void;
use std::time::Duration;

use spotify_radio::hold::{self, DOWN, RIGHT, Stick, Told, UP};
use spotify_radio::sony;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateFileW(name: *const u16, access: u32, share: u32, security: *const c_void, how: u32, flags: u32, template: *const c_void) -> *mut c_void;
    fn CreateEventW(security: *const c_void, manual: i32, set: i32, name: *const u16) -> *mut c_void;
    fn ReadFile(file: *mut c_void, buffer: *mut u8, length: u32, got: *mut u32, overlapped: *mut c_void) -> i32;
    fn GetOverlappedResultEx(file: *mut c_void, overlapped: *const c_void, got: *mut u32, wait: u32, alertable: i32) -> i32;
}

#[link(name = "hid")]
unsafe extern "system" {
    fn HidD_GetFeature(file: *mut c_void, buffer: *mut u8, length: u32) -> u8;
}

fn main() {
    let path: Vec<u16> = std::env::args().nth(1).expect("the device's path").encode_utf16().chain([0]).collect();
    let file = unsafe { CreateFileW(path.as_ptr(), 0x8000_0000, 3, std::ptr::null(), 3, 0x4000_0000, std::ptr::null()) };
    assert!(file as isize != -1, "cannot open it");
    assert!(sony::install(), "the two are not in the import table");
    let event = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
    let one = || {
        let (mut report, mut got) = (vec![0u8; 547], 0u32);
        let mut overlapped = [0usize, 0, 0, event as usize];
        unsafe { ReadFile(file, report.as_mut_ptr(), report.len() as u32, std::ptr::null_mut(), overlapped.as_mut_ptr().cast()) };
        assert!(unsafe { GetOverlappedResultEx(file, overlapped.as_ptr().cast(), &mut got, 3000, 0) } != 0, "no report");
        report.truncate(got as usize);
        report
    };
    let dualsense = std::env::args().nth(2).is_some_and(|kind| kind == "dualsense");
    let told = |report: &[u8]| {
        let (at, buttons) = match report[0] {
            0x11 => (3, 7),
            0x31 => (2, 9),
            _ if dualsense && report.len() == 64 => (1, 8),
            _ => (1, 5),
        };
        (report[0], report[at + 2], report[at + 3], report[buttons] & 0xF)
    };
    let plain = one();
    println!("as it is:  id, right stick, d-pad {:?}, {} bytes; the plugin sees {:?}", told(&plain), plain.len(), sony::read());
    assert!(sony::read().is_some(), "the plugin sees no pad");
    if dualsense {
        // The runners ask for this, and a DualSense sends its whole reports over Bluetooth from then on.
        let mut pairing = [0u8; 64];
        pairing[0] = 0x05;
        println!("asked for its whole reports: {}", unsafe { HidD_GetFeature(file, pairing.as_mut_ptr(), 41) } != 0);
        (0..20).for_each(|_| drop(one()));
        let whole = one();
        println!("its reports are now {:#04x}, {} bytes; the plugin sees {:?}", whole[0], whole.len(), sony::read());
    }
    if let Some(seconds) = std::env::args().nth(3).and_then(|seconds| seconds.parse().ok()) {
        return watch(&one, seconds);
    }
    hold::ask(Told { hidden: UP | DOWN | RIGHT, menu: true, stick: Stick::Hidden, triggers: true }, true);
    let held = one();
    println!("in panel:  id, right stick, d-pad {:?}; the plugin sees {:?}", told(&held), sony::read());
    assert_eq!((told(&held).1, told(&held).2, told(&held).3), (128, 128, 6));
    std::thread::sleep(Duration::from_millis(300));
    println!("let go:    id, right stick, d-pad {:?}", { one(); told(&one()) });
    sony::uninstall();
    one();
    println!("OK");
}

/// What is pressed, as the plugin has it, and what the runner is left with while the panel is open.
fn watch(one: &dyn Fn() -> Vec<u8>, seconds: u64) {
    const NAMES: [(u16, &str); 14] = [(UP, "Up"), (DOWN, "Down"), (hold::LEFT, "Left"), (RIGHT, "Right"), (0x10, "Options"), (0x20, "Create"), (0x40, "L3"), (hold::RS, "R3"), (hold::LB, "L1"), (hold::RB, "R1"), (hold::A, "Cross"), (hold::B, "Circle"), (hold::X, "Square"), (hold::Y, "Triangle")];
    let (until, mut before) = (std::time::Instant::now() + Duration::from_secs(seconds), (0, 0, 0, 0, 0));
    println!("watching for {seconds} s");
    while std::time::Instant::now() < until {
        hold::ask(Told { hidden: UP | DOWN | RIGHT | hold::RS | hold::LB | hold::RB | hold::A | hold::B | hold::X | hold::Y, menu: true, stick: Stick::Hidden, triggers: true }, true);
        let report = one();
        let Some((buttons, lt, rt, [.., x, y])) = sony::read() else { continue };
        let now = (buttons, lt / 128, rt / 128, x / 20000, y / 20000);
        if now != before {
            before = now;
            let names: Vec<&str> = NAMES.iter().filter(|(bit, _)| buttons & bit != 0).map(|(_, name)| *name).collect();
            println!("plugin: {names:?} L2 {lt} R2 {rt} right stick {x} {y} | the runner's report {:#04x}: {:02x?}", report[0], &report[..12]);
        }
    }
}
