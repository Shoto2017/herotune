pub mod scanner;

use directories::ProjectDirs;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use uuid::Uuid;

pub const DPI_MIN: u16 = 100;
pub const DPI_MAX: u16 = 25_600;
pub const DPI_STEP: u16 = 50;
pub const VALID_REPORT_RATES: [u16; 4] = [125, 250, 500, 1000];

pub fn clamp_dpi(dpi: u16) -> u16 {
    let clamped = dpi.clamp(DPI_MIN, DPI_MAX);
    let rounded = ((clamped + DPI_STEP / 2) / DPI_STEP) * DPI_STEP;
    rounded.clamp(DPI_MIN, DPI_MAX)
}

pub fn normalize_report_rate(hz: u16) -> u16 {
    if VALID_REPORT_RATES.contains(&hz) {
        hz
    } else {
        1000
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum ButtonId {
    G1,
    G2,
    G3,
    G4,
    G5,
    G6,
}

impl ButtonId {
    pub const ALL: [ButtonId; 6] = [
        ButtonId::G1,
        ButtonId::G2,
        ButtonId::G3,
        ButtonId::G4,
        ButtonId::G5,
        ButtonId::G6,
    ];

    pub fn label_ru(self) -> &'static str {
        match self {
            ButtonId::G1 => "G1 — ЛКМ (основная)",
            ButtonId::G2 => "G2 — ПКМ (вторичная)",
            ButtonId::G3 => "G3 — СКМ (колесо)",
            ButtonId::G4 => "G4 — Нижняя боковая",
            ButtonId::G5 => "G5 — Верхняя боковая",
            ButtonId::G6 => "G6 — Кнопка за колесом",
        }
    }

    pub fn short_name(self) -> &'static str {
        match self {
            ButtonId::G1 => "G1",
            ButtonId::G2 => "G2",
            ButtonId::G3 => "G3",
            ButtonId::G4 => "G4",
            ButtonId::G5 => "G5",
            ButtonId::G6 => "G6",
        }
    }

    /// 1-based Logitech Lua button index (1 = G1 .. 6 = G6).
    pub fn lua_index(self) -> u8 {
        match self {
            ButtonId::G1 => 1,
            ButtonId::G2 => 2,
            ButtonId::G3 => 3,
            ButtonId::G4 => 4,
            ButtonId::G5 => 5,
            ButtonId::G6 => 6,
        }
    }

    /// Standard HID++ 2.0 Control IDs (CIDs) for Logitech G703 HERO.
    pub fn default_cid(self) -> u16 {
        match self {
            ButtonId::G1 => 0x0050, // Left Click
            ButtonId::G2 => 0x0051, // Right Click
            ButtonId::G3 => 0x0052, // Middle Click
            ButtonId::G4 => 0x0053, // Back
            ButtonId::G5 => 0x0056, // Forward
            ButtonId::G6 => 0x00FD, // DPI Cycle
        }
    }

    pub fn from_cid(cid: u16) -> Option<Self> {
        match cid {
            0x0050 => Some(ButtonId::G1),
            0x0051 => Some(ButtonId::G2),
            0x0052 => Some(ButtonId::G3),
            0x0053 => Some(ButtonId::G4),
            0x0056 => Some(ButtonId::G5),
            0x00FD | 0x00C3 | 0x0055 => Some(ButtonId::G6),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum MouseAction {
    LeftClick,
    RightClick,
    MiddleClick,
    Back,
    Forward,
    ScrollUp,
    ScrollDown,
    DpiUp,
    DpiDown,
    DpiCycle,
    DpiDefault,
    DpiShift,
    GShift,
}

impl MouseAction {
    pub const ALL: [MouseAction; 13] = [
        MouseAction::LeftClick,
        MouseAction::RightClick,
        MouseAction::MiddleClick,
        MouseAction::Back,
        MouseAction::Forward,
        MouseAction::ScrollUp,
        MouseAction::ScrollDown,
        MouseAction::DpiUp,
        MouseAction::DpiDown,
        MouseAction::DpiCycle,
        MouseAction::DpiDefault,
        MouseAction::DpiShift,
        MouseAction::GShift,
    ];

    pub fn label_ru(self) -> &'static str {
        match self {
            MouseAction::LeftClick => "ЛКМ (Левая кнопка)",
            MouseAction::RightClick => "ПКМ (Правая кнопка)",
            MouseAction::MiddleClick => "СКМ (Средняя кнопка)",
            MouseAction::Back => "Назад",
            MouseAction::Forward => "Вперёд",
            MouseAction::ScrollUp => "Прокрутка вверх",
            MouseAction::ScrollDown => "Прокрутка вниз",
            MouseAction::DpiUp => "DPI +",
            MouseAction::DpiDown => "DPI −",
            MouseAction::DpiCycle => "Цикл DPI",
            MouseAction::DpiDefault => "DPI по умолчанию",
            MouseAction::DpiShift => "DPI Shift (удержание)",
            MouseAction::GShift => "G-Shift (слой)",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ModifierKey {
    Ctrl,
    Shift,
    Alt,
    Win,
}

impl ModifierKey {
    pub const ALL: [ModifierKey; 4] = [
        ModifierKey::Ctrl,
        ModifierKey::Shift,
        ModifierKey::Alt,
        ModifierKey::Win,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ModifierKey::Ctrl => "Ctrl",
            ModifierKey::Shift => "Shift",
            ModifierKey::Alt => "Alt",
            ModifierKey::Win => "Win",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum SystemAction {
    SwitchApps,
    TaskManager,
    VolumeUp,
    VolumeDown,
    VolumeMute,
    MediaPlayPause,
    MediaNext,
    MediaPrev,
    Copy,
    Paste,
    LaunchApp,
}

impl SystemAction {
    pub const ALL: [SystemAction; 11] = [
        SystemAction::SwitchApps,
        SystemAction::TaskManager,
        SystemAction::VolumeUp,
        SystemAction::VolumeDown,
        SystemAction::VolumeMute,
        SystemAction::MediaPlayPause,
        SystemAction::MediaNext,
        SystemAction::MediaPrev,
        SystemAction::Copy,
        SystemAction::Paste,
        SystemAction::LaunchApp,
    ];

    pub fn label_ru(self) -> &'static str {
        match self {
            SystemAction::SwitchApps => "Переключение окон (Alt+Tab)",
            SystemAction::TaskManager => "Диспетчер задач",
            SystemAction::VolumeUp => "Громкость +",
            SystemAction::VolumeDown => "Громкость −",
            SystemAction::VolumeMute => "Отключить звук",
            SystemAction::MediaPlayPause => "Медиа: Пауза / Воспр.",
            SystemAction::MediaNext => "Медиа: Следующий трек",
            SystemAction::MediaPrev => "Медиа: Предыдущий трек",
            SystemAction::Copy => "Копировать (Ctrl+C)",
            SystemAction::Paste => "Вставить (Ctrl+V)",
            SystemAction::LaunchApp => "Запустить приложение (.exe)",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum IntegrationAction {
    DiscordToggleMute,
    DiscordToggleDeafen,
    ObsToggleRecord,
    ObsToggleStream,
    ObsSaveReplayBuffer,
}

impl IntegrationAction {
    pub const ALL: [IntegrationAction; 5] = [
        IntegrationAction::DiscordToggleMute,
        IntegrationAction::DiscordToggleDeafen,
        IntegrationAction::ObsToggleRecord,
        IntegrationAction::ObsToggleStream,
        IntegrationAction::ObsSaveReplayBuffer,
    ];

    pub fn label_ru(self) -> &'static str {
        match self {
            IntegrationAction::DiscordToggleMute => "Discord: Мут микрофона",
            IntegrationAction::DiscordToggleDeafen => "Discord: Отключить звук",
            IntegrationAction::ObsToggleRecord => "OBS: Старт / Стоп записи",
            IntegrationAction::ObsToggleStream => "OBS: Старт / Стоп стрима",
            IntegrationAction::ObsSaveReplayBuffer => "OBS: Сохранить повтор",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ButtonAction {
    Mouse {
        action: MouseAction,
    },
    Key {
        code: String,
        #[serde(default)]
        modifiers: Vec<ModifierKey>,
    },
    System {
        action: SystemAction,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        args: Option<String>,
    },
    Integration {
        action: IntegrationAction,
    },
    Macro {
        #[serde(rename = "macroId")]
        macro_id: String,
    },
    Disabled,
    Inherit,
}

impl ButtonAction {
    pub fn summary(&self, macros: &[MacroDef]) -> String {
        match self {
            ButtonAction::Mouse { action } => action.label_ru().to_string(),
            ButtonAction::Key { code, modifiers } => {
                if modifiers.is_empty() {
                    format!("Клавиша: {}", code)
                } else {
                    let mods: Vec<&str> = modifiers.iter().map(|m| m.label()).collect();
                    format!("{}+{}", mods.join("+"), code)
                }
            }
            ButtonAction::System { action, path, .. } => {
                if *action == SystemAction::LaunchApp {
                    let target = path
                        .as_deref()
                        .and_then(|p| Path::new(p).file_name())
                        .and_then(|n| n.to_str())
                        .unwrap_or("не задано");
                    format!("Запуск: {}", target)
                } else {
                    action.label_ru().to_string()
                }
            }
            ButtonAction::Integration { action } => action.label_ru().to_string(),
            ButtonAction::Macro { macro_id } => {
                let name = macros
                    .iter()
                    .find(|m| m.id == *macro_id)
                    .map(|m| m.name.as_str())
                    .unwrap_or("не найден");
                format!("Макрос: {}", name)
            }
            ButtonAction::Disabled => "Отключено".to_string(),
            ButtonAction::Inherit => "Как в основном слое".to_string(),
        }
    }

    pub fn is_onboard_compatible(&self) -> bool {
        match self {
            ButtonAction::Mouse { .. } => true,
            ButtonAction::Key { .. } => true,
            ButtonAction::Disabled => true,
            ButtonAction::Inherit => true,
            ButtonAction::System { action, .. } => matches!(
                action,
                SystemAction::SwitchApps
                    | SystemAction::TaskManager
                    | SystemAction::VolumeUp
                    | SystemAction::VolumeDown
                    | SystemAction::VolumeMute
                    | SystemAction::MediaPlayPause
                    | SystemAction::MediaNext
                    | SystemAction::MediaPrev
                    | SystemAction::Copy
                    | SystemAction::Paste
            ),
            ButtonAction::Integration { .. } | ButtonAction::Macro { .. } => false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ButtonLayer {
    #[serde(rename = "G1")]
    pub g1: ButtonAction,
    #[serde(rename = "G2")]
    pub g2: ButtonAction,
    #[serde(rename = "G3")]
    pub g3: ButtonAction,
    #[serde(rename = "G4")]
    pub g4: ButtonAction,
    #[serde(rename = "G5")]
    pub g5: ButtonAction,
    #[serde(rename = "G6")]
    pub g6: ButtonAction,
}

impl ButtonLayer {
    pub fn get(&self, id: ButtonId) -> &ButtonAction {
        match id {
            ButtonId::G1 => &self.g1,
            ButtonId::G2 => &self.g2,
            ButtonId::G3 => &self.g3,
            ButtonId::G4 => &self.g4,
            ButtonId::G5 => &self.g5,
            ButtonId::G6 => &self.g6,
        }
    }

    pub fn get_mut(&mut self, id: ButtonId) -> &mut ButtonAction {
        match id {
            ButtonId::G1 => &mut self.g1,
            ButtonId::G2 => &mut self.g2,
            ButtonId::G3 => &mut self.g3,
            ButtonId::G4 => &mut self.g4,
            ButtonId::G5 => &mut self.g5,
            ButtonId::G6 => &mut self.g6,
        }
    }

    pub fn set(&mut self, id: ButtonId, action: ButtonAction) {
        *self.get_mut(id) = action;
    }

    pub fn default_normal() -> Self {
        Self {
            g1: ButtonAction::Mouse {
                action: MouseAction::LeftClick,
            },
            g2: ButtonAction::Mouse {
                action: MouseAction::RightClick,
            },
            g3: ButtonAction::Mouse {
                action: MouseAction::MiddleClick,
            },
            g4: ButtonAction::Mouse {
                action: MouseAction::Back,
            },
            g5: ButtonAction::Mouse {
                action: MouseAction::Forward,
            },
            g6: ButtonAction::Mouse {
                action: MouseAction::DpiCycle,
            },
        }
    }

    pub fn default_gshift() -> Self {
        Self {
            g1: ButtonAction::Inherit,
            g2: ButtonAction::Inherit,
            g3: ButtonAction::Inherit,
            g4: ButtonAction::Mouse {
                action: MouseAction::DpiDown,
            },
            g5: ButtonAction::Mouse {
                action: MouseAction::DpiUp,
            },
            g6: ButtonAction::Mouse {
                action: MouseAction::DpiDefault,
            },
        }
    }

    /// Returns the effective button action taking left-handed primary swap (G1 <-> G2) into account.
    pub fn effective_action(&self, physical_btn: ButtonId, swap_primary: bool) -> &ButtonAction {
        let mapped = if swap_primary {
            match physical_btn {
                ButtonId::G1 => ButtonId::G2,
                ButtonId::G2 => ButtonId::G1,
                other => other,
            }
        } else {
            physical_btn
        };
        self.get(mapped)
    }

    /// Validates that at least one button has `LeftClick` assigned so the user never loses primary clicking.
    pub fn validate_has_primary_click(&self) -> Result<(), String> {
        let has_left = ButtonId::ALL.iter().any(|&id| {
            matches!(
                self.get(id),
                ButtonAction::Mouse {
                    action: MouseAction::LeftClick
                }
            )
        });
        if !has_left {
            Err("Нельзя убрать ЛКМ со всех кнопок: хотя бы одна кнопка должна выполнять Левый клик (ЛКМ).".to_string())
        } else {
            Ok(())
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ButtonConfig {
    pub normal: ButtonLayer,
    #[serde(rename = "gShift")]
    pub g_shift: ButtonLayer,
}

impl Default for ButtonConfig {
    fn default() -> Self {
        Self {
            normal: ButtonLayer::default_normal(),
            g_shift: ButtonLayer::default_gshift(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum MacroMode {
    NoRepeat,
    RepeatWhileHolding,
    Toggle,
    Sequence,
}

impl MacroMode {
    pub const ALL: [MacroMode; 4] = [
        MacroMode::NoRepeat,
        MacroMode::RepeatWhileHolding,
        MacroMode::Toggle,
        MacroMode::Sequence,
    ];

    pub fn label_ru(self) -> &'static str {
        match self {
            MacroMode::NoRepeat => "Однократно (NO_REPEAT)",
            MacroMode::RepeatWhileHolding => "Повтор при удержании (REPEAT_WHILE_HOLDING)",
            MacroMode::Toggle => "Переключатель (TOGGLE)",
            MacroMode::Sequence => "Последовательность фаз (SEQUENCE)",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum MacroStep {
    KeyDown {
        code: String,
    },
    KeyUp {
        code: String,
    },
    MouseDown {
        button: MacroMouseButton,
    },
    MouseUp {
        button: MacroMouseButton,
    },
    Text {
        value: String,
    },
    Delay {
        ms: u32,
    },
    SystemCommand {
        command: String,
        #[serde(default)]
        args: String,
    },
}

impl MacroStep {
    pub fn describe(&self) -> String {
        match self {
            MacroStep::KeyDown { code } => format!("↓ Клавиша {}", code),
            MacroStep::KeyUp { code } => format!("↑ Клавиша {}", code),
            MacroStep::MouseDown { button } => format!("↓ Мышь {:?}", button),
            MacroStep::MouseUp { button } => format!("↑ Мышь {:?}", button),
            MacroStep::Text { value } => format!("Текст: \"{}\"", value),
            MacroStep::Delay { ms } => format!("Задержка {} мс", ms),
            MacroStep::SystemCommand { command, args } => {
                if args.is_empty() {
                    format!("Команда: {}", command)
                } else {
                    format!("Команда: {} {}", command, args)
                }
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum MacroMouseButton {
    Left,
    Right,
    Middle,
    Back,
    Forward,
}

impl MacroMouseButton {
    pub const ALL: [MacroMouseButton; 5] = [
        MacroMouseButton::Left,
        MacroMouseButton::Right,
        MacroMouseButton::Middle,
        MacroMouseButton::Back,
        MacroMouseButton::Forward,
    ];
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MacroDef {
    pub id: String,
    pub name: String,
    pub mode: MacroMode,
    /// Primary steps for `NoRepeat`, `RepeatWhileHolding`, `Toggle` (and `OnPress` fallback).
    #[serde(default)]
    pub steps: Vec<MacroStep>,
    /// Phases for `Sequence` mode.
    #[serde(default, rename = "onPress")]
    pub on_press: Vec<MacroStep>,
    #[serde(default, rename = "whileHolding")]
    pub while_holding: Vec<MacroStep>,
    #[serde(default, rename = "onRelease")]
    pub on_release: Vec<MacroStep>,
}

impl MacroDef {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            id: format!("macro-{}", &Uuid::new_v4().to_string()[..8]),
            name: name.into(),
            mode: MacroMode::NoRepeat,
            steps: vec![
                MacroStep::KeyDown {
                    code: "ControlLeft".to_string(),
                },
                MacroStep::KeyDown {
                    code: "KeyC".to_string(),
                },
                MacroStep::Delay { ms: 20 },
                MacroStep::KeyUp {
                    code: "KeyC".to_string(),
                },
                MacroStep::KeyUp {
                    code: "ControlLeft".to_string(),
                },
            ],
            on_press: Vec::new(),
            while_holding: Vec::new(),
            on_release: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LuaScriptEntry {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub source: String,
}

impl LuaScriptEntry {
    pub fn default_template(name: impl Into<String>) -> Self {
        Self {
            id: format!("lua-{}", &Uuid::new_v4().to_string()[..8]),
            name: name.into(),
            enabled: true,
            path: None,
            source: DEFAULT_LUA_SCRIPT.to_string(),
        }
    }
}

pub const DEFAULT_LUA_SCRIPT: &str = r#"-- HeroTune Lua 5.4 Script
-- События: MOUSE_BUTTON_PRESSED, MOUSE_BUTTON_RELEASED, PROFILE_ACTIVATED, PROFILE_DEACTIVATED
-- arg для мыши: 1=G1, 2=G2, 3=G3, 4=G4, 5=G5, 6=G6

function OnEvent(event, arg)
    OutputLogMessage("Event: %s, arg: %s\n", tostring(event), tostring(arg))
    if event == "MOUSE_BUTTON_PRESSED" and arg == 6 then
        if IsModifierPressed("lshift") then
            OutputLogMessage("Shift + G6 нажато!\n")
        end
    end
end
"#;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SensorConfig {
    #[serde(rename = "dpiLevels")]
    pub dpi_levels: Vec<u16>,
    #[serde(rename = "activeDpi")]
    pub active_dpi: u16,
    #[serde(rename = "defaultDpi")]
    pub default_dpi: u16,
    #[serde(rename = "shiftDpi")]
    pub shift_dpi: u16,
    #[serde(rename = "reportRateHz")]
    pub report_rate_hz: u16,
}

impl Default for SensorConfig {
    fn default() -> Self {
        Self {
            dpi_levels: vec![800, 1600, 1700, 3200, 6100],
            active_dpi: 1700,
            default_dpi: 1700,
            shift_dpi: 800,
            report_rate_hz: 1000,
        }
    }
}

impl SensorConfig {
    pub fn sanitize(&mut self) {
        if self.dpi_levels.is_empty() {
            self.dpi_levels.push(800);
        }
        if self.dpi_levels.len() > 5 {
            self.dpi_levels.truncate(5);
        }
        for d in &mut self.dpi_levels {
            *d = clamp_dpi(*d);
        }
        self.dpi_levels.sort_unstable();
        self.dpi_levels.dedup();
        if self.dpi_levels.is_empty() {
            self.dpi_levels.push(800);
        }
        self.active_dpi = clamp_dpi(self.active_dpi);
        if !self.dpi_levels.contains(&self.active_dpi) {
            self.active_dpi = self.dpi_levels[0];
        }
        self.default_dpi = clamp_dpi(self.default_dpi);
        if !self.dpi_levels.contains(&self.default_dpi) {
            self.default_dpi = self.dpi_levels[0];
        }
        self.shift_dpi = clamp_dpi(self.shift_dpi);
        self.report_rate_hz = normalize_report_rate(self.report_rate_hz);
    }

    pub fn step_dpi_up(&mut self) -> u16 {
        if let Some(pos) = self.dpi_levels.iter().position(|&d| d == self.active_dpi) {
            if pos + 1 < self.dpi_levels.len() {
                self.active_dpi = self.dpi_levels[pos + 1];
            }
        } else if let Some(&next) = self.dpi_levels.iter().find(|&&d| d > self.active_dpi) {
            self.active_dpi = next;
        }
        self.active_dpi
    }

    pub fn step_dpi_down(&mut self) -> u16 {
        if let Some(pos) = self.dpi_levels.iter().position(|&d| d == self.active_dpi) {
            if pos > 0 {
                self.active_dpi = self.dpi_levels[pos - 1];
            }
        } else if let Some(&prev) = self.dpi_levels.iter().rev().find(|&&d| d < self.active_dpi) {
            self.active_dpi = prev;
        }
        self.active_dpi
    }

    pub fn cycle_dpi(&mut self) -> u16 {
        if self.dpi_levels.is_empty() {
            return self.active_dpi;
        }
        let next_idx = match self.dpi_levels.iter().position(|&d| d == self.active_dpi) {
            Some(pos) => (pos + 1) % self.dpi_levels.len(),
            None => 0,
        };
        self.active_dpi = self.dpi_levels[next_idx];
        self.active_dpi
    }

    pub fn reset_to_default_dpi(&mut self) -> u16 {
        self.active_dpi = self.default_dpi;
        self.active_dpi
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profile {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub executables: Vec<String>,
    pub sensor: SensorConfig,
    pub buttons: ButtonConfig,
    #[serde(default)]
    pub macros: Vec<MacroDef>,
    #[serde(default, rename = "luaScriptPath")]
    pub lua_script_path: Option<String>,
    #[serde(default, rename = "luaScripts")]
    pub lua_scripts: Vec<LuaScriptEntry>,
}

impl Profile {
    pub fn desktop_default() -> Self {
        Self {
            id: "desktop-default".to_string(),
            name: "Рабочий стол".to_string(),
            executables: Vec::new(),
            sensor: SensorConfig::default(),
            buttons: ButtonConfig {
                normal: ButtonLayer {
                    g1: ButtonAction::Mouse {
                        action: MouseAction::LeftClick,
                    },
                    g2: ButtonAction::Mouse {
                        action: MouseAction::RightClick,
                    },
                    g3: ButtonAction::Mouse {
                        action: MouseAction::MiddleClick,
                    },
                    g4: ButtonAction::Disabled,
                    g5: ButtonAction::System {
                        action: SystemAction::SwitchApps,
                        path: None,
                        args: None,
                    },
                    g6: ButtonAction::System {
                        action: SystemAction::TaskManager,
                        path: None,
                        args: None,
                    },
                },
                g_shift: ButtonLayer::default_gshift(),
            },
            macros: vec![MacroDef::new("Пример макроса (Ctrl+C)")],
            lua_script_path: None,
            lua_scripts: Vec::new(),
        }
    }

    pub fn new_custom(name: impl Into<String>) -> Self {
        Self {
            id: format!("profile-{}", &Uuid::new_v4().to_string()[..8]),
            name: name.into(),
            executables: Vec::new(),
            sensor: SensorConfig::default(),
            buttons: ButtonConfig::default(),
            macros: Vec::new(),
            lua_script_path: None,
            lua_scripts: Vec::new(),
        }
    }

    pub fn duplicate(&self, new_name: impl Into<String>) -> Self {
        let mut cloned = self.clone();
        cloned.id = format!("profile-{}", &Uuid::new_v4().to_string()[..8]);
        cloned.name = new_name.into();
        cloned
    }

    /// Checks whether this profile matches an executable path or basename (case-insensitive).
    pub fn matches_executable(&self, exe_path: &str) -> bool {
        let exe_lower = exe_path.to_lowercase();
        let exe_name = Path::new(exe_path)
            .file_name()
            .and_then(|n| n.to_str())
            .map(|s| s.to_lowercase())
            .unwrap_or_default();

        self.executables.iter().any(|bound| {
            let b = bound.trim().to_lowercase();
            if b.is_empty() {
                return false;
            }
            if b.contains('\\') || b.contains('/') {
                exe_lower == b
            } else {
                exe_name == b
            }
        })
    }

    /// Returns a list of features in this profile that cannot be stored inside onboard hardware memory.
    pub fn onboard_incompatibilities(&self) -> Vec<String> {
        let mut warnings = Vec::new();
        for btn in ButtonId::ALL {
            let act = self.buttons.normal.get(btn);
            if !act.is_onboard_compatible() {
                warnings.push(format!(
                    "Кнопка {}: действие «{}» не поддерживается встроенной памятью",
                    btn.short_name(),
                    act.summary(&self.macros)
                ));
            }
        }
        let has_gshift_overrides = ButtonId::ALL
            .iter()
            .any(|&b| !matches!(self.buttons.g_shift.get(b), ButtonAction::Inherit));
        if has_gshift_overrides {
            warnings.push(
                "Слой G-Shift работает только в программном режиме (встроенная память использует базовый слой).".to_string(),
            );
        }
        if self.lua_script_path.is_some() || self.lua_scripts.iter().any(|s| s.enabled) {
            warnings.push(
                "Lua-скрипты не выполняются во встроенной памяти (требуется программный режим)."
                    .to_string(),
            );
        }
        warnings
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LowBatteryConfig {
    pub enabled: bool,
    #[serde(rename = "thresholdPercent")]
    pub threshold_percent: u8,
}

impl Default for LowBatteryConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            threshold_percent: 15,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IntegrationsConfig {
    #[serde(default = "default_obs_url", rename = "obsWebsocketUrl")]
    pub obs_websocket_url: String,
    #[serde(default, rename = "obsPassword")]
    pub obs_password: String,
    #[serde(default = "default_discord_mute", rename = "discordMuteShortcut")]
    pub discord_mute_shortcut: String,
    #[serde(default = "default_discord_deafen", rename = "discordDeafenShortcut")]
    pub discord_deafen_shortcut: String,
}

fn default_obs_url() -> String {
    "ws://127.0.0.1:4455".to_string()
}

fn default_discord_mute() -> String {
    "Ctrl+Shift+M".to_string()
}

fn default_discord_deafen() -> String {
    "Ctrl+Shift+D".to_string()
}

impl Default for IntegrationsConfig {
    fn default() -> Self {
        Self {
            obs_websocket_url: default_obs_url(),
            obs_password: String::new(),
            discord_mute_shortcut: default_discord_mute(),
            discord_deafen_shortcut: default_discord_deafen(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GlobalSettings {
    #[serde(rename = "swapPrimaryButtons")]
    pub swap_primary_buttons: bool,
    #[serde(rename = "autoProfileSwitching")]
    pub auto_profile_switching: bool,
    #[serde(rename = "persistentProfileId")]
    pub persistent_profile_id: String,
    #[serde(rename = "onboardMemoryMode")]
    pub onboard_memory_mode: bool,
    #[serde(rename = "lowBatteryNotification")]
    pub low_battery_notification: LowBatteryConfig,
    #[serde(default)]
    pub integrations: IntegrationsConfig,
}

impl Default for GlobalSettings {
    fn default() -> Self {
        Self {
            swap_primary_buttons: false,
            auto_profile_switching: false,
            persistent_profile_id: "desktop-default".to_string(),
            onboard_memory_mode: false,
            low_battery_notification: LowBatteryConfig::default(),
            integrations: IntegrationsConfig::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppConfig {
    pub version: String,
    pub global: GlobalSettings,
    pub profiles: Vec<Profile>,
    /// Local mirror of onboard slot metadata (Slot 1..5).
    #[serde(default, rename = "onboardSlots")]
    pub onboard_slots: BTreeMap<u8, OnboardSlotInfo>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OnboardSlotInfo {
    pub slot_index: u8,
    pub enabled: bool,
    pub label: String,
    pub dpi_levels: Vec<u16>,
    pub default_dpi_index: u8,
    pub report_rate_hz: u16,
    pub buttons: ButtonLayer,
}

impl OnboardSlotInfo {
    pub fn factory_default(slot_index: u8) -> Self {
        Self {
            slot_index,
            enabled: slot_index == 1,
            label: format!("Заводской слот {}", slot_index),
            dpi_levels: vec![400, 800, 1600, 3200],
            default_dpi_index: 1,
            report_rate_hz: 1000,
            buttons: ButtonLayer::default_normal(),
        }
    }

    pub fn from_profile(slot_index: u8, profile: &Profile) -> Self {
        let mut levels = profile.sensor.dpi_levels.clone();
        if levels.is_empty() {
            levels.push(800);
        }
        let default_idx = levels
            .iter()
            .position(|&d| d == profile.sensor.default_dpi)
            .unwrap_or(0) as u8;
        Self {
            slot_index,
            enabled: true,
            label: profile.name.clone(),
            dpi_levels: levels,
            default_dpi_index: default_idx,
            report_rate_hz: profile.sensor.report_rate_hz,
            buttons: profile.buttons.normal.clone(),
        }
    }
}

impl Default for AppConfig {
    fn default() -> Self {
        let mut onboard_slots = BTreeMap::new();
        for slot in 1..=5 {
            onboard_slots.insert(slot, OnboardSlotInfo::factory_default(slot));
        }
        Self {
            version: "1.0".to_string(),
            global: GlobalSettings::default(),
            profiles: vec![Profile::desktop_default()],
            onboard_slots,
        }
    }
}

impl AppConfig {
    pub fn default_config_path() -> PathBuf {
        if let Some(proj) = ProjectDirs::from("io", "herotune", "HeroTune") {
            proj.config_dir().join("config.json")
        } else {
            PathBuf::from("herotune_config.json")
        }
    }

    pub fn load_or_default(path: &Path) -> Self {
        match fs::read_to_string(path) {
            Ok(text) => match serde_json::from_str::<AppConfig>(&text) {
                Ok(mut cfg) => {
                    cfg.sanitize();
                    cfg
                }
                Err(e) => {
                    log::warn!("Ошибка парсинга конфигурации {:?}: {}. Используются настройки по умолчанию.", path, e);
                    Self::default()
                }
            },
            Err(_) => {
                let cfg = Self::default();
                let _ = cfg.save(path);
                cfg
            }
        }
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("Не удалось создать папку: {}", e))?;
        }
        let json = serde_json::to_string_pretty(self)
            .map_err(|e| format!("Ошибка сериализации JSON: {}", e))?;
        fs::write(path, json).map_err(|e| format!("Ошибка записи файла {:?}: {}", path, e))
    }

    pub fn sanitize(&mut self) {
        if self.profiles.is_empty() {
            self.profiles.push(Profile::desktop_default());
        }
        for p in &mut self.profiles {
            p.sensor.sanitize();
            // Ensure legacy luaScriptPath is synced into lua_scripts if needed
            if let Some(path) = p.lua_script_path.clone() {
                if !p.lua_scripts.iter().any(|s| s.path.as_deref() == Some(path.as_str())) {
                    let source = fs::read_to_string(&path).unwrap_or_default();
                    let name = Path::new(&path)
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("script.lua")
                        .to_string();
                    p.lua_scripts.push(LuaScriptEntry {
                        id: format!("lua-{}", &Uuid::new_v4().to_string()[..8]),
                        name,
                        enabled: true,
                        path: Some(path),
                        source,
                    });
                }
            }
        }
        if !self.profiles.iter().any(|p| p.id == self.global.persistent_profile_id) {
            self.global.persistent_profile_id = self.profiles[0].id.clone();
        }
        for slot in 1..=5 {
            self.onboard_slots
                .entry(slot)
                .or_insert_with(|| OnboardSlotInfo::factory_default(slot));
        }
    }

    pub fn profile_by_id(&self, id: &str) -> Option<&Profile> {
        self.profiles.iter().find(|p| p.id == id)
    }

    pub fn profile_by_id_mut(&mut self, id: &str) -> Option<&mut Profile> {
        self.profiles.iter_mut().find(|p| p.id == id)
    }

    pub fn export_profile(&self, profile_id: &str, dest: &Path) -> Result<(), String> {
        let profile = self
            .profile_by_id(profile_id)
            .ok_or_else(|| "Профиль не найден".to_string())?;
        let json = serde_json::to_string_pretty(profile)
            .map_err(|e| format!("Ошибка сериализации: {}", e))?;
        fs::write(dest, json).map_err(|e| format!("Ошибка записи: {}", e))
    }

    pub fn import_profile(&mut self, src: &Path) -> Result<String, String> {
        let text = fs::read_to_string(src).map_err(|e| format!("Ошибка чтения файла: {}", e))?;
        let mut profile: Profile = serde_json::from_str(&text)
            .map_err(|e| format!("Неверный формат файла профиля: {}", e))?;
        profile.id = format!("profile-{}", &Uuid::new_v4().to_string()[..8]);
        profile.sensor.sanitize();
        let id = profile.id.clone();
        self.profiles.push(profile);
        Ok(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_dpi_clamping_and_step() {
        assert_eq!(clamp_dpi(50), 100);
        assert_eq!(clamp_dpi(100), 100);
        assert_eq!(clamp_dpi(820), 800);
        assert_eq!(clamp_dpi(825), 850);
        assert_eq!(clamp_dpi(25_600), 25_600);
        assert_eq!(clamp_dpi(30_000), 25_600);
    }

    #[test]
    fn test_left_click_validation() {
        let mut layer = ButtonLayer::default_normal();
        assert!(layer.validate_has_primary_click().is_ok());

        layer.set(ButtonId::G1, ButtonAction::Disabled);
        assert!(layer.validate_has_primary_click().is_err());

        // Assigning LeftClick to G2 restores validity
        layer.set(
            ButtonId::G2,
            ButtonAction::Mouse {
                action: MouseAction::LeftClick,
            },
        );
        assert!(layer.validate_has_primary_click().is_ok());
    }

    #[test]
    fn test_spec_json_roundtrip() {
        let cfg = AppConfig::default();
        let json = serde_json::to_string_pretty(&cfg).unwrap();
        let parsed: AppConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(cfg.version, parsed.version);
        assert_eq!(cfg.profiles.len(), parsed.profiles.len());
        assert_eq!(cfg.profiles[0].sensor.dpi_levels, vec![800, 1600, 1700, 3200, 6100]);
    }

    #[test]
    fn test_dpi_stepping_and_cycle() {
        let mut sensor = SensorConfig::default();
        sensor.active_dpi = 1700;
        assert_eq!(sensor.step_dpi_up(), 3200);
        assert_eq!(sensor.step_dpi_up(), 6100);
        assert_eq!(sensor.step_dpi_up(), 6100); // stays at max
        assert_eq!(sensor.cycle_dpi(), 800); // wraps around
        assert_eq!(sensor.step_dpi_down(), 800); // stays at min
        assert_eq!(sensor.reset_to_default_dpi(), 1700);
    }
}
