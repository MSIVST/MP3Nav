//! Damaged input (SPEC 7): the malformed corpus, bit-flip mutants and zero bytes between frames.
mod common;
use common::*;
use mp3nav_core::decoder::{DecodeError, Decoder};
use mp3nav_core::header::Version;

fn boxed() -> Box<Decoder> {
    Box::new(Decoder::new())
}

/// Every `Ok` frame is a whole frame: 384 (Layer I), 1152 (Layer II, MPEG-1 Layer III) or 576
/// (LSF Layer III) samples per channel, 1 or 2 channels.
fn check_full_frames(run: &Run, what: &str) {
    for (pos, r) in &run.frames {
        if let Ok((n, info)) = r {
            let want = match info.layer {
                1 => 384,
                2 => 1152,
                _ if info.version == Version::Mpeg1 as u8 => 1152,
                _ => 576,
            };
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

/// The valid streams the mutation and zero-gap tests cover: the Layer III valid fixtures, the
/// Layer II valid fixtures, then the generated Layer I stream `l1_m1_44k_stereo_384`.
fn valid_streams() -> Vec<(String, Vec<u8>)> {
    let fixtures = layer3_valid().into_iter().chain(layer2_valid());
    let mut v: Vec<_> = fixtures
        .map(|p| {
            (
                p.file_name().unwrap().to_string_lossy().into_owned(),
                read(&p),
            )
        })
        .collect();
    let l1 = "l1_m1_44k_stereo_384";
    let (_, spec) = l12gen::gen_l12_streams()
        .into_iter()
        .find(|s| s.0 == l1)
        .unwrap();
    v.push((l1.to_string(), l12gen::stream(&l12gen::generate(&spec))));
    v
}

#[test]
fn mutation_terminates() {
    let mut rng = XorShift64(0x2545F4914F6CDD1D);
    let mut dec = boxed();
    for (name, clean) in valid_streams() {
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
    for (name, clean) in valid_streams() {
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

/// The first flat object `"name": {...}` in `text`.
fn object<'a>(text: &'a str, name: &str) -> &'a str {
    let at = text
        .find(&format!("\"{name}\": {{"))
        .unwrap_or_else(|| panic!("manifest: {name}"));
    &text[at..at + text[at..].find('}').unwrap()]
}

/// SPEC 7: MP3Nav's `malformed/l2_alloc_max_*` cases (16 bytes after a Layer II header set to
/// 0xff) make exactly frame `frame_index` `Bad`; the other `frame_count` - 1 frames decode, which
/// is MP3Nav's `expected` (frames = `frame_count` - 1, errors = 1).
#[test]
fn l2_alloc_max_frames_are_bad() {
    let dir = fixtures().join("malformed");
    let manifest = String::from_utf8(read(dir.join("manifest.json"))).unwrap();
    let expected = &manifest[manifest.find("\"expected\"").expect("manifest: expected")..];
    let mut names: Vec<String> = std::fs::read_dir(&dir)
        .expect("malformed readable")
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter_map(|n| n.strip_suffix(".mp3").map(String::from))
        .filter(|n| n.starts_with("l2_alloc_max_"))
        .collect();
    names.sort();
    assert_eq!(names.len(), 4, "{names:?}");
    for name in &names {
        let (case, exp) = (object(&manifest, name), object(expected, name));
        let frame_index: usize = manifest_field(case, "frame_index").parse().unwrap();
        let frame_count: usize = manifest_field(case, "frame_count").parse().unwrap();
        assert_eq!(
            manifest_field(exp, "frames"),
            (frame_count - 1).to_string(),
            "{name}"
        );
        assert_eq!(manifest_field(exp, "errors"), "1", "{name}");
        let run = decode_run(&mut boxed(), &read(dir.join(format!("{name}.mp3"))));
        assert_eq!(run.frames.len(), frame_count, "{name}");
        for (i, (pos, r)) in run.frames.iter().enumerate() {
            match i == frame_index {
                true => assert_eq!(*r, Err(DecodeError::Bad), "{name} frame {i} at {pos}"),
                false => assert!(r.is_ok(), "{name} frame {i} at {pos}: {r:?}"),
            }
        }
        println!("{name}: frame {frame_index} of {frame_count} Bad, the others Ok");
    }
}
