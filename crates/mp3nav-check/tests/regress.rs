//! The oracles over fixtures and fuzz reproducers (plan 4, task 2): every fixture of SPEC 8's
//! directories, cut to 32,768 bytes, through `check_frame` and through `check_stream` under the
//! six fixed prefixes; and every file of `fuzz/regress/{frame,stream}` through its check.
use std::path::PathBuf;

use mp3nav_check::settings::{FIXED_PREFIXES, Reads, Settings};
use mp3nav_check::{check_frame, check_stream};

fn fixtures() -> PathBuf {
    match std::env::var_os("MP3NAV_FIXTURES") {
        Some(p) => PathBuf::from(p),
        None => PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../../libmad-arm1176-starter/tests/fixtures"),
    }
}

fn fixture_files() -> Vec<PathBuf> {
    let mut v = Vec::new();
    for dir in [
        "valid",
        "container",
        "stream",
        "malformed",
        "fuzz",
        "cve",
        "is_topband",
    ] {
        let mut names: Vec<_> = std::fs::read_dir(fixtures().join(dir))
            .unwrap_or_else(|e| panic!("fixtures/{dir} readable: {e}"))
            .map(|e| e.unwrap().path())
            .filter(|p| p.extension().is_some_and(|x| x == "mp3"))
            .collect();
        names.sort();
        v.extend(names);
    }
    v
}

#[test]
fn settings_reach_every_case() {
    // [0x00, 0x00] -> window 4096, whole reads, seekable, capacity 1, no seeks.
    let (s, rest) = Settings::parse(&[0x00, 0x00]);
    assert_eq!(
        s,
        Settings {
            window: 4096,
            reads: Reads::Whole,
            forward: false,
            capacity: 1,
            seeks: vec![]
        }
    );
    assert!(rest.is_empty());

    // [0x03, 0b1100_0100, ...] -> window 8192, forward-only, so 0 seeks although the count is 3.
    let (s, rest) = Settings::parse(&[0x03, 0b1100_0100, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xAA]);
    assert_eq!(s.window, 8192);
    assert!(s.forward);
    assert!(s.seeks.is_empty(), "{s:?}");
    assert_eq!(rest, &[0xAA]);

    // [0x01, 0b1101_0010, ...] -> ragged, capacity 577, 3 seeks: [u64::MAX, 8, 4_000_000_000].
    let (s, _) = Settings::parse(&[0x01, 0b1101_0010, 0xFF, 0xFF, 0x01, 0x00, 0xFE, 0xFF]);
    assert_eq!(s.window, 4099);
    assert_eq!(s.reads, Reads::Ragged);
    assert!(!s.forward);
    assert_eq!(s.capacity, 577);
    assert_eq!(s.seeks, vec![u64::MAX, 8, 4_000_000_000]);

    // [] -> all zero; the input is empty.
    let (s, rest) = Settings::parse(&[]);
    assert_eq!(
        s,
        Settings {
            window: 4096,
            reads: Reads::Whole,
            forward: false,
            capacity: 1,
            seeks: vec![]
        }
    );
    assert!(rest.is_empty());
}

#[test]
fn fixed_prefixes_decode_as_documented() {
    let decoded: Vec<Settings> = FIXED_PREFIXES
        .iter()
        .map(|(_, p)| Settings::parse(p).0)
        .collect();
    assert_eq!(
        decoded,
        vec![
            Settings {
                window: 8192,
                reads: Reads::Whole,
                forward: false,
                capacity: 1,
                seeks: vec![]
            },
            Settings {
                window: 8192,
                reads: Reads::Whole,
                forward: false,
                capacity: 4608,
                seeks: vec![1000, 30000, 4_000_000_000],
            },
            Settings {
                window: 4096,
                reads: Reads::One,
                forward: true,
                capacity: 1152,
                seeks: vec![],
            },
            Settings {
                window: 4099,
                reads: Reads::Ragged,
                forward: false,
                capacity: 577,
                seeks: vec![960],
            },
            Settings {
                window: 6144,
                reads: Reads::Whole,
                forward: false,
                capacity: 4608,
                seeks: vec![u64::MAX, 16384],
            },
            Settings {
                window: 4096,
                reads: Reads::Ragged,
                forward: false,
                capacity: 577,
                seeks: vec![],
            },
        ]
    );
}

#[test]
fn fixtures_pass_the_checks() {
    let files = fixture_files();
    assert!(
        files.len() >= 60,
        "only {} fixture files found under {}",
        files.len(),
        fixtures().display()
    );
    for path in &files {
        let data =
            std::fs::read(path).unwrap_or_else(|e| panic!("{} readable: {e}", path.display()));
        let cut = data.get(..32768).unwrap_or(&data);
        check_frame(cut).unwrap_or_else(|e| panic!("{} frame: {e}", path.display()));
        for (label, prefix) in FIXED_PREFIXES {
            let mut input = Vec::with_capacity(prefix.len() + cut.len());
            input.extend_from_slice(prefix);
            input.extend_from_slice(cut);
            check_stream(&input)
                .unwrap_or_else(|e| panic!("{} stream {label}: {e}", path.display()));
        }
    }
    println!(
        "{} fixture files passed frame + 6 stream prefixes",
        files.len()
    );
}

#[test]
fn reproducers_pass_the_checks() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/regress");
    for (dir, stream) in [("frame", false), ("stream", true)] {
        let dirp = root.join(dir);
        assert!(
            dirp.is_dir(),
            "reproducer directory {} missing",
            dirp.display()
        );
        let mut entries: Vec<_> = std::fs::read_dir(&dirp)
            .unwrap_or_else(|e| panic!("{} readable: {e}", dirp.display()))
            .map(|e| e.unwrap().path())
            .filter(|p| p.is_file())
            .collect();
        entries.sort();
        for path in entries {
            let data =
                std::fs::read(&path).unwrap_or_else(|e| panic!("{} readable: {e}", path.display()));
            let r = if stream {
                check_stream(&data)
            } else {
                check_frame(&data)
            };
            r.unwrap_or_else(|e| panic!("{} {}: {e}", path.display(), dir));
        }
    }
}
