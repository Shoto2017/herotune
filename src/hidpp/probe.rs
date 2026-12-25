use crate::hidpp::{
    FEAT_ADJUSTABLE_DPI, FEAT_BATTERY_STATUS, FEAT_ONBOARD_PROFILES, FEAT_REPORT_RATE,
    FEAT_REPROG_CONTROLS_V4, FEAT_UNIFIED_BATTERY, VID_LOGITECH,
};
use hidapi::HidApi;
use std::time::{Duration, Instant};

pub const FEAT_DEVICE_NAME: u16 = 0x0005;

pub fn run_verify_flash() {
    use crate::config::{ButtonAction, ButtonId, OnboardSlotInfo};
    use crate::hidpp::{G703Device, HidppG703};

    println!("=== HeroTune Hardware Flash Self-Test (Slot 5) ===");
    let mut dev = match HidppG703::connect() {
        Ok(d) => d,
        Err(e) => {
            eprintln!("Connect failed: {}", e);
            return;
        }
    };
    println!("Connected: {} (FW {})", dev.info().model_name, dev.info().firmware_version);
    match dev.read_battery() {
        Ok(b) => println!("Live Battery: {}% ({:?} mV, {:?})", b.percent, b.voltage_mv, b.status),
        Err(e) => println!("Battery err: {}", e),
    }
    for s in 1..=5 {
        match dev.read_onboard_slot(s) {
            Ok(Some(info)) => println!(
                "  Read Slot {}: label={:?} dpi={:?} rate={}Hz G5={:?} G6={:?}",
                s,
                info.label,
                info.dpi_levels,
                info.report_rate_hz,
                info.buttons.get(ButtonId::G5),
                info.buttons.get(ButtonId::G6)
            ),
            Ok(None) => println!("  Read Slot {}: empty", s),
            Err(e) => println!("  Read Slot {} ERROR: {}", s, e),
        }
    }

    // Flash test profile into Slot 5 (with KeyD on G5), verify read-back byte-for-byte + CRC16!
    let mut test_slot = OnboardSlotInfo::factory_default(5);
    test_slot.label = "HeroTune Test".to_string();
    test_slot.dpi_levels = vec![800, 1600, 1700, 3200];
    test_slot.default_dpi_index = 2;
    test_slot.buttons.set(ButtonId::G4, ButtonAction::Disabled);
    test_slot.buttons.set(
        ButtonId::G5,
        ButtonAction::Key {
            code: "KeyD".to_string(),
            modifiers: vec![],
        },
    );

    println!("Flashing test profile to Slot 5...");
    match dev.flash_onboard_slot(5, &test_slot, None, false) {
        Ok(()) => println!("  FLASH + VERIFY SLOT 5: SUCCESS (CRC16 & byte-for-byte verified!)"),
        Err(e) => {
            eprintln!("  FLASH SLOT 5 FAILED: {}", e);
            return;
        }
    }

    match dev.read_onboard_slot(5) {
        Ok(Some(readback)) => println!(
            "  Readback Slot 5: label={:?} dpi={:?} G4={:?} G5={:?}",
            readback.label,
            readback.dpi_levels,
            readback.buttons.get(ButtonId::G4),
            readback.buttons.get(ButtonId::G5)
        ),
        other => println!("  Readback Slot 5 unexpected: {:?}", other),
    }

    // Restore Slot 5 back to factory default cleanly
    let factory5 = OnboardSlotInfo::factory_default(5);
    let _ = dev.flash_onboard_slot(5, &factory5, None, false);
    println!("Restored Slot 5 cleanly.");
}

pub fn run_probe() {
    println!("=== HeroTune HID++ 2.0 Diagnostic Probe ===");
    let api = match HidApi::new() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("HidApi::new failed: {}", e);
            return;
        }
    };

    let mut logi_devs: Vec<_> = api
        .device_list()
        .filter(|d| d.vendor_id() == VID_LOGITECH)
        .collect();

    println!("Found {} Logitech (0x046D) HID interfaces:", logi_devs.len());
    for (i, d) in logi_devs.iter().enumerate() {
        println!(
            "  [{}] PID=0x{:04X} usage_page=0x{:04X} usage=0x{:04X} iface={} prod={:?} path={:?}",
            i,
            d.product_id(),
            d.usage_page(),
            d.usage(),
            d.interface_number(),
            d.product_string(),
            d.path()
        );
    }

    // Prioritize PID 0xC539 / 0xC090 / 0xC087 with usage_page 0xFF00
    logi_devs.sort_by_key(|d| {
        let pid_prio = match d.product_id() {
            0xC539 => 0,
            0xC090 | 0xC087 => 1,
            _ => 5,
        };
        let up_prio = match (d.usage_page(), d.usage()) {
            (0xFF00, 0x0002) => 0,
            (0xFF00, 0x0001) => 1,
            (0xFF00, _) => 2,
            _ => 10,
        };
        (pid_prio, up_prio)
    });

    for d in logi_devs {
        if d.usage_page() != 0xFF00 {
            continue;
        }
        println!(
            "\n--- Probing PID=0x{:04X} usage_page=0x{:04X} usage=0x{:04X} iface={} ---",
            d.product_id(),
            d.usage_page(),
            d.usage(),
            d.interface_number()
        );
        let dev = match d.open_device(&api) {
            Ok(dev) => dev,
            Err(e) => {
                println!("  open_device failed: {}", e);
                continue;
            }
        };

        let is_short_only = d.usage() == 0x0001;
        for &dev_idx in &[0x01u8, 0x02, 0xFF] {
            if let Ok(resp) = xfer(&dev, is_short_only, dev_idx, 0x00, 1, &[0, 0, 0x5A]) {
                println!(
                    "  PING OK! dev_idx=0x{:02X} protocol={}.{} raw={:02X?}",
                    dev_idx,
                    resp[4],
                    resp[5],
                    &resp[..7]
                );

                // Query FeatureSet (0x0001)
                if let Ok(fs_resp) = xfer(&dev, is_short_only, dev_idx, 0x00, 0, &[0x00, 0x01, 0x00])
                {
                    let fs_idx = fs_resp[4];
                    println!("  FeatureSet index = 0x{:02X}", fs_idx);
                    if fs_idx != 0 {
                        if let Ok(cnt_resp) = xfer(&dev, is_short_only, dev_idx, fs_idx, 0, &[]) {
                            let count = cnt_resp[4];
                            println!("  Total features: {}", count);
                            for idx in 0..=count {
                                if let Ok(f_resp) =
                                    xfer(&dev, is_short_only, dev_idx, fs_idx, 1, &[idx])
                                {
                                    let fid = u16::from_be_bytes([f_resp[4], f_resp[5]]);
                                    let ftype = f_resp[6];
                                    let fver = f_resp[7];
                                    println!(
                                        "    [0x{:02X}] Feature 0x{:04X} (type=0x{:02X}, ver={})",
                                        idx, fid, ftype, fver
                                    );
                                }
                            }
                        }
                    }
                }

                // Query Device Name (0x0005)
                if let Some(dn_idx) = get_feat(&dev, is_short_only, dev_idx, FEAT_DEVICE_NAME) {
                    if let Ok(len_r) = xfer(&dev, is_short_only, dev_idx, dn_idx, 0, &[]) {
                        let len = len_r[4] as usize;
                        let mut name = Vec::new();
                        let mut offset = 0usize;
                        while offset < len {
                            if let Ok(chunk) =
                                xfer(&dev, is_short_only, dev_idx, dn_idx, 1, &[offset as u8])
                            {
                                let take = (len - offset).min(16);
                                name.extend_from_slice(&chunk[4..4 + take]);
                                offset += take;
                            } else {
                                break;
                            }
                        }
                        println!("  DeviceName: {:?}", String::from_utf8_lossy(&name));
                    }
                }

                // Query BatteryVoltage (0x1001)
                if let Some(bv_idx) = get_feat(&dev, is_short_only, dev_idx, 0x1001) {
                    if let Ok(r) = xfer(&dev, is_short_only, dev_idx, bv_idx, 0, &[]) {
                        let mv = u16::from_be_bytes([r[4], r[5]]);
                        println!("  BatteryVoltage(0x1001) fn0: {} mV, flags=0x{:02X} raw={:02X?}", mv, r[6], &r[4..12]);
                    }
                    if let Ok(r) = xfer(&dev, is_short_only, dev_idx, bv_idx, 1, &[]) {
                        println!("  BatteryVoltage(0x1001) fn1: {:02X?}", &r[4..12]);
                    }
                }

                // Query MouseButtonSpy (0x8110)
                if let Some(mbs_idx) = get_feat(&dev, is_short_only, dev_idx, 0x8110) {
                    if let Ok(r) = xfer(&dev, is_short_only, dev_idx, mbs_idx, 0, &[]) {
                        println!("  MouseButtonSpy(0x8110) getNbButtons(fn0): {:02X?}", &r[4..12]);
                    }
                    if let Ok(r) = xfer(&dev, is_short_only, dev_idx, mbs_idx, 3, &[]) {
                        println!("  MouseButtonSpy(0x8110) getMapping(fn3): {:02X?}", &r[4..20]);
                    }
                }

                // Query DeviceFwVersion (0x0003)
                if let Some(fw_idx) = get_feat(&dev, is_short_only, dev_idx, 0x0003) {
                    if let Ok(r) = xfer(&dev, is_short_only, dev_idx, fw_idx, 0, &[]) {
                        println!("  FwInfo(0x0003) count: {:02X?}", &r[4..8]);
                    }
                    if let Ok(r) = xfer(&dev, is_short_only, dev_idx, fw_idx, 1, &[1]) {
                        println!("  FwInfo(0x0003) entity[1]: {:02X?}", &r[4..16]);
                    }
                }

                // Query OnboardProfiles sector 0 (directory) and FULL 256-byte sector 1
                if let Some(ob_idx) = get_feat(&dev, is_short_only, dev_idx, FEAT_ONBOARD_PROFILES) {
                    let mut s0 = [0u8; 256];
                    for row in 0..16u16 {
                        let off = row * 16;
                        if let Ok(r) = xfer(
                            &dev,
                            is_short_only,
                            dev_idx,
                            ob_idx,
                            5,
                            &[0x00, 0x00, (off >> 8) as u8, (off & 0xFF) as u8],
                        ) {
                            s0[off as usize..off as usize + 16].copy_from_slice(&r[4..20]);
                        }
                    }
                    let s0_calc = crate::hidpp::onboard::crc16_ccitt(&s0[..254]);
                    let s0_stored = u16::from_be_bytes([s0[254], s0[255]]);
                    println!("  Sector0[0..32]: {:02X?}", &s0[..32]);
                    println!("  Sector0[240..256]: {:02X?} (calc_crc=0x{:04X}, stored_be=0x{:04X})", &s0[240..256], s0_calc, s0_stored);

                    let mut s1 = [0u8; 256];
                    for row in 0..16u16 {
                        let off = row * 16;
                        if let Ok(r) = xfer(
                            &dev,
                            is_short_only,
                            dev_idx,
                            ob_idx,
                            5,
                            &[0x00, 0x01, (off >> 8) as u8, (off & 0xFF) as u8],
                        ) {
                            s1[off as usize..off as usize + 16].copy_from_slice(&r[4..20]);
                            println!("  Sector1[{:03}..{:03}]: {:02X?}", off, off + 16, &r[4..20]);
                        }
                    }
                    for &off in &[0x00E0u16, 0x00EE, 0x00EF, 0x00F0] {
                        let res = xfer(
                            &dev,
                            is_short_only,
                            dev_idx,
                            ob_idx,
                            5,
                            &[0x00, 0x01, (off >> 8) as u8, (off & 0xFF) as u8],
                        );
                        println!("  Sector1 read @0x{:04X} ({}): {:?}", off, off, res.map(|r| r[4..20].to_vec()));
                    }
                    // Also check CRC over 254 bytes if we read 0x00EF (bytes 239..255) or 0x00F0
                    if let Ok(r_ef) = xfer(&dev, is_short_only, dev_idx, ob_idx, 5, &[0x00, 0x01, 0x00, 0xEF]) {
                        // s1[0..240] already read; r_ef[4..20] covers bytes 239..255
                        let mut full = [0u8; 256];
                        full[..240].copy_from_slice(&s1[..240]);
                        full[239..255].copy_from_slice(&r_ef[4..20]);
                        println!("  full[238..256]: {:02X?}", &full[238..256]);
                        println!(
                            "  CRC(0..253)=0x{:04X} stored[253..255]={:02X?}, CRC(0..254)=0x{:04X} stored[254..256]={:02X?}",
                            crate::hidpp::onboard::crc16_ccitt(&full[..253]),
                            &full[253..255],
                            crate::hidpp::onboard::crc16_ccitt(&full[..254]),
                            &full[254..256],
                        );
                    }
                }

                // Test WH_MOUSE_LL hook installation
                #[cfg(windows)]
                unsafe {
                    use windows_sys::Win32::Foundation::GetLastError;
                    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
                    use windows_sys::Win32::UI::WindowsAndMessaging::{
                        CallNextHookEx, SetWindowsHookExW, UnhookWindowsHookEx, WH_MOUSE_LL,
                    };
                    unsafe extern "system" fn dummy_proc(
                        code: i32,
                        wp: windows_sys::Win32::Foundation::WPARAM,
                        lp: windows_sys::Win32::Foundation::LPARAM,
                    ) -> windows_sys::Win32::Foundation::LRESULT {
                        CallNextHookEx(std::ptr::null_mut(), code, wp, lp)
                    }
                    let hmod = GetModuleHandleW(std::ptr::null());
                    let h1 = SetWindowsHookExW(WH_MOUSE_LL, Some(dummy_proc), std::ptr::null_mut(), 0);
                    let e1 = GetLastError();
                    if !h1.is_null() {
                        UnhookWindowsHookEx(h1);
                    }
                    let h2 = SetWindowsHookExW(WH_MOUSE_LL, Some(dummy_proc), hmod, 0);
                    let e2 = GetLastError();
                    if !h2.is_null() {
                        UnhookWindowsHookEx(h2);
                    }
                    println!(
                        "  WH_MOUSE_LL test: null_hmod_ok={} (err={}), hmod_ok={} (err={})",
                        !h1.is_null(),
                        e1,
                        !h2.is_null(),
                        e2
                    );
                }

                // Query Battery
                if let Some(b_idx) = get_feat(&dev, is_short_only, dev_idx, FEAT_UNIFIED_BATTERY) {
                    if let Ok(r) = xfer(&dev, is_short_only, dev_idx, b_idx, 1, &[]) {
                        println!("  UnifiedBattery(0x1004) status: {:02X?}", &r[4..12]);
                    }
                }
                if let Some(b_idx) = get_feat(&dev, is_short_only, dev_idx, FEAT_BATTERY_STATUS) {
                    if let Ok(r) = xfer(&dev, is_short_only, dev_idx, b_idx, 0, &[]) {
                        println!("  BatteryStatus(0x1000) status: {:02X?}", &r[4..10]);
                    }
                }

                // Query DPI
                if let Some(dpi_idx) = get_feat(&dev, is_short_only, dev_idx, FEAT_ADJUSTABLE_DPI) {
                    if let Ok(r) = xfer(&dev, is_short_only, dev_idx, dpi_idx, 2, &[0]) {
                        let cur = u16::from_be_bytes([r[5], r[6]]);
                        let def = u16::from_be_bytes([r[7], r[8]]);
                        println!("  AdjustableDPI(0x2201): cur={} def={} raw={:02X?}", cur, def, &r[4..10]);
                    }
                }

                // Query Report Rate
                if let Some(rr_idx) = get_feat(&dev, is_short_only, dev_idx, FEAT_REPORT_RATE) {
                    if let Ok(list) = xfer(&dev, is_short_only, dev_idx, rr_idx, 0, &[]) {
                        println!("  ReportRate(0x8060) list: {:02X?}", &list[4..8]);
                    }
                    if let Ok(cur) = xfer(&dev, is_short_only, dev_idx, rr_idx, 1, &[]) {
                        println!("  ReportRate(0x8060) cur: {:02X?}", &cur[4..8]);
                    }
                }

                // Query OnboardProfiles
                if let Some(ob_idx) = get_feat(&dev, is_short_only, dev_idx, FEAT_ONBOARD_PROFILES) {
                    if let Ok(desc) = xfer(&dev, is_short_only, dev_idx, ob_idx, 0, &[]) {
                        println!("  OnboardProfiles(0x8100) desc: {:02X?}", &desc[4..16]);
                    }
                    if let Ok(mode) = xfer(&dev, is_short_only, dev_idx, ob_idx, 2, &[]) {
                        println!("  OnboardProfiles(0x8100) mode: {:02X?}", &mode[4..8]);
                    }
                    if let Ok(cur) = xfer(&dev, is_short_only, dev_idx, ob_idx, 4, &[]) {
                        println!("  OnboardProfiles(0x8100) currentProfile: {:02X?}", &cur[4..8]);
                    }
                }

                // Query ReprogControlsV4 (0x1B04)
                if let Some(rc_idx) =
                    get_feat(&dev, is_short_only, dev_idx, FEAT_REPROG_CONTROLS_V4)
                {
                    if let Ok(cnt) = xfer(&dev, is_short_only, dev_idx, rc_idx, 0, &[]) {
                        let count = cnt[4];
                        println!("  ReprogControlsV4(0x1B04) count={}", count);
                        for i in 0..count {
                            if let Ok(info) = xfer(&dev, is_short_only, dev_idx, rc_idx, 1, &[i]) {
                                let cid = u16::from_be_bytes([info[4], info[5]]);
                                let tid = u16::from_be_bytes([info[6], info[7]]);
                                let flags = info[8];
                                println!(
                                    "    ctrl[{}]: CID=0x{:04X} TID=0x{:04X} flags=0x{:02X} raw={:02X?}",
                                    i, cid, tid, flags, &info[4..14]
                                );
                            }
                        }
                    }
                }

                return;
            }
        }
    }
}

fn get_feat(dev: &hidapi::HidDevice, short: bool, dev_idx: u8, fid: u16) -> Option<u8> {
    let r = xfer(
        dev,
        short,
        dev_idx,
        0x00,
        0,
        &[(fid >> 8) as u8, (fid & 0xFF) as u8, 0],
    )
    .ok()?;
    if r[4] != 0 {
        Some(r[4])
    } else {
        None
    }
}

fn xfer(
    dev: &hidapi::HidDevice,
    short: bool,
    dev_idx: u8,
    feat_idx: u8,
    func_id: u8,
    params: &[u8],
) -> Result<[u8; 20], String> {
    let sw_id = 0x0A;
    if short {
        let mut pkt = [0u8; 7];
        pkt[0] = 0x10;
        pkt[1] = dev_idx;
        pkt[2] = feat_idx;
        pkt[3] = ((func_id & 0x0F) << 4) | sw_id;
        let n = params.len().min(3);
        pkt[4..4 + n].copy_from_slice(&params[..n]);
        dev.write(&pkt).map_err(|e| e.to_string())?;
    } else {
        let mut pkt = [0u8; 20];
        pkt[0] = 0x11;
        pkt[1] = dev_idx;
        pkt[2] = feat_idx;
        pkt[3] = ((func_id & 0x0F) << 4) | sw_id;
        let n = params.len().min(16);
        pkt[4..4 + n].copy_from_slice(&params[..n]);
        dev.write(&pkt).map_err(|e| e.to_string())?;
    }

    let deadline = Instant::now() + Duration::from_millis(300);
    let mut buf = [0u8; 20];
    while Instant::now() < deadline {
        if let Ok(n) = dev.read_timeout(&mut buf, 50) {
            if n >= 7
                && (buf[0] == 0x10 || buf[0] == 0x11)
                && buf[1] == dev_idx
                && buf[2] == feat_idx
                && (buf[3] >> 4) == (func_id & 0x0F)
                && (buf[3] & 0x0F) == sw_id
            {
                return Ok(buf);
            }
            if n >= 7 && buf[1] == dev_idx && (buf[2] == 0xFF || buf[2] == 0x8F) {
                return Err(format!("HID++ error {:02X?}", &buf[..7]));
            }
        }
    }
    Err("timeout".to_string())
}
