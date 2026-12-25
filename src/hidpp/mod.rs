pub mod onboard;
pub mod probe;

use crate::config::{clamp_dpi, normalize_report_rate, ButtonId, ButtonLayer, OnboardSlotInfo};
use hidapi::{HidApi, HidDevice};
use onboard::{
    decode_onboard_profile_page, encode_onboard_profile_page_onto, patch_directory_enable_slot,
    verify_sector_crc, PROFILE_SECTOR_SIZE,
};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::{Duration, Instant};

pub const VID_LOGITECH: u16 = 0x046D;
pub const PID_LIGHTSPEED_RECEIVER: u16 = 0xC539;
pub const PID_G703_HERO_WIRED: u16 = 0xC090;
pub const PID_G703_WIRED: u16 = 0xC087;

const REPORT_ID_SHORT: u8 = 0x10;
const REPORT_ID_LONG: u8 = 0x11;
const SHORT_LEN: usize = 7;
const LONG_LEN: usize = 20;
const SW_ID: u8 = 0x0A;

// HID++ 2.0 Feature IDs
pub const FEAT_ROOT: u16 = 0x0000;
pub const FEAT_FEATURE_SET: u16 = 0x0001;
pub const FEAT_FW_VERSION: u16 = 0x0003;
pub const FEAT_DEVICE_NAME: u16 = 0x0005;
pub const FEAT_BATTERY_STATUS: u16 = 0x1000;
pub const FEAT_BATTERY_VOLTAGE: u16 = 0x1001;
pub const FEAT_UNIFIED_BATTERY: u16 = 0x1004;
pub const FEAT_REPROG_CONTROLS_V4: u16 = 0x1B04;
pub const FEAT_WIRELESS_STATUS: u16 = 0x1D4B;
pub const FEAT_ADJUSTABLE_DPI: u16 = 0x2201;
pub const FEAT_REPORT_RATE: u16 = 0x8060;
pub const FEAT_ONBOARD_PROFILES: u16 = 0x8100;
pub const FEAT_MOUSE_BUTTON_SPY: u16 = 0x8110;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChargingStatus {
    Discharging,
    Charging,
    Full,
    Unknown,
}

impl ChargingStatus {
    pub fn label_ru(self) -> &'static str {
        match self {
            ChargingStatus::Discharging => "Разряжается",
            ChargingStatus::Charging => "Заряжается",
            ChargingStatus::Full => "Полностью заряжена",
            ChargingStatus::Unknown => "Неизвестно",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BatteryInfo {
    pub percent: u8,
    pub voltage_mv: Option<u16>,
    pub status: ChargingStatus,
}

impl BatteryInfo {
    /// Estimates remaining battery hours for G703 HERO (lighting disabled) based on report rate.
    pub fn estimated_hours_remaining(self, report_rate_hz: u16) -> f32 {
        let full_hours = match report_rate_hz {
            1000 => 60.0,
            500 => 78.0,
            250 => 95.0,
            125 => 112.0,
            _ => 60.0,
        };
        full_hours * (self.percent as f32 / 100.0)
    }
}

/// Converts Logitech HERO LiPo battery voltage (mV) to percentage using the standard discharge curve.
pub fn voltage_mv_to_percent(mv: u16) -> u8 {
    const CURVE: &[(u16, u8)] = &[
        (4186, 100),
        (4067, 90),
        (3989, 80),
        (3922, 70),
        (3859, 60),
        (3811, 50),
        (3778, 40),
        (3751, 30),
        (3717, 20),
        (3671, 10),
        (3646, 5),
        (3500, 0),
    ];
    if mv >= CURVE[0].0 {
        return 100;
    }
    if mv <= CURVE[CURVE.len() - 1].0 {
        return 0;
    }
    for win in CURVE.windows(2) {
        let (hi_v, hi_p) = win[0];
        let (lo_v, lo_p) = win[1];
        if mv <= hi_v && mv >= lo_v {
            let span_v = (hi_v - lo_v) as f32;
            let span_p = (hi_p - lo_p) as f32;
            let frac = (mv - lo_v) as f32 / span_v;
            return (lo_p as f32 + frac * span_p).round().clamp(0.0, 100.0) as u8;
        }
    }
    50
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceButtonEvent {
    Pressed(ButtonId),
    Released(ButtonId),
}

/// Real-time asynchronous events streamed from the G703 mouse over HID++ 2.0.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceLiveEvent {
    /// Physical button press/release (from `0x8110` MouseButtonSpy or `0x1B04` ReprogControlsV4).
    Button {
        event: DeviceButtonEvent,
        from_spy: bool,
    },
    /// Live battery voltage/status update pushed by mouse (`0x1001` / `0x1004` / `0x1000`).
    Battery(BatteryInfo),
    /// Live wireless link wake-up / reconnect notification (`0x1D4B`).
    WirelessReconnected,
    /// Live DPI notification (`0x2201`).
    DpiChanged(u16),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectionKind {
    LightspeedReceiver,
    UsbWired,
    VirtualDemo,
}

impl ConnectionKind {
    pub fn label_ru(self) -> &'static str {
        match self {
            ConnectionKind::LightspeedReceiver => "LIGHTSPEED (VID_046D&PID_C539)",
            ConnectionKind::UsbWired => "USB-кабель (G703 HERO)",
            ConnectionKind::VirtualDemo => "Демо-режим (мышь не подключена)",
        }
    }
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct DeviceInfo {
    pub model_name: String,
    pub firmware_version: String,
    pub connection: ConnectionKind,
    pub protocol_version: (u8, u8),
    pub supported_features: Vec<u16>,
    pub has_mouse_button_spy: bool,
    pub has_reprog_controls: bool,
}

/// Abstract interface over either a real HID++ 2.0 G703 device or a virtual demo device.
#[allow(dead_code)]
pub trait G703Device: Send {
    fn info(&self) -> DeviceInfo;
    fn is_virtual(&self) -> bool;

    fn read_battery(&mut self) -> Result<BatteryInfo, String>;
    fn get_dpi(&mut self) -> Result<(u16, u16), String>;
    fn set_dpi(&mut self, dpi: u16) -> Result<(), String>;

    fn get_report_rate(&mut self) -> Result<u16, String>;
    fn set_report_rate(&mut self, hz: u16) -> Result<(), String>;

    fn set_onboard_mode(&mut self, enabled: bool) -> Result<(), String>;
    fn get_onboard_mode(&mut self) -> Result<bool, String>;
    fn set_current_onboard_profile(&mut self, slot: u8) -> Result<(), String>;

    fn read_onboard_slot(&mut self, slot: u8) -> Result<Option<OnboardSlotInfo>, String>;
    /// Flashes a profile directly into the G703 HERO's onboard flash memory (with Read-Modify-Write,
    /// directory activation in Sector 0, CRC-16 stamp, and read-back verification!).
    fn flash_onboard_slot(
        &mut self,
        slot: u8,
        info: &OnboardSlotInfo,
        gshift_layer: Option<&ButtonLayer>,
        swap_primary: bool,
    ) -> Result<(), String>;

    fn set_button_divert(&mut self, button: ButtonId, divert: bool) -> Result<(), String>;
    fn set_button_spy(&mut self, enabled: bool) -> Result<(), String>;
    fn poll_live_events(&mut self, timeout_ms: i32) -> Vec<DeviceLiveEvent>;
}

/// Real Logitech G703 LIGHTSPEED (HERO) HID++ 2.0 implementation via `hidapi`.
/// Opens BOTH `usage=0x0002` (20-byte Long Reports) AND `usage=0x0001` (7-byte Short Reports)
/// so Windows receives `0x8110` MouseButtonSpy short reports in real time!
pub struct HidppG703 {
    dev_long: HidDevice,
    dev_short: Option<HidDevice>,
    device_index: u8,
    connection: ConnectionKind,
    model_name: String,
    firmware_version: String,
    protocol_version: (u8, u8),
    features: HashMap<u16, u8>,
    pressed_cids: HashSet<u16>,
    spy_button_mask: u16,
    queued_events: Vec<DeviceLiveEvent>,
}

impl HidppG703 {
    pub fn connect() -> Result<Self, String> {
        let api = HidApi::new().map_err(|e| format!("Ошибка инициализации hidapi: {}", e))?;

        let target_pids = [
            (PID_LIGHTSPEED_RECEIVER, ConnectionKind::LightspeedReceiver),
            (PID_G703_HERO_WIRED, ConnectionKind::UsbWired),
            (PID_G703_WIRED, ConnectionKind::UsbWired),
        ];

        for &(pid, kind) in &target_pids {
            let candidates: Vec<_> = api
                .device_list()
                .filter(|d| {
                    d.vendor_id() == VID_LOGITECH
                        && d.product_id() == pid
                        && d.usage_page() == 0xFF00
                })
                .collect();

            let long_info = candidates.iter().find(|d| d.usage() == 0x0002);
            let short_info = candidates.iter().find(|d| d.usage() == 0x0001);

            let Some(long_di) = long_info else {
                continue;
            };
            let Ok(dev_long) = long_di.open_device(&api) else {
                continue;
            };
            let dev_short = short_info.and_then(|si| si.open_device(&api).ok());
            if let Some(ref ds) = dev_short {
                let _ = ds.set_blocking_mode(false);
            }

            let indices: &[u8] = if kind == ConnectionKind::LightspeedReceiver {
                &[0x01, 0x02, 0x03, 0xFF]
            } else {
                &[0xFF, 0x01]
            };

            let mut instance = Self {
                dev_long,
                dev_short,
                device_index: 0x01,
                connection: kind,
                model_name: "Logitech G703 LIGHTSPEED (HERO)".to_string(),
                firmware_version: "—".to_string(),
                protocol_version: (2, 0),
                features: HashMap::new(),
                pressed_cids: HashSet::new(),
                spy_button_mask: 0,
                queued_events: Vec::new(),
            };

            for &dev_idx in indices {
                instance.device_index = dev_idx;
                if let Ok((major, minor)) = instance.ping() {
                    if major >= 2 {
                        instance.protocol_version = (major, minor);
                        instance.discover_all_features();
                        instance.read_identity();
                        log::info!(
                            "Подключена {} ({:?}, HID++ {}.{}, FW {}, short_chan={})",
                            instance.model_name,
                            kind,
                            major,
                            minor,
                            instance.firmware_version,
                            instance.dev_short.is_some()
                        );
                        return Ok(instance);
                    }
                }
            }
        }

        Err("Мышь Logitech G703 LIGHTSPEED (VID_046D, PID_C539) не обнаружена".to_string())
    }

    fn send_request(
        &mut self,
        feature_idx: u8,
        function_id: u8,
        params: &[u8],
    ) -> Result<[u8; LONG_LEN], String> {
        let mut packet = [0u8; LONG_LEN];
        packet[0] = REPORT_ID_LONG;
        packet[1] = self.device_index;
        packet[2] = feature_idx;
        packet[3] = ((function_id & 0x0F) << 4) | (SW_ID & 0x0F);
        let copy_len = params.len().min(LONG_LEN - 4);
        packet[4..4 + copy_len].copy_from_slice(&params[..copy_len]);

        self.dev_long
            .write(&packet)
            .map_err(|e| format!("HID++ write failed: {}", e))?;

        let deadline = Instant::now() + Duration::from_millis(500);
        let mut buf = [0u8; LONG_LEN];

        while Instant::now() < deadline {
            let remaining = deadline
                .saturating_duration_since(Instant::now())
                .as_millis()
                .max(1) as i32;
            match self.dev_long.read_timeout(&mut buf, remaining.min(60)) {
                Ok(n) if n >= SHORT_LEN => {
                    if buf[0] != REPORT_ID_SHORT && buf[0] != REPORT_ID_LONG {
                        continue;
                    }
                    if buf[1] != self.device_index {
                        continue;
                    }
                    if buf[2] == 0xFF && buf[3] == feature_idx {
                        let err_code = buf[5];
                        return Err(format!(
                            "HID++ 2.0 error 0x{:02X} on feature 0x{:02X} fn {}",
                            err_code, feature_idx, function_id
                        ));
                    }
                    if buf[2] == 0x8F {
                        return Err(format!("HID++ 1.0 error 0x{:02X}", buf[5]));
                    }
                    if buf[2] == feature_idx
                        && (buf[3] >> 4) == (function_id & 0x0F)
                        && (buf[3] & 0x0F) == SW_ID
                    {
                        return Ok(buf);
                    }
                    let live = self.parse_unsolicited_report(&buf);
                    self.queued_events.extend(live);
                }
                Ok(_) => {}
                Err(e) => return Err(format!("HID++ read error: {}", e)),
            }
        }

        Err(format!(
            "HID++ timeout waiting for feature 0x{:02X} fn {}",
            feature_idx, function_id
        ))
    }

    fn ping(&mut self) -> Result<(u8, u8), String> {
        let resp = self.send_request(0x00, 1, &[0x00, 0x00, 0x5A])?;
        Ok((resp[4], resp[5]))
    }

    fn query_feature_index(&mut self, feature_id: u16) -> Option<u8> {
        let hi = (feature_id >> 8) as u8;
        let lo = (feature_id & 0xFF) as u8;
        let resp = self.send_request(0x00, 0, &[hi, lo, 0x00]).ok()?;
        let idx = resp[4];
        if idx != 0 {
            Some(idx)
        } else {
            None
        }
    }

    fn discover_all_features(&mut self) {
        self.features.insert(FEAT_ROOT, 0);
        if let Some(fs_idx) = self.query_feature_index(FEAT_FEATURE_SET) {
            self.features.insert(FEAT_FEATURE_SET, fs_idx);
            if let Ok(cnt_resp) = self.send_request(fs_idx, 0, &[]) {
                let count = cnt_resp[4];
                for idx in 1..=count {
                    if let Ok(r) = self.send_request(fs_idx, 1, &[idx]) {
                        let fid = u16::from_be_bytes([r[4], r[5]]);
                        self.features.insert(fid, idx);
                    }
                }
                return;
            }
        }

        let well_known = [
            FEAT_FW_VERSION,
            FEAT_DEVICE_NAME,
            FEAT_BATTERY_STATUS,
            FEAT_BATTERY_VOLTAGE,
            FEAT_UNIFIED_BATTERY,
            FEAT_REPROG_CONTROLS_V4,
            FEAT_WIRELESS_STATUS,
            FEAT_ADJUSTABLE_DPI,
            FEAT_REPORT_RATE,
            FEAT_ONBOARD_PROFILES,
            FEAT_MOUSE_BUTTON_SPY,
        ];
        for fid in well_known {
            if let Some(idx) = self.query_feature_index(fid) {
                self.features.insert(fid, idx);
            }
        }
    }

    fn read_identity(&mut self) {
        if let Some(&dn_idx) = self.features.get(&FEAT_DEVICE_NAME) {
            if let Ok(len_r) = self.send_request(dn_idx, 0, &[]) {
                let len = (len_r[4] as usize).min(64);
                let mut bytes = Vec::with_capacity(len);
                let mut offset = 0usize;
                while offset < len {
                    if let Ok(chunk) = self.send_request(dn_idx, 1, &[offset as u8]) {
                        let take = (len - offset).min(16);
                        bytes.extend_from_slice(&chunk[4..4 + take]);
                        offset += take;
                    } else {
                        break;
                    }
                }
                let s = String::from_utf8_lossy(&bytes).trim().to_string();
                if !s.is_empty() {
                    self.model_name = s;
                }
            }
        }

        if let Some(&fw_idx) = self.features.get(&FEAT_FW_VERSION) {
            if let Ok(r) = self.send_request(fw_idx, 1, &[1]) {
                let prefix = String::from_utf8_lossy(&r[5..8])
                    .trim_matches('\0')
                    .to_string();
                let major = bcd_or_hex(r[8]);
                let minor = bcd_or_hex(r[9]);
                let build = u16::from_be_bytes([r[10], r[11]]);
                self.firmware_version = format!("{} {}.{:02}.{:04X}", prefix, major, minor, build);
            }
        }
    }

    fn feature_idx(&self, fid: u16) -> Result<u8, String> {
        self.features
            .get(&fid)
            .copied()
            .ok_or_else(|| format!("Функция HID++ 0x{:04X} не поддерживается устройством", fid))
    }

    /// Reads an exact 255-byte sector (`0x0000` directory or `0x0001..0x0005` profile) from G703 flash.
    fn read_raw_sector(&mut self, sector_id: u16) -> Result<[u8; PROFILE_SECTOR_SIZE], String> {
        let idx = self.feature_idx(FEAT_ONBOARD_PROFILES)?;
        let mut page = [0u8; PROFILE_SECTOR_SIZE];

        // Read bytes 0..240 in 15 chunks of 16 bytes (offsets 0x00..0xE0)
        for chunk_idx in 0..15u16 {
            let offset = chunk_idx * 16;
            let resp = self.send_request(
                idx,
                5,
                &[
                    (sector_id >> 8) as u8,
                    (sector_id & 0xFF) as u8,
                    (offset >> 8) as u8,
                    (offset & 0xFF) as u8,
                ],
            )?;
            let off = offset as usize;
            page[off..off + 16].copy_from_slice(&resp[4..20]);
        }

        // Final overlapping read at offset 239 (0x00EF) covers bytes 239..255 cleanly without exceeding 255!
        let last_off: u16 = (PROFILE_SECTOR_SIZE - 16) as u16; // 239 = 0x00EF
        let resp = self.send_request(
            idx,
            5,
            &[
                (sector_id >> 8) as u8,
                (sector_id & 0xFF) as u8,
                (last_off >> 8) as u8,
                (last_off & 0xFF) as u8,
            ],
        )?;
        page[last_off as usize..PROFILE_SECTOR_SIZE].copy_from_slice(&resp[4..20]);

        Ok(page)
    }

    /// Writes an exact 255-byte sector to G703 flash (`memoryAddrWrite` + 16×`memoryWrite` + `memoryWriteEnd`)
    /// and verifies the flashed bytes by reading back from the mouse!
    fn write_raw_sector_verified(
        &mut self,
        sector_id: u16,
        page: &[u8; PROFILE_SECTOR_SIZE],
    ) -> Result<(), String> {
        let idx = self.feature_idx(FEAT_ONBOARD_PROFILES)?;
        let count: u16 = PROFILE_SECTOR_SIZE as u16; // 255 = 0x00FF

        // 1. memoryAddrWrite (fn 6): sector, offset=0, count=255
        self.send_request(
            idx,
            6,
            &[
                (sector_id >> 8) as u8,
                (sector_id & 0xFF) as u8,
                0x00,
                0x00,
                (count >> 8) as u8,
                (count & 0xFF) as u8,
            ],
        )?;

        // 2. memoryWrite (fn 7): 15 full 16-byte chunks (bytes 0..240) + 1 final 16-byte padded chunk (bytes 240..255 + 0x00)
        for chunk_idx in 0..15 {
            let off = chunk_idx * 16;
            self.send_request(idx, 7, &page[off..off + 16])?;
        }
        let mut last_chunk = [0x00u8; 16];
        last_chunk[..15].copy_from_slice(&page[240..255]);
        self.send_request(idx, 7, &last_chunk)?;

        // 3. memoryWriteEnd (fn 8): commits flash page on the mouse!
        self.send_request(idx, 8, &[])?;

        // Give flash controller a moment to commit, then read back and verify CRC & contents
        std::thread::sleep(Duration::from_millis(25));
        let verify = self.read_raw_sector(sector_id)?;
        if !verify_sector_crc(&verify) || verify[..255] != page[..255] {
            return Err(format!(
                "Ошибка верификации прошивки сектора {}: считанные данные не совпали",
                sector_id
            ));
        }

        Ok(())
    }

    fn parse_battery_voltage_payload(p: &[u8]) -> BatteryInfo {
        let mv = u16::from_be_bytes([p[0], p[1]]);
        let flags = p[2];
        let percent = voltage_mv_to_percent(mv);
        let status = if (flags & 0x80) != 0 {
            if (flags & 0x04) != 0 || mv >= 4180 {
                ChargingStatus::Full
            } else {
                ChargingStatus::Charging
            }
        } else {
            ChargingStatus::Discharging
        };
        BatteryInfo {
            percent,
            voltage_mv: Some(mv),
            status,
        }
    }

    fn parse_unsolicited_report(&mut self, buf: &[u8]) -> Vec<DeviceLiveEvent> {
        let mut events = Vec::new();
        if buf.len() < SHORT_LEN {
            return events;
        }
        let feat_idx = buf[2];
        let func_id = buf[3] >> 4;

        // 1. MouseButtonSpy (0x8110) Event 0: real-time 16-bit button bitmask (bit 0=G1 .. bit 5=G6)
        if self.features.get(&FEAT_MOUSE_BUTTON_SPY) == Some(&feat_idx) && func_id == 0 {
            let new_mask = u16::from_le_bytes([buf[4], buf[5]]);
            let changed = new_mask ^ self.spy_button_mask;
            for (bit_idx, &btn) in ButtonId::ALL.iter().enumerate() {
                let bit = 1u16 << bit_idx;
                if (changed & bit) != 0 {
                    let ev = if (new_mask & bit) != 0 {
                        DeviceButtonEvent::Pressed(btn)
                    } else {
                        DeviceButtonEvent::Released(btn)
                    };
                    events.push(DeviceLiveEvent::Button {
                        event: ev,
                        from_spy: true,
                    });
                }
            }
            self.spy_button_mask = new_mask;
            return events;
        }

        // 2. ReprogControlsV4 (0x1B04) Event 0
        if self.features.get(&FEAT_REPROG_CONTROLS_V4) == Some(&feat_idx)
            && func_id == 0
            && buf.len() >= 12
        {
            let mut new_pressed = HashSet::new();
            for pair in buf[4..12].chunks_exact(2) {
                let cid = u16::from_be_bytes([pair[0], pair[1]]);
                if cid == 0 {
                    break;
                }
                new_pressed.insert(cid);
            }
            for &cid in new_pressed.difference(&self.pressed_cids) {
                if let Some(btn) = ButtonId::from_cid(cid) {
                    events.push(DeviceLiveEvent::Button {
                        event: DeviceButtonEvent::Pressed(btn),
                        from_spy: false,
                    });
                }
            }
            for &cid in self.pressed_cids.difference(&new_pressed) {
                if let Some(btn) = ButtonId::from_cid(cid) {
                    events.push(DeviceLiveEvent::Button {
                        event: DeviceButtonEvent::Released(btn),
                        from_spy: false,
                    });
                }
            }
            self.pressed_cids = new_pressed;
            return events;
        }

        // 3. BatteryVoltage (0x1001) Event 0
        if self.features.get(&FEAT_BATTERY_VOLTAGE) == Some(&feat_idx) && func_id == 0 {
            events.push(DeviceLiveEvent::Battery(Self::parse_battery_voltage_payload(
                &buf[4..7],
            )));
            return events;
        }

        // 4. UnifiedBattery (0x1004) Event 0
        if self.features.get(&FEAT_UNIFIED_BATTERY) == Some(&feat_idx) && func_id == 0 {
            let percent = buf[4].min(100);
            let status = match buf[6] {
                0 => ChargingStatus::Discharging,
                1 | 2 => ChargingStatus::Charging,
                3 => ChargingStatus::Full,
                _ => ChargingStatus::Unknown,
            };
            events.push(DeviceLiveEvent::Battery(BatteryInfo {
                percent,
                voltage_mv: None,
                status,
            }));
            return events;
        }

        // 5. WirelessDeviceStatus (0x1D4B) Event 0
        if self.features.get(&FEAT_WIRELESS_STATUS) == Some(&feat_idx) && func_id == 0 {
            if buf[4] == 1 {
                events.push(DeviceLiveEvent::WirelessReconnected);
            }
            return events;
        }

        // 6. AdjustableDPI (0x2201) notification
        if self.features.get(&FEAT_ADJUSTABLE_DPI) == Some(&feat_idx) {
            let dpi = u16::from_be_bytes([buf[5], buf[6]]);
            if (100..=25_600).contains(&dpi) {
                events.push(DeviceLiveEvent::DpiChanged(clamp_dpi(dpi)));
            }
        }

        events
    }
}

fn bcd_or_hex(b: u8) -> u8 {
    let hi = b >> 4;
    let lo = b & 0x0F;
    if hi <= 9 && lo <= 9 {
        hi * 10 + lo
    } else {
        b
    }
}

impl G703Device for HidppG703 {
    fn info(&self) -> DeviceInfo {
        let mut supported: Vec<u16> = self.features.keys().copied().collect();
        supported.sort_unstable();
        DeviceInfo {
            model_name: self.model_name.clone(),
            firmware_version: self.firmware_version.clone(),
            connection: self.connection,
            protocol_version: self.protocol_version,
            has_mouse_button_spy: self.features.contains_key(&FEAT_MOUSE_BUTTON_SPY),
            has_reprog_controls: self.features.contains_key(&FEAT_REPROG_CONTROLS_V4),
            supported_features: supported,
        }
    }

    fn is_virtual(&self) -> bool {
        false
    }

    fn read_battery(&mut self) -> Result<BatteryInfo, String> {
        if let Some(&idx) = self.features.get(&FEAT_BATTERY_VOLTAGE) {
            let resp = self.send_request(idx, 0, &[])?;
            return Ok(Self::parse_battery_voltage_payload(&resp[4..7]));
        }
        if let Some(&idx) = self.features.get(&FEAT_UNIFIED_BATTERY) {
            let resp = self.send_request(idx, 1, &[])?;
            let percent = resp[4].min(100);
            let status = match resp[6] {
                0 => ChargingStatus::Discharging,
                1 | 2 => ChargingStatus::Charging,
                3 => ChargingStatus::Full,
                _ => ChargingStatus::Unknown,
            };
            return Ok(BatteryInfo {
                percent,
                voltage_mv: None,
                status,
            });
        }
        if let Some(&idx) = self.features.get(&FEAT_BATTERY_STATUS) {
            let resp = self.send_request(idx, 0, &[])?;
            let percent = resp[4].min(100);
            let status = match resp[6] {
                0 => ChargingStatus::Discharging,
                1 | 2 | 4 => ChargingStatus::Charging,
                3 => ChargingStatus::Full,
                _ => ChargingStatus::Unknown,
            };
            return Ok(BatteryInfo {
                percent,
                voltage_mv: None,
                status,
            });
        }
        Err("Функция чтения батареи не обнаружена".to_string())
    }

    fn get_dpi(&mut self) -> Result<(u16, u16), String> {
        let idx = self.feature_idx(FEAT_ADJUSTABLE_DPI)?;
        let resp = self.send_request(idx, 2, &[0x00])?;
        let cur = u16::from_be_bytes([resp[5], resp[6]]);
        let def = u16::from_be_bytes([resp[7], resp[8]]);
        Ok((clamp_dpi(cur), clamp_dpi(def)))
    }

    fn set_dpi(&mut self, dpi: u16) -> Result<(), String> {
        let dpi = clamp_dpi(dpi);
        let idx = self.feature_idx(FEAT_ADJUSTABLE_DPI)?;
        let be = dpi.to_be_bytes();
        self.send_request(idx, 3, &[0x00, be[0], be[1]])?;
        Ok(())
    }

    fn get_report_rate(&mut self) -> Result<u16, String> {
        let idx = self.feature_idx(FEAT_REPORT_RATE)?;
        let resp = self.send_request(idx, 1, &[])?;
        let hz = match resp[4] {
            1 => 1000,
            2 => 500,
            4 => 250,
            8 => 125,
            _ => 1000,
        };
        Ok(hz)
    }

    fn set_report_rate(&mut self, hz: u16) -> Result<(), String> {
        let hz = normalize_report_rate(hz);
        let idx = self.feature_idx(FEAT_REPORT_RATE)?;
        let ms = match hz {
            1000 => 1,
            500 => 2,
            250 => 4,
            125 => 8,
            _ => 1,
        };
        self.send_request(idx, 2, &[ms])?;
        Ok(())
    }

    fn set_onboard_mode(&mut self, enabled: bool) -> Result<(), String> {
        let idx = self.feature_idx(FEAT_ONBOARD_PROFILES)?;
        let mode = if enabled { 0x01 } else { 0x02 };
        self.send_request(idx, 1, &[mode])?;
        Ok(())
    }

    fn get_onboard_mode(&mut self) -> Result<bool, String> {
        let idx = self.feature_idx(FEAT_ONBOARD_PROFILES)?;
        let resp = self.send_request(idx, 2, &[])?;
        Ok(resp[4] == 0x01)
    }

    fn set_current_onboard_profile(&mut self, slot: u8) -> Result<(), String> {
        if !(1..=5).contains(&slot) {
            return Err("Номер слота должен быть от 1 до 5".to_string());
        }
        let idx = self.feature_idx(FEAT_ONBOARD_PROFILES)?;
        // setCurrentProfile(0x00, slot_page_id) — page IDs are 0x0001..0x0005
        self.send_request(idx, 3, &[0x00, slot])?;
        Ok(())
    }

    fn read_onboard_slot(&mut self, slot: u8) -> Result<Option<OnboardSlotInfo>, String> {
        if !(1..=5).contains(&slot) {
            return Err("Номер слота должен быть от 1 до 5".to_string());
        }
        let page = self.read_raw_sector(slot as u16)?;
        Ok(decode_onboard_profile_page(slot, &page))
    }

    fn flash_onboard_slot(
        &mut self,
        slot: u8,
        info: &OnboardSlotInfo,
        gshift_layer: Option<&ButtonLayer>,
        swap_primary: bool,
    ) -> Result<(), String> {
        if !(1..=5).contains(&slot) {
            return Err("Номер слота должен быть от 1 до 5".to_string());
        }

        // 1. Read existing sector for safe Read-Modify-Write (preserves factory LED/power bytes)
        let existing_profile = self.read_raw_sector(slot as u16).ok();
        let patched_profile = encode_onboard_profile_page_onto(
            existing_profile.as_ref(),
            info,
            gshift_layer,
            swap_primary,
        );

        // 2. Write profile sector (1..5) and verify read-back + CRC16!
        self.write_raw_sector_verified(slot as u16, &patched_profile)?;

        // 3. Ensure Sector 0 (directory) marks this slot as enabled (`0x01`) with valid CRC16!
        let existing_dir = self.read_raw_sector(0x0000).ok();
        let needs_dir_update = existing_dir
            .as_ref()
            .map(|d| {
                let off = ((slot - 1) as usize) * 4;
                d[off] != 0x00 || d[off + 1] != slot || d[off + 2] != 0x01 || !verify_sector_crc(d)
            })
            .unwrap_or(true);
        if needs_dir_update {
            let patched_dir = patch_directory_enable_slot(existing_dir.as_ref(), slot, true);
            self.write_raw_sector_verified(0x0000, &patched_dir)?;
        }

        Ok(())
    }

    fn set_button_divert(&mut self, button: ButtonId, divert: bool) -> Result<(), String> {
        let Some(&idx) = self.features.get(&FEAT_REPROG_CONTROLS_V4) else {
            return Ok(());
        };
        let cid = button.default_cid();
        let cid_be = cid.to_be_bytes();
        let flags = if divert { 0x03 } else { 0x02 };
        self.send_request(idx, 3, &[cid_be[0], cid_be[1], flags, 0x00, 0x00])?;
        Ok(())
    }

    fn set_button_spy(&mut self, enabled: bool) -> Result<(), String> {
        let Some(&idx) = self.features.get(&FEAT_MOUSE_BUTTON_SPY) else {
            return Ok(());
        };
        let func = if enabled { 1 } else { 2 };
        self.send_request(idx, func, &[])?;
        Ok(())
    }

    fn poll_live_events(&mut self, timeout_ms: i32) -> Vec<DeviceLiveEvent> {
        let mut events = std::mem::take(&mut self.queued_events);

        // 1. Non-blocking drain of Short HID++ 7-byte channel (`Col01`, usage=0x0001)
        //    This is where G703 HERO streams `0x8110` MouseButtonSpy live events!
        let mut short_packets = Vec::new();
        if let Some(ref ds) = self.dev_short {
            let mut sbuf = [0u8; SHORT_LEN];
            for _ in 0..8 {
                match ds.read(&mut sbuf) {
                    Ok(n)
                        if n >= SHORT_LEN
                            && sbuf[0] == REPORT_ID_SHORT
                            && sbuf[1] == self.device_index =>
                    {
                        short_packets.push(sbuf);
                    }
                    _ => break,
                }
            }
        }
        for sbuf in short_packets {
            events.extend(self.parse_unsolicited_report(&sbuf));
        }

        // 2. Short-timeout poll on Long HID++ 20-byte channel (`Col02`, usage=0x0002)
        let mut lbuf = [0u8; LONG_LEN];
        match self.dev_long.read_timeout(&mut lbuf, timeout_ms) {
            Ok(n) if n >= SHORT_LEN
                && (lbuf[0] == REPORT_ID_SHORT || lbuf[0] == REPORT_ID_LONG)
                && lbuf[1] == self.device_index =>
            {
                events.extend(self.parse_unsolicited_report(&lbuf));
            }
            _ => {}
        }

        events
    }
}

/// Virtual / Demo Logitech G703 device used automatically when no physical receiver is plugged in.
pub struct VirtualG703 {
    pub dpi: u16,
    pub default_dpi: u16,
    pub report_rate_hz: u16,
    pub onboard_mode: bool,
    pub current_slot: u8,
    pub battery_percent: u8,
    pub charging_status: ChargingStatus,
    pub onboard_slots: BTreeMap<u8, OnboardSlotInfo>,
    pub diverted_buttons: HashSet<ButtonId>,
    pub pending_events: Vec<DeviceLiveEvent>,
}

impl Default for VirtualG703 {
    fn default() -> Self {
        let mut onboard_slots = BTreeMap::new();
        for s in 1..=5 {
            onboard_slots.insert(s, OnboardSlotInfo::factory_default(s));
        }
        Self {
            dpi: 1700,
            default_dpi: 1700,
            report_rate_hz: 1000,
            onboard_mode: true,
            current_slot: 1,
            battery_percent: 82,
            charging_status: ChargingStatus::Discharging,
            onboard_slots,
            diverted_buttons: HashSet::new(),
            pending_events: Vec::new(),
        }
    }
}

impl G703Device for VirtualG703 {
    fn info(&self) -> DeviceInfo {
        DeviceInfo {
            model_name: "Logitech G703 LIGHTSPEED (HERO) [Демо]".to_string(),
            firmware_version: "DEMO".to_string(),
            connection: ConnectionKind::VirtualDemo,
            protocol_version: (4, 2),
            has_mouse_button_spy: true,
            has_reprog_controls: false,
            supported_features: vec![
                FEAT_ROOT,
                FEAT_FEATURE_SET,
                FEAT_FW_VERSION,
                FEAT_DEVICE_NAME,
                FEAT_BATTERY_VOLTAGE,
                FEAT_ADJUSTABLE_DPI,
                FEAT_REPORT_RATE,
                FEAT_ONBOARD_PROFILES,
                FEAT_MOUSE_BUTTON_SPY,
            ],
        }
    }

    fn is_virtual(&self) -> bool {
        true
    }

    fn read_battery(&mut self) -> Result<BatteryInfo, String> {
        Ok(BatteryInfo {
            percent: self.battery_percent,
            voltage_mv: Some(4010),
            status: self.charging_status,
        })
    }

    fn get_dpi(&mut self) -> Result<(u16, u16), String> {
        Ok((self.dpi, self.default_dpi))
    }

    fn set_dpi(&mut self, dpi: u16) -> Result<(), String> {
        self.dpi = clamp_dpi(dpi);
        Ok(())
    }

    fn get_report_rate(&mut self) -> Result<u16, String> {
        Ok(self.report_rate_hz)
    }

    fn set_report_rate(&mut self, hz: u16) -> Result<(), String> {
        self.report_rate_hz = normalize_report_rate(hz);
        Ok(())
    }

    fn set_onboard_mode(&mut self, enabled: bool) -> Result<(), String> {
        self.onboard_mode = enabled;
        Ok(())
    }

    fn get_onboard_mode(&mut self) -> Result<bool, String> {
        Ok(self.onboard_mode)
    }

    fn set_current_onboard_profile(&mut self, slot: u8) -> Result<(), String> {
        self.current_slot = slot.clamp(1, 5);
        Ok(())
    }

    fn read_onboard_slot(&mut self, slot: u8) -> Result<Option<OnboardSlotInfo>, String> {
        Ok(self.onboard_slots.get(&slot).cloned())
    }

    fn flash_onboard_slot(
        &mut self,
        slot: u8,
        info: &OnboardSlotInfo,
        _gshift_layer: Option<&ButtonLayer>,
        _swap_primary: bool,
    ) -> Result<(), String> {
        self.onboard_slots.insert(slot, info.clone());
        Ok(())
    }

    fn set_button_divert(&mut self, button: ButtonId, divert: bool) -> Result<(), String> {
        if divert {
            self.diverted_buttons.insert(button);
        } else {
            self.diverted_buttons.remove(&button);
        }
        Ok(())
    }

    fn set_button_spy(&mut self, _enabled: bool) -> Result<(), String> {
        Ok(())
    }

    fn poll_live_events(&mut self, timeout_ms: i32) -> Vec<DeviceLiveEvent> {
        if self.pending_events.is_empty() && timeout_ms > 0 {
            std::thread::sleep(Duration::from_millis(timeout_ms.min(20) as u64));
        }
        std::mem::take(&mut self.pending_events)
    }
}

pub fn open_or_virtual() -> Box<dyn G703Device> {
    match HidppG703::connect() {
        Ok(real) => Box::new(real),
        Err(msg) => {
            log::info!("{}. Запуск в виртуальном демо-режиме.", msg);
            Box::new(VirtualG703::default())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_voltage_to_percent_curve() {
        assert_eq!(voltage_mv_to_percent(4200), 100);
        assert_eq!(voltage_mv_to_percent(4069), 90);
        assert_eq!(voltage_mv_to_percent(3811), 50);
        assert_eq!(voltage_mv_to_percent(3671), 10);
        assert_eq!(voltage_mv_to_percent(3400), 0);
    }
}
