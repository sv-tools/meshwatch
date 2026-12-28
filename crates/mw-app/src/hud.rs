use crate::license::LicenseChoice;
use crate::renderer::{BackgroundPreset, LightingPreset, RenderMode, ViewSettings};
use egui::{Align2, Color32, CornerRadius, Frame, Margin, RichText, Stroke};
use mw_core::{
    CheckResult, CheckStatus, LoadedAsset, TextureUsage, ValidationPreset, ValidationReport,
    format_bytes,
};

pub struct TabInfo<'a> {
    pub id: u64,
    pub title: &'a str,
    pub status: CheckStatus,
    pub active: bool,
}

#[derive(Debug, Clone)]
pub struct AnimationPlayback {
    pub playing: bool,
    pub clip_index: usize,
    pub time: f32,
    pub speed: f32,
    pub looping: bool,
}

impl Default for AnimationPlayback {
    fn default() -> Self {
        Self {
            playing: true,
            clip_index: 0,
            time: 0.0,
            speed: 1.0,
            looping: true,
        }
    }
}

#[derive(Clone, Copy)]
pub struct PresetSourceInfo<'a> {
    pub source_path: Option<&'a std::path::Path>,
    pub matched_override: Option<&'a str>,
    pub customized: bool,
}

pub struct HudActions {
    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    pub open_file: bool,
    pub reset_camera: bool,
    pub reload_active: bool,
    pub updated_preset: Option<ValidationPreset>,
    pub reset_preset: bool,
    pub select_tab: Option<u64>,
    pub close_tab: Option<u64>,
    pub set_compare_tab: Option<Option<u64>>,
    pub export_report_card: bool,
    pub animation_scrubbed: bool,
    pub license_choice: Option<LicenseChoice>,
    pub hot_reload_toggled: Option<bool>,
    pub viewport_rect: egui::Rect,
}

pub struct HudState {
    pub show_inspector: bool,
    pub show_license_dialog: bool,
    pub license_choice: Option<LicenseChoice>,
    pub hot_reload_enabled: bool,
    pub validation_open: bool,
    pub budget_editor_open: bool,
    pub hovering_file: bool,
    pub loading_label: Option<String>,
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
            loading_label: None,
            last_error: None,
            mcp_port: None,
            copied_notice_frames: 0,
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn draw_hud(
    ui: &mut egui::Ui,
    hud: &mut HudState,
    tabs: &[TabInfo<'_>],
    compare_tab_id: Option<u64>,
    settings: &mut ViewSettings,
    preset: &ValidationPreset,
    preset_info: PresetSourceInfo<'_>,
    asset: Option<&LoadedAsset>,
    compare_asset: Option<&LoadedAsset>,
    report: Option<&ValidationReport>,
    anim_playback: Option<&mut AnimationPlayback>,
) -> HudActions {
    let mut actions = HudActions {
        open_file: false,
        reset_camera: false,
        reload_active: false,
        updated_preset: None,
        reset_preset: false,
        select_tab: None,
        close_tab: None,
        set_compare_tab: None,
        export_report_card: false,
        animation_scrubbed: false,
        license_choice: None,
        hot_reload_toggled: None,
        viewport_rect: ui.max_rect(),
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
                #[cfg(target_os = "windows")]
                {
                    if ui
                        .button("Open…")
                        .on_hover_text("Open .glb/.gltf model or PBR texture")
                        .clicked()
                    {
                        actions.open_file = true;
                    }
                    ui.separator();
                }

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
                ui.toggle_value(&mut settings.show_bounds, "Bounds")
                    .on_hover_text("Toggle 3D bounding box & floor footprint (B)");

                if let Some(a) = asset {
                    let open = a.metrics.topology.open_edge_count;
                    let nm = a.metrics.topology.non_manifold_edge_count;
                    if open > 0 || nm > 0 {
                        let label = match (open > 0, nm > 0) {
                            (true, true) => format!("Edges ({open} open, {nm} NM)"),
                            (true, false) => format!("Open Edges ({open})"),
                            (false, true) => format!("Non-Manifold ({nm})"),
                            (false, false) => unreachable!(),
                        };
                        ui.toggle_value(&mut settings.show_open_edges, label)
                            .on_hover_text(
                                "Highlight topology issues (O): Red = open boundary edges, Amber = non-manifold edges",
                            );
                    }
                }

                ui.separator();

                egui::ComboBox::from_id_salt("lighting_preset_picker")
                    .selected_text(
                        RichText::new(format!("Light: {}", settings.lighting_preset.label()))
                            .size(11.5)
                            .color(Color32::from_rgb(198, 208, 222)),
                    )
                    .width(96.0)
                    .show_ui(ui, |ui| {
                        for lp in LightingPreset::ALL {
                            if ui
                                .selectable_label(settings.lighting_preset == lp, lp.label())
                                .clicked()
                            {
                                settings.lighting_preset = lp;
                            }
                        }
                    });

                egui::ComboBox::from_id_salt("background_preset_picker")
                    .selected_text(
                        RichText::new(format!("BG: {}", settings.background_preset.label()))
                            .size(11.5)
                            .color(Color32::from_rgb(198, 208, 222)),
                    )
                    .width(78.0)
                    .show_ui(ui, |ui| {
                        for bg in BackgroundPreset::ALL {
                            if ui
                                .selectable_label(settings.background_preset == bg, bg.label())
                                .clicked()
                            {
                                settings.background_preset = bg;
                            }
                        }
                    });

                ui.toggle_value(&mut settings.turntable, "Turntable")
                    .on_hover_text("Continuous yaw spin (Space) — pauses while dragging");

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
                    if let Some(loading) = &hud.loading_label {
                        ui.label(
                            RichText::new(loading)
                                .small()
                                .color(Color32::from_rgb(130, 195, 255)),
                        );
                        ui.add(egui::Spinner::new().size(13.0));
                    }
                });
            });
        });

    // Multi-file tab bar (+ Side-by-Side Compare selector when 2+ tabs are open)
    if !tabs.is_empty() {
        egui::Panel::top("tab_bar")
            .frame(
                Frame::new()
                    .fill(Color32::from_rgba_unmultiplied(14, 16, 21, 240))
                    .inner_margin(Margin::symmetric(8, 4))
                    .stroke(Stroke::new(1.0, Color32::from_rgb(34, 39, 50))),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let compare_reserve = if tabs.len() >= 2 { 196.0 } else { 0.0 };
                    let tabs_width = (ui.available_width() - compare_reserve).max(120.0);

                    ui.allocate_ui_with_layout(
                        egui::vec2(tabs_width, 24.0),
                        egui::Layout::left_to_right(egui::Align::Center),
                        |ui| {
                            egui::ScrollArea::horizontal()
                                .id_salt("tab_bar_scroll")
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 4.0;
                                        for tab in tabs {
                                            let is_compare = compare_tab_id == Some(tab.id);
                                            let (bg, border, text_col) = if tab.active {
                                                (
                                                    Color32::from_rgb(33, 40, 54),
                                                    Stroke::new(
                                                        1.0,
                                                        Color32::from_rgb(76, 134, 198),
                                                    ),
                                                    Color32::from_rgb(236, 241, 248),
                                                )
                                            } else if is_compare {
                                                (
                                                    Color32::from_rgb(30, 38, 46),
                                                    Stroke::new(
                                                        1.0,
                                                        Color32::from_rgb(92, 182, 152),
                                                    ),
                                                    Color32::from_rgb(212, 236, 224),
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
                                                        let dot_color =
                                                            status_dot_color(tab.status);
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
                                                                    .color(Color32::from_rgb(
                                                                        138, 148, 166,
                                                                    )),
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
                        },
                    );

                    if tabs.len() >= 2 {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let selected_label = compare_tab_id
                                .and_then(|cid| tabs.iter().find(|t| t.id == cid))
                                .map(|t| format!("vs {}", t.title))
                                .unwrap_or_else(|| "Compare: Off".to_string());

                            egui::ComboBox::from_id_salt("compare_tab_picker")
                                .selected_text(RichText::new(selected_label).size(11.5).color(
                                    if compare_tab_id.is_some() {
                                        Color32::from_rgb(122, 232, 184)
                                    } else {
                                        Color32::from_rgb(164, 176, 194)
                                    },
                                ))
                                .width(170.0)
                                .show_ui(ui, |ui| {
                                    if ui
                                        .selectable_label(
                                            compare_tab_id.is_none(),
                                            "Off (Single View)",
                                        )
                                        .clicked()
                                    {
                                        actions.set_compare_tab = Some(None);
                                    }
                                    for tab in tabs.iter().filter(|t| !t.active) {
                                        if ui
                                            .selectable_label(
                                                compare_tab_id == Some(tab.id),
                                                tab.title,
                                            )
                                            .clicked()
                                        {
                                            actions.set_compare_tab = Some(Some(tab.id));
                                        }
                                    }
                                });
                        });
                    }
                });
            });
    }

    // Bottom animation playback bar (shown only when active asset has animation clips)
    if let (Some(a), Some(pb)) = (asset, anim_playback)
        && let Some(anim) = &a.animation
        && !anim.clips.is_empty()
    {
        draw_animation_bar(ui, anim, pb, &mut actions);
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
                            RichText::new("Controls:\n• Left Drag: Orbit\n• Right / Shift+Left Drag: Pan\n• Scroll: Zoom\n• 1–5: PBR Channels | 6–0, U: Diagnostic & UV Checker\n• W: Wireframe | G: Grid | B: Bounds | O: Edges | Space: Turntable\n• I: Inspector | R: Frame | Cmd+R: Reload | [/]: Tabs")
                                .small()
                                .color(Color32::from_rgb(150, 160, 175)),
                        );
                        return;
                    };

                    // 1. Compact KPI Summary Strip + Quick Actions
                    draw_kpi_summary(ui, hud, asset, report, &mut actions);

                    ui.add_space(8.0);

                    // 2. Budget Rules at Top (collapsed by default, showing active limits inline)
                    draw_budget_rules_section(ui, hud, preset, preset_info, &mut actions);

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

    // Capture the remaining central 3D viewport area after top/bottom/right panels
    let viewport_rect = ui.available_rect_before_wrap();
    actions.viewport_rect = viewport_rect;

    // Synced Side-by-Side / LOD Comparison divider + live delta overlay
    if let (Some(lhs), Some(rhs)) = (asset, compare_asset) {
        draw_comparison_overlay(ui, viewport_rect, lhs, rhs, &mut actions);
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
            if ui
                .small_button("Card")
                .on_hover_text("Export shareable Validation Report Card (.png)")
                .clicked()
            {
                actions.export_report_card = true;
            }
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
            } else if m.topology.non_manifold_edge_count > 0 {
                Color32::from_rgb(245, 198, 86)
            } else {
                Color32::from_rgb(134, 235, 170)
            };
            let edge_val = if m.topology.non_manifold_edge_count > 0 {
                format!(
                    "{} open · {} NM",
                    format_int(m.topology.open_edge_count),
                    format_int(m.topology.non_manifold_edge_count)
                )
            } else {
                format_int(m.topology.open_edge_count)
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
            let floor_y = m.pivot.floor_offset_y;
            let floor_color = if floor_y.abs() <= 0.01 {
                Color32::from_rgb(134, 235, 170)
            } else {
                Color32::from_rgb(245, 198, 86)
            };
            let floor_val = if floor_y.abs() <= 0.005 {
                "Y 0.00 m (grounded)".to_string()
            } else {
                format!("Y {floor_y:+.2} m")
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
                cols[0].add_space(5.0);
                kpi_cell(
                    &mut cols[0],
                    "EST. VRAM",
                    &format_bytes(m.vram.total_vram_bytes),
                    Color32::from_rgb(138, 206, 255),
                )
                .on_hover_text(format!(
                    "Geometry: {} | Textures (incl. mipmaps): {}",
                    format_bytes(m.vram.geometry_bytes),
                    format_bytes(m.vram.texture_bytes)
                ));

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
                kpi_cell(&mut cols[1], "TOPOLOGY EDGES", &edge_val, edge_color);
                cols[1].add_space(5.0);
                kpi_cell(
                    &mut cols[1],
                    "TEXTURES",
                    &tex_val,
                    Color32::from_rgb(210, 218, 230),
                );
                cols[1].add_space(5.0);
                kpi_cell(&mut cols[1], "FLOOR / PIVOT", &floor_val, floor_color).on_hover_text(
                    format!(
                        "Floor Y offset: {:+.3} m | XZ center offset from origin: ({:+.2}, {:+.2}) m (dist {:.2} m)",
                        m.pivot.floor_offset_y,
                        m.pivot.origin_offset_xz[0],
                        m.pivot.origin_offset_xz[1],
                        m.pivot.origin_distance_xz
                    ),
                );
            });

            if m.animation_count > 0 || m.joint_count > 0 {
                ui.add_space(5.0);
                ui.separator();
                ui.add_space(3.0);
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("ANIMATION")
                            .size(9.5)
                            .color(Color32::from_rgb(126, 138, 156)),
                    );
                    ui.label(
                        RichText::new(format!(
                            "{} clip(s) · {} joint(s)",
                            m.animation_count, m.joint_count
                        ))
                        .size(11.5)
                        .strong()
                        .color(Color32::from_rgb(168, 222, 255)),
                    );
                });
            }
        });
}

fn kpi_cell(ui: &mut egui::Ui, label: &str, value: &str, value_color: Color32) -> egui::Response {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 1.0;
        ui.label(
            RichText::new(label)
                .size(9.5)
                .color(Color32::from_rgb(126, 138, 156)),
        );
        ui.label(RichText::new(value).size(12.0).strong().color(value_color));
    })
    .response
}

fn draw_budget_rules_section(
    ui: &mut egui::Ui,
    hud: &HudState,
    preset: &ValidationPreset,
    preset_info: PresetSourceInfo<'_>,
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

    let source_tag = if preset_info.source_path.is_some() {
        if preset_info.customized {
            " [.meshwatch.toml*]"
        } else {
            " [.meshwatch.toml]"
        }
    } else if preset_info.customized {
        " [custom]"
    } else {
        ""
    };

    let header = egui::RichText::new(format!("Budget Rules{source_tag}   {summary}"))
        .size(12.0)
        .color(if preset_info.source_path.is_some() {
            Color32::from_rgb(142, 206, 246)
        } else {
            Color32::from_rgb(176, 188, 206)
        });

    egui::CollapsingHeader::new(header)
        .id_salt("budget_rules_top")
        .default_open(hud.budget_editor_open)
        .show(ui, |ui| {
            let mut edited = preset.clone();
            let mut changed = false;

            if let Some(src) = preset_info.source_path {
                ui.horizontal_wrapped(|ui| {
                    let mut note = format!("Source: .meshwatch.toml ({})", edited.name);
                    if let Some(ov) = preset_info.matched_override {
                        note.push_str(&format!(" · glob: {ov}"));
                    }
                    ui.label(
                        RichText::new(note)
                            .small()
                            .color(Color32::from_rgb(130, 200, 245)),
                    )
                    .on_hover_text(src.display().to_string());
                    if preset_info.customized
                        && ui.small_button("Reset to .meshwatch.toml").clicked()
                    {
                        actions.reset_preset = true;
                    }
                });
                ui.add_space(4.0);
            } else if preset_info.customized {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Edited manually")
                            .small()
                            .color(Color32::from_rgb(168, 178, 194)),
                    );
                    if ui.small_button("Reset to Default").clicked() {
                        actions.reset_preset = true;
                    }
                });
                ui.add_space(4.0);
            }

            ui.horizontal_wrapped(|ui| {
                if ui
                    .small_button("Prop (12k / 2K)")
                    .on_hover_text(
                        "Default game prop budget: 12k tris, 2K textures, 1 mat, watertight",
                    )
                    .clicked()
                {
                    edited = ValidationPreset::default();
                    changed = true;
                }
                if ui
                    .small_button("Char (40k / 2K)")
                    .on_hover_text(
                        "Character budget: 40k tris, 2K textures, 2 mats, open seams allowed",
                    )
                    .clicked()
                {
                    edited.name = "Character Asset".to_string();
                    edited.geometry.max_triangles = 40_000;
                    edited.geometry.warn_triangles = 35_000;
                    edited.materials.max_materials = 2;
                    edited.textures.max_resolution = 2048;
                    edited.topology.require_watertight = false;
                    edited.topology.open_edges_severity = None;
                    changed = true;
                }
                if ui
                    .small_button("Ship HD (25k / 4K)")
                    .on_hover_text(
                        "HD ship/kit budget: 25k tris, 4K trim sheets, 4 mats, open seams allowed",
                    )
                    .clicked()
                {
                    edited.name = "HD Ship / Trim Sheet".to_string();
                    edited.geometry.max_triangles = 25_000;
                    edited.geometry.warn_triangles = 20_000;
                    edited.materials.max_materials = 4;
                    edited.textures.max_resolution = 4096;
                    edited.topology.require_watertight = false;
                    edited.topology.open_edges_severity = None;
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
                            egui::DragValue::new(&mut edited.geometry.max_triangles)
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
                            egui::DragValue::new(&mut edited.materials.max_materials)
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
                            egui::DragValue::new(&mut edited.textures.max_resolution)
                                .speed(64)
                                .range(64..=8192),
                        )
                        .changed();
                    ui.end_row();
                });

            let watertight_changed = ui
                .checkbox(
                    &mut edited.topology.require_watertight,
                    "Require watertight mesh (0 open edges)",
                )
                .changed();
            if watertight_changed {
                edited.topology.open_edges_severity = None;
                changed = true;
            }

            if changed {
                if edited.geometry.warn_triangles > edited.geometry.max_triangles {
                    edited.geometry.warn_triangles = edited.geometry.max_triangles;
                }
                actions.updated_preset = Some(edited);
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

    // Render checks grouped by severity (FAIL -> WARN -> PASS) with zero heap allocation
    let mut rendered_pass_divider = false;
    for target_status in [CheckStatus::Fail, CheckStatus::Warn, CheckStatus::Pass] {
        for check in rep.checks.iter().filter(|c| c.status == target_status) {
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

                if check.id == "topology.watertight"
                    && (asset.metrics.topology.open_edge_count > 0
                        || asset.metrics.topology.non_manifold_edge_count > 0)
                {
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

            if check.id == "topology.watertight"
                && (asset.metrics.topology.open_edge_count > 0
                    || asset.metrics.topology.non_manifold_edge_count > 0)
            {
                ui.add_space(3.0);
                ui.horizontal_wrapped(|ui| {
                    if asset.metrics.topology.open_edge_count > 0 {
                        let (dot_rect, _) =
                            ui.allocate_exact_size(egui::vec2(7.0, 10.0), egui::Sense::hover());
                        ui.painter().circle_filled(
                            dot_rect.center(),
                            3.0,
                            Color32::from_rgb(255, 110, 96),
                        );
                        ui.label(
                            RichText::new(format!(
                                "{} open (red)",
                                asset.metrics.topology.open_edge_count
                            ))
                            .small()
                            .color(Color32::from_rgb(255, 110, 96)),
                        );
                    }
                    if asset.metrics.topology.non_manifold_edge_count > 0 {
                        let (dot_rect, _) =
                            ui.allocate_exact_size(egui::vec2(7.0, 10.0), egui::Sense::hover());
                        ui.painter().circle_filled(
                            dot_rect.center(),
                            3.0,
                            Color32::from_rgb(255, 206, 72),
                        );
                        ui.label(
                            RichText::new(format!(
                                "{} non-manifold (amber)",
                                asset.metrics.topology.non_manifold_edge_count
                            ))
                            .small()
                            .color(Color32::from_rgb(255, 206, 72)),
                        );
                    }
                });
            }

            if let Some(detail) = &check.detail {
                if detail.len() > 110 && detail.contains("; ") {
                    let count = detail.split("; ").count();
                    egui::CollapsingHeader::new(
                        RichText::new(format!("Details ({count})"))
                            .small()
                            .color(Color32::from_rgb(154, 166, 184)),
                    )
                    .id_salt(format!("detail_{}", check.id))
                    .default_open(false)
                    .show(ui, |ui| {
                        for item in detail.split("; ") {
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
        .vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.horizontal(|ui| {
                status_pill(ui, CheckStatus::Pass);
                ui.add(
                    egui::Label::new(
                        RichText::new(&check.label)
                            .size(12.0)
                            .strong()
                            .color(Color32::from_rgb(196, 206, 220)),
                    )
                    .truncate(),
                );
            });
            ui.horizontal(|ui| {
                ui.add_space(4.0);
                ui.add(
                    egui::Label::new(
                        RichText::new(&check.summary)
                            .size(11.5)
                            .color(Color32::from_rgb(142, 154, 170)),
                    )
                    .wrap(),
                );
            });
        })
        .response;

    if let Some(detail) = &check.detail {
        row.on_hover_text(detail);
    }
    ui.add_space(4.0);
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
                let res_label = format!("{}×{} {origin}", tex.width, tex.height);
                let name_max_w = (ui.available_width() - 96.0).max(80.0);
                ui.allocate_ui_with_layout(
                    egui::vec2(name_max_w, 18.0),
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        let btn = ui.add(
                            egui::Button::new(
                                RichText::new(&row_text)
                                    .size(11.5)
                                    .color(Color32::from_rgb(208, 218, 232)),
                            )
                            .truncate()
                            .frame(false),
                        );
                        if let Some(mode) = target_mode
                            && btn
                                .on_hover_text(format!("Click to isolate {} channel", mode.label()))
                                .clicked()
                        {
                            settings.render_mode = mode;
                        }
                    },
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(RichText::new(res_label).small().color(res_color));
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

fn draw_animation_bar(
    ui: &mut egui::Ui,
    anim: &mw_core::AnimationData,
    pb: &mut AnimationPlayback,
    actions: &mut HudActions,
) {
    if pb.clip_index >= anim.clips.len() {
        pb.clip_index = 0;
    }
    let clip = &anim.clips[pb.clip_index];
    let duration = clip.duration.max(0.001);

    egui::Panel::bottom("animation_bar")
        .frame(
            Frame::new()
                .fill(Color32::from_rgba_unmultiplied(16, 19, 26, 240))
                .inner_margin(Margin::symmetric(12, 6))
                .stroke(Stroke::new(1.0, Color32::from_rgb(40, 46, 58))),
        )
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                let play_label = if pb.playing { "Pause" } else { "Play" };
                if ui
                    .button(RichText::new(play_label).strong())
                    .on_hover_text("Play / Pause animation (P)")
                    .clicked()
                {
                    pb.playing = !pb.playing;
                }

                egui::ComboBox::from_id_salt("anim_clip_picker")
                    .selected_text(RichText::new(&clip.name).size(12.0))
                    .width(150.0)
                    .show_ui(ui, |ui| {
                        for (idx, c) in anim.clips.iter().enumerate() {
                            let label = format!("{} ({:.2}s)", c.name, c.duration);
                            if ui.selectable_label(pb.clip_index == idx, label).clicked() {
                                pb.clip_index = idx;
                                pb.time = 0.0;
                                actions.animation_scrubbed = true;
                            }
                        }
                    });

                let mut t = pb.time.clamp(0.0, duration);
                let slider_w = (ui.available_width() - 230.0).max(120.0);
                ui.spacing_mut().slider_width = slider_w;
                if ui
                    .add(egui::Slider::new(&mut t, 0.0..=duration).show_value(false))
                    .changed()
                {
                    pb.time = t;
                    actions.animation_scrubbed = true;
                }

                ui.label(
                    RichText::new(format!("{:.2}s / {:.2}s", pb.time, clip.duration))
                        .small()
                        .monospace()
                        .color(Color32::from_rgb(184, 196, 214)),
                );

                ui.toggle_value(&mut pb.looping, "Loop");

                egui::ComboBox::from_id_salt("anim_speed_picker")
                    .selected_text(RichText::new(format!("{:.2}x", pb.speed)).small())
                    .width(58.0)
                    .show_ui(ui, |ui| {
                        for spd in [0.25_f32, 0.5, 1.0, 2.0] {
                            let label = format!("{spd}x");
                            if ui
                                .selectable_label((pb.speed - spd).abs() < 0.01, label)
                                .clicked()
                            {
                                pb.speed = spd;
                            }
                        }
                    });
            });
        });
}

fn draw_comparison_overlay(
    ui: &mut egui::Ui,
    viewport_rect: egui::Rect,
    lhs: &LoadedAsset,
    rhs: &LoadedAsset,
    actions: &mut HudActions,
) {
    if viewport_rect.width() < 80.0 || viewport_rect.height() < 80.0 {
        return;
    }
    let mid_x = viewport_rect.center().x;

    // Vertical split divider line
    ui.painter().line_segment(
        [
            egui::pos2(mid_x, viewport_rect.top()),
            egui::pos2(mid_x, viewport_rect.bottom()),
        ],
        Stroke::new(1.5, Color32::from_rgba_unmultiplied(110, 155, 210, 180)),
    );

    // Left pane asset badge
    egui::Area::new(ui.make_persistent_id("compare_lhs_badge"))
        .fixed_pos(egui::pos2(
            viewport_rect.left() + 12.0,
            viewport_rect.top() + 10.0,
        ))
        .interactable(false)
        .show(ui.ctx(), |ui| {
            Frame::new()
                .fill(Color32::from_rgba_unmultiplied(16, 20, 28, 220))
                .corner_radius(CornerRadius::same(6))
                .stroke(Stroke::new(1.0, Color32::from_rgb(76, 134, 198)))
                .inner_margin(Margin::symmetric(10, 5))
                .show(ui, |ui| {
                    ui.label(
                        RichText::new(format!(
                            "L: {} ({} tris)",
                            lhs.name,
                            format_int(lhs.metrics.triangle_count)
                        ))
                        .size(11.5)
                        .strong()
                        .color(Color32::from_rgb(228, 236, 248)),
                    );
                });
        });

    // Right pane asset badge
    egui::Area::new(ui.make_persistent_id("compare_rhs_badge"))
        .fixed_pos(egui::pos2(mid_x + 12.0, viewport_rect.top() + 10.0))
        .interactable(false)
        .show(ui.ctx(), |ui| {
            Frame::new()
                .fill(Color32::from_rgba_unmultiplied(16, 20, 28, 220))
                .corner_radius(CornerRadius::same(6))
                .stroke(Stroke::new(1.0, Color32::from_rgb(92, 182, 152)))
                .inner_margin(Margin::symmetric(10, 5))
                .show(ui, |ui| {
                    ui.label(
                        RichText::new(format!(
                            "R: {} ({} tris)",
                            rhs.name,
                            format_int(rhs.metrics.triangle_count)
                        ))
                        .size(11.5)
                        .strong()
                        .color(Color32::from_rgb(212, 240, 226)),
                    );
                });
        });

    // Bottom-center live delta summary pill bar
    let lm = &lhs.metrics;
    let rm = &rhs.metrics;
    let tri_delta = format_pct_delta(lm.triangle_count, rm.triangle_count);
    let vert_delta = format_pct_delta(lm.vertex_count, rm.vertex_count);
    let vram_diff = rm.vram.total_vram_bytes as i64 - lm.vram.total_vram_bytes as i64;
    let vram_delta = if vram_diff == 0 {
        "0 B".to_string()
    } else if vram_diff > 0 {
        format!("+{}", format_bytes(vram_diff as u64))
    } else {
        format!("-{}", format_bytes((-vram_diff) as u64))
    };

    let bar_y = (viewport_rect.bottom() - 42.0).max(viewport_rect.top() + 44.0);
    egui::Area::new(ui.make_persistent_id("compare_delta_bar"))
        .fixed_pos(egui::pos2((mid_x - 240.0).max(viewport_rect.left() + 8.0), bar_y))
        .show(ui.ctx(), |ui| {
            Frame::new()
                .fill(Color32::from_rgba_unmultiplied(15, 18, 25, 235))
                .corner_radius(CornerRadius::same(7))
                .stroke(Stroke::new(1.0, Color32::from_rgb(56, 68, 88)))
                .inner_margin(Margin::symmetric(12, 6))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(format!(
                                "Tris: {tri_delta}   ·   Verts: {vert_delta}   ·   VRAM: {vram_delta}   ·   Open Edges: {} -> {}",
                                lm.topology.open_edge_count,
                                rm.topology.open_edge_count
                            ))
                            .size(11.5)
                            .color(Color32::from_rgb(214, 224, 238)),
                        );
                        if ui
                            .small_button("×")
                            .on_hover_text("Exit side-by-side comparison")
                            .clicked()
                        {
                            actions.set_compare_tab = Some(None);
                        }
                    });
                });
        });
}

fn format_pct_delta(base: usize, other: usize) -> String {
    if base == 0 {
        return if other == 0 {
            "0%".to_string()
        } else {
            format!("+{other}")
        };
    }
    let diff = other as f64 - base as f64;
    let pct = (diff / base as f64) * 100.0;
    if pct.abs() < 0.05 {
        "0.0%".to_string()
    } else {
        format!("{pct:+.1}%")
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pct_delta_formats_comparison_changes() {
        assert_eq!(format_pct_delta(1000, 500), "-50.0%");
        assert_eq!(format_pct_delta(1000, 1250), "+25.0%");
        assert_eq!(format_pct_delta(1000, 1000), "0.0%");
        assert_eq!(format_pct_delta(0, 0), "0%");
    }
}
