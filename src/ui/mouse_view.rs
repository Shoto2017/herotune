use crate::config::{ButtonId, ButtonLayer, MacroDef};
use egui::{Color32, Pos2, Rect, Rounding, Sense, Stroke, Vec2};

/// Interactive vector diagram of the Logitech G703 LIGHTSPEED (HERO) showing buttons G1–G6.
/// Returns `Some(ButtonId)` when the user clicks a button on the mouse silhouette.
pub fn draw_g703_mouse(
    ui: &mut egui::Ui,
    selected: ButtonId,
    layer: &ButtonLayer,
    macros: &[MacroDef],
    gshift_mode: bool,
    swap_primary: bool,
    live_pressed: [bool; 6],
) -> Option<ButtonId> {
    let desired = Vec2::new(310.0, 420.0);
    let (rect, _) = ui.allocate_exact_size(desired, Sense::hover());
    let painter = ui.painter_at(rect);

    let cx = rect.center().x;
    let cy = rect.center().y + 6.0;

    let accent = if gshift_mode {
        Color32::from_rgb(168, 85, 247) // Purple accent for G-Shift layer
    } else {
        Color32::from_rgb(0, 195, 255) // Signature cyan for Normal layer
    };

    // Subtle glow behind mouse body
    painter.circle_filled(
        Pos2::new(cx, cy),
        125.0,
        Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 14),
    );

    // Ergonomic G703 outer silhouette (rounded capsule)
    let body_rect = Rect::from_center_size(Pos2::new(cx, cy), Vec2::new(178.0, 315.0));
    painter.rect(
        body_rect,
        Rounding {
            nw: 78.0,
            ne: 78.0,
            sw: 84.0,
            se: 84.0,
        },
        Color32::from_rgb(27, 31, 42),
        Stroke::new(2.0_f32, Color32::from_rgb(65, 76, 98)),
    );

    // Palm rest contour line & subtle HERO badge
    painter.line_segment(
        [
            Pos2::new(body_rect.left() + 8.0, cy - 22.0),
            Pos2::new(body_rect.right() - 8.0, cy - 22.0),
        ],
        Stroke::new(1.5_f32, Color32::from_rgb(48, 56, 74)),
    );
    painter.text(
        Pos2::new(cx, cy + 72.0),
        egui::Align2::CENTER_CENTER,
        "G703 HERO",
        egui::FontId::proportional(14.0),
        Color32::from_rgb(100, 114, 140),
    );
    painter.text(
        Pos2::new(cx, cy + 92.0),
        egui::Align2::CENTER_CENTER,
        if gshift_mode {
            "СЛОЙ G-SHIFT"
        } else {
            "ОСНОВНОЙ СЛОЙ"
        },
        egui::FontId::proportional(11.0),
        accent,
    );

    // Define clickable button hitboxes on the G703 silhouette
    let btn_rects: [(ButtonId, Rect, Rounding, &str); 6] = [
        // G1 (LMB)
        (
            ButtonId::G1,
            Rect::from_min_max(
                Pos2::new(body_rect.left() + 10.0, body_rect.top() + 12.0),
                Pos2::new(cx - 18.0, cy - 28.0),
            ),
            Rounding {
                nw: 68.0,
                ne: 8.0,
                sw: 6.0,
                se: 6.0,
            },
            if swap_primary { "G1 (ПКМ)" } else { "G1" },
        ),
        // G2 (RMB)
        (
            ButtonId::G2,
            Rect::from_min_max(
                Pos2::new(cx + 18.0, body_rect.top() + 12.0),
                Pos2::new(body_rect.right() - 10.0, cy - 28.0),
            ),
            Rounding {
                nw: 8.0,
                ne: 68.0,
                sw: 6.0,
                se: 6.0,
            },
            if swap_primary { "G2 (ЛКМ)" } else { "G2" },
        ),
        // G3 (Scroll Wheel / MMB)
        (
            ButtonId::G3,
            Rect::from_center_size(Pos2::new(cx, body_rect.top() + 62.0), Vec2::new(26.0, 58.0)),
            Rounding::same(11.0),
            "G3",
        ),
        // G6 (DPI Button behind wheel)
        (
            ButtonId::G6,
            Rect::from_center_size(Pos2::new(cx, body_rect.top() + 114.0), Vec2::new(20.0, 26.0)),
            Rounding::same(6.0),
            "G6",
        ),
        // G5 (Upper thumb side button)
        (
            ButtonId::G5,
            Rect::from_center_size(
                Pos2::new(body_rect.left() - 6.0, cy - 28.0),
                Vec2::new(20.0, 48.0),
            ),
            Rounding::same(6.0),
            "G5",
        ),
        // G4 (Lower thumb side button)
        (
            ButtonId::G4,
            Rect::from_center_size(
                Pos2::new(body_rect.left() - 6.0, cy + 28.0),
                Vec2::new(20.0, 48.0),
            ),
            Rounding::same(6.0),
            "G4",
        ),
    ];

    let mut clicked = None;

    for (btn_id, b_rect, rounding, short_lbl) in btn_rects {
        let resp = ui.interact(
            b_rect,
            ui.id().with(("g703_btn", btn_id as u8)),
            Sense::click(),
        );
        let is_selected = selected == btn_id;
        let is_hovered = resp.hovered();
        let is_live_pressed = live_pressed[btn_id as usize];

        let fill = if is_live_pressed {
            Color32::from_rgba_unmultiplied(34, 197, 94, 150)
        } else if is_selected {
            Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 65)
        } else if is_hovered {
            Color32::from_rgb(46, 56, 76)
        } else {
            Color32::from_rgb(35, 41, 56)
        };

        let stroke = if is_live_pressed {
            Stroke::new(2.6_f32, Color32::from_rgb(74, 222, 128))
        } else if is_selected {
            Stroke::new(2.2_f32, accent)
        } else if is_hovered {
            Stroke::new(1.5_f32, Color32::from_rgb(130, 150, 185))
        } else {
            Stroke::new(1.2_f32, Color32::from_rgb(72, 84, 108))
        };

        painter.rect(b_rect, rounding, fill, stroke);
        painter.text(
            b_rect.center(),
            egui::Align2::CENTER_CENTER,
            short_lbl,
            egui::FontId::proportional(if btn_id == ButtonId::G6 { 10.0 } else { 12.0 }),
            if is_selected {
                Color32::WHITE
            } else {
                Color32::from_rgb(205, 214, 230)
            },
        );

        let summary = layer.get(btn_id).summary(macros);
        let resp = resp.on_hover_text(format!("{}\nНазначено: {}", btn_id.label_ru(), summary));

        if resp.clicked() {
            clicked = Some(btn_id);
        }
    }

    clicked
}
