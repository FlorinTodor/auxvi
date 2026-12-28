//! `sony` tried without the game on a real DualShock 4 or DualSense: opened to be read only, as the runner does.
//!
//!   sonycheck <HID device path> [dualsense]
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
