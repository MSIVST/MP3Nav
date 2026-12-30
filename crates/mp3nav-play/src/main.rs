mod audio;
mod console;
mod meta;
mod remote;
mod source;
mod ui;

use std::env;
use std::fmt::Write as _;
use std::fs::File;
use std::io::{self, BufWriter, Seek, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::thread;
use std::time::{Duration, Instant};

use mp3nav_core::stream::{DeemphasisMode, Stream};

use crate::audio::AudioOut;
use crate::console::{ConsoleGuard, KeyAction};
use crate::meta::{TrackMeta, collect_inputs, format_bytes, probe_track, probe_track_bytes};
use crate::source::InputSource;
use crate::ui::{UiState, WaveMode};

pub(crate) const STREAM_WIN_LEN: usize = 32 * 1024;

#[derive(Clone, Copy)]
struct DecodeOpts {
    plc: bool,
    deemphasis: DeemphasisMode,
}

impl DecodeOpts {
    fn apply(self, stream: &mut Stream) {
        stream.set_plc(self.plc);
        stream.set_deemphasis(self.deemphasis);
    }
}

struct CliArgs {
    inputs: Vec<PathBuf>,
    wav_out: Option<PathBuf>,
    stdout_pcm: bool,
    info_only: bool,
    json_out: bool,
    quiet: bool,
    remote: bool,
    looping: bool,
    volume: u8,
    start_secs: Option<f64>,
    wave_mode: WaveMode,
    decode: DecodeOpts,
    ascii_only: bool,
    show_help: bool,
}

fn parse_deemphasis_mode(raw: &str) -> Result<DeemphasisMode, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "auto" => Ok(DeemphasisMode::Auto),
        "off" | "none" => Ok(DeemphasisMode::Off),
        "5015" | "50/15" | "cd" => Ok(DeemphasisMode::Force5015),
        "j17" | "ccitt" => Ok(DeemphasisMode::ForceJ17),
        _ => Err(format!(
            "invalid --deemphasis mode: '{raw}' (expected auto|off|5015|j17)"
        )),
    }
}

/// Parse time offset as `SS[.fff]`, `MM:SS[.fff]`, or `HH:MM:SS[.fff]`.
pub(crate) fn parse_time_secs(raw: &str) -> Result<f64, String> {
    let s = raw.trim();
    if s.is_empty() {
        return Err("empty time value".to_string());
    }
    let parts: Vec<&str> = s.split(':').collect();
    if parts.len() > 3 {
        return Err(format!("invalid time format: '{raw}'"));
    }
    let mut total = 0.0f64;
    for (i, part) in parts.iter().enumerate() {
        let is_last = i + 1 == parts.len();
        let val: f64 = if is_last {
            part.parse()
                .map_err(|_| format!("invalid time component '{part}' in '{raw}'"))?
        } else {
            let n: u64 = part
                .parse()
                .map_err(|_| format!("invalid integer time component '{part}' in '{raw}'"))?;
            n as f64
        };
        if !val.is_finite() || val < 0.0 {
            return Err(format!("time must be non-negative: '{raw}'"));
        }
        total = total * 60.0 + val;
    }
    Ok(total)
}

fn parse_args() -> Result<CliArgs, String> {
    let mut cli = CliArgs {
        inputs: Vec::new(),
        wav_out: None,
        stdout_pcm: false,
        info_only: false,
        json_out: false,
        quiet: false,
        remote: false,
        looping: false,
        volume: 100,
        start_secs: None,
        wave_mode: WaveMode::Scope,
        decode: DecodeOpts {
            plc: false,
            deemphasis: DeemphasisMode::Auto,
        },
        ascii_only: false,
        show_help: false,
    };
    let mut args = env::args_os().skip(1);
    let mut positional_only = false;
    while let Some(arg) = args.next() {
        if !positional_only && let Some(s) = arg.to_str() {
            match s {
                "-h" | "--help" => {
                    cli.show_help = true;
                    return Ok(cli);
                }
                "-q" | "--quiet" => {
                    cli.quiet = true;
                    continue;
                }
                "-l" | "--loop" => {
                    cli.looping = true;
                    continue;
                }
                "--info" => {
                    cli.info_only = true;
                    continue;
                }
                "--json" => {
                    cli.json_out = true;
                    continue;
                }
                "-s" | "--stdout" => {
                    cli.stdout_pcm = true;
                    continue;
                }
                "-R" | "--remote" => {
                    cli.remote = true;
                    continue;
                }
                "--ascii" => {
                    cli.ascii_only = true;
                    continue;
                }
                "--plc" => {
                    cli.decode.plc = true;
                    continue;
                }
                "--deemphasis" | "--deemph" => {
                    let Some(val) = args.next() else {
                        return Err(
                            "missing mode after --deemphasis (auto|off|5015|j17)".to_string(),
                        );
                    };
                    cli.decode.deemphasis = parse_deemphasis_mode(&val.to_string_lossy())?;
                    continue;
                }
                "--volume" | "--vol" => {
                    let Some(val) = args.next() else {
                        return Err("missing 0..100 value after --volume".to_string());
                    };
                    let vs = val.to_string_lossy();
                    let pct: u8 = vs
                        .parse()
                        .map_err(|_| format!("invalid --volume value: '{vs}' (expected 0..100)"))?;
                    if pct > 100 {
                        return Err(format!("--volume out of range 0..100: {pct}"));
                    }
                    cli.volume = pct;
                    continue;
                }
                "--start" | "--seek" => {
                    let Some(val) = args.next() else {
                        return Err("missing time value after --start / --seek".to_string());
                    };
                    let secs = parse_time_secs(&val.to_string_lossy())?;
                    cli.start_secs = Some(secs);
                    continue;
                }
                "--wave" => {
                    let Some(val) = args.next() else {
                        return Err(
                            "missing mode after --wave (scope|oscstereo|envelope|stereo|spectrum|meters|off)"
                                .to_string(),
                        );
                    };
                    cli.wave_mode = WaveMode::parse(&val.to_string_lossy())?;
                    continue;
                }
                "-w" | "--wav" => {
                    let Some(out) = args.next() else {
                        return Err("missing output path after -w / --wav".to_string());
                    };
                    cli.wav_out = Some(PathBuf::from(out));
                    continue;
                }
                "--" => {
                    positional_only = true;
                    continue;
                }
                // Bare `-` is stdin audio input, not an unknown flag.
                "-" => {
                    cli.inputs.push(PathBuf::from("-"));
                    continue;
                }
                _ if s.starts_with('-') && s.len() > 1 && !Path::new(s).exists() => {
                    return Err(format!("unknown option: {s}"));
                }
                _ => {}
            }
        }
        cli.inputs.push(PathBuf::from(arg));
    }

    if cli.json_out && !cli.remote && !cli.stdout_pcm && cli.wav_out.is_none() {
        cli.info_only = true;
    }
    if cli.stdout_pcm && cli.wav_out.is_some() {
        return Err("cannot combine -s/--stdout with -w/--wav".to_string());
    }
    if cli.remote && (cli.stdout_pcm || cli.wav_out.is_some() || cli.info_only) {
        return Err("cannot combine -R/--remote with --info, -w/--wav, or -s/--stdout".to_string());
    }
    if cli.remote && cli.inputs.iter().any(|p| p == Path::new("-")) {
        return Err("cannot read audio from stdin (-) while using -R/--remote".to_string());
    }
    Ok(cli)
}

fn env_force_ascii() -> bool {
    env::var("MP3NAV_ASCII")
        .is_ok_and(|v| matches!(v.as_str(), "1" | "true" | "TRUE" | "yes" | "YES"))
}

fn env_is_dumb_term() -> bool {
    env::var("TERM").is_ok_and(|t| t.eq_ignore_ascii_case("dumb"))
}

fn env_no_color() -> bool {
    env::var_os("NO_COLOR").is_some()
}

fn print_usage() {
    console::write_stdout(concat!(
        "MP3Nav - standalone MPEG Audio player & CLI decoder (Layers I/II/III)\n",
        "\n",
        "Usage:\n",
        "  Drag and drop one or more .mp3/.mp2/.mp1 files or folders onto mp3nav.exe\n",
        "  mp3nav.exe [options] <file-or-folder|- ...>\n",
        "\n",
        "Options:\n",
        "  -q, --quiet        Headless playback (no TUI/stdout) or quiet decode summary\n",
        "  -l, --loop         Loop the playlist\n",
        "      --volume <N>   Initial volume percentage (0..100, default 100)\n",
        "      --start <T>    Start offset in seconds, MM:SS, or HH:MM:SS (alias --seek)\n",
        "      --wave <mode>  Initial visualizer: scope, oscstereo, envelope, stereo,\n",
        "                     spectrum, meters, off (default: scope)\n",
        "      --info         Print ID3 tags and MPEG stream info, then exit\n",
        "      --json         Format --info output as JSON\n",
        "  -w, --wav <file|-> Decode first input to 16-bit PCM WAV ('-' writes to stdout)\n",
        "  -s, --stdout       Decode input(s) to raw 16-bit LE PCM (s16le) on stdout\n",
        "  -R, --remote       Interactive stdin/stdout remote-control mode\n",
        "      --plc          Enable packet-loss concealment (ramp/mute) on dropped frames\n",
        "      --deemphasis <mode>\n",
        "                     De-emphasis filter: auto (default), off, 5015, j17\n",
        "      --ascii        Use strict 7-bit ASCII UI and text transliteration\n",
        "  -h, --help         Show this help\n",
        "\n",
        "Input:\n",
        "  Use '-' to read an MPEG stream from standard input.\n",
        "\n",
        "Keyboard controls during playback:\n",
        "  Space / k          Pause / resume\n",
        "  Left / Right       Seek -5 s / +5 s  (Shift or PgUp/PgDn: +/-30 s)\n",
        "  0..9               Jump to 0%..90% of track\n",
        "  r / Home           Restart current track\n",
        "  Up / Down (+ / -)  Volume +5% / -5%\n",
        "  m                  Mute / unmute\n",
        "  v / w              Cycle visualizer (Scope/OscStereo/Env/Stereo/Spec/Meters/Off)\n",
        "  n / Enter, p       Next / previous track\n",
        "  q / Esc / Ctrl+C   Quit\n",
    ));
}

pub(crate) fn json_escape(raw: &str, ascii_only: bool) -> String {
    let text;
    let src = if ascii_only {
        text = ui::to_ascii_clean(raw);
        text.as_str()
    } else {
        raw
    };
    let mut out = String::with_capacity(src.len());
    for ch in src.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0C}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c if ascii_only && !c.is_ascii() => {
                let mut u16buf = [0u16; 2];
                for unit in c.encode_utf16(&mut u16buf) {
                    let _ = write!(out, "\\u{unit:04x}");
                }
            }
            c => out.push(c),
        }
    }
    out
}

fn push_json_opt_str(out: &mut String, key: &str, val: Option<&str>, ascii_only: bool) {
    let _ = write!(out, ",\"{key}\":");
    match val {
        Some(v) => {
            out.push('"');
            out.push_str(&json_escape(v, ascii_only));
            out.push('"');
        }
        None => out.push_str("null"),
    }
}

pub(crate) fn format_meta_json(
    path: &Path,
    meta: &TrackMeta,
    file_len: Option<u64>,
    ascii_only: bool,
) -> String {
    let mut out = String::with_capacity(256);
    let path_str = path.to_string_lossy();
    let _ = write!(
        out,
        "{{\"path\":\"{}\",\"file\":\"{}\"",
        json_escape(&path_str, ascii_only),
        json_escape(&meta.filename, ascii_only)
    );
    match file_len {
        Some(n) => {
            let _ = write!(out, ",\"file_size\":{n}");
        }
        None => out.push_str(",\"file_size\":null"),
    }
    push_json_opt_str(&mut out, "title", meta.tags.title.as_deref(), ascii_only);
    push_json_opt_str(&mut out, "artist", meta.tags.artist.as_deref(), ascii_only);
    push_json_opt_str(&mut out, "album", meta.tags.album.as_deref(), ascii_only);
    push_json_opt_str(&mut out, "year", meta.tags.year.as_deref(), ascii_only);
    push_json_opt_str(&mut out, "track", meta.tags.track.as_deref(), ascii_only);
    push_json_opt_str(&mut out, "tag_version", meta.tags.tag_version.as_deref(), ascii_only);
    let _ = write!(
        out,
        ",\"mpeg_version\":\"{}\",\"layer\":\"{}\",\"mode\":\"{}\",\"sample_rate\":{},\"channels\":{},\"bitrate_kbps\":{},\"vbr\":{}",
        meta.version,
        meta.layer,
        meta.mode,
        meta.sample_rate,
        meta.channels,
        meta.bitrate_kbps,
        if meta.is_vbr { "true" } else { "false" }
    );
    push_json_opt_str(&mut out, "encoder", meta.encoder.as_deref(), ascii_only);
    match meta.duration_samples {
        Some(dur) => {
            let secs = if meta.sample_rate > 0 {
                dur as f64 / f64::from(meta.sample_rate)
            } else {
                0.0
            };
            let _ = write!(
                out,
                ",\"duration_samples\":{dur},\"duration_seconds\":{secs:.3},\"duration_exact\":{}",
                if meta.duration_exact { "true" } else { "false" }
            );
        }
        None => {
            out.push_str(",\"duration_samples\":null,\"duration_seconds\":null,\"duration_exact\":false");
        }
    }
    out.push('}');
    out
}

fn probe_opened(path: &Path, src: &InputSource, stream: &Stream) -> TrackMeta {
    let rate = stream.rate();
    let ch = stream.channels().clamp(1, 2);
    if let Some(prefix) = src.captured_prefix() {
        probe_track_bytes(
            "<stdin>",
            prefix,
            rate,
            ch,
            stream.duration(),
            stream.duration_exact(),
        )
    } else {
        probe_track(path, rate, ch, stream.duration(), stream.duration_exact())
    }
}

fn run_info(playlist: &[PathBuf], as_array: bool, json_out: bool, ascii_only: bool) -> ExitCode {
    let mut win = vec![0u8; STREAM_WIN_LEN];
    let mut stream = Box::new(Stream::default());
    let mut any_err = false;
    let mut json_items: Vec<String> = Vec::new();

    for (idx, path) in playlist.iter().enumerate() {
        if !json_out && idx > 0 {
            console::write_stdout("\n");
        }
        let mut src = match InputSource::open(path) {
            Ok(s) => s,
            Err(e) => {
                any_err = true;
                if json_out {
                    json_items.push(format!(
                        "{{\"path\":\"{}\",\"error\":\"{}\"}}",
                        json_escape(&path.to_string_lossy(), ascii_only),
                        json_escape(&e.to_string(), ascii_only)
                    ));
                } else {
                    eprintln!("{}: {e}", path.display());
                }
                continue;
            }
        };
        if let Err(e) = stream.open(&mut win, &mut src) {
            any_err = true;
            if json_out {
                json_items.push(format!(
                    "{{\"path\":\"{}\",\"error\":\"decode error ({e:?})\"}}",
                    json_escape(&path.to_string_lossy(), ascii_only)
                ));
            } else {
                eprintln!("{}: decode error ({e:?})", path.display());
            }
            continue;
        }
        let meta = probe_opened(path, &src, &stream);
        if json_out {
            json_items.push(format_meta_json(path, &meta, src.file_len(), ascii_only));
        } else {
            let text = format_meta_plain(&meta, src.file_len(), ascii_only);
            console::write_stdout(&text);
        }
    }

    if json_out {
        let mut out = String::new();
        if as_array || json_items.len() > 1 {
            out.push_str("[\n");
            for (i, item) in json_items.iter().enumerate() {
                out.push_str("  ");
                out.push_str(item);
                if i + 1 < json_items.len() {
                    out.push(',');
                }
                out.push('\n');
            }
            out.push_str("]\n");
        } else if let Some(only) = json_items.first() {
            out.push_str(only);
            out.push('\n');
        } else {
            out.push_str("[]\n");
        }
        console::write_stdout(&out);
    }

    if any_err {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

fn format_meta_plain(meta: &TrackMeta, file_len: Option<u64>, ascii_only: bool) -> String {
    let clean = |s: &str| -> String {
        if ascii_only {
            ui::to_ascii_clean(s)
        } else {
            s.to_string()
        }
    };
    let mut out = String::new();
    if let Some(t) = meta.tags.title.as_deref() {
        let _ = writeln!(out, "Title   : {}", clean(t));
    }
    if let Some(a) = meta.tags.artist.as_deref() {
        let _ = writeln!(out, "Artist  : {}", clean(a));
    }
    if let Some(alb) = meta.tags.album.as_deref() {
        let _ = writeln!(out, "Album   : {}", clean(alb));
    }
    if let Some(yr) = meta.tags.year.as_deref() {
        let _ = writeln!(out, "Year    : {}", clean(yr));
    }
    if let Some(tr) = meta.tags.track.as_deref() {
        let _ = writeln!(out, "Track   : {}", clean(tr));
    }
    match file_len {
        Some(len) => {
            let _ = writeln!(out, "File    : {} ({})", clean(&meta.filename), format_bytes(len));
        }
        None => {
            let _ = writeln!(out, "File    : {}", clean(&meta.filename));
        }
    }
    let br_kind = if meta.is_vbr { "VBR" } else { "CBR" };
    let tag_str = meta.tags.tag_version.as_deref().unwrap_or("No tags");
    let _ = write!(
        out,
        "Format  : {} {}, {} Hz, {} ({} ch), {} kbps {}",
        meta.version,
        meta.layer,
        meta.sample_rate,
        meta.mode,
        meta.channels,
        meta.bitrate_kbps,
        br_kind
    );
    if let Some(enc) = meta.encoder.as_deref() {
        let _ = write!(out, ", {}", clean(enc));
    }
    let _ = writeln!(out, ", {tag_str}");
    match meta.duration_samples {
        Some(dur) => {
            let exact = if meta.duration_exact {
                "exact"
            } else {
                "estimated"
            };
            let _ = writeln!(
                out,
                "Duration: {} ({dur} samples, {exact})",
                ui::format_time(dur, meta.sample_rate)
            );
        }
        None => {
            let _ = writeln!(out, "Duration: unknown");
        }
    }
    out
}

fn apply_volume_pcm(pcm: &mut [i16], volume_pct: u8) {
    if volume_pct >= 100 {
        return;
    }
    if volume_pct == 0 {
        pcm.fill(0);
        return;
    }
    let v = i32::from(volume_pct);
    let gain_q15 = (v * v * 32_768 + 5_000) / 10_000;
    for s in pcm.iter_mut() {
        *s = ((i32::from(*s) * gain_q15) >> 15) as i16;
    }
}

fn apply_start_seek(
    stream: &mut Stream,
    win: &mut [u8],
    src: &mut InputSource,
    start_secs: Option<f64>,
) -> Result<u64, String> {
    let Some(secs) = start_secs else {
        return Ok(0);
    };
    if secs <= 0.0 {
        return Ok(0);
    }
    if src.is_stdin() {
        return Err("cannot use --start/--seek on non-seekable stdin (-)".to_string());
    }
    let rate = stream.rate();
    let mut target = (secs * f64::from(rate)).round() as u64;
    if let Some(dur) = stream.duration() {
        target = target.min(dur);
    }
    stream
        .seek(win, src, target)
        .map_err(|e| format!("seek to {secs:.2}s failed ({e:?})"))?;
    Ok(stream.tell())
}

fn write_wav_header<W: Write>(
    w: &mut W,
    rate: u32,
    channels: u16,
    data_bytes: u32,
) -> io::Result<()> {
    let block_align = channels * 2;
    let byte_rate = rate.saturating_mul(u32::from(block_align));
    let riff_size = if data_bytes == u32::MAX {
        u32::MAX
    } else {
        36u32.saturating_add(data_bytes)
    };
    w.write_all(b"RIFF")?;
    w.write_all(&riff_size.to_le_bytes())?;
    w.write_all(b"WAVE")?;
    w.write_all(b"fmt ")?;
    w.write_all(&16u32.to_le_bytes())?;
    w.write_all(&1u16.to_le_bytes())?; // PCM
    w.write_all(&channels.to_le_bytes())?;
    w.write_all(&rate.to_le_bytes())?;
    w.write_all(&byte_rate.to_le_bytes())?;
    w.write_all(&block_align.to_le_bytes())?;
    w.write_all(&16u16.to_le_bytes())?;
    w.write_all(b"data")?;
    w.write_all(&data_bytes.to_le_bytes())?;
    Ok(())
}

fn run_wav_export(
    input: &Path,
    output: &Path,
    volume_pct: u8,
    start_secs: Option<f64>,
    decode: DecodeOpts,
    quiet: bool,
) -> Result<(), String> {
    console::install_ctrl_handler();
    let t0 = Instant::now();
    let mut win = vec![0u8; STREAM_WIN_LEN];
    let mut src = InputSource::open(input).map_err(|e| format!("{}: {e}", input.display()))?;
    let mut stream = Box::new(Stream::default());
    stream
        .open(&mut win, &mut src)
        .map_err(|e| format!("{}: failed to open MPEG stream ({e:?})", input.display()))?;
    decode.apply(&mut stream);

    let start_sample = apply_start_seek(&mut stream, &mut win, &mut src, start_secs)?;
    let rate = stream.rate();
    let channels = u16::from(stream.channels().clamp(1, 2));
    let to_stdout = output == Path::new("-");

    let mut pcm = [0i16; 2 * 1152];
    let mut bytes_buf = [0u8; 4 * 1152];
    let mut total_samples: u64 = 0;

    if to_stdout {
        let stdout = io::stdout();
        let mut writer = BufWriter::with_capacity(64 * 1024, stdout.lock());
        let expected_bytes = match stream.duration() {
            Some(dur) if stream.duration_exact() => {
                let rem = dur.saturating_sub(start_sample);
                (rem.saturating_mul(u64::from(channels)).saturating_mul(2))
                    .min(u64::from(u32::MAX)) as u32
            }
            _ => u32::MAX,
        };
        if let Err(e) = write_wav_header(&mut writer, rate, channels, expected_bytes) {
            if e.kind() == io::ErrorKind::BrokenPipe {
                return Ok(());
            }
            return Err(e.to_string());
        }
        loop {
            if console::quit_requested() {
                break;
            }
            let n = stream
                .read(&mut win, &mut src, &mut pcm)
                .map_err(|e| format!("decode error: {e:?}"))?;
            if n == 0 {
                break;
            }
            let count = n * usize::from(channels);
            apply_volume_pcm(&mut pcm[..count], volume_pct);
            for (dst, &s) in bytes_buf.as_chunks_mut::<2>().0.iter_mut().zip(&pcm[..count]) {
                *dst = s.to_le_bytes();
            }
            if let Err(e) = writer.write_all(&bytes_buf[..count * 2]) {
                if e.kind() == io::ErrorKind::BrokenPipe {
                    return Ok(());
                }
                return Err(e.to_string());
            }
            total_samples += n as u64;
        }
        let _ = writer.flush();
        if !quiet {
            let elapsed = t0.elapsed().as_secs_f64();
            let audio_secs = total_samples as f64 / f64::from(rate.max(1));
            let speed = if elapsed > 0.0 { audio_secs / elapsed } else { 0.0 };
            eprintln!(
                "Decoded {} -> <stdout WAV> ({} Hz, {} ch, {}, {:.1}x realtime, {} skipped)",
                input.display(),
                rate,
                channels,
                ui::format_time(total_samples, rate),
                speed,
                stream.skipped_frames()
            );
        }
        return Ok(());
    }

    let out_file = File::create(output).map_err(|e| format!("{}: {e}", output.display()))?;
    let mut writer = BufWriter::new(out_file);
    write_wav_header(&mut writer, rate, channels, 0).map_err(|e| e.to_string())?;

    loop {
        if console::quit_requested() {
            break;
        }
        let n = stream
            .read(&mut win, &mut src, &mut pcm)
            .map_err(|e| format!("decode error: {e:?}"))?;
        if n == 0 {
            break;
        }
        let count = n * usize::from(channels);
        apply_volume_pcm(&mut pcm[..count], volume_pct);
        for (dst, &s) in bytes_buf.as_chunks_mut::<2>().0.iter_mut().zip(&pcm[..count]) {
            *dst = s.to_le_bytes();
        }
        writer
            .write_all(&bytes_buf[..count * 2])
            .map_err(|e| e.to_string())?;
        total_samples += n as u64;
    }

    let data_bytes = (total_samples * u64::from(channels) * 2).min(u64::from(u32::MAX)) as u32;
    let mut out_file = writer.into_inner().map_err(|e| e.to_string())?;
    out_file
        .seek(io::SeekFrom::Start(0))
        .map_err(|e| e.to_string())?;
    write_wav_header(&mut out_file, rate, channels, data_bytes).map_err(|e| e.to_string())?;
    out_file.flush().map_err(|e| e.to_string())?;

    if !quiet {
        let elapsed = t0.elapsed().as_secs_f64();
        let audio_secs = total_samples as f64 / f64::from(rate.max(1));
        let speed = if elapsed > 0.0 { audio_secs / elapsed } else { 0.0 };
        let msg = format!(
            "Decoded {} -> {} ({} Hz, {} ch, {}, {:.1}x realtime, {} skipped)\n",
            input.display(),
            output.display(),
            rate,
            channels,
            ui::format_time(total_samples, rate),
            speed,
            stream.skipped_frames()
        );
        console::write_stdout(&msg);
    }
    Ok(())
}

fn run_stdout_pcm(
    playlist: &[PathBuf],
    volume_pct: u8,
    start_secs: Option<f64>,
    decode: DecodeOpts,
    quiet: bool,
) -> Result<(), String> {
    console::install_ctrl_handler();
    let mut win = vec![0u8; STREAM_WIN_LEN];
    let mut stream = Box::new(Stream::default());
    let mut pcm = [0i16; 2 * 1152];
    let mut bytes_buf = [0u8; 4 * 1152];

    let stdout = io::stdout();
    let mut writer = BufWriter::with_capacity(64 * 1024, stdout.lock());

    for (idx, path) in playlist.iter().enumerate() {
        if console::quit_requested() {
            break;
        }
        let mut src = InputSource::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
        stream
            .open(&mut win, &mut src)
            .map_err(|e| format!("{}: failed to open MPEG stream ({e:?})", path.display()))?;
        decode.apply(&mut stream);
        if idx == 0 {
            apply_start_seek(&mut stream, &mut win, &mut src, start_secs)?;
        }
        let rate = stream.rate();
        let channels = usize::from(stream.channels().clamp(1, 2));
        if !quiet {
            eprintln!(
                "PCM s16le: {} ({} Hz, {} ch)",
                path.display(),
                rate,
                channels
            );
        }
        loop {
            if console::quit_requested() {
                break;
            }
            let n = stream
                .read(&mut win, &mut src, &mut pcm)
                .map_err(|e| format!("decode error: {e:?}"))?;
            if n == 0 {
                break;
            }
            let count = n * channels;
            apply_volume_pcm(&mut pcm[..count], volume_pct);
            for (dst, &s) in bytes_buf.as_chunks_mut::<2>().0.iter_mut().zip(&pcm[..count]) {
                *dst = s.to_le_bytes();
            }
            if let Err(e) = writer.write_all(&bytes_buf[..count * 2]) {
                if e.kind() == io::ErrorKind::BrokenPipe {
                    return Ok(());
                }
                return Err(e.to_string());
            }
        }
    }
    let _ = writer.flush();
    Ok(())
}

enum TrackExit {
    Next,
    Prev,
    Quit,
}

pub(crate) fn fill_chunk(
    stream: &mut Stream,
    win: &mut [u8],
    src: &mut InputSource,
    pcm: &mut [i16],
    target_samples: usize,
    channels: usize,
) -> (usize, bool) {
    let mut got_samples = 0usize;
    while got_samples < target_samples {
        let start = got_samples * channels;
        let end = target_samples * channels;
        match stream.read(win, src, &mut pcm[start..end]) {
            Ok(0) => return (got_samples, true),
            Ok(n) => got_samples += n,
            Err(_) => return (got_samples, true),
        }
    }
    (got_samples, false)
}

fn play_playlist_quiet(
    playlist: &[PathBuf],
    looping: bool,
    volume_pct: u8,
    start_secs: Option<f64>,
    decode: DecodeOpts,
) -> Result<(), String> {
    console::install_ctrl_handler();
    let mut win = vec![0u8; STREAM_WIN_LEN];
    let mut stream = Box::new(Stream::default());
    let mut audio: Option<AudioOut> = None;
    let mut pcm_buf = vec![0i16; 2 * 1152];
    let mut track_idx: usize = 0;
    let mut played_any = false;
    let mut first_track = true;
    let mut last_err: Option<String> = None;

    while track_idx < playlist.len() {
        if console::quit_requested() {
            break;
        }
        let path = &playlist[track_idx];
        let mut src = match InputSource::open(path) {
            Ok(s) => s,
            Err(e) => {
                last_err = Some(format!("{}: {e}", path.display()));
                track_idx += 1;
                continue;
            }
        };
        if let Err(e) = stream.open(&mut win, &mut src) {
            last_err = Some(format!("{}: not a supported MPEG audio stream ({e:?})", path.display()));
            track_idx += 1;
            continue;
        }
        decode.apply(&mut stream);
        if first_track {
            apply_start_seek(&mut stream, &mut win, &mut src, start_secs)?;
            first_track = false;
        }
        played_any = true;
        let rate = stream.rate();
        let ch = stream.channels().clamp(1, 2);
        let need_reopen = audio
            .as_ref()
            .is_none_or(|a| a.sample_rate() != rate || a.channels() != u16::from(ch));
        if need_reopen {
            drop(audio.take());
            audio = Some(AudioOut::open(rate, ch)?);
        } else if let Some(a) = audio.as_mut() {
            a.flush();
            a.set_paused(false);
        }
        let out_dev = audio.as_mut().unwrap();
        let chunk_samples = out_dev.chunk_samples();
        let ch_usize = usize::from(ch);
        let mut eof = false;

        loop {
            if console::quit_requested() {
                out_dev.flush();
                drop(audio);
                return Ok(());
            }
            while !eof {
                let Some(slot) = out_dev.next_free_slot() else {
                    break;
                };
                let (got, hit_eof) =
                    fill_chunk(&mut stream, &mut win, &mut src, &mut pcm_buf, chunk_samples, ch_usize);
                if got > 0 {
                    out_dev.submit(slot, &pcm_buf, got, volume_pct, false)?;
                }
                if hit_eof {
                    eof = true;
                }
            }
            if eof && !out_dev.has_in_flight() {
                break;
            }
            thread::sleep(Duration::from_millis(12));
        }

        if src.is_stdin() {
            // Stdin cannot be rewound even if --loop is set.
            track_idx += 1;
        } else {
            track_idx += 1;
            if track_idx >= playlist.len() && looping {
                track_idx = 0;
            }
        }
    }

    drop(audio);
    if !played_any {
        if let Some(err) = last_err {
            return Err(err);
        }
        return Err("no playable MPEG audio files found".to_string());
    }
    Ok(())
}

fn play_playlist(
    playlist: &[PathBuf],
    looping: bool,
    force_ascii: bool,
    initial_volume: u8,
    start_secs: Option<f64>,
    initial_wave_mode: WaveMode,
    decode: DecodeOpts,
) -> Result<(), String> {
    let stdin_is_audio = playlist.iter().any(|p| p == Path::new("-"));
    let console = ConsoleGuard::enter(stdin_is_audio);
    let dumb = env_is_dumb_term();
    let ascii_only = force_ascii || env_force_ascii() || dumb || !console.is_console_out();
    let use_color = console.vt_enabled() && !dumb && !env_no_color();
    let mut win = vec![0u8; STREAM_WIN_LEN];
    let mut stream = Box::new(Stream::default());
    let mut audio: Option<AudioOut> = None;

    let mut volume_pct: u8 = initial_volume.min(100);
    let mut muted = false;
    let mut wave_mode = initial_wave_mode;
    let mut track_idx: usize = 0;
    let mut played_any = false;
    let mut first_track = true;
    let mut last_err: Option<String> = None;

    let mut pcm_buf = vec![0i16; 2 * 1152];
    let mut wave_buf = Vec::new();
    let mut wave_buf_r = Vec::new();
    let mut spec_raw = Vec::new();
    let mut spec_smooth = Vec::new();
    let mut spec_peaks = Vec::new();
    let mut spec_hold_ticks = Vec::new();
    let mut frame_buf = String::with_capacity(8192);

    while track_idx < playlist.len() {
        if console::quit_requested() {
            break;
        }
        let path = &playlist[track_idx];
        let mut src = match InputSource::open(path) {
            Ok(s) => s,
            Err(e) => {
                last_err = Some(format!("{}: {e}", path.display()));
                track_idx += 1;
                continue;
            }
        };
        if let Err(e) = stream.open(&mut win, &mut src) {
            last_err = Some(format!("{}: not a supported MPEG audio stream ({e:?})", path.display()));
            track_idx += 1;
            continue;
        }
        decode.apply(&mut stream);

        let mut track_start_sample: u64 = 0;
        if first_track {
            track_start_sample = apply_start_seek(&mut stream, &mut win, &mut src, start_secs)?;
            first_track = false;
        }

        played_any = true;
        let rate = stream.rate();
        let ch = stream.channels().clamp(1, 2);
        let meta = probe_opened(path, &src, &stream);

        let title_bar = match meta.tags.artist.as_deref() {
            Some(a) => format!("MP3Nav - {a} - {}", meta.display_title()),
            None => format!("MP3Nav - {}", meta.display_title()),
        };
        console.set_title(&title_bar);

        // Reuse open audio device if rate & channels match; otherwise reopen cleanly.
        let need_reopen = audio
            .as_ref()
            .is_none_or(|a| a.sample_rate() != rate || a.channels() != u16::from(ch));
        if need_reopen {
            drop(audio.take());
            audio = Some(AudioOut::open(rate, ch)?);
        } else if let Some(a) = audio.as_mut() {
            a.flush();
            a.set_paused(false);
        }
        let out_dev = audio.as_mut().unwrap();
        let chunk_samples = out_dev.chunk_samples();
        let ch_usize = usize::from(ch);

        let mut eof = false;
        let mut peak_l_smooth = 0.0f32;
        let mut peak_r_smooth = 0.0f32;
        let mut rms_l_smooth = 0.0f32;
        let mut rms_r_smooth = 0.0f32;
        let mut hold_l = 0.0f32;
        let mut hold_r = 0.0f32;
        let mut hold_l_ticks: u8 = 0;
        let mut hold_r_ticks: u8 = 0;
        let mut clip_l_until: Option<Instant> = None;
        let mut clip_r_until: Option<Instant> = None;
        spec_smooth.fill(0.0);
        spec_peaks.fill(0.0);
        spec_hold_ticks.fill(0);
        let mut toast: Option<(String, Instant)> = None;
        let mut last_render = Instant::now() - Duration::from_secs(1);
        let mut last_size = (0usize, 0usize);

        let exit_reason = loop {
            if console::quit_requested() {
                break TrackExit::Quit;
            }

            let mut dirty = false;
            let keys = console.poll_keys();
            let mut nav: Option<TrackExit> = None;

            for key in keys {
                dirty = true;
                match key {
                    KeyAction::Quit => {
                        nav = Some(TrackExit::Quit);
                        break;
                    }
                    KeyAction::NextTrack => {
                        nav = Some(TrackExit::Next);
                        break;
                    }
                    KeyAction::PrevTrack => {
                        nav = Some(TrackExit::Prev);
                        break;
                    }
                    KeyAction::TogglePause => {
                        let p = !out_dev.is_paused();
                        out_dev.set_paused(p);
                        toast = Some((
                            if p { "Paused".to_string() } else { "Resumed".to_string() },
                            Instant::now() + Duration::from_millis(1200),
                        ));
                    }
                    KeyAction::SeekSeconds(delta_s) => {
                        if src.is_stdin() {
                            toast = Some((
                                "Seek unsupported on stdin".to_string(),
                                Instant::now() + Duration::from_millis(1200),
                            ));
                            continue;
                        }
                        let played = out_dev.played_since_reset();
                        let cur = track_start_sample.saturating_add(played);
                        let delta_samples = delta_s.saturating_mul(i64::from(rate));
                        let mut target = if delta_samples >= 0 {
                            cur.saturating_add(delta_samples as u64)
                        } else {
                            cur.saturating_sub(delta_samples.unsigned_abs())
                        };
                        if let Some(dur) = meta.duration_samples {
                            target = target.min(dur);
                        }
                        out_dev.flush();
                        if stream.seek(&mut win, &mut src, target).is_ok() {
                            track_start_sample = stream.tell();
                            eof = false;
                        }
                        let sign = if delta_s >= 0 { "+" } else { "" };
                        toast = Some((
                            format!("Seek {sign}{delta_s}s"),
                            Instant::now() + Duration::from_millis(1200),
                        ));
                    }
                    KeyAction::JumpPercent(pct) => {
                        if let Some(dur) = meta.duration_samples
                            && !src.is_stdin()
                        {
                            let target = dur.saturating_mul(u64::from(pct)) / 100;
                            out_dev.flush();
                            if stream.seek(&mut win, &mut src, target).is_ok() {
                                track_start_sample = stream.tell();
                                eof = false;
                            }
                            toast = Some((
                                format!("Jump {pct}%"),
                                Instant::now() + Duration::from_millis(1200),
                            ));
                        }
                    }
                    KeyAction::RestartTrack => {
                        if !src.is_stdin() {
                            out_dev.flush();
                            if stream.seek(&mut win, &mut src, 0).is_ok() {
                                track_start_sample = 0;
                                eof = false;
                            }
                            toast = Some((
                                "Restart".to_string(),
                                Instant::now() + Duration::from_millis(1200),
                            ));
                        }
                    }
                    KeyAction::VolumeDelta(delta) => {
                        let next = (i16::from(volume_pct) + i16::from(delta)).clamp(0, 100) as u8;
                        volume_pct = next;
                        if delta > 0 && muted {
                            muted = false;
                        }
                        toast = Some((
                            format!("Volume {volume_pct}%"),
                            Instant::now() + Duration::from_millis(1200),
                        ));
                    }
                    KeyAction::ToggleMute => {
                        muted = !muted;
                        toast = Some((
                            if muted { "Muted".to_string() } else { "Unmuted".to_string() },
                            Instant::now() + Duration::from_millis(1200),
                        ));
                    }
                    KeyAction::ToggleWaveMode => {
                        wave_mode = wave_mode.next();
                        toast = Some((
                            format!("Visualizer: {}", wave_mode.label()),
                            Instant::now() + Duration::from_millis(1200),
                        ));
                    }
                }
            }

            if let Some(action) = nav {
                out_dev.flush();
                break action;
            }

            // Refill all free audio buffers while not at EOF.
            while !eof {
                let Some(slot) = out_dev.next_free_slot() else {
                    break;
                };
                let (got, hit_eof) =
                    fill_chunk(&mut stream, &mut win, &mut src, &mut pcm_buf, chunk_samples, ch_usize);
                if got > 0 {
                    out_dev.submit(slot, &pcm_buf, got, volume_pct, muted)?;
                }
                if hit_eof {
                    eof = true;
                }
            }

            if eof && !out_dev.has_in_flight() {
                break TrackExit::Next;
            }

            // Render UI at ~30 fps or immediately on user input.
            let now = Instant::now();
            if dirty || now.duration_since(last_render) >= Duration::from_millis(33) {
                last_render = now;
                if toast.as_ref().is_some_and(|(_, exp)| now >= *exp) {
                    toast = None;
                }

                let (cols, rows) = console.size();
                let resized = (cols, rows) != last_size;
                last_size = (cols, rows);
                let plot_cols = ui::wave_plot_cols(cols);
                wave_buf.resize(plot_cols, 0.0);

                let played = out_dev.played_since_reset();
                let mut cur_sample = track_start_sample.saturating_add(played);
                if let Some(dur) = meta.duration_samples {
                    cur_sample = cur_sample.min(dur);
                }

                let meters = out_dev.snapshot_meters(played);
                let paused = out_dev.is_paused();
                if paused {
                    peak_l_smooth *= 0.85;
                    peak_r_smooth *= 0.85;
                    rms_l_smooth *= 0.85;
                    rms_r_smooth *= 0.85;
                    hold_l *= 0.94;
                    hold_r *= 0.94;
                } else {
                    peak_l_smooth = meters.peak_l.max(peak_l_smooth * 0.82);
                    peak_r_smooth = meters.peak_r.max(peak_r_smooth * 0.82);
                    rms_l_smooth = rms_l_smooth * 0.65 + meters.rms_l * 0.35;
                    rms_r_smooth = rms_r_smooth * 0.65 + meters.rms_r * 0.35;

                    if meters.peak_l >= hold_l {
                        hold_l = meters.peak_l;
                        hold_l_ticks = 24;
                    } else if hold_l_ticks > 0 {
                        hold_l_ticks -= 1;
                    } else {
                        hold_l = (hold_l - 0.025).max(peak_l_smooth);
                    }
                    if meters.peak_r >= hold_r {
                        hold_r = meters.peak_r;
                        hold_r_ticks = 24;
                    } else if hold_r_ticks > 0 {
                        hold_r_ticks -= 1;
                    } else {
                        hold_r = (hold_r - 0.025).max(peak_r_smooth);
                    }
                    if meters.clip_l {
                        clip_l_until = Some(now + Duration::from_millis(1500));
                    }
                    if meters.clip_r {
                        clip_r_until = Some(now + Duration::from_millis(1500));
                    }
                }
                let clip_l = clip_l_until.is_some_and(|exp| now < exp);
                let clip_r = clip_r_until.is_some_and(|exp| now < exp);

                let (primary_slice, secondary_slice): (&[f32], &[f32]) = match wave_mode {
                    WaveMode::Scope => {
                        let _ = out_dev.snapshot_scope(played, &mut wave_buf);
                        (&wave_buf, &[])
                    }
                    WaveMode::OscStereo => {
                        wave_buf_r.resize(plot_cols, 0.0);
                        let _ = out_dev.snapshot_stereo_scope(played, &mut wave_buf, &mut wave_buf_r);
                        (&wave_buf, &wave_buf_r)
                    }
                    WaveMode::Envelope => {
                        let _ = out_dev.snapshot_envelope(played, &mut wave_buf);
                        (&wave_buf, &[])
                    }
                    WaveMode::Stereo => {
                        wave_buf_r.resize(plot_cols, 0.0);
                        let _ =
                            out_dev.snapshot_stereo_envelope(played, &mut wave_buf, &mut wave_buf_r);
                        (&wave_buf, &wave_buf_r)
                    }
                    WaveMode::Spectrum => {
                        let n_bars = ui::spectrum_bar_count(cols);
                        spec_raw.resize(n_bars, 0.0);
                        spec_smooth.resize(n_bars, 0.0);
                        spec_peaks.resize(n_bars, 0.0);
                        spec_hold_ticks.resize(n_bars, 0);
                        if paused {
                            for b in 0..n_bars {
                                spec_smooth[b] *= 0.85;
                                spec_peaks[b] *= 0.92;
                            }
                        } else {
                            let _ = out_dev.snapshot_spectrum(played, &mut spec_raw);
                            for b in 0..n_bars {
                                let raw_v = spec_raw[b];
                                // Fast attack, smooth gravity decay.
                                if raw_v >= spec_smooth[b] {
                                    spec_smooth[b] = spec_smooth[b] * 0.25 + raw_v * 0.75;
                                } else {
                                    spec_smooth[b] = (spec_smooth[b] - 0.045).max(raw_v);
                                }
                                if spec_smooth[b] >= spec_peaks[b] {
                                    spec_peaks[b] = spec_smooth[b];
                                    spec_hold_ticks[b] = 14;
                                } else if spec_hold_ticks[b] > 0 {
                                    spec_hold_ticks[b] -= 1;
                                } else {
                                    spec_peaks[b] = (spec_peaks[b] - 0.025).max(spec_smooth[b]);
                                }
                            }
                        }
                        (&spec_smooth, &spec_peaks)
                    }
                    WaveMode::Meters | WaveMode::Off => (&[], &[]),
                };

                let st = UiState {
                    meta: &meta,
                    track_idx,
                    track_total: playlist.len(),
                    cur_sample,
                    paused,
                    volume_pct,
                    muted,
                    looping,
                    skipped_frames: stream.skipped_frames(),
                    wave_mode,
                    wave_samples: primary_slice,
                    wave_samples_r: secondary_slice,
                    peak_l: peak_l_smooth,
                    peak_r: peak_r_smooth,
                    rms_l: rms_l_smooth,
                    rms_r: rms_r_smooth,
                    hold_l,
                    hold_r,
                    clip_l,
                    clip_r,
                    toast: toast.as_ref().map(|(s, _)| s.as_str()),
                    cols,
                    rows,
                    use_color,
                    ascii_only,
                };
                ui::render(&mut frame_buf, &st);
                console.write_frame(&frame_buf, resized);
            }

            thread::sleep(Duration::from_millis(12));
        };

        match exit_reason {
            TrackExit::Quit => break,
            TrackExit::Next => {
                track_idx += 1;
                if track_idx >= playlist.len() && looping && !stdin_is_audio {
                    track_idx = 0;
                }
            }
            TrackExit::Prev => {
                if track_idx > 0 {
                    track_idx -= 1;
                } else if looping && !playlist.is_empty() && !stdin_is_audio {
                    track_idx = playlist.len() - 1;
                }
            }
        }
    }

    drop(audio);
    drop(console);

    if !played_any {
        if let Some(err) = last_err {
            return Err(err);
        }
        return Err("no playable MPEG audio files found".to_string());
    }
    Ok(())
}

fn main() -> ExitCode {
    let cli = match parse_args() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("error: {e}");
            eprintln!("Run with --help for usage.");
            if console::owns_console_window() {
                console::wait_any_key();
            }
            return ExitCode::FAILURE;
        }
    };

    if cli.show_help || (!cli.remote && cli.inputs.is_empty()) {
        print_usage();
        if console::owns_console_window() {
            console::wait_any_key();
        }
        return if cli.show_help {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        };
    }

    let ascii_text = cli.ascii_only || env_force_ascii();

    if cli.remote {
        let initial = if cli.inputs.is_empty() {
            None
        } else {
            collect_inputs(&cli.inputs).into_iter().next()
        };
        return match remote::run_remote(
            initial.as_deref(),
            cli.volume,
            cli.start_secs,
            cli.quiet,
            ascii_text,
        ) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("error: {e}");
                ExitCode::FAILURE
            }
        };
    }

    let any_dir = cli.inputs.iter().any(|p| p.is_dir());
    let playlist = collect_inputs(&cli.inputs);
    if playlist.is_empty() {
        eprintln!("error: no matching MPEG audio files (.mp3/.mp2/.mp1) found in input paths.");
        if console::owns_console_window() {
            console::wait_any_key();
        }
        return ExitCode::FAILURE;
    }

    if cli.info_only {
        return run_info(&playlist, any_dir || playlist.len() > 1, cli.json_out, ascii_text);
    }

    if cli.stdout_pcm {
        return match run_stdout_pcm(
            &playlist,
            cli.volume,
            cli.start_secs,
            cli.decode,
            cli.quiet,
        ) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("error: {e}");
                ExitCode::FAILURE
            }
        };
    }

    if let Some(wav_path) = cli.wav_out.as_deref() {
        return match run_wav_export(
            &playlist[0],
            wav_path,
            cli.volume,
            cli.start_secs,
            cli.decode,
            cli.quiet,
        ) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("error: {e}");
                ExitCode::FAILURE
            }
        };
    }

    let play_res = if cli.quiet {
        play_playlist_quiet(
            &playlist,
            cli.looping,
            cli.volume,
            cli.start_secs,
            cli.decode,
        )
    } else {
        play_playlist(
            &playlist,
            cli.looping,
            cli.ascii_only,
            cli.volume,
            cli.start_secs,
            cli.wave_mode,
            cli.decode,
        )
    };
    match play_res {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            if !cli.quiet && console::owns_console_window() {
                console::wait_any_key();
            }
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::meta::Id3Tags;

    #[test]
    fn parse_time_formats() {
        assert_eq!(parse_time_secs("0"), Ok(0.0));
        assert_eq!(parse_time_secs("42"), Ok(42.0));
        assert_eq!(parse_time_secs("12.5"), Ok(12.5));
        assert_eq!(parse_time_secs("1:30"), Ok(90.0));
        assert_eq!(parse_time_secs("02:04.5"), Ok(124.5));
        assert_eq!(parse_time_secs("1:02:03.25"), Ok(3723.25));
        assert!(parse_time_secs("-5").is_err());
        assert!(parse_time_secs("").is_err());
        assert!(parse_time_secs("1:2:3:4").is_err());
        assert!(parse_time_secs("abc").is_err());
    }

    #[test]
    fn json_escaping_and_schema() {
        assert_eq!(json_escape("a\"b\\c\nd\t", false), "a\\\"b\\\\c\\nd\\t");
        assert_eq!(json_escape("Café — “Hi”", true), "Cafe - \\\"Hi\\\"");
        let meta = TrackMeta {
            filename: "song.mp3".to_string(),
            file_size: 1234,
            tags: Id3Tags {
                title: Some("A \"Quote\"".to_string()),
                artist: Some("Café".to_string()),
                album: Some("Album".to_string()),
                year: Some("2026".to_string()),
                track: None,
                tag_version: Some("ID3v2.3".to_string()),
            },
            version: "MPEG-1",
            layer: "Layer III",
            mode: "Joint Stereo",
            sample_rate: 44_100,
            channels: 2,
            bitrate_kbps: 128,
            is_vbr: false,
            encoder: Some("LAME3.100".to_string()),
            duration_samples: Some(44_100 * 10),
            duration_exact: true,
        };
        let j = format_meta_json(Path::new(r"C:\Music\song.mp3"), &meta, Some(1234), false);
        assert!(j.contains("\"title\":\"A \\\"Quote\\\"\""));
        assert!(j.contains("\"artist\":\"Café\""));
        assert!(j.contains("\"track\":null"));
        assert!(j.contains("\"tag_version\":\"ID3v2.3\""));
        assert!(j.contains("\"duration_seconds\":10.000"));
        let j_asc = format_meta_json(Path::new(r"C:\Music\song.mp3"), &meta, Some(1234), true);
        assert!(j_asc.is_ascii());
        assert!(j_asc.contains("\"artist\":\"Cafe\""));
    }

    #[test]
    fn volume_scaling_curve() {
        let mut a = [10_000i16, -10_000];
        apply_volume_pcm(&mut a, 100);
        assert_eq!(a, [10_000, -10_000]);
        apply_volume_pcm(&mut a, 50);
        assert_eq!(a, [2_500, -2_500]);
        apply_volume_pcm(&mut a, 0);
        assert_eq!(a, [0, 0]);
    }
}
