pub mod tray;

use crate::config::{
    AppConfig, ButtonAction, ButtonId, MacroMouseButton, MouseAction, OnboardSlotInfo, Profile,
};
use crate::hidpp::{
    open_or_virtual, BatteryInfo, ChargingStatus, DeviceButtonEvent, DeviceInfo, DeviceLiveEvent,
    G703Device, HidppG703,
};
use crate::input::mouse_hook::{self, HookMouseEvent};
use crate::input::{self, HeldGShiftTracker};
use crate::integrations;
use crate::lua_engine::{LuaLogEntry, LuaRuntime};
use crate::macros::MacroEngine;
use crate::watcher;
use chrono::Local;
use crossbeam_channel::{unbounded, Receiver, Sender};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const MAX_LIVE_FEED: usize = 16;

#[derive(Debug, Clone)]
pub struct RuntimeSnapshot {
    pub device_info: DeviceInfo,
    pub battery: BatteryInfo,
    pub active_profile_id: String,
    pub active_dpi: u16,
    pub hardware_dpi: u16,
    pub report_rate_hz: u16,
    pub onboard_mode: bool,
    pub gshift_active: bool,
    pub dpi_shift_active: bool,
    /// Real-time pressed state of physical buttons G1..G6 streamed from mouse / hook.
    pub live_buttons_pressed: [bool; 6],
    /// Monotonic count of live telemetry/button packets received from the mouse.
    pub live_packet_count: u64,
    /// Last live sync timestamp string (`HH:MM:SS`).
    pub last_live_sync: String,
    /// Recent live button / hardware event feed for real-time visibility.
    pub live_events_feed: Vec<String>,
    /// True if Logitech G HUB agent is detected running on the system (informational only; HeroTune is 100% independent).
    pub ghub_running: bool,
    pub last_foreground_exe: Option<String>,
    pub low_battery_warning_active: bool,
    pub status_message: String,
    pub onboard_slots: BTreeMap<u8, OnboardSlotInfo>,
}

pub enum DaemonCommand {
    /// Replaces full AppConfig, saves to disk, and applies active profile to mouse.
    UpdateConfig(AppConfig),
    /// Switches active profile immediately.
    SelectProfile(String),
    /// Immediately pushes a DPI value to the sensor (used by DPI slider & DPI Tester).
    SetImmediateDpi(u16),
    /// Immediately sets report rate (125/250/500/1000 Hz).
    SetImmediateReportRate(u16),
    /// Toggles Software vs On-Board Memory Mode on the device.
    SetOnboardMode(bool),
    /// Reads all 5 onboard slots from device.
    RefreshOnboardSlots,
    /// Writes a software profile to a hardware slot (1..=5).
    WriteOnboardSlot { slot: u8, profile_id: String },
    /// Flashes a profile into a hardware slot (1..=5), verifies CRC16 read-back,
    /// switches the G703 into On-Board Memory Mode (`0x8100 = 0x01`), and activates that slot!
    FlashAndActivateSlot { slot: u8, profile_id: String },
    /// Resets a hardware slot (1..=5) to factory defaults.
    ResetOnboardSlot { slot: u8 },
    /// Attempts to reconnect to physical Logitech G703 hardware.
    ReconnectHardware,
    /// Simulates a button press/release (useful in Demo mode or testing).
    SimulateButton { button: ButtonId, pressed: bool },
    /// Tests a Lua script immediately.
    TestLuaScript { name: String, source: String },
    /// Clears Lua output console logs.
    ClearLuaLogs,
    /// Reloads active profile Lua scripts.
    ReloadLuaScripts,
    /// Stops all currently running macros.
    StopAllMacros,
}

#[derive(Clone)]
pub struct DaemonHandle {
    pub cmd_tx: Sender<DaemonCommand>,
    pub state: Arc<Mutex<RuntimeSnapshot>>,
    pub config: Arc<Mutex<AppConfig>>,
    lua: Arc<LuaRuntime>,
}

impl DaemonHandle {
    pub fn snapshot(&self) -> RuntimeSnapshot {
        self.state.lock().unwrap().clone()
    }

    pub fn config_clone(&self) -> AppConfig {
        self.config.lock().unwrap().clone()
    }

    pub fn send(&self, cmd: DaemonCommand) {
        let _ = self.cmd_tx.send(cmd);
    }

    pub fn lua_logs(&self) -> Vec<LuaLogEntry> {
        self.lua.logs_snapshot()
    }
}

pub fn start_daemon(config_path: PathBuf) -> DaemonHandle {
    let mut initial_cfg = AppConfig::load_or_default(&config_path);
    let initial_profile_id = initial_cfg.global.persistent_profile_id.clone();
    let initial_profile = initial_cfg
        .profile_by_id(&initial_profile_id)
        .cloned()
        .unwrap_or_else(Profile::desktop_default);

    let mut device: Box<dyn G703Device> = open_or_virtual();
    let dev_info = device.info();
    let battery = device.read_battery().unwrap_or(BatteryInfo {
        percent: 100,
        voltage_mv: None,
        status: ChargingStatus::Unknown,
    });
    let hw_dpi = device
        .get_dpi()
        .map(|(cur, _)| cur)
        .unwrap_or(initial_profile.sensor.active_dpi);
    let hw_rate = device
        .get_report_rate()
        .unwrap_or(initial_profile.sensor.report_rate_hz);

    // Enable live MouseButtonSpy (0x8110) directly on G703 HERO!
    let _ = device.set_button_spy(true);

    // Apply initial mode & profile to hardware independently of G HUB
    if !initial_cfg.global.onboard_memory_mode {
        let _ = device.set_onboard_mode(false);
        let _ = device.set_dpi(initial_profile.sensor.active_dpi);
        let _ = device.set_report_rate(initial_profile.sensor.report_rate_hz);
    } else {
        let _ = device.set_onboard_mode(true);
    }

    // Read real onboard slots from hardware if physical mouse is attached
    if !device.is_virtual() {
        for s in 1..=5 {
            if let Ok(Some(slot_info)) = device.read_onboard_slot(s) {
                initial_cfg.onboard_slots.insert(s, slot_info);
            }
        }
    }

    let snapshot = RuntimeSnapshot {
        device_info: dev_info,
        battery,
        active_profile_id: initial_profile.id.clone(),
        active_dpi: initial_profile.sensor.active_dpi,
        hardware_dpi: hw_dpi,
        report_rate_hz: hw_rate,
        onboard_mode: initial_cfg.global.onboard_memory_mode,
        gshift_active: false,
        dpi_shift_active: false,
        live_buttons_pressed: [false; 6],
        live_packet_count: 0,
        last_live_sync: Local::now().format("%H:%M:%S").to_string(),
        live_events_feed: Vec::new(),
        ghub_running: detect_ghub_running(),
        last_foreground_exe: None,
        low_battery_warning_active: false,
        status_message: if device.is_virtual() {
            "Демо-режим (ожидание подключения G703)".to_string()
        } else {
            "Подключено к Logitech G703 HERO — прямой обмен HID++ 2.0 активен".to_string()
        },
        onboard_slots: initial_cfg.onboard_slots.clone(),
    };

    let state = Arc::new(Mutex::new(snapshot));
    let shared_cfg = Arc::new(Mutex::new(initial_cfg.clone()));
    let lua = Arc::new(LuaRuntime::new());
    let (cmd_tx, cmd_rx) = unbounded::<DaemonCommand>();

    // Start foreground window watcher (SetWinEventHook)
    let (fg_tx, fg_rx) = unbounded::<String>();
    watcher::spawn_foreground_watcher(fg_tx);

    // Start Windows low-level mouse button interceptor (WH_MOUSE_LL) for 100% reliable G1..G5 remapping
    let (hook_tx, hook_rx) = unbounded::<HookMouseEvent>();
    mouse_hook::spawn_mouse_hook(hook_tx);

    let handle = DaemonHandle {
        cmd_tx,
        state: Arc::clone(&state),
        config: Arc::clone(&shared_cfg),
        lua: Arc::clone(&lua),
    };

    lua.load_scripts(initial_profile.lua_scripts.clone());
    lua.dispatch_event("PROFILE_ACTIVATED", 0);

    std::thread::spawn(move || {
        daemon_loop(
            device,
            initial_cfg,
            config_path,
            cmd_rx,
            fg_rx,
            hook_rx,
            state,
            shared_cfg,
            lua,
        );
    });

    handle
}

#[allow(clippy::too_many_arguments)]
fn daemon_loop(
    mut device: Box<dyn G703Device>,
    mut cfg: AppConfig,
    config_path: PathBuf,
    cmd_rx: Receiver<DaemonCommand>,
    fg_rx: Receiver<String>,
    hook_rx: Receiver<HookMouseEvent>,
    state: Arc<Mutex<RuntimeSnapshot>>,
    shared_cfg: Arc<Mutex<AppConfig>>,
    lua: Arc<LuaRuntime>,
) {
    let macro_engine = MacroEngine::new();
    let mut gshift_tracker = HeldGShiftTracker::default();
    let mut active_profile_id = cfg.global.persistent_profile_id.clone();
    let mut gshift_active = false;
    let mut dpi_shift_active = false;
    let mut pre_shift_dpi: Option<u16> = None;
    let mut pressed_actions: HashMap<ButtonId, (ButtonAction, bool)> = HashMap::new();
    let mut feed_buf: VecDeque<String> = VecDeque::with_capacity(MAX_LIVE_FEED);

    let mut last_telemetry_poll = Instant::now();
    let mut last_reconnect_try = Instant::now();
    let mut last_ghub_check = Instant::now();
    let mut low_battery_notified = false;

    sync_button_interception(device.as_mut(), &cfg, &active_profile_id, gshift_active);

    loop {
        // 1. Drain commands from UI / tray
        while let Ok(cmd) = cmd_rx.try_recv() {
            match cmd {
                DaemonCommand::UpdateConfig(mut new_cfg) => {
                    new_cfg.sanitize();
                    if let Err(e) = new_cfg.save(&config_path) {
                        set_status(&state, format!("Ошибка сохранения: {}", e));
                    }
                    let old_onboard = cfg.global.onboard_memory_mode;
                    cfg = new_cfg.clone();
                    *shared_cfg.lock().unwrap() = new_cfg;

                    if !cfg.profiles.iter().any(|p| p.id == active_profile_id) {
                        active_profile_id = cfg.global.persistent_profile_id.clone();
                    }
                    if !cfg.global.auto_profile_switching {
                        active_profile_id = cfg.global.persistent_profile_id.clone();
                    }

                    if old_onboard != cfg.global.onboard_memory_mode {
                        let _ = device.set_onboard_mode(cfg.global.onboard_memory_mode);
                    }

                    if !cfg.global.onboard_memory_mode {
                        apply_active_profile_to_device(
                            device.as_mut(),
                            &cfg,
                            &active_profile_id,
                            gshift_active,
                            &state,
                        );
                    } else {
                        // In On-Board Memory Mode: automatically flash changes directly into G703 Slot 1!
                        mouse_hook::update_intercept_mask(false, 0);
                        if let Some((profile_name, slot_info, gshift_layer, active_dpi)) =
                            cfg.profile_by_id(&active_profile_id).map(|p| {
                                (
                                    p.name.clone(),
                                    OnboardSlotInfo::from_profile(1, p),
                                    p.buttons.g_shift.clone(),
                                    p.sensor.active_dpi,
                                )
                            })
                        {
                            let swap = cfg.global.swap_primary_buttons;
                            match device.flash_onboard_slot(1, &slot_info, Some(&gshift_layer), swap)
                            {
                                Ok(()) => {
                                    let _ = device.set_onboard_mode(true);
                                    let _ = device.set_current_onboard_profile(1);
                                    let _ = device.set_dpi(active_dpi);
                                    let _ = device.set_button_spy(true);
                                    cfg.onboard_slots.insert(1, slot_info.clone());
                                    let _ = cfg.save(&config_path);
                                    *shared_cfg.lock().unwrap() = cfg.clone();

                                    let mut st = state.lock().unwrap();
                                    st.onboard_mode = true;
                                    st.active_profile_id = active_profile_id.clone();
                                    st.active_dpi = active_dpi;
                                    st.hardware_dpi = active_dpi;
                                    st.report_rate_hz = slot_info.report_rate_hz;
                                    st.onboard_slots.insert(1, slot_info);
                                    st.status_message = format!(
                                        "✓ Изменения прошиты в память G703 (Слот 1, «{}»)",
                                        profile_name
                                    );
                                }
                                Err(e) => {
                                    let msg = format!("Ошибка авто-прошивки: {}", e);
                                    set_status(&state, msg.clone());
                                    push_live_feed(&state, &mut feed_buf, msg);
                                }
                            }
                        }
                    }
                }
                DaemonCommand::SelectProfile(pid) => {
                    if cfg.profile_by_id(&pid).is_some() && pid != active_profile_id {
                        switch_profile(
                            device.as_mut(),
                            &cfg,
                            &mut active_profile_id,
                            pid,
                            &state,
                            &lua,
                            &macro_engine,
                            &mut gshift_tracker,
                            &mut gshift_active,
                            &mut dpi_shift_active,
                            &mut pre_shift_dpi,
                        );
                    }
                }
                DaemonCommand::SetImmediateDpi(dpi) => match device.set_dpi(dpi) {
                    Ok(()) => {
                        let mut st = state.lock().unwrap();
                        st.active_dpi = dpi;
                        st.hardware_dpi = dpi;
                        st.status_message = format!("DPI установлен на сенсоре: {}", dpi);
                    }
                    Err(e) => set_status(&state, format!("Ошибка DPI: {}", e)),
                },
                DaemonCommand::SetImmediateReportRate(hz) => match device.set_report_rate(hz) {
                    Ok(()) => {
                        let mut st = state.lock().unwrap();
                        st.report_rate_hz = hz;
                        st.status_message = format!("Частота опроса: {} Гц", hz);
                    }
                    Err(e) => set_status(&state, format!("Ошибка Report Rate: {}", e)),
                },
                DaemonCommand::SetOnboardMode(enabled) => match device.set_onboard_mode(enabled) {
                    Ok(()) => {
                        cfg.global.onboard_memory_mode = enabled;
                        let _ = cfg.save(&config_path);
                        *shared_cfg.lock().unwrap() = cfg.clone();
                        let mut st = state.lock().unwrap();
                        st.onboard_mode = enabled;
                        st.status_message = if enabled {
                            "Включён режим встроенной памяти (мышь автономна)".to_string()
                        } else {
                            "Включён программный режим HeroTune".to_string()
                        };
                        drop(st);
                        if !enabled {
                            let _ = device.set_button_spy(true);
                            apply_active_profile_to_device(
                                device.as_mut(),
                                &cfg,
                                &active_profile_id,
                                gshift_active,
                                &state,
                            );
                        } else {
                            mouse_hook::update_intercept_mask(false, 0);
                        }
                    }
                    Err(e) => set_status(&state, format!("Ошибка смены режима: {}", e)),
                },
                DaemonCommand::RefreshOnboardSlots => {
                    let mut slots = cfg.onboard_slots.clone();
                    for s in 1..=5 {
                        if let Ok(Some(info)) = device.read_onboard_slot(s) {
                            slots.insert(s, info);
                        }
                    }
                    cfg.onboard_slots = slots.clone();
                    let _ = cfg.save(&config_path);
                    *shared_cfg.lock().unwrap() = cfg.clone();
                    let mut st = state.lock().unwrap();
                    st.onboard_slots = slots;
                    st.status_message = "Слоты встроенной памяти считаны с мыши".to_string();
                }
                DaemonCommand::WriteOnboardSlot { slot, profile_id } => {
                    if let Some((profile_name, slot_info, gshift_layer)) =
                        cfg.profile_by_id(&profile_id).map(|p| {
                            (
                                p.name.clone(),
                                OnboardSlotInfo::from_profile(slot, p),
                                p.buttons.g_shift.clone(),
                            )
                        })
                    {
                        let swap = cfg.global.swap_primary_buttons;
                        match device.flash_onboard_slot(slot, &slot_info, Some(&gshift_layer), swap)
                        {
                            Ok(()) => {
                                cfg.onboard_slots.insert(slot, slot_info.clone());
                                let _ = cfg.save(&config_path);
                                *shared_cfg.lock().unwrap() = cfg.clone();
                                let mut st = state.lock().unwrap();
                                st.onboard_slots.insert(slot, slot_info);
                                st.status_message = format!(
                                    "✓ Профиль «{}» прошит и проверен в памяти G703 (Слот {})",
                                    profile_name, slot
                                );
                                drop(st);
                                push_live_feed(
                                    &state,
                                    &mut feed_buf,
                                    format!("ПРОШИТО в Слот {} (CRC OK): «{}»", slot, profile_name),
                                );
                            }
                            Err(e) => {
                                let msg = format!("Ошибка прошивки слота {}: {}", slot, e);
                                set_status(&state, msg.clone());
                                push_live_feed(&state, &mut feed_buf, msg);
                            }
                        }
                    }
                }
                DaemonCommand::FlashAndActivateSlot { slot, profile_id } => {
                    if let Some((profile_name, slot_info, gshift_layer, active_dpi)) =
                        cfg.profile_by_id(&profile_id).map(|p| {
                            (
                                p.name.clone(),
                                OnboardSlotInfo::from_profile(slot, p),
                                p.buttons.g_shift.clone(),
                                p.sensor.active_dpi,
                            )
                        })
                    {
                        let swap = cfg.global.swap_primary_buttons;
                        match device.flash_onboard_slot(slot, &slot_info, Some(&gshift_layer), swap)
                        {
                            Ok(()) => {
                                // Switch mouse to On-Board Memory Mode and activate the freshly flashed slot!
                                let _ = device.set_onboard_mode(true);
                                let _ = device.set_current_onboard_profile(slot);
                                let _ = device.set_dpi(active_dpi);
                                // Keep MouseButtonSpy active so live button telemetry still works!
                                let _ = device.set_button_spy(true);

                                cfg.global.onboard_memory_mode = true;
                                cfg.onboard_slots.insert(slot, slot_info.clone());
                                let _ = cfg.save(&config_path);
                                *shared_cfg.lock().unwrap() = cfg.clone();

                                // Disable software WH_MOUSE_LL interception so hardware executes the flashed bindings directly!
                                mouse_hook::update_intercept_mask(false, 0);

                                let mut st = state.lock().unwrap();
                                st.onboard_mode = true;
                                st.active_dpi = active_dpi;
                                st.hardware_dpi = active_dpi;
                                st.report_rate_hz = slot_info.report_rate_hz;
                                st.onboard_slots.insert(slot, slot_info);
                                st.status_message = format!(
                                    "✓ Профиль «{}» ПРОШИТ в мышь (Слот {}) и активирован!",
                                    profile_name, slot
                                );
                                drop(st);
                                push_live_feed(
                                    &state,
                                    &mut feed_buf,
                                    format!(
                                        "⚡ ПРОШИТО И АКТИВИРОВАНО в мыши (Слот {}, CRC OK): «{}»",
                                        slot, profile_name
                                    ),
                                );
                            }
                            Err(e) => {
                                let msg = format!("Ошибка прошивки мыши (Слот {}): {}", slot, e);
                                set_status(&state, msg.clone());
                                push_live_feed(&state, &mut feed_buf, msg);
                            }
                        }
                    }
                }
                DaemonCommand::ResetOnboardSlot { slot } => {
                    let factory = OnboardSlotInfo::factory_default(slot);
                    match device.flash_onboard_slot(slot, &factory, None, false) {
                        Ok(()) => {
                            cfg.onboard_slots.insert(slot, factory.clone());
                            let _ = cfg.save(&config_path);
                            *shared_cfg.lock().unwrap() = cfg.clone();
                            let mut st = state.lock().unwrap();
                            st.onboard_slots.insert(slot, factory);
                            st.status_message =
                                format!("Слот {} сброшен и прошит заводскими настройками", slot);
                        }
                        Err(e) => set_status(&state, format!("Ошибка сброса слота: {}", e)),
                    }
                }
                DaemonCommand::ReconnectHardware => {
                    try_connect_physical(
                        &mut device,
                        &mut cfg,
                        &active_profile_id,
                        gshift_active,
                        &state,
                        &shared_cfg,
                        &mut feed_buf,
                        true,
                    );
                }
                DaemonCommand::SimulateButton { button, pressed } => {
                    let ev = if pressed {
                        DeviceButtonEvent::Pressed(button)
                    } else {
                        DeviceButtonEvent::Released(button)
                    };
                    update_live_button_state(&state, ev);
                    handle_button_event(
                        ev,
                        device.as_mut(),
                        &mut cfg,
                        &active_profile_id,
                        &state,
                        &lua,
                        &macro_engine,
                        &mut gshift_tracker,
                        &mut gshift_active,
                        &mut dpi_shift_active,
                        &mut pre_shift_dpi,
                        &mut pressed_actions,
                        &mut feed_buf,
                    );
                }
                DaemonCommand::TestLuaScript { name, source } => {
                    lua.run_test_script(name, source);
                }
                DaemonCommand::ClearLuaLogs => {
                    lua.clear_logs();
                }
                DaemonCommand::ReloadLuaScripts => {
                    if let Some(profile) = cfg.profile_by_id(&active_profile_id) {
                        lua.load_scripts(profile.lua_scripts.clone());
                        lua.dispatch_event("PROFILE_ACTIVATED", 0);
                        set_status(&state, "Lua-скрипты перезагружены".to_string());
                    }
                }
                DaemonCommand::StopAllMacros => {
                    macro_engine.stop_all();
                    set_status(&state, "Все активные макросы остановлены".to_string());
                }
            }
        }

        // 2. Drain Windows WH_MOUSE_LL events (G1..G5 — instant, 100% independent of G HUB!)
        while let Ok(hook_ev) = hook_rx.try_recv() {
            update_live_button_state(&state, hook_ev.event);

            if hook_ev.intercepted {
                handle_button_event(
                    hook_ev.event,
                    device.as_mut(),
                    &mut cfg,
                    &active_profile_id,
                    &state,
                    &lua,
                    &macro_engine,
                    &mut gshift_tracker,
                    &mut gshift_active,
                    &mut dpi_shift_active,
                    &mut pre_shift_dpi,
                    &mut pressed_actions,
                    &mut feed_buf,
                );
            } else {
                // Native pass-through button still notifies Lua OnEvent & live feed
                match hook_ev.event {
                    DeviceButtonEvent::Pressed(btn) => {
                        lua.dispatch_event("MOUSE_BUTTON_PRESSED", btn.lua_index() as i64);
                    }
                    DeviceButtonEvent::Released(btn) => {
                        lua.dispatch_event("MOUSE_BUTTON_RELEASED", btn.lua_index() as i64);
                    }
                }
            }
        }

        // 3. Check active window changes for auto profile switching
        while let Ok(exe_path) = fg_rx.try_recv() {
            state.lock().unwrap().last_foreground_exe = Some(exe_path.clone());
            if cfg.global.auto_profile_switching && !cfg.global.onboard_memory_mode {
                let target_id = cfg
                    .profiles
                    .iter()
                    .find(|p| p.matches_executable(&exe_path))
                    .map(|p| p.id.clone())
                    .unwrap_or_else(|| "desktop-default".to_string());

                if target_id != active_profile_id && cfg.profile_by_id(&target_id).is_some() {
                    switch_profile(
                        device.as_mut(),
                        &cfg,
                        &mut active_profile_id,
                        target_id,
                        &state,
                        &lua,
                        &macro_engine,
                        &mut gshift_tracker,
                        &mut gshift_active,
                        &mut dpi_shift_active,
                        &mut pre_shift_dpi,
                    );
                }
            }
        }

        // 4. Poll real-time HID++ 2.0 live stream (0x8110 MouseButtonSpy for G6 + live telemetry)
        let live_events = device.poll_live_events(8);
        for live_ev in live_events {
            {
                let mut st = state.lock().unwrap();
                st.live_packet_count = st.live_packet_count.saturating_add(1);
                st.last_live_sync = Local::now().format("%H:%M:%S").to_string();
            }
            match live_ev {
                DeviceLiveEvent::Button { event, from_spy } => {
                    update_live_button_state(&state, event);
                    let btn = match event {
                        DeviceButtonEvent::Pressed(b) | DeviceButtonEvent::Released(b) => b,
                    };
                    // In Software Mode:
                    // - If event came from `0x8110` spy: G1..G5 are handled by WH_MOUSE_LL (to prevent
                    //   double firing), while G6 (DPI button behind wheel, invisible to WH_MOUSE_LL)
                    //   is executed directly here!
                    // - If event came from `0x1B04` divert (!from_spy): execute all diverted buttons!
                    if !cfg.global.onboard_memory_mode && (!from_spy || btn == ButtonId::G6) {
                        handle_button_event(
                            event,
                            device.as_mut(),
                            &mut cfg,
                            &active_profile_id,
                            &state,
                            &lua,
                            &macro_engine,
                            &mut gshift_tracker,
                            &mut gshift_active,
                            &mut dpi_shift_active,
                            &mut pre_shift_dpi,
                            &mut pressed_actions,
                            &mut feed_buf,
                        );
                    }
                }
                DeviceLiveEvent::Battery(bat) => {
                    process_battery_update(bat, &cfg, &state, &mut low_battery_notified);
                    push_live_feed(
                        &state,
                        &mut feed_buf,
                        format!(
                            "Батарея: {}%{}",
                            bat.percent,
                            bat.voltage_mv
                                .map(|v| format!(" ({} мВ)", v))
                                .unwrap_or_default()
                        ),
                    );
                }
                DeviceLiveEvent::WirelessReconnected => {
                    // Mouse woke up from sleep — re-enable spy & re-apply software settings!
                    let _ = device.set_button_spy(true);
                    if !cfg.global.onboard_memory_mode {
                        let _ = device.set_onboard_mode(false);
                        apply_active_profile_to_device(
                            device.as_mut(),
                            &cfg,
                            &active_profile_id,
                            gshift_active,
                            &state,
                        );
                    }
                    push_live_feed(
                        &state,
                        &mut feed_buf,
                        "Мышь проснулась / переподключена по LIGHTSPEED".to_string(),
                    );
                }
                DeviceLiveEvent::DpiChanged(dpi) => {
                    let mut st = state.lock().unwrap();
                    st.hardware_dpi = dpi;
                    st.active_dpi = dpi;
                    drop(st);
                    push_live_feed(&state, &mut feed_buf, format!("Сенсор DPI: {}", dpi));
                }
            }
        }

        // 5. Auto-reconnect if currently in Virtual Demo mode (every 4 seconds)
        if device.is_virtual() && last_reconnect_try.elapsed() >= Duration::from_secs(4) {
            last_reconnect_try = Instant::now();
            try_connect_physical(
                &mut device,
                &mut cfg,
                &active_profile_id,
                gshift_active,
                &state,
                &shared_cfg,
                &mut feed_buf,
                false,
            );
        }

        // 6. Live real-time hardware telemetry sync every 3 seconds (battery, live DPI, live report rate, onboard mode)
        if !device.is_virtual() && last_telemetry_poll.elapsed() >= Duration::from_secs(3) {
            last_telemetry_poll = Instant::now();

            let mut any_ok = false;
            if let Ok(bat) = device.read_battery() {
                any_ok = true;
                process_battery_update(bat, &cfg, &state, &mut low_battery_notified);
            }
            if let Ok((cur_dpi, _)) = device.get_dpi() {
                any_ok = true;
                let mut st = state.lock().unwrap();
                st.hardware_dpi = cur_dpi;
                if cfg.global.onboard_memory_mode {
                    st.active_dpi = cur_dpi;
                }
            }
            if let Ok(rate) = device.get_report_rate() {
                any_ok = true;
                state.lock().unwrap().report_rate_hz = rate;
            }
            if let Ok(ob_mode) = device.get_onboard_mode() {
                any_ok = true;
                // Keep G703 synchronized with HeroTune mode independently of G HUB
                if !cfg.global.onboard_memory_mode && ob_mode {
                    let _ = device.set_onboard_mode(false);
                    let _ = device.set_button_spy(true);
                }
            }

            if any_ok {
                let mut st = state.lock().unwrap();
                st.live_packet_count = st.live_packet_count.saturating_add(1);
                st.last_live_sync = Local::now().format("%H:%M:%S").to_string();
            }
        }

        // 7. Periodically check G HUB presence (every 10s, lightweight)
        if last_ghub_check.elapsed() >= Duration::from_secs(10) {
            last_ghub_check = Instant::now();
            state.lock().unwrap().ghub_running = detect_ghub_running();
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn try_connect_physical(
    device: &mut Box<dyn G703Device>,
    cfg: &mut AppConfig,
    active_profile_id: &str,
    gshift_active: bool,
    state: &Arc<Mutex<RuntimeSnapshot>>,
    shared_cfg: &Arc<Mutex<AppConfig>>,
    feed_buf: &mut VecDeque<String>,
    report_err: bool,
) {
    match HidppG703::connect() {
        Ok(real) => {
            *device = Box::new(real);
            let _ = device.set_button_spy(true);
            let info = device.info();
            let bat = device.read_battery().unwrap_or(BatteryInfo {
                percent: 100,
                voltage_mv: None,
                status: ChargingStatus::Unknown,
            });
            let hw_dpi = device.get_dpi().map(|(c, _)| c).unwrap_or(1700);
            let hw_rate = device.get_report_rate().unwrap_or(1000);

            for s in 1..=5 {
                if let Ok(Some(slot_info)) = device.read_onboard_slot(s) {
                    cfg.onboard_slots.insert(s, slot_info);
                }
            }
            *shared_cfg.lock().unwrap() = cfg.clone();

            {
                let mut st = state.lock().unwrap();
                st.device_info = info;
                st.battery = bat;
                st.hardware_dpi = hw_dpi;
                st.report_rate_hz = hw_rate;
                st.onboard_slots = cfg.onboard_slots.clone();
                st.last_live_sync = Local::now().format("%H:%M:%S").to_string();
                st.status_message = "Подключена мышь Logitech G703 HERO (HID++ 2.0)".to_string();
            }
            push_live_feed(
                state,
                feed_buf,
                format!(
                    "Подключена G703 HERO: {}% ({} мВ), {} DPI, {} Гц",
                    bat.percent,
                    bat.voltage_mv.unwrap_or(0),
                    hw_dpi,
                    hw_rate
                ),
            );
            if !cfg.global.onboard_memory_mode {
                let _ = device.set_onboard_mode(false);
                apply_active_profile_to_device(
                    device.as_mut(),
                    cfg,
                    active_profile_id,
                    gshift_active,
                    state,
                );
            }
        }
        Err(e) => {
            if report_err {
                set_status(state, format!("Поиск устройства: {}", e));
            }
        }
    }
}

fn process_battery_update(
    bat: BatteryInfo,
    cfg: &AppConfig,
    state: &Arc<Mutex<RuntimeSnapshot>>,
    low_battery_notified: &mut bool,
) {
    let low_cfg = &cfg.global.low_battery_notification;
    let is_low =
        bat.status == ChargingStatus::Discharging && bat.percent <= low_cfg.threshold_percent;

    if is_low && low_cfg.enabled && !*low_battery_notified {
        *low_battery_notified = true;
        send_windows_low_battery_notification(bat.percent);
    } else if bat.percent > low_cfg.threshold_percent.saturating_add(5)
        || bat.status == ChargingStatus::Charging
        || bat.status == ChargingStatus::Full
    {
        *low_battery_notified = false;
    }

    let mut st = state.lock().unwrap();
    st.battery = bat;
    st.low_battery_warning_active = is_low;
}

fn update_live_button_state(state: &Arc<Mutex<RuntimeSnapshot>>, ev: DeviceButtonEvent) {
    let mut st = state.lock().unwrap();
    match ev {
        DeviceButtonEvent::Pressed(btn) => st.live_buttons_pressed[btn as usize] = true,
        DeviceButtonEvent::Released(btn) => st.live_buttons_pressed[btn as usize] = false,
    }
}

fn push_live_feed(
    state: &Arc<Mutex<RuntimeSnapshot>>,
    feed_buf: &mut VecDeque<String>,
    text: String,
) {
    let line = format!("[{}] {}", Local::now().format("%H:%M:%S"), text);
    if feed_buf.len() >= MAX_LIVE_FEED {
        feed_buf.pop_front();
    }
    feed_buf.push_back(line);
    state.lock().unwrap().live_events_feed = feed_buf.iter().cloned().collect();
}

fn set_status(state: &Arc<Mutex<RuntimeSnapshot>>, msg: String) {
    state.lock().unwrap().status_message = msg;
}

#[allow(clippy::too_many_arguments)]
fn switch_profile(
    device: &mut dyn G703Device,
    cfg: &AppConfig,
    active_profile_id: &mut String,
    new_profile_id: String,
    state: &Arc<Mutex<RuntimeSnapshot>>,
    lua: &Arc<LuaRuntime>,
    macro_engine: &MacroEngine,
    gshift_tracker: &mut HeldGShiftTracker,
    gshift_active: &mut bool,
    dpi_shift_active: &mut bool,
    pre_shift_dpi: &mut Option<u16>,
) {
    macro_engine.stop_all();
    gshift_tracker.release_all();
    *gshift_active = false;
    *dpi_shift_active = false;
    *pre_shift_dpi = None;
    lua.dispatch_event("PROFILE_DEACTIVATED", 0);

    *active_profile_id = new_profile_id;
    apply_active_profile_to_device(device, cfg, active_profile_id, false, state);

    if let Some(p) = cfg.profile_by_id(active_profile_id) {
        lua.load_scripts(p.lua_scripts.clone());
        lua.dispatch_event("PROFILE_ACTIVATED", 0);
        set_status(state, format!("Активный профиль: {}", p.name));
    }
}

fn apply_active_profile_to_device(
    device: &mut dyn G703Device,
    cfg: &AppConfig,
    profile_id: &str,
    gshift_active: bool,
    state: &Arc<Mutex<RuntimeSnapshot>>,
) {
    let Some(profile) = cfg.profile_by_id(profile_id) else {
        return;
    };
    let _ = device.set_dpi(profile.sensor.active_dpi);
    let _ = device.set_report_rate(profile.sensor.report_rate_hz);
    sync_button_interception(device, cfg, profile_id, gshift_active);

    let mut st = state.lock().unwrap();
    st.active_profile_id = profile.id.clone();
    st.active_dpi = profile.sensor.active_dpi;
    st.hardware_dpi = profile.sensor.active_dpi;
    st.report_rate_hz = profile.sensor.report_rate_hz;
    st.onboard_mode = cfg.global.onboard_memory_mode;
}

/// Synchronizes BOTH the lock-free `WH_MOUSE_LL` intercept mask (for G1..G5)
/// AND optional HID++ `0x1B04` diverts so remapping works 100% reliably without G HUB.
fn sync_button_interception(
    device: &mut dyn G703Device,
    cfg: &AppConfig,
    profile_id: &str,
    gshift_active: bool,
) {
    if cfg.global.onboard_memory_mode {
        mouse_hook::update_intercept_mask(false, 0);
        return;
    }
    let Some(profile) = cfg.profile_by_id(profile_id) else {
        mouse_hook::update_intercept_mask(false, 0);
        return;
    };

    let swap = cfg.global.swap_primary_buttons;
    let mut hook_mask: u8 = 0;

    for (idx, btn) in ButtonId::ALL.iter().enumerate() {
        let normal = profile.buttons.normal.effective_action(*btn, swap);
        let gshift = profile.buttons.g_shift.effective_action(*btn, swap);
        let effective = if gshift_active && !matches!(gshift, ButtonAction::Inherit) {
            gshift
        } else {
            normal
        };

        let is_plain_native = match (*btn, effective) {
            (
                ButtonId::G1,
                ButtonAction::Mouse {
                    action: MouseAction::LeftClick,
                },
            ) => true,
            (
                ButtonId::G2,
                ButtonAction::Mouse {
                    action: MouseAction::RightClick,
                },
            ) => true,
            (
                ButtonId::G3,
                ButtonAction::Mouse {
                    action: MouseAction::MiddleClick,
                },
            ) => true,
            (
                ButtonId::G4,
                ButtonAction::Mouse {
                    action: MouseAction::Back,
                },
            ) => true,
            (
                ButtonId::G5,
                ButtonAction::Mouse {
                    action: MouseAction::Forward,
                },
            ) => true,
            _ => false,
        };

        // G1..G5: intercept via WH_MOUSE_LL whenever action differs from native Windows default!
        if idx < 5 && !is_plain_native {
            hook_mask |= 1u8 << idx;
        }

        // Also update HID++ 0x1B04 divert if a device supports it
        let _ = device.set_button_divert(*btn, !is_plain_native);
    }

    mouse_hook::update_intercept_mask(true, hook_mask);
}

#[allow(clippy::too_many_arguments)]
fn handle_button_event(
    event: DeviceButtonEvent,
    device: &mut dyn G703Device,
    cfg: &mut AppConfig,
    active_profile_id: &str,
    state: &Arc<Mutex<RuntimeSnapshot>>,
    lua: &Arc<LuaRuntime>,
    macro_engine: &MacroEngine,
    gshift_tracker: &mut HeldGShiftTracker,
    gshift_active: &mut bool,
    dpi_shift_active: &mut bool,
    pre_shift_dpi: &mut Option<u16>,
    pressed_actions: &mut HashMap<ButtonId, (ButtonAction, bool)>,
    feed_buf: &mut VecDeque<String>,
) {
    let swap = cfg.global.swap_primary_buttons;
    let integrations_cfg = cfg.global.integrations.clone();

    match event {
        DeviceButtonEvent::Pressed(btn) => {
            lua.dispatch_event("MOUSE_BUTTON_PRESSED", btn.lua_index() as i64);

            let Some(profile) = cfg.profile_by_id(active_profile_id) else {
                return;
            };

            let normal_action = profile.buttons.normal.effective_action(btn, swap).clone();
            let used_gshift_layer = *gshift_active;
            let resolved_action = if *gshift_active {
                let shifted = profile.buttons.g_shift.effective_action(btn, swap).clone();
                if matches!(shifted, ButtonAction::Inherit) {
                    normal_action
                } else {
                    shifted
                }
            } else {
                normal_action
            };

            let action_label = resolved_action.summary(&profile.macros);
            push_live_feed(
                state,
                feed_buf,
                format!(
                    "{} нажата{} → {}",
                    btn.short_name(),
                    if used_gshift_layer { " [G-Shift]" } else { "" },
                    action_label
                ),
            );

            pressed_actions.insert(btn, (resolved_action.clone(), used_gshift_layer));

            match resolved_action {
                ButtonAction::Mouse { action } => match action {
                    MouseAction::LeftClick => {
                        input::send_mouse_button(MacroMouseButton::Left, true);
                        if used_gshift_layer {
                            gshift_tracker.track_mouse_down(MacroMouseButton::Left);
                        }
                    }
                    MouseAction::RightClick => {
                        input::send_mouse_button(MacroMouseButton::Right, true);
                        if used_gshift_layer {
                            gshift_tracker.track_mouse_down(MacroMouseButton::Right);
                        }
                    }
                    MouseAction::MiddleClick => {
                        input::send_mouse_button(MacroMouseButton::Middle, true);
                        if used_gshift_layer {
                            gshift_tracker.track_mouse_down(MacroMouseButton::Middle);
                        }
                    }
                    MouseAction::Back => {
                        input::send_mouse_button(MacroMouseButton::Back, true);
                        if used_gshift_layer {
                            gshift_tracker.track_mouse_down(MacroMouseButton::Back);
                        }
                    }
                    MouseAction::Forward => {
                        input::send_mouse_button(MacroMouseButton::Forward, true);
                        if used_gshift_layer {
                            gshift_tracker.track_mouse_down(MacroMouseButton::Forward);
                        }
                    }
                    MouseAction::ScrollUp => input::send_mouse_scroll(120),
                    MouseAction::ScrollDown => input::send_mouse_scroll(-120),
                    MouseAction::DpiUp => {
                        if let Some(p) = cfg.profile_by_id_mut(active_profile_id) {
                            let new_dpi = p.sensor.step_dpi_up();
                            let _ = device.set_dpi(new_dpi);
                            let mut st = state.lock().unwrap();
                            st.active_dpi = new_dpi;
                            st.hardware_dpi = new_dpi;
                        }
                    }
                    MouseAction::DpiDown => {
                        if let Some(p) = cfg.profile_by_id_mut(active_profile_id) {
                            let new_dpi = p.sensor.step_dpi_down();
                            let _ = device.set_dpi(new_dpi);
                            let mut st = state.lock().unwrap();
                            st.active_dpi = new_dpi;
                            st.hardware_dpi = new_dpi;
                        }
                    }
                    MouseAction::DpiCycle => {
                        if let Some(p) = cfg.profile_by_id_mut(active_profile_id) {
                            let new_dpi = p.sensor.cycle_dpi();
                            let _ = device.set_dpi(new_dpi);
                            let mut st = state.lock().unwrap();
                            st.active_dpi = new_dpi;
                            st.hardware_dpi = new_dpi;
                        }
                    }
                    MouseAction::DpiDefault => {
                        if let Some(p) = cfg.profile_by_id_mut(active_profile_id) {
                            let new_dpi = p.sensor.reset_to_default_dpi();
                            let _ = device.set_dpi(new_dpi);
                            let mut st = state.lock().unwrap();
                            st.active_dpi = new_dpi;
                            st.hardware_dpi = new_dpi;
                        }
                    }
                    MouseAction::DpiShift => {
                        if let Some(p) = cfg.profile_by_id(active_profile_id) {
                            *pre_shift_dpi = Some(p.sensor.active_dpi);
                            *dpi_shift_active = true;
                            let shift_dpi = p.sensor.shift_dpi;
                            let _ = device.set_dpi(shift_dpi);
                            let mut st = state.lock().unwrap();
                            st.active_dpi = shift_dpi;
                            st.hardware_dpi = shift_dpi;
                            st.dpi_shift_active = true;
                        }
                    }
                    MouseAction::GShift => {
                        *gshift_active = true;
                        state.lock().unwrap().gshift_active = true;
                        sync_button_interception(device, cfg, active_profile_id, true);
                    }
                },
                ButtonAction::Key { code, modifiers } => {
                    input::send_key_combo_down(&modifiers, &code);
                    if used_gshift_layer {
                        for m in &modifiers {
                            gshift_tracker.track_key_down(input::modifier_to_key_name(*m));
                        }
                        gshift_tracker.track_key_down(&code);
                    }
                }
                ButtonAction::System { action, path, args } => {
                    input::execute_system_action(action, path, args);
                }
                ButtonAction::Integration { action } => {
                    integrations::execute_integration(action, integrations_cfg);
                }
                ButtonAction::Macro { macro_id } => {
                    if let Some(m) = cfg
                        .profile_by_id(active_profile_id)
                        .and_then(|p| p.macros.iter().find(|m| m.id == macro_id))
                        .cloned()
                    {
                        macro_engine.on_button_press(m);
                    }
                }
                ButtonAction::Disabled | ButtonAction::Inherit => {}
            }
        }
        DeviceButtonEvent::Released(btn) => {
            lua.dispatch_event("MOUSE_BUTTON_RELEASED", btn.lua_index() as i64);

            let Some((action, used_gshift_layer)) = pressed_actions.remove(&btn) else {
                return;
            };

            match action {
                ButtonAction::Mouse { action } => match action {
                    MouseAction::LeftClick => {
                        input::send_mouse_button(MacroMouseButton::Left, false);
                        if used_gshift_layer {
                            gshift_tracker.track_mouse_up(MacroMouseButton::Left);
                        }
                    }
                    MouseAction::RightClick => {
                        input::send_mouse_button(MacroMouseButton::Right, false);
                        if used_gshift_layer {
                            gshift_tracker.track_mouse_up(MacroMouseButton::Right);
                        }
                    }
                    MouseAction::MiddleClick => {
                        input::send_mouse_button(MacroMouseButton::Middle, false);
                        if used_gshift_layer {
                            gshift_tracker.track_mouse_up(MacroMouseButton::Middle);
                        }
                    }
                    MouseAction::Back => {
                        input::send_mouse_button(MacroMouseButton::Back, false);
                        if used_gshift_layer {
                            gshift_tracker.track_mouse_up(MacroMouseButton::Back);
                        }
                    }
                    MouseAction::Forward => {
                        input::send_mouse_button(MacroMouseButton::Forward, false);
                        if used_gshift_layer {
                            gshift_tracker.track_mouse_up(MacroMouseButton::Forward);
                        }
                    }
                    MouseAction::DpiShift => {
                        *dpi_shift_active = false;
                        if let Some(prev) = pre_shift_dpi.take() {
                            let _ = device.set_dpi(prev);
                            let mut st = state.lock().unwrap();
                            st.active_dpi = prev;
                            st.hardware_dpi = prev;
                            st.dpi_shift_active = false;
                        }
                    }
                    MouseAction::GShift => {
                        *gshift_active = false;
                        gshift_tracker.release_all();
                        state.lock().unwrap().gshift_active = false;
                        sync_button_interception(device, cfg, active_profile_id, false);
                    }
                    _ => {}
                },
                ButtonAction::Key { code, modifiers } => {
                    input::send_key_combo_up(&modifiers, &code);
                    if used_gshift_layer {
                        gshift_tracker.track_key_up(&code);
                        for m in &modifiers {
                            gshift_tracker.track_key_up(input::modifier_to_key_name(*m));
                        }
                    }
                }
                ButtonAction::Macro { macro_id } => {
                    if let Some(m) = cfg
                        .profile_by_id(active_profile_id)
                        .and_then(|p| p.macros.iter().find(|m| m.id == macro_id))
                    {
                        macro_engine.on_button_release(m);
                    }
                }
                _ => {}
            }
        }
    }
}

/// Checks if Logitech G HUB (`lghub_agent.exe`) is running in the background.
/// HeroTune operates 100% independently without G HUB; this is only shown as a helpful status badge.
fn detect_ghub_running() -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        if let Ok(out) = std::process::Command::new("tasklist")
            .args(["/FI", "IMAGENAME eq lghub_agent.exe", "/NH"])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
        {
            let text = String::from_utf8_lossy(&out.stdout);
            return text.to_ascii_lowercase().contains("lghub_agent.exe");
        }
    }
    false
}

/// Displays a native Windows notification banner when mouse battery drops below threshold.
fn send_windows_low_battery_notification(percent: u8) {
    #[cfg(windows)]
    std::thread::spawn(move || {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        let ps = format!(
            r#"[Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType = WindowsRuntime] > $null;
$xml = [Windows.UI.Notifications.ToastNotificationManager]::GetTemplateContent([Windows.UI.Notifications.ToastTemplateType]::ToastText02);
$text = $xml.GetElementsByTagName('text');
$text.Item(0).AppendChild($xml.CreateTextNode('HeroTune — Низкий заряд мыши')) > $null;
$text.Item(1).AppendChild($xml.CreateTextNode('Заряд Logitech G703 HERO: {}%. Подключите зарядный кабель.')) > $null;
$toast = [Windows.UI.Notifications.ToastNotification]::new($xml);
[Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier('HeroTune').Show($toast);"#,
            percent
        );
        let _ = std::process::Command::new("powershell")
            .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", &ps])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn();
    });
}
