//! SPEC 7's frame target: the frame API over the whole input, advancing by `used`.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(e) = mp3nav_check::check_frame(data) {
        panic!("{e}");
    }
});
