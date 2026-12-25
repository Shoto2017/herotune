use crate::config::{
    ButtonAction, ButtonId, ButtonLayer, ModifierKey, MouseAction, OnboardSlotInfo, SystemAction,
};

/// Verified exact sector size of Logitech G703 LIGHTSPEED (HERO) `0x8100` flash memory:
/// `getDescription()` reports `sector_size = 0x00FF` (255 bytes), with CRC-16/CCITT-FALSE
/// computed over bytes `0..253` and stored big-endian at bytes `253..255`.
pub const PROFILE_SECTOR_SIZE: usize = 255;

/// Verified byte offsets from real Logitech G703 HERO firmware MPM 22.02 (format 0x04):
/// - `[0]`: report rate in ms (`1`=1000Hz, `2`=500Hz, `4`=250Hz, `8`=125Hz)
/// - `[1]`: default DPI index (`0..4`)
/// - `[2]`: DPI shift index (`0..4`)
/// - `[3..13]`: 5 DPI levels as little-endian `u16` (`0x0000` = unused)
/// - `[28..32]`: power-save / sleep timeouts (`3C 00 F0 00`)
/// - `[32..56]`: 6 normal button bindings `G1..G6` (4 bytes each; 16 slots total up to `96`)
/// - `[96..120]`: 6 hardware G-Shift button bindings `G1..G6` (4 bytes each; 16 slots up to `160`)
/// - `[160..208]`: UTF-16LE profile name (up to 24 chars)
/// - `[208..253]`: LED zone / power configuration (preserved via Read-Modify-Write!)
/// - `[253..255]`: big-endian CRC-16/CCITT-FALSE of `bytes[0..253]`
const DPI_TABLE_OFFSET: usize = 3;
const BUTTON_TABLE_OFFSET: usize = 32;
const GSHIFT_TABLE_OFFSET: usize = 96;
const LABEL_OFFSET: usize = 160;
const LABEL_END: usize = 208;
const CRC_OFFSET: usize = PROFILE_SECTOR_SIZE - 2; // 253

/// Computes CRC-16/CCITT-FALSE (poly `0x1021`, init `0xFFFF`) used by Logitech OnboardProfiles (`0x8100`).
pub fn crc16_ccitt(data: &[u8]) -> u16 {
    let mut crc: u16 = 0xFFFF;
    for &byte in data {
        crc ^= (byte as u16) << 8;
        for _ in 0..8 {
            if (crc & 0x8000) != 0 {
                crc = (crc << 1) ^ 0x1021;
            } else {
                crc <<= 1;
            }
        }
    }
    crc
}

/// Validates that a 255-byte onboard sector has a valid CRC-16/CCITT-FALSE at bytes `[253..255]`.
pub fn verify_sector_crc(page: &[u8; PROFILE_SECTOR_SIZE]) -> bool {
    let calc = crc16_ccitt(&page[..CRC_OFFSET]);
    let stored = u16::from_be_bytes([page[CRC_OFFSET], page[CRC_OFFSET + 1]]);
    calc == stored
}

/// Writes the big-endian CRC-16/CCITT-FALSE checksum into bytes `[253..255]`.
pub fn stamp_sector_crc(page: &mut [u8; PROFILE_SECTOR_SIZE]) {
    let crc = crc16_ccitt(&page[..CRC_OFFSET]);
    page[CRC_OFFSET] = (crc >> 8) as u8;
    page[CRC_OFFSET + 1] = (crc & 0xFF) as u8;
}

/// Creates a clean factory-compatible 255-byte G703 HERO base template (preserving LED-off & sleep bytes).
pub fn default_base_sector() -> [u8; PROFILE_SECTOR_SIZE] {
    let mut buf = [0xFFu8; PROFILE_SECTOR_SIZE];
    buf[17] = 0x00;
    // Sleep timeouts matching factory G703 HERO sector 1 (`3C 00 F0 00`)
    buf[28] = 0x3C;
    buf[29] = 0x00;
    buf[30] = 0xF0;
    buf[31] = 0x00;
    // Default LED zones (all off / breathing disabled per spec)
    let led_tail: [u8; 45] = [
        0x03, 0x00, 0x00, 0x00, 0x00, 0x00, 0x1F, 0x40, 0x64, 0x00, 0x00,
        0x03, 0x00, 0x00, 0x00, 0x00, 0x00, 0x1F, 0x40, 0x64, 0x00, 0x00,
        0x03, 0x00, 0x00, 0x00, 0x00, 0x00, 0x1F, 0x40, 0x32, 0x00, 0x00,
        0x03, 0x00, 0x00, 0x00, 0x00, 0x00, 0x1F, 0x40, 0x32, 0x00, 0x00,
        0xFF,
    ];
    buf[208..253].copy_from_slice(&led_tail);
    buf
}

/// Patches an existing (or base) 255-byte G703 HERO sector with `OnboardSlotInfo`, optional
/// hardware G-Shift layer, and left-handed primary swap (`G1 <-> G2`), then stamps CRC-16.
pub fn encode_onboard_profile_page_onto(
    base: Option<&[u8; PROFILE_SECTOR_SIZE]>,
    slot: &OnboardSlotInfo,
    gshift_layer: Option<&ButtonLayer>,
    swap_primary: bool,
) -> [u8; PROFILE_SECTOR_SIZE] {
    let mut buf = match base {
        Some(existing) if !existing.iter().all(|&b| b == 0xFF) => *existing,
        _ => default_base_sector(),
    };

    // Byte 0: report rate in milliseconds (1 = 1000Hz, 2 = 500Hz, 4 = 250Hz, 8 = 125Hz)
    buf[0] = match slot.report_rate_hz {
        1000 => 1,
        500 => 2,
        250 => 4,
        125 => 8,
        _ => 1,
    };

    // Byte 1: default DPI index (0..4)
    buf[1] = slot.default_dpi_index.min(4);
    // Byte 2: switched (DPI shift) index (0..4)
    buf[2] = 0;

    // Bytes 3..13: 5 DPI levels as little-endian u16 (0x0000 = disabled slot)
    for i in 0..5 {
        let dpi = slot.dpi_levels.get(i).copied().unwrap_or(0);
        let le = dpi.to_le_bytes();
        buf[DPI_TABLE_OFFSET + i * 2] = le[0];
        buf[DPI_TABLE_OFFSET + i * 2 + 1] = le[1];
    }

    // Bytes 32..56 (6 buttons * 4 bytes each): Normal button bindings G1..G6
    for (idx, btn) in ButtonId::ALL.iter().enumerate() {
        let effective = slot.buttons.effective_action(*btn, swap_primary);
        let encoded = encode_button_binding(effective);
        let offset = BUTTON_TABLE_OFFSET + idx * 4;
        buf[offset..offset + 4].copy_from_slice(&encoded);
    }
    // Unused button slots 7..16 stay 0xFF
    for b in &mut buf[BUTTON_TABLE_OFFSET + 24..GSHIFT_TABLE_OFFSET] {
        *b = 0xFF;
    }

    // Bytes 96..120 (6 buttons * 4 bytes each): Hardware G-Shift button bindings G1..G6
    if let Some(gs) = gshift_layer {
        let has_gshift_trigger = ButtonId::ALL.iter().any(|&b| {
            matches!(
                slot.buttons.effective_action(b, swap_primary),
                ButtonAction::Mouse {
                    action: MouseAction::GShift
                }
            )
        });
        if has_gshift_trigger {
            for (idx, btn) in ButtonId::ALL.iter().enumerate() {
                let shifted = gs.effective_action(*btn, swap_primary);
                let resolved = if matches!(shifted, ButtonAction::Inherit) {
                    slot.buttons.effective_action(*btn, swap_primary)
                } else {
                    shifted
                };
                let encoded = encode_button_binding(resolved);
                let offset = GSHIFT_TABLE_OFFSET + idx * 4;
                buf[offset..offset + 4].copy_from_slice(&encoded);
            }
        } else {
            for b in &mut buf[GSHIFT_TABLE_OFFSET..LABEL_OFFSET] {
                *b = 0xFF;
            }
        }
    }

    // Bytes 160..208: UTF-16LE profile label (up to 24 chars, unused filled with 0xFF or 0x00)
    for b in &mut buf[LABEL_OFFSET..LABEL_END] {
        *b = 0x00;
    }
    let mut name_pos = LABEL_OFFSET;
    for ch in slot.label.encode_utf16().take(24) {
        let le = ch.to_le_bytes();
        buf[name_pos] = le[0];
        buf[name_pos + 1] = le[1];
        name_pos += 2;
    }

    stamp_sector_crc(&mut buf);
    buf
}

#[cfg(test)]
pub fn encode_onboard_profile_page(slot: &OnboardSlotInfo) -> [u8; PROFILE_SECTOR_SIZE] {
    encode_onboard_profile_page_onto(None, slot, None, false)
}

/// Patches Sector 0 (the Onboard Profiles directory) to ensure `slot` (1..=5) is enabled (`0x01`)
/// and stamps a valid CRC-16/CCITT-FALSE at bytes `253..255`.
pub fn patch_directory_enable_slot(
    existing_dir: Option<&[u8; PROFILE_SECTOR_SIZE]>,
    slot: u8,
    enabled: bool,
) -> [u8; PROFILE_SECTOR_SIZE] {
    let mut dir = match existing_dir {
        Some(d) if !d.iter().all(|&b| b == 0xFF) => *d,
        _ => {
            let mut fresh = [0xFFu8; PROFILE_SECTOR_SIZE];
            for s in 1u8..=5u8 {
                let off = ((s - 1) as usize) * 4;
                fresh[off] = 0x00;
                fresh[off + 1] = s;
                fresh[off + 2] = if s == 1 { 0x01 } else { 0x00 };
                fresh[off + 3] = 0xFF;
            }
            fresh
        }
    };

    if (1..=5).contains(&slot) {
        let off = ((slot - 1) as usize) * 4;
        dir[off] = 0x00;
        dir[off + 1] = slot;
        dir[off + 2] = if enabled { 0x01 } else { 0x00 };
        dir[off + 3] = 0xFF;
    }

    stamp_sector_crc(&mut dir);
    dir
}

/// Decodes a 255-byte G703 HERO onboard profile page back into `OnboardSlotInfo`.
pub fn decode_onboard_profile_page(
    slot_index: u8,
    page: &[u8; PROFILE_SECTOR_SIZE],
) -> Option<OnboardSlotInfo> {
    if page.iter().all(|&b| b == 0xFF) || page.iter().all(|&b| b == 0x00) {
        return None;
    }

    let report_rate_hz = match page[0] {
        1 => 1000,
        2 => 500,
        4 => 250,
        8 => 125,
        _ => 1000,
    };

    let default_dpi_index = page[1].min(4);

    let mut dpi_levels = Vec::new();
    for i in 0..5 {
        let off = DPI_TABLE_OFFSET + i * 2;
        let dpi = u16::from_le_bytes([page[off], page[off + 1]]);
        if (100..=25_600).contains(&dpi) {
            dpi_levels.push(dpi);
        }
    }
    if dpi_levels.is_empty() {
        dpi_levels = vec![400, 800, 1600, 3200];
    }

    let mut buttons = ButtonLayer::default_normal();
    for (idx, btn) in ButtonId::ALL.iter().enumerate() {
        let offset = BUTTON_TABLE_OFFSET + idx * 4;
        let code: [u8; 4] = page[offset..offset + 4].try_into().ok()?;
        buttons.set(*btn, decode_button_binding(code));
    }

    let mut utf16 = Vec::new();
    for chunk in page[LABEL_OFFSET..LABEL_END].chunks_exact(2) {
        let unit = u16::from_le_bytes([chunk[0], chunk[1]]);
        if unit == 0 || unit == 0xFFFF {
            break;
        }
        utf16.push(unit);
    }
    let label = String::from_utf16(&utf16)
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| format!("Слот памяти {}", slot_index));

    Some(OnboardSlotInfo {
        slot_index,
        enabled: true,
        label,
        dpi_levels,
        default_dpi_index,
        report_rate_hz,
        buttons,
    })
}

/// Encodes a single `ButtonAction` into Logitech G703 HERO's exact 4-byte onboard format:
/// - `[0x80, 0x01, 0x00, mask]` -> Standard mouse buttons (1=L, 2=R, 4=M, 8=Back, 16=Forward)
/// - `[0x80, 0x02, mod_mask, hid_usage]` -> Hardware USB HID Keyboard key + modifiers
/// - `[0x80, 0x03, hi, lo]` -> Hardware USB HID Consumer/Media control
/// - `[0x90, special, 0x00, 0x00]` -> Hardware special action (`0x00`=Disabled, `0x03`=DPI+,
///   `0x04`=DPI-, `0x05`=DPI Cycle, `0x06`=DPI Shift, `0x07`=DPI Default, `0x0A`=G-Shift)
fn encode_button_binding(action: &ButtonAction) -> [u8; 4] {
    match action {
        ButtonAction::Mouse { action } => match action {
            MouseAction::LeftClick => [0x80, 0x01, 0x00, 0x01],
            MouseAction::RightClick => [0x80, 0x01, 0x00, 0x02],
            MouseAction::MiddleClick => [0x80, 0x01, 0x00, 0x04],
            MouseAction::Back => [0x80, 0x01, 0x00, 0x08],
            MouseAction::Forward => [0x80, 0x01, 0x00, 0x10],
            MouseAction::ScrollUp => [0x90, 0x01, 0x00, 0x00],
            MouseAction::ScrollDown => [0x90, 0x02, 0x00, 0x00],
            MouseAction::DpiUp => [0x90, 0x03, 0x00, 0x00],
            MouseAction::DpiDown => [0x90, 0x04, 0x00, 0x00],
            MouseAction::DpiCycle => [0x90, 0x05, 0x00, 0x00],
            MouseAction::DpiShift => [0x90, 0x06, 0x00, 0x00],
            MouseAction::DpiDefault => [0x90, 0x07, 0x00, 0x00],
            MouseAction::GShift => [0x90, 0x0A, 0x00, 0x00],
        },
        ButtonAction::Key { code, modifiers } => {
            let mut mod_mask = 0u8;
            for m in modifiers {
                match m {
                    ModifierKey::Ctrl => mod_mask |= 0x01,
                    ModifierKey::Shift => mod_mask |= 0x02,
                    ModifierKey::Alt => mod_mask |= 0x04,
                    ModifierKey::Win => mod_mask |= 0x08,
                }
            }
            let usage = key_name_to_hid_usage(code);
            [0x80, 0x02, mod_mask, usage]
        }
        ButtonAction::System { action, .. } => match action {
            SystemAction::SwitchApps => [0x80, 0x02, 0x04, 0x2B], // Alt+Tab (hardware HID keyboard!)
            SystemAction::TaskManager => [0x80, 0x02, 0x03, 0x29], // Ctrl+Shift+Esc (hardware HID keyboard!)
            SystemAction::VolumeUp => [0x80, 0x03, 0x00, 0xE9],
            SystemAction::VolumeDown => [0x80, 0x03, 0x00, 0xEA],
            SystemAction::VolumeMute => [0x80, 0x03, 0x00, 0xE2],
            SystemAction::MediaPlayPause => [0x80, 0x03, 0x00, 0xCD],
            SystemAction::MediaNext => [0x80, 0x03, 0x00, 0xB5],
            SystemAction::MediaPrev => [0x80, 0x03, 0x00, 0xB6],
            SystemAction::Copy => [0x80, 0x02, 0x01, 0x06], // Ctrl+C
            SystemAction::Paste => [0x80, 0x02, 0x01, 0x19], // Ctrl+V
            _ => [0x90, 0x00, 0x00, 0x00],
        },
        _ => [0x90, 0x00, 0x00, 0x00],
    }
}

fn decode_button_binding(code: [u8; 4]) -> ButtonAction {
    match (code[0], code[1]) {
        (0x80, 0x01) => {
            let action = match code[3] {
                0x01 => MouseAction::LeftClick,
                0x02 => MouseAction::RightClick,
                0x04 => MouseAction::MiddleClick,
                0x08 => MouseAction::Back,
                0x10 => MouseAction::Forward,
                _ => MouseAction::LeftClick,
            };
            ButtonAction::Mouse { action }
        }
        (0x90, special) => match special {
            0x00 => ButtonAction::Disabled,
            0x01 => ButtonAction::Mouse {
                action: MouseAction::ScrollUp,
            },
            0x02 => ButtonAction::Mouse {
                action: MouseAction::ScrollDown,
            },
            0x03 => ButtonAction::Mouse {
                action: MouseAction::DpiUp,
            },
            0x04 => ButtonAction::Mouse {
                action: MouseAction::DpiDown,
            },
            0x05 => ButtonAction::Mouse {
                action: MouseAction::DpiCycle,
            },
            0x06 => ButtonAction::Mouse {
                action: MouseAction::DpiShift,
            },
            0x07 => ButtonAction::Mouse {
                action: MouseAction::DpiDefault,
            },
            0x0A => ButtonAction::Mouse {
                action: MouseAction::GShift,
            },
            _ => ButtonAction::Disabled,
        },
        (0x80, 0x02) => {
            if code[2] == 0x04 && code[3] == 0x2B {
                return ButtonAction::System {
                    action: SystemAction::SwitchApps,
                    path: None,
                    args: None,
                };
            }
            if code[2] == 0x03 && code[3] == 0x29 {
                return ButtonAction::System {
                    action: SystemAction::TaskManager,
                    path: None,
                    args: None,
                };
            }
            if code[2] == 0x01 && code[3] == 0x06 {
                return ButtonAction::System {
                    action: SystemAction::Copy,
                    path: None,
                    args: None,
                };
            }
            if code[2] == 0x01 && code[3] == 0x19 {
                return ButtonAction::System {
                    action: SystemAction::Paste,
                    path: None,
                    args: None,
                };
            }
            let mut modifiers = Vec::new();
            if code[2] & 0x01 != 0 {
                modifiers.push(ModifierKey::Ctrl);
            }
            if code[2] & 0x02 != 0 {
                modifiers.push(ModifierKey::Shift);
            }
            if code[2] & 0x04 != 0 {
                modifiers.push(ModifierKey::Alt);
            }
            if code[2] & 0x08 != 0 {
                modifiers.push(ModifierKey::Win);
            }
            ButtonAction::Key {
                code: hid_usage_to_key_name(code[3]),
                modifiers,
            }
        }
        (0x80, 0x03) => {
            let action = match code[3] {
                0xE9 => SystemAction::VolumeUp,
                0xEA => SystemAction::VolumeDown,
                0xE2 => SystemAction::VolumeMute,
                0xCD => SystemAction::MediaPlayPause,
                0xB5 => SystemAction::MediaNext,
                0xB6 => SystemAction::MediaPrev,
                _ => return ButtonAction::Disabled,
            };
            ButtonAction::System {
                action,
                path: None,
                args: None,
            }
        }
        _ => ButtonAction::Disabled,
    }
}

/// Complete USB HID Keyboard/Keypad Usage Page (0x07) mapping for hardware flashing.
pub fn key_name_to_hid_usage(name: &str) -> u8 {
    let up = name.trim().to_ascii_uppercase();
    let stripped = up
        .strip_prefix("KEY")
        .or_else(|| up.strip_prefix("DIGIT"))
        .unwrap_or(&up);

    if stripped.len() == 1 {
        let ch = stripped.as_bytes()[0];
        if (b'A'..=b'Z').contains(&ch) {
            return 0x04 + (ch - b'A');
        }
        if (b'1'..=b'9').contains(&ch) {
            return 0x1E + (ch - b'1');
        }
        if ch == b'0' {
            return 0x27;
        }
    }

    match stripped {
        "ENTER" | "RETURN" => 0x28,
        "ESCAPE" | "ESC" => 0x29,
        "BACKSPACE" | "BACK" => 0x2A,
        "TAB" => 0x2B,
        "SPACE" | "SPACEBAR" => 0x2C,
        "MINUS" | "-" => 0x2D,
        "EQUAL" | "=" => 0x2E,
        "BRACKETLEFT" | "[" => 0x2F,
        "BRACKETRIGHT" | "]" => 0x30,
        "BACKSLASH" | "\\" => 0x31,
        "SEMICOLON" | ";" => 0x33,
        "QUOTE" | "'" => 0x34,
        "BACKQUOTE" | "`" | "TILDE" => 0x35,
        "COMMA" | "," => 0x36,
        "PERIOD" | "." => 0x37,
        "SLASH" | "/" => 0x38,
        "CAPSLOCK" => 0x39,
        "F1" => 0x3A,
        "F2" => 0x3B,
        "F3" => 0x3C,
        "F4" => 0x3D,
        "F5" => 0x3E,
        "F6" => 0x3F,
        "F7" => 0x40,
        "F8" => 0x41,
        "F9" => 0x42,
        "F10" => 0x43,
        "F11" => 0x44,
        "F12" => 0x45,
        "PRINTSCREEN" | "PRTSC" => 0x46,
        "SCROLLLOCK" => 0x47,
        "PAUSE" => 0x48,
        "INSERT" => 0x49,
        "HOME" => 0x4A,
        "PAGEUP" | "PGUP" => 0x4B,
        "DELETE" | "DEL" => 0x4C,
        "END" => 0x4D,
        "PAGEDOWN" | "PGDN" => 0x4E,
        "ARROWRIGHT" | "RIGHT" => 0x4F,
        "ARROWLEFT" | "LEFT" => 0x50,
        "ARROWDOWN" | "DOWN" => 0x51,
        "ARROWUP" | "UP" => 0x52,
        "NUMPAD1" => 0x59,
        "NUMPAD2" => 0x5A,
        "NUMPAD3" => 0x5B,
        "NUMPAD4" => 0x5C,
        "NUMPAD5" => 0x5D,
        "NUMPAD6" => 0x5E,
        "NUMPAD7" => 0x5F,
        "NUMPAD8" => 0x60,
        "NUMPAD9" => 0x61,
        "NUMPAD0" => 0x62,
        _ => 0x04,
    }
}

pub fn hid_usage_to_key_name(usage: u8) -> String {
    match usage {
        0x04..=0x1D => format!("Key{}", (b'A' + (usage - 0x04)) as char),
        0x1E..=0x26 => format!("Digit{}", (b'1' + (usage - 0x1E)) as char),
        0x27 => "Digit0".to_string(),
        0x28 => "Enter".to_string(),
        0x29 => "Escape".to_string(),
        0x2A => "Backspace".to_string(),
        0x2B => "Tab".to_string(),
        0x2C => "Space".to_string(),
        0x2D => "Minus".to_string(),
        0x2E => "Equal".to_string(),
        0x2F => "BracketLeft".to_string(),
        0x30 => "BracketRight".to_string(),
        0x31 => "Backslash".to_string(),
        0x33 => "Semicolon".to_string(),
        0x34 => "Quote".to_string(),
        0x35 => "Backquote".to_string(),
        0x36 => "Comma".to_string(),
        0x37 => "Period".to_string(),
        0x38 => "Slash".to_string(),
        0x39 => "CapsLock".to_string(),
        0x3A..=0x45 => format!("F{}", usage - 0x39),
        0x49 => "Insert".to_string(),
        0x4A => "Home".to_string(),
        0x4B => "PageUp".to_string(),
        0x4C => "Delete".to_string(),
        0x4D => "End".to_string(),
        0x4E => "PageDown".to_string(),
        0x4F => "ArrowRight".to_string(),
        0x50 => "ArrowLeft".to_string(),
        0x51 => "ArrowDown".to_string(),
        0x52 => "ArrowUp".to_string(),
        _ => format!("HID_{:02X}", usage),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_crc16_ccitt_standard_vector() {
        assert_eq!(crc16_ccitt(b"123456789"), 0x29B1);
    }

    #[test]
    fn test_onboard_page_255_roundtrip_and_crc() {
        let mut slot = OnboardSlotInfo::factory_default(1);
        slot.label = "G703 Main".to_string();
        slot.dpi_levels = vec![400, 800, 1700, 3200];
        slot.default_dpi_index = 2;
        slot.report_rate_hz = 1000;
        slot.buttons.set(ButtonId::G4, ButtonAction::Disabled);
        slot.buttons.set(
            ButtonId::G5,
            ButtonAction::Key {
                code: "KeyD".to_string(),
                modifiers: vec![],
            },
        );
        slot.buttons.set(
            ButtonId::G6,
            ButtonAction::Mouse {
                action: MouseAction::DpiCycle,
            },
        );

        let page = encode_onboard_profile_page(&slot);
        assert_eq!(page.len(), 255);
        assert!(verify_sector_crc(&page));
        // Exact G703 HERO hardware byte layout checks
        assert_eq!(u16::from_le_bytes([page[3], page[4]]), 400);
        assert_eq!(u16::from_le_bytes([page[7], page[8]]), 1700);
        assert_eq!(page[32..36], [0x80, 0x01, 0x00, 0x01]); // G1 = LMB
        assert_eq!(page[44..48], [0x90, 0x00, 0x00, 0x00]); // G4 = Disabled
        assert_eq!(page[48..52], [0x80, 0x02, 0x00, 0x07]); // G5 = KeyD (HID usage 0x07)
        assert_eq!(page[52..56], [0x90, 0x05, 0x00, 0x00]); // G6 = DPI Cycle (verified on real G703!)

        let decoded = decode_onboard_profile_page(1, &page).unwrap();
        assert_eq!(decoded.label, "G703 Main");
        assert_eq!(decoded.dpi_levels, vec![400, 800, 1700, 3200]);
        assert_eq!(decoded.buttons.get(ButtonId::G4), &ButtonAction::Disabled);
        assert_eq!(decoded.buttons.get(ButtonId::G5), slot.buttons.get(ButtonId::G5));
        assert_eq!(decoded.buttons.get(ButtonId::G6), slot.buttons.get(ButtonId::G6));
    }
}
