use std::borrow::Cow;
use std::fmt::Write as _;

use crate::meta::{TrackMeta, format_bytes};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WaveMode {
    Scope,
    OscStereo,
    Envelope,
    Stereo,
    Spectrum,
    Meters,
    Off,
}

impl WaveMode {
    pub fn next(self) -> Self {
        match self {
            WaveMode::Scope => WaveMode::OscStereo,
            WaveMode::OscStereo => WaveMode::Envelope,
            WaveMode::Envelope => WaveMode::Stereo,
            WaveMode::Stereo => WaveMode::Spectrum,
            WaveMode::Spectrum => WaveMode::Meters,
            WaveMode::Meters => WaveMode::Off,
            WaveMode::Off => WaveMode::Scope,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            WaveMode::Scope => "Scope",
            WaveMode::OscStereo => "Stereo Scope",
            WaveMode::Envelope => "Envelope",
            WaveMode::Stereo => "Stereo L/R",
            WaveMode::Spectrum => "Spectrum",
            WaveMode::Meters => "Meters dBFS",
            WaveMode::Off => "Off",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "scope" | "osc" => Ok(WaveMode::Scope),
            "oscstereo" | "stereo-scope" | "stereoscope" | "dual" => Ok(WaveMode::OscStereo),
            "envelope" | "env" => Ok(WaveMode::Envelope),
            "stereo" | "lr" | "mirror" => Ok(WaveMode::Stereo),
            "spectrum" | "spec" | "fft" | "bars" => Ok(WaveMode::Spectrum),
            "meters" | "meter" | "vu" | "dbfs" => Ok(WaveMode::Meters),
            "off" | "none" | "minimal" => Ok(WaveMode::Off),
            other => Err(format!(
                "unknown --wave mode '{other}' (expected: scope, oscstereo, envelope, stereo, spectrum, meters, off)"
            )),
        }
    }
}

pub struct UiState<'a> {
    pub meta: &'a TrackMeta,
    pub track_idx: usize,
    pub track_total: usize,
    pub cur_sample: u64,
    pub paused: bool,
    pub volume_pct: u8,
    pub muted: bool,
    pub looping: bool,
    pub skipped_frames: u32,
    pub wave_mode: WaveMode,
    /// Primary trace: mono (`Scope`/`Envelope`), Left (`OscStereo`/`Stereo`), or smoothed bars (`Spectrum`).
    pub wave_samples: &'a [f32],
    /// Secondary trace: Right (`OscStereo`/`Stereo`) or falling peak-hold caps (`Spectrum`).
    pub wave_samples_r: &'a [f32],
    pub peak_l: f32,
    pub peak_r: f32,
    pub rms_l: f32,
    pub rms_r: f32,
    pub hold_l: f32,
    pub hold_r: f32,
    pub clip_l: bool,
    pub clip_r: bool,
    pub toast: Option<&'a str>,
    pub cols: usize,
    pub rows: usize,
    pub use_color: bool,
    pub ascii_only: bool,
}

#[derive(Clone, Copy)]
struct Glyphs {
    tl: char,
    tr: char,
    bl: char,
    br: char,
    ml: char,
    mr: char,
    h: char,
    v: char,
    full: char,
    top: char,
    bot: char,
    empty: char,
    seek_fill: char,
    seek_knob: char,
    seek_rest: char,
}

/// CP437-universal box & block drawing glyphs (present in Consolas, Lucida Console, Cascadia Mono,
/// Courier New, and OEM Raster Fonts — zero `[?]` missing-glyph boxes on classic ConHost).
const GLYPHS_BOX: Glyphs = Glyphs {
    tl: '┌',
    tr: '┐',
    bl: '└',
    br: '┘',
    ml: '├',
    mr: '┤',
    h: '─',
    v: '│',
    full: '█',
    top: '▀',
    bot: '▄',
    empty: '░',
    seek_fill: '═',
    seek_knob: '■',
    seek_rest: '─',
};

/// Strict 7-bit ASCII glyphs for `--ascii`, legacy non-VT consoles, and redirected PowerShell pipes.
const GLYPHS_ASCII: Glyphs = Glyphs {
    tl: '+',
    tr: '+',
    bl: '+',
    br: '+',
    ml: '+',
    mr: '+',
    h: '-',
    v: '|',
    full: '#',
    top: '^',
    bot: 'v',
    empty: '.',
    seek_fill: '=',
    seek_knob: 'O',
    seek_rest: '-',
};

/// Convert arbitrary Unicode text into clean 7-bit ASCII for `--ascii` mode, transliterating
/// common typographic punctuation and Latin accents instead of emitting mojibake.
pub fn to_ascii_clean(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        if ch.is_ascii() {
            if !ch.is_control() {
                out.push(ch);
            }
            continue;
        }
        match ch {
            '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}' | '\u{2032}' => out.push('\''),
            '\u{201C}' | '\u{201D}' | '\u{201E}' | '\u{201F}' | '\u{2033}' => out.push('"'),
            '\u{2010}'..='\u{2015}' | '\u{2212}' => out.push('-'),
            '\u{2026}' => out.push_str("..."),
            '\u{00B7}' | '\u{2022}' => out.push('-'),
            '\u{00D7}' => out.push('x'),
            '\u{00F7}' => out.push('/'),
            '\u{00B1}' => out.push_str("+/-"),
            '\u{00A9}' => out.push_str("(c)"),
            '\u{00AE}' => out.push_str("(R)"),
            '\u{2122}' => out.push_str("(TM)"),
            '\u{20AC}' => out.push_str("EUR"),
            '\u{00A3}' => out.push_str("GBP"),
            '\u{00A5}' => out.push_str("JPY"),
            '\u{00C0}'..='\u{00C5}' => out.push('A'),
            '\u{00C6}' => out.push_str("AE"),
            '\u{00C7}' => out.push('C'),
            '\u{00C8}'..='\u{00CB}' => out.push('E'),
            '\u{00CC}'..='\u{00CF}' => out.push('I'),
            '\u{00D0}' => out.push('D'),
            '\u{00D1}' => out.push('N'),
            '\u{00D2}'..='\u{00D6}' | '\u{00D8}' => out.push('O'),
            '\u{00D9}'..='\u{00DC}' => out.push('U'),
            '\u{00DD}' | '\u{0178}' => out.push('Y'),
            '\u{00DF}' => out.push_str("ss"),
            '\u{00E0}'..='\u{00E5}' => out.push('a'),
            '\u{00E6}' => out.push_str("ae"),
            '\u{00E7}' => out.push('c'),
            '\u{00E8}'..='\u{00EB}' => out.push('e'),
            '\u{00EC}'..='\u{00EF}' => out.push('i'),
            '\u{00F0}' => out.push('d'),
            '\u{00F1}' => out.push('n'),
            '\u{00F2}'..='\u{00F6}' | '\u{00F8}' => out.push('o'),
            '\u{00F9}'..='\u{00FC}' => out.push('u'),
            '\u{00FD}' | '\u{00FF}' => out.push('y'),
            '\u{0152}' => out.push_str("OE"),
            '\u{0153}' => out.push_str("oe"),
            '\u{0160}' => out.push('S'),
            '\u{0161}' => out.push('s'),
            '\u{017D}' => out.push('Z'),
            '\u{017E}' => out.push('z'),
            // Skip combining marks and zero-width chars silently.
            c if char_width(c) == 0 => {}
            _ => out.push('?'),
        }
    }
    out
}

fn prepare_text(s: &str, ascii_only: bool) -> Cow<'_, str> {
    if ascii_only {
        Cow::Owned(to_ascii_clean(s))
    } else {
        Cow::Borrowed(s)
    }
}

/// Approximate terminal cell width for a Unicode scalar value.
fn char_width(c: char) -> usize {
    let u = c as u32;
    if c.is_control()
        || matches!(
            u,
            0x0300..=0x036F
                | 0x1AB0..=0x1AFF
                | 0x1DC0..=0x1DFF
                | 0x200B..=0x200F
                | 0x202A..=0x202E
                | 0x2060..=0x206F
                | 0x20D0..=0x20FF
                | 0xFE00..=0xFE0F
                | 0xFE20..=0xFE2F
                | 0xFEFF
        )
    {
        0
    } else if matches!(
        u,
        0x1100..=0x115F
            | 0x2E80..=0x303E
            | 0x3041..=0x33FF
            | 0x3400..=0x4DBF
            | 0x4E00..=0xA4CF
            | 0xAC00..=0xD7A3
            | 0xF900..=0xFAFF
            | 0xFE10..=0xFE6F
            | 0xFF01..=0xFF60
            | 0xFFE0..=0xFFE6
            | 0x1F300..=0x1FAFF
    ) {
        2
    } else {
        1
    }
}

fn display_width(s: &str) -> usize {
    s.chars().map(char_width).sum()
}

/// Truncate `s` to at most `max_cols` terminal cells, adding ASCII `...` when trimmed.
fn fit_text(s: &str, max_cols: usize) -> (String, usize) {
    if max_cols == 0 {
        return (String::new(), 0);
    }
    let full_w = display_width(s);
    if full_w <= max_cols {
        return (s.to_string(), full_w);
    }
    if max_cols <= 3 {
        let dots = ".".repeat(max_cols);
        return (dots, max_cols);
    }
    let limit = max_cols - 3;
    let mut out = String::new();
    let mut w = 0usize;
    for ch in s.chars() {
        let cw = char_width(ch);
        if cw == 0 {
            if !out.is_empty() {
                out.push(ch);
            }
            continue;
        }
        if w + cw > limit {
            break;
        }
        out.push(ch);
        w += cw;
    }
    out.push_str("...");
    (out, w + 3)
}

pub fn format_time(samples: u64, sample_rate: u32) -> String {
    if sample_rate == 0 {
        return "00:00".to_string();
    }
    let total_secs = samples / u64::from(sample_rate);
    let hours = total_secs / 3600;
    let mins = (total_secs % 3600) / 60;
    let secs = total_secs % 60;
    if hours > 0 {
        format!("{hours}:{mins:02}:{secs:02}")
    } else {
        format!("{mins:02}:{secs:02}")
    }
}

/// Return how many columns the waveform plot area uses for a given terminal width.
pub fn wave_plot_cols(terminal_cols: usize) -> usize {
    let box_w = terminal_cols.clamp(56, 120);
    box_w.saturating_sub(4).max(20)
}

fn spectrum_layout(plot_w: usize) -> (usize, usize, usize, usize) {
    // (bar_w, stride, n_bars, left_pad)
    let (bar_w, stride) = if plot_w >= 48 { (2, 3) } else { (1, 2) };
    let n_bars = ((plot_w + (stride - bar_w)) / stride).max(8);
    let used = n_bars * stride - (stride - bar_w);
    let left_pad = plot_w.saturating_sub(used) / 2;
    (bar_w, stride, n_bars, left_pad)
}

/// Return how many FFT spectrum bars fit cleanly at `terminal_cols`.
pub fn spectrum_bar_count(terminal_cols: usize) -> usize {
    spectrum_layout(wave_plot_cols(terminal_cols)).2
}

fn push_c(out: &mut String, color: bool, code: &str) {
    if color {
        out.push_str(code);
    }
}

fn push_repeat(out: &mut String, ch: char, n: usize) {
    for _ in 0..n {
        out.push(ch);
    }
}

fn set_fg(out: &mut String, use_color: bool, last: &mut u8, code: u8) {
    if use_color && code != *last {
        match code {
            0 => out.push_str("\x1b[0m"),
            1 => out.push_str("\x1b[90m"),
            2 => out.push_str("\x1b[96m"),   // bright cyan
            3 => out.push_str("\x1b[92m"),   // bright green
            4 => out.push_str("\x1b[91m"),   // bright red
            5 => out.push_str("\x1b[94m"),   // bright blue
            6 => out.push_str("\x1b[93m"),   // bright yellow
            7 => out.push_str("\x1b[1;97m"), // bold white
            8 => out.push_str("\x1b[37m"),   // light gray
            _ => {}
        }
        *last = code;
    }
}

#[allow(clippy::too_many_arguments)]
fn push_border_line(
    out: &mut String,
    color: bool,
    g: &Glyphs,
    left: char,
    right: char,
    box_w: usize,
    title_left: &str,
    title_right: &str,
) {
    let inner = box_w.saturating_sub(2);
    let lw = display_width(title_left);
    let rw = display_width(title_right);

    push_c(out, color, "\x1b[90m");
    out.push(left);
    if !title_left.is_empty() && lw + 2 <= inner {
        out.push(g.h);
        out.push(' ');
        push_c(out, color, "\x1b[1;96m");
        out.push_str(title_left);
        push_c(out, color, "\x1b[0;90m");
        out.push(' ');
        let used_left = lw + 3;
        if !title_right.is_empty() && used_left + rw + 3 <= inner {
            let fill = inner - used_left - rw - 3;
            push_repeat(out, g.h, fill);
            out.push(' ');
            push_c(out, color, "\x1b[97m");
            out.push_str(title_right);
            push_c(out, color, "\x1b[90m");
            out.push(' ');
            out.push(g.h);
        } else {
            push_repeat(out, g.h, inner.saturating_sub(used_left));
        }
    } else {
        push_repeat(out, g.h, inner);
    }
    out.push(right);
    push_c(out, color, "\x1b[0m\x1b[K");
    out.push_str("\r\n");
}

#[allow(clippy::too_many_arguments)]
fn push_info_row(
    out: &mut String,
    color: bool,
    ascii_only: bool,
    g: &Glyphs,
    box_w: usize,
    label: &str,
    value: &str,
    val_color: &str,
) {
    let inner = box_w.saturating_sub(4);
    let prefix = format!("{label:<8}: ");
    let prefix_w = display_width(&prefix);
    let avail = inner.saturating_sub(prefix_w);
    let clean = prepare_text(value, ascii_only);
    let (fitted, fw) = fit_text(&clean, avail);
    let pad = inner.saturating_sub(prefix_w + fw);

    push_c(out, color, "\x1b[90m");
    out.push(g.v);
    out.push(' ');
    out.push_str(&prefix);
    push_c(out, color, val_color);
    out.push_str(&fitted);
    push_c(out, color, "\x1b[0m");
    push_repeat(out, ' ', pad);
    push_c(out, color, "\x1b[90m");
    out.push(' ');
    out.push(g.v);
    push_c(out, color, "\x1b[0m\x1b[K");
    out.push_str("\r\n");
}

fn push_plot_row_start(out: &mut String, color: bool, g: &Glyphs) {
    push_c(out, color, "\x1b[90m");
    out.push(g.v);
    out.push(' ');
}

fn push_plot_row_end(out: &mut String, color: bool, g: &Glyphs) {
    push_c(out, color, "\x1b[90m");
    out.push(' ');
    out.push(g.v);
    push_c(out, color, "\x1b[0m\x1b[K");
    out.push_str("\r\n");
}

fn render_vu_bar(out: &mut String, color: bool, g: &Glyphs, level: f32, width: usize, muted: bool) {
    let lit = ((level.clamp(0.0, 1.0) * width as f32).round() as usize).min(width);
    for i in 0..width {
        if i < lit {
            if muted {
                push_c(out, color, "\x1b[90m");
            } else if i * 100 >= width * 85 {
                push_c(out, color, "\x1b[91m");
            } else if i * 100 >= width * 65 {
                push_c(out, color, "\x1b[93m");
            } else {
                push_c(out, color, "\x1b[92m");
            }
            out.push(g.full);
        } else {
            push_c(out, color, "\x1b[90m");
            out.push(g.empty);
        }
    }
    push_c(out, color, "\x1b[0m");
}

/// Render a mono or single-channel oscilloscope trace over `rows` rows.
#[allow(clippy::too_many_arguments)]
fn render_scope_band(
    out: &mut String,
    samples: &[f32],
    use_color: bool,
    dim: bool,
    g: &Glyphs,
    plot_w: usize,
    rows: usize,
    norm_col: u8,
    high_col: u8,
) {
    let sub_rows = rows * 2;
    let center_sub = (sub_rows - 1) as f32 * 0.5;
    let center_row = rows / 2;

    let mut lo_col = vec![0usize; plot_w];
    let mut hi_col = vec![0usize; plot_w];
    let mut amp_col = vec![0.0f32; plot_w];

    let n = samples.len();
    let mut prev_y: Option<usize> = None;
    for c in 0..plot_w {
        let sample = if n > 0 { samples[(c * n) / plot_w] } else { 0.0 };
        amp_col[c] = sample.abs();
        let yf = ((1.0 - sample.clamp(-1.0, 1.0)) * center_sub).round();
        let y = (yf as isize).clamp(0, (sub_rows - 1) as isize) as usize;
        let (lo, hi) = match prev_y {
            Some(py) => (py.min(y), py.max(y)),
            None => (y, y),
        };
        lo_col[c] = lo;
        hi_col[c] = hi;
        prev_y = Some(y);
    }

    for r in 0..rows {
        let top_sub = r * 2;
        let bot_sub = r * 2 + 1;
        push_plot_row_start(out, use_color, g);
        let mut last_color: u8 = 0;
        for c in 0..plot_w {
            let lo = lo_col[c];
            let hi = hi_col[c];
            let top_on = lo <= hi && top_sub >= lo && top_sub <= hi;
            let bot_on = lo <= hi && bot_sub >= lo && bot_sub <= hi;

            let (ch, col_code) = if top_on || bot_on {
                let glyph = match (top_on, bot_on) {
                    (true, true) => g.full,
                    (true, false) => g.top,
                    (false, true) => g.bot,
                    (false, false) => ' ',
                };
                let dist = ((r as f32 - center_row as f32).abs() / (center_row.max(1) as f32))
                    .max(amp_col[c]);
                let code = if dim {
                    1u8
                } else if dist >= 0.88 {
                    4u8
                } else if dist >= 0.68 {
                    high_col
                } else {
                    norm_col
                };
                (glyph, code)
            } else if r == center_row {
                (g.h, 1u8)
            } else {
                (' ', 0u8)
            };
            set_fg(out, use_color, &mut last_color, col_code);
            out.push(ch);
        }
        push_plot_row_end(out, use_color, g);
    }
}

fn render_center_divider(out: &mut String, use_color: bool, g: &Glyphs, plot_w: usize, tag: &str) {
    push_plot_row_start(out, use_color, g);
    push_c(out, use_color, "\x1b[90m");
    if !tag.is_empty() && tag.len() + 4 <= plot_w {
        let left_w = 2;
        let right_w = plot_w - left_w - tag.len();
        push_repeat(out, g.h, left_w);
        out.push_str(tag);
        push_repeat(out, g.h, right_w);
    } else {
        push_repeat(out, g.h, plot_w);
    }
    push_plot_row_end(out, use_color, g);
}

fn render_envelope_rows(out: &mut String, st: &UiState<'_>, g: &Glyphs, plot_w: usize, wave_rows: usize) {
    let sub_rows = wave_rows * 2;
    let center_row = wave_rows / 2;
    let mid_top = (sub_rows / 2).saturating_sub(1);
    let mid_bot = sub_rows / 2;
    let half_max = (sub_rows / 2) as f32;

    let mut lo_col = vec![usize::MAX; plot_w];
    let mut hi_col = vec![0usize; plot_w];
    let mut amp_col = vec![0.0f32; plot_w];
    let n = st.wave_samples.len();

    for c in 0..plot_w {
        let amp = if n > 0 {
            st.wave_samples[(c * n) / plot_w].clamp(0.0, 1.0)
        } else {
            0.0
        };
        amp_col[c] = amp;
        if amp >= 0.015 {
            let h = ((amp * half_max).ceil() as usize).clamp(1, sub_rows / 2);
            lo_col[c] = (mid_top + 1).saturating_sub(h);
            hi_col[c] = (mid_bot + h - 1).min(sub_rows - 1);
        }
    }

    let dim = st.muted || st.paused;
    for r in 0..wave_rows {
        let top_sub = r * 2;
        let bot_sub = r * 2 + 1;
        push_plot_row_start(out, st.use_color, g);
        let mut last_color: u8 = 0;
        for c in 0..plot_w {
            let lo = lo_col[c];
            let hi = hi_col[c];
            let top_on = lo <= hi && top_sub >= lo && top_sub <= hi;
            let bot_on = lo <= hi && bot_sub >= lo && bot_sub <= hi;
            let (ch, col_code) = if top_on || bot_on {
                let glyph = match (top_on, bot_on) {
                    (true, true) => g.full,
                    (true, false) => g.top,
                    (false, true) => g.bot,
                    (false, false) => ' ',
                };
                let dist = ((r as f32 - center_row as f32).abs() / (center_row.max(1) as f32))
                    .max(amp_col[c]);
                let code = if dim {
                    1u8
                } else if dist >= 0.88 {
                    4u8
                } else if dist >= 0.68 {
                    3u8
                } else {
                    2u8
                };
                (glyph, code)
            } else if r == center_row {
                (g.h, 1u8)
            } else {
                (' ', 0u8)
            };
            set_fg(out, st.use_color, &mut last_color, col_code);
            out.push(ch);
        }
        push_plot_row_end(out, st.use_color, g);
    }
}

/// Render mirrored Stereo L/R scrolling amplitude: Left grows up from divider, Right grows down.
fn render_stereo_mirror_rows(
    out: &mut String,
    st: &UiState<'_>,
    g: &Glyphs,
    plot_w: usize,
    wave_rows: usize,
) {
    let dim = st.muted || st.paused;
    let top_rows = wave_rows / 2;
    let bot_rows = wave_rows.saturating_sub(top_rows + 1);
    let top_subs = top_rows * 2;
    let bot_subs = bot_rows * 2;
    let nl = st.wave_samples.len();
    let nr = st.wave_samples_r.len();

    let mut l_h = vec![0usize; plot_w];
    let mut l_amp = vec![0.0f32; plot_w];
    let mut r_h = vec![0usize; plot_w];
    let mut r_amp = vec![0.0f32; plot_w];

    for c in 0..plot_w {
        let al = if nl > 0 {
            st.wave_samples[(c * nl) / plot_w].clamp(0.0, 1.0)
        } else {
            0.0
        };
        let ar = if nr > 0 {
            st.wave_samples_r[(c * nr) / plot_w].clamp(0.0, 1.0)
        } else {
            al
        };
        l_amp[c] = al;
        r_amp[c] = ar;
        if al >= 0.015 && top_subs > 0 {
            l_h[c] = ((al * top_subs as f32).ceil() as usize).clamp(1, top_subs);
        }
        if ar >= 0.015 && bot_subs > 0 {
            r_h[c] = ((ar * bot_subs as f32).ceil() as usize).clamp(1, bot_subs);
        }
    }

    // Top half: Left channel grows UP from bottom of top band (sub-row top_subs - 1 -> 0).
    for r in 0..top_rows {
        let top_sub = r * 2;
        let bot_sub = r * 2 + 1;
        push_plot_row_start(out, st.use_color, g);
        let mut last_color: u8 = 0;
        for c in 0..plot_w {
            let h = l_h[c];
            let lo = top_subs.saturating_sub(h);
            let top_on = h > 0 && top_sub >= lo;
            let bot_on = h > 0 && bot_sub >= lo;
            let (ch, col_code) = if top_on || bot_on {
                let glyph = match (top_on, bot_on) {
                    (true, true) => g.full,
                    (true, false) => g.top,
                    (false, true) => g.bot,
                    (false, false) => ' ',
                };
                let code = if dim {
                    1u8
                } else if l_amp[c] >= 0.88 || r == 0 && l_amp[c] >= 0.78 {
                    4u8
                } else if l_amp[c] >= 0.62 {
                    3u8
                } else {
                    2u8
                };
                (glyph, code)
            } else {
                (' ', 0u8)
            };
            set_fg(out, st.use_color, &mut last_color, col_code);
            out.push(ch);
        }
        push_plot_row_end(out, st.use_color, g);
    }

    render_center_divider(out, st.use_color, g, plot_w, " L^ / Rv ");

    // Bottom half: Right channel grows DOWN from sub-row 0 -> bot_subs - 1.
    for r in 0..bot_rows {
        let top_sub = r * 2;
        let bot_sub = r * 2 + 1;
        push_plot_row_start(out, st.use_color, g);
        let mut last_color: u8 = 0;
        for c in 0..plot_w {
            let h = r_h[c];
            let top_on = h > 0 && top_sub < h;
            let bot_on = h > 0 && bot_sub < h;
            let (ch, col_code) = if top_on || bot_on {
                let glyph = match (top_on, bot_on) {
                    (true, true) => g.full,
                    (true, false) => g.top,
                    (false, true) => g.bot,
                    (false, false) => ' ',
                };
                let code = if dim {
                    1u8
                } else if r_amp[c] >= 0.88 || (r + 1 == bot_rows && r_amp[c] >= 0.78) {
                    4u8
                } else if r_amp[c] >= 0.62 {
                    6u8 // bright yellow
                } else {
                    5u8 // bright blue
                };
                (glyph, code)
            } else {
                (' ', 0u8)
            };
            set_fg(out, st.use_color, &mut last_color, col_code);
            out.push(ch);
        }
        push_plot_row_end(out, st.use_color, g);
    }
}

/// Render log-frequency FFT spectrum bar analyzer with falling peak-hold caps and frequency axis.
fn render_spectrum_rows(
    out: &mut String,
    st: &UiState<'_>,
    g: &Glyphs,
    plot_w: usize,
    wave_rows: usize,
) {
    let dim = st.muted || st.paused;
    let show_axis = wave_rows >= 4;
    let bar_rows = if show_axis { wave_rows - 1 } else { wave_rows };
    let total_subs = bar_rows * 2;
    let (bar_w, stride, n_bars, left_pad) = spectrum_layout(plot_w);

    // Map each column to Option<(bar_height_subs, peak_sub_opt)>
    let mut col_bar = vec![0usize; plot_w];
    let mut col_peak = vec![None::<usize>; plot_w];

    for b in 0..n_bars {
        let val = if !st.wave_samples.is_empty() {
            let idx = (b * st.wave_samples.len()) / n_bars;
            st.wave_samples[idx].clamp(0.0, 1.0)
        } else {
            0.0
        };
        let pk = if !st.wave_samples_r.is_empty() {
            let idx = (b * st.wave_samples_r.len()) / n_bars;
            st.wave_samples_r[idx].clamp(0.0, 1.0)
        } else {
            0.0
        };
        let h_subs = if val > 0.02 {
            ((val * total_subs as f32).round() as usize).clamp(1, total_subs)
        } else {
            0
        };
        let pk_sub = if pk > 0.04 {
            let p_subs = ((pk * total_subs as f32).round() as usize).clamp(1, total_subs);
            if p_subs > h_subs {
                Some(total_subs - p_subs)
            } else {
                None
            }
        } else {
            None
        };
        let x0 = left_pad + b * stride;
        for dx in 0..bar_w {
            let c = x0 + dx;
            if c < plot_w {
                col_bar[c] = h_subs;
                col_peak[c] = pk_sub;
            }
        }
    }

    for r in 0..bar_rows {
        let top_sub = r * 2;
        let bot_sub = r * 2 + 1;
        // Row height fraction from bottom (0.0 bottom .. 1.0 top) for studio RTA color gradient.
        let frac = 1.0 - (r as f32 / (bar_rows.max(1) as f32));
        let row_col = if dim {
            1u8
        } else if frac >= 0.85 {
            4u8 // red peak
        } else if frac >= 0.68 {
            6u8 // yellow high
        } else if frac >= 0.45 {
            3u8 // green mid
        } else {
            2u8 // cyan base
        };

        push_plot_row_start(out, st.use_color, g);
        let mut last_color: u8 = 0;
        for c in 0..plot_w {
            let h = col_bar[c];
            let lo = total_subs.saturating_sub(h);
            let top_bar = h > 0 && top_sub >= lo;
            let bot_bar = h > 0 && bot_sub >= lo;
            let pk = col_peak[c];
            let top_pk = pk == Some(top_sub);
            let bot_pk = pk == Some(bot_sub);

            let (ch, col_code) = if top_bar || bot_bar {
                let glyph = match (top_bar, bot_bar) {
                    (true, true) => g.full,
                    (true, false) => g.top,
                    (false, true) => g.bot,
                    (false, false) => ' ',
                };
                (glyph, row_col)
            } else if top_pk || bot_pk {
                let glyph = if st.ascii_only {
                    '-'
                } else if top_pk {
                    g.top
                } else {
                    g.bot
                };
                (glyph, if dim { 1u8 } else { 7u8 })
            } else {
                (' ', 0u8)
            };
            set_fg(out, st.use_color, &mut last_color, col_code);
            out.push(ch);
        }
        push_plot_row_end(out, st.use_color, g);
    }

    if show_axis {
        // Build exact-width ASCII log-frequency axis matching `compute_spectrum_bars`.
        let mut axis = vec![b' '; plot_w];
        let nyquist = (st.meta.sample_rate.max(8000) as f32) * 0.5;
        let f_min = 50.0f32.min(nyquist * 0.25).max(20.0);
        let f_max = (nyquist * 0.92).min(16_000.0).max(f_min * 2.0);
        let log_span = (f_max / f_min).ln();
        let used_w = (n_bars * stride - (stride - bar_w)).max(1) as f32;

        let ticks = [
            ("60", 60.0f32),
            ("125", 125.0),
            ("250", 250.0),
            ("500", 500.0),
            ("1k", 1000.0),
            ("2k", 2000.0),
            ("4k", 4000.0),
            ("8k", 8000.0),
            ("16k", 16000.0),
        ];
        let mut min_next = 0usize;
        for (lbl, freq) in ticks {
            if freq < f_min || freq > f_max * 1.05 {
                continue;
            }
            let frac = ((freq / f_min).ln() / log_span).clamp(0.0, 1.0);
            let center = left_pad + (frac * (used_w - 1.0)).round() as usize;
            let start = center.saturating_sub(lbl.len() / 2);
            if start >= min_next && start + lbl.len() <= plot_w {
                axis[start..start + lbl.len()].copy_from_slice(lbl.as_bytes());
                min_next = start + lbl.len() + 2;
            }
        }
        push_plot_row_start(out, st.use_color, g);
        push_c(out, st.use_color, "\x1b[90m");
        out.push_str(std::str::from_utf8(&axis).unwrap_or(""));
        push_plot_row_end(out, st.use_color, g);
    }
}

fn lin_to_db(x: f32) -> f32 {
    if x <= 1e-5 {
        -99.9
    } else {
        (20.0 * x.log10()).max(-99.9)
    }
}

fn db_to_meter_pos(lin: f32, width: usize) -> usize {
    if lin <= 1e-5 || width == 0 {
        return 0;
    }
    let db = 20.0 * lin.log10();
    if db <= -48.0 {
        return 0;
    }
    let frac = ((db + 48.0) / 48.0).clamp(0.0, 1.0);
    ((frac * width as f32).round() as usize).min(width)
}

#[allow(clippy::too_many_arguments, clippy::fn_params_excessive_bools)]
fn render_meter_bar_row(
    out: &mut String,
    use_color: bool,
    dim: bool,
    g: &Glyphs,
    plot_w: usize,
    ch_label: char,
    rms: f32,
    peak: f32,
    hold: f32,
    clip: bool,
    show_rms_num: bool,
) {
    // Prefix: "L [" (3 chars), Suffix: "] -12.4 dB" (10 chars) -> meter_w = plot_w - 13
    let meter_w = plot_w.saturating_sub(13).max(8);
    let rms_lit = db_to_meter_pos(rms, meter_w);
    let peak_lit = db_to_meter_pos(peak, meter_w).max(rms_lit);
    let hold_lit = db_to_meter_pos(hold, meter_w);
    let hold_idx = hold_lit.checked_sub(1);

    let suffix = if show_rms_num {
        let db = lin_to_db(rms);
        if db <= -90.0 {
            "]  RMS -inf".to_string()
        } else {
            format!("] RMS{db:6.1}")
        }
    } else if clip {
        "]    CLIP!".to_string()
    } else {
        let db = lin_to_db(hold.max(peak));
        if db <= -90.0 {
            "]  -inf dB".to_string()
        } else {
            format!("] {db:5.1} dB")
        }
    };
    // Ensure suffix is always exact 10 cells (for `RMS -inf` trim cleanly).
    let suffix_10 = if suffix.len() == 10 {
        suffix
    } else if suffix.len() > 10 {
        suffix[..10].to_string()
    } else {
        format!("{suffix:<10}")
    };

    push_plot_row_start(out, use_color, g);
    push_c(out, use_color, "\x1b[1;97m");
    out.push(ch_label);
    push_c(out, use_color, "\x1b[0;90m");
    out.push_str(" [");

    let mut last_color: u8 = 0;
    for i in 0..meter_w {
        let db_at = -48.0 + 48.0 * ((i as f32 + 0.5) / meter_w as f32);
        let zone_col = if dim {
            1u8
        } else if db_at >= -3.0 {
            4u8 // red >= -3 dB
        } else if db_at >= -12.0 {
            6u8 // yellow -12..-3 dB
        } else {
            3u8 // green < -12 dB
        };

        let (ch, col_code) = if hold_idx == Some(i) {
            (g.seek_knob, if dim { 1u8 } else if clip { 4u8 } else { 7u8 })
        } else if i < rms_lit {
            (g.full, zone_col)
        } else if i < peak_lit {
            (g.seek_fill, if dim { 1u8 } else if db_at >= -3.0 { 4u8 } else { 2u8 })
        } else {
            (g.empty, 1u8)
        };
        set_fg(out, use_color, &mut last_color, col_code);
        out.push(ch);
    }

    push_c(
        out,
        use_color,
        if clip && !show_rms_num && !dim {
            "\x1b[1;91m"
        } else if show_rms_num {
            "\x1b[90m"
        } else {
            "\x1b[97m"
        },
    );
    out.push_str(&suffix_10);
    push_plot_row_end(out, use_color, g);
}

fn render_meters_rows(
    out: &mut String,
    st: &UiState<'_>,
    g: &Glyphs,
    plot_w: usize,
    wave_rows: usize,
) {
    let dim = st.muted || st.paused;
    let meter_w = plot_w.saturating_sub(13).max(8);

    // Row 0: exact-width dBFS scale ruler aligned over the `[...]` meter columns (offset 3).
    let mut ruler = vec![b' '; plot_w];
    let ticks = [
        ("-48", -48.0f32),
        ("-36", -36.0),
        ("-24", -24.0),
        ("-18", -18.0),
        ("-12", -12.0),
        ("-6", -6.0),
        ("-3", -3.0),
        ("0dB", 0.0),
    ];
    let mut min_next = 0usize;
    for (lbl, db) in ticks {
        let frac = (db + 48.0) / 48.0;
        let col = 3 + (frac * (meter_w.saturating_sub(1)) as f32).round() as usize;
        let start = if db == 0.0 {
            (3 + meter_w).saturating_sub(lbl.len())
        } else if db <= -48.0 {
            3
        } else {
            col.saturating_sub(lbl.len() / 2)
        };
        if start >= min_next && start + lbl.len() <= plot_w {
            ruler[start..start + lbl.len()].copy_from_slice(lbl.as_bytes());
            min_next = start + lbl.len() + 1;
        }
    }
    push_plot_row_start(out, st.use_color, g);
    push_c(out, st.use_color, "\x1b[90m");
    out.push_str(std::str::from_utf8(&ruler).unwrap_or(""));
    push_plot_row_end(out, st.use_color, g);

    let (ch1, ch2) = if st.meta.channels == 1 { ('M', 'M') } else { ('L', 'R') };

    if wave_rows >= 7 {
        render_meter_bar_row(out, st.use_color, dim, g, plot_w, ch1, st.rms_l, st.peak_l, st.hold_l, st.clip_l, false);
        render_meter_bar_row(out, st.use_color, dim, g, plot_w, ch1, st.rms_l, st.peak_l, st.hold_l, st.clip_l, true);
        render_center_divider(out, st.use_color, g, plot_w, "");
        render_meter_bar_row(out, st.use_color, dim, g, plot_w, ch2, st.rms_r, st.peak_r, st.hold_r, st.clip_r, false);
        render_meter_bar_row(out, st.use_color, dim, g, plot_w, ch2, st.rms_r, st.peak_r, st.hold_r, st.clip_r, true);

        let legend = format!(
            "  {} RMS   {} Peak   {} Hold   Range: -48..0 dBFS",
            g.full, g.seek_fill, g.seek_knob
        );
        let (fit_leg, lw) = fit_text(&legend, plot_w);
        push_plot_row_start(out, st.use_color, g);
        push_c(out, st.use_color, "\x1b[90m");
        out.push_str(&fit_leg);
        push_repeat(out, ' ', plot_w.saturating_sub(lw));
        push_plot_row_end(out, st.use_color, g);
    } else if wave_rows >= 5 {
        render_meter_bar_row(out, st.use_color, dim, g, plot_w, ch1, st.rms_l, st.peak_l, st.hold_l, st.clip_l, false);
        render_center_divider(out, st.use_color, g, plot_w, "");
        render_meter_bar_row(out, st.use_color, dim, g, plot_w, ch2, st.rms_r, st.peak_r, st.hold_r, st.clip_r, false);
        let legend = format!(
            "  {} RMS   {} Peak   {} Hold   Range: -48..0 dBFS",
            g.full, g.seek_fill, g.seek_knob
        );
        let (fit_leg, lw) = fit_text(&legend, plot_w);
        push_plot_row_start(out, st.use_color, g);
        push_c(out, st.use_color, "\x1b[90m");
        out.push_str(&fit_leg);
        push_repeat(out, ' ', plot_w.saturating_sub(lw));
        push_plot_row_end(out, st.use_color, g);
    } else {
        render_meter_bar_row(out, st.use_color, dim, g, plot_w, ch1, st.rms_l, st.peak_l, st.hold_l, st.clip_l, false);
        render_meter_bar_row(out, st.use_color, dim, g, plot_w, ch2, st.rms_r, st.peak_r, st.hold_r, st.clip_r, false);
    }
}

fn render_waveform_rows(
    out: &mut String,
    st: &UiState<'_>,
    g: &Glyphs,
    box_w: usize,
    wave_rows: usize,
) {
    let plot_w = box_w.saturating_sub(4);
    let dim = st.muted || st.paused;
    match st.wave_mode {
        WaveMode::Scope => {
            render_scope_band(out, st.wave_samples, st.use_color, dim, g, plot_w, wave_rows, 2, 3);
        }
        WaveMode::OscStereo => {
            let top_rows = wave_rows / 2;
            let bot_rows = wave_rows.saturating_sub(top_rows + 1);
            render_scope_band(out, st.wave_samples, st.use_color, dim, g, plot_w, top_rows, 2, 3);
            render_center_divider(out, st.use_color, g, plot_w, " L / R ");
            let right = if st.wave_samples_r.is_empty() {
                st.wave_samples
            } else {
                st.wave_samples_r
            };
            render_scope_band(out, right, st.use_color, dim, g, plot_w, bot_rows, 5, 6);
        }
        WaveMode::Envelope => render_envelope_rows(out, st, g, plot_w, wave_rows),
        WaveMode::Stereo => render_stereo_mirror_rows(out, st, g, plot_w, wave_rows),
        WaveMode::Spectrum => render_spectrum_rows(out, st, g, plot_w, wave_rows),
        WaveMode::Meters => render_meters_rows(out, st, g, plot_w, wave_rows),
        WaveMode::Off => {}
    }
}

fn compact_layer(layer: &str) -> &str {
    match layer {
        "Layer I" => "L1",
        "Layer II" => "L2",
        "Layer III" => "L3",
        other => other,
    }
}

fn compact_mode(mode: &str) -> &str {
    match mode {
        "Joint Stereo" => "J-Stereo",
        "Dual Channel" => "Dual-Ch",
        other => other,
    }
}

fn format_stream_line(meta: &TrackMeta, max_cols: usize) -> String {
    let rate_khz = if meta.sample_rate % 1000 == 0 {
        format!("{} kHz", meta.sample_rate / 1000)
    } else {
        format!("{:.1} kHz", meta.sample_rate as f64 / 1000.0)
    };
    let br_full = if meta.bitrate_kbps > 0 {
        if meta.is_vbr {
            format!("~{} kbps VBR", meta.bitrate_kbps)
        } else {
            format!("{} kbps CBR", meta.bitrate_kbps)
        }
    } else {
        "-".to_string()
    };
    let tag_str = meta.tags.tag_version.as_deref().unwrap_or("No tags");

    let mut full = format!(
        "{} {} | {} | {} | {}",
        meta.version, meta.layer, rate_khz, meta.mode, br_full
    );
    if let Some(enc) = meta.encoder.as_deref() {
        let _ = write!(full, " | {enc}");
    }
    let _ = write!(full, " | {tag_str}");

    if display_width(&full) <= max_cols {
        return full;
    }

    // Compact fallback so 80-column PowerShell windows still show encoder & tag version untruncated.
    let br_short = if meta.bitrate_kbps > 0 {
        if meta.is_vbr {
            format!("~{}k VBR", meta.bitrate_kbps)
        } else {
            format!("{}k CBR", meta.bitrate_kbps)
        }
    } else {
        "-".to_string()
    };
    let mut compact = format!(
        "{} {} | {} | {} | {}",
        meta.version,
        compact_layer(meta.layer),
        rate_khz,
        compact_mode(meta.mode),
        br_short
    );
    if let Some(enc) = meta.encoder.as_deref() {
        let _ = write!(compact, " | {enc}");
    }
    let _ = write!(compact, " | {tag_str}");
    compact
}

/// Render the entire terminal UI into `out` in a single flicker-free buffer.
pub fn render(out: &mut String, st: &UiState<'_>) {
    out.clear();
    if st.use_color {
        out.push_str("\x1b[H");
    }

    let g = if st.ascii_only {
        &GLYPHS_ASCII
    } else {
        &GLYPHS_BOX
    };
    let box_w = st.cols.clamp(56, 120);
    let inner = box_w.saturating_sub(4);
    let wave_rows = if st.rows >= 23 {
        7
    } else if st.rows >= 20 {
        5
    } else {
        3
    };

    // 1. Top border with app title and playlist badge
    let track_badge = format!("[{}/{}]", st.track_idx + 1, st.track_total.max(1));
    push_border_line(
        out,
        st.use_color,
        g,
        g.tl,
        g.tr,
        box_w,
        "MP3Nav",
        &track_badge,
    );

    // 2. ID3 metadata + file info + format (including tag version) rows
    let title = st.meta.display_title();
    let artist_line = st.meta.tags.artist.as_deref().unwrap_or("-");
    let album_line = match (
        st.meta.tags.album.as_deref(),
        st.meta.tags.year.as_deref(),
    ) {
        (Some(alb), Some(yr)) => format!("{alb} ({yr})"),
        (Some(alb), None) => alb.to_string(),
        (None, Some(yr)) => format!("({yr})"),
        (None, None) => "-".to_string(),
    };
    let file_line = format!("{} ({})", st.meta.filename, format_bytes(st.meta.file_size));
    let fmt_avail = inner.saturating_sub(10); // "Format  : " = 10 cells
    let fmt_line = format_stream_line(st.meta, fmt_avail);

    push_info_row(out, st.use_color, st.ascii_only, g, box_w, "Title", title, "\x1b[1;97m");
    push_info_row(out, st.use_color, st.ascii_only, g, box_w, "Artist", artist_line, "\x1b[97m");
    push_info_row(out, st.use_color, st.ascii_only, g, box_w, "Album", &album_line, "\x1b[97m");
    push_info_row(out, st.use_color, st.ascii_only, g, box_w, "File", &file_line, "\x1b[37m");
    push_info_row(out, st.use_color, st.ascii_only, g, box_w, "Format", &fmt_line, "\x1b[36m");

    // 3 & 4. Visualizer section (omitted cleanly in `WaveMode::Off`)
    if st.wave_mode != WaveMode::Off {
        let wave_title = format!("Waveform ({})", st.wave_mode.label());
        let wave_right = if st.muted {
            "MUTED"
        } else if st.paused {
            "PAUSED"
        } else {
            "LIVE"
        };
        push_border_line(out, st.use_color, g, g.ml, g.mr, box_w, &wave_title, wave_right);
        render_waveform_rows(out, st, g, box_w, wave_rows);
    }

    // 5. Playback + seek bar section
    push_border_line(out, st.use_color, g, g.ml, g.mr, box_w, "Playback", "");

    // Line A: state + time + seek bar + percent (both states are pure ASCII and 9 cells wide)
    let state_plain = if st.paused { "|| PAUSED" } else { "> PLAYING" };
    let cur_str = format_time(st.cur_sample, st.meta.sample_rate);
    let (dur_str, frac) = match st.meta.duration_samples {
        Some(dur) if dur > 0 => {
            let prefix = if st.meta.duration_exact { "" } else { "~" };
            let f = (st.cur_sample.min(dur) as f64 / dur as f64).clamp(0.0, 1.0);
            (format!("{prefix}{}", format_time(dur, st.meta.sample_rate)), Some(f))
        }
        _ => ("--:--".to_string(), None),
    };
    let time_str = format!("{cur_str} / {dur_str}");
    let pct_str = match frac {
        Some(f) => format!("{:3}%", (f * 100.0).round() as u32),
        None => " --%".to_string(),
    };

    // Layout: "<state>  <time>  [<bar>] <pct>"
    let fixed_w = display_width(state_plain) + 2 + time_str.len() + 2 + 2 + 1 + pct_str.len();
    let bar_w = inner.saturating_sub(fixed_w).max(8);
    let knob = frac.map(|f| ((f * (bar_w.saturating_sub(1)) as f64).round() as usize).min(bar_w - 1));

    push_c(out, st.use_color, "\x1b[90m");
    out.push(g.v);
    out.push(' ');
    push_c(
        out,
        st.use_color,
        if st.paused { "\x1b[1;93m" } else { "\x1b[1;92m" },
    );
    out.push_str(state_plain);
    push_c(out, st.use_color, "\x1b[0m");
    out.push_str("  ");
    push_c(out, st.use_color, "\x1b[97m");
    out.push_str(&time_str);
    push_c(out, st.use_color, "\x1b[90m");
    out.push_str("  [");
    match knob {
        Some(k) => {
            push_c(out, st.use_color, "\x1b[96m");
            push_repeat(out, g.seek_fill, k);
            push_c(out, st.use_color, "\x1b[1;97m");
            out.push(g.seek_knob);
            push_c(out, st.use_color, "\x1b[90m");
            push_repeat(out, g.seek_rest, bar_w.saturating_sub(k + 1));
        }
        None => {
            push_c(out, st.use_color, "\x1b[90m");
            push_repeat(out, g.seek_rest, bar_w);
        }
    }
    push_c(out, st.use_color, "\x1b[90m");
    out.push_str("] ");
    push_c(out, st.use_color, "\x1b[97m");
    out.push_str(&pct_str);
    let used_a = fixed_w + bar_w;
    push_repeat(out, ' ', inner.saturating_sub(used_a));
    push_c(out, st.use_color, "\x1b[90m");
    out.push(' ');
    out.push(g.v);
    push_c(out, st.use_color, "\x1b[0m\x1b[K");
    out.push_str("\r\n");

    // Line B: Volume bar + Stereo VU meters + status/toast
    let vol_bar_w = 10usize;
    let vol_lit = if st.muted {
        0
    } else {
        (usize::from(st.volume_pct) * vol_bar_w + 50) / 100
    };
    let vol_label = if st.muted {
        "Vol MUTED".to_string()
    } else {
        format!("Vol {:3}% ", st.volume_pct)
    };

    let vu_w = if inner >= 72 { 10usize } else { 6usize };
    let mut extras = String::new();
    if st.looping {
        extras.push_str("  [LOOP]");
    }
    if st.skipped_frames > 0 {
        let _ = write!(extras, "  [{} skipped]", st.skipped_frames);
    }
    if let Some(msg) = st.toast {
        let clean_msg = prepare_text(msg, st.ascii_only);
        let _ = write!(extras, "  | {clean_msg}");
    }

    let left_w = vol_label.len() + 1 + vol_bar_w + 2;
    let vu_total_w = if st.meta.channels == 2 {
        3 + vu_w + 2 + 2 + vu_w // " L <vu>  R <vu>"
    } else {
        3 + vu_w // " M <vu>"
    };
    let avail_extras = inner.saturating_sub(left_w + vu_total_w);
    let (fit_extras, extras_w) = fit_text(&extras, avail_extras);
    let gap_b = inner.saturating_sub(left_w + extras_w + vu_total_w);

    push_c(out, st.use_color, "\x1b[90m");
    out.push(g.v);
    out.push(' ');
    push_c(
        out,
        st.use_color,
        if st.muted { "\x1b[93m" } else { "\x1b[37m" },
    );
    out.push_str(&vol_label);
    push_c(out, st.use_color, "\x1b[90m");
    out.push('[');
    push_c(out, st.use_color, "\x1b[96m");
    push_repeat(out, g.full, vol_lit);
    push_c(out, st.use_color, "\x1b[90m");
    push_repeat(out, g.empty, vol_bar_w.saturating_sub(vol_lit));
    out.push_str("] ");
    push_c(out, st.use_color, "\x1b[93m");
    out.push_str(&fit_extras);
    push_c(out, st.use_color, "\x1b[0m");
    push_repeat(out, ' ', gap_b);
    if st.meta.channels == 2 {
        push_c(out, st.use_color, "\x1b[90m");
        out.push_str(" L ");
        render_vu_bar(out, st.use_color, g, st.peak_l, vu_w, st.muted);
        push_c(out, st.use_color, "\x1b[90m");
        out.push_str("  R ");
        render_vu_bar(out, st.use_color, g, st.peak_r, vu_w, st.muted);
    } else {
        push_c(out, st.use_color, "\x1b[90m");
        out.push_str(" M ");
        render_vu_bar(out, st.use_color, g, st.peak_l, vu_w, st.muted);
    }
    push_c(out, st.use_color, "\x1b[90m");
    out.push(' ');
    out.push(g.v);
    push_c(out, st.use_color, "\x1b[0m\x1b[K");
    out.push_str("\r\n");

    // Bottom border
    push_border_line(out, st.use_color, g, g.bl, g.br, box_w, "", "");

    // Keybind footer (100% pure ASCII for broad PowerShell/ConHost compatibility)
    let keys = if box_w >= 97 {
        " Space Pause  <-/-> +/-5s  PgUp/Dn +/-30s  Up/Dn Vol  m Mute  v Wave  n/p Track  0-9 Jump  q Quit"
    } else if box_w >= 80 {
        " Space Pause  <-/-> 5s  PgUp/Dn 30s  Up/Dn Vol  m Mute  v Wave  n/p  0-9  q Quit"
    } else {
        " Space Pause  <-/-> Seek  Up/Dn Vol  m Mute  v Wave  n/p  q Quit"
    };
    let (fit_keys, _) = fit_text(keys, box_w);
    push_c(out, st.use_color, "\x1b[90m");
    out.push_str(&fit_keys);
    push_c(out, st.use_color, "\x1b[0m\x1b[K\x1b[J");
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::meta::Id3Tags;

    const ALL_MODES: [WaveMode; 7] = [
        WaveMode::Scope,
        WaveMode::OscStereo,
        WaveMode::Envelope,
        WaveMode::Stereo,
        WaveMode::Spectrum,
        WaveMode::Meters,
        WaveMode::Off,
    ];

    fn sample_meta() -> TrackMeta {
        TrackMeta {
            filename: "Evanescence - Bring Me to Life.mp3".to_string(),
            file_size: 8_074_035,
            tags: Id3Tags {
                title: Some("Bring Me to Life".to_string()),
                artist: Some("Evanescence".to_string()),
                album: Some("Fallen (2023 20th Anniversary Edition)".to_string()),
                year: Some("2003".to_string()),
                track: Some("2".to_string()),
                tag_version: Some("ID3v2.3".to_string()),
            },
            version: "MPEG-1",
            layer: "Layer III",
            mode: "Joint Stereo",
            sample_rate: 44_100,
            channels: 2,
            bitrate_kbps: 271,
            is_vbr: true,
            encoder: Some("LAME3995o".to_string()),
            duration_samples: Some(44_100 * 236),
            duration_exact: true,
        }
    }

    #[test]
    fn wave_mode_parse_and_cycle() {
        let mut m = WaveMode::Scope;
        for expected in ALL_MODES {
            assert_eq!(m, expected);
            m = m.next();
        }
        assert_eq!(m, WaveMode::Scope);
        assert_eq!(WaveMode::parse("spectrum"), Ok(WaveMode::Spectrum));
        assert_eq!(WaveMode::parse("FFT"), Ok(WaveMode::Spectrum));
        assert_eq!(WaveMode::parse("oscstereo"), Ok(WaveMode::OscStereo));
        assert_eq!(WaveMode::parse("vu"), Ok(WaveMode::Meters));
        assert_eq!(WaveMode::parse("off"), Ok(WaveMode::Off));
        assert!(WaveMode::parse("invalid").is_err());
    }

    #[test]
    fn all_7_modes_render_uniform_width_box_and_ascii() {
        let meta = sample_meta();
        let wave_l = vec![0.0, 0.5, 0.9, -0.4, -0.8, 0.2, 0.7, 0.3];
        let wave_r = vec![0.2, 0.8, 0.4, 0.9, 0.1, 0.6, 0.95, 0.5];
        let mut buf = String::new();
        for ascii_only in [false, true] {
            for &(cols, rows) in &[(60, 18), (80, 21), (80, 25), (105, 28), (120, 30)] {
                for mode in ALL_MODES {
                    let st = UiState {
                        meta: &meta,
                        track_idx: 0,
                        track_total: 3,
                        cur_sample: 44_100 * 124,
                        paused: false,
                        volume_pct: 85,
                        muted: false,
                        looping: false,
                        skipped_frames: 0,
                        wave_mode: mode,
                        wave_samples: &wave_l,
                        wave_samples_r: &wave_r,
                        peak_l: 0.72,
                        peak_r: 0.96,
                        rms_l: 0.35,
                        rms_r: 0.52,
                        hold_l: 0.81,
                        hold_r: 0.98,
                        clip_l: false,
                        clip_r: true,
                        toast: Some("Seek +5s"),
                        cols,
                        rows,
                        use_color: false,
                        ascii_only,
                    };
                    render(&mut buf, &st);
                    assert!(buf.contains("Title   : Bring Me to Life"));
                    assert!(buf.contains("Artist  : Evanescence"));
                    assert!(buf.contains("Album   : Fallen"));
                    assert!(buf.contains("02:04 / 03:56"));
                    assert!(buf.contains("> PLAYING"));
                    if mode == WaveMode::Off {
                        assert!(!buf.contains("Waveform ("));
                    } else {
                        assert!(buf.contains(&format!("Waveform ({})", mode.label())));
                    }
                    if mode == WaveMode::Meters {
                        assert!(buf.contains("CLIP!"), "expected clip indicator in Meters mode");
                    }
                    if ascii_only {
                        assert!(buf.is_ascii(), "Non-ASCII byte leaked in --ascii ({mode:?}):\n{buf}");
                    }
                    let box_lines: Vec<&str> = buf
                        .lines()
                        .filter(|l| {
                            l.starts_with('┌')
                                || l.starts_with('│')
                                || l.starts_with('├')
                                || l.starts_with('└')
                                || l.starts_with('+')
                                || l.starts_with('|')
                        })
                        .collect();
                    let expected = display_width(box_lines[0]);
                    for line in &box_lines {
                        assert_eq!(
                            display_width(line),
                            expected,
                            "width mismatch ({mode:?}, ascii={ascii_only}, {cols}x{rows}) on {line:?}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn ascii_transliteration_avoids_mojibake() {
        assert_eq!(
            to_ascii_clean("Café — Björk’s “Naïve” Mix… 日本語"),
            "Cafe - Bjork's \"Naive\" Mix... ???"
        );
    }

    #[test]
    fn unicode_combining_cjk_and_paused_alignment() {
        let mut meta = sample_meta();
        meta.tags.title = Some("Cafe\u{0301} — 日本語テスト".to_string());
        meta.tags.artist = Some("Björk".to_string());
        meta.tags.album = None;
        meta.tags.year = None;
        meta.tags.tag_version = None;
        let wave = vec![0.1, -0.2, 0.3, -0.4];
        let mut buf = String::new();
        for ascii_only in [false, true] {
            for paused in [false, true] {
                let st = UiState {
                    meta: &meta,
                    track_idx: 0,
                    track_total: 1,
                    cur_sample: 0,
                    paused,
                    volume_pct: 100,
                    muted: false,
                    looping: true,
                    skipped_frames: 0,
                    wave_mode: WaveMode::Scope,
                    wave_samples: &wave,
                    wave_samples_r: &[],
                    peak_l: 0.2,
                    peak_r: 0.2,
                    rms_l: 0.1,
                    rms_r: 0.1,
                    hold_l: 0.2,
                    hold_r: 0.2,
                    clip_l: false,
                    clip_r: false,
                    toast: None,
                    cols: 80,
                    rows: 25,
                    use_color: false,
                    ascii_only,
                };
                render(&mut buf, &st);
                assert!(buf.contains("Album   : -"));
                let fmt_row = buf.lines().find(|l| l.contains("Format  :")).unwrap();
                assert!(fmt_row.contains("No tags"), "expected No tags on Format row: {fmt_row}");
                assert!(buf.contains(if paused { "|| PAUSED" } else { "> PLAYING" }));
                if ascii_only {
                    assert!(buf.is_ascii());
                }
                let box_lines: Vec<&str> = buf
                    .lines()
                    .filter(|l| {
                        l.starts_with('┌')
                            || l.starts_with('│')
                            || l.starts_with('├')
                            || l.starts_with('└')
                            || l.starts_with('+')
                            || l.starts_with('|')
                    })
                    .collect();
                let expected = display_width(box_lines[0]);
                for line in &box_lines {
                    assert_eq!(display_width(line), expected, "width mismatch on {line:?}");
                }
            }
        }
    }
}
