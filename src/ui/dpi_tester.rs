use crate::daemon::{DaemonCommand, DaemonHandle};
use egui::{Color32, Pos2, Rect, Rounding, Sense, Stroke, Vec2};
use std::time::Instant;

#[derive(Debug, Clone)]
pub struct DpiSeriesResult {
    pub dpi: u16,
    pub hits: u32,
    pub misses: u32,
    pub avg_time_ms: f32,
    pub avg_speed_px_s: f32,
    pub overshoot_ratio: f32, // path_length / ideal_distance (>= 1.0; closer to 1.0 = cleaner aim)
    pub score: f32,
}

impl DpiSeriesResult {
    pub fn accuracy_pct(&self) -> f32 {
        let total = self.hits + self.misses;
        if total == 0 {
            0.0
        } else {
            (self.hits as f32 / total as f32) * 100.0
        }
    }
}

pub struct DpiTesterState {
    pub active: bool,
    pub test_dpis: Vec<u16>,
    pub targets_per_dpi: u32,
    pub current_dpi_idx: usize,
    pub current_target_num: u32,
    pub target_pos: Pos2,
    pub target_radius: f32,
    pub target_spawned_at: Instant,
    pub prev_target_pos: Option<Pos2>,
    pub prev_cursor_pos: Option<Pos2>,
    pub traveled_dist: f32,
    pub cur_hits: u32,
    pub cur_misses: u32,
    pub cur_times_ms: Vec<f32>,
    pub cur_speeds: Vec<f32>,
    pub cur_overshoots: Vec<f32>,
    pub results: Vec<DpiSeriesResult>,
    pub rng_seed: u64,
    pub original_dpi: u16,
}

impl Default for DpiTesterState {
    fn default() -> Self {
        Self {
            active: false,
            test_dpis: vec![800, 1600, 1700, 3200],
            targets_per_dpi: 8,
            current_dpi_idx: 0,
            current_target_num: 0,
            target_pos: Pos2::new(200.0, 150.0),
            target_radius: 22.0,
            target_spawned_at: Instant::now(),
            prev_target_pos: None,
            prev_cursor_pos: None,
            traveled_dist: 0.0,
            cur_hits: 0,
            cur_misses: 0,
            cur_times_ms: Vec::new(),
            cur_speeds: Vec::new(),
            cur_overshoots: Vec::new(),
            results: Vec::new(),
            rng_seed: 0x9E37_79B9_7F4A_7C15,
            original_dpi: 1700,
        }
    }
}

impl DpiTesterState {
    fn next_rand_f32(&mut self) -> f32 {
        // Simple deterministic xorshift64* PRNG
        let mut x = self.rng_seed;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.rng_seed = x;
        let v = x.wrapping_mul(0x2545_F491_4F6C_DD1D);
        ((v >> 40) as f32) / ((1u64 << 24) as f32)
    }

    fn spawn_target(&mut self, arena: Rect) {
        let pad = self.target_radius + 18.0;
        let w = (arena.width() - pad * 2.0).max(40.0);
        let h = (arena.height() - pad * 2.0).max(40.0);

        // Pick a target at least 90px away from previous one so cursor actually travels
        for _ in 0..8 {
            let rx = arena.left() + pad + self.next_rand_f32() * w;
            let ry = arena.top() + pad + self.next_rand_f32() * h;
            let candidate = Pos2::new(rx, ry);
            if self
                .prev_target_pos
                .map(|p| p.distance(candidate) > 90.0)
                .unwrap_or(true)
            {
                self.target_pos = candidate;
                break;
            }
            self.target_pos = candidate;
        }
        self.target_spawned_at = Instant::now();
        self.traveled_dist = 0.0;
    }

    pub fn start_series(&mut self, dpis: Vec<u16>, original_dpi: u16, daemon: &DaemonHandle) {
        self.test_dpis = if dpis.is_empty() {
            vec![800, 1600, 3200]
        } else {
            dpis
        };
        self.original_dpi = original_dpi;
        self.results.clear();
        self.current_dpi_idx = 0;
        self.current_target_num = 0;
        self.reset_series_counters();
        self.active = true;
        self.rng_seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64 ^ 0xA5A5_5A5A)
            .unwrap_or(1234567);

        let first_dpi = self.test_dpis[0];
        daemon.send(DaemonCommand::SetImmediateDpi(first_dpi));
    }

    pub fn stop_series(&mut self, daemon: &DaemonHandle) {
        self.active = false;
        daemon.send(DaemonCommand::SetImmediateDpi(self.original_dpi));
    }

    fn reset_series_counters(&mut self) {
        self.cur_hits = 0;
        self.cur_misses = 0;
        self.cur_times_ms.clear();
        self.cur_speeds.clear();
        self.cur_overshoots.clear();
        self.prev_target_pos = None;
        self.prev_cursor_pos = None;
        self.traveled_dist = 0.0;
    }

    fn finalize_current_dpi(&mut self, daemon: &DaemonHandle) {
        let dpi = self.test_dpis[self.current_dpi_idx];
        let avg_time = if self.cur_times_ms.is_empty() {
            0.0
        } else {
            self.cur_times_ms.iter().sum::<f32>() / self.cur_times_ms.len() as f32
        };
        let avg_speed = if self.cur_speeds.is_empty() {
            0.0
        } else {
            self.cur_speeds.iter().sum::<f32>() / self.cur_speeds.len() as f32
        };
        let avg_overshoot = if self.cur_overshoots.is_empty() {
            1.0
        } else {
            self.cur_overshoots.iter().sum::<f32>() / self.cur_overshoots.len() as f32
        };

        let accuracy = if self.cur_hits + self.cur_misses == 0 {
            0.0
        } else {
            (self.cur_hits as f32 / (self.cur_hits + self.cur_misses) as f32) * 100.0
        };

        // Composite score: rewards high accuracy, fast acquisition, and minimal overshoot (ratio close to 1.0)
        let time_bonus = (1500.0 - avg_time).max(100.0) / 15.0;
        let path_penalty = ((avg_overshoot - 1.0).max(0.0) * 35.0).min(40.0);
        let score = (accuracy * 0.65 + time_bonus * 0.35 - path_penalty).max(0.0);

        self.results.push(DpiSeriesResult {
            dpi,
            hits: self.cur_hits,
            misses: self.cur_misses,
            avg_time_ms: avg_time,
            avg_speed_px_s: avg_speed,
            overshoot_ratio: avg_overshoot,
            score,
        });

        self.current_dpi_idx += 1;
        self.current_target_num = 0;
        self.reset_series_counters();

        if self.current_dpi_idx >= self.test_dpis.len() {
            self.active = false;
            daemon.send(DaemonCommand::SetImmediateDpi(self.original_dpi));
        } else {
            let next_dpi = self.test_dpis[self.current_dpi_idx];
            daemon.send(DaemonCommand::SetImmediateDpi(next_dpi));
        }
    }

    pub fn recommended_dpi(&self) -> Option<&DpiSeriesResult> {
        self.results
            .iter()
            .max_by(|a, b| a.score.partial_cmp(&b.score).unwrap_or(std::cmp::Ordering::Equal))
    }

    /// Renders the complete DPI Tester tab UI. Returns `Some(recommended_dpi)` if the user clicks "Применить".
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        profile_dpis: &[u16],
        current_active_dpi: u16,
        daemon: &DaemonHandle,
    ) -> Option<u16> {
        let mut apply_dpi = None;

        ui.heading("Интерактивный тестер DPI (HERO 25K)");
        ui.label("Серия тестов автоматически переключает уровни DPI профиля, замеряет точность, скорость наведения и перелёты/недолёты, а затем рекомендует оптимальный DPI.");
        ui.add_space(6.0);

        ui.horizontal(|ui| {
            ui.label("Целей на каждый DPI:");
            ui.add_enabled(
                !self.active,
                egui::DragValue::new(&mut self.targets_per_dpi).range(4..=20),
            );
            ui.add_space(10.0);
            ui.label(format!(
                "Тестируемые уровни: {:?}",
                profile_dpis
            ));
            ui.add_space(10.0);

            if !self.active {
                if ui
                    .button(egui::RichText::new("▶ Запустить серию").strong())
                    .clicked()
                {
                    self.start_series(profile_dpis.to_vec(), current_active_dpi, daemon);
                }
            } else if ui.button("⏹ Остановить тест").clicked() {
                self.stop_series(daemon);
            }
        });

        ui.add_space(8.0);

        // Interactive target arena
        let arena_size = Vec2::new(ui.available_width().max(480.0), 310.0);
        let (arena_rect, resp) = ui.allocate_exact_size(arena_size, Sense::click());
        let painter = ui.painter_at(arena_rect);

        painter.rect(
            arena_rect,
            Rounding::same(10.0),
            Color32::from_rgb(16, 20, 28),
            Stroke::new(1.5_f32, Color32::from_rgb(52, 62, 82)),
        );

        // Subtle grid lines
        let grid_color = Color32::from_rgb(26, 32, 44);
        let mut gx = arena_rect.left() + 40.0;
        while gx < arena_rect.right() {
            painter.line_segment(
                [Pos2::new(gx, arena_rect.top()), Pos2::new(gx, arena_rect.bottom())],
                Stroke::new(1.0_f32, grid_color),
            );
            gx += 40.0;
        }
        let mut gy = arena_rect.top() + 40.0;
        while gy < arena_rect.bottom() {
            painter.line_segment(
                [Pos2::new(arena_rect.left(), gy), Pos2::new(arena_rect.right(), gy)],
                Stroke::new(1.0_f32, grid_color),
            );
            gy += 40.0;
        }

        if self.active {
            // Ensure first target is inside current arena bounds
            if self.current_target_num == 0 && !arena_rect.contains(self.target_pos) {
                self.spawn_target(arena_rect);
            }

            let cur_dpi = self.test_dpis[self.current_dpi_idx];

            // Track cursor travel distance for overshoot/speed calculation
            if let Some(pos) = resp.hover_pos() {
                if let Some(prev) = self.prev_cursor_pos {
                    self.traveled_dist += prev.distance(pos);
                }
                self.prev_cursor_pos = Some(pos);
            }

            // Draw HUD header inside arena
            painter.text(
                Pos2::new(arena_rect.left() + 14.0, arena_rect.top() + 14.0),
                egui::Align2::LEFT_TOP,
                format!(
                    "Текущий DPI: {}  ({}/{})   |   Цель: {}/{}   |   Попаданий: {}  Промахов: {}",
                    cur_dpi,
                    self.current_dpi_idx + 1,
                    self.test_dpis.len(),
                    self.current_target_num + 1,
                    self.targets_per_dpi,
                    self.cur_hits,
                    self.cur_misses
                ),
                egui::FontId::proportional(13.0),
                Color32::from_rgb(0, 210, 255),
            );

            // Draw target with outer ring & bullseye
            painter.circle_filled(
                self.target_pos,
                self.target_radius,
                Color32::from_rgba_unmultiplied(0, 195, 255, 55),
            );
            painter.circle_stroke(
                self.target_pos,
                self.target_radius,
                Stroke::new(2.5_f32, Color32::from_rgb(0, 215, 255)),
            );
            painter.circle_filled(self.target_pos, 6.0, Color32::from_rgb(255, 85, 110));

            if resp.clicked() {
                if let Some(click_pos) = resp.interact_pointer_pos() {
                    if click_pos.distance(self.target_pos) <= self.target_radius {
                        let elapsed_ms = self.target_spawned_at.elapsed().as_secs_f32() * 1000.0;
                        let ideal = self
                            .prev_target_pos
                            .map(|p| p.distance(self.target_pos).max(1.0))
                            .unwrap_or(self.traveled_dist.max(1.0));
                        let overshoot = (self.traveled_dist / ideal).clamp(1.0, 4.0);
                        let speed = self.traveled_dist / (elapsed_ms / 1000.0).max(0.02);

                        self.cur_hits += 1;
                        self.cur_times_ms.push(elapsed_ms);
                        self.cur_speeds.push(speed);
                        self.cur_overshoots.push(overshoot);
                        self.prev_target_pos = Some(self.target_pos);
                        self.current_target_num += 1;

                        if self.current_target_num >= self.targets_per_dpi {
                            self.finalize_current_dpi(daemon);
                            if self.active {
                                self.spawn_target(arena_rect);
                            }
                        } else {
                            self.spawn_target(arena_rect);
                        }
                    } else {
                        self.cur_misses += 1;
                    }
                }
            }
        } else {
            painter.text(
                arena_rect.center(),
                egui::Align2::CENTER_CENTER,
                "Нажмите «▶ Запустить серию», чтобы сравнить уровни DPI на мишенях",
                egui::FontId::proportional(15.0),
                Color32::from_rgb(135, 150, 175),
            );
        }

        // Results table & recommendation
        if !self.results.is_empty() {
            ui.add_space(12.0);
            ui.heading("Результаты серии");

            egui::Grid::new("dpi_tester_results_grid")
                .striped(true)
                .spacing([20.0, 6.0])
                .show(ui, |ui| {
                    ui.strong("DPI");
                    ui.strong("Точность");
                    ui.strong("Попадания / Промахи");
                    ui.strong("Среднее время");
                    ui.strong("Скорость");
                    ui.strong("Перелёт (1.0 = идеал)");
                    ui.strong("Рейтинг");
                    ui.end_row();

                    let best_dpi = self.recommended_dpi().map(|r| r.dpi);
                    for res in &self.results {
                        let is_best = Some(res.dpi) == best_dpi;
                        let color = if is_best {
                            Color32::from_rgb(74, 222, 128)
                        } else {
                            Color32::from_rgb(220, 226, 238)
                        };
                        ui.colored_label(
                            color,
                            if is_best {
                                format!("★ {} DPI", res.dpi)
                            } else {
                                format!("{} DPI", res.dpi)
                            },
                        );
                        ui.colored_label(color, format!("{:.1}%", res.accuracy_pct()));
                        ui.label(format!("{} / {}", res.hits, res.misses));
                        ui.label(format!("{:.0} мс", res.avg_time_ms));
                        ui.label(format!("{:.0} px/с", res.avg_speed_px_s));
                        ui.label(format!("{:.2}x", res.overshoot_ratio));
                        ui.colored_label(color, format!("{:.1}", res.score));
                        ui.end_row();
                    }
                });

            if let Some(best) = self.recommended_dpi() {
                ui.add_space(10.0);
                egui::Frame::none()
                    .fill(Color32::from_rgb(20, 44, 34))
                    .stroke(Stroke::new(1.0_f32, Color32::from_rgb(34, 197, 94)))
                    .rounding(Rounding::same(8.0))
                    .inner_margin(10.0)
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                egui::RichText::new(format!(
                                    "Рекомендуемый DPI: {} (точность {:.1}%, ср. время {:.0} мс, перелёт {:.2}x)",
                                    best.dpi,
                                    best.accuracy_pct(),
                                    best.avg_time_ms,
                                    best.overshoot_ratio
                                ))
                                .strong()
                                .color(Color32::from_rgb(134, 239, 172)),
                            );
                            if ui.button("Применить как активный и по умолчанию").clicked() {
                                apply_dpi = Some(best.dpi);
                            }
                        });
                    });
            }
        }

        apply_dpi
    }
}
