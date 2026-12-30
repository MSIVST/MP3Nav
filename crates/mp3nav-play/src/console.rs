use std::sync::atomic::{AtomicBool, Ordering};

static QUIT_REQUESTED: AtomicBool = AtomicBool::new(false);

pub fn quit_requested() -> bool {
    QUIT_REQUESTED.load(Ordering::SeqCst)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(windows), allow(dead_code))]
pub enum KeyAction {
    TogglePause,
    SeekSeconds(i64),
    JumpPercent(u8),
    RestartTrack,
    VolumeDelta(i8),
    ToggleMute,
    NextTrack,
    PrevTrack,
    ToggleWaveMode,
    Quit,
}

#[cfg(windows)]
mod platform {
    use std::ffi::c_void;
    use std::io::{self, Write};
    use std::sync::atomic::Ordering;

    use super::{KeyAction, QUIT_REQUESTED};

    #[allow(clippy::upper_case_acronyms)]
    type HANDLE = *mut c_void;
    #[allow(clippy::upper_case_acronyms)]
    type BOOL = i32;

    const INVALID_HANDLE_VALUE: HANDLE = (-1isize) as HANDLE;
    const STD_INPUT_HANDLE: u32 = (-10i32) as u32;
    const STD_OUTPUT_HANDLE: u32 = (-11i32) as u32;

    const ENABLE_PROCESSED_INPUT: u32 = 0x0001;
    const ENABLE_LINE_INPUT: u32 = 0x0002;
    const ENABLE_ECHO_INPUT: u32 = 0x0004;
    const ENABLE_QUICK_EDIT_MODE: u32 = 0x0040;
    const ENABLE_EXTENDED_FLAGS: u32 = 0x0080;

    const ENABLE_PROCESSED_OUTPUT: u32 = 0x0001;
    const ENABLE_VIRTUAL_TERMINAL_PROCESSING: u32 = 0x0004;

    const KEY_EVENT: u16 = 0x0001;
    const SHIFT_PRESSED: u32 = 0x0010;
    const CTRL_PRESSED: u32 = 0x0004 | 0x0008;

    const VK_RETURN: u16 = 0x0D;
    const VK_ESCAPE: u16 = 0x1B;
    const VK_SPACE: u16 = 0x20;
    const VK_PRIOR: u16 = 0x21; // Page Up
    const VK_NEXT: u16 = 0x22; // Page Down
    const VK_HOME: u16 = 0x24;
    const VK_LEFT: u16 = 0x25;
    const VK_UP: u16 = 0x26;
    const VK_RIGHT: u16 = 0x27;
    const VK_DOWN: u16 = 0x28;

    const CP_UTF8: u32 = 65001;

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct Coord {
        x: i16,
        y: i16,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct SmallRect {
        left: i16,
        top: i16,
        right: i16,
        bottom: i16,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct ConsoleScreenBufferInfo {
        dw_size: Coord,
        dw_cursor_position: Coord,
        w_attributes: u16,
        sr_window: SmallRect,
        dw_maximum_window_size: Coord,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct KeyEventRecord {
        b_key_down: BOOL,
        w_repeat_count: u16,
        w_virtual_key_code: u16,
        w_virtual_scan_code: u16,
        unicode_char: u16,
        dw_control_key_state: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    union InputEventUnion {
        key: KeyEventRecord,
        raw: [u32; 4],
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct InputRecord {
        event_type: u16,
        _pad: u16,
        event: InputEventUnion,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetStdHandle(n_std_handle: u32) -> HANDLE;
        fn GetConsoleMode(h_console_handle: HANDLE, lp_mode: *mut u32) -> BOOL;
        fn SetConsoleMode(h_console_handle: HANDLE, dw_mode: u32) -> BOOL;
        fn GetConsoleOutputCP() -> u32;
        fn SetConsoleOutputCP(w_code_page_id: u32) -> BOOL;
        fn WriteConsoleW(
            h_console_output: HANDLE,
            lp_buffer: *const u16,
            n_number_of_chars_to_write: u32,
            lp_number_of_chars_written: *mut u32,
            lp_reserved: *mut c_void,
        ) -> BOOL;
        fn SetConsoleCursorPosition(h_console_output: HANDLE, dw_cursor_position: Coord) -> BOOL;
        fn GetConsoleScreenBufferInfo(
            h_console_output: HANDLE,
            lp_console_screen_buffer_info: *mut ConsoleScreenBufferInfo,
        ) -> BOOL;
        fn GetNumberOfConsoleInputEvents(
            h_console_input: HANDLE,
            lpc_number_of_events: *mut u32,
        ) -> BOOL;
        fn ReadConsoleInputW(
            h_console_input: HANDLE,
            lp_buffer: *mut InputRecord,
            n_length: u32,
            lp_number_of_events_read: *mut u32,
        ) -> BOOL;
        fn GetConsoleTitleW(lp_console_title: *mut u16, n_size: u32) -> u32;
        fn SetConsoleTitleW(lp_console_title: *const u16) -> BOOL;
        fn GetConsoleProcessList(lpdw_process_list: *mut u32, dw_process_count: u32) -> u32;
        fn SetConsoleCtrlHandler(
            handler_routine: Option<unsafe extern "system" fn(u32) -> BOOL>,
            add: BOOL,
        ) -> BOOL;
    }

    unsafe extern "system" fn ctrl_handler(_ctrl_type: u32) -> BOOL {
        QUIT_REQUESTED.store(true, Ordering::SeqCst);
        1
    }

    /// Install the Win32 Ctrl+C / Ctrl+Break handler without altering console modes or screen buffers.
    pub fn install_ctrl_handler() {
        QUIT_REQUESTED.store(false, Ordering::SeqCst);
        // SAFETY: Registering static ctrl handler function pointer.
        unsafe {
            SetConsoleCtrlHandler(Some(ctrl_handler), 1);
        }
    }

    /// Write `text` directly to a Windows console handle via UTF-16 `WriteConsoleW`.
    fn write_console_wide(hout: HANDLE, text: &str) -> bool {
        if text.is_empty() {
            return true;
        }
        let wide: Vec<u16> = text.encode_utf16().collect();
        for chunk in wide.chunks(8192) {
            let mut written = 0u32;
            // SAFETY: `hout` is a verified console handle and `chunk` is valid UTF-16 memory.
            let ok = unsafe {
                WriteConsoleW(
                    hout,
                    chunk.as_ptr(),
                    chunk.len() as u32,
                    &mut written,
                    std::ptr::null_mut(),
                )
            };
            if ok == 0 {
                return false;
            }
        }
        true
    }

    /// Write `text` to stdout via UTF-16 `WriteConsoleW` on interactive Windows consoles,
    /// or standard UTF-8 bytes when redirected/piped.
    pub fn write_stdout(text: &str) {
        // SAFETY: Standard output handle query.
        let hout = unsafe { GetStdHandle(STD_OUTPUT_HANDLE) };
        if !hout.is_null() && hout != INVALID_HANDLE_VALUE {
            let mut mode = 0u32;
            // SAFETY: `GetConsoleMode` returns non-zero only for a real console buffer handle.
            if unsafe { GetConsoleMode(hout, &mut mode) } != 0 && write_console_wide(hout, text) {
                return;
            }
        }
        let mut out = io::stdout().lock();
        let _ = out.write_all(text.as_bytes());
        let _ = out.flush();
    }

    /// True when Explorer launched a dedicated console window just for this process.
    pub fn owns_console_window() -> bool {
        let mut pids = [0u32; 4];
        // SAFETY: `pids` holds 4 `u32` slots.
        let count = unsafe { GetConsoleProcessList(pids.as_mut_ptr(), pids.len() as u32) };
        count == 1
    }

    /// Wait for any key press before closing a dedicated Explorer-launched console window.
    pub fn wait_any_key() {
        // SAFETY: Standard input handle query.
        let hin = unsafe { GetStdHandle(STD_INPUT_HANDLE) };
        if hin.is_null() || hin == INVALID_HANDLE_VALUE {
            return;
        }
        let mut mode = 0u32;
        // SAFETY: Verify stdin is a console handle.
        if unsafe { GetConsoleMode(hin, &mut mode) } == 0 {
            return;
        }
        eprint!("\nPress any key to close...");
        let _ = io::stderr().flush();
        let mut rec = InputRecord {
            event_type: 0,
            _pad: 0,
            event: InputEventUnion { raw: [0; 4] },
        };
        let mut read = 0u32;
        loop {
            // SAFETY: Reads one console input event synchronously.
            if unsafe { ReadConsoleInputW(hin, &mut rec, 1, &mut read) } == 0 || read == 0 {
                break;
            }
            if rec.event_type == KEY_EVENT {
                // SAFETY: `event_type == KEY_EVENT` selects the `key` union variant.
                let key = unsafe { rec.event.key };
                if key.b_key_down != 0 {
                    break;
                }
            }
        }
    }

    pub struct ConsoleGuard {
        hin: HANDLE,
        hout: HANDLE,
        orig_in_mode: Option<u32>,
        orig_out_mode: Option<u32>,
        orig_cp: u32,
        orig_title: Vec<u16>,
        vt_enabled: bool,
        alt_screen: bool,
    }

    impl ConsoleGuard {
        pub fn enter(stdin_is_audio: bool) -> Self {
            install_ctrl_handler();

            let hin = if stdin_is_audio {
                INVALID_HANDLE_VALUE
            } else {
                // SAFETY: Standard input handle query.
                unsafe { GetStdHandle(STD_INPUT_HANDLE) }
            };
            // SAFETY: Standard output handle and codepage queries.
            let hout = unsafe { GetStdHandle(STD_OUTPUT_HANDLE) };
            // SAFETY: Queries current console output codepage.
            let orig_cp = unsafe { GetConsoleOutputCP() };
            // SAFETY: Sets UTF-8 output codepage for the lifetime of the guard.
            unsafe {
                SetConsoleOutputCP(CP_UTF8);
            }

            let mut title_buf = vec![0u16; 512];
            // SAFETY: Writes NUL-terminated UTF-16 title into `title_buf`.
            let tlen = unsafe { GetConsoleTitleW(title_buf.as_mut_ptr(), title_buf.len() as u32) };
            title_buf.truncate(tlen as usize);
            title_buf.push(0);

            let mut orig_in_mode = None;
            if !hin.is_null() && hin != INVALID_HANDLE_VALUE {
                let mut mode = 0u32;
                // SAFETY: Valid handle and out pointer.
                if unsafe { GetConsoleMode(hin, &mut mode) } != 0 {
                    orig_in_mode = Some(mode);
                    let new_mode = (mode
                        & !(ENABLE_LINE_INPUT | ENABLE_ECHO_INPUT | ENABLE_QUICK_EDIT_MODE))
                        | ENABLE_PROCESSED_INPUT
                        | ENABLE_EXTENDED_FLAGS;
                    // SAFETY: Valid console input handle; restored in `Drop`.
                    unsafe {
                        SetConsoleMode(hin, new_mode);
                    }
                }
            }

            let mut orig_out_mode = None;
            let mut vt_enabled = false;
            if !hout.is_null() && hout != INVALID_HANDLE_VALUE {
                let mut mode = 0u32;
                // SAFETY: Valid handle and out pointer.
                if unsafe { GetConsoleMode(hout, &mut mode) } != 0 {
                    orig_out_mode = Some(mode);
                    let new_mode =
                        mode | ENABLE_PROCESSED_OUTPUT | ENABLE_VIRTUAL_TERMINAL_PROCESSING;
                    // SAFETY: Valid console output handle; restored in `Drop`.
                    if unsafe { SetConsoleMode(hout, new_mode) } != 0 {
                        vt_enabled = true;
                    }
                }
            }

            let mut alt_screen = false;
            if vt_enabled {
                if write_console_wide(hout, "\x1b[?1049h\x1b[?25l\x1b[2J\x1b[H") {
                    alt_screen = true;
                } else {
                    let mut out = io::stdout().lock();
                    if out.write_all(b"\x1b[?1049h\x1b[?25l\x1b[2J\x1b[H").is_ok() {
                        let _ = out.flush();
                        alt_screen = true;
                    }
                }
            }

            Self {
                hin,
                hout,
                orig_in_mode,
                orig_out_mode,
                orig_cp,
                orig_title: title_buf,
                vt_enabled,
                alt_screen,
            }
        }

        pub fn vt_enabled(&self) -> bool {
            self.vt_enabled
        }

        pub fn is_console_out(&self) -> bool {
            self.orig_out_mode.is_some()
        }

        pub fn write_frame(&self, frame: &str, clear_first: bool) {
            if self.orig_out_mode.is_some() {
                if self.vt_enabled {
                    if clear_first {
                        let _ = write_console_wide(self.hout, "\x1b[2J\x1b[H");
                    }
                } else {
                    // SAFETY: `self.hout` is a verified console output handle.
                    unsafe {
                        SetConsoleCursorPosition(self.hout, Coord { x: 0, y: 0 });
                    }
                }
                if write_console_wide(self.hout, frame) {
                    return;
                }
            }
            let mut out = io::stdout().lock();
            if clear_first && self.vt_enabled {
                let _ = out.write_all(b"\x1b[2J\x1b[H");
            }
            let _ = out.write_all(frame.as_bytes());
            let _ = out.flush();
        }

        pub fn set_title(&self, title: &str) {
            let mut wide: Vec<u16> = title.encode_utf16().collect();
            wide.push(0);
            // SAFETY: `wide` is NUL-terminated UTF-16.
            unsafe {
                SetConsoleTitleW(wide.as_ptr());
            }
        }

        pub fn size(&self) -> (usize, usize) {
            if !self.hout.is_null() && self.hout != INVALID_HANDLE_VALUE {
                let mut info = ConsoleScreenBufferInfo::default();
                // SAFETY: Valid console handle and struct pointer.
                if unsafe { GetConsoleScreenBufferInfo(self.hout, &mut info) } != 0 {
                    let cols = (info.sr_window.right - info.sr_window.left + 1).max(40) as usize;
                    let rows = (info.sr_window.bottom - info.sr_window.top + 1).max(16) as usize;
                    return (cols, rows);
                }
            }
            (80, 25)
        }

        pub fn poll_keys(&self) -> Vec<KeyAction> {
            let mut actions = Vec::new();
            if self.orig_in_mode.is_none() {
                return actions;
            }
            let mut pending = 0u32;
            // SAFETY: Valid console input handle.
            if unsafe { GetNumberOfConsoleInputEvents(self.hin, &mut pending) } == 0 || pending == 0
            {
                return actions;
            }
            let to_read = (pending as usize).min(32);
            let mut records = [InputRecord {
                event_type: 0,
                _pad: 0,
                event: InputEventUnion { raw: [0; 4] },
            }; 32];
            let mut got = 0u32;
            // SAFETY: Reads up to `to_read` records into `records`.
            if unsafe {
                ReadConsoleInputW(self.hin, records.as_mut_ptr(), to_read as u32, &mut got)
            } == 0
            {
                return actions;
            }

            for rec in &records[..got as usize] {
                if rec.event_type != KEY_EVENT {
                    continue;
                }
                // SAFETY: `event_type == KEY_EVENT` selects the `key` field.
                let k = unsafe { rec.event.key };
                if k.b_key_down == 0 {
                    continue;
                }
                let shift = (k.dw_control_key_state & SHIFT_PRESSED) != 0;
                let ctrl = (k.dw_control_key_state & CTRL_PRESSED) != 0;
                let ch = char::from_u32(u32::from(k.unicode_char)).unwrap_or('\0');

                if ctrl && (ch == '\x03' || k.w_virtual_key_code == b'C' as u16) {
                    actions.push(KeyAction::Quit);
                    continue;
                }

                let act = match k.w_virtual_key_code {
                    VK_SPACE => Some(KeyAction::TogglePause),
                    VK_ESCAPE => Some(KeyAction::Quit),
                    VK_LEFT => Some(KeyAction::SeekSeconds(if shift { -30 } else { -5 })),
                    VK_RIGHT => Some(KeyAction::SeekSeconds(if shift { 30 } else { 5 })),
                    VK_PRIOR => Some(KeyAction::SeekSeconds(30)),
                    VK_NEXT => Some(KeyAction::SeekSeconds(-30)),
                    VK_HOME => Some(KeyAction::RestartTrack),
                    VK_UP => Some(KeyAction::VolumeDelta(5)),
                    VK_DOWN => Some(KeyAction::VolumeDelta(-5)),
                    VK_RETURN => Some(KeyAction::NextTrack),
                    _ => match ch {
                        'q' | 'Q' => Some(KeyAction::Quit),
                        'p' | 'P' => Some(KeyAction::PrevTrack),
                        'n' | 'N' => Some(KeyAction::NextTrack),
                        'k' | 'K' => Some(KeyAction::TogglePause),
                        'm' | 'M' => Some(KeyAction::ToggleMute),
                        'v' | 'V' | 'w' | 'W' => Some(KeyAction::ToggleWaveMode),
                        'r' | 'R' => Some(KeyAction::RestartTrack),
                        '+' | '=' => Some(KeyAction::VolumeDelta(5)),
                        '-' | '_' => Some(KeyAction::VolumeDelta(-5)),
                        ',' | '<' => Some(KeyAction::SeekSeconds(-5)),
                        '.' | '>' => Some(KeyAction::SeekSeconds(5)),
                        '[' => Some(KeyAction::SeekSeconds(-30)),
                        ']' => Some(KeyAction::SeekSeconds(30)),
                        '0'..='9' => Some(KeyAction::JumpPercent((ch as u8 - b'0') * 10)),
                        _ => None,
                    },
                };
                if let Some(a) = act {
                    actions.push(a);
                }
            }
            actions
        }
    }

    impl Drop for ConsoleGuard {
        fn drop(&mut self) {
            if self.alt_screen
                && (self.orig_out_mode.is_none()
                    || !write_console_wide(self.hout, "\x1b[0m\x1b[?25h\x1b[?1049l"))
            {
                let mut out = io::stdout().lock();
                let _ = out.write_all(b"\x1b[0m\x1b[?25h\x1b[?1049l");
                let _ = out.flush();
            }
            if let Some(mode) = self.orig_out_mode {
                // SAFETY: Restores saved stdout console mode.
                unsafe {
                    SetConsoleMode(self.hout, mode);
                }
            }
            if let Some(mode) = self.orig_in_mode {
                // SAFETY: Restores saved stdin console mode.
                unsafe {
                    SetConsoleMode(self.hin, mode);
                }
            }
            if self.orig_cp != 0 {
                // SAFETY: Restores original console output codepage.
                unsafe {
                    SetConsoleOutputCP(self.orig_cp);
                }
            }
            if self.orig_title.len() > 1 {
                // SAFETY: `orig_title` is NUL-terminated UTF-16.
                unsafe {
                    SetConsoleTitleW(self.orig_title.as_ptr());
                }
            }
        }
    }

    #[cfg(test)]
    mod win32_tests {
        use super::*;
        use std::mem::size_of;

        #[test]
        fn win32_console_abi_sizes() {
            assert_eq!(size_of::<Coord>(), 4);
            assert_eq!(size_of::<SmallRect>(), 8);
            assert_eq!(size_of::<ConsoleScreenBufferInfo>(), 22);
            assert_eq!(size_of::<KeyEventRecord>(), 16);
            assert_eq!(size_of::<InputRecord>(), 20);
        }
    }
}

#[cfg(not(windows))]
mod platform {
    use std::io::{self, Write};
    use std::sync::atomic::Ordering;

    use super::{KeyAction, QUIT_REQUESTED};

    pub fn install_ctrl_handler() {
        QUIT_REQUESTED.store(false, Ordering::SeqCst);
    }

    pub fn write_stdout(text: &str) {
        let mut out = io::stdout().lock();
        let _ = out.write_all(text.as_bytes());
        let _ = out.flush();
    }

    pub fn owns_console_window() -> bool {
        false
    }

    pub fn wait_any_key() {}

    pub struct ConsoleGuard;

    impl ConsoleGuard {
        pub fn enter(_stdin_is_audio: bool) -> Self {
            install_ctrl_handler();
            Self
        }

        pub fn vt_enabled(&self) -> bool {
            false
        }

        pub fn is_console_out(&self) -> bool {
            false
        }

        pub fn write_frame(&self, frame: &str, _clear_first: bool) {
            write_stdout(frame);
        }

        pub fn set_title(&self, _title: &str) {}

        pub fn size(&self) -> (usize, usize) {
            (80, 25)
        }

        pub fn poll_keys(&self) -> Vec<KeyAction> {
            Vec::new()
        }
    }

    impl Drop for ConsoleGuard {
        fn drop(&mut self) {}
    }
}

pub use platform::{
    ConsoleGuard, install_ctrl_handler, owns_console_window, wait_any_key, write_stdout,
};
