use egui::IconData;
use std::sync::Arc;

/// Renders a crisp, anti-aliased RGBA icon for HeroTune (dark rounded badge + sculpted G703
/// silhouette + glowing cyan scroll wheel & DPI LED).
pub fn render_herotune_rgba(size: u32) -> Vec<u8> {
    let s = size as usize;
    let mut rgba = vec![0u8; s * s * 4];
    let inv = 1.0 / (size as f32);

    for y in 0..s {
        for x in 0..s {
            // Normalized coordinates in [-1, 1]
            let u = ((x as f32 + 0.5) * inv) * 2.0 - 1.0;
            let v = ((y as f32 + 0.5) * inv) * 2.0 - 1.0;

            // 1. Rounded-square dark metallic badge SDF
            let qx = u.abs() - 0.68;
            let qy = v.abs() - 0.68;
            let badge_sdf = (qx.max(0.0).hypot(qy.max(0.0))) + qx.max(qy).min(0.0) - 0.24;
            let badge_alpha = smooth_edge(-badge_sdf, 0.035);
            if badge_alpha <= 0.001 {
                continue;
            }

            // Background vertical gradient (deep midnight slate) + subtle cyan radial glow
            let grad = ((v + 1.0) * 0.5).clamp(0.0, 1.0);
            let mut r = 16.0 + 12.0 * (1.0 - grad);
            let mut g = 22.0 + 18.0 * (1.0 - grad);
            let mut b = 34.0 + 26.0 * (1.0 - grad);

            let glow = (1.0 - (u * u + (v + 0.1).powi(2)).sqrt() * 1.15).clamp(0.0, 1.0);
            r += 0.0 * glow;
            g += 68.0 * glow * glow;
            b += 110.0 * glow * glow;

            // Subtle cyan badge rim
            let rim = smooth_edge(0.045 - badge_sdf.abs(), 0.025);
            r = lerp(r, 0.0, rim * 0.75);
            g = lerp(g, 195.0, rim * 0.75);
            b = lerp(b, 255.0, rim * 0.75);

            // 2. Sculpted G703 ergonomic mouse silhouette (oval slightly narrower at bottom)
            let mx = u / (0.44 - 0.04 * v.max(0.0));
            let my = (v - 0.02) / 0.64;
            let mouse_sdf = (mx * mx + my * my).sqrt() - 1.0;
            let mouse_cov = smooth_edge(-mouse_sdf, 0.055);
            if mouse_cov > 0.0 {
                // Glossy dark graphite shell with top highlight
                let shade = (0.85 - 0.35 * (u + 0.15).powi(2) - 0.2 * v).clamp(0.35, 1.0);
                let mr = 32.0 * shade + 14.0;
                let mg = 40.0 * shade + 18.0;
                let mb = 56.0 * shade + 24.0;
                r = lerp(r, mr, mouse_cov);
                g = lerp(g, mg, mouse_cov);
                b = lerp(b, mb, mouse_cov);

                // Mouse shell cyan rim highlight
                let mrim = smooth_edge(0.075 - mouse_sdf.abs(), 0.04);
                r = lerp(r, 40.0, mrim * 0.85);
                g = lerp(g, 215.0, mrim * 0.85);
                b = lerp(b, 255.0, mrim * 0.85);

                // Button split groove (horizontal line at v = -0.08 and vertical line at u = 0 above it)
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

                // Glowing cyan scroll wheel pill (centered at u=0, v=-0.34)
                let wx = u.abs() - 0.042;
                let wy = (v + 0.34).abs() - 0.11;
                let wheel_sdf = wx.max(0.0).hypot(wy.max(0.0)) + wx.max(wy).min(0.0) - 0.045;
                let wheel_cov = smooth_edge(-wheel_sdf, 0.035);
                if wheel_cov > 0.0 {
                    r = lerp(r, 30.0, wheel_cov);
                    g = lerp(g, 232.0, wheel_cov);
                    b = lerp(b, 255.0, wheel_cov);
                }

                // Glowing DPI LED indicator dot (G6 button) at u=0, v=-0.12
                let led_dist = u.hypot(v + 0.12);
                let led_cov = smooth_edge(0.055 - led_dist, 0.03);
                if led_cov > 0.0 {
                    r = lerp(r, 120.0, led_cov);
                    g = lerp(g, 250.0, led_cov);
                    b = lerp(b, 255.0, led_cov);
                }

                // Glowing "G" arc emblem on lower palm rest (u=0, v=0.28)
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

pub fn window_icon() -> Arc<IconData> {
    let size = 64u32;
    Arc::new(IconData {
        rgba: render_herotune_rgba(size),
        width: size,
        height: size,
    })
}
