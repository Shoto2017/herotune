use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    let ico_path = out_dir.join("herotune.ico");
    let rc_path = out_dir.join("herotune.rc");
    let res_path = out_dir.join("herotune.res");

    // Generate multi-resolution Windows ICO (32x32 and 64x64 32-bit BGRA BMP-in-ICO)
    let ico_bytes = build_ico(&[32, 64]);
    fs::write(&ico_path, ico_bytes).expect("Failed to write herotune.ico");

    let ico_escaped = ico_path.to_string_lossy().replace('\\', "\\\\");
    let rc_content = format!("1 ICON \"{}\"\n", ico_escaped);
    fs::write(&rc_path, rc_content).expect("Failed to write herotune.rc");

    if let Some(rc_exe) = find_rc_exe() {
        let status = Command::new(&rc_exe)
            .args([
                "/nologo",
                "/fo",
                res_path.to_str().unwrap(),
                rc_path.to_str().unwrap(),
            ])
            .status();

        if let Ok(st) = status {
            if st.success() && res_path.exists() {
                println!("cargo:rustc-link-arg-bin=herotune={}", res_path.display());
            }
        }
    }
}

fn find_rc_exe() -> Option<PathBuf> {
    if let Ok(output) = Command::new("where.exe").arg("rc.exe").output() {
        if output.status.success() {
            let line = String::from_utf8_lossy(&output.stdout)
                .lines()
                .next()
                .map(|s| s.trim().to_string());
            if let Some(p) = line.filter(|s| !s.is_empty()) {
                return Some(PathBuf::from(p));
            }
        }
    }

    let kits_bin = Path::new(r"C:\Program Files (x86)\Windows Kits\10\bin");
    let mut found = Vec::new();
    if let Ok(entries) = fs::read_dir(kits_bin) {
        for e in entries.flatten() {
            let candidate = e.path().join("x64").join("rc.exe");
            if candidate.exists() {
                found.push(candidate);
            }
        }
    }
    found.sort();
    found.pop()
}

fn build_ico(sizes: &[u32]) -> Vec<u8> {
    let mut images: Vec<(u32, Vec<u8>)> = Vec::new();
    for &sz in sizes {
        images.push((sz, build_bmp_dib_for_ico(sz)));
    }

    let count = images.len() as u16;
    let mut out = Vec::new();
    // ICONDIR header (6 bytes)
    out.extend_from_slice(&0u16.to_le_bytes()); // reserved
    out.extend_from_slice(&1u16.to_le_bytes()); // type = 1 (ICO)
    out.extend_from_slice(&count.to_le_bytes());

    let mut offset: u32 = 6 + (count as u32) * 16;
    for (sz, data) in &images {
        let dim = if *sz >= 256 { 0u8 } else { *sz as u8 };
        out.push(dim); // width
        out.push(dim); // height
        out.push(0); // color count
        out.push(0); // reserved
        out.extend_from_slice(&1u16.to_le_bytes()); // planes
        out.extend_from_slice(&32u16.to_le_bytes()); // bpp
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&offset.to_le_bytes());
        offset += data.len() as u32;
    }

    for (_, data) in images {
        out.extend_from_slice(&data);
    }
    out
}

fn build_bmp_dib_for_ico(size: u32) -> Vec<u8> {
    let rgba = render_rgba(size);
    let s = size as usize;
    let and_stride = ((s + 31) / 32) * 4;
    let xor_size = s * s * 4;
    let and_size = and_stride * s;

    let mut dib = Vec::with_capacity(40 + xor_size + and_size);
    // BITMAPINFOHEADER (40 bytes) — height is 2*size for ICO (XOR + AND masks)
    dib.extend_from_slice(&40u32.to_le_bytes());
    dib.extend_from_slice(&(size as i32).to_le_bytes());
    dib.extend_from_slice(&((size * 2) as i32).to_le_bytes());
    dib.extend_from_slice(&1u16.to_le_bytes()); // planes
    dib.extend_from_slice(&32u16.to_le_bytes()); // 32bpp BGRA
    dib.extend_from_slice(&0u32.to_le_bytes()); // BI_RGB
    dib.extend_from_slice(&((xor_size + and_size) as u32).to_le_bytes());
    dib.extend_from_slice(&0i32.to_le_bytes());
    dib.extend_from_slice(&0i32.to_le_bytes());
    dib.extend_from_slice(&0u32.to_le_bytes());
    dib.extend_from_slice(&0u32.to_le_bytes());

    // Bottom-up BGRA pixel rows
    for y in (0..s).rev() {
        for x in 0..s {
            let idx = (y * s + x) * 4;
            dib.push(rgba[idx + 2]); // B
            dib.push(rgba[idx + 1]); // G
            dib.push(rgba[idx]); // R
            dib.push(rgba[idx + 3]); // A
        }
    }

    // Bottom-up 1-bit AND mask (0 = opaque/use alpha, 1 = transparent)
    for y in (0..s).rev() {
        let mut row = vec![0u8; and_stride];
        for x in 0..s {
            let a = rgba[(y * s + x) * 4 + 3];
            if a == 0 {
                row[x / 8] |= 1 << (7 - (x % 8));
            }
        }
        dib.extend_from_slice(&row);
    }

    dib
}

fn render_rgba(size: u32) -> Vec<u8> {
    let s = size as usize;
    let mut rgba = vec![0u8; s * s * 4];
    let inv = 1.0 / (size as f32);

    for y in 0..s {
        for x in 0..s {
            let u = ((x as f32 + 0.5) * inv) * 2.0 - 1.0;
            let v = ((y as f32 + 0.5) * inv) * 2.0 - 1.0;

            let qx = u.abs() - 0.68;
            let qy = v.abs() - 0.68;
            let badge_sdf = (qx.max(0.0).hypot(qy.max(0.0))) + qx.max(qy).min(0.0) - 0.24;
            let badge_alpha = smooth_edge(-badge_sdf, 0.035);
            if badge_alpha <= 0.001 {
                continue;
            }

            let grad = ((v + 1.0) * 0.5).clamp(0.0, 1.0);
            let mut r = 16.0 + 12.0 * (1.0 - grad);
            let mut g = 22.0 + 18.0 * (1.0 - grad);
            let mut b = 34.0 + 26.0 * (1.0 - grad);

            let glow = (1.0 - (u * u + (v + 0.1).powi(2)).sqrt() * 1.15).clamp(0.0, 1.0);
            g += 68.0 * glow * glow;
            b += 110.0 * glow * glow;

            let rim = smooth_edge(0.045 - badge_sdf.abs(), 0.025);
            r = lerp(r, 0.0, rim * 0.75);
            g = lerp(g, 195.0, rim * 0.75);
            b = lerp(b, 255.0, rim * 0.75);

            let mx = u / (0.44 - 0.04 * v.max(0.0));
            let my = (v - 0.02) / 0.64;
            let mouse_sdf = (mx * mx + my * my).sqrt() - 1.0;
            let mouse_cov = smooth_edge(-mouse_sdf, 0.055);
            if mouse_cov > 0.0 {
                let shade = (0.85 - 0.35 * (u + 0.15).powi(2) - 0.2 * v).clamp(0.35, 1.0);
                r = lerp(r, 32.0 * shade + 14.0, mouse_cov);
                g = lerp(g, 40.0 * shade + 18.0, mouse_cov);
                b = lerp(b, 56.0 * shade + 24.0, mouse_cov);

                let mrim = smooth_edge(0.075 - mouse_sdf.abs(), 0.04);
                r = lerp(r, 40.0, mrim * 0.85);
                g = lerp(g, 215.0, mrim * 0.85);
                b = lerp(b, 255.0, mrim * 0.85);

                if v < -0.06 && u.abs() < 0.032 && v > -0.58 {
                    let groove = 1.0 - (u.abs() / 0.032);
                    r = lerp(r, 12.0, groove * 0.8);
                    g = lerp(g, 16.0, groove * 0.8);
                    b = lerp(b, 24.0, groove * 0.8);
                }
                if (v + 0.08).abs() < 0.028 && u.abs() < 0.42 {
                    let groove = 1.0 - ((v + 0.08).abs() / 0.028);
                    r = lerp(r, 12.0, groove * 0.75);
                    g = lerp(g, 16.0, groove * 0.75);
                    b = lerp(b, 24.0, groove * 0.75);
                }

                let wx = u.abs() - 0.042;
                let wy = (v + 0.34).abs() - 0.11;
                let wheel_sdf = wx.max(0.0).hypot(wy.max(0.0)) + wx.max(wy).min(0.0) - 0.045;
                let wheel_cov = smooth_edge(-wheel_sdf, 0.035);
                if wheel_cov > 0.0 {
                    r = lerp(r, 30.0, wheel_cov);
                    g = lerp(g, 232.0, wheel_cov);
                    b = lerp(b, 255.0, wheel_cov);
                }

                let led_dist = u.hypot(v + 0.12);
                let led_cov = smooth_edge(0.055 - led_dist, 0.03);
                if led_cov > 0.0 {
                    r = lerp(r, 120.0, led_cov);
                    g = lerp(g, 250.0, led_cov);
                    b = lerp(b, 255.0, led_cov);
                }

                let gx = u;
                let gy = v - 0.28;
                let gr = gx.hypot(gy);
                let ring = smooth_edge(0.036 - (gr - 0.145).abs(), 0.02);
                let not_gap = !(gx > 0.04 && gy < -0.02 && gy > -0.14);
                let bar = if gx >= 0.0 && gx <= 0.16 && (gy - 0.01).abs() < 0.032 {
                    1.0
                } else {
                    0.0
                };
                let g_cov = (if not_gap { ring } else { 0.0 }).max(bar);
                if g_cov > 0.0 {
                    r = lerp(r, 0.0, g_cov);
                    g = lerp(g, 215.0, g_cov);
                    b = lerp(b, 255.0, g_cov);
                }
            }

            let idx = (y * s + x) * 4;
            rgba[idx] = r.clamp(0.0, 255.0) as u8;
            rgba[idx + 1] = g.clamp(0.0, 255.0) as u8;
            rgba[idx + 2] = b.clamp(0.0, 255.0) as u8;
            rgba[idx + 3] = (badge_alpha * 255.0).clamp(0.0, 255.0) as u8;
        }
    }

    rgba
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t.clamp(0.0, 1.0)
}

fn smooth_edge(dist: f32, width: f32) -> f32 {
    let t = (dist / width + 0.5).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}
