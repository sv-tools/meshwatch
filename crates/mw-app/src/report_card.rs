use crate::renderer::ViewSettings;
use egui::{Align2, Color32, CornerRadius, Frame, Margin, RichText, Stroke};
use mw_core::{CheckStatus, LoadedAsset, ValidationReport, about, format_bytes};

/// Physical PNG dimensions & logical scale for the shareable Validation Report Card.
pub const CARD_WIDTH_PX: u32 = 1600;
pub const CARD_HEIGHT_PX: u32 = 900;
pub const CARD_PPP: f32 = 1.25;
pub const CARD_PANEL_LOGICAL_WIDTH: f32 = 500.0;

/// Returns the physical-pixel `[x, y, w, h]` rectangle for the 3D render area on the left of the card.
pub fn card_scene_viewport_px() -> [f32; 4] {
    let logical_w = CARD_WIDTH_PX as f32 / CARD_PPP;
    let scene_logical_w = (logical_w - CARD_PANEL_LOGICAL_WIDTH).max(200.0);
    [
        0.0,
        0.0,
        (scene_logical_w * CARD_PPP).round(),
        CARD_HEIGHT_PX as f32,
    ]
}

/// Renders the egui overlay for the Validation Report Card into an offscreen `egui::Ui`.
pub fn draw_report_card_ui(
    ui: &mut egui::Ui,
    asset: &LoadedAsset,
    report: &ValidationReport,
    settings: ViewSettings,
) {
    let m = &asset.metrics;
    let size = m.bounds.size();

    // Right formatted summary & validation panel
    egui::Panel::right("report_card_summary_panel")
        .resizable(false)
        .exact_size(CARD_PANEL_LOGICAL_WIDTH)
        .frame(
            Frame::new()
                .fill(Color32::from_rgb(17, 20, 27))
                .inner_margin(Margin::symmetric(22, 20))
                .stroke(Stroke::new(1.0, Color32::from_rgb(44, 52, 66))),
        )
        .show(ui, |ui| {
            // Header: Asset Name + Overall Status Pill
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.set_max_width(CARD_PANEL_LOGICAL_WIDTH - 135.0);
                    ui.add(
                        egui::Label::new(
                            RichText::new(&asset.name)
                                .size(19.0)
                                .strong()
                                .color(Color32::from_rgb(240, 244, 250)),
                        )
                        .truncate(),
                    );
                    ui.label(
                        RichText::new(format!("Preset: {}", report.preset_name))
                            .size(11.5)
                            .color(Color32::from_rgb(142, 154, 172)),
                    );
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    card_status_badge(ui, report.overall, true);
                });
            });

            ui.add_space(14.0);

            // KPI Card Grid (2 columns x 3 rows)
            Frame::new()
                .fill(Color32::from_rgb(24, 29, 39))
                .corner_radius(CornerRadius::same(8))
                .stroke(Stroke::new(1.0, Color32::from_rgb(42, 50, 65)))
                .inner_margin(Margin::symmetric(14, 12))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let tex_str = if m.texture_count > 0 {
                        format!(
                            "{} (max {}×{})",
                            m.texture_count, m.max_texture_width, m.max_texture_height
                        )
                    } else {
                        "0".to_string()
                    };
                    let vram_str = format!(
                        "{} (geo {}, tex {})",
                        format_bytes(m.vram.total_vram_bytes),
                        format_bytes(m.vram.geometry_bytes),
                        format_bytes(m.vram.texture_bytes)
                    );

                    ui.columns(2, |cols| {
                        card_kpi(
                            &mut cols[0],
                            "TRIANGLES",
                            &format_int(m.triangle_count),
                            Color32::from_rgb(236, 241, 248),
                        );
                        cols[0].add_space(8.0);
                        card_kpi(
                            &mut cols[0],
                            "DIMENSIONS (M)",
                            &format!("{:.2} × {:.2} × {:.2}", size.x, size.y, size.z),
                            Color32::from_rgb(214, 222, 234),
                        );
                        cols[0].add_space(8.0);
                        card_kpi(
                            &mut cols[0],
                            "MATERIALS",
                            &format!("{} slot(s)", m.material_count),
                            Color32::from_rgb(214, 222, 234),
                        );

                        card_kpi(
                            &mut cols[1],
                            "VERTICES",
                            &format!(
                                "{} ({} welded)",
                                format_int(m.vertex_count),
                                format_int(m.topology.welded_vertex_count)
                            ),
                            Color32::from_rgb(214, 222, 234),
                        );
                        cols[1].add_space(8.0);
                        card_kpi(
                            &mut cols[1],
                            "TEXTURES",
                            &tex_str,
                            Color32::from_rgb(214, 222, 234),
                        );
                        cols[1].add_space(8.0);
                        card_kpi(
                            &mut cols[1],
                            "EST. VRAM",
                            &vram_str,
                            Color32::from_rgb(138, 206, 255),
                        );
                    });
                });

            ui.add_space(14.0);
            ui.label(
                RichText::new("VALIDATION CHECKS")
                    .size(10.5)
                    .strong()
                    .color(Color32::from_rgb(134, 146, 166)),
            );
            ui.add_space(6.0);

            for check in &report.checks {
                let (bg, border) = match check.status {
                    CheckStatus::Pass => (
                        Color32::from_rgb(22, 27, 36),
                        Stroke::new(1.0, Color32::from_rgb(36, 44, 58)),
                    ),
                    CheckStatus::Warn => (
                        Color32::from_rgb(38, 33, 22),
                        Stroke::new(1.0, Color32::from_rgb(112, 86, 32)),
                    ),
                    CheckStatus::Fail => (
                        Color32::from_rgb(40, 23, 27),
                        Stroke::new(1.0, Color32::from_rgb(118, 46, 52)),
                    ),
                };

                Frame::new()
                    .fill(bg)
                    .stroke(border)
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(Margin::symmetric(10, 7))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            card_status_badge(ui, check.status, false);
                            ui.label(
                                RichText::new(&check.label)
                                    .size(12.5)
                                    .strong()
                                    .color(Color32::from_rgb(224, 232, 242)),
                            );
                        });
                        ui.add_space(2.0);
                        ui.add(
                            egui::Label::new(
                                RichText::new(&check.summary)
                                    .size(11.5)
                                    .color(Color32::from_rgb(168, 180, 198)),
                            )
                            .wrap(),
                        );
                    });
                ui.add_space(5.0);
            }

            // Footer pinned near bottom
            ui.with_layout(egui::Layout::bottom_up(egui::Align::LEFT), |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!(
                            "{} v{} · local-first 3D asset validator",
                            about::APP_NAME,
                            about::VERSION
                        ))
                        .size(10.5)
                        .color(Color32::from_rgb(114, 126, 146)),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(
                            RichText::new(format!(
                                "Floor Y {:+.2}m · XZ ({:+.2}, {:+.2})m",
                                m.pivot.floor_offset_y,
                                m.pivot.origin_offset_xz[0],
                                m.pivot.origin_offset_xz[1]
                            ))
                            .size(10.5)
                            .color(Color32::from_rgb(132, 144, 164)),
                        );
                    });
                });
            });
        });

    // Subtle bottom-left viewport pill over the 3D render
    egui::Area::new(ui.make_persistent_id("report_card_viewport_watermark"))
        .anchor(Align2::LEFT_BOTTOM, [16.0, -16.0])
        .interactable(false)
        .show(ui.ctx(), |ui| {
            Frame::new()
                .fill(Color32::from_rgba_unmultiplied(14, 17, 23, 200))
                .corner_radius(CornerRadius::same(6))
                .stroke(Stroke::new(1.0, Color32::from_rgb(48, 56, 70)))
                .inner_margin(Margin::symmetric(10, 6))
                .show(ui, |ui| {
                    ui.label(
                        RichText::new(format!(
                            "{}  ·  {}  ·  {}",
                            settings.render_mode.label(),
                            settings.lighting_preset.label(),
                            format_bytes(m.vram.total_vram_bytes)
                        ))
                        .size(11.0)
                        .color(Color32::from_rgb(198, 208, 224)),
                    );
                });
        });
}

fn card_kpi(ui: &mut egui::Ui, label: &str, value: &str, color: Color32) {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 1.5;
        ui.label(
            RichText::new(label)
                .size(9.5)
                .color(Color32::from_rgb(126, 138, 158)),
        );
        ui.add(egui::Label::new(RichText::new(value).size(12.5).strong().color(color)).wrap());
    });
}

fn card_status_badge(ui: &mut egui::Ui, status: CheckStatus, large: bool) {
    let (bg, fg) = match status {
        CheckStatus::Pass => (
            Color32::from_rgb(24, 92, 50),
            Color32::from_rgb(142, 245, 178),
        ),
        CheckStatus::Warn => (
            Color32::from_rgb(108, 78, 18),
            Color32::from_rgb(255, 224, 130),
        ),
        CheckStatus::Fail => (
            Color32::from_rgb(118, 28, 34),
            Color32::from_rgb(255, 166, 170),
        ),
    };
    let (pad, font_size) = if large {
        (Margin::symmetric(12, 5), 14.0)
    } else {
        (Margin::symmetric(6, 2), 10.5)
    };
    Frame::new()
        .fill(bg)
        .corner_radius(CornerRadius::same(5))
        .inner_margin(pad)
        .show(ui, |ui| {
            ui.label(
                RichText::new(status.label())
                    .size(font_size)
                    .strong()
                    .color(fg),
            );
        });
}

fn format_int(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, ch) in s.chars().rev().enumerate() {
        if i > 0 && i % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out.chars().rev().collect()
}
