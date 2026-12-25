pub mod mouse_hook;

use crate::config::{MacroMouseButton, MacroStep, ModifierKey, SystemAction};
use mouse_hook::HEROTUNE_EXTRA_INFO;
use std::collections::HashSet;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[cfg(windows)]
use windows_sys::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
#[cfg(windows)]
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
#[cfg(windows)]
use windows_sys::Win32::UI::WindowsAndMessaging::*;

/// Resolves DOM-style (`KeyC`, `ControlLeft`, `Space`) or Logitech Lua-style (`c`, `lctrl`, `spacebar`)
/// key identifiers to Windows Virtual-Key codes (`VK_*`).
pub fn key_name_to_vk(name: &str) -> Option<u16> {
    let raw = name.trim();
    if raw.is_empty() {
        return None;
    }
    let up = raw.to_ascii_uppercase();

    let letter = up.strip_prefix("KEY").unwrap_or(&up);
    if letter.len() == 1 {
        let ch = letter.as_bytes()[0];
        if (b'A'..=b'Z').contains(&ch) || (b'0'..=b'9').contains(&ch) {
            return Some(ch as u16);
        }
    }

    if let Some(d) = up.strip_prefix("DIGIT") {
        if d.len() == 1 && d.as_bytes()[0].is_ascii_digit() {
            return Some(d.as_bytes()[0] as u16);
        }
    }

    if let Some(d) = up.strip_prefix("NUMPAD") {
        if d.len() == 1 && d.as_bytes()[0].is_ascii_digit() {
            return Some(0x60 + (d.as_bytes()[0] - b'0') as u16);
        }
    }

    let vk: u16 = match up.as_str() {
        "CONTROLLEFT" | "LCTRL" | "CTRL" | "CONTROL" => 0xA2, // VK_LCONTROL
        "CONTROLRIGHT" | "RCTRL" => 0xA3,                     // VK_RCONTROL
        "SHIFTLEFT" | "LSHIFT" | "SHIFT" => 0xA0,             // VK_LSHIFT
        "SHIFTRIGHT" | "RSHIFT" => 0xA1,                      // VK_RSHIFT
        "ALTLEFT" | "LALT" | "ALT" => 0xA4,                   // VK_LMENU
        "ALTRIGHT" | "RALT" => 0xA5,                          // VK_RMENU
        "METALEFT" | "LWIN" | "WIN" | "OSLEFT" => 0x5B,       // VK_LWIN
        "METARIGHT" | "RWIN" | "OSRIGHT" => 0x5C,             // VK_RWIN
        "ENTER" | "RETURN" => 0x0D,
        "ESCAPE" | "ESC" => 0x1B,
        "BACKSPACE" | "BACK" => 0x08,
        "TAB" => 0x09,
        "SPACE" | "SPACEBAR" => 0x20,
        "CAPSLOCK" => 0x14,
        "INSERT" => 0x2D,
        "DELETE" | "DEL" => 0x2E,
        "HOME" => 0x24,
        "END" => 0x23,
        "PAGEUP" | "PGUP" => 0x21,
        "PAGEDOWN" | "PGDN" => 0x22,
        "ARROWLEFT" | "LEFT" => 0x25,
        "ARROWUP" | "UP" => 0x26,
        "ARROWRIGHT" | "RIGHT" => 0x27,
        "ARROWDOWN" | "DOWN" => 0x28,
        "PRINTSCREEN" | "PRTSC" => 0x2C,
        "SCROLLLOCK" => 0x91,
        "PAUSE" => 0x13,
        "MINUS" | "-" => 0xBD,
        "EQUAL" | "=" => 0xBB,
        "BRACKETLEFT" | "[" => 0xDB,
        "BRACKETRIGHT" | "]" => 0xDD,
        "BACKSLASH" | "\\" => 0xDC,
        "SEMICOLON" | ";" => 0xBA,
        "QUOTE" | "'" => 0xDE,
        "BACKQUOTE" | "`" | "TILDE" => 0xC0,
        "COMMA" | "," => 0xBC,
        "PERIOD" | "." => 0xBE,
        "SLASH" | "/" => 0xBF,
        "F1" => 0x70,
        "F2" => 0x71,
        "F3" => 0x72,
        "F4" => 0x73,
        "F5" => 0x74,
        "F6" => 0x75,
        "F7" => 0x76,
        "F8" => 0x77,
        "F9" => 0x78,
        "F10" => 0x79,
        "F11" => 0x7A,
        "F12" => 0x7B,
        "VOLUMEUP" => 0xAF,
        "VOLUMEDOWN" => 0xAE,
        "VOLUMEMUTE" => 0xAD,
        "MEDIAPLAYPAUSE" => 0xB3,
        "MEDIANEXT" => 0xB0,
        "MEDIAPREV" => 0xB1,
        _ => return None,
    };
    Some(vk)
}

pub fn vk_to_key_name(vk: u16) -> String {
    match vk {
        0x41..=0x5A => format!("Key{}", (vk as u8) as char),
        0x30..=0x39 => format!("Digit{}", (vk as u8) as char),
        0x70..=0x7B => format!("F{}", vk - 0x6F),
        0xA2 | 0x11 => "ControlLeft".to_string(),
        0xA3 => "ControlRight".to_string(),
        0xA0 | 0x10 => "ShiftLeft".to_string(),
        0xA1 => "ShiftRight".to_string(),
        0xA4 | 0x12 => "AltLeft".to_string(),
        0xA5 => "AltRight".to_string(),
        0x5B => "MetaLeft".to_string(),
        0x5C => "MetaRight".to_string(),
        0x0D => "Enter".to_string(),
        0x1B => "Escape".to_string(),
        0x08 => "Backspace".to_string(),
        0x09 => "Tab".to_string(),
        0x20 => "Space".to_string(),
        0x14 => "CapsLock".to_string(),
        0x2D => "Insert".to_string(),
        0x2E => "Delete".to_string(),
        0x24 => "Home".to_string(),
        0x23 => "End".to_string(),
        0x21 => "PageUp".to_string(),
        0x22 => "PageDown".to_string(),
        0x25 => "ArrowLeft".to_string(),
        0x26 => "ArrowUp".to_string(),
        0x27 => "ArrowRight".to_string(),
        0x28 => "ArrowDown".to_string(),
        _ => format!("VK_{:02X}", vk),
    }
}

pub fn modifier_to_key_name(m: ModifierKey) -> &'static str {
    match m {
        ModifierKey::Ctrl => "ControlLeft",
        ModifierKey::Shift => "ShiftLeft",
        ModifierKey::Alt => "AltLeft",
        ModifierKey::Win => "MetaLeft",
    }
}

#[cfg(windows)]
pub fn send_vk(vk: u16, down: bool) {
    let mut flags = if down { 0 } else { KEYEVENTF_KEYUP };
    if matches!(
        vk,
        0x21..=0x28 | 0x2D | 0x2E | 0x5B | 0x5C | 0xA3 | 0xA5
    ) {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    let scan = unsafe { MapVirtualKeyW(vk as u32, MAPVK_VK_TO_VSC) } as u16;
    let input = INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: scan,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: HEROTUNE_EXTRA_INFO,
            },
        },
    };
    unsafe {
        SendInput(1, &input, std::mem::size_of::<INPUT>() as i32);
    }
}

#[cfg(not(windows))]
pub fn send_vk(_vk: u16, _down: bool) {}

pub fn send_key_down(code: &str) {
    if let Some(vk) = key_name_to_vk(code) {
        send_vk(vk, true);
    }
}

pub fn send_key_up(code: &str) {
    if let Some(vk) = key_name_to_vk(code) {
        send_vk(vk, false);
    }
}

pub fn send_key_tap(code: &str) {
    if let Some(vk) = key_name_to_vk(code) {
        send_vk(vk, true);
        std::thread::sleep(Duration::from_millis(15));
        send_vk(vk, false);
    }
}

pub fn send_key_combo_down(modifiers: &[ModifierKey], code: &str) {
    for &m in modifiers {
        send_key_down(modifier_to_key_name(m));
    }
    send_key_down(code);
}

pub fn send_key_combo_up(modifiers: &[ModifierKey], code: &str) {
    send_key_up(code);
    for &m in modifiers.iter().rev() {
        send_key_up(modifier_to_key_name(m));
    }
}

pub fn send_key_combo_tap(modifiers: &[ModifierKey], code: &str) {
    for &m in modifiers {
        send_key_down(modifier_to_key_name(m));
    }
    std::thread::sleep(Duration::from_millis(20));
    send_key_down(code);
    std::thread::sleep(Duration::from_millis(30));
    send_key_up(code);
    std::thread::sleep(Duration::from_millis(20));
    for &m in modifiers.iter().rev() {
        send_key_up(modifier_to_key_name(m));
    }
}

/// Sends a shortcut string like `"Ctrl+Shift+M"`.
pub fn send_shortcut_string(shortcut: &str) {
    let parts: Vec<&str> = shortcut
        .split('+')
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect();
    if parts.is_empty() {
        return;
    }
    let mut mods = Vec::new();
    let mut main_key = None;
    for part in parts {
        match part.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => mods.push(ModifierKey::Ctrl),
            "shift" => mods.push(ModifierKey::Shift),
            "alt" => mods.push(ModifierKey::Alt),
            "win" | "meta" => mods.push(ModifierKey::Win),
            other => main_key = Some(other.to_string()),
        }
    }
    if let Some(key) = main_key {
        send_key_combo_tap(&mods, &key);
    }
}

#[cfg(windows)]
pub fn send_unicode_text(text: &str) {
    let mut inputs = Vec::new();
    for unit in text.encode_utf16() {
        inputs.push(INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: 0,
                    wScan: unit,
                    dwFlags: KEYEVENTF_UNICODE,
                    time: 0,
                    dwExtraInfo: HEROTUNE_EXTRA_INFO,
                },
            },
        });
        inputs.push(INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: 0,
                    wScan: unit,
                    dwFlags: KEYEVENTF_UNICODE | KEYEVENTF_KEYUP,
                    time: 0,
                    dwExtraInfo: HEROTUNE_EXTRA_INFO,
                },
            },
        });
    }
    if !inputs.is_empty() {
        unsafe {
            SendInput(
                inputs.len() as u32,
                inputs.as_ptr(),
                std::mem::size_of::<INPUT>() as i32,
            );
        }
    }
}

#[cfg(not(windows))]
pub fn send_unicode_text(_text: &str) {}

#[cfg(windows)]
pub fn send_mouse_button(button: MacroMouseButton, down: bool) {
    let (flags, data) = match (button, down) {
        (MacroMouseButton::Left, true) => (MOUSEEVENTF_LEFTDOWN, 0),
        (MacroMouseButton::Left, false) => (MOUSEEVENTF_LEFTUP, 0),
        (MacroMouseButton::Right, true) => (MOUSEEVENTF_RIGHTDOWN, 0),
        (MacroMouseButton::Right, false) => (MOUSEEVENTF_RIGHTUP, 0),
        (MacroMouseButton::Middle, true) => (MOUSEEVENTF_MIDDLEDOWN, 0),
        (MacroMouseButton::Middle, false) => (MOUSEEVENTF_MIDDLEUP, 0),
        (MacroMouseButton::Back, true) => (MOUSEEVENTF_XDOWN, XBUTTON1 as u32),
        (MacroMouseButton::Back, false) => (MOUSEEVENTF_XUP, XBUTTON1 as u32),
        (MacroMouseButton::Forward, true) => (MOUSEEVENTF_XDOWN, XBUTTON2 as u32),
        (MacroMouseButton::Forward, false) => (MOUSEEVENTF_XUP, XBUTTON2 as u32),
    };
    let input = INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx: 0,
                dy: 0,
                mouseData: data,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: HEROTUNE_EXTRA_INFO,
            },
        },
    };
    unsafe {
        SendInput(1, &input, std::mem::size_of::<INPUT>() as i32);
    }
}

#[cfg(not(windows))]
pub fn send_mouse_button(_button: MacroMouseButton, _down: bool) {}

#[cfg(windows)]
pub fn send_mouse_scroll(wheel_delta: i32) {
    let input = INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx: 0,
                dy: 0,
                mouseData: wheel_delta as u32,
                dwFlags: MOUSEEVENTF_WHEEL,
                time: 0,
                dwExtraInfo: HEROTUNE_EXTRA_INFO,
            },
        },
    };
    unsafe {
        SendInput(1, &input, std::mem::size_of::<INPUT>() as i32);
    }
}

#[cfg(not(windows))]
pub fn send_mouse_scroll(_wheel_delta: i32) {}

#[cfg(windows)]
pub fn send_mouse_move_relative(dx: i32, dy: i32) {
    let input = INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx,
                dy,
                mouseData: 0,
                dwFlags: MOUSEEVENTF_MOVE,
                time: 0,
                dwExtraInfo: HEROTUNE_EXTRA_INFO,
            },
        },
    };
    unsafe {
        SendInput(1, &input, std::mem::size_of::<INPUT>() as i32);
    }
}

#[cfg(not(windows))]
pub fn send_mouse_move_relative(_dx: i32, _dy: i32) {}

/// Executes a Windows system action asynchronously so mouse event dispatch is never stalled.
pub fn execute_system_action(action: SystemAction, path: Option<String>, args: Option<String>) {
    std::thread::spawn(move || match action {
        SystemAction::SwitchApps => {
            // Reliable Alt+Tab window switch with proper hardware scancodes and timing
            send_key_combo_tap(&[ModifierKey::Alt], "Tab");
        }
        SystemAction::TaskManager => {
            // Launching taskmgr directly works reliably even without elevated UIAccess privileges
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                const CREATE_NO_WINDOW: u32 = 0x08000000;
                let spawned = Command::new("cmd")
                    .args(["/C", "start", "", "taskmgr"])
                    .creation_flags(CREATE_NO_WINDOW)
                    .spawn();
                if spawned.is_err() {
                    send_key_combo_tap(&[ModifierKey::Ctrl, ModifierKey::Shift], "Escape");
                }
            }
            #[cfg(not(windows))]
            send_key_combo_tap(&[ModifierKey::Ctrl, ModifierKey::Shift], "Escape");
        }
        SystemAction::VolumeUp => send_key_tap("VolumeUp"),
        SystemAction::VolumeDown => send_key_tap("VolumeDown"),
        SystemAction::VolumeMute => send_key_tap("VolumeMute"),
        SystemAction::MediaPlayPause => send_key_tap("MediaPlayPause"),
        SystemAction::MediaNext => send_key_tap("MediaNext"),
        SystemAction::MediaPrev => send_key_tap("MediaPrev"),
        SystemAction::Copy => send_key_combo_tap(&[ModifierKey::Ctrl], "KeyC"),
        SystemAction::Paste => send_key_combo_tap(&[ModifierKey::Ctrl], "KeyV"),
        SystemAction::LaunchApp => {
            if let Some(exe) = path.as_deref().filter(|s| !s.trim().is_empty()) {
                let mut cmd = Command::new(exe);
                if let Some(a) = args.as_deref().filter(|s| !s.trim().is_empty()) {
                    for part in a.split_whitespace() {
                        cmd.arg(part);
                    }
                }
                if let Err(e) = cmd.spawn() {
                    log::error!("Не удалось запустить приложение '{}': {}", exe, e);
                }
            }
        }
    });
}

#[cfg(windows)]
pub fn is_mouse_button_pressed_os(button_1based: u8) -> bool {
    let vk = match button_1based {
        1 => VK_LBUTTON,
        2 => VK_RBUTTON,
        3 => VK_MBUTTON,
        4 => VK_XBUTTON1,
        5 => VK_XBUTTON2,
        _ => return false,
    };
    unsafe { (GetAsyncKeyState(vk as i32) as u16 & 0x8000) != 0 }
}

#[cfg(not(windows))]
pub fn is_mouse_button_pressed_os(_button_1based: u8) -> bool {
    false
}

#[cfg(windows)]
pub fn is_modifier_pressed_os(modifier: &str) -> bool {
    let vks: &[u16] = match modifier.to_ascii_lowercase().as_str() {
        "lshift" => &[VK_LSHIFT],
        "rshift" => &[VK_RSHIFT],
        "shift" => &[VK_LSHIFT, VK_RSHIFT],
        "lctrl" | "lcontrol" => &[VK_LCONTROL],
        "rctrl" | "rcontrol" => &[VK_RCONTROL],
        "ctrl" | "control" => &[VK_LCONTROL, VK_RCONTROL],
        "lalt" => &[VK_LMENU],
        "ralt" => &[VK_RMENU],
        "alt" => &[VK_LMENU, VK_RMENU],
        "lwin" => &[VK_LWIN],
        "rwin" => &[VK_RWIN],
        "win" => &[VK_LWIN, VK_RWIN],
        _ => return false,
    };
    vks.iter()
        .any(|&vk| unsafe { (GetAsyncKeyState(vk as i32) as u16 & 0x8000) != 0 })
}

#[cfg(not(windows))]
pub fn is_modifier_pressed_os(_modifier: &str) -> bool {
    false
}

/// Tracks keys and mouse buttons held during G-Shift so releasing G-Shift cleanly releases
/// every held input (`key_up` / `mouse_up`), as required by Section 2.3 of the spec.
#[derive(Default)]
pub struct HeldGShiftTracker {
    held_vks: HashSet<u16>,
    held_mouse: HashSet<u8>,
}

impl HeldGShiftTracker {
    pub fn track_key_down(&mut self, code: &str) {
        if let Some(vk) = key_name_to_vk(code) {
            self.held_vks.insert(vk);
        }
    }

    pub fn track_key_up(&mut self, code: &str) {
        if let Some(vk) = key_name_to_vk(code) {
            self.held_vks.remove(&vk);
        }
    }

    pub fn track_mouse_down(&mut self, button: MacroMouseButton) {
        self.held_mouse.insert(button as u8);
    }

    pub fn track_mouse_up(&mut self, button: MacroMouseButton) {
        self.held_mouse.remove(&(button as u8));
    }

    pub fn release_all(&mut self) {
        for vk in self.held_vks.drain() {
            send_vk(vk, false);
        }
        for b in self.held_mouse.drain() {
            let btn = match b {
                0 => MacroMouseButton::Left,
                1 => MacroMouseButton::Right,
                2 => MacroMouseButton::Middle,
                3 => MacroMouseButton::Back,
                _ => MacroMouseButton::Forward,
            };
            send_mouse_button(btn, false);
        }
    }
}

/// Live Windows low-level macro recorder capturing real keyboard presses & releases.
pub struct MacroRecorder {
    recording: Arc<AtomicBool>,
    steps: Arc<Mutex<Vec<MacroStep>>>,
}

#[cfg(windows)]
struct RecorderGlobalState {
    steps: Arc<Mutex<Vec<MacroStep>>>,
    last_ts: Mutex<Instant>,
    use_fixed_delay: bool,
    fixed_delay_ms: u32,
}

#[cfg(windows)]
static RECORDER_STATE: Mutex<Option<RecorderGlobalState>> = Mutex::new(None);

#[cfg(windows)]
unsafe extern "system" fn ll_keyboard_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 {
        let kb = *(lparam as *const KBDLLHOOKSTRUCT);
        let msg = wparam as u32;
        let is_down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
        let is_up = msg == WM_KEYUP || msg == WM_SYSKEYUP;
        if is_down || is_up {
            if let Ok(guard) = RECORDER_STATE.lock() {
                if let Some(st) = guard.as_ref() {
                    let key_name = vk_to_key_name(kb.vkCode as u16);
                    push_recorded_step(
                        st,
                        if is_down {
                            MacroStep::KeyDown { code: key_name }
                        } else {
                            MacroStep::KeyUp { code: key_name }
                        },
                    );
                }
            }
        }
    }
    CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam)
}

#[cfg(windows)]
fn push_recorded_step(st: &RecorderGlobalState, step: MacroStep) {
    let mut list = st.steps.lock().unwrap();
    let mut last = st.last_ts.lock().unwrap();
    let now = Instant::now();
    if !list.is_empty() {
        let delay = if st.use_fixed_delay {
            st.fixed_delay_ms
        } else {
            now.saturating_duration_since(*last)
                .as_millis()
                .min(10_000) as u32
        };
        if delay > 0 {
            list.push(MacroStep::Delay { ms: delay });
        }
    }
    *last = now;
    list.push(step);
}

impl MacroRecorder {
    pub fn new() -> Self {
        Self {
            recording: Arc::new(AtomicBool::new(false)),
            steps: Arc::new(Mutex::new(Vec::new())),
        }
    }

    pub fn is_recording(&self) -> bool {
        self.recording.load(Ordering::SeqCst)
    }

    pub fn start(&self, use_fixed_delay: bool, fixed_delay_ms: u32) {
        if self.recording.swap(true, Ordering::SeqCst) {
            return;
        }
        self.steps.lock().unwrap().clear();

        #[cfg(windows)]
        {
            let steps = Arc::clone(&self.steps);
            let flag = Arc::clone(&self.recording);

            *RECORDER_STATE.lock().unwrap() = Some(RecorderGlobalState {
                steps,
                last_ts: Mutex::new(Instant::now()),
                use_fixed_delay,
                fixed_delay_ms,
            });

            std::thread::spawn(move || unsafe {
                let hook = SetWindowsHookExW(
                    WH_KEYBOARD_LL,
                    Some(ll_keyboard_proc),
                    std::ptr::null_mut(),
                    0,
                );
                if hook.is_null() {
                    flag.store(false, Ordering::SeqCst);
                    return;
                }
                let mut msg: MSG = std::mem::zeroed();
                while flag.load(Ordering::SeqCst) {
                    while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                        TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
                UnhookWindowsHookEx(hook);
                *RECORDER_STATE.lock().unwrap() = None;
            });
        }
    }

    pub fn stop(&self) -> Vec<MacroStep> {
        self.recording.store(false, Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(20));
        self.steps.lock().unwrap().clone()
    }

    pub fn snapshot(&self) -> Vec<MacroStep> {
        self.steps.lock().unwrap().clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_key_name_mapping() {
        assert_eq!(key_name_to_vk("KeyC"), Some(b'C' as u16));
        assert_eq!(key_name_to_vk("c"), Some(b'C' as u16));
        assert_eq!(key_name_to_vk("ControlLeft"), Some(0xA2));
        assert_eq!(key_name_to_vk("lctrl"), Some(0xA2));
        assert_eq!(key_name_to_vk("F12"), Some(0x7B));
        assert_eq!(key_name_to_vk("Space"), Some(0x20));
    }
}
