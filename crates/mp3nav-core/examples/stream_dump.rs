//! `stream_dump IN OUT.pcm [--window N] [--reads whole|one|ragged] [--forward] [--capacity N]`:
//! opens IN as a stream, writes the interleaved s16le PCM of every `read` to OUT.pcm and prints
//! one JSON line: `open` and `end` (the last `read`) as the C values (0 = ok, -1 format,
//! -2 unsupported, -3 decode, -4 argument), `channels`, `rate`, `duration` (-1 unknown), `exact`,
//! `samples` (per channel) and `skipped`.
#[path = "../tests/common/mod.rs"]
mod common;

use common::{stream_all, Out, Reads};
use mp3nav_core::stream::StreamError;

fn code(r: Result<usize, StreamError>) -> i32 {
    match r {
        Ok(_) => 0,
        Err(StreamError::Format) => -1,
        Err(StreamError::Unsupported) => -2,
        Err(StreamError::Decode) => -3,
        Err(StreamError::Arg) => -4,
    }
}

fn usage() -> ! {
    eprintln!(
        "usage: stream_dump IN OUT.pcm [--window N] [--reads whole|one|ragged] [--forward] [--capacity N]"
    );
    std::process::exit(2);
}

fn main() {
    let mut args = std::env::args().skip(1);
    let (Some(input), Some(output)) = (args.next(), args.next()) else { usage() };
    let (mut window, mut capacity, mut reads, mut forward) = (8192usize, 1152usize, Reads::Whole, false);
    while let Some(a) = args.next() {
        let mut number = || args.next().and_then(|v| v.parse::<usize>().ok()).unwrap_or_else(|| usage());
        match a.as_str() {
            "--window" => window = number(),
            "--capacity" => capacity = number(),
            "--forward" => forward = true,
            "--reads" => {
                reads = match args.next().as_deref() {
                    Some("whole") => Reads::Whole,
                    Some("one") => Reads::One,
                    Some("ragged") => Reads::Ragged,
                    _ => usage(),
                }
            }
            _ => usage(),
        }
    }
    if capacity == 0 {
        usage();
    }
    let data = std::fs::read(&input).unwrap_or_else(|e| {
        eprintln!("{input}: {e}");
        std::process::exit(1);
    });
    let o: Out = stream_all(&data, window, reads, forward, capacity);
    let raw: Vec<u8> = o.pcm.iter().flat_map(|s| s.to_le_bytes()).collect();
    std::fs::write(&output, raw).unwrap_or_else(|e| {
        eprintln!("{output}: {e}");
        std::process::exit(1);
    });
    println!(
        "{{\"open\":{},\"channels\":{},\"rate\":{},\"duration\":{},\"exact\":{},\"samples\":{},\"skipped\":{},\"end\":{}}}",
        code(o.open.map(|_| 0)),
        o.channels,
        o.rate,
        o.duration.map_or(-1, |d| d as i64),
        o.exact as u8,
        o.count(),
        o.skipped,
        code(o.end),
    );
}
