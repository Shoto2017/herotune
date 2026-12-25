use crossbeam_channel::Sender;
use std::sync::Mutex;

#[cfg(windows)]
use windows_sys::Win32::Foundation::{CloseHandle, HWND};
#[cfg(windows)]
use windows_sys::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION,
};
#[cfg(windows)]
use windows_sys::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
#[cfg(windows)]
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetMessageW, GetWindowThreadProcessId, TranslateMessage,
    EVENT_SYSTEM_FOREGROUND, MSG, WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS,
};

static WATCHER_TX: Mutex<Option<Sender<String>>> = Mutex::new(None);

#[cfg(windows)]
unsafe extern "system" fn win_event_proc(
    _hook: HWINEVENTHOOK,
    _event: u32,
    hwnd: HWND,
    _id_object: i32,
    _id_child: i32,
    _id_event_thread: u32,
    _event_time: u32,
) {
    if hwnd.is_null() {
        return;
    }
    if let Some(exe_path) = get_exe_path_for_hwnd(hwnd) {
        if let Ok(guard) = WATCHER_TX.lock() {
            if let Some(tx) = guard.as_ref() {
                let _ = tx.send(exe_path);
            }
        }
    }
}

#[cfg(windows)]
unsafe fn get_exe_path_for_hwnd(hwnd: HWND) -> Option<String> {
    let mut pid: u32 = 0;
    GetWindowThreadProcessId(hwnd, &mut pid);
    if pid == 0 {
        return None;
    }
    let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
    if handle.is_null() {
        return None;
    }
    let mut buf = [0u16; 1024];
    let mut len = buf.len() as u32;
    let ok = QueryFullProcessImageNameW(handle, 0, buf.as_mut_ptr(), &mut len);
    CloseHandle(handle);
    if ok != 0 && len > 0 {
        Some(String::from_utf16_lossy(&buf[..len as usize]))
    } else {
        None
    }
}

/// Starts a background Windows `SetWinEventHook(EVENT_SYSTEM_FOREGROUND)` thread.
/// Emits the full executable path of each newly focused window without polling CPU.
pub fn spawn_foreground_watcher(tx: Sender<String>) {
    *WATCHER_TX.lock().unwrap() = Some(tx);

    #[cfg(windows)]
    std::thread::spawn(move || unsafe {
        let hook = SetWinEventHook(
            EVENT_SYSTEM_FOREGROUND,
            EVENT_SYSTEM_FOREGROUND,
            std::ptr::null_mut(),
            Some(win_event_proc),
            0,
            0,
            WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
        );
        if hook.is_null() {
            log::warn!("Не удалось установить SetWinEventHook для отслеживания активных окон.");
            return;
        }
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        UnhookWinEvent(hook);
    });
}
