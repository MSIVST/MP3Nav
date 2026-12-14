//! `stream_dump IN OUT.pcm [--window N] [--reads whole|one|ragged] [--forward] [--capacity N] [--seek SAMPLE]`:
//! opens IN as a stream, writes the interleaved s16le PCM of every `read` to OUT.pcm and prints
//! one JSON line: `open` and `end` (the last `read`) as the call's C result (samples for `Ok(n)`,
//! -1 format, -2 unsupported, -3 decode, -4 argument), `channels`, `rate`, `duration` (-1 unknown),
//! `exact`, `samples` (per channel) and `skipped`. With `--seek`, the stream seeks to SAMPLE after
//! open and reads from there to the end; `seek` (same codes), `seek_tell` (`tell()` right after
//! the seek) and `seek_skipped` (`skipped_frames()` right after the seek) are added to the line.
#[path = "../tests/common/mod.rs"]
mod common;

use common::{Out, Reads, stream_seek_all};
use mp3nav_core::stream::StreamError;

fn code(r: Result<usize, StreamError>) -> i32 {
    match r {
        Ok(n) => n as i32,
        Err(StreamError::Format) => -1,
        Err(StreamError::Unsupported) => -2,
        Err(StreamError::Decode) => -3,
        Err(StreamError::Arg) => -4,
    }
}

fn usage() -> ! {
    eprintln!(
        "usage: stream_dump IN OUT.pcm [--window N] [--reads whole|one|ragged] [--forward] [--capacity N] [--seek SAMPLE]"
    );
    std::process::exit(2);
}

fn main() {
    let mut args = std::env::args().skip(1);
    let (Some(input), Some(output)) = (args.next(), args.next()) else {
        usage()
    };
    let (mut window, mut capacity, mut reads, mut forward) =
        (8192usize, 1152usize, Reads::Whole, false);
    let mut seek = None;
    while let Some(a) = args.next() {
        let mut number = || {
            args.next()
                .and_then(|v| v.parse::<usize>().ok())
                .unwrap_or_else(|| usage())
        };
        match a.as_str() {
            "--window" => window = number(),
            "--capacity" => capacity = number(),
            "--forward" => forward = true,
            "--seek" => {
                seek = Some(
                    args.next()
                        .and_then(|v| v.parse::<u64>().ok())
                        .unwrap_or_else(|| usage()),
                )
            }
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
    let (o, seeked): (Out, _) = stream_seek_all(&data, window, reads, forward, capacity, seek);
    let raw: Vec<u8> = o.pcm.iter().flat_map(|s| s.to_le_bytes()).collect();
    std::fs::write(&output, raw).unwrap_or_else(|e| {
        eprintln!("{output}: {e}");
        std::process::exit(1);
    });
    println!(
        "{{\"open\":{},\"channels\":{},\"rate\":{},\"duration\":{},\"exact\":{},\"samples\":{},\"skipped\":{},\"end\":{}{}}}",
        code(o.open.map(|_| 0)),
        o.channels,
        o.rate,
        o.duration.map_or(-1, |d| d as i64),
        o.exact as u8,
        o.count(),
        o.skipped,
        code(o.end),
        seek.map_or(String::new(), |_| format!(
            ",\"seek\":{},\"seek_tell\":{},\"seek_skipped\":{}",
            code(seeked.map(|_| 0)),
            o.seek_tell,
            o.seek_skipped
        )),
    );
}
