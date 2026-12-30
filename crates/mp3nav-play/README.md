# `mp3nav` (`crates/mp3nav-play`)

Standalone MPEG audio player and CLI decoder (Layers I / II / III) built directly on `mp3nav-core`
with **zero external crate dependencies**.

- **Windows x64:** full interactive terminal player (drag-and-drop files/folders onto `mp3nav.exe`,
  live WinMM playback, 7 real-time visualizers, keyboard controls, `-R/--remote` control protocol,
  headless `-q`, `--info`/`--json`, stdin `-`, raw `s16le` PCM `-s`, and WAV `-w`). When built with
  `-C target-feature=+crt-static`, `mp3nav.exe` links only `KERNEL32.dll` and `WINMM.dll`.
- **Linux / macOS:** compiles cleanly with `--info`/`--json`, stdin `-`, raw `s16le` PCM `-s`, and
  WAV export `-w`.

## Build

```sh
# Standard release build -> target/release/mp3nav(.exe)
cargo build --locked --release -p mp3nav-play

# Windows zero-VCRUNTIME static-CRT release build (KERNEL32.dll + WINMM.dll only)
RUSTFLAGS="-C target-feature=+crt-static" cargo build --locked --release -p mp3nav-play
```

## CLI Options
- `mp3nav <file-or-folder|- ...>` — play files/folders sequentially (or `-` to read from stdin)
- `-q`, `--quiet` — headless playback (no TUI/stdout) or suppress decode summaries
- `-l`, `--loop` — loop playlist
- `--volume <0..100>` — initial playback/decode volume percentage (default `100`)
- `--start <time>` (`--seek`) — start offset in seconds (`30`, `12.5`), `MM:SS`, or `HH:MM:SS`
- `--wave <mode>` — initial visualizer (`scope`, `oscstereo`, `envelope`, `stereo`, `spectrum`, `meters`, `off`)
- `--info` — print ID3 tags and MPEG stream info, then exit
- `--json` — format `--info` output as RFC-8259 JSON (implies `--info`)
- `-w`, `--wav <file|->` — decode first input to 16-bit PCM WAV (`-` streams WAV to stdout)
- `-s`, `--stdout` — decode input(s) to raw 16-bit signed LE interleaved PCM (`s16le`) on stdout
- `-R`, `--remote` — interactive line-based stdin/stdout remote-control protocol (Windows)
- `--plc` — enable optional packet-loss concealment (ramp-down / silence / ramp-in) on dropped frames
- `--deemphasis <mode>` — de-emphasis filter mode: `auto` (default, follows header bits), `off`, `5015` (50/15 µs), or `j17` (CCITT J.17)
- `--ascii` — force strict 7-bit ASCII UI and text transliteration (also `MP3NAV_ASCII=1`; `NO_COLOR` disables ANSI color)
- `-h`, `--help` — show help

## Program / Script Examples
```powershell
# Probe metadata as JSON directly into PowerShell objects
$meta = mp3nav.exe --info --json "song.mp3" | ConvertFrom-Json
$meta.album; $meta.tag_version; $meta.duration_seconds

# Headless playback from a script starting at 01:15 at 60% volume
mp3nav.exe -q --volume 60 --start 1:15 "song.mp3"

# Pipe an MP3 via stdin to raw 16-bit LE PCM on stdout (mpg123 -s - style)
Get-Content -AsByteStream -Raw "song.mp3" | mp3nav.exe -q -s - > out.pcm
```

## Remote Control Protocol (`-R` / `--remote`)
Commands (stdin, one per line, case-insensitive):
- `LOAD <path>` (`L`) / `LOADPAUSED <path>` (`LP`) — load track and play or hold paused
- `PAUSE [0|1]` (`P`) — toggle or set pause
- `STOP` (`S`) — stop and unload current track
- `JUMP <time|+delta|-delta|pct%>` (`J`) — seek (seconds, `MM:SS`, relative `+/-`, or `%`)
- `VOLUME <0..100>` (`V`) / `MUTE [0|1]` — set volume or mute
- `INFO` / `STATUS` — emit track metadata JSON (`@I`) or playback status JSON (`@S`)
- `SILENCE [0|1]` — suppress/enable periodic `@F` progress frames (default silent when `-q` is also set)
- `QUIT` (`Q`) — stop and exit cleanly (stdin EOF also exits cleanly)

Responses (stdout, line-delimited, flushed immediately):
- `@R MP3Nav` — ready banner
- `@I <json>` — track metadata JSON
- `@S <json>` — playback state JSON (`state`, `file`, `position_samples`, `position_seconds`, `duration_samples`, `duration_seconds`, `volume`, `muted`)
- `@P <0|1|2>` — playback state (`0` stopped/EOF, `1` paused, `2` playing)
- `@F <cur_s> <rem_s> <cur_sample> <dur_sample> <vol> <muted>` — periodic progress (~4 Hz while playing)
- `@V <vol> <muted>` — volume/mute update
- `@E <message>` — error

## Keyboard Controls (Interactive TUI)
| Key | Action |
|---|---|
| `Space` / `k` | Pause / resume |
| `<-` / `->` (`,`, `.`) | Seek -5 s / +5 s |
| `Shift`+`<-`/`->` or `PgDn`/`PgUp` (`[`/`]`) | Seek -30 s / +30 s |
| `0`-`9` | Jump to 0%-90% of track |
| `r` / `Home` | Restart track |
| `Up` / `Down` (`+`/`-`) | Volume +5% / -5% |
| `m` | Mute / unmute |
| `v` / `w` | Cycle visualizer (`Scope` -> `Stereo Scope` -> `Envelope` -> `Stereo L/R` -> `Spectrum` -> `Meters dBFS` -> `Off`) |
| `n` / `Enter`, `p` | Next / previous track |
| `q` / `Esc` / `Ctrl+C` | Quit |
