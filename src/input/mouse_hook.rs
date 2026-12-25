use crate::config::ButtonId;
use crate::hidpp::DeviceButtonEvent;
use crossbeam_channel::Sender;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::Mutex;

#[cfg(windows)]
use windows_sys::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
#[cfg(windows)]
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
#[cfg(windows)]
use windows_sys::Win32::UI::WindowsAndMessaging::*;

/// Unique tag placed in `MOUSEINPUT::dwExtraInfo` and `KEYBDINPUT::dwExtraInfo`
/// so our low-level hook never re-intercepts our own `SendInput` events.
pub const HEROTUNE_EXTRA_INFO: usize = 0x4854_4737; // "HTG7"

/// Event emitted from the Windows low-level mouse hook (`WH_MOUSE_LL`).
#[derive(Debug, Clone, Copy)]
pub struct HookMouseEvent {
    pub event: DeviceButtonEvent,
    /// True if the hook suppressed the raw Windows event (so daemon must execute the remapped action).
    /// False if the raw event passed natively to Windows (daemon only updates live indicator & Lua).
    pub intercepted: bool,
}

/// Bitmask of buttons `G1..G5` (bits 0..4) that should be intercepted & suppressed by `WH_MOUSE_LL`.
static INTERCEPT_MASK: AtomicU8 = AtomicU8::new(0);
/// Tracks buttons currently suppressed on `DOWN` so their matching `UP` is always cleanly paired.
static SUPPRESSED_DOWN_MASK: AtomicU8 = AtomicU8::new(0);
static HOOK_ENABLED: AtomicBool = AtomicBool::new(false);
static HOOK_TX: Mutex<Option<Sender<HookMouseEvent>>> = Mutex::new(None);

/// Updates which buttons (`G1..G5`) are intercepted by the Windows low-level mouse hook.
/// Lock-free atomic update safe to call from any thread at any time.
pub fn update_intercept_mask(software_mode: bool, mask_g1_to_g5: u8) {
    HOOK_ENABLED.store(software_mode, Ordering::Release);
    INTERCEPT_MASK.store(mask_g1_to_g5 & 0x1F, Ordering::Release);
}

#[cfg(windows)]
unsafe extern "system" fn ll_mouse_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 && HOOK_ENABLED.load(Ordering::Acquire) {
        let info = *(lparam as *const MSLLHOOKSTRUCT);

        // Ignore ONLY our own SendInput injections so virtual HID mouse drivers are still intercepted
        if info.dwExtraInfo == HEROTUNE_EXTRA_INFO {
            return CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam);
        }

        let msg = wparam as u32;
        let parsed: Option<(ButtonId, usize, bool)> = match msg {
            WM_LBUTTONDOWN => Some((ButtonId::G1, 0, true)),
            WM_LBUTTONUP => Some((ButtonId::G1, 0, false)),
            WM_RBUTTONDOWN => Some((ButtonId::G2, 1, true)),
            WM_RBUTTONUP => Some((ButtonId::G2, 1, false)),
            WM_MBUTTONDOWN => Some((ButtonId::G3, 2, true)),
            WM_MBUTTONUP => Some((ButtonId::G3, 2, false)),
            WM_XBUTTONDOWN => {
                let xbtn = ((info.mouseData >> 16) & 0xFFFF) as u16;
                match xbtn {
                    1 => Some((ButtonId::G4, 3, true)),
                    2 => Some((ButtonId::G5, 4, true)),
                    _ => None,
                }
            }
            WM_XBUTTONUP => {
                let xbtn = ((info.mouseData >> 16) & 0xFFFF) as u16;
                match xbtn {
                    1 => Some((ButtonId::G4, 3, false)),
                    2 => Some((ButtonId::G5, 4, false)),
                    _ => None,
                }
            }
            _ => None,
        };

        if let Some((btn, bit_idx, pressed)) = parsed {
            let bit = 1u8 << bit_idx;
            let should_intercept = if pressed {
                let want = (INTERCEPT_MASK.load(Ordering::Acquire) & bit) != 0;
                if want {
                    SUPPRESSED_DOWN_MASK.fetch_or(bit, Ordering::AcqRel);
                }
                want
            } else {
                // If DOWN was suppressed, ALWAYS suppress UP so OS never sees an orphan UP
                (SUPPRESSED_DOWN_MASK.fetch_and(!bit, Ordering::AcqRel) & bit) != 0
            };

            let ev = if pressed {
                DeviceButtonEvent::Pressed(btn)
            } else {
                DeviceButtonEvent::Released(btn)
            };

            // Non-blocking send so the low-level mouse hook callback finishes in microseconds
            if let Ok(guard) = HOOK_TX.try_lock() {
                if let Some(tx) = guard.as_ref() {
                    let _ = tx.send(HookMouseEvent {
                        event: ev,
                        intercepted: should_intercept,
                    });
                }
            }

            if should_intercept {
                return 1; // Suppress raw Windows button event!
            }
        }
    }

    CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam)
}

/// Starts the dedicated Windows `WH_MOUSE_LL` hook thread for reliable, G HUB-independent
/// remapping of `G1`–`G5` in Software Mode.
pub fn spawn_mouse_hook(tx: Sender<HookMouseEvent>) {
    *HOOK_TX.lock().unwrap() = Some(tx);

    #[cfg(windows)]
    std::thread::spawn(move || unsafe {
        let hmod = GetModuleHandleW(std::ptr::null());
        let hook = SetWindowsHookExW(WH_MOUSE_LL, Some(ll_mouse_proc), hmod, 0);
        if hook.is_null() {
            log::error!("Не удалось установить WH_MOUSE_LL хук для переназначения кнопок мыши!");
            return;
        }
        log::info!("Установлен низкоуровневый перехватчик кнопок мыши (WH_MOUSE_LL).");

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        UnhookWindowsHookEx(hook);
    });
}
