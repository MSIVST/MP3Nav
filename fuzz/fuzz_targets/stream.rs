//! SPEC 7's stream target: the first 8 bytes are settings (`Settings::parse`), the rest is the
//! input, exercised through the read pattern, capacity and seeks they select.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(e) = mp3nav_check::check_stream(data) {
        panic!("{e}");
    }
});
