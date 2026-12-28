use crate::license::LicenseChoice;
use crate::renderer::{RenderMode, ViewSettings};
use egui::{Align2, Color32, CornerRadius, Frame, Margin, RichText, Stroke};
use mw_core::{
    CheckResult, CheckStatus, LoadedAsset, TextureUsage, ValidationPreset, ValidationReport,
};

pub struct TabInfo<'a> {
    pub id: u64,
    pub title: &'a str,
    pub status: CheckStatus,
    pub active: bool,
}

pub struct HudActions {
    pub reset_camera: bool,
    pub reload_active: bool,
    pub revalidate: bool,
    pub select_tab: Option<u64>,
    pub close_tab: Option<u64>,
    pub license_choice: Option<LicenseChoice>,
    pub hot_reload_toggled: Option<bool>,
}

pub struct HudState {
    pub show_inspector: bool,
    pub show_license_dialog: bool,
    pub license_choice: Option<LicenseChoice>,
    pub hot_reload_enabled: bool,
    pub validation_open: bool,
    pub budget_editor_open: bool,
    pub hovering_file: bool,
    pub last_error: Option<String>,
    pub mcp_port: Option<u16>,
    pub copied_notice_frames: u8,
}

impl Default for HudState {
    fn default() -> Self {
        Self {
            show_inspector: true,
            show_license_dialog: false,
            license_choice: None,
            hot_reload_enabled: true,
            validation_open: true,
            budget_editor_open: false,
            hovering_file: false,
            last_error: None,
            mcp_port: None,
            copied_notice_frames: 0,
        }
    }
}

pub fn draw_hud(
    ui: &mut egui::Ui,
    hud: &mut HudState,
    tabs: &[TabInfo<'_>],
    settings: &mut ViewSettings,
    preset: &mut ValidationPreset,
    asset: Option<&LoadedAsset>,
    report: Option<&ValidationReport>,
) -> HudActions {
    let mut actions = HudActions {
        reset_camera: false,
        reload_active: false,
        revalidate: false,
        select_tab: None,
        close_tab: None,
        license_choice: None,
        hot_reload_toggled: None,
    };

    if hud.copied_notice_frames > 0 {
        hud.copied_notice_frames -= 1;
    }

    // Top compact toolbar
    egui::Panel::top("toolbar")
        .frame(
            Frame::new()
                .fill(Color32::from_rgba_unmultiplied(18, 20, 26, 235))
                .inner_margin(Margin::symmetric(10, 6))
                .stroke(Stroke::new(1.0, Color32::from_rgb(40, 46, 58))),
        )
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                if asset.is_none() {
                    ui.label(
                        RichText::new("Drop a .glb file")
                            .italics()
                            .color(Color32::from_rgb(130, 142, 160)),
                    );
                    ui.separator();
                }

                for mode in RenderMode::PRIMARY {
                    let selected = settings.render_mode == mode;
                    if ui.selectable_label(selected, mode.label()).clicked() {
                        settings.render_mode = mode;
                    }
                }

                let diag_active = settings.render_mode.is_diagnostic();
                let diag_label = if diag_active {
                    settings.render_mode.label()
                } else {
                    "Inspect"
                };
                egui::ComboBox::from_id_salt("diagnostic_mode_picker")
                    .selected_text(RichText::new(diag_label).color(if diag_active {
                        Color32::from_rgb(130, 210, 255)
                    } else {
                        Color32::from_rgb(190, 200, 214)
                    }))
                    .width(96.0)
                    .show_ui(ui, |ui| {
                        for mode in RenderMode::DIAGNOSTIC {
                            let label = format!("{}  ({})", mode.label(), mode.shortcut_label());
                            if ui
                                .selectable_label(settings.render_mode == mode, label)
                                .clicked()
                            {
                                settings.render_mode = mode;
                            }
                        }
                    });

                ui.separator();
                ui.toggle_value(&mut settings.show_wireframe, "Wireframe");
                ui.toggle_value(&mut settings.show_grid, "Grid");

                if let Some(a) = asset
                    && a.metrics.topology.open_edge_count > 0
                {
                    let label = format!("Open Edges ({})", a.metrics.topology.open_edge_count);
                    ui.toggle_value(&mut settings.show_open_edges, label);
                }

                if ui.button("Frame (R)").clicked() {
                    actions.reset_camera = true;
                }

                ui.separator();
                let mut watch = hud.hot_reload_enabled;
                if ui
                    .checkbox(&mut watch, "Auto-reload")
                    .on_hover_text(
                        "Automatically reload open models & external textures when saved on disk (preserves camera)",
                    )
                    .changed()
                {
                    hud.hot_reload_enabled = watch;
                    actions.hot_reload_toggled = Some(watch);
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if inspector_toggle_icon_button(ui, hud.show_inspector).clicked() {
                        hud.show_inspector = !hud.show_inspector;
                    }
                    if let Some(rep) = report {
                        status_pill(ui, rep.overall);
                    }
                    if let Some(port) = hud.mcp_port {
                        ui.label(
                            RichText::new(format!("MCP :{port}"))
                                .small()
                                .color(Color32::from_rgb(110, 210, 155)),
                        );
                    }
                });
            });
        });

    // Multi-file tab bar
    if !tabs.is_empty() {
        egui::Panel::top("tab_bar")
            .frame(
                Frame::new()
                    .fill(Color32::from_rgba_unmultiplied(14, 16, 21, 240))
                    .inner_margin(Margin::symmetric(8, 4))
                    .stroke(Stroke::new(1.0, Color32::from_rgb(34, 39, 50))),
            )
            .show(ui, |ui| {
                egui::ScrollArea::horizontal()
                    .id_salt("tab_bar_scroll")
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            for tab in tabs {
                                let (bg, border, text_col) = if tab.active {
                                    (
                                        Color32::from_rgb(33, 40, 54),
                                        Stroke::new(1.0, Color32::from_rgb(76, 134, 198)),
                                        Color32::from_rgb(236, 241, 248),
                                    )
                                } else {
                                    (
                                        Color32::from_rgb(21, 24, 32),
                                        Stroke::new(1.0, Color32::from_rgb(38, 44, 56)),
                                        Color32::from_rgb(156, 168, 185),
                                    )
                                };

                                Frame::new()
                                    .fill(bg)
                                    .stroke(border)
                                    .corner_radius(CornerRadius::same(5))
                                    .inner_margin(Margin::symmetric(8, 3))
                                    .show(ui, |ui| {
                                        ui.horizontal(|ui| {
                                            ui.spacing_mut().item_spacing.x = 6.0;
                                            let dot_color = status_dot_color(tab.status);
                                            let (dot_rect, _) = ui.allocate_exact_size(
                                                egui::vec2(7.0, 7.0),
                                                egui::Sense::hover(),
                                            );
                                            ui.painter().circle_filled(
                                                dot_rect.center(),
                                                3.5,
                                                dot_color,
                                            );

                                            let title_resp = ui.add(
                                                egui::Button::new(
                                                    RichText::new(tab.title)
                                                        .size(12.5)
                                                        .color(text_col),
                                                )
                                                .frame(false),
                                            );
                                            if title_resp.clicked() {
                                                actions.select_tab = Some(tab.id);
                                            }
                                            if title_resp.middle_clicked() {
                                                actions.close_tab = Some(tab.id);
                                            }

                                            let close_resp = ui.add(
                                                egui::Button::new(
                                                    RichText::new("×")
                                                        .size(13.0)
                                                        .color(Color32::from_rgb(138, 148, 166)),
                                                )
                                                .frame(false),
                                            );
                                            if close_resp.clicked() {
                                                actions.close_tab = Some(tab.id);
                                            }
                                        });
                                    });
                            }
                        });
                    });
            });
    }

    // Right collapsible inspector & validation panel
    if hud.show_inspector {
        egui::Panel::right("inspector_panel")
            .resizable(true)
            .default_size(336.0)
            .min_size(280.0)
            .frame(
                Frame::new()
                    .fill(Color32::from_rgba_unmultiplied(18, 20, 26, 236))
                    .inner_margin(Margin::same(12))
                    .stroke(Stroke::new(1.0, Color32::from_rgb(40, 46, 58))),
            )
            .show(ui, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    if let Some(err) = &hud.last_error {
                        Frame::new()
                            .fill(Color32::from_rgb(72, 24, 24))
                            .corner_radius(CornerRadius::same(6))
                            .inner_margin(Margin::same(8))
                            .show(ui, |ui| {
                                ui.label(
                                    RichText::new(err).color(Color32::from_rgb(255, 195, 195)),
                                );
                            });
                        ui.add_space(8.0);
                    }

                    let Some(asset) = asset else {
                        ui.heading("No Asset Loaded");
                        ui.add_space(6.0);
                        ui.label("Drag and drop any .glb or .gltf file into this window.");
                        ui.add_space(8.0);
                        ui.label(
                            RichText::new("Controls:\n• Left Drag: Orbit\n• Right / Shift+Left Drag: Pan\n• Scroll: Zoom\n• 1–5: PBR Channels | 6–0: Emissive, AO, UVs, Clay, Backfaces\n• W: Wireframe | G: Grid | O: Open Edges | I: Inspector\n• R: Frame | Cmd+R: Reload | [/]: Tabs")
                                .small()
                                .color(Color32::from_rgb(150, 160, 175)),
                        );
                        return;
                    };

                    // 1. Compact KPI Summary Strip + Quick Actions
                    draw_kpi_summary(ui, hud, asset, report, &mut actions);

                    ui.add_space(8.0);

                    // 2. Budget Rules at Top (collapsed by default, showing active limits inline)
                    draw_budget_rules_section(ui, hud, preset, &mut actions);

                    ui.add_space(8.0);
                    ui.separator();
                    ui.add_space(6.0);

                    // 3. Severity-Sorted Validation Report (FAIL -> WARN -> PASS)
                    if let Some(rep) = report {
                        draw_validation_section(ui, hud, asset, rep, settings);
                    }

                    // 4. Collapsible Materials & Interactive Textures Sections
                    ui.add_space(8.0);
                    ui.separator();
                    ui.add_space(4.0);
                    draw_materials_section(ui, asset);
                    draw_textures_section(ui, asset, preset, settings);
                });
            });
    }

    // Center hint when no asset is loaded
    if asset.is_none() && !hud.hovering_file {
        egui::Area::new(ui.make_persistent_id("empty_drop_prompt"))
            .anchor(Align2::CENTER_CENTER, [-80.0, 0.0])
            .interactable(false)
            .show(ui.ctx(), |ui| {
                Frame::new()
                    .fill(Color32::from_rgba_unmultiplied(18, 22, 30, 215))
                    .corner_radius(CornerRadius::same(10))
                    .stroke(Stroke::new(1.0, Color32::from_rgb(64, 78, 102)))
                    .inner_margin(Margin::symmetric(24, 18))
                    .show(ui, |ui| {
                        ui.vertical_centered(|ui| {
                            ui.label(
                                RichText::new("Drop a .glb or .gltf file here")
                                    .size(18.0)
                                    .strong()
                                    .color(Color32::from_rgb(230, 236, 245)),
                            );
                            ui.add_space(4.0);
                            ui.label(
                                RichText::new("Or launch with: meshwatch path/to/asset.glb")
                                    .small()
                                    .color(Color32::from_rgb(150, 162, 180)),
                            );
                        });
                    });
            });
    }

    // Active drag-and-drop hover overlay
    if hud.hovering_file {
        egui::Area::new(ui.make_persistent_id("drop_hover_overlay"))
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .interactable(false)
            .show(ui.ctx(), |ui| {
                Frame::new()
                    .fill(Color32::from_rgba_unmultiplied(24, 52, 82, 235))
                    .corner_radius(CornerRadius::same(12))
                    .stroke(Stroke::new(2.0, Color32::from_rgb(90, 175, 255)))
                    .inner_margin(Margin::symmetric(32, 22))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new("Release to open .glb or attach .png/.jpg texture")
                                .size(20.0)
                                .strong()
                                .color(Color32::WHITE),
                        );
                    });
            });
    }

    // One-time welcome / honor-system license dialog (also reopenable from meshwatch -> License...)
    if hud.show_license_dialog {
        draw_license_dialog(ui, hud, &mut actions);
    }

    actions
}

fn draw_license_dialog(ui: &mut egui::Ui, hud: &mut HudState, actions: &mut HudActions) {
    use mw_core::about;

    let is_first_run = hud.license_choice.is_none();
    let title = if is_first_run {
        "Welcome to meshwatch"
    } else {
        "meshwatch License"
    };

    let mut open = hud.show_license_dialog;
    let mut win = egui::Window::new(title)
        .collapsible(false)
        .resizable(false)
        .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
        .fixed_size([460.0, 0.0])
        .frame(
            Frame::new()
                .fill(Color32::from_rgb(20, 24, 32))
                .corner_radius(CornerRadius::same(10))
                .stroke(Stroke::new(1.0, Color32::from_rgb(62, 74, 96)))
                .inner_margin(Margin::same(20)),
        );
    if !is_first_run {
        win = win.open(&mut open);
    }

    win.show(ui.ctx(), |ui| {
        ui.label(
            RichText::new(
                "meshwatch is local-first, zero-telemetry, and free for individuals, students, noncommercial use, and indie teams (< 10 people & < $10K/yr revenue).",
            )
            .color(Color32::from_rgb(214, 222, 234)),
        );
        ui.add_space(8.0);
        ui.label(
            RichText::new(
                "If meshwatch saves you time — or you use it commercially — you can support development with a voluntary $10 payment. Honor system: no account, no license key, and no online verification.",
            )
            .small()
            .color(Color32::from_rgb(158, 170, 188)),
        );

        if let Some(current) = hud.license_choice {
            ui.add_space(10.0);
            let (bg, fg) = match current {
                LicenseChoice::Purchased => (
                    Color32::from_rgb(22, 68, 42),
                    Color32::from_rgb(142, 245, 178),
                ),
                LicenseChoice::Free => (
                    Color32::from_rgb(30, 38, 52),
                    Color32::from_rgb(184, 200, 222),
                ),
            };
            Frame::new()
                .fill(bg)
                .corner_radius(CornerRadius::same(6))
                .inner_margin(Margin::symmetric(10, 6))
                .show(ui, |ui| {
                    ui.label(
                        RichText::new(format!("Current license: {}", current.label()))
                            .small()
                            .strong()
                            .color(fg),
                    );
                });
        }

        ui.add_space(14.0);
        ui.separator();
        ui.add_space(12.0);

        ui.columns(2, |cols| {
            let free_btn = egui::Button::new(
                RichText::new("Use Free Version").color(Color32::from_rgb(220, 226, 236)),
            )
            .fill(Color32::from_rgb(36, 42, 54))
            .min_size(egui::vec2(cols[0].available_width(), 32.0));
            if cols[0].add(free_btn).clicked() {
                actions.license_choice = Some(LicenseChoice::Free);
                hud.show_license_dialog = false;
            }

            let buy_btn = egui::Button::new(
                RichText::new("Support ($10)")
                    .strong()
                    .color(Color32::WHITE),
            )
            .fill(Color32::from_rgb(36, 108, 196))
            .min_size(egui::vec2(cols[1].available_width(), 32.0));
            if cols[1].add(buy_btn).clicked() {
                cols[1]
                    .ctx()
                    .open_url(egui::OpenUrl::new_tab(about::SPONSOR_ONE_TIME_URL));
                actions.license_choice = Some(LicenseChoice::Purchased);
                hud.show_license_dialog = false;
            }
        });

        ui.add_space(10.0);
        ui.horizontal(|ui| {
            ui.hyperlink_to(
                RichText::new("License terms (LICENSE.md)")
                    .small()
                    .color(Color32::from_rgb(130, 168, 220)),
                format!("{}/blob/main/LICENSE.md", about::REPO_URL),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    RichText::new("Shown once · meshwatch > License")
                        .size(10.5)
                        .color(Color32::from_rgb(122, 134, 152)),
                );
            });
        });
    });

    if !is_first_run && !open {
        hud.show_license_dialog = false;
    }
}

fn draw_kpi_summary(
    ui: &mut egui::Ui,
    hud: &mut HudState,
    asset: &LoadedAsset,
    report: Option<&ValidationReport>,
    actions: &mut HudActions,
) {
    let m = &asset.metrics;
    let size = m.bounds.size();

    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Overview")
                .size(14.0)
                .strong()
                .color(Color32::from_rgb(232, 238, 246)),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let copy_label = if hud.copied_notice_frames > 0 {
                "Copied"
            } else {
                "Copy"
            };
            if ui
                .small_button(copy_label)
                .on_hover_text("Copy markdown validation summary to clipboard")
                .clicked()
            {
                let summary = format_report_markdown(asset, report);
                ui.ctx().copy_text(summary);
                hud.copied_notice_frames = 90;
            }
            if ui
                .small_button("Reload")
                .on_hover_text("Reload file from disk preserving camera (Cmd+R)")
                .clicked()
            {
                actions.reload_active = true;
            }
        });
    });

    ui.add_space(6.0);

    Frame::new()
        .fill(Color32::from_rgb(24, 28, 37))
        .corner_radius(CornerRadius::same(6))
        .stroke(Stroke::new(1.0, Color32::from_rgb(38, 45, 58)))
        .inner_margin(Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let edge_color = if m.topology.open_edge_count > 0 {
                Color32::from_rgb(255, 138, 138)
            } else {
                Color32::from_rgb(134, 235, 170)
            };
            let tex_val = if m.texture_count > 0 {
                format!(
                    "{} (max {}px)",
                    m.texture_count,
                    m.max_texture_width.max(m.max_texture_height)
                )
            } else {
                "0".to_string()
            };

            ui.columns(2, |cols| {
                kpi_cell(
                    &mut cols[0],
                    "TRIANGLES",
                    &format_int(m.triangle_count),
                    Color32::from_rgb(232, 238, 246),
                );
                cols[0].add_space(5.0);
                kpi_cell(
                    &mut cols[0],
                    "SIZE (M)",
                    &format!("{:.2} × {:.2} × {:.2}", size.x, size.y, size.z),
                    Color32::from_rgb(210, 218, 230),
                );
                cols[0].add_space(5.0);
                kpi_cell(
                    &mut cols[0],
                    "MATERIALS",
                    &format!("{}", m.material_count),
                    Color32::from_rgb(210, 218, 230),
                );

                kpi_cell(
                    &mut cols[1],
                    "VERTICES",
                    &format!(
                        "{} ({} welded)",
                        format_int(m.vertex_count),
                        format_int(m.topology.welded_vertex_count)
                    ),
                    Color32::from_rgb(210, 218, 230),
                );
                cols[1].add_space(5.0);
                kpi_cell(
                    &mut cols[1],
                    "OPEN EDGES",
                    &format_int(m.topology.open_edge_count),
                    edge_color,
                );
                cols[1].add_space(5.0);
                kpi_cell(
                    &mut cols[1],
                    "TEXTURES",
                    &tex_val,
                    Color32::from_rgb(210, 218, 230),
                );
            });
        });
}

fn kpi_cell(ui: &mut egui::Ui, label: &str, value: &str, value_color: Color32) {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 1.0;
        ui.label(
            RichText::new(label)
                .size(9.5)
                .color(Color32::from_rgb(126, 138, 156)),
        );
        ui.label(RichText::new(value).size(12.0).strong().color(value_color));
    });
}

fn draw_budget_rules_section(
    ui: &mut egui::Ui,
    hud: &HudState,
    preset: &mut ValidationPreset,
    actions: &mut HudActions,
) {
    let summary = format!(
        "{} tris · {} · {} mat · {}",
        format_k(preset.geometry.max_triangles),
        format_tex_limit(preset.textures.max_resolution),
        preset.materials.max_materials,
        if preset.topology.require_watertight {
            "Watertight"
        } else {
            "Open OK"
        }
    );

    let header = egui::RichText::new(format!("Budget Rules   {summary}"))
        .size(12.0)
        .color(Color32::from_rgb(176, 188, 206));

    egui::CollapsingHeader::new(header)
        .id_salt("budget_rules_top")
        .default_open(hud.budget_editor_open)
        .show(ui, |ui| {
            let mut changed = false;

            ui.horizontal_wrapped(|ui| {
                if ui
                    .small_button("Prop (12k / 2K)")
                    .on_hover_text(
                        "Default game prop budget: 12k tris, 2K textures, 1 mat, watertight",
                    )
                    .clicked()
                {
                    *preset = ValidationPreset::default();
                    changed = true;
                }
                if ui
                    .small_button("Char (40k / 2K)")
                    .on_hover_text(
                        "Character budget: 40k tris, 2K textures, 2 mats, open seams allowed",
                    )
                    .clicked()
                {
                    preset.name = "Character Asset".to_string();
                    preset.geometry.max_triangles = 40_000;
                    preset.geometry.warn_triangles = 35_000;
                    preset.materials.max_materials = 2;
                    preset.textures.max_resolution = 2048;
                    preset.topology.require_watertight = false;
                    changed = true;
                }
                if ui
                    .small_button("Ship HD (25k / 4K)")
                    .on_hover_text(
                        "HD ship/kit budget: 25k tris, 4K trim sheets, 4 mats, open seams allowed",
                    )
                    .clicked()
                {
                    preset.name = "HD Ship / Trim Sheet".to_string();
                    preset.geometry.max_triangles = 25_000;
                    preset.geometry.warn_triangles = 20_000;
                    preset.materials.max_materials = 4;
                    preset.textures.max_resolution = 4096;
                    preset.topology.require_watertight = false;
                    changed = true;
                }
            });

            ui.add_space(4.0);
            egui::Grid::new("budget_rules_grid")
                .num_columns(2)
                .spacing([12.0, 4.0])
                .show(ui, |ui| {
                    ui.label(
                        RichText::new("Max triangles")
                            .small()
                            .color(Color32::from_rgb(154, 166, 184)),
                    );
                    changed |= ui
                        .add(
                            egui::DragValue::new(&mut preset.geometry.max_triangles)
                                .speed(250)
                                .range(100..=500_000),
                        )
                        .changed();
                    ui.end_row();

                    ui.label(
                        RichText::new("Max materials")
                            .small()
                            .color(Color32::from_rgb(154, 166, 184)),
                    );
                    changed |= ui
                        .add(
                            egui::DragValue::new(&mut preset.materials.max_materials)
                                .speed(1)
                                .range(1..=64),
                        )
                        .changed();
                    ui.end_row();

                    ui.label(
                        RichText::new("Max texture px")
                            .small()
                            .color(Color32::from_rgb(154, 166, 184)),
                    );
                    changed |= ui
                        .add(
                            egui::DragValue::new(&mut preset.textures.max_resolution)
                                .speed(64)
                                .range(64..=8192),
                        )
                        .changed();
                    ui.end_row();
                });

            changed |= ui
                .checkbox(
                    &mut preset.topology.require_watertight,
                    "Require watertight mesh (0 open edges)",
                )
                .changed();

            if changed {
                if preset.geometry.warn_triangles > preset.geometry.max_triangles {
                    preset.geometry.warn_triangles = preset.geometry.max_triangles;
                }
                actions.revalidate = true;
            }
        });
}

fn draw_validation_section(
    ui: &mut egui::Ui,
    hud: &HudState,
    asset: &LoadedAsset,
    rep: &ValidationReport,
    settings: &mut ViewSettings,
) {
    let fail_count = rep
        .checks
        .iter()
        .filter(|c| c.status == CheckStatus::Fail)
        .count();
    let warn_count = rep
        .checks
        .iter()
        .filter(|c| c.status == CheckStatus::Warn)
        .count();
    let pass_count = rep
        .checks
        .iter()
        .filter(|c| c.status == CheckStatus::Pass)
        .count();

    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Validation")
                .size(14.0)
                .strong()
                .color(Color32::from_rgb(232, 238, 246)),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if pass_count > 0 {
                ui.label(
                    RichText::new(format!("{pass_count} pass"))
                        .small()
                        .color(Color32::from_rgb(112, 214, 152)),
                );
            }
            if warn_count > 0 {
                ui.label(
                    RichText::new(format!("{warn_count} warn"))
                        .small()
                        .color(Color32::from_rgb(245, 198, 86)),
                );
            }
            if fail_count > 0 {
                ui.label(
                    RichText::new(format!("{fail_count} fail"))
                        .small()
                        .strong()
                        .color(Color32::from_rgb(255, 132, 136)),
                );
            }
        });
    });

    ui.add_space(6.0);

    if !hud.validation_open {
        return;
    }

    // Sort checks by severity: FAIL -> WARN -> PASS
    let mut sorted: Vec<&CheckResult> = rep.checks.iter().collect();
    sorted.sort_by_key(|c| match c.status {
        CheckStatus::Fail => 0,
        CheckStatus::Warn => 1,
        CheckStatus::Pass => 2,
    });

    let mut rendered_pass_divider = false;
    for check in sorted {
        match check.status {
            CheckStatus::Fail | CheckStatus::Warn => {
                draw_issue_card(ui, check, asset, settings);
                ui.add_space(5.0);
            }
            CheckStatus::Pass => {
                if !rendered_pass_divider && (fail_count > 0 || warn_count > 0) {
                    ui.add_space(2.0);
                    rendered_pass_divider = true;
                }
                draw_compact_pass_row(ui, check);
            }
        }
    }
}

fn draw_issue_card(
    ui: &mut egui::Ui,
    check: &CheckResult,
    asset: &LoadedAsset,
    settings: &mut ViewSettings,
) {
    let (bg, border) = match check.status {
        CheckStatus::Fail => (
            Color32::from_rgb(36, 23, 27),
            Stroke::new(1.0, Color32::from_rgb(104, 42, 48)),
        ),
        CheckStatus::Warn => (
            Color32::from_rgb(35, 31, 22),
            Stroke::new(1.0, Color32::from_rgb(102, 80, 32)),
        ),
        CheckStatus::Pass => (
            Color32::from_rgb(26, 30, 39),
            Stroke::new(1.0, Color32::from_rgb(42, 48, 60)),
        ),
    };

    Frame::new()
        .fill(bg)
        .stroke(border)
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::same(8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                status_pill(ui, check.status);
                ui.label(RichText::new(&check.label).strong());

                if check.id == "topology.watertight" && asset.metrics.topology.open_edge_count > 0 {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let btn_text = if settings.show_open_edges {
                            "Showing"
                        } else {
                            "Highlight"
                        };
                        if ui.small_button(btn_text).clicked() {
                            settings.show_open_edges = !settings.show_open_edges;
                        }
                    });
                }
            });
            ui.add_space(2.0);
            ui.label(
                RichText::new(&check.summary)
                    .size(12.5)
                    .color(Color32::from_rgb(220, 226, 236)),
            );

            if let Some(detail) = &check.detail {
                if detail.len() > 110 && detail.contains("; ") {
                    let items: Vec<&str> = detail.split("; ").collect();
                    egui::CollapsingHeader::new(
                        RichText::new(format!("Details ({})", items.len()))
                            .small()
                            .color(Color32::from_rgb(154, 166, 184)),
                    )
                    .id_salt(format!("detail_{}", check.id))
                    .default_open(false)
                    .show(ui, |ui| {
                        for item in items {
                            ui.label(
                                RichText::new(format!("• {item}"))
                                    .small()
                                    .color(Color32::from_rgb(154, 166, 184)),
                            );
                        }
                    });
                } else {
                    ui.label(
                        RichText::new(detail)
                            .small()
                            .color(Color32::from_rgb(150, 162, 178)),
                    );
                }
            }
        });
}

fn draw_compact_pass_row(ui: &mut egui::Ui, check: &CheckResult) {
    let row = ui
        .horizontal(|ui| {
            status_pill(ui, CheckStatus::Pass);
            ui.label(
                RichText::new(&check.label)
                    .size(12.0)
                    .color(Color32::from_rgb(186, 196, 210)),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    RichText::new(&check.summary)
                        .size(11.5)
                        .color(Color32::from_rgb(142, 154, 170)),
                );
            });
        })
        .response;

    if let Some(detail) = &check.detail {
        row.on_hover_text(detail);
    }
    ui.add_space(3.0);
}

fn draw_materials_section(ui: &mut egui::Ui, asset: &LoadedAsset) {
    egui::CollapsingHeader::new(
        RichText::new(format!("Materials ({})", asset.materials.len()))
            .size(12.5)
            .color(Color32::from_rgb(184, 196, 212)),
    )
    .id_salt("materials_section")
    .default_open(false)
    .show(ui, |ui| {
        if asset.materials.is_empty() {
            ui.label(
                RichText::new("Implicit glTF default material")
                    .small()
                    .color(Color32::from_rgb(142, 154, 170)),
            );
            return;
        }
        for mat in &asset.materials {
            let mut tags = Vec::new();
            if mat.base_color_texture.is_some() {
                tags.push("BC");
            }
            if mat.normal_texture.is_some() {
                tags.push("NRM");
            }
            if mat.metallic_roughness_texture.is_some() {
                tags.push("ORM");
            }
            if mat.emissive_texture.is_some() {
                tags.push("EM");
            }
            if mat.double_sided {
                tags.push("2-sided");
            }
            let tag_str = if tags.is_empty() {
                "no maps".to_string()
            } else {
                tags.join(" · ")
            };
            ui.label(
                RichText::new(&mat.name)
                    .size(12.0)
                    .strong()
                    .color(Color32::from_rgb(214, 222, 234)),
            );
            ui.label(
                RichText::new(format!(
                    "  M {:.2} · R {:.2} · {}",
                    mat.metallic_factor, mat.roughness_factor, tag_str
                ))
                .small()
                .color(Color32::from_rgb(142, 154, 170)),
            );
            ui.add_space(2.0);
        }
    });
}

fn draw_textures_section(
    ui: &mut egui::Ui,
    asset: &LoadedAsset,
    preset: &ValidationPreset,
    settings: &mut ViewSettings,
) {
    if asset.textures.is_empty() && asset.missing_textures.is_empty() {
        return;
    }

    let limit = preset.textures.max_resolution;
    let oversized = asset
        .textures
        .iter()
        .filter(|t| t.width > limit || t.height > limit)
        .count();
    let header_text = if oversized > 0 {
        format!(
            "Textures ({}) · {oversized} over limit",
            asset.textures.len()
        )
    } else {
        format!("Textures ({})", asset.textures.len())
    };

    egui::CollapsingHeader::new(
        RichText::new(header_text)
            .size(12.5)
            .color(Color32::from_rgb(184, 196, 212)),
    )
    .id_salt("textures_section")
    .default_open(false)
    .show(ui, |ui| {
        for tex in &asset.textures {
            let name = tex.name.as_deref().unwrap_or("unnamed");
            let origin = if tex.is_external { "ext" } else { "emb" };
            let over = tex.width > limit || tex.height > limit;
            let res_color = if over {
                Color32::from_rgb(255, 138, 138)
            } else {
                Color32::from_rgb(154, 166, 184)
            };

            let target_mode = tex.usages.first().copied().map(usage_to_render_mode);
            let row_text = format!("#{} {name}", tex.index);

            ui.horizontal(|ui| {
                let btn = ui.add(
                    egui::Button::new(
                        RichText::new(row_text)
                            .size(11.5)
                            .color(Color32::from_rgb(208, 218, 232)),
                    )
                    .frame(false),
                );
                if let Some(mode) = target_mode
                    && btn
                        .on_hover_text(format!("Click to isolate {} channel", mode.label()))
                        .clicked()
                {
                    settings.render_mode = mode;
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(
                        RichText::new(format!("{}×{} {origin}", tex.width, tex.height))
                            .small()
                            .color(res_color),
                    );
                });
            });
        }

        for missing in &asset.missing_textures {
            ui.label(
                RichText::new(format!("Missing: {missing}"))
                    .small()
                    .color(Color32::from_rgb(245, 194, 72)),
            );
        }
    });
}

fn usage_to_render_mode(usage: TextureUsage) -> RenderMode {
    match usage {
        TextureUsage::BaseColor => RenderMode::BaseColor,
        TextureUsage::Normal => RenderMode::Normal,
        TextureUsage::MetallicRoughness => RenderMode::Roughness,
        TextureUsage::Occlusion => RenderMode::Ao,
        TextureUsage::Emissive => RenderMode::Emissive,
    }
}

fn format_report_markdown(asset: &LoadedAsset, report: Option<&ValidationReport>) -> String {
    let m = &asset.metrics;
    let size = m.bounds.size();
    let mut out = format!(
        "**{}** — {} tris | {} verts ({} welded) | {:.2}×{:.2}×{:.2} m | {} mat(s) | {} tex (max {}×{})\n",
        asset.name,
        format_int(m.triangle_count),
        format_int(m.vertex_count),
        format_int(m.topology.welded_vertex_count),
        size.x,
        size.y,
        size.z,
        m.material_count,
        m.texture_count,
        m.max_texture_width,
        m.max_texture_height,
    );
    if let Some(rep) = report {
        out.push_str(&format!(
            "Result: **{}** (Preset: {})\n",
            rep.overall.label(),
            rep.preset_name
        ));
        for c in &rep.checks {
            out.push_str(&format!(
                "- [{}] {}: {}\n",
                c.status.label(),
                c.label,
                c.summary
            ));
        }
    }
    out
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

fn format_k(n: usize) -> String {
    if n >= 1000 && n.is_multiple_of(1000) {
        format!("{}k", n / 1000)
    } else {
        format_int(n)
    }
}

fn format_tex_limit(px: u32) -> String {
    match px {
        1024 => "1K".to_string(),
        2048 => "2K".to_string(),
        4096 => "4K".to_string(),
        8192 => "8K".to_string(),
        other => format!("{other}px"),
    }
}

/// Draws a crisp right-sidebar toggle icon (rounded frame with right-side vertical divider).
fn inspector_toggle_icon_button(ui: &mut egui::Ui, is_open: bool) -> egui::Response {
    let desired_size = egui::vec2(26.0, 22.0);
    let (rect, response) = ui.allocate_exact_size(desired_size, egui::Sense::click());
    let tooltip = if is_open {
        "Hide Inspector (I)"
    } else {
        "Show Inspector (I)"
    };
    let response = response.on_hover_text(tooltip);

    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        if response.hovered() {
            painter.rect_filled(
                rect,
                CornerRadius::same(4),
                Color32::from_rgba_unmultiplied(255, 255, 255, 18),
            );
        }

        let icon_rect = egui::Rect::from_center_size(rect.center(), egui::vec2(16.0, 13.0));
        let stroke_color = if response.hovered() {
            Color32::from_rgb(235, 240, 248)
        } else if is_open {
            Color32::from_rgb(198, 206, 218)
        } else {
            Color32::from_rgb(142, 152, 168)
        };

        let divider_x = icon_rect.left() + icon_rect.width() * 0.66;

        if is_open {
            let right_pane = egui::Rect::from_min_max(
                egui::pos2(divider_x, icon_rect.top() + 1.0),
                egui::pos2(icon_rect.right() - 1.0, icon_rect.bottom() - 1.0),
            );
            painter.rect_filled(
                right_pane,
                CornerRadius::same(1),
                Color32::from_rgba_unmultiplied(198, 206, 218, 48),
            );
        }

        painter.rect_stroke(
            icon_rect,
            CornerRadius::same(2),
            Stroke::new(1.5, stroke_color),
            egui::StrokeKind::Inside,
        );
        painter.line_segment(
            [
                egui::pos2(divider_x, icon_rect.top() + 1.0),
                egui::pos2(divider_x, icon_rect.bottom() - 1.0),
            ],
            Stroke::new(1.5, stroke_color),
        );
    }

    response
}

fn status_dot_color(status: CheckStatus) -> Color32 {
    match status {
        CheckStatus::Pass => Color32::from_rgb(86, 214, 134),
        CheckStatus::Warn => Color32::from_rgb(245, 194, 72),
        CheckStatus::Fail => Color32::from_rgb(242, 96, 98),
    }
}

fn status_pill(ui: &mut egui::Ui, status: CheckStatus) {
    let (bg, fg) = match status {
        CheckStatus::Pass => (
            Color32::from_rgb(24, 88, 48),
            Color32::from_rgb(142, 245, 178),
        ),
        CheckStatus::Warn => (
            Color32::from_rgb(102, 74, 18),
            Color32::from_rgb(255, 222, 128),
        ),
        CheckStatus::Fail => (
            Color32::from_rgb(112, 28, 32),
            Color32::from_rgb(255, 162, 165),
        ),
    };
    Frame::new()
        .fill(bg)
        .corner_radius(CornerRadius::same(4))
        .inner_margin(Margin::symmetric(6, 2))
        .show(ui, |ui| {
            ui.label(RichText::new(status.label()).size(11.0).strong().color(fg));
        });
}
