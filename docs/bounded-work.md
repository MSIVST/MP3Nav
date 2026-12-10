# Bounded work

SPEC 7 ("Bounded work, shown three ways") asks that every call of both APIs does work linear in
what it reads, whatever the input. This file gives the argument. The `work` feature counts the
work, and three checks hold it to the argument's bounds:
- `tests/work.rs` (`cargo test --release -p mp3nav-core --features work`);
- `tools/work_checks.py` on the host;
- the ARM per-call instruction bound (`tools/arm/gates.py`).

## What is counted

`Work` (`src/work.rs`) holds the counts of the last call (`Stream::open`, `read`, `seek`;
`Decoder::decode_frame`). Each call resets them at its start.

| Field | Letter | Counts |
|---|---|---|
| `bytes` | B | Bytes held at the call's start, plus every byte read in the call: window fills and `read_full` (trailing tags, the joined check). The frame API: `input.len()`. |
| `frames` | F | Frames decoded or dropped (incompatible, cut by the end). Also the first frame `open` scans and each frame of the bitrate scan. The frame API: 1 per call. |
| `cands` | C | Candidates the stream rejected in `confirm`. |
| `scan` | | Positions the sync search visited, plus bytes the junk check read (up to the first non-zero skipped byte), plus zero bytes the zero-run scan compared. The stream adds the frame decoder's own visit per frame. |
| `moved` | | Bytes moved by window compaction. |

`Work::check(window)` checks the two invariants, with W = the window (0 for the frame API):

    scan  <= 3B + 64C
    moved <= A·B + W·(F + 2),    A = 8

## Loops

| Where | Iterates over | Bound | Counter |
|---|---|---|---|
| `header::find_frame` | window positions | the positions held; each visited once per window life (below) | scan |
| `Stream::locate`, junk check (`any(b != 0)`) | skipped bytes, up to the first non-zero one | the bytes then consumed | scan |
| `Stream::locate` loop | no-sync chunks, candidates, dropped frames | each pass consumes at least 1 byte or returns | scan, C, F |
| `Stream::confirm` loop | looks: More, then a fill, then Full or End | 3 looks plus 1 at the end of the input | C, moved |
| `Runs::zero_end` loop | remembered runs merged, then one scan | at most 47 merges; each zero byte compared once, plus fewer than 64 per candidate | scan |
| `Runs::drop_before`, `remove`, `insert` | table entries | 48 | — (constant) |
| `Window::compact_and_read`, copy | bytes held | < W | moved |
| `Window::compact_and_read`, reads | source reads | each read returns at least 1 byte or sets `eof`; at most W bytes per fill | B |
| `Window::skip`, read and discard | fills of an empty window | each consumes at least 1 byte; nothing held, so nothing moved | B |
| `read_full` | source reads | the buffer: 160 B (trailing tags) or 4 B (joined check) | B |
| `Stream::open_stream`, ID3v2 tags | tags in a row | each skips at least 10 bytes | B |
| `Stream::open_first_frame`, bitrate scan | headers | 64 frames (`SCAN_FRAMES`) | F |
| `Stream::read` loop | steps until PCM is ready or the stream ends | each step decodes or drops a frame, or ends the stream | F |
| `Stream::seek_to`, walk | frames before the target | 21 frames (R14), plus the search | F |
| `Stream::landing_index` | Xing TOC entries | 100 | — (constant) |
| `tags::id3v2_len`, `trailing_tags_len`, `xing::parse` | fields at fixed offsets | 10 B, 160 B, the frame | — (constant) |
| `Decoder::decode_frame`, sync search and junk check | input positions | `input.len()` | scan |
| Layer III per-frame loops (`l3/`) | granules × channels × lines | 2 × 2 × 576; Huffman pairs and quads stop at 576 lines and at `part2_3_length` (≤ 4,095 bits); 32 subbands × 18 in the hybrid filter; reservoir ≤ 511 B plus the frame | F |
| Layer I/II per-frame loops (`l12/`) | slots × subbands × channels | 12 × 32 × 2 (Layer I); 3 × 12 × 32 × 2 (Layer II) | F |
| `synth.rs` polyphase synthesis | samples × subbands | 18 (or 12, 36) × 32 per channel | F |
| `crc.rs` | protected bits | the frame | F |

Every loop not driven by the input's length is bounded by a format constant, so the F term covers
it.

## The window: a fix in `fill`

`fill` used to compact even when no byte could enter the view: at the end of the input, or when
everything up to the audio range's limit was held. `confirm` fills once per undecided candidate.
So near the end of an input, every rejected candidate moved the held bytes again, for no new byte.
The counter-example is in `tests/work.rs` (`compaction_is_bounded_at_the_end_of_the_input`): with
the old `fill`, one `read` moved 512,436 bytes for B = 1,800.

`fill` now does nothing in those two cases. `skip` calls `compact_and_read` directly, as it did
before. The bytes delivered are unchanged: `tools/work_checks.py` compares every stream run's PCM
with `stream_dump` built without the feature, and `cargo test --workspace` passes.

## scan ≤ 3B + 64C

Within one window life (between two resets: `open`, a seek, `goto`), every byte held is one unit
of B. Each byte is counted at most 3 times, apart from the compares charged to rejected
candidates:

1. **Sync search.** A search starts at the window's start and visits positions up to the
   candidate. The window then consumes up to the candidate, and past it when it is rejected or
   decoded. When no sync is found, the search visits `len - 3` positions and consumes the same
   number. So each position is visited at most once per life. The one exception is a frame's
   first byte: the frame decoder visits it again. Frame starts are never read by the junk check
   and never compared (they are 0xFF), so they stay within 3.
2. **Junk check.** It reads skipped bytes up to the first non-zero one; the skipped bytes are then
   consumed. At most 1 per byte.
3. **Zero-run compares** (`Runs::zero_end`). A candidate's look-ahead starts at
   `at = pos + frame_len`. Within one candidate, `seen` keeps any byte from being compared twice.
   After the candidate's last look, its compares fall into one of two classes:
   - **Remembered.** They lie in a remembered run (64 bytes or more, merged with any run they
     reached). No later query compares a byte of a remembered run:
     - a query inside a run returns its end;
     - a scan stops at the next run's start;
     - an open run continues from its old end.

     Runs are dropped only once the search has passed them, or on a reset (a new life). So each
     byte is compared at most once in this class.
   - **Not remembered.** Fewer than 64 bytes. For a rejected candidate, these are charged to
     64C. For an accepted candidate, they are the zero bytes right after its frame. The search
     resumes at the frame's end, and the next candidate lies past those zeros. So no other
     accepted candidate in the life compares them, and they count once in this byte's budget.

So scan ≤ 3B + 63C. Positions the frame API visits are bounded the same way: scan ≤ 2B there.

## At most 47 live runs

After `drop_before(pos)`, every live run ends after `pos`. Every run starts at the `at` of some
query, and `at ≤ pos' + 2,881` for that candidate's position `pos' ≤ pos`, since within a life
positions only grow. 2,881 B is the longest frame: MPEG-2.5 Layer II, 160 kbit/s, 8 kHz, padded.

Live runs are disjoint and sorted, and each is at least 64 bytes long. Take k live runs:
- runs 2 … k start after `pos` and at or before `pos + 2,881`;
- runs 2 … k−1 also end before run k starts.

So (k − 2) · 64 ≤ 2,880, and k ≤ 47. The table holds 48: one spare, and the "forget the run
farthest ahead" path is never taken. `a_fan_of_runs_stays_within_the_bound` builds 45 live runs
(header m of the longest frame looks ahead to run m). Without `drop_before`, or without the clear
on a seek, it reaches 48.

## moved ≤ A·B + W(F + 2), A = 8

Moves happen only in `compact_and_read`, which moves the bytes held, h < W. A compaction either
reads until the window is full (W − h bytes), or meets the end of the input. Only the second sets
`eof`, after which `fill` no longer compacts in this life: at most one such **end fill** per life.
A fill that reaches the limit still reads until the window is full, and is the last compaction of
the life.

Every other compaction belongs to one of these classes:

- **`locate`'s top fill** (held < 2,048). It moves h < 2,048 and reads W − h > 2,048 (W ≥ 4,096),
  so it moves fewer bytes than it reads. The same holds for the ID3v2 loop (h < 10) and the
  bitrate scan (h < 4). Total: at most B.
- **The not-held fill** of a frame accepted without confirming. It moves < W, and the frame
  follows (decoded, dropped or `Cut`). Charged to W per frame in F.
- **The fill of an accepted candidate** in `confirm`. After one full fill, `confirm` decides: R9
  on a full window, or the evidence is held. So there is at most one per candidate, < W, charged
  to its frame:
  - in `read`, the frame is decoded or dropped in the same call;
  - in `open`, F counts the first frame;
  - in `seek`, the walk's first step decodes it. If the walk takes no step, it is one of the 2
    below.
- **Fills of rejected candidates.** Let f₁, f₂ be two consecutive ones, for candidates c₁ and c₂,
  and let E₀ be the window's end just before f₁.
  - c₁ was undecided at E₀, so its evidence byte x₁ (the first non-zero byte after its frame) is
    at x₁ ≥ E₀ − 3.
  - c₁ was rejected on a whole header, so x₁ + 4 ≤ E, where E is the end at c₂'s look.
  - c₂ was undecided at E, so its zeros run from its own `at₂` to E − 3. That run cannot hold
    x₁, so `at₂` > x₁, and c₂ starts at `pos₂` ≥ `at₂` − 2,881 > E₀ − 2,884.
  - f₂ fills the window to `pos₂` + W. So the pair reads at least W − 2,883 bytes.

  The pairs (f₁, f₂), (f₃, f₄), … are disjoint, so r rejected fills in a life with R bytes read
  number r ≤ 2R / (W − 2,883) + 1. Each moves < W, so in total
  < 2W / (W − 2,883) · R + W.

**A.** Adding these: A ≥ 1 + 2W / (W − 2,883). That is 7.75 at W = 4,096 and 4.09 at W = 8,192,
and it shrinks as W grows. So A = 8, for every window `open` accepts.

**The 2.** Per life, the constant fills are the odd rejected fill (≤ W) and the end fill (≤ W):
- `read` runs in one life, so 2W.
- `seek` starts a life with an empty window. Its constant fills are the odd rejected fill, and
  one of these: the end fill, or the accepted candidate's fill when the walk takes no step. Both
  cannot happen: the end fill is the last compaction of the life.
- `open` can search twice: within the audio range, then, when that fails, from the range's start
  without the limit. That gives up to 4W of constant fills. The first frame is charged to F = 1,
  and a seekable source's bitrate scan counts at least 1 more frame (the first frame itself), so
  W(F + 2) ≥ 4W. That leaves a corner without proof: a file whose range search fails, whose
  first frame is followed by no compatible one (F = 2), and where both searches end with a
  full-window rejected fill and an end fill. No input in the gates comes near it. The worst call,
  over all fixtures, the junk kinds, music and the HydrogenAudio pack at windows 4,096 and 8,192,
  moves 0.125 of its limit.

## Per-call constants: tags, Xing, the bitrate scan, the seek walk

- **Tag parsers.**
  - `id3v2_len` reads 10 bytes per tag; the tag's bytes are then skipped, and the skip reads them
    (B).
  - `trailing_tags_len` parses the last 160 bytes, once per `open`.
- **Xing parser.** It reads fixed offsets of the first frame (the TOC is 100 bytes): bounded by
  the frame, so by F.
- **Bitrate scan.** At most 64 headers from the first frame (`SCAN_FRAMES`), each counted in F.
  Its fills move fewer than 4 bytes.
- **Seek walk.** The landing index is at least `t / spf − 20`, so at most 21 frames are decoded
  and dropped (R14a). The search before them has no byte limit (R14b), and the window bounds above
  cover it.
