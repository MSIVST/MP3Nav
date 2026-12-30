use std::fmt::Write as _;
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

use mp3nav_core::stream::Stream;

use crate::audio::AudioOut;
use crate::console;
use crate::meta::{TrackMeta, probe_track};
use crate::source::InputSource;
use crate::{STREAM_WIN_LEN, fill_chunk, format_meta_json, json_escape, parse_time_secs};

enum RemoteMsg {
    Line(String),
    Eof,
}

#[derive(Clone, Debug, PartialEq)]
pub enum RemoteCmd {
    Load { path: PathBuf, paused: bool },
    Pause(Option<bool>),
    Stop,
    Jump(JumpTarget),
    Volume(u8),
    Mute(Option<bool>),
    Info,
    Status,
    Silence(Option<bool>),
    Quit,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum JumpTarget {
    AbsoluteSecs(f64),
    DeltaSecs(f64),
    Percent(f64),
}

fn unquote_path(s: &str) -> &str {
    let t = s.trim();
    if t.len() >= 2
        && ((t.starts_with('"') && t.ends_with('"')) || (t.starts_with('\'') && t.ends_with('\'')))
    {
        &t[1..t.len() - 1]
    } else {
        t
    }
}

fn parse_opt_bool(arg: &str) -> Result<Option<bool>, String> {
    let t = arg.trim();
    if t.is_empty() {
        return Ok(None);
    }
    match t.to_ascii_lowercase().as_str() {
        "1" | "true" | "on" | "yes" => Ok(Some(true)),
        "0" | "false" | "off" | "no" => Ok(Some(false)),
        _ => Err(format!("expected 0/1 or empty, got '{t}'")),
    }
}

pub fn parse_remote_cmd(line: &str) -> Result<Option<RemoteCmd>, String> {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.starts_with('#') {
        return Ok(None);
    }
    let (verb_raw, rest) = match trimmed.find(char::is_whitespace) {
        Some(idx) => (&trimmed[..idx], trimmed[idx..].trim()),
        None => (trimmed, ""),
    };
    let verb = verb_raw.to_ascii_uppercase();
    let cmd = match verb.as_str() {
        "LOAD" | "L" => {
            let p = unquote_path(rest);
            if p.is_empty() {
                return Err("LOAD requires a file path".to_string());
            }
            RemoteCmd::Load {
                path: PathBuf::from(p),
                paused: false,
            }
        }
        "LOADPAUSED" | "LP" => {
            let p = unquote_path(rest);
            if p.is_empty() {
                return Err("LOADPAUSED requires a file path".to_string());
            }
            RemoteCmd::Load {
                path: PathBuf::from(p),
                paused: true,
            }
        }
        "PAUSE" | "P" => RemoteCmd::Pause(parse_opt_bool(rest)?),
        "STOP" | "S" => RemoteCmd::Stop,
        "JUMP" | "J" | "SEEK" => {
            if rest.is_empty() {
                return Err("JUMP requires seconds, MM:SS, +/-delta, or pct%".to_string());
            }
            if let Some(pct_s) = rest.strip_suffix('%') {
                let pct: f64 = pct_s
                    .trim()
                    .parse()
                    .map_err(|_| format!("invalid percentage: '{rest}'"))?;
                if !pct.is_finite() || !(0.0..=100.0).contains(&pct) {
                    return Err(format!("percentage out of range 0..100: '{rest}'"));
                }
                RemoteCmd::Jump(JumpTarget::Percent(pct))
            } else if let Some(pos) = rest.strip_prefix('+') {
                let secs = parse_time_secs(pos)?;
                RemoteCmd::Jump(JumpTarget::DeltaSecs(secs))
            } else if let Some(neg) = rest.strip_prefix('-') {
                let secs = parse_time_secs(neg)?;
                RemoteCmd::Jump(JumpTarget::DeltaSecs(-secs))
            } else {
                let secs = parse_time_secs(rest)?;
                RemoteCmd::Jump(JumpTarget::AbsoluteSecs(secs))
            }
        }
        "VOLUME" | "VOL" | "V" => {
            let v: u8 = rest
                .parse()
                .map_err(|_| format!("VOLUME expects integer 0..100, got '{rest}'"))?;
            if v > 100 {
                return Err(format!("VOLUME out of range 0..100: {v}"));
            }
            RemoteCmd::Volume(v)
        }
        "MUTE" => RemoteCmd::Mute(parse_opt_bool(rest)?),
        "INFO" => RemoteCmd::Info,
        "STATUS" | "STAT" => RemoteCmd::Status,
        "SILENCE" => RemoteCmd::Silence(parse_opt_bool(rest)?),
        "QUIT" | "Q" | "EXIT" => RemoteCmd::Quit,
        _ => return Err(format!("unknown command: {verb_raw}")),
    };
    Ok(Some(cmd))
}

struct LoadedTrack {
    path: PathBuf,
    src: InputSource,
    meta: TrackMeta,
    rate: u32,
    channels: u8,
    paused: bool,
    start_sample: u64,
    eof: bool,
}

fn emit_line(out: &mut io::StdoutLock<'_>, line: &str) {
    let _ = out.write_all(line.as_bytes());
    let _ = out.write_all(b"\n");
    let _ = out.flush();
}

fn emit_error(out: &mut io::StdoutLock<'_>, msg: &str) {
    let mut line = String::with_capacity(msg.len() + 4);
    line.push_str("@E ");
    for ch in msg.chars() {
        if ch == '\r' || ch == '\n' {
            line.push(' ');
        } else {
            line.push(ch);
        }
    }
    emit_line(out, &line);
}

fn ensure_audio(
    audio: &mut Option<AudioOut>,
    rate: u32,
    channels: u8,
    paused: bool,
) -> Result<(), String> {
    let need_reopen = audio
        .as_ref()
        .is_none_or(|a| a.sample_rate() != rate || a.channels() != u16::from(channels));
    if need_reopen {
        drop(audio.take());
        let mut dev = AudioOut::open(rate, channels)?;
        if paused {
            dev.set_paused(true);
        }
        *audio = Some(dev);
    } else if let Some(dev) = audio.as_mut() {
        dev.flush();
        dev.set_paused(paused);
    }
    Ok(())
}

fn current_sample(track: &LoadedTrack, audio: &mut Option<AudioOut>) -> u64 {
    let played = audio
        .as_mut()
        .map_or(0, |a| a.played_since_reset());
    let mut cur = track.start_sample.saturating_add(played);
    if let Some(dur) = track.meta.duration_samples {
        cur = cur.min(dur);
    }
    cur
}

fn emit_progress(
    out: &mut io::StdoutLock<'_>,
    track: &LoadedTrack,
    audio: &mut Option<AudioOut>,
    volume_pct: u8,
    muted: bool,
) {
    let cur = current_sample(track, audio);
    let rate_f = f64::from(track.rate.max(1));
    let cur_sec = cur as f64 / rate_f;
    let (dur_samples, rem_sec) = match track.meta.duration_samples {
        Some(d) => (d, d.saturating_sub(cur) as f64 / rate_f),
        None => (0, 0.0),
    };
    let mut line = String::with_capacity(96);
    let _ = write!(
        line,
        "@F {cur_sec:.3} {rem_sec:.3} {cur} {dur_samples} {volume_pct} {}",
        u8::from(muted)
    );
    emit_line(out, &line);
}

fn emit_status(
    out: &mut io::StdoutLock<'_>,
    track: Option<&LoadedTrack>,
    audio: &mut Option<AudioOut>,
    volume_pct: u8,
    muted: bool,
    ascii_only: bool,
) {
    let mut s = String::from("@S {");
    match track {
        Some(t) => {
            let state = if t.paused { "paused" } else { "playing" };
            let cur = current_sample(t, audio);
            let rate_f = f64::from(t.rate.max(1));
            let cur_sec = cur as f64 / rate_f;
            let _ = write!(
                s,
                "\"state\":\"{state}\",\"file\":\"{}\",\"position_samples\":{cur},\"position_seconds\":{cur_sec:.3}",
                json_escape(&t.meta.filename, ascii_only)
            );
            match t.meta.duration_samples {
                Some(d) => {
                    let dur_sec = d as f64 / rate_f;
                    let _ = write!(s, ",\"duration_samples\":{d},\"duration_seconds\":{dur_sec:.3}");
                }
                None => {
                    s.push_str(",\"duration_samples\":null,\"duration_seconds\":null");
                }
            }
        }
        None => {
            s.push_str("\"state\":\"stopped\",\"file\":null,\"position_samples\":0,\"position_seconds\":0.000,\"duration_samples\":null,\"duration_seconds\":null");
        }
    }
    let _ = write!(
        s,
        ",\"volume\":{volume_pct},\"muted\":{}}}",
        if muted { "true" } else { "false" }
    );
    emit_line(out, &s);
}

#[allow(clippy::too_many_arguments)]
fn load_track(
    path: &Path,
    paused: bool,
    start_secs: Option<f64>,
    stream: &mut Stream,
    win: &mut [u8],
    audio: &mut Option<AudioOut>,
    out: &mut io::StdoutLock<'_>,
    ascii_only: bool,
) -> Result<LoadedTrack, String> {
    if path == Path::new("-") {
        return Err("stdin (-) cannot be loaded in --remote mode".to_string());
    }
    if let Some(dev) = audio.as_mut() {
        dev.flush();
    }
    let mut src = InputSource::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    stream
        .open(win, &mut src)
        .map_err(|e| format!("{}: not a supported MPEG audio stream ({e:?})", path.display()))?;

    let rate = stream.rate();
    let ch = stream.channels().clamp(1, 2);
    let meta = probe_track(path, rate, ch, stream.duration(), stream.duration_exact());

    let mut start_sample = 0u64;
    if let Some(secs) = start_secs
        && secs > 0.0
    {
        let mut target = (secs * f64::from(rate)).round() as u64;
        if let Some(dur) = meta.duration_samples {
            target = target.min(dur);
        }
        stream
            .seek(win, &mut src, target)
            .map_err(|e| format!("seek failed ({e:?})"))?;
        start_sample = stream.tell();
    }

    if !paused {
        ensure_audio(audio, rate, ch, false)?;
    } else if let Some(dev) = audio.as_mut() {
        dev.set_paused(true);
    }

    let info_json = format_meta_json(path, &meta, src.file_len(), ascii_only);
    emit_line(out, &format!("@I {info_json}"));
    emit_line(out, if paused { "@P 1" } else { "@P 2" });

    Ok(LoadedTrack {
        path: path.to_path_buf(),
        src,
        meta,
        rate,
        channels: ch,
        paused,
        start_sample,
        eof: false,
    })
}

pub fn run_remote(
    initial_file: Option<&Path>,
    initial_volume: u8,
    initial_start: Option<f64>,
    initial_silence: bool,
    ascii_only: bool,
) -> Result<(), String> {
    console::install_ctrl_handler();

    let (tx, rx) = mpsc::channel::<RemoteMsg>();
    thread::spawn(move || {
        let stdin = io::stdin();
        for line in stdin.lock().lines() {
            match line {
                Ok(l) => {
                    if tx.send(RemoteMsg::Line(l)).is_err() {
                        return;
                    }
                }
                Err(_) => break,
            }
        }
        let _ = tx.send(RemoteMsg::Eof);
    });

    let mut out = io::stdout().lock();
    emit_line(&mut out, "@R MP3Nav");

    let mut win = vec![0u8; STREAM_WIN_LEN];
    let mut stream = Box::new(Stream::default());
    let mut audio: Option<AudioOut> = None;
    let mut track: Option<LoadedTrack> = None;
    let mut pcm_buf = vec![0i16; 2 * 1152];

    let mut volume_pct = initial_volume.min(100);
    let mut muted = false;
    let mut silence = initial_silence;
    let mut last_progress = Instant::now();

    if let Some(path) = initial_file {
        match load_track(
            path,
            false,
            initial_start,
            &mut stream,
            &mut win,
            &mut audio,
            &mut out,
            ascii_only,
        ) {
            Ok(t) => track = Some(t),
            Err(e) => emit_error(&mut out, &e),
        }
    }

    loop {
        if console::quit_requested() {
            break;
        }

        // Drain all queued stdin commands without blocking playback.
        let mut should_quit = false;
        loop {
            let msg = if track.as_ref().is_none_or(|t| t.paused) {
                // Idle or paused: block briefly so CPU stays near 0% while staying Ctrl+C responsive.
                match rx.recv_timeout(Duration::from_millis(25)) {
                    Ok(m) => Ok(m),
                    Err(mpsc::RecvTimeoutError::Timeout) => Err(TryRecvError::Empty),
                    Err(mpsc::RecvTimeoutError::Disconnected) => Err(TryRecvError::Disconnected),
                }
            } else {
                rx.try_recv()
            };

            match msg {
                Ok(RemoteMsg::Eof) | Err(TryRecvError::Disconnected) => {
                    should_quit = true;
                    break;
                }
                Err(TryRecvError::Empty) => break,
                Ok(RemoteMsg::Line(line)) => match parse_remote_cmd(&line) {
                    Ok(None) => {}
                    Err(e) => emit_error(&mut out, &e),
                    Ok(Some(cmd)) => match cmd {
                        RemoteCmd::Quit => {
                            should_quit = true;
                            break;
                        }
                        RemoteCmd::Load { path, paused } => {
                            match load_track(
                                &path,
                                paused,
                                None,
                                &mut stream,
                                &mut win,
                                &mut audio,
                                &mut out,
                                ascii_only,
                            ) {
                                Ok(t) => {
                                    track = Some(t);
                                    last_progress = Instant::now();
                                }
                                Err(e) => emit_error(&mut out, &e),
                            }
                        }
                        RemoteCmd::Pause(want) => {
                            if let Some(t) = track.as_mut() {
                                let next_paused = want.unwrap_or(!t.paused);
                                if !next_paused
                                    && let Err(e) = ensure_audio(&mut audio, t.rate, t.channels, false)
                                {
                                    emit_error(&mut out, &e);
                                    continue;
                                }
                                t.paused = next_paused;
                                if let Some(dev) = audio.as_mut() {
                                    dev.set_paused(next_paused);
                                }
                                emit_line(&mut out, if next_paused { "@P 1" } else { "@P 2" });
                            } else {
                                emit_error(&mut out, "no track loaded");
                            }
                        }
                        RemoteCmd::Stop => {
                            if let Some(dev) = audio.as_mut() {
                                dev.flush();
                            }
                            track = None;
                            emit_line(&mut out, "@P 0");
                        }
                        RemoteCmd::Jump(jt) => {
                            if let Some(t) = track.as_mut() {
                                let cur = current_sample(t, &mut audio);
                                let target_opt = match jt {
                                    JumpTarget::AbsoluteSecs(s) => {
                                        Some((s * f64::from(t.rate)).round() as u64)
                                    }
                                    JumpTarget::DeltaSecs(ds) => {
                                        let delta = (ds * f64::from(t.rate)).round() as i64;
                                        if delta >= 0 {
                                            Some(cur.saturating_add(delta as u64))
                                        } else {
                                            Some(cur.saturating_sub(delta.unsigned_abs()))
                                        }
                                    }
                                    JumpTarget::Percent(pct) => t
                                        .meta
                                        .duration_samples
                                        .map(|d| ((d as f64) * pct / 100.0).round() as u64),
                                };
                                match target_opt {
                                    None => emit_error(&mut out, "duration unknown for percentage jump"),
                                    Some(mut target) => {
                                        if let Some(dur) = t.meta.duration_samples {
                                            target = target.min(dur);
                                        }
                                        if let Some(dev) = audio.as_mut() {
                                            dev.flush();
                                        }
                                        match stream.seek(&mut win, &mut t.src, target) {
                                            Ok(()) => {
                                                t.start_sample = stream.tell();
                                                t.eof = false;
                                                emit_progress(&mut out, t, &mut audio, volume_pct, muted);
                                            }
                                            Err(e) => emit_error(&mut out, &format!("seek failed ({e:?})")),
                                        }
                                    }
                                }
                            } else {
                                emit_error(&mut out, "no track loaded");
                            }
                        }
                        RemoteCmd::Volume(v) => {
                            volume_pct = v;
                            emit_line(&mut out, &format!("@V {volume_pct} {}", u8::from(muted)));
                        }
                        RemoteCmd::Mute(want) => {
                            muted = want.unwrap_or(!muted);
                            emit_line(&mut out, &format!("@V {volume_pct} {}", u8::from(muted)));
                        }
                        RemoteCmd::Info => {
                            if let Some(t) = track.as_ref() {
                                let j = format_meta_json(&t.path, &t.meta, t.src.file_len(), ascii_only);
                                emit_line(&mut out, &format!("@I {j}"));
                            } else {
                                emit_error(&mut out, "no track loaded");
                            }
                        }
                        RemoteCmd::Status => {
                            emit_status(&mut out, track.as_ref(), &mut audio, volume_pct, muted, ascii_only);
                        }
                        RemoteCmd::Silence(want) => {
                            silence = want.unwrap_or(!silence);
                        }
                    },
                },
            }
        }

        if should_quit {
            break;
        }

        // Feed audio buffers while playing.
        let mut finished = false;
        if let Some(t) = track.as_mut()
            && !t.paused
            && let Some(dev) = audio.as_mut()
        {
            let chunk_samples = dev.chunk_samples();
            let ch_usize = usize::from(t.channels);
            while !t.eof {
                let Some(slot) = dev.next_free_slot() else {
                    break;
                };
                let (got, hit_eof) =
                    fill_chunk(&mut stream, &mut win, &mut t.src, &mut pcm_buf, chunk_samples, ch_usize);
                if got > 0
                    && let Err(e) = dev.submit(slot, &pcm_buf, got, volume_pct, muted)
                {
                    emit_error(&mut out, &e);
                    finished = true;
                    break;
                }
                if hit_eof {
                    t.eof = true;
                }
            }
            if t.eof && !dev.has_in_flight() {
                finished = true;
            }
        }

        if finished {
            if let Some(t) = track.as_ref()
                && !silence
            {
                emit_progress(&mut out, t, &mut audio, volume_pct, muted);
            }
            track = None;
            emit_line(&mut out, "@P 0");
        } else if let Some(t) = track.as_ref()
            && !t.paused
        {
            if !silence && last_progress.elapsed() >= Duration::from_millis(250) {
                last_progress = Instant::now();
                emit_progress(&mut out, t, &mut audio, volume_pct, muted);
            }
            thread::sleep(Duration::from_millis(12));
        }
    }

    drop(audio);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_remote_commands() {
        assert_eq!(parse_remote_cmd("  # comment"), Ok(None));
        assert_eq!(
            parse_remote_cmd("LOAD \"C:\\Music\\My Song.mp3\""),
            Ok(Some(RemoteCmd::Load {
                path: PathBuf::from(r"C:\Music\My Song.mp3"),
                paused: false,
            }))
        );
        assert_eq!(
            parse_remote_cmd("lp track.mp3"),
            Ok(Some(RemoteCmd::Load {
                path: PathBuf::from("track.mp3"),
                paused: true,
            }))
        );
        assert_eq!(parse_remote_cmd("PAUSE"), Ok(Some(RemoteCmd::Pause(None))));
        assert_eq!(parse_remote_cmd("pause 1"), Ok(Some(RemoteCmd::Pause(Some(true)))));
        assert_eq!(parse_remote_cmd("volume 75"), Ok(Some(RemoteCmd::Volume(75))));
        assert!(parse_remote_cmd("volume 120").is_err());
        assert_eq!(
            parse_remote_cmd("jump +15"),
            Ok(Some(RemoteCmd::Jump(JumpTarget::DeltaSecs(15.0))))
        );
        assert_eq!(
            parse_remote_cmd("jump -5.5"),
            Ok(Some(RemoteCmd::Jump(JumpTarget::DeltaSecs(-5.5))))
        );
        assert_eq!(
            parse_remote_cmd("jump 1:30"),
            Ok(Some(RemoteCmd::Jump(JumpTarget::AbsoluteSecs(90.0))))
        );
        assert_eq!(
            parse_remote_cmd("jump 50%"),
            Ok(Some(RemoteCmd::Jump(JumpTarget::Percent(50.0))))
        );
        assert_eq!(parse_remote_cmd("status"), Ok(Some(RemoteCmd::Status)));
        assert_eq!(parse_remote_cmd("q"), Ok(Some(RemoteCmd::Quit)));
    }
}
