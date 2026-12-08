//! Damaged input (SPEC 7): the malformed corpus, bit-flip mutants and zero bytes between frames.
mod common;
use common::*;
use mp3nav_core::decoder::Decoder;
use mp3nav_core::header::Version;

fn boxed() -> Box<Decoder> {
    Box::new(Decoder::new())
}

/// Every `Ok` frame is a whole frame: 1152 (MPEG-1) or 576 samples per channel, 1 or 2 channels.
fn check_full_frames(run: &Run, what: &str) {
    for (pos, r) in &run.frames {
        if let Ok((n, info)) = r {
            let want = if info.version == Version::Mpeg1 as u8 { 1152 } else { 576 };
            assert_eq!(*n, want, "{what} at {pos}");
            assert!(info.channels == 1 || info.channels == 2, "{what} at {pos}");
        }
    }
}

#[test]
fn malformed_corpus_terminates() {
    let mut files = 0;
    for dir in ["malformed", "fuzz", "cve"] {
        let mut paths: Vec<_> = std::fs::read_dir(fixtures().join(dir))
            .expect("fixture dir readable")
            .map(|e| e.unwrap().path())
            .filter(|p| p.extension().is_some_and(|e| e == "mp3"))
            .collect();
        paths.sort();
        for path in paths {
            let data = read(&path);
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            // decode_run asserts progress (used >= 1 except on Truncated) and at most
            // len + 16 calls.
            let run = decode_run(&mut boxed(), &data);
            assert!(run.calls <= data.len() + 16, "{name}");
            check_full_frames(&run, &name);
            let ok = run.frames.iter().filter(|(_, r)| r.is_ok()).count();
            println!("{dir}/{name}: {} calls, {ok} Ok", run.calls);
            files += 1;
        }
    }
    assert!(files >= 20, "{files} corpus files");
}

/// xorshift64 (Marsaglia: shifts 13, 7, 17).
struct XorShift64(u64);

impl XorShift64 {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
}

#[test]
fn mutation_terminates() {
    let mut rng = XorShift64(0x2545F4914F6CDD1D);
    let mut dec = boxed();
    for path in layer3_valid() {
        let clean = read(&path);
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let bits = clean.len() as u64 * 8;
        let mut ok = 0;
        for m in 0..200 {
            let mut data = clean.clone();
            for _ in 0..1 + rng.next() % 8 {
                let bit = rng.next() % bits;
                data[(bit / 8) as usize] ^= 0x80 >> (bit % 8);
            }
            *dec = Decoder::new();
            let run = decode_run(&mut dec, &data);
            check_full_frames(&run, &format!("{name} mutant {m}"));
            ok += run.frames.iter().filter(|(_, r)| r.is_ok()).count();
        }
        println!("{name}: 200 mutants, {ok} Ok frames");
    }
}

#[test]
fn zero_gaps_between_frames() {
    for path in layer3_valid() {
        let clean = read(&path);
        let name = path.file_name().unwrap().to_string_lossy();
        // (i + 1) % 3 zero bytes after frame i.
        let mut gapped = Vec::with_capacity(clean.len() * 2);
        let mut cursor = 0;
        let offs = frame_offsets(&clean);
        for (i, &(at, h)) in offs.iter().enumerate() {
            let end = at + h.frame_len;
            gapped.extend_from_slice(&clean[cursor..end]);
            gapped.resize(gapped.len() + (i + 1) % 3, 0);
            cursor = end;
        }
        gapped.extend_from_slice(&clean[cursor..]);
        assert!(gapped.len() > clean.len());
        let a = decode_run(&mut boxed(), &clean);
        let b = decode_run(&mut boxed(), &gapped);
        assert!(a.pcm.len() >= (offs.len() - 2) * 576, "{name}");
        assert!(a.pcm == b.pcm, "{name}: PCM differs across zero gaps");
        let results = |r: &Run| r.frames.iter().map(|f| f.1).collect::<Vec<_>>();
        assert_eq!(results(&a), results(&b), "{name}");
    }
}
