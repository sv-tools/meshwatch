mod camera;
mod hud;
mod license;
#[cfg(target_os = "macos")]
mod macos;
mod mcp;
mod recent;
mod renderer;
mod watcher;

use crate::camera::OrbitCamera;
use crate::hud::{HudState, TabInfo, draw_hud};
use crate::license::LicenseState;
#[cfg(target_os = "macos")]
use crate::mcp::MenuExportKind;
use crate::mcp::{AppEvent, DEFAULT_MCP_PORT, McpCommand, McpToolOutput, spawn_mcp_server};
use crate::recent::RecentFiles;
use crate::renderer::{RenderMode, Renderer, ViewSettings};
use crate::watcher::HotReloader;
use glam::Vec3;
use mw_core::{
    LoadedAsset, TextureUsage, ValidationPreset, ValidationReport, attach_external_texture,
    export_glb, export_obj, export_ply, export_stl, infer_texture_usage_from_path, load_asset,
    validate_asset,
};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoop, EventLoopProxy};
use winit::keyboard::{KeyCode, ModifiersState, PhysicalKey};
use winit::window::{Window, WindowId};

struct AssetTab {
    id: u64,
    canonical_path: PathBuf,
    asset: LoadedAsset,
    report: ValidationReport,
    camera: OrbitCamera,
    settings: ViewSettings,
}

struct App {
    initial_paths: Vec<PathBuf>,
    event_proxy: EventLoopProxy<AppEvent>,
    window: Option<Arc<Window>>,
    renderer: Option<Renderer>,
    egui_ctx: egui::Context,
    egui_state: Option<egui_winit::State>,

    tabs: Vec<AssetTab>,
    active_tab_id: Option<u64>,
    next_tab_id: u64,
    fallback_camera: OrbitCamera,
    fallback_settings: ViewSettings,

    hud: HudState,
    preset: ValidationPreset,
    recent: RecentFiles,
    license: LicenseState,
    watcher: HotReloader,

    left_pressed: bool,
    right_pressed: bool,
    middle_pressed: bool,
    modifiers: ModifiersState,
    last_cursor: Option<(f64, f64)>,
}

impl App {
    fn new(
        initial_paths: Vec<PathBuf>,
        mcp_port: Option<u16>,
        event_proxy: EventLoopProxy<AppEvent>,
    ) -> Self {
        let license = LicenseState::load_default();
        let hud = HudState {
            mcp_port,
            show_license_dialog: license.needs_prompt(),
            license_choice: license.choice(),
            ..Default::default()
        };
        let watch_proxy = event_proxy.clone();
        let watcher = HotReloader::start(hud.hot_reload_enabled, move |tab_id| {
            let _ = watch_proxy.send_event(AppEvent::HotReloadTab(tab_id));
        });
        Self {
            initial_paths,
            event_proxy,
            window: None,
            renderer: None,
            egui_ctx: egui::Context::default(),
            egui_state: None,
            tabs: Vec::new(),
            active_tab_id: None,
            next_tab_id: 1,
            fallback_camera: OrbitCamera::default(),
            fallback_settings: ViewSettings::default(),
            hud,
            preset: ValidationPreset::default(),
            recent: RecentFiles::load_default(),
            license,
            watcher,
            left_pressed: false,
            right_pressed: false,
            middle_pressed: false,
            modifiers: ModifiersState::empty(),
            last_cursor: None,
        }
    }

    fn active_tab(&self) -> Option<&AssetTab> {
        let id = self.active_tab_id?;
        self.tabs.iter().find(|t| t.id == id)
    }

    fn active_camera(&self) -> &OrbitCamera {
        self.active_tab()
            .map(|t| &t.camera)
            .unwrap_or(&self.fallback_camera)
    }

    fn active_camera_mut(&mut self) -> &mut OrbitCamera {
        let id = self.active_tab_id;
        if let Some(id) = id
            && let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id)
        {
            return &mut tab.camera;
        }
        &mut self.fallback_camera
    }

    fn active_settings(&self) -> ViewSettings {
        self.active_tab()
            .map(|t| t.settings)
            .unwrap_or(self.fallback_settings)
    }

    fn active_settings_mut(&mut self) -> &mut ViewSettings {
        let id = self.active_tab_id;
        if let Some(id) = id
            && let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id)
        {
            return &mut tab.settings;
        }
        &mut self.fallback_settings
    }

    fn update_window_title(&self) {
        if let Some(window) = &self.window {
            if let Some(tab) = self.active_tab() {
                window.set_title(&format!("meshwatch — {}", tab.asset.name));
            } else {
                window.set_title("meshwatch — .glb Asset Inspector");
            }
        }
        #[cfg(target_os = "macos")]
        {
            let stem = self.active_tab().and_then(|t| {
                Path::new(&t.asset.name)
                    .file_stem()
                    .and_then(|s| s.to_str())
            });
            macos::set_active_asset_stem(stem);
        }
    }

    fn request_redraw(&self) {
        if let Some(window) = &self.window {
            window.request_redraw();
        }
    }

    fn load_path(&mut self, path: &Path, frame_camera: bool) -> Result<u64, String> {
        let canonical = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        match load_asset(path) {
            Ok(loaded) => {
                let report = validate_asset(&loaded, &self.preset);

                // Reuse existing tab if the same file path is already open
                if let Some(existing) = self.tabs.iter_mut().find(|t| t.canonical_path == canonical)
                {
                    let tab_id = existing.id;
                    if frame_camera {
                        existing.camera.frame_bounds(loaded.metrics.bounds);
                    }
                    if let Some(renderer) = &mut self.renderer {
                        renderer.upload_asset(tab_id, &loaded);
                    }
                    existing.asset = loaded;
                    existing.report = report;
                    self.active_tab_id = Some(tab_id);
                    self.hud.last_error = None;
                    self.watch_tab(tab_id);
                    self.record_recent_file(&canonical);
                    self.update_window_title();
                    self.request_redraw();
                    return Ok(tab_id);
                }

                let tab_id = self.next_tab_id;
                self.next_tab_id += 1;

                let mut camera = OrbitCamera::default();
                camera.frame_bounds(loaded.metrics.bounds);

                if let Some(renderer) = &mut self.renderer {
                    renderer.upload_asset(tab_id, &loaded);
                }

                self.tabs.push(AssetTab {
                    id: tab_id,
                    canonical_path: canonical.clone(),
                    asset: loaded,
                    report,
                    camera,
                    settings: ViewSettings::default(),
                });
                self.active_tab_id = Some(tab_id);
                self.hud.last_error = None;
                self.watch_tab(tab_id);
                self.record_recent_file(&canonical);
                self.update_window_title();
                self.request_redraw();
                Ok(tab_id)
            }
            Err(err) => {
                let msg = format!("Failed to load {}: {err}", path.display());
                self.hud.last_error = Some(msg.clone());
                self.request_redraw();
                Err(msg)
            }
        }
    }

    fn watched_paths_for_tab(tab: &AssetTab) -> Vec<PathBuf> {
        let mut paths = Vec::new();
        let primary = tab
            .asset
            .path
            .clone()
            .unwrap_or_else(|| tab.canonical_path.clone());
        paths.push(primary.clone());

        // For .gltf assets, also watch a sibling .bin buffer with the same stem if present.
        if primary
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("gltf"))
        {
            let bin = primary.with_extension("bin");
            if bin.exists() && !paths.contains(&bin) {
                paths.push(bin);
            }
        }

        for tex in &tab.asset.textures {
            if let Some(src) = &tex.source_path
                && !paths.contains(src)
            {
                paths.push(src.clone());
            }
        }
        paths
    }

    fn watch_tab(&self, tab_id: u64) {
        if let Some(tab) = self.tabs.iter().find(|t| t.id == tab_id) {
            let paths = Self::watched_paths_for_tab(tab);
            self.watcher.watch_tab(tab_id, paths);
        }
    }

    fn hot_reload_tab(&mut self, tab_id: u64) {
        let Some(path) = self.tabs.iter().find(|t| t.id == tab_id).map(|t| {
            t.asset
                .path
                .clone()
                .unwrap_or_else(|| t.canonical_path.clone())
        }) else {
            return;
        };

        match load_asset(&path) {
            Ok(loaded) => {
                let report = validate_asset(&loaded, &self.preset);
                if let Some(renderer) = &mut self.renderer {
                    renderer.upload_asset(tab_id, &loaded);
                }
                if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) {
                    tab.asset = loaded;
                    tab.report = report;
                }
                self.watch_tab(tab_id);
                self.hud.last_error = None;
                self.request_redraw();
            }
            Err(err) => {
                self.hud.last_error =
                    Some(format!("Hot reload failed for {}: {err}", path.display()));
                self.request_redraw();
            }
        }
    }

    fn record_recent_file(&mut self, path: &Path) {
        self.recent.record(path);
        #[cfg(target_os = "macos")]
        macos::update_recent_files_menu(self.recent.entries());
    }

    fn open_paths(&mut self, paths: &[PathBuf]) {
        for path in paths {
            if is_image_path(path) {
                let _ = self.attach_texture_to_active_tab(path, None, None);
            } else {
                let _ = self.load_path(path, true);
            }
        }
    }

    #[cfg(target_os = "macos")]
    fn export_active_tab(&mut self, kind: MenuExportKind, path: &Path) {
        let result: Result<(), String> = match kind {
            MenuExportKind::ScreenshotPng => self
                .capture_screenshot(None, None, false, Some(path.to_path_buf()))
                .map(|_| ()),
            MenuExportKind::ReportJson => {
                let Some(tab) = self.active_tab() else {
                    self.hud.last_error = Some("No asset loaded to export".to_string());
                    self.request_redraw();
                    return;
                };
                let payload = json!({
                    "asset": tab.asset.name,
                    "path": tab.asset.path,
                    "metrics": tab.asset.metrics,
                    "report": tab.report,
                });
                serde_json::to_string_pretty(&payload)
                    .map_err(|e| format!("failed to serialize report: {e}"))
                    .and_then(|text| {
                        std::fs::write(path, text)
                            .map_err(|e| format!("failed to write {}: {e}", path.display()))
                    })
            }
            MenuExportKind::Glb
            | MenuExportKind::Obj
            | MenuExportKind::Stl
            | MenuExportKind::Ply => {
                let Some(tab) = self.active_tab() else {
                    self.hud.last_error = Some("No asset loaded to export".to_string());
                    self.request_redraw();
                    return;
                };
                match kind {
                    MenuExportKind::Glb => export_glb(&tab.asset, path).map_err(|e| e.to_string()),
                    MenuExportKind::Obj => export_obj(&tab.asset, path).map_err(|e| e.to_string()),
                    MenuExportKind::Stl => export_stl(&tab.asset, path).map_err(|e| e.to_string()),
                    MenuExportKind::Ply => export_ply(&tab.asset, path).map_err(|e| e.to_string()),
                    _ => Ok(()),
                }
            }
        };

        match result {
            Ok(()) => {
                self.hud.last_error = None;
                if matches!(kind, MenuExportKind::Glb) {
                    self.record_recent_file(path);
                }
            }
            Err(err) => {
                self.hud.last_error = Some(format!("Export failed: {err}"));
            }
        }
        self.request_redraw();
    }

    fn attach_texture_to_active_tab(
        &mut self,
        path: &Path,
        channel: Option<&str>,
        material_index: Option<usize>,
    ) -> Result<(), String> {
        let Some(active_id) = self.active_tab_id else {
            let msg = "Open a .glb model first before attaching an external texture".to_string();
            self.hud.last_error = Some(msg.clone());
            self.request_redraw();
            return Err(msg);
        };

        let usage = match channel.map(|s| s.to_ascii_lowercase()).as_deref() {
            None | Some("auto") => infer_texture_usage_from_path(path),
            Some("base_color" | "albedo" | "diffuse") => TextureUsage::BaseColor,
            Some("normal" | "normals") => TextureUsage::Normal,
            Some("metallic_roughness" | "orm" | "mr") => TextureUsage::MetallicRoughness,
            Some("occlusion" | "ao") => TextureUsage::Occlusion,
            Some("emissive") => TextureUsage::Emissive,
            Some(other) => {
                return Err(format!(
                    "unknown texture channel '{other}' (expected: auto, base_color, normal, metallic_roughness, occlusion, emissive)"
                ));
            }
        };

        let Some(tab) = self.tabs.iter_mut().find(|t| t.id == active_id) else {
            return Err("active tab not found".to_string());
        };

        match attach_external_texture(&mut tab.asset, path, usage, material_index) {
            Ok(_) => {
                tab.report = validate_asset(&tab.asset, &self.preset);
                if let Some(renderer) = &mut self.renderer {
                    renderer.upload_asset(active_id, &tab.asset);
                }
                self.watch_tab(active_id);
                self.hud.last_error = None;
                self.request_redraw();
                Ok(())
            }
            Err(err) => {
                let msg = format!("Failed to attach texture {}: {err}", path.display());
                self.hud.last_error = Some(msg.clone());
                self.request_redraw();
                Err(msg)
            }
        }
    }

    fn select_tab_by_id(&mut self, tab_id: u64) -> Result<(), String> {
        if self.tabs.iter().any(|t| t.id == tab_id) {
            self.active_tab_id = Some(tab_id);
            self.update_window_title();
            self.request_redraw();
            Ok(())
        } else {
            Err(format!("no open tab with id {tab_id}"))
        }
    }

    fn cycle_tab(&mut self, delta: isize) {
        if self.tabs.len() < 2 {
            return;
        }
        let current_idx = self
            .active_tab_id
            .and_then(|id| self.tabs.iter().position(|t| t.id == id))
            .unwrap_or(0) as isize;
        let len = self.tabs.len() as isize;
        let next_idx = (current_idx + delta).rem_euclid(len) as usize;
        self.active_tab_id = Some(self.tabs[next_idx].id);
        self.update_window_title();
        self.request_redraw();
    }

    fn close_tab_by_id(&mut self, tab_id: u64) -> Result<(), String> {
        let Some(pos) = self.tabs.iter().position(|t| t.id == tab_id) else {
            return Err(format!("no open tab with id {tab_id}"));
        };
        self.tabs.remove(pos);
        self.watcher.unwatch_tab(tab_id);
        if let Some(renderer) = &mut self.renderer {
            renderer.remove_scene(tab_id);
        }

        if self.active_tab_id == Some(tab_id) {
            if self.tabs.is_empty() {
                self.active_tab_id = None;
            } else {
                let next_pos = pos.min(self.tabs.len() - 1);
                self.active_tab_id = Some(self.tabs[next_pos].id);
            }
        }
        self.update_window_title();
        self.request_redraw();
        Ok(())
    }

    fn close_all_tabs(&mut self) {
        self.tabs.clear();
        self.watcher.clear_tabs();
        self.active_tab_id = None;
        if let Some(renderer) = &mut self.renderer {
            renderer.clear_scenes();
        }
        self.update_window_title();
        self.request_redraw();
    }

    fn revalidate_all_tabs(&mut self) {
        for tab in &mut self.tabs {
            tab.report = validate_asset(&tab.asset, &self.preset);
        }
    }

    fn state_json(&self) -> Value {
        let active = self.active_tab();
        let asset_json = active.map(|t| {
            let a = &t.asset;
            json!({
                "name": a.name,
                "path": a.path,
                "metrics": a.metrics,
                "materials": a.materials,
                "textures": a.textures.iter().map(|tex| json!({
                    "index": tex.index,
                    "name": tex.name,
                    "width": tex.width,
                    "height": tex.height,
                    "usages": tex.usages,
                    "is_external": tex.is_external,
                    "source_path": tex.source_path,
                })).collect::<Vec<_>>(),
                "missing_textures": a.missing_textures,
            })
        });

        let tabs_json: Vec<Value> = self
            .tabs
            .iter()
            .enumerate()
            .map(|(index, t)| {
                json!({
                    "id": t.id,
                    "index": index,
                    "name": t.asset.name,
                    "path": t.asset.path,
                    "triangles": t.asset.metrics.triangle_count,
                    "open_edges": t.asset.metrics.topology.open_edge_count,
                    "status": t.report.overall,
                    "active": Some(t.id) == self.active_tab_id,
                })
            })
            .collect();

        let camera = self.active_camera();
        let settings = self.active_settings();

        json!({
            "active_tab_id": self.active_tab_id,
            "tabs": tabs_json,
            "asset": asset_json,
            "report": active.map(|t| &t.report),
            "view": {
                "render_mode": settings.render_mode.as_id(),
                "show_wireframe": settings.show_wireframe,
                "show_grid": settings.show_grid,
                "show_open_edges": settings.show_open_edges,
                "show_inspector": self.hud.show_inspector,
                "hot_reload_enabled": self.hud.hot_reload_enabled,
            },
            "camera": {
                "target": camera.target.to_array(),
                "distance": camera.distance,
                "yaw_rad": camera.yaw,
                "pitch_rad": camera.pitch,
                "yaw_deg": camera.yaw.to_degrees(),
                "pitch_deg": camera.pitch.to_degrees(),
            },
            "preset": self.preset,
            "mcp_port": self.hud.mcp_port,
        })
    }

    fn handle_mcp_command(&mut self, cmd: McpCommand) -> Result<McpToolOutput, String> {
        match cmd {
            McpCommand::GetState => Ok(McpToolOutput::Json(self.state_json())),
            McpCommand::LoadAsset { path, frame_camera } => {
                self.load_path(&path, frame_camera)?;
                Ok(McpToolOutput::Json(self.state_json()))
            }
            McpCommand::AttachTexture {
                path,
                channel,
                material_index,
            } => {
                self.attach_texture_to_active_tab(&path, channel.as_deref(), material_index)?;
                Ok(McpToolOutput::Json(self.state_json()))
            }
            McpCommand::SelectTab {
                tab_id,
                index,
                name,
            } => {
                let target_id = if let Some(id) = tab_id {
                    id
                } else if let Some(idx) = index {
                    self.tabs.get(idx).map(|t| t.id).ok_or_else(|| {
                        format!("tab index {idx} out of range ({} open)", self.tabs.len())
                    })?
                } else if let Some(query) = name {
                    let q = query.to_ascii_lowercase();
                    self.tabs
                        .iter()
                        .find(|t| t.asset.name.to_ascii_lowercase() == q)
                        .or_else(|| {
                            self.tabs
                                .iter()
                                .find(|t| t.asset.name.to_ascii_lowercase().contains(&q))
                        })
                        .map(|t| t.id)
                        .ok_or_else(|| format!("no open tab matching '{query}'"))?
                } else {
                    return Err("provide one of 'tab_id', 'index', or 'name'".to_string());
                };
                self.select_tab_by_id(target_id)?;
                Ok(McpToolOutput::Json(self.state_json()))
            }
            McpCommand::CloseTab { tab_id, index, all } => {
                if all {
                    self.close_all_tabs();
                } else if let Some(id) = tab_id {
                    self.close_tab_by_id(id)?;
                } else if let Some(idx) = index {
                    let id = self.tabs.get(idx).map(|t| t.id).ok_or_else(|| {
                        format!("tab index {idx} out of range ({} open)", self.tabs.len())
                    })?;
                    self.close_tab_by_id(id)?;
                } else if let Some(active_id) = self.active_tab_id {
                    self.close_tab_by_id(active_id)?;
                }
                Ok(McpToolOutput::Json(self.state_json()))
            }
            McpCommand::SetView {
                render_mode,
                show_wireframe,
                show_grid,
                show_open_edges,
                show_inspector,
            } => {
                if let Some(mode_str) = render_mode {
                    let mode = RenderMode::from_id(&mode_str)?;
                    self.active_settings_mut().render_mode = mode;
                }
                if let Some(v) = show_wireframe {
                    self.active_settings_mut().show_wireframe = v;
                }
                if let Some(v) = show_grid {
                    self.active_settings_mut().show_grid = v;
                }
                if let Some(v) = show_open_edges {
                    self.active_settings_mut().show_open_edges = v;
                }
                if let Some(v) = show_inspector {
                    self.hud.show_inspector = v;
                }
                self.request_redraw();
                Ok(McpToolOutput::Json(self.state_json()))
            }
            McpCommand::SetCamera {
                preset,
                yaw_rad,
                pitch_rad,
                distance,
                target,
                frame,
            } => {
                if frame {
                    let bounds = self.active_tab().map(|t| t.asset.metrics.bounds);
                    let cam = self.active_camera_mut();
                    if let Some(b) = bounds {
                        cam.frame_bounds(b);
                    } else {
                        *cam = OrbitCamera::default();
                    }
                }
                let cam = self.active_camera_mut();
                if let Some(preset_name) = preset {
                    cam.apply_preset(&preset_name)?;
                }
                if let Some(yaw) = yaw_rad {
                    cam.yaw = yaw;
                }
                if let Some(pitch) = pitch_rad {
                    cam.pitch = pitch.clamp(-1.52, 1.52);
                }
                if let Some(dist) = distance {
                    cam.distance = dist.clamp(0.05, 5000.0);
                    cam.update_clip_planes();
                }
                if let Some(t) = target {
                    cam.target = Vec3::from_array(t);
                }
                self.request_redraw();
                Ok(McpToolOutput::Json(self.state_json()))
            }
            McpCommand::SetValidationRules {
                max_triangles,
                warn_triangles,
                max_materials,
                max_texture_resolution,
                require_watertight,
                reset_default,
            } => {
                if reset_default {
                    self.preset = ValidationPreset::default();
                }
                if let Some(v) = max_triangles {
                    self.preset.geometry.max_triangles = v;
                    if self.preset.geometry.warn_triangles > v {
                        self.preset.geometry.warn_triangles = v;
                    }
                }
                if let Some(v) = warn_triangles {
                    self.preset.geometry.warn_triangles = v;
                }
                if let Some(v) = max_materials {
                    self.preset.materials.max_materials = v;
                }
                if let Some(v) = max_texture_resolution {
                    self.preset.textures.max_resolution = v;
                }
                if let Some(v) = require_watertight {
                    self.preset.topology.require_watertight = v;
                }
                self.revalidate_all_tabs();
                self.request_redraw();
                Ok(McpToolOutput::Json(self.state_json()))
            }
            McpCommand::TakeScreenshot {
                width,
                height,
                include_hud,
                save_path,
            } => self.capture_screenshot(width, height, include_hud, save_path),
        }
    }

    fn capture_screenshot(
        &mut self,
        width: Option<u32>,
        height: Option<u32>,
        include_hud: bool,
        save_path: Option<PathBuf>,
    ) -> Result<McpToolOutput, String> {
        let Some(window) = self.window.as_ref() else {
            return Err("window is not initialized yet".to_string());
        };
        let scale = window.scale_factor() as f32;
        let (phys_w, phys_h) = self
            .renderer
            .as_ref()
            .map(Renderer::viewport_size)
            .unwrap_or((1280, 800));
        let default_w = ((phys_w as f32) / scale.max(1.0)).round() as u32;
        let default_h = ((phys_h as f32) / scale.max(1.0)).round() as u32;

        let out_w = width.unwrap_or(default_w.max(64)).clamp(64, 3840);
        let out_h = height.unwrap_or(default_h.max(64)).clamp(64, 2160);
        let shot_ppp = 1.0_f32;

        let active_id = self.active_tab_id;
        let mut settings_copy = self.active_settings();

        let egui_output = if include_hud {
            let mut raw_input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(out_w as f32 / shot_ppp, out_h as f32 / shot_ppp),
                )),
                ..Default::default()
            };
            raw_input
                .viewports
                .entry(egui::ViewportId::ROOT)
                .or_default()
                .native_pixels_per_point = Some(shot_ppp);

            let tab_infos: Vec<TabInfo<'_>> = self
                .tabs
                .iter()
                .map(|t| TabInfo {
                    id: t.id,
                    title: &t.asset.name,
                    status: t.report.overall,
                    active: Some(t.id) == active_id,
                })
                .collect();
            let active_tab = active_id.and_then(|id| self.tabs.iter().find(|t| t.id == id));

            let out = self.egui_ctx.run_ui(raw_input, |ui| {
                let _ = draw_hud(
                    ui,
                    &mut self.hud,
                    &tab_infos,
                    &mut settings_copy,
                    &mut self.preset,
                    active_tab.map(|t| &t.asset),
                    active_tab.map(|t| &t.report),
                );
            });
            Some(out)
        } else {
            None
        };

        let camera = self.active_camera().clone();
        let active_name = self.active_tab().map(|t| t.asset.name.clone());

        let Some(renderer) = self.renderer.as_mut() else {
            return Err("renderer is not initialized yet".to_string());
        };

        let egui_frame = egui_output.map(|out| (&self.egui_ctx, out, shot_ppp));
        let png_bytes =
            renderer.capture_png(active_id, out_w, out_h, &camera, settings_copy, egui_frame)?;

        if let Some(path) = &save_path {
            if let Some(parent) = path.parent()
                && !parent.as_os_str().is_empty()
            {
                std::fs::create_dir_all(parent)
                    .map_err(|e| format!("failed to create directory {}: {e}", parent.display()))?;
            }
            std::fs::write(path, &png_bytes)
                .map_err(|e| format!("failed to write screenshot {}: {e}", path.display()))?;
        }

        let summary = json!({
            "width": out_w,
            "height": out_h,
            "bytes": png_bytes.len(),
            "include_hud": include_hud,
            "render_mode": settings_copy.render_mode.as_id(),
            "asset": active_name,
            "active_tab_id": active_id,
            "open_tabs": self.tabs.len(),
            "saved_path": save_path,
        });

        Ok(McpToolOutput::Screenshot { png_bytes, summary })
    }

    fn render_frame(&mut self) {
        let Some(window) = self.window.as_ref().cloned() else {
            return;
        };
        let raw_input = {
            let Some(egui_state) = self.egui_state.as_mut() else {
                return;
            };
            egui_state.take_egui_input(&window)
        };

        let active_id = self.active_tab_id;
        let mut settings_copy = self.active_settings();
        let mut hud_actions = None;

        let full_output = {
            let tab_infos: Vec<TabInfo<'_>> = self
                .tabs
                .iter()
                .map(|t| TabInfo {
                    id: t.id,
                    title: &t.asset.name,
                    status: t.report.overall,
                    active: Some(t.id) == active_id,
                })
                .collect();
            let active_tab = active_id.and_then(|id| self.tabs.iter().find(|t| t.id == id));

            self.egui_ctx.run_ui(raw_input, |ui| {
                hud_actions = Some(draw_hud(
                    ui,
                    &mut self.hud,
                    &tab_infos,
                    &mut settings_copy,
                    &mut self.preset,
                    active_tab.map(|t| &t.asset),
                    active_tab.map(|t| &t.report),
                ));
            })
        };

        if let Some(egui_state) = self.egui_state.as_mut() {
            egui_state.handle_platform_output(&window, full_output.platform_output.clone());
        }

        // Persist any HUD toggle updates back into the active tab
        *self.active_settings_mut() = settings_copy;

        let mut needs_extra_redraw = false;
        if let Some(actions) = hud_actions {
            if let Some(tab_id) = actions.close_tab {
                let _ = self.close_tab_by_id(tab_id);
                needs_extra_redraw = true;
            } else if let Some(tab_id) = actions.select_tab {
                let _ = self.select_tab_by_id(tab_id);
                needs_extra_redraw = true;
            }
            if actions.reload_active
                && let Some(path) = self.active_tab().and_then(|t| t.asset.path.clone())
            {
                let _ = self.load_path(&path, false);
                needs_extra_redraw = true;
            }
            if actions.reset_camera {
                let bounds = self.active_tab().map(|t| t.asset.metrics.bounds);
                let cam = self.active_camera_mut();
                if let Some(b) = bounds {
                    cam.frame_bounds(b);
                } else {
                    *cam = OrbitCamera::default();
                }
            }
            if actions.revalidate {
                self.revalidate_all_tabs();
                needs_extra_redraw = true;
            }
            if let Some(choice) = actions.license_choice {
                self.license.set_choice(choice);
                self.hud.license_choice = Some(choice);
                self.hud.show_license_dialog = false;
                needs_extra_redraw = true;
            }
            if let Some(enabled) = actions.hot_reload_toggled {
                self.watcher.set_enabled(enabled);
                needs_extra_redraw = true;
            }
        }

        let current_active_id = self.active_tab_id;
        let current_settings = self.active_settings();
        let camera_snapshot = self.active_camera().clone();
        let ppp = window.scale_factor() as f32;

        if let Some(renderer) = self.renderer.as_mut()
            && let Err(err) = renderer.render(
                current_active_id,
                &camera_snapshot,
                current_settings,
                &self.egui_ctx,
                full_output,
                ppp,
            )
        {
            eprintln!("render error: {err}");
        }

        if needs_extra_redraw {
            window.request_redraw();
        }
    }
}

impl ApplicationHandler<AppEvent> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }

        let attrs = Window::default_attributes()
            .with_title("meshwatch — .glb Asset Inspector")
            .with_inner_size(LogicalSize::new(1280.0, 800.0));

        let window = Arc::new(
            event_loop
                .create_window(attrs)
                .expect("failed to create window"),
        );

        let renderer = Renderer::new(Arc::clone(&window)).expect("failed to initialize wgpu");
        let viewport_id = self.egui_ctx.viewport_id();
        let egui_state = egui_winit::State::new(
            self.egui_ctx.clone(),
            viewport_id,
            &window,
            Some(window.scale_factor() as f32),
            window.theme(),
            None,
        );

        self.window = Some(window);
        self.renderer = Some(renderer);
        self.egui_state = Some(egui_state);

        #[cfg(target_os = "macos")]
        macos::install_app_icon_and_menus(self.event_proxy.clone(), self.recent.entries());

        let initial = std::mem::take(&mut self.initial_paths);
        for path in initial {
            let _ = self.load_path(&path, true);
        }
    }

    fn user_event(&mut self, _event_loop: &ActiveEventLoop, event: AppEvent) {
        match event {
            AppEvent::Mcp(req) => {
                let result = self.handle_mcp_command(req.command);
                let _ = req.reply.send(result);
            }
            AppEvent::HotReloadTab(tab_id) => {
                if self.hud.hot_reload_enabled {
                    self.hot_reload_tab(tab_id);
                }
            }
            #[cfg(target_os = "macos")]
            AppEvent::OpenFiles(paths) => {
                self.open_paths(&paths);
            }
            #[cfg(target_os = "macos")]
            AppEvent::ExportActive { kind, path } => {
                self.export_active_tab(kind, &path);
            }
            #[cfg(target_os = "macos")]
            AppEvent::ReloadActive => {
                if let Some(path) = self.active_tab().and_then(|t| t.asset.path.clone()) {
                    let _ = self.load_path(&path, false);
                }
            }
            #[cfg(target_os = "macos")]
            AppEvent::CloseActiveTab => {
                if let Some(id) = self.active_tab_id {
                    let _ = self.close_tab_by_id(id);
                }
            }
            #[cfg(target_os = "macos")]
            AppEvent::ClearRecentFiles => {
                self.recent.clear();
                macos::update_recent_files_menu(self.recent.entries());
            }
            #[cfg(target_os = "macos")]
            AppEvent::ShowLicenseDialog => {
                self.hud.show_license_dialog = true;
                self.request_redraw();
            }
        }
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _window_id: WindowId,
        event: WindowEvent,
    ) {
        let mut egui_consumed = false;
        if let (Some(window), Some(egui_state)) = (self.window.as_ref(), self.egui_state.as_mut()) {
            let resp = egui_state.on_window_event(window, &event);
            egui_consumed = resp.consumed;
            if resp.repaint {
                window.request_redraw();
            }
        }

        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(new_size) => {
                if let Some(renderer) = &mut self.renderer {
                    renderer.resize(new_size.width, new_size.height);
                }
                self.request_redraw();
            }
            WindowEvent::HoveredFile(_) => {
                self.hud.hovering_file = true;
                self.request_redraw();
            }
            WindowEvent::HoveredFileCancelled => {
                self.hud.hovering_file = false;
                self.request_redraw();
            }
            WindowEvent::DroppedFile(path) => {
                self.hud.hovering_file = false;
                if is_image_path(&path) {
                    let _ = self.attach_texture_to_active_tab(&path, None, None);
                } else {
                    let _ = self.load_path(&path, true);
                }
            }
            WindowEvent::ModifiersChanged(mods) => {
                self.modifiers = mods.state();
            }
            WindowEvent::MouseInput { state, button, .. } => {
                let pressed = state == ElementState::Pressed && !egui_consumed;
                match button {
                    MouseButton::Left => self.left_pressed = pressed,
                    MouseButton::Right => self.right_pressed = pressed,
                    MouseButton::Middle => self.middle_pressed = pressed,
                    _ => {}
                }
                if state == ElementState::Released {
                    match button {
                        MouseButton::Left => self.left_pressed = false,
                        MouseButton::Right => self.right_pressed = false,
                        MouseButton::Middle => self.middle_pressed = false,
                        _ => {}
                    }
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                let current = (position.x, position.y);
                if let Some(prev) = self.last_cursor
                    && !egui_consumed
                {
                    let dx = (current.0 - prev.0) as f32;
                    let dy = (current.1 - prev.1) as f32;
                    let height = self
                        .renderer
                        .as_ref()
                        .map(|r| r.viewport_size().1 as f32)
                        .unwrap_or(800.0);

                    if self.right_pressed
                        || self.middle_pressed
                        || (self.left_pressed && self.modifiers.shift_key())
                    {
                        self.active_camera_mut().pan(dx, dy, height);
                        self.request_redraw();
                    } else if self.left_pressed {
                        self.active_camera_mut().orbit(dx, dy);
                        self.request_redraw();
                    }
                }
                self.last_cursor = Some(current);
            }
            WindowEvent::MouseWheel { delta, .. } => {
                if !egui_consumed && !self.egui_ctx.egui_wants_pointer_input() {
                    let scroll = match delta {
                        MouseScrollDelta::LineDelta(_, y) => y,
                        MouseScrollDelta::PixelDelta(pos) => (pos.y as f32) * 0.05,
                    };
                    self.active_camera_mut().zoom(scroll);
                    self.request_redraw();
                }
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if event.state == ElementState::Pressed
                    && !egui_consumed
                    && !self.egui_ctx.egui_wants_keyboard_input()
                    && let PhysicalKey::Code(code) = event.physical_key
                {
                    let cmd_or_ctrl = self.modifiers.super_key() || self.modifiers.control_key();
                    if cmd_or_ctrl && code == KeyCode::KeyW {
                        if let Some(id) = self.active_tab_id {
                            let _ = self.close_tab_by_id(id);
                        }
                        return;
                    }
                    if cmd_or_ctrl && code == KeyCode::KeyR {
                        if let Some(path) = self.active_tab().and_then(|t| t.asset.path.clone()) {
                            let _ = self.load_path(&path, false);
                        }
                        return;
                    }

                    match code {
                        KeyCode::Digit1 => {
                            self.active_settings_mut().render_mode = RenderMode::PbrLit
                        }
                        KeyCode::Digit2 => {
                            self.active_settings_mut().render_mode = RenderMode::BaseColor
                        }
                        KeyCode::Digit3 => {
                            self.active_settings_mut().render_mode = RenderMode::Normal
                        }
                        KeyCode::Digit4 => {
                            self.active_settings_mut().render_mode = RenderMode::Metallic
                        }
                        KeyCode::Digit5 => {
                            self.active_settings_mut().render_mode = RenderMode::Roughness
                        }
                        KeyCode::Digit6 => {
                            self.active_settings_mut().render_mode = RenderMode::Emissive
                        }
                        KeyCode::Digit7 => self.active_settings_mut().render_mode = RenderMode::Ao,
                        KeyCode::Digit8 => self.active_settings_mut().render_mode = RenderMode::Uvs,
                        KeyCode::Digit9 => {
                            self.active_settings_mut().render_mode = RenderMode::Clay
                        }
                        KeyCode::Digit0 => {
                            self.active_settings_mut().render_mode = RenderMode::Backfaces
                        }
                        KeyCode::KeyW => {
                            let s = self.active_settings_mut();
                            s.show_wireframe = !s.show_wireframe;
                        }
                        KeyCode::KeyG => {
                            let s = self.active_settings_mut();
                            s.show_grid = !s.show_grid;
                        }
                        KeyCode::KeyO => {
                            let s = self.active_settings_mut();
                            s.show_open_edges = !s.show_open_edges;
                        }
                        KeyCode::KeyI => {
                            self.hud.show_inspector = !self.hud.show_inspector;
                        }
                        KeyCode::BracketLeft => self.cycle_tab(-1),
                        KeyCode::BracketRight => self.cycle_tab(1),
                        KeyCode::KeyR => {
                            let bounds = self.active_tab().map(|t| t.asset.metrics.bounds);
                            let cam = self.active_camera_mut();
                            if let Some(b) = bounds {
                                cam.frame_bounds(b);
                            } else {
                                *cam = OrbitCamera::default();
                            }
                        }
                        _ => {}
                    }
                    self.request_redraw();
                }
            }
            WindowEvent::RedrawRequested => {
                self.render_frame();
            }
            _ => {}
        }
    }
}

struct LaunchArgs {
    initial_paths: Vec<PathBuf>,
    mcp_port: Option<u16>,
}

fn is_image_path(path: &Path) -> bool {
    path.extension()
        .and_then(|s| s.to_str())
        .is_some_and(|ext| {
            ext.eq_ignore_ascii_case("png")
                || ext.eq_ignore_ascii_case("jpg")
                || ext.eq_ignore_ascii_case("jpeg")
        })
}

fn parse_launch_args() -> LaunchArgs {
    let mut initial_paths = Vec::new();
    let mut mcp_port = std::env::var("MESHWATCH_MCP_PORT")
        .ok()
        .and_then(|s| s.parse::<u16>().ok())
        .or(Some(DEFAULT_MCP_PORT));

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--no-mcp" {
            mcp_port = None;
        } else if arg == "--mcp-port" {
            if let Some(val) = args.next()
                && let Ok(p) = val.parse::<u16>()
            {
                mcp_port = if p == 0 { None } else { Some(p) };
            }
        } else if let Some(val) = arg.strip_prefix("--mcp-port=") {
            if let Ok(p) = val.parse::<u16>() {
                mcp_port = if p == 0 { None } else { Some(p) };
            }
        } else if !arg.starts_with('-') {
            initial_paths.push(PathBuf::from(arg));
        }
    }

    LaunchArgs {
        initial_paths,
        mcp_port,
    }
}

fn main() {
    let args = parse_launch_args();
    let event_loop = EventLoop::<AppEvent>::with_user_event()
        .build()
        .expect("failed to create event loop");

    let active_port =
        args.mcp_port.and_then(
            |port| match spawn_mcp_server(port, event_loop.create_proxy()) {
                Ok(bound) => {
                    eprintln!("meshwatch MCP server listening at http://127.0.0.1:{bound}/mcp");
                    Some(bound)
                }
                Err(err) => {
                    eprintln!("warning: {err}");
                    None
                }
            },
        );

    let mut app = App::new(args.initial_paths, active_port, event_loop.create_proxy());
    event_loop.run_app(&mut app).expect("event loop error");
}
