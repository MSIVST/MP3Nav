# MP3Nav-RS Plan 4: Hardening Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Show that every call does bounded work on any input, close plan 3's zero-run gap, fuzz
both APIs for 24 h, and replay everything the tools find on ARM.

**Architecture:**
- **Counters.** A `work` cargo feature adds per-call work counters to `Decoder` and `Stream`. It is
  off in every ARM build.
- **The oracles.** A new workspace crate, `mp3nav-check`, holds SPEC §7's fuzz oracles. Both the
  cargo-fuzz project `fuzz/` and the host tests call it. `fuzz/` is its own workspace and is built
  and run in WSL.
- **The tools.** Python tools generate the malformed set and drive the host and ARM checks, the way
  `tools/stream_checks.py` and `tools/arm/gates.py` do now.

**Tech Stack:**
- Rust 2024: stable on Windows; in WSL2 Ubuntu 24.04, nightly with cargo-fuzz 0.13.2, libFuzzer and
  ASan;
- Python 3, run as `python -P`;
- the Unicorn ARM1176 harness in `tools/arm/`.

**Spec:** `spec/SPEC.md` 0.6. The sections that bind this plan:
- §6: `in` null;
- §6.1 Limits: the zero-run scan;
- §7: Corpus, Bounded work, Malformed set, Fuzzing;
- §8: Fuzzing, ARM replay;
- §9 row 4.

## Global Constraints

- **Clean room (SPEC §2).** Never open:
  - libMAD, including Rockbox and `libmad-arm1176-starter/vendor`;
  - MP3Nav's `src/`, `tests/*.c` or `tests/*.py`;
  - the source of Helix, pvmp3, FFmpeg, mpg123, LAME or twolame;
  - `C:\.Claude_MP3_Rockbox\mp3nav-rs-probe`.

  MP3Nav's fixtures, its manifests and its `include/*.h` may be read.
- **`mp3nav-core`** stays `no_std`, adds no dependency, and adds no `unsafe`.
- **The `work` feature** is off in every ARM build. It changes no output: PCM, counts and return
  codes are the same with it on or off.
- **No new panic path.** The ARM link proof holds in both profiles: `mp3nav_rs_panic_is_reachable`
  stays undefined.
- **T7:** every call, through both APIs and the `_onstack` variants included, uses at most 2,048
  bytes of stack on ARM.
- **SPEC §7's per-call bound:**
  - frame API: 2,000,000 instructions per frame, plus 16 per byte of junk skipped;
  - stream: 2,000,000 per frame decoded, dropped or scanned, plus 16 per byte skipped or read, plus
    1,024 per rejected header candidate;
  - seek: 2,000,000 × 22, plus 16 per byte, plus 1,024 per rejected header candidate.
- **Memory.** Stream state grows by at most 1,024 bytes: `mp3nav_memsize(8192)` ≤ 36,496. It was
  35,472 at plan 3's end.
- **An overflow the fuzzer finds** is fixed with the explicit operation that keeps release output
  identical (`wrapping_*`). Use `saturating_*` or `checked_*` only where the wrap was itself wrong.
  Every fix comes with a reproducer.
- **Never commit these, and never use them as fuzz seeds:** music excerpts (`MP3NAV_MUSIC`),
  HydrogenAudio files (`MP3NAV_HA`), or anything derived from either.
- **Text files** are LF, UTF-8 without a BOM. `fuzz/regress/**` is marked binary in
  `.gitattributes`.
- **WSL:**
  - From Git Bash, prefix `MSYS_NO_PATHCONV=1`. Strip `\0` from `wsl.exe` output, and ignore its
    "nested virtualization" warning.
  - The fuzz build lives in a WSL-side clone, `~/mp3nav-rs-fuzz`, never on `/mnt/c`.
- **Paths:**
  - `MP3NAV_FIXTURES`: default `C:\.Claude_MP3_Rockbox\libmad-arm1176-starter\tests\fixtures`;
  - `MP3NAV_MUSIC`;
  - `MP3NAV_HA`: `C:\.Claude_MP3_Rockbox\mp3_test_files`;
  - `MP3NAV_CORPUS`: default `C:\.Claude_MP3_Rockbox\mp3nav-rs-corpus`, outside the repo.
- **Every commit ends with this trailer:**
  ```
  Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>
  Claude-Session: https://claude.ai/code/session_015k5jny64seVgkR4uB3JLtN
  ```

## Review Focus

1. **The run table after a window compaction, a refill or a seek.** A stale source offset must never
   answer a query. Answers must equal a plain scan's with one-byte and ragged sources at the
   4,096-byte minimum window. Task 1's equivalence test covers this.
2. **A zero run that reaches the end of what is held.** It is remembered as open, not as ending
   there. After the fill it ends where the bytes say. Task 1's equivalence test includes such runs.
3. **Counters that never count pass every invariant.** Task 1 shows `zero_run_scan_is_linear` failing
   on plan 3's memo before the run table replaces it. Each later check is shown firing on a scratch
   mutation, and the report records it.
4. **Reproducers checked out on Windows.** Binary files survive `git` with line-ending conversion on,
   because `.gitattributes` marks them binary. The replay test fails when a reproducer directory is
   missing. Task 2 covers both.
5. **Settings the stream target must reach.** The 4,096-byte window, a forward-only source (which
   then has no seeks), capacity 1 and a seek to `u64::MAX` must all be reachable from the 8 setting
   bytes. Task 2's `settings_reach_every_case` covers them.

---

### Task 1: The bounded zero-run scan and the work counters

**Files:**
- Modify:
  - `crates/mp3nav-core/Cargo.toml`: add `[features] work = []`. Add a `[[test]] name = "work"` and
    an `[[example]] name = "work_dump"`, both with `required-features = ["work"]`.
  - `crates/mp3nav-core/src/stream/mod.rs`: the run table replaces `zeros`; add the counters.
  - `src/stream/window.rs`: count compaction.
  - `src/decoder.rs`: the frame API's counters.
  - `src/lib.rs`: `pub mod work`.
  - `README.md` and `PROVENANCE.md`: new rows.
- Create:
  - `crates/mp3nav-core/src/work.rs`;
  - `docs/bounded-work.md`;
  - `crates/mp3nav-core/tests/work.rs`;
  - `crates/mp3nav-core/tests/common/junk.rs`;
  - `crates/mp3nav-core/examples/work_dump.rs`;
  - `tools/work_checks.py`.

**Interfaces:**
- Produces (with the `work` feature only):
  - `mp3nav_core::work::Work { scan: u64, moved: u64, cands: u64, frames: u64, bytes: u64 }`,
    deriving `Clone, Copy, Debug, Default, PartialEq`. Per call:
    - `scan`: bytes examined by search loops: positions the sync search visits, bytes the non-zero
      checks read, and zero bytes the zero-run scan compares;
    - `moved`: bytes moved by window compaction;
    - `cands`: rejected header candidates (C);
    - `frames`: frames decoded, dropped or scanned (F);
    - `bytes`: bytes held at the call's start plus bytes the call reads from its source (B).
  - `pub const A: u64` in `work.rs`: the compaction constant that `docs/bounded-work.md` derives,
    at most 8.
  - `Work::check(&self, window: usize) -> Result<(), &'static str>` checks:
    - `scan <= 3 * bytes + 64 * cands`;
    - `moved <= A * bytes + window as u64 * (frames + 2)`.

    The frame API passes `window = 0`.
  - `Stream::work(&self) -> Work` and `Decoder::work(&self) -> Work` return the counts of the last
    `open`, `read`, `seek` or `decode_frame` call. The counts reset at each call's start. The
    counters are fields of the instance, because tests run on parallel threads.
  - `work_dump [--frame | --stream] [--window N] [--seek T]... FILE...` decodes each file to the
    end through the chosen API, then does each seek followed by 4 reads.
    - It checks every call.
    - It prints one line per file: `name calls=N worst_scan=x/y worst_moved=x/y pcm=<sha256> ok`,
      or `FAIL <call> <Work>`.
    - It exits 1 on any failure.

- [ ] **Step 1: Write the failing tests**

`tests/common/junk.rs` ports `unit('alt', …)` and `unit('desc', …)` of `tools/arm/make_junk.py`
byte for byte, as `pub fn alt(len: usize) -> Vec<u8>` and `pub fn desc(len: usize) -> Vec<u8>`,
with `SHORT` = 512 KiB as there. The tests in `tests/work.rs`:

```rust
#[test]
fn zero_run_scan_is_linear_on_crafted_layouts() {
    for (name, data) in [("alt", junk::alt(SHORT)), ("desc", junk::desc(SHORT))] {
        for window in [Stream::MIN_WINDOW, 8192] {
            // open, then read to the end, checking after every call (i = call number):
            let w = stream.work();
            assert!(w.scan <= 3 * w.bytes + 64 * w.cands, "{name} w{window} call {i}: {w:?}");
            assert_eq!(w.check(window), Ok(()), "{name} w{window} call {i}: {w:?}");
        }
    }
}

#[test]
fn every_fixture_call_meets_the_invariants() {
    // Stream: every stream fixture (common::stream_fixtures()), windows 4,096 and 8,192, whole and
    // one-byte reads, then seeks to 1000, 30000 and 4_000_000_000 with 4 reads each. Frame API:
    // every fixture file. `w.check(..)` after every call. Assert the file count, so an empty
    // fixture directory fails.
}
```

In `src/stream/mod.rs` `#[cfg(test)]`, add `run_table_answers_equal_a_plain_scan`. It runs at least
10,000 seeded xorshift candidates through `confirm`:
- inputs: zero runs of 1–6,000 bytes, short non-zero runs, and headers of every length class;
- runs that reach the end of what is held;
- one-byte, ragged and whole sources;
- windows 4,096 and 8,192.

Each answer is compared with a plain scan of the same bytes.

- [ ] **Step 2: Run them to verify they fail**

Run: `cargo test --release -p mp3nav-core --features work --test work`
Expected: `zero_run_scan_is_linear_on_crafted_layouts` FAILS on `alt` and `desc` with plan 3's memo.
Put the first failing call's `Work` in the report. The equivalence test passes against the memo; it
is there to guard the rewrite.

- [ ] **Step 3: Implement the counters, then the run table**

- **The counters:** count where the work happens, all under `#[cfg(feature = "work")]`:
  - `scan`: after `find_frame` returns (from its index), in the non-zero checks, and in the
    zero-run scan;
  - `moved`: in `Window::fill`'s compaction;
  - `frames`: decode, drop and bitrate-scan steps;
  - `bytes`: source reads, plus the bytes held at the call's start.
- **The run table (SPEC §6.1 Limits, Zero-run scan):**
  - It remembers runs as source offsets `[start, end)` with an `open` flag: an open run's `end` is
    the end of what was held.
  - A query at `q`:
    - inside a remembered run: return its end, with no scan;
    - otherwise scan from `q`. Stop at a non-zero byte; or at the start of a remembered run, and
      merge (that run now starts at `q`); or at the end of what is held, and mark the run open.
  - Remember the result if it is 64 bytes or longer.
  - A query that lands in an open run after a fill continues scanning from the old end.
  - Drop runs that end at or before the search position. Drop them all on `clear()`, a seek and a
    window reset.
  - **Capacity:** at most 47 runs are live (`docs/bounded-work.md` proves it): they are disjoint,
    each is at least 64 bytes, and each starts within 2,885 bytes of the search position. Size the
    table for 48. If it is ever full, forget the run farthest ahead.

- [ ] **Step 4: Write `docs/bounded-work.md`**

- **The loop table.** One row per input-dependent loop in `mp3nav-core`, with:
  - its location (file and function);
  - what it iterates over;
  - its bound in terms of F, B and C;
  - the counter that measures it.
- **The derivations:**
  - search loops examine at most 3B + 64C bytes;
  - compaction moves at most A·B + W(F + 2) bytes, with A derived and at most 8;
  - the run table holds at most 47 live runs.
- **The per-frame loops of Layers I, II and III** are bounded by constants of the format (576 lines,
  4,095 bits of `part2_3_length`, 32 subbands, …), so the F term covers them.
- **The other bounds:**
  - the tag parsers;
  - the Xing parser;
  - the bitrate scan: at most 64 frames, so the F term covers it;
  - the seek walk: at most 21 frames, plus the search, per R14.

- [ ] **Step 5: Write `work_dump` and `tools/work_checks.py`**

`tools/work_checks.py`:
- builds `work_dump` (release, `--features work`);
- writes the junk kinds into a temp dir with `make_junk.build()`;
- runs `work_dump` on these sets:
  - every fixture directory of SPEC §8: the frame API on every file; the stream at windows 4,096
    and 8,192, with seeks to 1000, 30000 and 4000000000;
  - the 16 junk inputs, through both APIs;
  - `MP3NAV_MUSIC` and `MP3NAV_HA`, when set.

It checks that every stream run's PCM hash equals `stream_dump`'s, built without the feature: the
counters change nothing. It prints one line per set, then `WORK GATE PASS` or `WORK GATE FAIL`. An
empty set fails.

- [ ] **Step 6: Run everything**

- `cargo test --workspace` and `cargo test --release -p mp3nav-core --features work`: everything
  passes, with 0 warnings.
- `python -P tools/work_checks.py`: `WORK GATE PASS`.
- `python -P tools/stream_checks.py`: `STREAM GATE PASS`.
- `python -P tools/precision.py`: `PRECISION GATE PASS`.
- The ARM builds, then `MP3NAV_MUSIC=… python -P tools/arm/gates.py target/arm --require-music`:
  `ARM GATES PASS` in both profiles. Report:
  - stream `alt` and `desc` in both profiles: the slope, and the worst call ÷ its limit, which must
    now be ≤ 1;
  - T7 per call;
  - `memsize(8192)`.

- [ ] **Step 7: Commit**

```bash
git commit -m "stream: bounded zero-run scan (run table), work counters and their argument"
```

---

### Task 2: The fuzz harness

**Files:**
- Create:
  - `crates/mp3nav-check/`: `Cargo.toml` (`publish = false`; depends on `mp3nav-core` with
    `features = ["work"]`), `src/lib.rs`, `src/settings.rs`, `tests/regress.rs` and
    `examples/check_files.rs`;
  - `fuzz/`: `Cargo.toml`, `fuzz_targets/frame.rs`, `fuzz_targets/stream.rs` and `mp3.dict`;
  - `fuzz/regress/frame/.keep` and `fuzz/regress/stream/.keep`;
  - `tools/fuzz/`: `seeds.py`, `run.sh` and `export.sh`;
  - `.gitattributes`.
- Modify:
  - root `Cargo.toml`: add `crates/mp3nav-check` to `members`, and set `exclude = ["fuzz"]`;
  - `README.md`: a Fuzzing section;
  - `PROVENANCE.md`: `libfuzzer-sys`, the seeds' sources, and the regress files.

**Interfaces:**
- Consumes: Task 1's `Work`, `Work::check`, `Stream::work` and `Decoder::work`.
- Produces:
  - `mp3nav_check::Settings { window: usize, reads: Reads, forward: bool, capacity: usize, seeks: Vec<u64> }`.
  - `Settings::parse(data: &[u8]) -> (Settings, &[u8])` reads this layout:

    | Bits | Meaning |
    |---|---|
    | `b0 & 3` | window: [4096, 4099, 6144, 8192] |
    | `b1 & 3` | reads: [whole, one-byte, ragged, whole] |
    | `b1 & 4` | forward-only source |
    | `(b1 >> 4) & 3` | capacity, in samples per channel: [1, 577, 1152, 4608] |
    | `b1 >> 6` | number of seeks, 0–3 (none on a forward-only source) |
    | `b2..b8` | three u16 LE values `v`: the target is `u64::MAX` when `v == 0xFFFF`, 4,000,000,000 when `v == 0xFFFE`, else `v as u64 * 8` |

    Missing bytes read as 0.
  - `mp3nav_check::check_frame(data: &[u8]) -> Result<(), String>`: the frame API over the whole
    input, advancing by `used`. It checks:
    - SPEC §7's per-call rules;
    - `Work::check(0)` on every call;
    - a final call with an empty slice returns `TRUNCATED` with `used` 0;
    - more than `data.len() + 2` calls is `no end`.
  - `mp3nav_check::check_stream(data: &[u8]) -> Result<(), String>`: SPEC §7's Fuzzing checks, on
    the settings plus the input. It checks:
    - `Work::check(window)` on every call;
    - the read-pattern and capacity identity (against whole reads and a capacity of 2,304);
    - seek independence, on a seekable source;
    - that re-opening a stream used for other input (the second half of the input, read to the end)
      matches a fresh open.

    More than `(input bytes + 1) * 1152 / capacity + 64` reads is `no end`.
  - `check_files [--frame | --stream | --both] [--settings HEX] FILE...`:
    - with `--settings`, it puts that prefix before each file;
    - otherwise it runs each file under the 6 fixed prefixes of `tests/regress.rs`;
    - it prints one line per run and exits 1 on any failure.
  - Each fuzz target is
    `fuzz_target!(|data: &[u8]| if let Err(e) = mp3nav_check::check_frame(data) { panic!("{e}") });`,
    with `check_stream` in the `stream` target.
  - `fuzz/Cargo.toml`:
    - its own `[workspace]`;
    - `[package.metadata] cargo-fuzz = true`;
    - dependencies `libfuzzer-sys = "0.4"` and `mp3nav-check`;
    - `[profile.release]` with `debug = 1`, `debug-assertions = true` and `overflow-checks = true`.
  - `tools/fuzz/run.sh <commit> <target> <seconds> <workers>` (WSL):
    1. fetches `<commit>` into `~/mp3nav-rs-fuzz` from `/mnt/c/.Claude_MP3_Rockbox/mp3nav-rs` and
       checks it out;
    2. writes seeds with `python3 -P tools/fuzz/seeds.py`;
    3. runs `cargo +nightly fuzz run -a <target> corpus/<target> seeds/<target> --` with these
       options:

       ```
       -fork=<workers> -ignore_crashes=1 -ignore_timeouts=1 -ignore_ooms=1
       -max_total_time=<seconds> -max_len=32768 -timeout=10 -rss_limit_mb=2048
       -dict=fuzz/mp3.dict -artifact_prefix=artifacts/<target>/
       ```
    4. logs to `logs/<target>-<UTC time>.log` and prints execs, coverage, corpus size and the
       artifact count.
  - `tools/fuzz/export.sh <target>` runs `cargo fuzz cmin` on the corpus into
    `$MP3NAV_CORPUS/<target>` (the `/mnt/c/...` form of that path).
  - Seeds follow SPEC §8: every fixture directory, the Layer I/II set and the junk kinds, each cut to
    32,768 bytes. Stream seeds also get each of the 6 fixed setting prefixes.

- [ ] **Step 1: Write the failing tests**

In `crates/mp3nav-check/tests/regress.rs`:

```rust
#[test]
fn settings_reach_every_case() {
    // [0x00, 0x00] → window 4096, whole reads, seekable, capacity 1, no seeks
    // [0x03, 0b1100_0100, 0xFF, 0xFF] → window 8192, forward-only, so 0 seeks although the count is 3
    // [0x01, 0b1101_0010, 0xFF, 0xFF, 0x01, 0x00, 0xFE, 0xFF] → ragged, capacity 577, 3 seeks:
    //   [u64::MAX, 8, 4_000_000_000]
    // [] → all zero; the input is empty
}

#[test]
fn fixtures_pass_the_checks() {
    // Every file of SPEC §8's fixture directories (MP3NAV_FIXTURES, is_topband/ included; the
    // Layer I/II set is Python-generated and is covered by the seeds and Task 3), cut to 32,768 bytes:
    // through check_frame, and through check_stream under these 6 prefixes:
    //   03 00                     8192, whole, seekable, capacity 1, no seeks
    //   03 F0 7D 00 A6 0E FE FF   8192, whole, seekable, capacity 4608, 3 seeks: 1000, 30000, 4e9
    //   00 25                     4096, one-byte, forward-only, capacity 1152
    //   01 52 78 00               4099, ragged, capacity 577, 1 seek: 960
    //   02 B0 FF FF 00 08         6144, whole, capacity 4608, 2 seeks: u64::MAX, 16384
    //   00 12                     4096, ragged, capacity 577, no seeks
    // (Missing bytes are 0.) Assert at least 60 files.
}

#[test]
fn reproducers_pass_the_checks() {
    // Every file in fuzz/regress/frame and fuzz/regress/stream through its check. Both directories
    // must exist.
}
```

Put the 6 prefixes and what each decodes to in the report.

Feature unification: with `mp3nav-check` in the workspace, `cargo … --workspace` builds
`mp3nav-core` with `work`. Show that the ARM build does not:
- `tools/arm/build_arm.py` selects `mp3nav-ffi` alone;
- `cargo tree -p mp3nav-ffi -e features` has no `work`;
- the ARM T7 and code size are unchanged.

- [ ] **Step 2: Run them to verify they fail**

Run: `cargo test -p mp3nav-check`
Expected: FAIL, because the crate does not exist yet.

- [ ] **Step 3: Implement the crate, the targets, the dictionary, `seeds.py`, `run.sh`, `export.sh` and `.gitattributes`**

`mp3.dict` holds:
- sync words of every version and layer (`"\xFF\xFB"`, `"\xFF\xF3"`, `"\xFF\xE3"`, `"\xFF\xFD"`,
  `"\xFF\xF5"`, `"\xFF\xFF"`, `"\xFF\xF7"`, …);
- tag ids: `"ID3"`, `"TAG"`, `"APETAGEX"`, `"Xing"`, `"Info"`, `"LAME"`, `"VBRI"`.

- [ ] **Step 4: Commit the harness, then run the host tests and a smoke campaign**

`run.sh` fetches a commit, so commit the harness first (Step 6's message). Then:
- `cargo test --workspace`: everything passes, with 0 warnings.
- In WSL: `tools/fuzz/run.sh HEAD frame 600 4`, then `tools/fuzz/run.sh HEAD stream 600 4`. Report
  execs/s, coverage, corpus size and findings for each.
- Demonstrate each oracle firing on a scratch mutation, then revert. For example:
  - drop `clear()` from `open`: the re-open check fails;
  - make the ragged source drop a byte: the identity check fails;
  - skip a seek's decoder reset: seek independence fails.

  Record each in the report.

- [ ] **Step 5: Fix what the smoke campaign finds**

For each distinct root cause:
1. minimize the input with `cargo fuzz tmin`;
2. save it as `fuzz/regress/<target>/<short-name>`;
3. watch `reproducers_pass_the_checks` fail;
4. fix it;
5. watch the test pass.

Fix at most 3 root causes in this task. List any more in the report, with status
DONE_WITH_CONCERNS; they go to Task 6.

- [ ] **Step 6: Commit**

```bash
git commit -m "fuzz: mp3nav-check oracles, frame and stream targets, seeds and WSL runner"
```

This commit is made in Step 4, before the smoke run. Each fix gets its own commit:
`fix: <what> (fuzz <target>)`.

---

### Task 3: The malformed set and the HydrogenAudio pack (host)

**Files:**
- Create: `tools/make_malformed.py` and `tools/malformed_checks.py`.
- Modify: `README.md` and `PROVENANCE.md`.

**Interfaces:**
- Consumes:
  - Task 1's `work_dump`;
  - Task 2's `check_files`;
  - `tools/precision.py`'s `l12_files()` and `l12_set()`;
  - its FFmpeg helpers, for the precision report.
- Produces:
  - `make_malformed.build(fixtures: Path, l12: list[Path]) -> list[tuple[str, bytes]]`, per SPEC §7's
    Malformed set:
    - it is deterministic: the same bytes on every run;
    - names are unique, of the form `<category>-<base>-<detail>`;
    - the categories are `cut`, `id3v2`, `ape`, `xing` and `header`;
    - `--out DIR` writes the files, and `--count` prints the count per category.
  - `tools/malformed_checks.py [--ha]`:
    - generates the set into a temp dir;
    - runs on it:
      - `check_files --both`;
      - `work_dump` through both APIs, at windows 4,096 and 8,192, with seeks to 1000, 30000 and
        4000000000;
    - with `--ha` and `MP3NAV_HA` set, runs the same over the HydrogenAudio pack and reports each
      file's precision against FFmpeg (RMS and maximum in LSB, plus the median). The precision
      figures are reported, not gated.
    - prints `MALFORMED GATE PASS` or `MALFORMED GATE FAIL`. An empty set fails.

- [ ] **Step 1: Write the generator's self-check (`--check`)**

It must check:
- two builds are byte-identical;
- the names are unique;
- each category's count equals what its rules give for the fixtures found (state the formula);
- each `xing` variant still parses as a frame header at its first frame, so the damage is in the
  tag and not in the sync.

- [ ] **Step 2: Run the self-check, then the gate**

Run: `python -P tools/make_malformed.py --check`, then `python -P tools/malformed_checks.py`
Expected: the self-check passes. Report the gate's first result as it stands, before any fix.

- [ ] **Step 3: Fix what it finds**

Handle each root cause as in Task 2, Step 5. The reproducer gets the 8-byte settings prefix that
recreates the failing run (for example `03 F0 7D 00 A6 0E FE FF` for window 8192, whole reads and the
seeks 1000, 30000 and 4,000,000,000) and goes in
`fuzz/regress/stream/`; frame-API findings go in `fuzz/regress/frame/`. Fix at most 3 root causes
here, and list any more.

- [ ] **Step 4: Run the HydrogenAudio pack**

Run: `MP3NAV_HA=C:\.Claude_MP3_Rockbox\mp3_test_files python -P tools/malformed_checks.py --ha`
Expected: every file passes the checks. Report the files over 1 LSB RMS, with their RMS and maximum.
These are for the controller to judge, not to fix here.

- [ ] **Step 5: Run everything and commit**

Run `cargo test --workspace`, `tools/work_checks.py`, `tools/stream_checks.py` and
`tools/precision.py`; each must pass. Then:

```bash
git commit -m "tools: malformed set (cut, tag, Xing, header damage) and its host gate"
```

---

### Task 4: Carry-forwards from plans 1–3

**Files:**
- Modify:
  - `crates/mp3nav-ffi/src/lib.rs` (and `stream.rs` if the `_onstack` path needs it);
  - `crates/mp3nav-core/src/stream/{tags.rs,window.rs,mod.rs}`;
  - `crates/mp3nav-core/examples/stream_dump.rs`;
  - `crates/mp3nav-core/tests/{stream.rs,stream_parts.rs}`;
  - `tools/stream_checks.py`;
  - `tools/arm/gates.py`.

**Interfaces:** no new public interface.

- [ ] **Step 1: Write a failing test for each behaviour change, and watch it fail**

1. **SPEC §6, `in` null:**
   - `mp3nav_frame_decode(d, NULL, 0, &used, pcm, cap, NULL)` returns `MP3NAV_FRAME_TRUNCATED` with
     `used == 0`;
   - with `avail = 5` it returns `ARG`;
   - the `_onstack` variant behaves the same.

   Test: `null_empty_input_is_truncated`.
2. **APEv2 footer with size < 32:** it is not a tag. A base file plus an APEv2 footer whose size is
   16 decodes to the base file's PCM, duration and `skipped_frames`. Test:
   `ape_size_under_32_is_not_a_tag`.
3. **`Window::set_limit(Some(0))`** means a limit at offset 0, so nothing more is read. Test:
   `limit_zero_ends_at_once`.
4. **`stream_dump`'s `code()`** returns the call's C result: `n` for `Ok(n)`, as the ARM adapter
   reports it. Update every tool that parses it.
5. **R8a (plan 3):** a frame after an incompatible frame needs confirming. The test is a false sync
   placed right after an incompatible frame; it is accepted if `junk = true` is removed. Test:
   `incompatible_frame_marks_junk`. Show it failing on a scratch revert of that line.

- [ ] **Step 2: Implement items 1–5**

- [ ] **Step 3: Add the missing tests (they pin current behaviour, so they pass at once)**

- source offsets past 4 GiB (`window_offsets_past_4_gib`);
- `skip` with `FailingSeek`;
- an APEv2 header plus an ID3v1 tag;
- truncation inside the LAME block;
- the plain Xing offset checked before the CRC offset;
- the first-frame limit: 65,532 bytes after the tags opens, 65,533 gives `Format`;
- a seekable source that accepts a seek past its end, after which the stream ends cleanly;
- the fixture counts in `stream_pcm_equals_frame_decoder_trimmed`, `input_paths_are_identical` and
  `zero_gaps_give_clean_output`, so an empty directory fails.

- [ ] **Step 4: Fix the tools**

- `stream_checks.py` takes the channel count from `ffprobe`, not from the stream.
- `gates.py`'s `seek_match` compares the post-seek `skipped` count with the host's.

- [ ] **Step 5: Run everything and commit**

Run:
- `cargo test --workspace`;
- `stream_checks.py`, `precision.py` and `work_checks.py`;
- the ARM gates with `--require-music`.

All must pass. Then:

```bash
git commit -m "harden: null empty input, APE size < 32, limit 0, stream_dump codes, carried tests"
```

---

### Task 5: The ARM replay

**Files:**
- Create:
  - `tools/arm/replay.py`;
  - `tools/fuzz/settings.py`: the Python twin of `Settings::parse`.
- Modify:
  - `tools/arm/gates.py`: drop `('stream', 'alt')` and `('stream', 'desc')` from `JUNK_PENDING`, so
    they are gated;
  - `tools/arm/run_bench.py` and the adapters, if batching is needed;
  - `crates/mp3nav-check/examples/check_files.rs`: add `--print-settings`;
  - `README.md` and `PROVENANCE.md`.

**Interfaces:**
- Consumes:
  - `$MP3NAV_CORPUS/{frame,stream}/*`: stream-target files start with their 8 setting bytes;
  - `make_malformed.build`;
  - `check_files --print-settings`, a flag this task adds to Task 2's example. It prints the decoded
    `Settings` as JSON, so `settings.py` can be checked against Rust.
- Produces: `python -P tools/arm/replay.py target/arm [--require-corpus] [--ha]`. It prints a gate
  line per set and profile, then `ARM REPLAY PASS` or `ARM REPLAY FAIL`.

- [ ] **Step 1: Write the failing check**

`replay.py --selftest` decodes 1,000 seeded random 8-byte prefixes with `settings.py` and with
`check_files --print-settings`; the two must agree. Run it before `settings.py` exists: it fails.

- [ ] **Step 2: Implement the replay**

The sets:
- the corpus;
- the malformed set;
- all 8 junk kinds, both lengths;
- the HydrogenAudio pack, with `--ha`.

Each set runs in both profiles:
- **Frame API:** over the whole input. Stream-target files drop their 8 setting bytes first.
- **Stream:**
  - stream-target files: the file's window, seekability and seeks, with whole reads;
  - other sets: window 8192, seekable, with seeks to 1000, 30000 and 4000000000.

Every input must show:
- no fault and no unaligned access (`--check`);
- T7 ≤ 2,048 on every call;
- every call within its SPEC §7 limit (`call_limits`);
- PCM, `tell` and post-seek `skipped` equal to the host's (`decode_raw` or `stream_dump`, with the
  same settings).

`--require-corpus` fails when the corpus is empty. Run many inputs per emulator start if one start
per input is too slow. Report the wall-clock time per set.

- [ ] **Step 3: Run it**

Run:
- `python -P tools/arm/replay.py target/arm --require-corpus --ha`;
- `MP3NAV_MUSIC=… python -P tools/arm/gates.py target/arm --require-music`, which now gates stream
  `alt` and `desc`.

Expected: `ARM REPLAY PASS` and `ARM GATES PASS`.
- If a profile takes more than 2 hours, report the time per set and stop with DONE_WITH_CONCERNS.
- Findings from the replay (ARM differs from the host, a limit or T7 is exceeded) get reproducers
  and fixes as in Task 2, Step 5. At most 3 here.

- [ ] **Step 4: Commit**

```bash
git commit -m "arm: replay gate over the fuzz corpus, malformed set, junk kinds and HA pack"
```

---

### Controller stages (not subagent tasks)

1. **The pre-campaign.** After Task 2's review, run both targets for 6 h with 4 workers each, on
   Task 2's head, in the background. Before Task 5 runs, export the minimized corpus to
   `$MP3NAV_CORPUS`; if the run has not finished, export a snapshot.
2. **Task 6, fix the pre-campaign's findings.** This is an implementer task, TDD with reproducers.
   Skip it, with a ledger note, when there are none.
3. **The final review, its fix wave and the re-review.**
4. **The campaign.** 24 h on the final head (SPEC §8). A fix restarts the 24 h.
5. **The ARM replay of the campaign's minimized corpus:** `ARM REPLAY PASS` in both profiles.
6. **Finish.**
