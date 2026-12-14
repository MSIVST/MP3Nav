//! `work_dump [--frame | --stream] [--window N] [--forward] [--frames] [--seek T]... FILE...`
//! (needs the `work` feature):
//! decodes each FILE to the end through the frame API or the stream API (default, whole reads,
//! capacity 1,152), then, on the stream, seeks to each T and reads 4 times. Every call's work
//! counters are checked against `docs/bounded-work.md`'s invariants (`Work::check`). Prints one
//! line per file, `name calls=N worst_scan=x/y worst_moved=x/y pcm=<sha256> ok` (the worst call's
//! count over its limit; the SHA-256 of the PCM decoded before any seek), or
//! `FAIL name:call Work {..} why`; exits 1 on any failure.
#[path = "../tests/common/mod.rs"]
mod common;

use common::{Reads, source};
use mp3nav_core::decoder::{DecodeError, Decoder};
use mp3nav_core::stream::Stream;
use mp3nav_core::work::{A, Work};

fn usage() -> ! {
    eprintln!("usage: work_dump [--frame | --stream] [--window N] [--seek T]... FILE...");
    std::process::exit(2);
}

/// SHA-256 (FIPS 180-4) of `data`.
fn sha256(data: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&((data.len() as u64) * 8).to_be_bytes());
    for block in msg.chunks(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes(block[4 * i..4 * i + 4].try_into().unwrap());
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let mut v = h;
        for i in 0..64 {
            let s1 = v[4].rotate_right(6) ^ v[4].rotate_right(11) ^ v[4].rotate_right(25);
            let ch = (v[4] & v[5]) ^ (!v[4] & v[6]);
            let t1 = v[7]
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = v[0].rotate_right(2) ^ v[0].rotate_right(13) ^ v[0].rotate_right(22);
            let maj = (v[0] & v[1]) ^ (v[0] & v[2]) ^ (v[1] & v[2]);
            let t2 = s0.wrapping_add(maj);
            v = [
                t1.wrapping_add(t2),
                v[0],
                v[1],
                v[2],
                v[3].wrapping_add(t1),
                v[4],
                v[5],
                v[6],
            ];
        }
        for (a, b) in h.iter_mut().zip(v) {
            *a = a.wrapping_add(b);
        }
    }
    h.iter().map(|x| format!("{x:08x}")).collect()
}

/// The checks of one file: the worst call of each invariant (count, limit) and the first failure.
struct Checks {
    window: usize,
    calls: usize,
    frames: Vec<u64>,
    scan: (u64, u64),
    moved: (u64, u64),
    fail: Option<String>,
}

impl Checks {
    fn new(window: usize) -> Self {
        Checks {
            window,
            calls: 0,
            frames: Vec::new(),
            scan: (0, 1),
            moved: (0, 1),
            fail: None,
        }
    }

    fn call(&mut self, call: &str, w: Work) {
        self.calls += 1;
        self.frames.push(w.frames);
        let scan = (w.scan, (3 * w.bytes + 64 * w.cands).max(1));
        let moved = (
            w.moved,
            (A * w.bytes + self.window as u64 * (w.frames + 2)).max(1),
        );
        // Worst = highest count / limit (compared by cross-multiplying).
        if u128::from(scan.0) * u128::from(self.scan.1)
            > u128::from(self.scan.0) * u128::from(scan.1)
        {
            self.scan = scan;
        }
        if u128::from(moved.0) * u128::from(self.moved.1)
            > u128::from(self.moved.0) * u128::from(moved.1)
        {
            self.moved = moved;
        }
        if let (Err(why), None) = (w.check(self.window), &self.fail) {
            self.fail = Some(format!("{call} {w:?} {why}"));
        }
    }
}

fn frame_run(data: &[u8], c: &mut Checks) -> Vec<i16> {
    let mut dec = Box::new(Decoder::new());
    let mut buf = vec![0i16; 2 * 1152];
    let mut pcm = Vec::new();
    let mut pos = 0;
    while pos < data.len() {
        let d = dec.decode_frame(&data[pos..], &mut buf);
        c.call(&format!("frame@{pos}"), dec.work());
        if let Ok((n, info)) = d.result {
            pcm.extend_from_slice(&buf[..n * info.channels as usize]);
        }
        if d.result == Err(DecodeError::Truncated) || d.used == 0 {
            break;
        }
        pos += d.used;
    }
    pcm
}

fn stream_run(data: &[u8], seeks: &[u64], forward: bool, c: &mut Checks) -> Vec<i16> {
    let mut win = vec![0u8; c.window];
    let mut src = source(data, Reads::Whole, forward);
    let mut s = Box::new(Stream::default());
    let open = s.open(&mut win, &mut src);
    c.call("open", s.work());
    let mut pcm = Vec::new();
    if open.is_err() {
        return pcm;
    }
    let ch = usize::from(s.channels());
    let mut buf = vec![0i16; 1152 * ch];
    for i in 1..=(data.len() + 16) * 4 {
        let r = s.read(&mut win, &mut src, &mut buf);
        c.call(&format!("read#{i}"), s.work());
        match r {
            Ok(0) | Err(_) => break,
            Ok(n) => pcm.extend_from_slice(&buf[..n * ch]),
        }
    }
    for &t in seeks {
        let r = s.seek(&mut win, &mut src, t);
        c.call(&format!("seek({t})"), s.work());
        if r.is_err() {
            continue;
        }
        for i in 1..=4 {
            let r = s.read(&mut win, &mut src, &mut buf);
            c.call(&format!("seek({t})read#{i}"), s.work());
            if matches!(r, Ok(0) | Err(_)) {
                break;
            }
        }
    }
    pcm
}

fn main() {
    let (mut frame, mut forward, mut print_frames, mut window, mut seeks, mut files) =
        (false, false, false, 8192usize, Vec::new(), Vec::new());
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--frame" => frame = true,
            "--stream" => frame = false,
            "--forward" => forward = true,
            "--frames" => print_frames = true,
            "--window" => {
                window = args
                    .next()
                    .and_then(|v| v.parse().ok())
                    .unwrap_or_else(|| usage())
            }
            "--seek" => seeks.push(
                args.next()
                    .and_then(|v| v.parse().ok())
                    .unwrap_or_else(|| usage()),
            ),
            _ if a.starts_with("--") => usage(),
            _ => files.push(a),
        }
    }
    if files.is_empty() {
        usage();
    }
    let mut failed = false;
    for f in &files {
        let data = std::fs::read(f).unwrap_or_else(|e| {
            eprintln!("{f}: {e}");
            std::process::exit(1);
        });
        let name = std::path::Path::new(f)
            .file_name()
            .map_or(f.clone(), |n| n.to_string_lossy().into_owned());
        let mut c = Checks::new(if frame { 0 } else { window });
        let pcm = if frame {
            frame_run(&data, &mut c)
        } else {
            stream_run(&data, &seeks, forward, &mut c)
        };
        match &c.fail {
            Some(why) => {
                failed = true;
                println!("FAIL {name}:{why}");
            }
            None => {
                let raw: Vec<u8> = pcm.iter().flat_map(|s| s.to_le_bytes()).collect();
                let frames = if print_frames {
                    format!(
                        " frames={}",
                        c.frames
                            .iter()
                            .map(u64::to_string)
                            .collect::<Vec<_>>()
                            .join(",")
                    )
                } else {
                    String::new()
                };
                println!(
                    "{name} calls={} worst_scan={}/{} worst_moved={}/{} pcm={} ok{frames}",
                    c.calls,
                    c.scan.0,
                    c.scan.1,
                    c.moved.0,
                    c.moved.1,
                    sha256(&raw)
                );
            }
        }
    }
    std::process::exit(i32::from(failed));
}
