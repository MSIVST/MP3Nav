//! `check_files [--frame|--stream|--both] [--settings HEX] FILE...` runs the SPEC 7 oracles over
//! files: the frame check on each file, the stream check under `--settings`' prefix, or (without
//! it) under each of the six fixed prefixes (`FIXED_PREFIXES`). One line per run (`FILE frame ok`,
//! `FILE stream:<label> FAIL <why>`); exits 1 on any failure. `--print-settings HEX...` prints the
//! settings each hex prefix decodes to, as JSON, one per line (task 5's Python twin checks itself
//! against this).
use std::process::ExitCode;

use mp3nav_check::settings::{Settings, FIXED_PREFIXES};
use mp3nav_check::{check_frame, check_stream};

fn parse_hex(text: &str) -> Result<Vec<u8>, String> {
    let bytes = text.as_bytes();
    if !bytes.len().is_multiple_of(2) {
        return Err(format!("odd hex length in {text:?}"));
    }
    let digit = |c: u8| -> Result<u8, String> {
        match c {
            b'0'..=b'9' => Ok(c - b'0'),
            b'a'..=b'f' => Ok(c - b'a' + 10),
            b'A'..=b'F' => Ok(c - b'A' + 10),
            _ => Err(format!("bad hex digit in {text:?}")),
        }
    };
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for pair in bytes.as_chunks::<2>().0 {
        out.push(digit(pair[0])? << 4 | digit(pair[1])?);
    }
    Ok(out)
}

fn settings_json(s: &Settings) -> String {
    let seeks: Vec<String> = s.seeks.iter().map(u64::to_string).collect();
    format!(
        "{{\"window\":{},\"reads\":{:?},\"forward\":{},\"capacity\":{},\"seeks\":[{}]}}",
        s.window,
        s.reads.name(),
        s.forward,
        s.capacity,
        seeks.join(",")
    )
}

fn usage() -> ! {
    eprintln!("usage: check_files [--frame|--stream|--both] [--settings HEX] FILE...");
    eprintln!("       check_files --print-settings HEX...");
    std::process::exit(2);
}

fn main() -> ExitCode {
    let mut frame = false;
    let mut stream = false;
    let mut settings: Option<Vec<u8>> = None;
    let mut print_settings = false;
    let mut files: Vec<String> = Vec::new();
    let mut args = std::env::args().skip(1).peekable();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--frame" => frame = true,
            "--stream" => stream = true,
            "--both" => {
                frame = true;
                stream = true;
            }
            "--settings" => {
                let hex = args.next().unwrap_or_else(|| usage());
                settings = Some(parse_hex(&hex).unwrap_or_else(|e| {
                    eprintln!("{e}");
                    std::process::exit(2);
                }));
            }
            "--print-settings" => print_settings = true,
            _ if arg.starts_with("--") => usage(),
            _ => files.push(arg),
        }
    }
    if print_settings {
        if files.is_empty() {
            usage();
        }
        let mut bad = false;
        for text in &files {
            match parse_hex(text) {
                Ok(bytes) => println!("{}", settings_json(&Settings::parse(&bytes).0)),
                Err(e) => {
                    eprintln!("{e}");
                    bad = true;
                }
            }
        }
        return ExitCode::from(u8::from(bad));
    }
    if !frame && !stream {
        frame = true;
        stream = true;
    }
    if files.is_empty() {
        usage();
    }
    let mut failures = 0u32;
    for file in &files {
        let data = match std::fs::read(file) {
            Ok(d) => d,
            Err(e) => {
                println!("{file} FAIL read: {e}");
                failures += 1;
                continue;
            }
        };
        let prefixed = |prefix: &[u8]| -> Vec<u8> {
            let mut v = Vec::with_capacity(prefix.len() + data.len());
            v.extend_from_slice(prefix);
            v.extend_from_slice(&data);
            v
        };
        if frame {
            let input = settings.as_deref().map_or_else(|| data.clone(), prefixed);
            match check_frame(&input) {
                Ok(()) => println!("{file} frame ok"),
                Err(e) => {
                    println!("{file} frame FAIL {e}");
                    failures += 1;
                }
            }
        }
        if stream {
            let runs: Vec<(String, Vec<u8>)> = match &settings {
                Some(prefix) => vec![("settings".to_string(), prefixed(prefix))],
                None => FIXED_PREFIXES
                    .iter()
                    .map(|(label, prefix)| ((*label).to_string(), prefixed(prefix)))
                    .collect(),
            };
            for (label, input) in &runs {
                match check_stream(input) {
                    Ok(()) => println!("{file} stream:{label} ok"),
                    Err(e) => {
                        println!("{file} stream:{label} FAIL {e}");
                        failures += 1;
                    }
                }
            }
        }
    }
    ExitCode::from(u8::from(failures > 0))
}
