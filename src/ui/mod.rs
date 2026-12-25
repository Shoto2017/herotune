pub mod dpi_tester;
pub mod mouse_view;

use crate::config::scanner::{scan_installed_apps, DiscoveredApp};
use crate::config::{
    clamp_dpi, AppConfig, ButtonAction, ButtonId, IntegrationAction, LuaScriptEntry, MacroDef,
    MacroMode, MacroMouseButton, MacroStep, ModifierKey, MouseAction, Profile, SystemAction,
    DPI_MAX, DPI_MIN, DPI_STEP, VALID_REPORT_RATES,
};
use crate::daemon::tray::{TrayAction, TrayController};
use crate::daemon::{DaemonCommand, DaemonHandle, RuntimeSnapshot};
use crate::hidpp::ChargingStatus;
use crate::input::MacroRecorder;
use dpi_tester::DpiTesterState;
use egui::{Color32, FontData, FontDefinitions, FontFamily, Rounding, Stroke, Vec2};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    Buttons,
    Sensor,
    DpiTester,
    Macros,
    Lua,
    Profiles,
    OnboardAndPower,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SequencePhase {
    OnPress,
    WhileHolding,
    OnRelease,
}

pub struct HeroTuneApp {
    daemon: DaemonHandle,
    tray: Option<TrayController>,
    config: AppConfig,
    active_tab: Tab,
    selected_profile_id: String,
    selected_button: ButtonId,
    gshift_layer_view: bool,
    validation_error: Option<String>,

    // Keyboard capture state for button remapping
    capturing_key: bool,

    // DPI Tester state
    dpi_tester: DpiTesterState,

    // Macro editor state
    selected_macro_id: Option<String>,
    macro_recorder: MacroRecorder,
    record_fixed_delay: bool,
    record_fixed_ms: u32,
    sequence_phase: SequencePhase,
    new_step_key: String,
    new_step_text: String,
    new_step_delay: u32,
    new_step_mouse_btn: MacroMouseButton,
    new_step_cmd: String,
    new_step_cmd_args: String,

    // Lua editor state
    selected_lua_id: Option<String>,

    // Profile editor & scanner state
    new_profile_name: String,
    new_exe_input: String,
    scanned_apps: Vec<DiscoveredApp>,
    scanner_opened: bool,

    // Onboard slot flash selector
    slot_source_profile: [String; 5],

    // Tray & lifecycle
    start_minimized: bool,
    minimized_applied: bool,
    allow_close: bool,
    last_tooltip_update: Instant,
}

impl HeroTuneApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        daemon: DaemonHandle,
        start_minimized: bool,
    ) -> Self {
        configure_fonts_and_style(&cc.egui_ctx);

        let config = daemon.config_clone();
        let selected_profile_id = config.global.persistent_profile_id.clone();
        let slot_source_profile = [
            selected_profile_id.clone(),
            selected_profile_id.clone(),
            selected_profile_id.clone(),
            selected_profile_id.clone(),
            selected_profile_id.clone(),
        ];

        let tray = match TrayController::new() {
            Ok(t) => Some(t),
            Err(e) => {
                log::warn!("Системный трей недоступен: {}", e);
                None
            }
        };

        let first_macro = config
            .profile_by_id(&selected_profile_id)
            .and_then(|p| p.macros.first())
            .map(|m| m.id.clone());
        let first_lua = config
            .profile_by_id(&selected_profile_id)
            .and_then(|p| p.lua_scripts.first())
            .map(|s| s.id.clone());

        Self {
            daemon,
            tray,
            config,
            active_tab: Tab::Buttons,
            selected_profile_id,
            selected_button: ButtonId::G1,
            gshift_layer_view: false,
            validation_error: None,
            capturing_key: false,
            dpi_tester: DpiTesterState::default(),
            selected_macro_id: first_macro,
            macro_recorder: MacroRecorder::new(),
            record_fixed_delay: true,
            record_fixed_ms: 50,
            sequence_phase: SequencePhase::OnPress,
            new_step_key: "KeyA".to_string(),
            new_step_text: "Привет!".to_string(),
            new_step_delay: 50,
            new_step_mouse_btn: MacroMouseButton::Left,
            new_step_cmd: "notepad.exe".to_string(),
            new_step_cmd_args: String::new(),
            selected_lua_id: first_lua,
            new_profile_name: String::new(),
            new_exe_input: String::new(),
            scanned_apps: Vec::new(),
            scanner_opened: false,
            slot_source_profile,
            start_minimized,
            minimized_applied: false,
            allow_close: false,
            last_tooltip_update: Instant::now() - Duration::from_secs(60),
        }
    }

    fn commit_config(&mut self) {
        self.config.sanitize();
        self.daemon
            .send(DaemonCommand::UpdateConfig(self.config.clone()));
    }

    fn current_profile(&self) -> Option<&Profile> {
        self.config.profile_by_id(&self.selected_profile_id)
    }

    fn current_profile_mut(&mut self) -> Option<&mut Profile> {
        let id = self.selected_profile_id.clone();
        self.config.profile_by_id_mut(&id)
    }
}

impl eframe::App for HeroTuneApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // Keep UI refreshing live so real-time mouse button presses, battery voltage, and DPI stay instant
        ctx.request_repaint_after(Duration::from_millis(if self.dpi_tester.active {
            16
        } else {
            40
        }));

        if self.start_minimized && !self.minimized_applied {
            self.minimized_applied = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
        }

        // Intercept window close -> minimize to system tray instead of killing daemon
        if ctx.input(|i| i.viewport().close_requested()) && !self.allow_close && self.tray.is_some()
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
        }

        let snap = self.daemon.snapshot();

        // Poll system tray actions
        if let Some(tray) = &self.tray {
            if self.last_tooltip_update.elapsed() >= Duration::from_secs(5) {
                self.last_tooltip_update = Instant::now();
                let est = snap.battery.estimated_hours_remaining(snap.report_rate_hz);
                tray.update_tooltip(&format!(
                    "HeroTune — G703 HERO | Заряд: {}% (~{:.0} ч) | {} DPI | {} Гц",
                    snap.battery.percent, est, snap.active_dpi, snap.report_rate_hz
                ));
            }
            if let Some(action) = tray.poll_action() {
                match action {
                    TrayAction::ShowWindow => {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                    }
                    TrayAction::Quit => {
                        self.allow_close = true;
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                }
            }
        }

        // Top status header
        egui::TopBottomPanel::top("top_header")
            .frame(
                egui::Frame::none()
                    .fill(Color32::from_rgb(18, 22, 31))
                    .inner_margin(egui::Margin::symmetric(14.0, 10.0))
                    .stroke(Stroke::new(1.0_f32, Color32::from_rgb(38, 46, 62))),
            )
            .show(ctx, |ui| {
                self.render_top_bar(ui, &snap);
            });

        // Bottom status footer
        egui::TopBottomPanel::bottom("bottom_footer")
            .frame(
                egui::Frame::none()
                    .fill(Color32::from_rgb(15, 18, 26))
                    .inner_margin(egui::Margin::symmetric(14.0, 6.0))
                    .stroke(Stroke::new(1.0_f32, Color32::from_rgb(34, 41, 56))),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new(&snap.status_message)
                            .small()
                            .color(Color32::from_rgb(150, 165, 190)),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(
                            egui::RichText::new(format!(
                                "● LIVE ({}) • пакетов: {} • FW {} • Сенсор: {} DPI • {} Гц",
                                snap.last_live_sync,
                                snap.live_packet_count,
                                snap.device_info.firmware_version,
                                snap.hardware_dpi,
                                snap.report_rate_hz
                            ))
                            .small()
                            .color(Color32::from_rgb(115, 195, 165)),
                        );
                    });
                });
            });

        // Left navigation rail
        egui::SidePanel::left("nav_panel")
            .resizable(false)
            .exact_width(185.0)
            .frame(
                egui::Frame::none()
                    .fill(Color32::from_rgb(19, 23, 33))
                    .inner_margin(10.0)
                    .stroke(Stroke::new(1.0_f32, Color32::from_rgb(38, 46, 62))),
            )
            .show(ctx, |ui| {
                ui.add_space(4.0);
                let tabs = [
                    (Tab::Buttons, "🖱  Кнопки (G1–G6)"),
                    (Tab::Sensor, "🎯  Сенсор и DPI"),
                    (Tab::DpiTester, "⚡  Тестер DPI"),
                    (Tab::Macros, "⌨  Макросы"),
                    (Tab::Lua, "📜  Lua-скрипты"),
                    (Tab::Profiles, "📂  Профили"),
                    (Tab::OnboardAndPower, "🔋  Память и питание"),
                ];
                for (tab, label) in tabs {
                    let selected = self.active_tab == tab;
                    let btn = egui::Button::new(
                        egui::RichText::new(label)
                            .size(13.5)
                            .color(if selected {
                                Color32::WHITE
                            } else {
                                Color32::from_rgb(185, 196, 214)
                            }),
                    )
                    .min_size(Vec2::new(162.0, 34.0))
                    .fill(if selected {
                        Color32::from_rgb(0, 128, 178)
                    } else {
                        Color32::TRANSPARENT
                    })
                    .rounding(Rounding::same(6.0));

                    if ui.add(btn).clicked() {
                        self.active_tab = tab;
                    }
                    ui.add_space(3.0);
                }

                ui.add_space(16.0);
                ui.separator();
                ui.add_space(6.0);
                ui.label(
                    egui::RichText::new("Профиль редактора:")
                        .small()
                        .color(Color32::from_rgb(130, 145, 170)),
                );
                let current_name = self
                    .current_profile()
                    .map(|p| p.name.clone())
                    .unwrap_or_else(|| "Рабочий стол".to_string());

                egui::ComboBox::from_id_salt("sidebar_profile_select")
                    .width(160.0)
                    .selected_text(current_name)
                    .show_ui(ui, |ui| {
                        let profiles_list: Vec<(String, String)> = self
                            .config
                            .profiles
                            .iter()
                            .map(|p| (p.id.clone(), p.name.clone()))
                            .collect();
                        for (pid, pname) in profiles_list {
                            if ui
                                .selectable_value(&mut self.selected_profile_id, pid.clone(), pname)
                                .clicked()
                            {
                                self.daemon.send(DaemonCommand::SelectProfile(pid.clone()));
                                self.selected_macro_id = self
                                    .config
                                    .profile_by_id(&pid)
                                    .and_then(|p| p.macros.first())
                                    .map(|m| m.id.clone());
                                self.selected_lua_id = self
                                    .config
                                    .profile_by_id(&pid)
                                    .and_then(|p| p.lua_scripts.first())
                                    .map(|s| s.id.clone());
                            }
                        }
                    });

                ui.add_space(8.0);
                if snap.gshift_active {
                    ui.colored_label(Color32::from_rgb(192, 132, 252), "● G-SHIFT АКТИВЕН");
                }
                if snap.dpi_shift_active {
                    ui.colored_label(Color32::from_rgb(56, 189, 248), "● DPI SHIFT АКТИВЕН");
                }
                if snap.low_battery_warning_active {
                    ui.colored_label(
                        Color32::from_rgb(248, 113, 113),
                        format!("⚠ НИЗКИЙ ЗАРЯД ({}%)", snap.battery.percent),
                    );
                }

                ui.with_layout(egui::Layout::bottom_up(egui::Align::LEFT), |ui| {
                    if self.tray.is_some()
                        && ui
                            .small_button("Свернуть в трей")
                            .on_hover_text("Фоновый сервис продолжит работу в системном трее")
                            .clicked()
                    {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
                    }
                });
            });

        // Main content area
        egui::CentralPanel::default()
            .frame(
                egui::Frame::none()
                    .fill(Color32::from_rgb(22, 26, 36))
                    .inner_margin(16.0),
            )
            .show(ctx, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| match self.active_tab {
                    Tab::Buttons => self.render_buttons_tab(ui, ctx, &snap),
                    Tab::Sensor => self.render_sensor_tab(ui),
                    Tab::DpiTester => self.render_dpi_tester_tab(ui, &snap),
                    Tab::Macros => self.render_macros_tab(ui),
                    Tab::Lua => self.render_lua_tab(ui),
                    Tab::Profiles => self.render_profiles_tab(ui, &snap),
                    Tab::OnboardAndPower => self.render_onboard_and_power_tab(ui, &snap),
                });
            });
    }
}

impl HeroTuneApp {
    fn render_top_bar(&mut self, ui: &mut egui::Ui, snap: &RuntimeSnapshot) {
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new("HeroTune")
                    .size(19.0)
                    .strong()
                    .color(Color32::from_rgb(0, 210, 255)),
            );
            ui.label(
                egui::RichText::new("G703 HERO")
                    .size(13.0)
                    .color(Color32::from_rgb(130, 145, 170)),
            );

            ui.separator();

            let is_virtual = matches!(
                snap.device_info.connection,
                crate::hidpp::ConnectionKind::VirtualDemo
            );
            let conn_color = if is_virtual {
                Color32::from_rgb(251, 191, 36)
            } else {
                Color32::from_rgb(74, 222, 128)
            };
            ui.colored_label(
                conn_color,
                format!("● {}", snap.device_info.connection.label_ru()),
            );
            if is_virtual && ui.small_button("🔄 Найти G703").clicked() {
                self.daemon.send(DaemonCommand::ReconnectHardware);
            }

            ui.separator();
            if snap.ghub_running {
                ui.colored_label(
                    Color32::from_rgb(251, 191, 36),
                    "⚠ G HUB запущен",
                )
                .on_hover_text(
                    "HeroTune работает полностью независимо от Logitech G HUB. Закройте G HUB в трее, чтобы он не перезаписывал DPI/режим мыши.",
                );
            } else {
                ui.colored_label(
                    Color32::from_rgb(74, 222, 128),
                    "✓ Без G HUB",
                )
                .on_hover_text("HeroTune управляет Logitech G703 напрямую по HID++ 2.0 без G HUB.");
            }

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                // Battery widget with live voltage in mV
                let est_hours = snap.battery.estimated_hours_remaining(snap.report_rate_hz);
                let bat_color = if snap.battery.percent
                    <= self.config.global.low_battery_notification.threshold_percent
                {
                    Color32::from_rgb(248, 113, 113)
                } else if snap.battery.status == ChargingStatus::Charging {
                    Color32::from_rgb(56, 189, 248)
                } else {
                    Color32::from_rgb(74, 222, 128)
                };
                let mv_str = snap
                    .battery
                    .voltage_mv
                    .map(|v| format!(" ({} мВ)", v))
                    .unwrap_or_default();
                ui.colored_label(
                    bat_color,
                    format!(
                        "🔋 {}%{} • ~{:.0} ч • {}",
                        snap.battery.percent,
                        mv_str,
                        est_hours,
                        snap.battery.status.label_ru()
                    ),
                );

                ui.separator();

                let mode_text = if snap.onboard_mode {
                    "💾 Встроенная память"
                } else {
                    "⚙ Программный режим"
                };
                if ui
                    .small_button(mode_text)
                    .on_hover_text("Нажмите, чтобы перейти в настройки режима памяти")
                    .clicked()
                {
                    self.active_tab = Tab::OnboardAndPower;
                }

                ui.separator();

                let flash_btn = egui::Button::new(
                    egui::RichText::new("⚡ Прошить в мышь")
                        .strong()
                        .color(Color32::WHITE),
                )
                .fill(Color32::from_rgb(22, 163, 74))
                .rounding(Rounding::same(5.0));
                if ui
                    .add(flash_btn)
                    .on_hover_text(
                        "Записывает текущий профиль (кнопки, G-Shift, DPI, Report Rate) напрямую во флеш-память G703 HERO (Слот 1) с CRC-проверкой и активирует его аппаратно",
                    )
                    .clicked()
                {
                    self.config.global.onboard_memory_mode = true;
                    self.daemon.send(DaemonCommand::FlashAndActivateSlot {
                        slot: 1,
                        profile_id: self.selected_profile_id.clone(),
                    });
                }
            });
        });
    }

    fn render_buttons_tab(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, snap: &RuntimeSnapshot) {
        ui.horizontal(|ui| {
            ui.heading("Настройка кнопок (G1–G6)");
            ui.add_space(16.0);

            // Layer toggle (Normal vs G-Shift)
            ui.selectable_value(&mut self.gshift_layer_view, false, "Основной слой");
            ui.selectable_value(&mut self.gshift_layer_view, true, "Слой G-Shift");

            ui.add_space(16.0);

            // Global Left-Handed swap toggle (G1 <-> G2)
            let mut swap = self.config.global.swap_primary_buttons;
            if ui
                .checkbox(&mut swap, "Режим для левшей (ЛКМ ↔ ПКМ)")
                .changed()
            {
                self.config.global.swap_primary_buttons = swap;
                self.commit_config();
            }
        });

        if let Some(err) = &self.validation_error {
            ui.add_space(4.0);
            egui::Frame::none()
                .fill(Color32::from_rgb(65, 22, 26))
                .stroke(Stroke::new(1.0_f32, Color32::from_rgb(239, 68, 68)))
                .rounding(Rounding::same(6.0))
                .inner_margin(8.0)
                .show(ui, |ui| {
                    ui.colored_label(Color32::from_rgb(252, 165, 165), format!("⚠ {}", err));
                });
        }

        ui.add_space(8.0);

        let Some(profile_snapshot) = self.current_profile().cloned() else {
            return;
        };

        let layer_ref = if self.gshift_layer_view {
            &profile_snapshot.buttons.g_shift
        } else {
            &profile_snapshot.buttons.normal
        };

        ui.columns(2, |cols| {
            // Left column: interactive mouse visual + button list
            cols[0].vertical(|ui| {
                if let Some(clicked) = mouse_view::draw_g703_mouse(
                    ui,
                    self.selected_button,
                    layer_ref,
                    &profile_snapshot.macros,
                    self.gshift_layer_view,
                    self.config.global.swap_primary_buttons,
                    snap.live_buttons_pressed,
                ) {
                    self.selected_button = clicked;
                    self.capturing_key = false;
                }

                ui.add_space(6.0);
                for btn in ButtonId::ALL {
                    let is_sel = self.selected_button == btn;
                    let summary = layer_ref.get(btn).summary(&profile_snapshot.macros);
                    if ui
                        .selectable_label(is_sel, format!("{}:  {}", btn.short_name(), summary))
                        .clicked()
                    {
                        self.selected_button = btn;
                        self.capturing_key = false;
                    }
                }
            });

            // Right column: action editor for selected button
            cols[1].vertical(|ui| {
                egui::Frame::none()
                    .fill(Color32::from_rgb(28, 33, 46))
                    .stroke(Stroke::new(1.0_f32, Color32::from_rgb(50, 60, 82)))
                    .rounding(Rounding::same(8.0))
                    .inner_margin(12.0)
                    .show(ui, |ui| {
                        ui.heading(self.selected_button.label_ru());
                        ui.label(
                            egui::RichText::new(if self.gshift_layer_view {
                                "Редактирование действия в слое G-Shift (активен при удержании кнопки G-Shift)"
                            } else {
                                "Редактирование действия в основном слое"
                            })
                            .small()
                            .color(Color32::from_rgb(145, 160, 185)),
                        );
                        ui.add_space(10.0);

                        let mut current_action = layer_ref.get(self.selected_button).clone();
                        let mut changed = false;

                        // Category selector
                        #[derive(PartialEq, Eq, Clone, Copy)]
                        enum Cat {
                            Mouse,
                            Key,
                            System,
                            Integration,
                            Macro,
                            Disabled,
                            Inherit,
                        }

                        let mut cat = match &current_action {
                            ButtonAction::Mouse { .. } => Cat::Mouse,
                            ButtonAction::Key { .. } => Cat::Key,
                            ButtonAction::System { .. } => Cat::System,
                            ButtonAction::Integration { .. } => Cat::Integration,
                            ButtonAction::Macro { .. } => Cat::Macro,
                            ButtonAction::Disabled => Cat::Disabled,
                            ButtonAction::Inherit => Cat::Inherit,
                        };

                        ui.horizontal_wrapped(|ui| {
                            if ui.selectable_value(&mut cat, Cat::Mouse, "Мышь").clicked() {
                                current_action = ButtonAction::Mouse {
                                    action: MouseAction::LeftClick,
                                };
                                changed = true;
                            }
                            if ui.selectable_value(&mut cat, Cat::Key, "Клавиша").clicked() {
                                current_action = ButtonAction::Key {
                                    code: "KeyF".to_string(),
                                    modifiers: Vec::new(),
                                };
                                changed = true;
                            }
                            if ui.selectable_value(&mut cat, Cat::System, "Система").clicked() {
                                current_action = ButtonAction::System {
                                    action: SystemAction::SwitchApps,
                                    path: None,
                                    args: None,
                                };
                                changed = true;
                            }
                            if ui
                                .selectable_value(&mut cat, Cat::Integration, "Интеграция")
                                .clicked()
                            {
                                current_action = ButtonAction::Integration {
                                    action: IntegrationAction::DiscordToggleMute,
                                };
                                changed = true;
                            }
                            if ui.selectable_value(&mut cat, Cat::Macro, "Макрос").clicked() {
                                let mid = profile_snapshot
                                    .macros
                                    .first()
                                    .map(|m| m.id.clone())
                                    .unwrap_or_default();
                                current_action = ButtonAction::Macro { macro_id: mid };
                                changed = true;
                            }
                            if ui
                                .selectable_value(&mut cat, Cat::Disabled, "Отключено")
                                .clicked()
                            {
                                current_action = ButtonAction::Disabled;
                                changed = true;
                            }
                            if self.gshift_layer_view
                                && ui
                                    .selectable_value(&mut cat, Cat::Inherit, "Как в основном")
                                    .clicked()
                            {
                                current_action = ButtonAction::Inherit;
                                changed = true;
                            }
                        });

                        ui.separator();
                        ui.add_space(6.0);

                        match &mut current_action {
                            ButtonAction::Mouse { action } => {
                                ui.label("Команда мыши:");
                                egui::ComboBox::from_id_salt("mouse_action_combo")
                                    .width(280.0)
                                    .selected_text(action.label_ru())
                                    .show_ui(ui, |ui| {
                                        for &opt in &MouseAction::ALL {
                                            if ui
                                                .selectable_value(action, opt, opt.label_ru())
                                                .clicked()
                                            {
                                                changed = true;
                                            }
                                        }
                                    });
                            }
                            ButtonAction::Key { code, modifiers } => {
                                ui.label("Модификаторы:");
                                ui.horizontal(|ui| {
                                    for &m in &ModifierKey::ALL {
                                        let mut active = modifiers.contains(&m);
                                        if ui.checkbox(&mut active, m.label()).changed() {
                                            if active {
                                                if !modifiers.contains(&m) {
                                                    modifiers.push(m);
                                                }
                                            } else {
                                                modifiers.retain(|x| *x != m);
                                            }
                                            changed = true;
                                        }
                                    }
                                });
                                ui.add_space(6.0);
                                ui.horizontal(|ui| {
                                    ui.label("Клавиша:");
                                    if ui
                                        .add(egui::TextEdit::singleline(code).desired_width(140.0))
                                        .changed()
                                    {
                                        changed = true;
                                    }
                                    let btn_lbl = if self.capturing_key {
                                        "Нажмите клавишу..."
                                    } else {
                                        "Захватить клавишу"
                                    };
                                    if ui.button(btn_lbl).clicked() {
                                        self.capturing_key = !self.capturing_key;
                                    }
                                });

                                if self.capturing_key {
                                    if let Some(captured) = capture_egui_key(ctx) {
                                        *code = captured;
                                        self.capturing_key = false;
                                        changed = true;
                                    }
                                }
                            }
                            ButtonAction::System { action, path, args } => {
                                ui.label("Системное действие:");
                                egui::ComboBox::from_id_salt("sys_action_combo")
                                    .width(280.0)
                                    .selected_text(action.label_ru())
                                    .show_ui(ui, |ui| {
                                        for &opt in &SystemAction::ALL {
                                            if ui
                                                .selectable_value(action, opt, opt.label_ru())
                                                .clicked()
                                            {
                                                changed = true;
                                            }
                                        }
                                    });
                                if *action == SystemAction::LaunchApp {
                                    ui.add_space(6.0);
                                    let mut p_str = path.clone().unwrap_or_default();
                                    let mut a_str = args.clone().unwrap_or_default();
                                    ui.horizontal(|ui| {
                                        ui.label("Файл (.exe):");
                                        if ui
                                            .add(
                                                egui::TextEdit::singleline(&mut p_str)
                                                    .desired_width(200.0),
                                            )
                                            .changed()
                                        {
                                            *path = Some(p_str.clone());
                                            changed = true;
                                        }
                                        if ui.button("Обзор...").clicked() {
                                            if let Some(file) = rfd::FileDialog::new()
                                                .add_filter("Executable", &["exe", "bat", "cmd"])
                                                .pick_file()
                                            {
                                                *path = Some(file.to_string_lossy().to_string());
                                                changed = true;
                                            }
                                        }
                                    });
                                    ui.horizontal(|ui| {
                                        ui.label("Аргументы:");
                                        if ui
                                            .add(
                                                egui::TextEdit::singleline(&mut a_str)
                                                    .desired_width(200.0),
                                            )
                                            .changed()
                                        {
                                            *args = if a_str.is_empty() {
                                                None
                                            } else {
                                                Some(a_str)
                                            };
                                            changed = true;
                                        }
                                    });
                                }
                            }
                            ButtonAction::Integration { action } => {
                                ui.label("Действие стороннего приложения:");
                                egui::ComboBox::from_id_salt("integ_action_combo")
                                    .width(280.0)
                                    .selected_text(action.label_ru())
                                    .show_ui(ui, |ui| {
                                        for &opt in &IntegrationAction::ALL {
                                            if ui
                                                .selectable_value(action, opt, opt.label_ru())
                                                .clicked()
                                            {
                                                changed = true;
                                            }
                                        }
                                    });
                                ui.add_space(8.0);
                                ui.collapsing("Настройки OBS WebSocket / Discord", |ui| {
                                    let mut cfg_dirty = false;
                                    ui.horizontal(|ui| {
                                        ui.label("OBS WebSocket URL:");
                                        cfg_dirty |= ui
                                            .text_edit_singleline(
                                                &mut self.config.global.integrations.obs_websocket_url,
                                            )
                                            .changed();
                                    });
                                    ui.horizontal(|ui| {
                                        ui.label("OBS Пароль:");
                                        cfg_dirty |= ui
                                            .add(
                                                egui::TextEdit::singleline(
                                                    &mut self.config.global.integrations.obs_password,
                                                )
                                                .password(true),
                                            )
                                            .changed();
                                    });
                                    ui.horizontal(|ui| {
                                        ui.label("Discord Mute хоткей:");
                                        cfg_dirty |= ui
                                            .text_edit_singleline(
                                                &mut self.config.global.integrations.discord_mute_shortcut,
                                            )
                                            .changed();
                                    });
                                    ui.horizontal(|ui| {
                                        ui.label("Discord Deafen хоткей:");
                                        cfg_dirty |= ui
                                            .text_edit_singleline(
                                                &mut self.config.global.integrations.discord_deafen_shortcut,
                                            )
                                            .changed();
                                    });
                                    if cfg_dirty {
                                        self.commit_config();
                                    }
                                });
                            }
                            ButtonAction::Macro { macro_id } => {
                                if profile_snapshot.macros.is_empty() {
                                    ui.colored_label(
                                        Color32::from_rgb(251, 191, 36),
                                        "В этом профиле пока нет макросов. Создайте их во вкладке «Макросы».",
                                    );
                                } else {
                                    let sel_name = profile_snapshot
                                        .macros
                                        .iter()
                                        .find(|m| m.id == *macro_id)
                                        .map(|m| m.name.as_str())
                                        .unwrap_or("Выберите макрос");
                                    egui::ComboBox::from_id_salt("macro_assign_combo")
                                        .width(260.0)
                                        .selected_text(sel_name)
                                        .show_ui(ui, |ui| {
                                            for m in &profile_snapshot.macros {
                                                if ui
                                                    .selectable_value(
                                                        macro_id,
                                                        m.id.clone(),
                                                        &m.name,
                                                    )
                                                    .clicked()
                                                {
                                                    changed = true;
                                                }
                                            }
                                        });
                                }
                            }
                            ButtonAction::Disabled => {
                                ui.label("Нажатие кнопки полностью игнорируется.");
                            }
                            ButtonAction::Inherit => {
                                ui.label("В слое G-Shift кнопка повторяет действие из основного слоя.");
                            }
                        }

                        if changed {
                            // Validate LMB constraint on normal layer (Spec 2.2)
                            let mut candidate_ok = true;
                            if !self.gshift_layer_view {
                                let mut trial = profile_snapshot.buttons.normal.clone();
                                trial.set(self.selected_button, current_action.clone());
                                if let Err(msg) = trial.validate_has_primary_click() {
                                    self.validation_error = Some(msg);
                                    candidate_ok = false;
                                } else {
                                    self.validation_error = None;
                                }
                            }

                            if candidate_ok {
                                let btn = self.selected_button;
                                let is_gshift = self.gshift_layer_view;
                                if let Some(prof) = self.current_profile_mut() {
                                    if is_gshift {
                                        prof.buttons.g_shift.set(btn, current_action);
                                    } else {
                                        prof.buttons.normal.set(btn, current_action);
                                    }
                                }
                                self.commit_config();
                            }
                        }

                        ui.add_space(12.0);
                        ui.separator();
                        ui.horizontal(|ui| {
                            let flash_btn = egui::Button::new(
                                egui::RichText::new("⚡ Прошить раскладку в память мыши (Слот 1)")
                                    .strong()
                                    .color(Color32::WHITE),
                            )
                            .fill(Color32::from_rgb(22, 163, 74));
                            if ui.add(flash_btn).clicked() {
                                self.config.global.onboard_memory_mode = true;
                                self.daemon.send(DaemonCommand::FlashAndActivateSlot {
                                    slot: 1,
                                    profile_id: self.selected_profile_id.clone(),
                                });
                            }
                            if ui.button("▶ Тест нажатия").clicked() {
                                let btn = self.selected_button;
                                self.daemon.send(DaemonCommand::SimulateButton {
                                    button: btn,
                                    pressed: true,
                                });
                                self.daemon.send(DaemonCommand::SimulateButton {
                                    button: btn,
                                    pressed: false,
                                });
                            }
                        });
                    });

                // Real-time live event monitor panel directly under the button editor
                ui.add_space(10.0);
                egui::Frame::none()
                    .fill(Color32::from_rgb(16, 20, 29))
                    .stroke(Stroke::new(1.0_f32, Color32::from_rgb(42, 52, 70)))
                    .rounding(Rounding::same(8.0))
                    .inner_margin(10.0)
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.colored_label(
                                Color32::from_rgb(74, 222, 128),
                                "● Прямой эфир с мыши",
                            );
                            ui.label(
                                egui::RichText::new(format!(
                                    "Сенсор: {} DPI • {} Гц • {}",
                                    snap.hardware_dpi,
                                    snap.report_rate_hz,
                                    snap.battery
                                        .voltage_mv
                                        .map(|v| format!("{}% ({} мВ)", snap.battery.percent, v))
                                        .unwrap_or_else(|| format!("{}%", snap.battery.percent))
                                ))
                                .small()
                                .color(Color32::from_rgb(145, 165, 190)),
                            );
                        });
                        ui.add_space(4.0);
                        egui::ScrollArea::vertical()
                            .id_salt("live_mouse_feed")
                            .max_height(110.0)
                            .stick_to_bottom(true)
                            .show(ui, |ui| {
                                if snap.live_events_feed.is_empty() {
                                    ui.label(
                                        egui::RichText::new(
                                            "Нажмите любую переназначенную кнопку (например G5 или G6) — события появятся здесь в реальном времени.",
                                        )
                                        .small()
                                        .color(Color32::from_rgb(110, 125, 150)),
                                    );
                                } else {
                                    for line in &snap.live_events_feed {
                                        ui.label(
                                            egui::RichText::new(line)
                                                .monospace()
                                                .size(11.5)
                                                .color(Color32::from_rgb(186, 230, 253)),
                                        );
                                    }
                                }
                            });
                    });
            });
        });
    }

    fn render_sensor_tab(&mut self, ui: &mut egui::Ui) {
        ui.heading("Сенсор HERO 25K — DPI и частота опроса");
        ui.add_space(6.0);

        let Some(mut sensor) = self.current_profile().map(|p| p.sensor.clone()) else {
            return;
        };

        let mut dirty = false;
        let mut push_dpi: Option<u16> = None;
        let mut push_rate: Option<u16> = None;

        // DPI levels panel
        egui::Frame::none()
            .fill(Color32::from_rgb(28, 33, 46))
            .stroke(Stroke::new(1.0_f32, Color32::from_rgb(50, 60, 82)))
            .rounding(Rounding::same(8.0))
            .inner_margin(14.0)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.strong(format!(
                        "Уровни чувствительности DPI ({}/5) — диапазон {}–{} (шаг {})",
                        sensor.dpi_levels.len(),
                        DPI_MIN,
                        DPI_MAX,
                        DPI_STEP
                    ));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add_enabled(
                                sensor.dpi_levels.len() < 5,
                                egui::Button::new("+ Добавить уровень"),
                            )
                            .clicked()
                        {
                            let next = clamp_dpi(
                                sensor
                                    .dpi_levels
                                    .last()
                                    .copied()
                                    .unwrap_or(800)
                                    .saturating_add(400),
                            );
                            sensor.dpi_levels.push(next);
                            dirty = true;
                        }
                    });
                });

                ui.add_space(10.0);

                let mut remove_idx: Option<usize> = None;
                let level_count = sensor.dpi_levels.len();

                for idx in 0..level_count {
                    let mut val = sensor.dpi_levels[idx];
                    let is_active = val == sensor.active_dpi;
                    let is_default = val == sensor.default_dpi;

                    ui.horizontal(|ui| {
                        ui.label(format!("Уровень {}:", idx + 1));

                        let slider_resp = ui.add(
                            egui::Slider::new(&mut val, DPI_MIN..=DPI_MAX)
                                .step_by(DPI_STEP as f64)
                                .show_value(false),
                        );
                        let drag_resp = ui.add(
                            egui::DragValue::new(&mut val)
                                .range(DPI_MIN..=DPI_MAX)
                                .speed(DPI_STEP as f64)
                                .suffix(" DPI"),
                        );

                        if slider_resp.changed() || drag_resp.changed() {
                            let snapped = clamp_dpi(val);
                            let old = sensor.dpi_levels[idx];
                            sensor.dpi_levels[idx] = snapped;
                            if sensor.active_dpi == old {
                                sensor.active_dpi = snapped;
                                push_dpi = Some(snapped);
                            }
                            if sensor.default_dpi == old {
                                sensor.default_dpi = snapped;
                            }
                            dirty = true;
                        }

                        if ui.selectable_label(is_active, "Активный").clicked() {
                            sensor.active_dpi = sensor.dpi_levels[idx];
                            push_dpi = Some(sensor.active_dpi);
                            dirty = true;
                        }
                        if ui.selectable_label(is_default, "По умолчанию").clicked() {
                            sensor.default_dpi = sensor.dpi_levels[idx];
                            dirty = true;
                        }
                        if level_count > 1 && ui.small_button("✕").clicked() {
                            remove_idx = Some(idx);
                        }
                    });
                }

                if let Some(rm) = remove_idx {
                    sensor.dpi_levels.remove(rm);
                    sensor.sanitize();
                    push_dpi = Some(sensor.active_dpi);
                    dirty = true;
                }

                ui.add_space(10.0);
                ui.separator();
                ui.add_space(6.0);

                // DPI Shift setting
                ui.horizontal(|ui| {
                    ui.strong("DPI Shift (при удержании кнопки DPI Shift):");
                    let mut shift = sensor.shift_dpi;
                    let s1 = ui.add(
                        egui::Slider::new(&mut shift, DPI_MIN..=DPI_MAX)
                            .step_by(DPI_STEP as f64)
                            .show_value(false),
                    );
                    let s2 = ui.add(
                        egui::DragValue::new(&mut shift)
                            .range(DPI_MIN..=DPI_MAX)
                            .speed(DPI_STEP as f64)
                            .suffix(" DPI"),
                    );
                    if s1.changed() || s2.changed() {
                        sensor.shift_dpi = clamp_dpi(shift);
                        dirty = true;
                    }
                });
            });

        ui.add_space(14.0);

        // Report Rate panel
        egui::Frame::none()
            .fill(Color32::from_rgb(28, 33, 46))
            .stroke(Stroke::new(1.0_f32, Color32::from_rgb(50, 60, 82)))
            .rounding(Rounding::same(8.0))
            .inner_margin(14.0)
            .show(ui, |ui| {
                ui.strong("Частота опроса USB / LIGHTSPEED (Report Rate)");
                ui.add_space(8.0);

                ui.horizontal(|ui| {
                    for &hz in &VALID_REPORT_RATES {
                        let ms = 1000 / hz;
                        let selected = sensor.report_rate_hz == hz;
                        let btn = egui::Button::new(format!("{} Гц ({} мс)", hz, ms))
                            .min_size(Vec2::new(120.0, 36.0))
                            .fill(if selected {
                                Color32::from_rgb(0, 138, 190)
                            } else {
                                Color32::from_rgb(38, 46, 64)
                            });
                        if ui.add(btn).clicked() && !selected {
                            sensor.report_rate_hz = hz;
                            push_rate = Some(hz);
                            dirty = true;
                        }
                    }
                });

                if sensor.report_rate_hz == 1000 {
                    ui.add_space(8.0);
                    egui::Frame::none()
                        .fill(Color32::from_rgb(58, 44, 18))
                        .stroke(Stroke::new(1.0_f32, Color32::from_rgb(245, 158, 11)))
                        .rounding(Rounding::same(6.0))
                        .inner_margin(8.0)
                        .show(ui, |ui| {
                            ui.colored_label(
                                Color32::from_rgb(253, 224, 71),
                                "⚠ Внимание: при частоте 1000 Гц (1 мс) расход батареи максимальный (~60 ч автономности). Для увеличения времени работы используйте 500 Гц (~78 ч) или 250 Гц (~95 ч).",
                            );
                        });
                }
            });

        if dirty {
            sensor.sanitize();
            if let Some(p) = self.current_profile_mut() {
                p.sensor = sensor;
            }
            self.commit_config();
            if let Some(d) = push_dpi {
                self.daemon.send(DaemonCommand::SetImmediateDpi(d));
            }
            if let Some(r) = push_rate {
                self.daemon.send(DaemonCommand::SetImmediateReportRate(r));
            }
        }
    }

    fn render_dpi_tester_tab(&mut self, ui: &mut egui::Ui, snap: &RuntimeSnapshot) {
        let levels = self
            .current_profile()
            .map(|p| p.sensor.dpi_levels.clone())
            .unwrap_or_else(|| vec![800, 1600, 3200]);

        if let Some(recommended) =
            self.dpi_tester
                .show(ui, &levels, snap.active_dpi, &self.daemon)
        {
            if let Some(p) = self.current_profile_mut() {
                if !p.sensor.dpi_levels.contains(&recommended) && p.sensor.dpi_levels.len() < 5 {
                    p.sensor.dpi_levels.push(recommended);
                }
                p.sensor.active_dpi = recommended;
                p.sensor.default_dpi = recommended;
                p.sensor.sanitize();
            }
            self.commit_config();
            self.daemon.send(DaemonCommand::SetImmediateDpi(recommended));
        }
    }

    fn render_macros_tab(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.heading("Редактор макросов");
            ui.add_space(12.0);
            if ui.button("+ Создать макрос").clicked() {
                let m = MacroDef::new(format!(
                    "Макрос {}",
                    self.current_profile()
                        .map(|p| p.macros.len() + 1)
                        .unwrap_or(1)
                ));
                let mid = m.id.clone();
                if let Some(p) = self.current_profile_mut() {
                    p.macros.push(m);
                }
                self.selected_macro_id = Some(mid);
                self.commit_config();
            }
            if ui.button("⏹ Остановить все макросы").clicked() {
                self.daemon.send(DaemonCommand::StopAllMacros);
            }
        });

        ui.add_space(8.0);

        let macros_list: Vec<(String, String)> = self
            .current_profile()
            .map(|p| {
                p.macros
                    .iter()
                    .map(|m| (m.id.clone(), m.name.clone()))
                    .collect()
            })
            .unwrap_or_default();

        if self.selected_macro_id.is_none() {
            self.selected_macro_id = macros_list.first().map(|(id, _)| id.clone());
        }

        ui.horizontal(|ui| {
            for (mid, mname) in &macros_list {
                let sel = self.selected_macro_id.as_deref() == Some(mid.as_str());
                if ui.selectable_label(sel, mname).clicked() {
                    self.selected_macro_id = Some(mid.clone());
                }
            }
        });
        ui.separator();

        let Some(sel_id) = self.selected_macro_id.clone() else {
            ui.label("Создайте новый макрос для начала редактирования.");
            return;
        };

        let Some(mut macro_def) = self
            .current_profile()
            .and_then(|p| p.macros.iter().find(|m| m.id == sel_id).cloned())
        else {
            return;
        };

        let mut dirty = false;
        let mut delete_macro = false;

        ui.horizontal(|ui| {
            ui.label("Название:");
            if ui.text_edit_singleline(&mut macro_def.name).changed() {
                dirty = true;
            }
            ui.label("Режим:");
            egui::ComboBox::from_id_salt("macro_mode_combo")
                .width(260.0)
                .selected_text(macro_def.mode.label_ru())
                .show_ui(ui, |ui| {
                    for &m in &MacroMode::ALL {
                        if ui
                            .selectable_value(&mut macro_def.mode, m, m.label_ru())
                            .clicked()
                        {
                            dirty = true;
                        }
                    }
                });
            if ui.button("🗑 Удалить").clicked() {
                delete_macro = true;
            }
        });

        ui.add_space(8.0);

        // Recording bar (Spec 2.4)
        egui::Frame::none()
            .fill(Color32::from_rgb(28, 33, 46))
            .stroke(Stroke::new(1.0_f32, Color32::from_rgb(52, 62, 84)))
            .rounding(Rounding::same(6.0))
            .inner_margin(8.0)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let is_rec = self.macro_recorder.is_recording();
                    if !is_rec {
                        if ui
                            .button(
                                egui::RichText::new("⏺ Начать запись клавиатуры")
                                    .color(Color32::from_rgb(248, 113, 113)),
                            )
                            .clicked()
                        {
                            self.macro_recorder
                                .start(self.record_fixed_delay, self.record_fixed_ms);
                        }
                    } else if ui
                        .button(
                            egui::RichText::new("⏹ Стоп записи и добавить шаги")
                                .strong()
                                .color(Color32::from_rgb(74, 222, 128)),
                        )
                        .clicked()
                    {
                        let recorded = self.macro_recorder.stop();
                        let target_vec = get_macro_steps_mut(&mut macro_def, self.sequence_phase);
                        target_vec.extend(recorded);
                        dirty = true;
                    }

                    ui.checkbox(&mut self.record_fixed_delay, "Стандартная задержка");
                    if self.record_fixed_delay {
                        ui.add(
                            egui::DragValue::new(&mut self.record_fixed_ms)
                                .range(1..=2000)
                                .suffix(" мс"),
                        );
                    } else {
                        ui.label("(сохраняются реальные интервалы)");
                    }

                    if is_rec {
                        ui.colored_label(
                            Color32::from_rgb(248, 113, 113),
                            format!("● Запись ({} событий)...", self.macro_recorder.snapshot().len()),
                        );
                    }
                });
            });

        ui.add_space(8.0);

        if macro_def.mode == MacroMode::Sequence {
            ui.horizontal(|ui| {
                ui.label("Фаза последовательности:");
                ui.selectable_value(
                    &mut self.sequence_phase,
                    SequencePhase::OnPress,
                    "При нажатии (On Press)",
                );
                ui.selectable_value(
                    &mut self.sequence_phase,
                    SequencePhase::WhileHolding,
                    "При удержании (While Holding)",
                );
                ui.selectable_value(
                    &mut self.sequence_phase,
                    SequencePhase::OnRelease,
                    "При отпускании (On Release)",
                );
            });
            ui.add_space(4.0);
        }

        // Manual step adder
        ui.horizontal_wrapped(|ui| {
            ui.label("Клавиша:");
            ui.add(egui::TextEdit::singleline(&mut self.new_step_key).desired_width(90.0));
            if ui.small_button("+ KeyDown").clicked() {
                get_macro_steps_mut(&mut macro_def, self.sequence_phase).push(MacroStep::KeyDown {
                    code: self.new_step_key.clone(),
                });
                dirty = true;
            }
            if ui.small_button("+ KeyUp").clicked() {
                get_macro_steps_mut(&mut macro_def, self.sequence_phase).push(MacroStep::KeyUp {
                    code: self.new_step_key.clone(),
                });
                dirty = true;
            }
            ui.separator();
            egui::ComboBox::from_id_salt("step_mouse_btn")
                .width(75.0)
                .selected_text(format!("{:?}", self.new_step_mouse_btn))
                .show_ui(ui, |ui| {
                    for &b in &MacroMouseButton::ALL {
                        ui.selectable_value(&mut self.new_step_mouse_btn, b, format!("{:?}", b));
                    }
                });
            if ui.small_button("+ MouseDown").clicked() {
                get_macro_steps_mut(&mut macro_def, self.sequence_phase).push(
                    MacroStep::MouseDown {
                        button: self.new_step_mouse_btn,
                    },
                );
                dirty = true;
            }
            if ui.small_button("+ MouseUp").clicked() {
                get_macro_steps_mut(&mut macro_def, self.sequence_phase).push(MacroStep::MouseUp {
                    button: self.new_step_mouse_btn,
                });
                dirty = true;
            }
            ui.separator();
            ui.add(
                egui::DragValue::new(&mut self.new_step_delay)
                    .range(1..=10_000)
                    .suffix(" мс"),
            );
            if ui.small_button("+ Задержка").clicked() {
                get_macro_steps_mut(&mut macro_def, self.sequence_phase).push(MacroStep::Delay {
                    ms: self.new_step_delay,
                });
                dirty = true;
            }
        });

        ui.horizontal(|ui| {
            ui.label("Текст:");
            ui.add(egui::TextEdit::singleline(&mut self.new_step_text).desired_width(140.0));
            if ui.small_button("+ Ввод текста").clicked() {
                get_macro_steps_mut(&mut macro_def, self.sequence_phase).push(MacroStep::Text {
                    value: self.new_step_text.clone(),
                });
                dirty = true;
            }
            ui.separator();
            ui.label("Команда:");
            ui.add(egui::TextEdit::singleline(&mut self.new_step_cmd).desired_width(110.0));
            ui.add(
                egui::TextEdit::singleline(&mut self.new_step_cmd_args)
                    .hint_text("аргументы")
                    .desired_width(80.0),
            );
            if ui.small_button("+ Запуск").clicked() {
                get_macro_steps_mut(&mut macro_def, self.sequence_phase).push(
                    MacroStep::SystemCommand {
                        command: self.new_step_cmd.clone(),
                        args: self.new_step_cmd_args.clone(),
                    },
                );
                dirty = true;
            }
        });

        ui.add_space(8.0);

        // Steps table
        let steps_vec = get_macro_steps_mut(&mut macro_def, self.sequence_phase);
        let mut to_remove: Option<usize> = None;
        let mut swap_pair: Option<(usize, usize)> = None;
        let len = steps_vec.len();

        egui::Frame::none()
            .fill(Color32::from_rgb(17, 21, 29))
            .stroke(Stroke::new(1.0_f32, Color32::from_rgb(44, 52, 70)))
            .rounding(Rounding::same(6.0))
            .inner_margin(8.0)
            .show(ui, |ui| {
                if steps_vec.is_empty() {
                    ui.label("Нет шагов. Запишите нажатия или добавьте события кнопками выше.");
                } else {
                    for (idx, step) in steps_vec.iter().enumerate() {
                        ui.horizontal(|ui| {
                            ui.label(format!("{:02}.", idx + 1));
                            ui.label(step.describe());
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if ui.small_button("✕").clicked() {
                                        to_remove = Some(idx);
                                    }
                                    if idx + 1 < len && ui.small_button("↓").clicked() {
                                        swap_pair = Some((idx, idx + 1));
                                    }
                                    if idx > 0 && ui.small_button("↑").clicked() {
                                        swap_pair = Some((idx - 1, idx));
                                    }
                                },
                            );
                        });
                    }
                }
            });

        if let Some(rm) = to_remove {
            steps_vec.remove(rm);
            dirty = true;
        }
        if let Some((a, b)) = swap_pair {
            steps_vec.swap(a, b);
            dirty = true;
        }

        if delete_macro {
            if let Some(p) = self.current_profile_mut() {
                p.macros.retain(|m| m.id != sel_id);
            }
            self.selected_macro_id = None;
            self.commit_config();
        } else if dirty {
            if let Some(p) = self.current_profile_mut() {
                if let Some(slot) = p.macros.iter_mut().find(|m| m.id == sel_id) {
                    *slot = macro_def;
                }
            }
            self.commit_config();
        }
    }

    fn render_lua_tab(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.heading("Lua 5.4 Скриптинг");
            ui.add_space(12.0);
            if ui.button("+ Новый скрипт").clicked() {
                let count = self
                    .current_profile()
                    .map(|p| p.lua_scripts.len() + 1)
                    .unwrap_or(1);
                let entry = LuaScriptEntry::default_template(format!("script_{}.lua", count));
                let id = entry.id.clone();
                if let Some(p) = self.current_profile_mut() {
                    p.lua_scripts.push(entry);
                }
                self.selected_lua_id = Some(id);
                self.commit_config();
                self.daemon.send(DaemonCommand::ReloadLuaScripts);
            }
            if ui.button("📂 Подключить .lua файл").clicked() {
                if let Some(path) = rfd::FileDialog::new()
                    .add_filter("Lua Script", &["lua"])
                    .pick_file()
                {
                    let source = std::fs::read_to_string(&path).unwrap_or_default();
                    let name = path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("script.lua")
                        .to_string();
                    let entry = LuaScriptEntry {
                        id: format!("lua-{}", &uuid::Uuid::new_v4().to_string()[..8]),
                        name,
                        enabled: true,
                        path: Some(path.to_string_lossy().to_string()),
                        source,
                    };
                    let id = entry.id.clone();
                    if let Some(p) = self.current_profile_mut() {
                        p.lua_script_path = entry.path.clone();
                        p.lua_scripts.push(entry);
                    }
                    self.selected_lua_id = Some(id);
                    self.commit_config();
                    self.daemon.send(DaemonCommand::ReloadLuaScripts);
                }
            }
        });

        ui.label(
            egui::RichText::new(
                "API: OnEvent(event, arg), OutputLogMessage(fmt, ...), PressKey, ReleaseKey, PressAndReleaseKey, PressMouseButton, ReleaseMouseButton, MoveMouseRelative, Sleep, IsMouseButtonPressed, IsModifierPressed",
            )
            .small()
            .color(Color32::from_rgb(140, 155, 180)),
        );
        ui.add_space(6.0);

        let scripts_list: Vec<(String, String, bool)> = self
            .current_profile()
            .map(|p| {
                p.lua_scripts
                    .iter()
                    .map(|s| (s.id.clone(), s.name.clone(), s.enabled))
                    .collect()
            })
            .unwrap_or_default();

        if self.selected_lua_id.is_none() {
            self.selected_lua_id = scripts_list.first().map(|(id, _, _)| id.clone());
        }

        ui.horizontal(|ui| {
            for (sid, sname, enabled) in &scripts_list {
                let sel = self.selected_lua_id.as_deref() == Some(sid.as_str());
                let lbl = if *enabled {
                    format!("● {}", sname)
                } else {
                    format!("○ {}", sname)
                };
                if ui.selectable_label(sel, lbl).clicked() {
                    self.selected_lua_id = Some(sid.clone());
                }
            }
        });
        ui.separator();

        if let Some(sel_id) = self.selected_lua_id.clone() {
            if let Some(mut script) = self
                .current_profile()
                .and_then(|p| p.lua_scripts.iter().find(|s| s.id == sel_id).cloned())
            {
                let mut dirty = false;
                let mut remove = false;

                ui.horizontal(|ui| {
                    ui.label("Имя:");
                    dirty |= ui
                        .add(egui::TextEdit::singleline(&mut script.name).desired_width(160.0))
                        .changed();
                    dirty |= ui.checkbox(&mut script.enabled, "Активен").changed();

                    if ui.button("💾 Сохранить и применить").clicked() {
                        if let Some(ref path) = script.path {
                            let _ = std::fs::write(path, &script.source);
                        }
                        dirty = true;
                        self.daemon.send(DaemonCommand::ReloadLuaScripts);
                    }
                    if ui.button("▶ Тест").clicked() {
                        self.daemon.send(DaemonCommand::TestLuaScript {
                            name: script.name.clone(),
                            source: script.source.clone(),
                        });
                    }
                    if ui.button("🗑 Удалить").clicked() {
                        remove = true;
                    }
                });

                ui.add_space(6.0);
                egui::ScrollArea::vertical()
                    .id_salt("lua_code_scroll")
                    .max_height(240.0)
                    .show(ui, |ui| {
                        let resp = ui.add(
                            egui::TextEdit::multiline(&mut script.source)
                                .code_editor()
                                .desired_width(f32::INFINITY)
                                .desired_rows(12),
                        );
                        if resp.changed() {
                            dirty = true;
                        }
                    });

                if remove {
                    if let Some(p) = self.current_profile_mut() {
                        p.lua_scripts.retain(|s| s.id != sel_id);
                    }
                    self.selected_lua_id = None;
                    self.commit_config();
                    self.daemon.send(DaemonCommand::ReloadLuaScripts);
                } else if dirty {
                    if let Some(p) = self.current_profile_mut() {
                        if let Some(slot) = p.lua_scripts.iter_mut().find(|s| s.id == sel_id) {
                            *slot = script;
                        }
                    }
                    self.commit_config();
                }
            }
        } else {
            ui.label("Добавьте новый Lua-скрипт или подключите .lua файл к текущему профилю.");
        }

        ui.add_space(10.0);
        ui.horizontal(|ui| {
            ui.strong("Консоль вывода (OutputLogMessage)");
            if ui.small_button("Очистить").clicked() {
                self.daemon.send(DaemonCommand::ClearLuaLogs);
            }
        });

        let logs = self.daemon.lua_logs();
        egui::Frame::none()
            .fill(Color32::from_rgb(13, 16, 23))
            .stroke(Stroke::new(1.0_f32, Color32::from_rgb(42, 50, 66)))
            .rounding(Rounding::same(6.0))
            .inner_margin(8.0)
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("lua_console_scroll")
                    .max_height(150.0)
                    .stick_to_bottom(true)
                    .show(ui, |ui| {
                        if logs.is_empty() {
                            ui.label(
                                egui::RichText::new("Лог пуст.")
                                    .monospace()
                                    .color(Color32::from_rgb(100, 112, 134)),
                            );
                        } else {
                            for entry in &logs {
                                let color = if entry.is_error {
                                    Color32::from_rgb(248, 113, 113)
                                } else {
                                    Color32::from_rgb(186, 230, 253)
                                };
                                ui.label(
                                    egui::RichText::new(format!(
                                        "[{}] {}",
                                        entry.timestamp, entry.message
                                    ))
                                    .monospace()
                                    .size(12.0)
                                    .color(color),
                                );
                            }
                        }
                    });
            });
    }

    fn render_profiles_tab(&mut self, ui: &mut egui::Ui, snap: &RuntimeSnapshot) {
        ui.heading("Профили игр и приложений");
        ui.add_space(6.0);

        // Global switching controls (Spec 3.4)
        egui::Frame::none()
            .fill(Color32::from_rgb(28, 33, 46))
            .stroke(Stroke::new(1.0_f32, Color32::from_rgb(50, 60, 82)))
            .rounding(Rounding::same(8.0))
            .inner_margin(12.0)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let mut auto = self.config.global.auto_profile_switching;
                    if ui
                        .checkbox(&mut auto, "Автопереключение профилей по активному окну (.exe)")
                        .changed()
                    {
                        self.config.global.auto_profile_switching = auto;
                        self.commit_config();
                    }
                });

                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label("Постоянный профиль (Lock Profile, при выкл. автопереключении):");
                    let lock_name = self
                        .config
                        .profile_by_id(&self.config.global.persistent_profile_id)
                        .map(|p| p.name.clone())
                        .unwrap_or_default();
                    let profiles: Vec<(String, String)> = self
                        .config
                        .profiles
                        .iter()
                        .map(|p| (p.id.clone(), p.name.clone()))
                        .collect();
                    egui::ComboBox::from_id_salt("persistent_profile_combo")
                        .width(200.0)
                        .selected_text(lock_name)
                        .show_ui(ui, |ui| {
                            for (pid, pname) in profiles {
                                if ui
                                    .selectable_value(
                                        &mut self.config.global.persistent_profile_id,
                                        pid.clone(),
                                        pname,
                                    )
                                    .clicked()
                                {
                                    self.commit_config();
                                    self.daemon.send(DaemonCommand::SelectProfile(pid));
                                }
                            }
                        });
                });

                if let Some(ref exe) = snap.last_foreground_exe {
                    ui.add_space(4.0);
                    ui.label(
                        egui::RichText::new(format!("Последнее активное окно ОС: {}", exe))
                            .small()
                            .color(Color32::from_rgb(135, 150, 175)),
                    );
                }
            });

        ui.add_space(10.0);

        // Create / Import / Export bar
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.new_profile_name)
                    .hint_text("Название нового профиля...")
                    .desired_width(200.0),
            );
            if ui.button("+ Создать").clicked() {
                let name = if self.new_profile_name.trim().is_empty() {
                    format!("Профиль {}", self.config.profiles.len() + 1)
                } else {
                    self.new_profile_name.trim().to_string()
                };
                let p = Profile::new_custom(name);
                let pid = p.id.clone();
                self.config.profiles.push(p);
                self.selected_profile_id = pid;
                self.new_profile_name.clear();
                self.commit_config();
            }
            if ui.button("⧉ Дублировать текущий").clicked() {
                if let Some(cur) = self.current_profile().cloned() {
                    let dup = cur.duplicate(format!("{} (копия)", cur.name));
                    let pid = dup.id.clone();
                    self.config.profiles.push(dup);
                    self.selected_profile_id = pid;
                    self.commit_config();
                }
            }
            if ui.button("📤 Экспорт JSON").clicked() {
                if let Some(dest) = rfd::FileDialog::new()
                    .add_filter("JSON Profile", &["json"])
                    .set_file_name("profile.json")
                    .save_file()
                {
                    let _ = self.config.export_profile(&self.selected_profile_id, &dest);
                }
            }
            if ui.button("📥 Импорт JSON").clicked() {
                if let Some(src) = rfd::FileDialog::new()
                    .add_filter("JSON Profile", &["json"])
                    .pick_file()
                {
                    if let Ok(new_id) = self.config.import_profile(&src) {
                        self.selected_profile_id = new_id;
                        self.commit_config();
                    }
                }
            }
        });

        ui.add_space(10.0);

        // Profiles list + selected profile executable bindings
        let profiles_meta: Vec<(String, String, usize)> = self
            .config
            .profiles
            .iter()
            .map(|p| (p.id.clone(), p.name.clone(), p.executables.len()))
            .collect();

        ui.horizontal_wrapped(|ui| {
            for (pid, pname, exe_cnt) in profiles_meta {
                let is_sel = pid == self.selected_profile_id;
                let is_active = pid == snap.active_profile_id;
                let label = if is_active {
                    format!("★ {} ({} .exe)", pname, exe_cnt)
                } else {
                    format!("{} ({} .exe)", pname, exe_cnt)
                };
                if ui.selectable_label(is_sel, label).clicked() {
                    self.selected_profile_id = pid.clone();
                    self.daemon.send(DaemonCommand::SelectProfile(pid));
                }
            }
        });

        ui.separator();

        let is_default_desktop = self.selected_profile_id == "desktop-default";
        let mut delete_current = false;
        let mut dirty = false;

        if let Some(mut prof) = self.current_profile().cloned() {
            ui.horizontal(|ui| {
                ui.label("Имя профиля:");
                dirty |= ui
                    .add_enabled(
                        !is_default_desktop,
                        egui::TextEdit::singleline(&mut prof.name).desired_width(220.0),
                    )
                    .changed();
                if !is_default_desktop && ui.button("🗑 Удалить профиль").clicked() {
                    delete_current = true;
                }
            });

            ui.add_space(8.0);
            ui.strong("Привязанные исполняемые файлы (.exe):");
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.new_exe_input)
                        .hint_text("например: cs2.exe или C:\\Games\\...\\game.exe")
                        .desired_width(300.0),
                );
                if ui.button("+ Добавить").clicked() && !self.new_exe_input.trim().is_empty() {
                    prof.executables.push(self.new_exe_input.trim().to_string());
                    self.new_exe_input.clear();
                    dirty = true;
                }
                if ui.button("Обзор .exe...").clicked() {
                    if let Some(file) = rfd::FileDialog::new()
                        .add_filter("Executable", &["exe"])
                        .pick_file()
                    {
                        prof.executables.push(file.to_string_lossy().to_string());
                        dirty = true;
                    }
                }
            });

            let mut rm_exe: Option<usize> = None;
            for (idx, exe) in prof.executables.iter().enumerate() {
                ui.horizontal(|ui| {
                    ui.label(format!("• {}", exe));
                    if ui.small_button("✕").clicked() {
                        rm_exe = Some(idx);
                    }
                });
            }
            if let Some(rm) = rm_exe {
                prof.executables.remove(rm);
                dirty = true;
            }

            if dirty && !delete_current {
                if let Some(slot) = self.current_profile_mut() {
                    *slot = prof;
                }
            }
        }

        if delete_current {
            let rm_id = self.selected_profile_id.clone();
            self.config.profiles.retain(|p| p.id != rm_id);
            self.selected_profile_id = "desktop-default".to_string();
            self.commit_config();
        } else if dirty {
            self.commit_config();
        }

        ui.add_space(12.0);
        if ui.button("🔍 Сканировать установленные игры и приложения").clicked() {
            self.scanned_apps = scan_installed_apps();
            self.scanner_opened = true;
        }

        if self.scanner_opened {
            ui.add_space(6.0);
            ui.label(format!(
                "Найдено приложений/игр: {}",
                self.scanned_apps.len()
            ));
            let mut add_path: Option<String> = None;
            egui::ScrollArea::vertical()
                .id_salt("apps_scan_scroll")
                .max_height(180.0)
                .show(ui, |ui| {
                    for app in &self.scanned_apps {
                        ui.horizontal(|ui| {
                            if ui.small_button("+ Привязать").clicked() {
                                add_path = Some(app.exe_path.clone());
                            }
                            ui.strong(&app.name);
                            ui.label(
                                egui::RichText::new(format!("[{}] {}", app.source, app.exe_path))
                                    .small()
                                    .color(Color32::from_rgb(130, 145, 170)),
                            );
                        });
                    }
                });
            if let Some(p) = add_path {
                if let Some(prof) = self.current_profile_mut() {
                    if !prof.executables.contains(&p) {
                        prof.executables.push(p);
                    }
                }
                self.commit_config();
            }
        }
    }

    fn render_onboard_and_power_tab(&mut self, ui: &mut egui::Ui, snap: &RuntimeSnapshot) {
        ui.heading("Встроенная память (On-Board Memory) и питание");
        ui.add_space(6.0);

        // Operating mode switcher (Spec 3.5)
        egui::Frame::none()
            .fill(Color32::from_rgb(28, 33, 46))
            .stroke(Stroke::new(1.0_f32, Color32::from_rgb(50, 60, 82)))
            .rounding(Rounding::same(8.0))
            .inner_margin(12.0)
            .show(ui, |ui| {
                ui.strong("Режим работы Logitech G703 HERO");
                ui.label(
                    egui::RichText::new(format!(
                        "Устройство: {} • Поддерживаемые функции HID++ 2.0: {}",
                        snap.device_info.model_name,
                        snap.device_info
                            .supported_features
                            .iter()
                            .map(|f| format!("0x{:04X}", f))
                            .collect::<Vec<_>>()
                            .join(", ")
                    ))
                    .small()
                    .color(Color32::from_rgb(135, 150, 175)),
                );
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    let sw_selected = !self.config.global.onboard_memory_mode;
                    if ui
                        .selectable_label(
                            sw_selected,
                            "⚙ Программный режим (макросы, Lua, G-Shift, автопереключение)",
                        )
                        .clicked()
                        && !sw_selected
                    {
                        self.config.global.onboard_memory_mode = false;
                        self.daemon.send(DaemonCommand::SetOnboardMode(false));
                    }
                    ui.add_space(12.0);
                    if ui
                        .selectable_label(
                            !sw_selected,
                            "💾 Встроенная память (автономная работа из 5 слотов без программы)",
                        )
                        .clicked()
                        && sw_selected
                    {
                        self.config.global.onboard_memory_mode = true;
                        self.daemon.send(DaemonCommand::SetOnboardMode(true));
                    }
                });

                // Compatibility warnings for currently selected profile
                if let Some(prof) = self.current_profile() {
                    let warnings = prof.onboard_incompatibilities();
                    if !warnings.is_empty() {
                        ui.add_space(8.0);
                        egui::Frame::none()
                            .fill(Color32::from_rgb(54, 38, 18))
                            .stroke(Stroke::new(1.0_f32, Color32::from_rgb(234, 179, 8)))
                            .rounding(Rounding::same(6.0))
                            .inner_margin(8.0)
                            .show(ui, |ui| {
                                ui.colored_label(
                                    Color32::from_rgb(253, 224, 71),
                                    format!(
                                        "⚠ Несовместимость профиля «{}» со встроенной памятью:",
                                        prof.name
                                    ),
                                );
                                for w in warnings {
                                    ui.label(
                                        egui::RichText::new(format!("  • {}", w))
                                            .small()
                                            .color(Color32::from_rgb(254, 240, 138)),
                                    );
                                }
                            });
                    }
                }
            });

        ui.add_space(10.0);

        // 5 On-Board Memory Slots
        ui.horizontal(|ui| {
            ui.strong("Слоты встроенной памяти (Slot 1 – Slot 5)");
            if ui.small_button("🔄 Считать с мыши").clicked() {
                self.daemon.send(DaemonCommand::RefreshOnboardSlots);
            }
        });
        ui.add_space(6.0);

        let profiles_meta: Vec<(String, String)> = self
            .config
            .profiles
            .iter()
            .map(|p| (p.id.clone(), p.name.clone()))
            .collect();

        for slot_num in 1u8..=5u8 {
            let slot_idx = (slot_num - 1) as usize;
            let slot_info = snap.onboard_slots.get(&slot_num);

            egui::Frame::none()
                .fill(Color32::from_rgb(25, 30, 42))
                .stroke(Stroke::new(1.0_f32, Color32::from_rgb(46, 55, 74)))
                .rounding(Rounding::same(6.0))
                .inner_margin(10.0)
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.strong(format!("Слот {}:", slot_num));
                        if let Some(info) = slot_info {
                            ui.label(format!(
                                "«{}»  |  DPI: {:?}  |  {} Гц",
                                info.label, info.dpi_levels, info.report_rate_hz
                            ));
                        } else {
                            ui.label("Пусто / не считано");
                        }

                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.small_button("Сброс").clicked() {
                                self.daemon
                                    .send(DaemonCommand::ResetOnboardSlot { slot: slot_num });
                            }
                            if ui.small_button("⚡ Прошить и выбрать").clicked() {
                                self.config.global.onboard_memory_mode = true;
                                self.daemon.send(DaemonCommand::FlashAndActivateSlot {
                                    slot: slot_num,
                                    profile_id: self.slot_source_profile[slot_idx].clone(),
                                });
                            }
                            if ui.small_button("Записать").clicked() {
                                self.daemon.send(DaemonCommand::WriteOnboardSlot {
                                    slot: slot_num,
                                    profile_id: self.slot_source_profile[slot_idx].clone(),
                                });
                            }
                            let chosen_name = profiles_meta
                                .iter()
                                .find(|(id, _)| *id == self.slot_source_profile[slot_idx])
                                .map(|(_, n)| n.as_str())
                                .unwrap_or("Профиль");
                            egui::ComboBox::from_id_salt(("slot_src_combo", slot_num))
                                .width(140.0)
                                .selected_text(chosen_name)
                                .show_ui(ui, |ui| {
                                    for (pid, pname) in &profiles_meta {
                                        ui.selectable_value(
                                            &mut self.slot_source_profile[slot_idx],
                                            pid.clone(),
                                            pname,
                                        );
                                    }
                                });
                        });
                    });
                });
            ui.add_space(4.0);
        }

        ui.add_space(12.0);

        // Battery monitoring & notifications (Spec 3.6)
        egui::Frame::none()
            .fill(Color32::from_rgb(28, 33, 46))
            .stroke(Stroke::new(1.0_f32, Color32::from_rgb(50, 60, 82)))
            .rounding(Rounding::same(8.0))
            .inner_margin(12.0)
            .show(ui, |ui| {
                ui.strong("Мониторинг батареи");
                ui.add_space(6.0);

                let pct = snap.battery.percent as f32 / 100.0;
                let mv_info = snap
                    .battery
                    .voltage_mv
                    .map(|v| format!(" • {} мВ", v))
                    .unwrap_or_default();
                ui.add(
                    egui::ProgressBar::new(pct)
                        .text(format!(
                            "{}%{} — {} (осталось ≈ {:.1} ч при {} Гц)",
                            snap.battery.percent,
                            mv_info,
                            snap.battery.status.label_ru(),
                            snap.battery.estimated_hours_remaining(snap.report_rate_hz),
                            snap.report_rate_hz
                        ))
                        .fill(if snap.battery.percent <= 15 {
                            Color32::from_rgb(220, 38, 38)
                        } else {
                            Color32::from_rgb(22, 163, 74)
                        }),
                );

                ui.add_space(8.0);
                ui.label(
                    egui::RichText::new(format!(
                        "Прогноз автономности при текущем заряде:  1000 Гц ≈ {:.0} ч  |  500 Гц ≈ {:.0} ч  |  250 Гц ≈ {:.0} ч  |  125 Гц ≈ {:.0} ч",
                        snap.battery.estimated_hours_remaining(1000),
                        snap.battery.estimated_hours_remaining(500),
                        snap.battery.estimated_hours_remaining(250),
                        snap.battery.estimated_hours_remaining(125),
                    ))
                    .small()
                    .color(Color32::from_rgb(150, 165, 190)),
                );

                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    let mut notify = self.config.global.low_battery_notification.enabled;
                    let mut thresh = self.config.global.low_battery_notification.threshold_percent;
                    let c1 = ui
                        .checkbox(&mut notify, "Системное уведомление при низком заряде")
                        .changed();
                    ui.label("Порог:");
                    let c2 = ui
                        .add(egui::Slider::new(&mut thresh, 5..=40).suffix("%"))
                        .changed();
                    if c1 || c2 {
                        self.config.global.low_battery_notification.enabled = notify;
                        self.config.global.low_battery_notification.threshold_percent = thresh;
                        self.commit_config();
                    }
                });
            });
    }
}

fn get_macro_steps_mut(macro_def: &mut MacroDef, phase: SequencePhase) -> &mut Vec<MacroStep> {
    if macro_def.mode != MacroMode::Sequence {
        return &mut macro_def.steps;
    }
    match phase {
        SequencePhase::OnPress => &mut macro_def.on_press,
        SequencePhase::WhileHolding => &mut macro_def.while_holding,
        SequencePhase::OnRelease => &mut macro_def.on_release,
    }
}

fn capture_egui_key(ctx: &egui::Context) -> Option<String> {
    ctx.input(|i| {
        for ev in &i.events {
            if let egui::Event::Key {
                key, pressed: true, ..
            } = ev
            {
                let name = match key {
                    egui::Key::Space => "Space".to_string(),
                    egui::Key::Enter => "Enter".to_string(),
                    egui::Key::Escape => "Escape".to_string(),
                    egui::Key::Tab => "Tab".to_string(),
                    egui::Key::Backspace => "Backspace".to_string(),
                    egui::Key::Delete => "Delete".to_string(),
                    egui::Key::Insert => "Insert".to_string(),
                    egui::Key::Home => "Home".to_string(),
                    egui::Key::End => "End".to_string(),
                    egui::Key::PageUp => "PageUp".to_string(),
                    egui::Key::PageDown => "PageDown".to_string(),
                    egui::Key::ArrowUp => "ArrowUp".to_string(),
                    egui::Key::ArrowDown => "ArrowDown".to_string(),
                    egui::Key::ArrowLeft => "ArrowLeft".to_string(),
                    egui::Key::ArrowRight => "ArrowRight".to_string(),
                    other => {
                        let s = format!("{:?}", other);
                        if s.len() == 1 && s.as_bytes()[0].is_ascii_alphabetic() {
                            format!("Key{}", s)
                        } else if let Some(d) = s.strip_prefix("Num") {
                            format!("Digit{}", d)
                        } else {
                            s
                        }
                    }
                };
                return Some(name);
            }
        }
        None
    })
}

fn configure_fonts_and_style(ctx: &egui::Context) {
    // Load Windows Segoe UI for sharp native Cyrillic typography, falling back gracefully
    let mut fonts = FontDefinitions::default();
    let candidate_paths = [
        r"C:\Windows\Fonts\segoeui.ttf",
        r"C:\Windows\Fonts\arial.ttf",
    ];
    for path in candidate_paths {
        if let Ok(bytes) = std::fs::read(path) {
            fonts
                .font_data
                .insert("win_ui".to_owned(), FontData::from_owned(bytes));
            fonts
                .families
                .entry(FontFamily::Proportional)
                .or_default()
                .insert(0, "win_ui".to_owned());
            break;
        }
    }
    if let Ok(mono_bytes) = std::fs::read(r"C:\Windows\Fonts\consola.ttf") {
        fonts
            .font_data
            .insert("win_mono".to_owned(), FontData::from_owned(mono_bytes));
        fonts
            .families
            .entry(FontFamily::Monospace)
            .or_default()
            .insert(0, "win_mono".to_owned());
    }
    ctx.set_fonts(fonts);

    let mut visuals = egui::Visuals::dark();
    visuals.window_rounding = Rounding::same(8.0);
    visuals.selection.bg_fill = Color32::from_rgb(0, 145, 200);
    visuals.hyperlink_color = Color32::from_rgb(56, 189, 248);
    ctx.set_visuals(visuals);
}
