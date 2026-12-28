use crate::renderer::{RenderMode, ViewSettings};
use egui::{Align2, Color32, CornerRadius, Frame, Margin, RichText, Stroke};
use mw_core::{CheckStatus, LoadedAsset, ValidationPreset, ValidationReport};

pub struct TabInfo<'a> {
    pub id: u64,
    pub title: &'a str,
    pub status: CheckStatus,
    pub active: bool,
}

pub struct HudActions {
    pub reset_camera: bool,
    pub revalidate: bool,
    pub select_tab: Option<u64>,
    pub close_tab: Option<u64>,
    pub open_about: bool,
}

pub struct HudState {
    pub show_inspector: bool,
    pub show_about: bool,
    pub validation_open: bool,
    pub budget_editor_open: bool,
    pub hovering_file: bool,
    pub last_error: Option<String>,
    pub mcp_port: Option<u16>,
}

impl Default for HudState {
    fn default() -> Self {
        Self {
            show_inspector: true,
            show_about: false,
            validation_open: true,
            budget_editor_open: false,
            hovering_file: false,
            last_error: None,
            mcp_port: None,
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
        revalidate: false,
        select_tab: None,
        close_tab: None,
        open_about: false,
    };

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
                    .selected_text(
                        RichText::new(diag_label).color(if diag_active {
                            Color32::from_rgb(130, 210, 255)
                        } else {
                            Color32::from_rgb(190, 200, 214)
                        }),
                    )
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

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("About").clicked() {
                        actions.open_about = true;
                    }
                    let toggle_label = if hud.show_inspector {
                        "Hide Inspector"
                    } else {
                        "Inspector"
                    };
                    if ui.button(toggle_label).clicked() {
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
            .default_size(325.0)
            .min_size(270.0)
            .frame(
                Frame::new()
                    .fill(Color32::from_rgba_unmultiplied(18, 20, 26, 232))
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
                            RichText::new("Controls:\n• Left Drag: Orbit\n• Right / Shift+Left Drag: Pan\n• Scroll: Zoom\n• 1–5: PBR Channels | 6–0: Emissive, AO, UVs, Clay, Backfaces\n• W: Wireframe | G: Grid | O: Open Edges | R: Frame | [/]: Tabs")
                                .small()
                                .color(Color32::from_rgb(150, 160, 175)),
                        );
                        return;
                    };

                    let m = &asset.metrics;
                    let size = m.bounds.size();

                    ui.heading("Asset Specs");
                    ui.add_space(4.0);
                    egui::Grid::new("asset_specs_grid")
                        .num_columns(2)
                        .spacing([12.0, 4.0])
                        .show(ui, |ui| {
                            spec_row(ui, "Triangles", &format!("{}", m.triangle_count));
                            spec_row(
                                ui,
                                "Vertices",
                                &format!("{} ({} welded)", m.vertex_count, m.topology.welded_vertex_count),
                            );
                            spec_row(
                                ui,
                                "Size (m)",
                                &format!("{:.2} × {:.2} × {:.2}", size.x, size.y, size.z),
                            );
                            spec_row(ui, "Materials", &format!("{}", m.material_count));
                            spec_row(
                                ui,
                                "Textures",
                                &format!(
                                    "{} (max {}×{})",
                                    m.texture_count, m.max_texture_width, m.max_texture_height
                                ),
                            );
                            spec_row(
                                ui,
                                "Open Edges",
                                &format!("{}", m.topology.open_edge_count),
                            );
                        });

                    ui.add_space(10.0);
                    ui.separator();
                    ui.add_space(6.0);

                    // Collapsible Validation Panel
                    egui::CollapsingHeader::new(RichText::new("Validation Report").strong())
                        .default_open(hud.validation_open)
                        .show(ui, |ui| {
                            if let Some(rep) = report {
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new(&rep.preset_name)
                                            .small()
                                            .color(Color32::from_rgb(155, 166, 182)),
                                    );
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| status_pill(ui, rep.overall),
                                    );
                                });
                                ui.add_space(6.0);

                                for check in &rep.checks {
                                    Frame::new()
                                        .fill(Color32::from_rgb(26, 30, 39))
                                        .corner_radius(CornerRadius::same(6))
                                        .inner_margin(Margin::same(8))
                                        .show(ui, |ui| {
                                            ui.horizontal(|ui| {
                                                status_pill(ui, check.status);
                                                ui.label(RichText::new(&check.label).strong());
                                            });
                                            ui.label(
                                                RichText::new(&check.summary)
                                                    .color(Color32::from_rgb(214, 222, 232)),
                                            );
                                            if let Some(detail) = &check.detail {
                                                ui.label(
                                                    RichText::new(detail)
                                                        .small()
                                                        .color(Color32::from_rgb(142, 154, 170)),
                                                );
                                            }
                                        });
                                    ui.add_space(5.0);
                                }
                            }
                        });

                    ui.add_space(6.0);
                    egui::CollapsingHeader::new("Budget Rules")
                        .default_open(hud.budget_editor_open)
                        .show(ui, |ui| {
                            let mut changed = false;
                            changed |= ui
                                .add(
                                    egui::DragValue::new(&mut preset.geometry.max_triangles)
                                        .speed(100)
                                        .prefix("Max tris: "),
                                )
                                .changed();
                            changed |= ui
                                .add(
                                    egui::DragValue::new(&mut preset.materials.max_materials)
                                        .speed(1)
                                        .range(1..=64)
                                        .prefix("Max materials: "),
                                )
                                .changed();
                            changed |= ui
                                .add(
                                    egui::DragValue::new(&mut preset.textures.max_resolution)
                                        .speed(64)
                                        .range(64..=8192)
                                        .prefix("Max tex px: "),
                                )
                                .changed();
                            changed |= ui
                                .checkbox(
                                    &mut preset.topology.require_watertight,
                                    "Require watertight mesh",
                                )
                                .changed();
                            if ui.button("Reset Default Preset").clicked() {
                                *preset = ValidationPreset::default();
                                changed = true;
                            }
                            if changed {
                                actions.revalidate = true;
                            }
                        });

                    if !asset.textures.is_empty() || !asset.missing_textures.is_empty() {
                        ui.add_space(6.0);
                        egui::CollapsingHeader::new(format!("Textures ({})", asset.textures.len()))
                            .default_open(false)
                            .show(ui, |ui| {
                                for tex in &asset.textures {
                                    let name = tex.name.as_deref().unwrap_or("unnamed");
                                    let origin = if tex.is_external { "ext" } else { "emb" };
                                    ui.label(format!(
                                        "#{} {} ({}×{}, {}) {:?}",
                                        tex.index, name, tex.width, tex.height, origin, tex.usages
                                    ));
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

    // About modal window
    if hud.show_about {
        use mw_core::about;

        let mut open = hud.show_about;
        egui::Window::new(format!("About {}", about::APP_NAME))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .fixed_size([400.0, 0.0])
            .frame(
                Frame::new()
                    .fill(Color32::from_rgb(22, 26, 34))
                    .corner_radius(CornerRadius::same(10))
                    .stroke(Stroke::new(1.0, Color32::from_rgb(56, 66, 84)))
                    .inner_margin(Margin::same(18)),
            )
            .show(ui.ctx(), |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(about::APP_NAME)
                            .size(20.0)
                            .strong()
                            .color(Color32::from_rgb(238, 243, 250)),
                    );
                    ui.label(
                        RichText::new(format!("v{}", about::VERSION))
                            .size(13.0)
                            .color(Color32::from_rgb(138, 152, 172)),
                    );
                });
                ui.add_space(6.0);
                ui.label(
                    RichText::new(about::DESCRIPTION)
                        .color(Color32::from_rgb(206, 214, 226)),
                );

                ui.add_space(12.0);
                ui.separator();
                ui.add_space(10.0);

                ui.label(
                    RichText::new("About Me")
                        .strong()
                        .color(Color32::from_rgb(232, 238, 246)),
                );
                ui.add_space(4.0);
                ui.label(
                    RichText::new(about::AUTHOR_NAME)
                        .strong()
                        .color(Color32::from_rgb(214, 222, 234)),
                );
                ui.label(
                    RichText::new(about::AUTHOR_BIO)
                        .small()
                        .color(Color32::from_rgb(154, 166, 184)),
                );

                ui.add_space(10.0);
                egui::Grid::new("about_links_grid")
                    .num_columns(2)
                    .spacing([12.0, 6.0])
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new("Repository")
                                .color(Color32::from_rgb(148, 160, 178)),
                        );
                        ui.hyperlink_to("github.com/sv-tools/meshwatch", about::REPO_URL);
                        ui.end_row();

                        ui.label(
                            RichText::new("Website")
                                .color(Color32::from_rgb(148, 160, 178)),
                        );
                        ui.hyperlink_to("vilgelm.com", about::WEBSITE_URL);
                        ui.end_row();

                        ui.label(
                            RichText::new("License")
                                .color(Color32::from_rgb(148, 160, 178)),
                        );
                        ui.label(
                            RichText::new(about::LICENSE)
                                .color(Color32::from_rgb(214, 222, 234)),
                        );
                        ui.end_row();
                    });
            });
        hud.show_about = open;
    }

    actions
}

fn spec_row(ui: &mut egui::Ui, label: &str, value: &str) {
    ui.label(RichText::new(label).color(Color32::from_rgb(148, 160, 178)));
    ui.label(RichText::new(value).color(Color32::from_rgb(230, 236, 245)));
    ui.end_row();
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
