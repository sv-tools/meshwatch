mod camera;
mod hud;
mod license;
#[cfg(target_os = "macos")]
mod macos;
mod mcp;
mod recent;
mod renderer;
mod report_card;
mod watcher;

use crate::camera::OrbitCamera;
use crate::hud::{AnimationPlayback, HudState, PresetSourceInfo, TabInfo, draw_hud};
use crate::license::LicenseState;
#[cfg(target_os = "macos")]
use crate::mcp::MenuExportKind;
use crate::mcp::{
    AppEvent, BackgroundLoadResult, DEFAULT_MCP_PORT, LoadedBackgroundAsset, McpCommand,
    McpToolOutput, spawn_mcp_server, spawn_mcp_server_headless,
};
use crate::recent::RecentFiles;
use crate::renderer::{
    BackgroundPreset, LightingPreset, RenderMode, Renderer, SceneLayout, ViewSettings,
    encode_rgba_png,
};
use crate::report_card::{
    CARD_HEIGHT_PX, CARD_PPP, CARD_WIDTH_PX, card_scene_viewport_px, draw_report_card_ui,
};
use crate::watcher::HotReloader;
use glam::Vec3;
use mw_core::{
    AnimationScratch, LoadOptions, LoadedAsset, ProjectConfig, ResolvedPreset, RuleSeverity,
    TextureUsage, ValidationPreset, ValidationReport, attach_external_texture, build_fix_plan,
    diff_paths, infer_texture_usage_from_path, load_asset_with_options, resolve_preset_for_asset,
    validate_asset,
};
#[cfg(target_os = "macos")]
use mw_core::{export_glb, export_obj, export_ply, export_stl};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;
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
    preset: ValidationPreset,
    preset_source: Option<PathBuf>,
    matched_override: Option<String>,
    preset_customized: bool,
    camera: OrbitCamera,
    settings: ViewSettings,
    anim_playback: AnimationPlayback,
    anim_scratch: AnimationScratch,
}

struct App {
    initial_paths: Vec<PathBuf>,
    extra_texture_roots: Vec<PathBuf>,
    cli_prefer_ktx2: bool,
    event_proxy: Option<EventLoopProxy<AppEvent>>,
    window: Option<Arc<Window>>,
    renderer: Option<Renderer>,
    egui_ctx: egui::Context,
    egui_state: Option<egui_winit::State>,

    tabs: Vec<AssetTab>,
    active_tab_id: Option<u64>,
    compare_tab_id: Option<u64>,
    next_tab_id: u64,
    fallback_camera: OrbitCamera,
    fallback_settings: ViewSettings,

    hud: HudState,
    preset: ValidationPreset,
    recent: RecentFiles,
    license: LicenseState,
    watcher: HotReloader,

    next_load_id: u64,
    pending_loads: Vec<(u64, String)>,
    latest_load_by_path: HashMap<PathBuf, u64>,

    left_pressed: bool,
    right_pressed: bool,
    middle_pressed: bool,
    modifiers: ModifiersState,
    last_cursor: Option<(f64, f64)>,
    last_frame_instant: Instant,
}

impl App {
    fn new(
        initial_paths: Vec<PathBuf>,
        extra_texture_roots: Vec<PathBuf>,
        cli_prefer_ktx2: bool,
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
            extra_texture_roots,
            cli_prefer_ktx2,
            event_proxy: Some(event_proxy),
            window: None,
            renderer: None,
            egui_ctx: egui::Context::default(),
            egui_state: None,
            tabs: Vec::new(),
            active_tab_id: None,
            compare_tab_id: None,
            next_tab_id: 1,
            fallback_camera: OrbitCamera::default(),
            fallback_settings: ViewSettings::default(),
            hud,
            preset: ValidationPreset::default(),
            recent: RecentFiles::load_default(),
            license,
            watcher,
            next_load_id: 1,
            pending_loads: Vec::new(),
            latest_load_by_path: HashMap::new(),
            left_pressed: false,
            right_pressed: false,
            middle_pressed: false,
            modifiers: ModifiersState::empty(),
            last_cursor: None,
            last_frame_instant: Instant::now(),
        }
    }

    fn effective_compare_tab_id(&self) -> Option<u64> {
        let cmp = self.compare_tab_id?;
        if Some(cmp) == self.active_tab_id {
            return None;
        }
        self.tabs.iter().any(|t| t.id == cmp).then_some(cmp)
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

    fn active_preset(&self) -> &ValidationPreset {
        self.active_tab().map(|t| &t.preset).unwrap_or(&self.preset)
    }

    fn resolve_tab_preset(&mut self, asset_path: &Path) -> ResolvedPreset {
        match resolve_preset_for_asset(asset_path) {
            Ok(resolved) => {
                self.hud.last_error = None;
                resolved
            }
            Err(err) => {
                self.hud.last_error = Some(format!(
                    "Failed to parse .meshwatch.toml (using default): {err}"
                ));
                ResolvedPreset {
                    preset: ValidationPreset::default(),
                    source_path: None,
                    matched_overrides: Vec::new(),
                }
            }
        }
    }

    fn update_loading_indicator(&mut self) {
        self.hud.loading_label = match self.pending_loads.as_slice() {
            [] => None,
            [(_, label)] => Some(format!("Loading {label}...")),
            many => Some(format!("Loading {} assets...", many.len())),
        };
    }

    fn spawn_background_load(
        &mut self,
        path: PathBuf,
        frame_camera: bool,
        hot_reload_tab_id: Option<u64>,
    ) {
        let request_id = self.next_load_id;
        self.next_load_id += 1;

        let canonical_path = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
        self.latest_load_by_path
            .insert(canonical_path.clone(), request_id);

        let label = path
            .file_name()
            .and_then(|s| s.to_str())
            .map(str::to_string)
            .unwrap_or_else(|| path.display().to_string());
        self.pending_loads.push((request_id, label));
        self.update_loading_indicator();
        self.request_redraw();

        let Some(proxy) = self.event_proxy.clone() else {
            return;
        };
        let cli_texture_roots = self.extra_texture_roots.clone();
        let cli_prefer_ktx2 = self.cli_prefer_ktx2;
        let _ = std::thread::Builder::new()
            .name("meshwatch-loader".to_string())
            .spawn(move || {
                // Resolve .meshwatch.toml first so configured [textures] search_roots are available during asset loading.
                let (resolved_preset, preset_error) =
                    match resolve_preset_for_asset(&canonical_path) {
                        Ok(resolved) => (resolved, None),
                        Err(err) => (
                            ResolvedPreset {
                                preset: ValidationPreset::default(),
                                source_path: None,
                                matched_overrides: Vec::new(),
                            },
                            Some(format!(
                                "Failed to parse .meshwatch.toml (using default): {err}"
                            )),
                        ),
                    };

                let mut texture_roots = resolved_preset.resolved_texture_roots();
                for root in cli_texture_roots {
                    if !texture_roots.contains(&root) {
                        texture_roots.push(root);
                    }
                }
                let load_opts = LoadOptions::with_texture_roots(texture_roots).with_prefer_ktx2(
                    cli_prefer_ktx2 || resolved_preset.preset.textures.prefer_ktx2,
                );

                let result = match load_asset_with_options(&path, load_opts) {
                    Ok(asset) => {
                        let report = validate_asset(&asset, &resolved_preset.preset);
                        Ok(LoadedBackgroundAsset {
                            asset,
                            resolved_preset,
                            preset_error,
                            report,
                        })
                    }
                    Err(err) => Err(err.to_string()),
                };

                let _ = proxy.send_event(AppEvent::AssetLoaded(Box::new(BackgroundLoadResult {
                    request_id,
                    path,
                    canonical_path,
                    frame_camera,
                    hot_reload_tab_id,
                    result,
                })));
            });
    }

    fn handle_background_load_result(&mut self, msg: BackgroundLoadResult) {
        self.pending_loads.retain(|(id, _)| *id != msg.request_id);
        self.update_loading_indicator();

        // Discard superseded load results when the same file was reloaded again in flight.
        if self
            .latest_load_by_path
            .get(&msg.canonical_path)
            .is_some_and(|&latest| latest != msg.request_id)
        {
            self.request_redraw();
            return;
        }

        match msg.result {
            Ok(payload) => {
                self.hud.last_error = payload.preset_error;
                if let Some(tab_id) = msg.hot_reload_tab_id {
                    self.apply_hot_reload_payload(
                        tab_id,
                        payload.asset,
                        payload.resolved_preset,
                        payload.report,
                    );
                } else {
                    self.apply_loaded_tab(
                        msg.canonical_path,
                        payload.asset,
                        payload.resolved_preset,
                        payload.report,
                        msg.frame_camera,
                    );
                }
            }
            Err(err) => {
                let prefix = if msg.hot_reload_tab_id.is_some() {
                    "Hot reload failed for"
                } else {
                    "Failed to load"
                };
                self.hud.last_error = Some(format!("{prefix} {}: {err}", msg.path.display()));
                self.request_redraw();
            }
        }
    }

    fn apply_loaded_tab(
        &mut self,
        canonical: PathBuf,
        loaded: LoadedAsset,
        resolved: ResolvedPreset,
        report: ValidationReport,
        frame_camera: bool,
    ) -> u64 {
        let matched_override = resolved.matched_override().map(str::to_string);

        // Reuse existing tab if the same file path is already open
        if let Some(existing) = self.tabs.iter_mut().find(|t| t.canonical_path == canonical) {
            let tab_id = existing.id;
            if frame_camera {
                existing.camera.frame_bounds(loaded.metrics.bounds);
            }
            if let Some(renderer) = &mut self.renderer {
                renderer.upload_asset(tab_id, &loaded);
            }
            if let Some(anim) = &loaded.animation {
                if existing.anim_playback.clip_index >= anim.clips.len() {
                    existing.anim_playback.clip_index = 0;
                    existing.anim_playback.time = 0.0;
                }
            } else {
                existing.anim_playback = AnimationPlayback::default();
            }
            existing.asset = loaded;
            existing.preset = resolved.preset;
            existing.preset_source = resolved.source_path;
            existing.matched_override = matched_override;
            existing.preset_customized = false;
            existing.report = report;
            self.active_tab_id = Some(tab_id);
            self.apply_animation_frame(tab_id);
            if self.window.is_some() {
                self.watch_tab(tab_id);
                self.record_recent_file(&canonical);
                self.update_window_title();
                self.request_redraw();
            }
            return tab_id;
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
            preset: resolved.preset,
            preset_source: resolved.source_path,
            matched_override,
            preset_customized: false,
            camera,
            settings: ViewSettings::default(),
            anim_playback: AnimationPlayback::default(),
            anim_scratch: AnimationScratch::default(),
        });
        self.active_tab_id = Some(tab_id);
        // In windowless --headless MCP mode, bound open tabs (and GPU scenes/VRAM) to prevent
        // unbounded memory growth across long multi-hundred-model AI inspection sessions.
        const MAX_HEADLESS_TABS: usize = 4;
        if self.window.is_none() {
            while self.tabs.len() > MAX_HEADLESS_TABS {
                if let Some(evict_id) = self
                    .tabs
                    .iter()
                    .find(|t| Some(t.id) != self.active_tab_id)
                    .map(|t| t.id)
                {
                    let _ = self.close_tab_by_id(evict_id);
                } else {
                    break;
                }
            }
        }
        if self.window.is_some() {
            self.watch_tab(tab_id);
            self.record_recent_file(&canonical);
            self.update_window_title();
            self.request_redraw();
        }
        tab_id
    }

    fn apply_hot_reload_payload(
        &mut self,
        tab_id: u64,
        loaded: LoadedAsset,
        resolved: ResolvedPreset,
        report: ValidationReport,
    ) {
        if !self.tabs.iter().any(|t| t.id == tab_id) {
            return;
        }
        let matched_override = resolved.matched_override().map(str::to_string);
        if let Some(renderer) = &mut self.renderer {
            renderer.upload_asset(tab_id, &loaded);
        }
        if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) {
            if let Some(anim) = &loaded.animation {
                if tab.anim_playback.clip_index >= anim.clips.len() {
                    tab.anim_playback.clip_index = 0;
                    tab.anim_playback.time = 0.0;
                }
            } else {
                tab.anim_playback = AnimationPlayback::default();
            }
            tab.asset = loaded;
            tab.preset = resolved.preset;
            tab.preset_source = resolved.source_path;
            tab.matched_override = matched_override;
            tab.preset_customized = false;
            tab.report = report;
        }
        self.apply_animation_frame(tab_id);
        self.watch_tab(tab_id);
        self.request_redraw();
    }

    fn load_path(
        &mut self,
        path: &Path,
        frame_camera: bool,
        call_preset: Option<&Path>,
        call_texture_roots: &[PathBuf],
        call_prefer_ktx2: Option<bool>,
    ) -> Result<u64, String> {
        let canonical = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let resolved = match call_preset {
            Some(preset_path) => {
                let cfg = ProjectConfig::from_file(preset_path).map_err(|err| {
                    format!("failed to load preset {}: {err}", preset_path.display())
                })?;
                cfg.resolve_for_asset(&canonical)
            }
            None => self.resolve_tab_preset(&canonical),
        };
        let mut texture_roots = resolved.resolved_texture_roots();
        for root in self
            .extra_texture_roots
            .iter()
            .chain(call_texture_roots.iter())
        {
            if !texture_roots.contains(root) {
                texture_roots.push(root.clone());
            }
        }
        let prefer_ktx2 = call_prefer_ktx2
            .unwrap_or(self.cli_prefer_ktx2 || resolved.preset.textures.prefer_ktx2);
        let load_opts =
            LoadOptions::with_texture_roots(texture_roots).with_prefer_ktx2(prefer_ktx2);
        match load_asset_with_options(path, load_opts) {
            Ok(loaded) => {
                let report = validate_asset(&loaded, &resolved.preset);
                Ok(self.apply_loaded_tab(canonical, loaded, resolved, report, frame_camera))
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

        for buf_path in &tab.asset.external_buffers {
            if !paths.contains(buf_path) {
                paths.push(buf_path.clone());
            }
        }
        // Fallback: also watch a sibling .bin with the same stem if present.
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

        if let Some(cfg) = &tab.preset_source
            && !paths.contains(cfg)
        {
            paths.push(cfg.clone());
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
        self.spawn_background_load(path, false, Some(tab_id));
    }

    fn record_recent_file(&mut self, path: &Path) {
        self.recent.record(path);
        #[cfg(target_os = "macos")]
        macos::update_recent_files_menu(self.recent.entries());
    }

    #[cfg(any(target_os = "macos", target_os = "windows"))]
    fn open_paths(&mut self, paths: &[PathBuf]) {
        for path in paths {
            if is_image_path(path) {
                let _ = self.attach_texture_to_active_tab(path, None, None);
            } else {
                self.spawn_background_load(path.clone(), true, None);
            }
        }
    }

    #[cfg(target_os = "macos")]
    fn export_active_tab(&mut self, kind: MenuExportKind, path: &Path) {
        let result: Result<(), String> = match kind {
            MenuExportKind::ScreenshotPng => self
                .capture_screenshot(
                    None,
                    None,
                    false,
                    None,
                    None,
                    None,
                    Some(path.to_path_buf()),
                )
                .map(|_| ()),
            MenuExportKind::ReportCardPng => self.export_report_card_png(path),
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
                tab.report = validate_asset(&tab.asset, &tab.preset);
                if let Some(renderer) = &mut self.renderer {
                    renderer.upload_asset(active_id, &tab.asset);
                }
                self.apply_animation_frame(active_id);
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
            if self.compare_tab_id == Some(tab_id) {
                self.compare_tab_id = self.active_tab_id.filter(|&prev| prev != tab_id);
            }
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
        let next_id = self.tabs[next_idx].id;
        let _ = self.select_tab_by_id(next_id);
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

        if self.compare_tab_id == Some(tab_id) {
            self.compare_tab_id = None;
        }
        if self.active_tab_id == Some(tab_id) {
            if self.tabs.is_empty() {
                self.active_tab_id = None;
            } else {
                let next_pos = pos.min(self.tabs.len() - 1);
                self.active_tab_id = Some(self.tabs[next_pos].id);
            }
        }
        if self.compare_tab_id == self.active_tab_id {
            self.compare_tab_id = None;
        }
        self.update_window_title();
        self.request_redraw();
        Ok(())
    }

    fn close_all_tabs(&mut self) {
        self.tabs.clear();
        self.watcher.clear_tabs();
        self.active_tab_id = None;
        self.compare_tab_id = None;
        if let Some(renderer) = &mut self.renderer {
            renderer.clear_scenes();
        }
        self.update_window_title();
        self.request_redraw();
    }

    fn revalidate_active_tab(&mut self) {
        if let Some(id) = self.active_tab_id
            && let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id)
        {
            tab.report = validate_asset(&tab.asset, &tab.preset);
        }
    }

    fn reset_active_tab_preset(&mut self) {
        let Some(id) = self.active_tab_id else {
            self.preset = ValidationPreset::default();
            return;
        };
        let Some(canonical) = self
            .tabs
            .iter()
            .find(|t| t.id == id)
            .map(|t| t.canonical_path.clone())
        else {
            return;
        };
        let resolved = self.resolve_tab_preset(&canonical);
        let matched_override = resolved.matched_override().map(str::to_string);
        if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) {
            tab.preset = resolved.preset;
            tab.preset_source = resolved.source_path;
            tab.matched_override = matched_override;
            tab.preset_customized = false;
            tab.report = validate_asset(&tab.asset, &tab.preset);
        }
        self.watch_tab(id);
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
                    "format": tex.format.label(),
                    "usages": tex.usages,
                    "is_external": tex.is_external,
                    "source_path": tex.source_path,
                })).collect::<Vec<_>>(),
                "missing_textures": a.missing_textures,
                "ambiguous_textures": a.ambiguous_textures,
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
            "compare_tab_id": self.effective_compare_tab_id(),
            "tabs": tabs_json,
            "asset": asset_json,
            "report": active.map(|t| &t.report),
            "view": {
                "render_mode": settings.render_mode.as_id(),
                "show_wireframe": settings.show_wireframe,
                "show_grid": settings.show_grid,
                "show_open_edges": settings.show_open_edges,
                "show_bounds": settings.show_bounds,
                "show_inspector": self.hud.show_inspector,
                "lighting_preset": settings.lighting_preset.as_id(),
                "background_preset": settings.background_preset.as_id(),
                "turntable": settings.turntable,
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
            "preset": self.active_preset(),
            "preset_source": active.and_then(|t| t.preset_source.as_ref()),
            "matched_override": active.and_then(|t| t.matched_override.as_deref()),
            "mcp_port": self.hud.mcp_port,
        })
    }

    fn handle_mcp_command(&mut self, cmd: McpCommand) -> Result<McpToolOutput, String> {
        match cmd {
            McpCommand::GetState => Ok(McpToolOutput::Json(self.state_json())),
            McpCommand::LoadAsset {
                path,
                frame_camera,
                preset,
                texture_roots,
                prefer_ktx2,
            } => {
                self.load_path(
                    &path,
                    frame_camera,
                    preset.as_deref(),
                    &texture_roots,
                    prefer_ktx2,
                )?;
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
                show_bounds,
                show_inspector,
                lighting_preset,
                background_preset,
                turntable,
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
                if let Some(v) = show_bounds {
                    self.active_settings_mut().show_bounds = v;
                }
                if let Some(v) = show_inspector {
                    self.hud.show_inspector = v;
                }
                if let Some(lp_str) = lighting_preset {
                    let lp = LightingPreset::from_id(&lp_str)?;
                    self.active_settings_mut().lighting_preset = lp;
                }
                if let Some(bg_str) = background_preset {
                    let bg = BackgroundPreset::from_id(&bg_str)?;
                    self.active_settings_mut().background_preset = bg;
                }
                if let Some(v) = turntable {
                    self.active_settings_mut().turntable = v;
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
                max_vertices,
                warn_vertices,
                max_materials,
                max_texture_resolution,
                require_watertight,
                max_non_manifold_edges,
                max_degenerate_triangles,
                reset_default,
            } => {
                if reset_default {
                    self.reset_active_tab_preset();
                } else {
                    let target_preset = if let Some(id) = self.active_tab_id
                        && let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id)
                    {
                        tab.preset_customized = true;
                        &mut tab.preset
                    } else {
                        &mut self.preset
                    };
                    if let Some(v) = max_triangles {
                        target_preset.geometry.max_triangles = v;
                        if target_preset.geometry.warn_triangles > v {
                            target_preset.geometry.warn_triangles = v;
                        }
                    }
                    if let Some(v) = warn_triangles {
                        target_preset.geometry.warn_triangles = v;
                    }
                    if let Some(v) = max_vertices {
                        target_preset.geometry.max_vertices = Some(v);
                        if warn_vertices.is_none()
                            && let Some(w) = target_preset.geometry.warn_vertices
                            && w > v
                        {
                            target_preset.geometry.warn_vertices = Some(v);
                        }
                    }
                    if let Some(v) = warn_vertices {
                        target_preset.geometry.warn_vertices = Some(v);
                    }
                    if let Some(v) = max_materials {
                        target_preset.materials.max_materials = v;
                    }
                    if let Some(v) = max_texture_resolution {
                        target_preset.textures.max_resolution = v;
                    }
                    if let Some(v) = require_watertight {
                        target_preset.topology.require_watertight = v;
                        target_preset.topology.open_edges_severity = None;
                    }
                    if let Some(v) = max_non_manifold_edges {
                        target_preset.topology.max_non_manifold_edges = Some(v);
                    }
                    if let Some(v) = max_degenerate_triangles {
                        target_preset.topology.max_degenerate_triangles = Some(v);
                    }
                    self.revalidate_active_tab();
                }
                self.request_redraw();
                Ok(McpToolOutput::Json(self.state_json()))
            }
            McpCommand::TakeScreenshot {
                width,
                height,
                include_hud,
                show_grid,
                show_open_edges,
                tight_frame,
                render_modes,
                camera_presets,
                save_path,
            } => {
                if !render_modes.is_empty() || !camera_presets.is_empty() {
                    self.capture_multi_view_screenshot(
                        width,
                        height,
                        show_grid,
                        show_open_edges,
                        tight_frame,
                        &render_modes,
                        &camera_presets,
                        save_path,
                    )
                } else {
                    self.capture_screenshot(
                        width,
                        height,
                        include_hud,
                        show_grid,
                        show_open_edges,
                        tight_frame,
                        save_path,
                    )
                }
            }
            McpCommand::InspectContactSheet {
                path,
                preset,
                texture_roots,
                prefer_ktx2,
                width,
                height,
                show_grid,
                show_open_edges,
                tight_frame,
                render_modes,
                camera_presets,
                save_path,
            } => {
                self.load_path(&path, true, preset.as_deref(), &texture_roots, prefer_ktx2)?;
                let effective_modes = if render_modes.is_empty() && camera_presets.is_empty() {
                    vec![
                        "pbr_lit".to_string(),
                        "normal".to_string(),
                        "roughness".to_string(),
                        "uv_checker".to_string(),
                    ]
                } else {
                    render_modes
                };
                let output = self.capture_multi_view_screenshot(
                    width,
                    height,
                    show_grid.or(Some(false)),
                    show_open_edges,
                    tight_frame.or(Some(true)),
                    &effective_modes,
                    &camera_presets,
                    save_path,
                )?;
                match output {
                    McpToolOutput::Screenshot {
                        png_bytes,
                        mut summary,
                    } => {
                        if let Some(tab) = self.active_tab() {
                            let fix_plan = build_fix_plan(&tab.asset, &tab.report, &tab.preset);
                            summary["status"] = json!(tab.report.overall);
                            summary["preset"] = json!(tab.report.preset_name);
                            summary["preset_source"] = json!(tab.preset_source);
                            summary["matched_override"] = json!(tab.matched_override);
                            summary["metrics"] = json!(tab.asset.metrics);
                            summary["report"] = json!(tab.report);
                            summary["fix_plan"] = json!(fix_plan);
                            summary["missing_textures"] = json!(tab.asset.missing_textures);
                            summary["ambiguous_textures"] = json!(tab.asset.ambiguous_textures);
                            summary["textures"] = json!(
                                tab.asset
                                    .textures
                                    .iter()
                                    .map(|tex| json!({
                                        "index": tex.index,
                                        "name": tex.name,
                                        "width": tex.width,
                                        "height": tex.height,
                                        "format": tex.format.label(),
                                        "usages": tex.usages,
                                        "is_external": tex.is_external,
                                        "source_path": tex.source_path,
                                    }))
                                    .collect::<Vec<_>>()
                            );
                        }
                        Ok(McpToolOutput::Screenshot { png_bytes, summary })
                    }
                    other => Ok(other),
                }
            }
            McpCommand::DiffAssets {
                old_path,
                new_path,
                preset,
                texture_roots,
                prefer_ktx2,
                top,
            } => {
                let explicit_cfg = match preset {
                    Some(p) => Some(
                        ProjectConfig::from_file(&p)
                            .map_err(|e| format!("failed to load preset {}: {e}", p.display()))?,
                    ),
                    None => None,
                };
                let mut roots = self.extra_texture_roots.clone();
                for r in texture_roots {
                    if !roots.contains(&r) {
                        roots.push(r);
                    }
                }
                let report = diff_paths(
                    &old_path,
                    &new_path,
                    explicit_cfg.as_ref(),
                    &roots,
                    self.cli_prefer_ktx2 || prefer_ktx2,
                    top,
                )?;
                let val = serde_json::to_value(&report)
                    .map_err(|e| format!("failed to serialize diff report: {e}"))?;
                Ok(McpToolOutput::Json(val))
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn capture_screenshot(
        &mut self,
        width: Option<u32>,
        height: Option<u32>,
        include_hud: bool,
        show_grid: Option<bool>,
        show_open_edges: Option<bool>,
        tight_frame: Option<bool>,
        save_path: Option<PathBuf>,
    ) -> Result<McpToolOutput, String> {
        let scale = self
            .window
            .as_ref()
            .map(|w| w.scale_factor() as f32)
            .unwrap_or(1.0);
        let (phys_w, phys_h) = self
            .renderer
            .as_ref()
            .map(Renderer::viewport_size)
            .unwrap_or((1280, 800));
        let default_w = ((phys_w as f32) / scale.max(1.0)).round() as u32;
        let default_h = ((phys_h as f32) / scale.max(1.0)).round() as u32;

        let req_w = width.unwrap_or(default_w.max(64));
        let req_h = height.unwrap_or(default_h.max(64));
        let out_w = req_w.clamp(64, 3840);
        let out_h = req_h.clamp(64, 2160);
        let clamped = (width.is_some() && out_w != req_w) || (height.is_some() && out_h != req_h);
        let shot_ppp = 1.0_f32;

        let active_id = self.active_tab_id;
        let compare_id = self.effective_compare_tab_id();
        let mut settings_copy = self.active_settings();
        if let Some(g) = show_grid {
            settings_copy.show_grid = g;
        }
        if let Some(oe) = show_open_edges {
            settings_copy.show_open_edges = oe;
        }
        let mut shot_viewport_rect = egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(out_w as f32 / shot_ppp, out_h as f32 / shot_ppp),
        );

        let egui_output = if include_hud {
            let mut raw_input = egui::RawInput {
                screen_rect: Some(shot_viewport_rect),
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
            let compare_tab = compare_id.and_then(|id| self.tabs.iter().find(|t| t.id == id));
            let mut anim_copy = active_tab.map(|t| t.anim_playback.clone());
            let preset_ref = active_tab.map(|t| &t.preset).unwrap_or(&self.preset);
            let preset_info = PresetSourceInfo {
                source_path: active_tab.and_then(|t| t.preset_source.as_deref()),
                matched_override: active_tab.and_then(|t| t.matched_override.as_deref()),
                customized: active_tab.is_some_and(|t| t.preset_customized),
            };

            let out = self.egui_ctx.run_ui(raw_input, |ui| {
                let acts = draw_hud(
                    ui,
                    &mut self.hud,
                    &tab_infos,
                    compare_id,
                    &mut settings_copy,
                    preset_ref,
                    preset_info,
                    active_tab.map(|t| &t.asset),
                    compare_tab.map(|t| &t.asset),
                    active_tab.map(|t| &t.report),
                    anim_copy.as_mut(),
                );
                shot_viewport_rect = acts.viewport_rect;
            });
            Some(out)
        } else {
            None
        };

        let mut camera = self.active_camera().clone();
        if tight_frame == Some(true)
            && let Some(bounds) = self.active_tab().map(|t| t.asset.metrics.bounds)
        {
            let aspect = (out_w as f32) / (out_h.max(1) as f32);
            camera.frame_bounds_tight(bounds, aspect, 0.86);
        }
        let active_name = self.active_tab().map(|t| t.asset.name.clone());

        let layout = match (active_id, compare_id) {
            (Some(lhs), Some(rhs)) => SceneLayout::Split {
                left_tab_id: lhs,
                right_tab_id: rhs,
                viewport: [
                    shot_viewport_rect.min.x * shot_ppp,
                    shot_viewport_rect.min.y * shot_ppp,
                    shot_viewport_rect.width() * shot_ppp,
                    shot_viewport_rect.height() * shot_ppp,
                ],
            },
            _ => SceneLayout::Single {
                tab_id: active_id,
                viewport: None,
            },
        };

        let Some(renderer) = self.renderer.as_mut() else {
            return Err("renderer is not initialized yet".to_string());
        };

        let egui_frame = egui_output.map(|out| (&self.egui_ctx, out, shot_ppp));
        let png_bytes =
            renderer.capture_png(layout, out_w, out_h, &camera, settings_copy, egui_frame)?;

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

        let mut summary = json!({
            "width": out_w,
            "height": out_h,
            "bytes": png_bytes.len(),
            "include_hud": include_hud,
            "show_grid": settings_copy.show_grid,
            "show_open_edges": settings_copy.show_open_edges,
            "render_mode": settings_copy.render_mode.as_id(),
            "asset": active_name,
            "active_tab_id": active_id,
            "open_tabs": self.tabs.len(),
            "saved_path": save_path,
        });
        if clamped {
            summary["clamped"] = json!(true);
            summary["requested_width"] = json!(req_w);
            summary["requested_height"] = json!(req_h);
            summary["size_note"] = json!(format!(
                "requested size {req_w}x{req_h} was clamped to {out_w}x{out_h} (allowed: 64..=3840 x 64..=2160)"
            ));
        }

        Ok(McpToolOutput::Screenshot { png_bytes, summary })
    }

    #[allow(clippy::too_many_arguments)]
    fn capture_multi_view_screenshot(
        &mut self,
        tile_width: Option<u32>,
        tile_height: Option<u32>,
        show_grid: Option<bool>,
        show_open_edges: Option<bool>,
        tight_frame: Option<bool>,
        render_mode_ids: &[String],
        camera_preset_ids: &[String],
        save_path: Option<PathBuf>,
    ) -> Result<McpToolOutput, String> {
        const MAX_TILES: usize = 16;
        const MIN_TILE: u32 = 128;
        const MAX_TILE: u32 = 1920;

        let mut base_settings = self.active_settings();
        if let Some(g) = show_grid {
            base_settings.show_grid = g;
        }
        let open_edges_allowed = self.active_tab().is_some_and(|t| {
            t.preset.topology.effective_open_edges_severity() == RuleSeverity::Off
        });
        base_settings.show_open_edges = match show_open_edges {
            Some(v) => v,
            None if open_edges_allowed => false,
            None => base_settings.show_open_edges,
        };
        let base_camera = self.active_camera().clone();
        let active_id = self.active_tab_id;
        let active_name = self.active_tab().map(|t| t.asset.name.clone());
        let active_bounds = self.active_tab().map(|t| t.asset.metrics.bounds);

        let modes: Vec<RenderMode> = if render_mode_ids.is_empty() {
            vec![base_settings.render_mode]
        } else {
            render_mode_ids
                .iter()
                .map(|id| RenderMode::from_id(id))
                .collect::<Result<Vec<_>, _>>()?
        };

        let req_tile_w = tile_width.unwrap_or(640);
        let req_tile_h = tile_height.unwrap_or(480);
        let tile_w = req_tile_w.clamp(MIN_TILE, MAX_TILE);
        let tile_h = req_tile_h.clamp(MIN_TILE, MAX_TILE);
        let clamped = (tile_width.is_some() && tile_w != req_tile_w)
            || (tile_height.is_some() && tile_h != req_tile_h);
        let tile_aspect = (tile_w as f32) / (tile_h.max(1) as f32);
        let use_tight_frame = tight_frame.unwrap_or(true);

        let cam_specs: Vec<(Option<String>, OrbitCamera)> = if camera_preset_ids.is_empty() {
            let mut cam = base_camera.clone();
            if use_tight_frame && let Some(bounds) = active_bounds {
                cam.frame_bounds_tight(bounds, tile_aspect, 0.86);
            }
            vec![(None, cam)]
        } else {
            let mut out = Vec::with_capacity(camera_preset_ids.len());
            for preset_id in camera_preset_ids {
                let mut cam = base_camera.clone();
                cam.apply_preset(preset_id)?;
                if use_tight_frame && let Some(bounds) = active_bounds {
                    cam.frame_bounds_tight(bounds, tile_aspect, 0.86);
                }
                out.push((Some(preset_id.to_ascii_lowercase()), cam));
            }
            out
        };

        let tile_count = modes.len() * cam_specs.len();
        if tile_count > MAX_TILES {
            return Err(format!(
                "contact sheet requests {tile_count} tiles ({} camera presets x {} render modes); maximum is {MAX_TILES}",
                cam_specs.len(),
                modes.len()
            ));
        }

        let (cols, rows) = if !render_mode_ids.is_empty() && !camera_preset_ids.is_empty() {
            (modes.len(), cam_specs.len())
        } else if tile_count <= 4 {
            (tile_count, 1)
        } else {
            let c = (tile_count as f32).sqrt().ceil() as usize;
            (c, tile_count.div_ceil(c))
        };

        let gap = 6u32;
        let canvas_w = (cols as u32) * tile_w + ((cols as u32) + 1) * gap;
        let canvas_h = (rows as u32) * tile_h + ((rows as u32) + 1) * gap;
        let mut canvas = vec![0u8; (canvas_w as usize) * (canvas_h as usize) * 4];
        for px in canvas.as_chunks_mut::<4>().0 {
            *px = [15, 18, 24, 255];
        }

        let shot_ppp = 1.0_f32;
        let tile_rect =
            egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(tile_w as f32, tile_h as f32));
        // Scale label font proportionally to tile size; painted directly via layer painter so it
        // renders single-line (`layout_no_wrap`) at 100% full opacity from tile 0 with zero fade-in.
        let font_size = ((tile_w.min(tile_h) as f32) * 0.048).clamp(16.0, 44.0);
        let pad_x = (font_size * 0.55).round();
        let pad_y = (font_size * 0.30).round();
        let margin = (font_size * 0.55).round();
        let corner_r = (font_size * 0.32).round().clamp(5.0, 12.0);

        let mut tile_meta = Vec::with_capacity(tile_count);
        let layout = SceneLayout::Single {
            tab_id: active_id,
            viewport: None,
        };

        let mut tile_idx = 0usize;
        for (cam_name, cam) in &cam_specs {
            for &mode in &modes {
                let label = match cam_name {
                    Some(c) if !render_mode_ids.is_empty() => {
                        format!("{} · {}", capitalize_label(c), mode.label())
                    }
                    Some(c) => capitalize_label(c),
                    None => mode.label().to_string(),
                };

                let mut raw_input = egui::RawInput {
                    screen_rect: Some(tile_rect),
                    ..Default::default()
                };
                raw_input
                    .viewports
                    .entry(egui::ViewportId::ROOT)
                    .or_default()
                    .native_pixels_per_point = Some(shot_ppp);

                let egui_out = self.egui_ctx.run_ui(raw_input, |ui| {
                    let painter = ui.ctx().layer_painter(egui::LayerId::new(
                        egui::Order::Foreground,
                        egui::Id::unique("contact_sheet_label_layer"),
                    ));
                    let text_color = egui::Color32::from_rgb(248, 250, 252);
                    let galley = ui.fonts_mut(|f| {
                        f.layout_no_wrap(
                            label.clone(),
                            egui::FontId::proportional(font_size),
                            text_color,
                        )
                    });
                    let pill_pos = egui::pos2(margin, margin);
                    let pill_size =
                        egui::vec2(galley.size().x + pad_x * 2.0, galley.size().y + pad_y * 2.0);
                    let pill_rect = egui::Rect::from_min_size(pill_pos, pill_size);
                    painter.rect(
                        pill_rect,
                        egui::CornerRadius::same(corner_r as u8),
                        egui::Color32::from_rgba_unmultiplied(10, 14, 22, 232),
                        egui::Stroke::new(
                            1.5,
                            egui::Color32::from_rgba_unmultiplied(255, 255, 255, 56),
                        ),
                        egui::StrokeKind::Inside,
                    );
                    painter.galley(
                        egui::pos2(pill_pos.x + pad_x, pill_pos.y + pad_y),
                        galley,
                        text_color,
                    );
                });

                let mut tile_settings = base_settings;
                tile_settings.render_mode = mode;

                let Some(renderer) = self.renderer.as_mut() else {
                    return Err("renderer is not initialized yet".to_string());
                };
                let (w, h, rgba) = renderer.capture_rgba(
                    layout,
                    tile_w,
                    tile_h,
                    cam,
                    tile_settings,
                    Some((&self.egui_ctx, egui_out, shot_ppp)),
                )?;

                let col = tile_idx % cols;
                let row = tile_idx / cols;
                let dst_x = gap + (col as u32) * (tile_w + gap);
                let dst_y = gap + (row as u32) * (tile_h + gap);
                let src_row_bytes = (w as usize) * 4;
                let canvas_row_bytes = (canvas_w as usize) * 4;
                for y in 0..(h as usize) {
                    let src_start = y * src_row_bytes;
                    let dst_start =
                        ((dst_y as usize) + y) * canvas_row_bytes + (dst_x as usize) * 4;
                    canvas[dst_start..dst_start + src_row_bytes]
                        .copy_from_slice(&rgba[src_start..src_start + src_row_bytes]);
                }

                tile_meta.push(json!({
                    "index": tile_idx,
                    "row": row,
                    "col": col,
                    "label": label,
                    "render_mode": mode.as_id(),
                    "camera_preset": cam_name,
                }));
                tile_idx += 1;
            }
        }

        let png_bytes = encode_rgba_png(canvas_w, canvas_h, &canvas)?;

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

        let mut summary = json!({
            "width": canvas_w,
            "height": canvas_h,
            "tile_width": tile_w,
            "tile_height": tile_h,
            "cols": cols,
            "rows": rows,
            "show_grid": base_settings.show_grid,
            "show_open_edges": base_settings.show_open_edges,
            "tight_frame": use_tight_frame,
            "tiles": tile_meta,
            "bytes": png_bytes.len(),
            "asset": active_name,
            "active_tab_id": active_id,
            "open_tabs": self.tabs.len(),
            "saved_path": save_path,
        });
        if clamped {
            summary["clamped"] = json!(true);
            summary["requested_tile_width"] = json!(req_tile_w);
            summary["requested_tile_height"] = json!(req_tile_h);
            summary["size_note"] = json!(format!(
                "requested tile size {req_tile_w}x{req_tile_h} was clamped to {tile_w}x{tile_h} (allowed: {MIN_TILE}..={MAX_TILE} x {MIN_TILE}..={MAX_TILE})"
            ));
        }

        Ok(McpToolOutput::Screenshot { png_bytes, summary })
    }

    fn export_report_card_png(&mut self, path: &Path) -> Result<(), String> {
        let Some(active_id) = self.active_tab_id else {
            return Err("No asset loaded to export report card".to_string());
        };
        let Some(tab) = self.tabs.iter().find(|t| t.id == active_id) else {
            return Err("Active tab not found".to_string());
        };

        let camera = tab.camera.clone();
        let settings = tab.settings;
        let logical_size = egui::vec2(
            CARD_WIDTH_PX as f32 / CARD_PPP,
            CARD_HEIGHT_PX as f32 / CARD_PPP,
        );
        let mut raw_input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, logical_size)),
            ..Default::default()
        };
        raw_input
            .viewports
            .entry(egui::ViewportId::ROOT)
            .or_default()
            .native_pixels_per_point = Some(CARD_PPP);

        let egui_output = self.egui_ctx.run_ui(raw_input, |ui| {
            draw_report_card_ui(ui, &tab.asset, &tab.report, settings);
        });

        let Some(renderer) = self.renderer.as_mut() else {
            return Err("renderer is not initialized yet".to_string());
        };

        let layout = SceneLayout::Single {
            tab_id: Some(active_id),
            viewport: Some(card_scene_viewport_px()),
        };
        let png_bytes = renderer.capture_png(
            layout,
            CARD_WIDTH_PX,
            CARD_HEIGHT_PX,
            &camera,
            settings,
            Some((&self.egui_ctx, egui_output, CARD_PPP)),
        )?;

        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("failed to create directory {}: {e}", parent.display()))?;
        }
        std::fs::write(path, &png_bytes)
            .map_err(|e| format!("failed to write report card {}: {e}", path.display()))?;
        Ok(())
    }

    fn apply_animation_frame(&mut self, tab_id: u64) {
        let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) else {
            return;
        };
        let Some(anim) = tab.asset.animation.as_ref() else {
            return;
        };
        anim.evaluate_pose_into(
            tab.anim_playback.clip_index,
            tab.anim_playback.time,
            &mut tab.anim_scratch,
        );
        if let Some(renderer) = self.renderer.as_mut() {
            renderer.update_animation_pose(
                tab_id,
                tab.anim_scratch.worlds(),
                tab.anim_scratch.gpu_joint_matrices(),
            );
        }
    }

    fn render_frame(&mut self) {
        let Some(window) = self.window.as_ref().cloned() else {
            return;
        };

        let now = Instant::now();
        let dt = now
            .duration_since(self.last_frame_instant)
            .as_secs_f32()
            .min(0.1);
        self.last_frame_instant = now;

        let mut keep_animating = false;

        // Smooth continuous turntable rotation (pauses while dragging mouse)
        if self.active_settings().turntable {
            let dragging = self.left_pressed || self.right_pressed || self.middle_pressed;
            if !dragging {
                self.active_camera_mut().yaw += dt * 0.55;
            }
            keep_animating = true;
        }

        // Advance active (and optional comparison) glTF animation playback with zero heap allocs
        let visible_ids = [self.active_tab_id, self.effective_compare_tab_id()];
        let mut animated_tabs_to_upload: [Option<u64>; 2] = [None; 2];
        let mut upload_count = 0usize;
        for tab in &mut self.tabs {
            if visible_ids[0] != Some(tab.id) && visible_ids[1] != Some(tab.id) {
                continue;
            }
            if let Some(anim) = &tab.asset.animation
                && let Some(clip) = anim.clips.get(tab.anim_playback.clip_index)
                && tab.anim_playback.playing
            {
                let duration = clip.duration;
                if duration > 0.0 {
                    tab.anim_playback.time += dt * tab.anim_playback.speed;
                    if tab.anim_playback.time > duration {
                        if tab.anim_playback.looping {
                            tab.anim_playback.time %= duration;
                        } else {
                            tab.anim_playback.time = duration;
                            tab.anim_playback.playing = false;
                        }
                    }
                }
                if upload_count < animated_tabs_to_upload.len() {
                    animated_tabs_to_upload[upload_count] = Some(tab.id);
                    upload_count += 1;
                }
                if tab.anim_playback.playing {
                    keep_animating = true;
                }
            }
        }
        for tid in animated_tabs_to_upload.into_iter().flatten() {
            self.apply_animation_frame(tid);
        }

        let raw_input = {
            let Some(egui_state) = self.egui_state.as_mut() else {
                return;
            };
            egui_state.take_egui_input(&window)
        };

        let active_id = self.active_tab_id;
        let compare_id = self.effective_compare_tab_id();
        let mut settings_copy = self.active_settings();
        let mut anim_pb_copy = self.active_tab().map(|t| t.anim_playback.clone());
        let mut hud_actions = None;

        let mut full_output = {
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
            let compare_tab = compare_id.and_then(|id| self.tabs.iter().find(|t| t.id == id));
            let preset_ref = active_tab.map(|t| &t.preset).unwrap_or(&self.preset);
            let preset_info = PresetSourceInfo {
                source_path: active_tab.and_then(|t| t.preset_source.as_deref()),
                matched_override: active_tab.and_then(|t| t.matched_override.as_deref()),
                customized: active_tab.is_some_and(|t| t.preset_customized),
            };

            self.egui_ctx.run_ui(raw_input, |ui| {
                hud_actions = Some(draw_hud(
                    ui,
                    &mut self.hud,
                    &tab_infos,
                    compare_id,
                    &mut settings_copy,
                    preset_ref,
                    preset_info,
                    active_tab.map(|t| &t.asset),
                    compare_tab.map(|t| &t.asset),
                    active_tab.map(|t| &t.report),
                    anim_pb_copy.as_mut(),
                ));
            })
        };

        if let Some(egui_state) = self.egui_state.as_mut() {
            let platform_output = std::mem::take(&mut full_output.platform_output);
            egui_state.handle_platform_output(&window, platform_output);
        }

        // Persist any HUD toggle updates back into the active tab
        *self.active_settings_mut() = settings_copy;
        if let (Some(pb), Some(aid)) = (anim_pb_copy, active_id)
            && let Some(tab) = self.tabs.iter_mut().find(|t| t.id == aid)
        {
            if pb.playing {
                keep_animating = true;
            }
            tab.anim_playback = pb;
        }
        if settings_copy.turntable {
            keep_animating = true;
        }

        let mut needs_extra_redraw = false;
        let mut viewport_rect = egui::Rect::NOTHING;
        if let Some(actions) = hud_actions {
            viewport_rect = actions.viewport_rect;
            if let Some(tab_id) = actions.close_tab {
                let _ = self.close_tab_by_id(tab_id);
                needs_extra_redraw = true;
            } else if let Some(tab_id) = actions.select_tab {
                let _ = self.select_tab_by_id(tab_id);
                needs_extra_redraw = true;
            }
            if let Some(cmp_choice) = actions.set_compare_tab {
                self.compare_tab_id = cmp_choice.filter(|&id| Some(id) != self.active_tab_id);
                needs_extra_redraw = true;
            }
            if actions.animation_scrubbed
                && let Some(aid) = active_id
            {
                self.apply_animation_frame(aid);
                needs_extra_redraw = true;
            }
            #[cfg(target_os = "windows")]
            if actions.open_file
                && let Some(paths) = rfd::FileDialog::new()
                    .set_title("Open 3D Asset or Texture")
                    .add_filter(
                        "3D Assets & Textures",
                        &["glb", "gltf", "png", "jpg", "jpeg", "ktx2"],
                    )
                    .pick_files()
            {
                self.open_paths(&paths);
                needs_extra_redraw = true;
            }
            if actions.export_report_card {
                #[cfg(target_os = "macos")]
                macos::show_export_report_card_dialog();
                #[cfg(target_os = "windows")]
                if let Some(tab) = self.active_tab() {
                    let stem = Path::new(&tab.asset.name)
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("asset");
                    let default_dir = tab
                        .asset
                        .path
                        .as_deref()
                        .and_then(Path::parent)
                        .unwrap_or_else(|| Path::new("."));
                    if let Some(out_path) = rfd::FileDialog::new()
                        .set_title("Export Validation Report Card")
                        .set_directory(default_dir)
                        .set_file_name(format!("{stem}_card.png"))
                        .add_filter("PNG Image", &["png"])
                        .save_file()
                        && let Err(err) = self.export_report_card_png(&out_path)
                    {
                        self.hud.last_error = Some(format!("Report card export failed: {err}"));
                    }
                }
                #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
                if let Some(tab) = self.active_tab() {
                    let stem = Path::new(&tab.asset.name)
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("asset");
                    let out_path = tab
                        .asset
                        .path
                        .as_deref()
                        .and_then(Path::parent)
                        .unwrap_or_else(|| Path::new("."))
                        .join(format!("{stem}_card.png"));
                    if let Err(err) = self.export_report_card_png(&out_path) {
                        self.hud.last_error = Some(format!("Report card export failed: {err}"));
                    }
                }
            }
            if actions.reload_active
                && let Some(path) = self.active_tab().and_then(|t| t.asset.path.clone())
            {
                self.spawn_background_load(path, false, None);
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
            if actions.reset_preset {
                self.reset_active_tab_preset();
                needs_extra_redraw = true;
            } else if let Some(new_preset) = actions.updated_preset {
                if let Some(id) = self.active_tab_id
                    && let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id)
                {
                    tab.preset = new_preset;
                    tab.preset_customized = true;
                } else {
                    self.preset = new_preset;
                }
                self.revalidate_active_tab();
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
        let current_compare_id = self.effective_compare_tab_id();
        let current_settings = self.active_settings();
        let camera_snapshot = self.active_camera().clone();
        let ppp = window.scale_factor() as f32;

        let layout = match (current_active_id, current_compare_id) {
            (Some(lhs), Some(rhs))
                if viewport_rect.width() > 20.0 && viewport_rect.height() > 20.0 =>
            {
                SceneLayout::Split {
                    left_tab_id: lhs,
                    right_tab_id: rhs,
                    viewport: [
                        viewport_rect.min.x * ppp,
                        viewport_rect.min.y * ppp,
                        viewport_rect.width() * ppp,
                        viewport_rect.height() * ppp,
                    ],
                }
            }
            _ => SceneLayout::Single {
                tab_id: current_active_id,
                viewport: None,
            },
        };

        if let Some(renderer) = self.renderer.as_mut()
            && let Err(err) = renderer.render(
                layout,
                &camera_snapshot,
                current_settings,
                &self.egui_ctx,
                full_output,
                ppp,
            )
        {
            eprintln!("render error: {err}");
        }

        if needs_extra_redraw || keep_animating || !self.pending_loads.is_empty() {
            window.request_redraw();
        }
    }
}

impl ApplicationHandler<AppEvent> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }

        #[allow(unused_mut)]
        let mut attrs = Window::default_attributes()
            .with_title("meshwatch — .glb Asset Inspector")
            .with_inner_size(LogicalSize::new(1280.0, 800.0));
        #[cfg(not(target_os = "macos"))]
        if let Some(icon) = load_embedded_window_icon() {
            attrs = attrs.with_window_icon(Some(icon));
        }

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
        if let Some(proxy) = self.event_proxy.clone() {
            macos::install_app_icon_and_menus(proxy, self.recent.entries());
        }

        #[cfg_attr(not(target_os = "macos"), allow(unused_mut))]
        let mut initial = std::mem::take(&mut self.initial_paths);
        #[cfg(target_os = "macos")]
        initial.extend(macos::take_pending_open_files());
        for path in initial {
            self.spawn_background_load(path, true, None);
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
            AppEvent::AssetLoaded(msg) => {
                self.handle_background_load_result(*msg);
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
                    self.spawn_background_load(path, false, None);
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
                    self.spawn_background_load(path, true, None);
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
                            self.spawn_background_load(path, false, None);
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
                        KeyCode::KeyU => {
                            self.active_settings_mut().render_mode = RenderMode::UvChecker
                        }
                        KeyCode::KeyW => {
                            let s = self.active_settings_mut();
                            s.show_wireframe = !s.show_wireframe;
                        }
                        KeyCode::KeyG => {
                            let s = self.active_settings_mut();
                            s.show_grid = !s.show_grid;
                        }
                        KeyCode::KeyB => {
                            let s = self.active_settings_mut();
                            s.show_bounds = !s.show_bounds;
                        }
                        KeyCode::KeyO => {
                            let s = self.active_settings_mut();
                            s.show_open_edges = !s.show_open_edges;
                        }
                        KeyCode::Space => {
                            let s = self.active_settings_mut();
                            s.turntable = !s.turntable;
                        }
                        KeyCode::KeyP => {
                            if let Some(id) = self.active_tab_id
                                && let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id)
                                && tab.asset.animation.is_some()
                            {
                                tab.anim_playback.playing = !tab.anim_playback.playing;
                            }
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
    texture_roots: Vec<PathBuf>,
    prefer_ktx2: bool,
    headless: bool,
    mcp_port: Option<u16>,
}

#[cfg(not(target_os = "macos"))]
fn load_embedded_window_icon() -> Option<winit::window::Icon> {
    let bytes: &[u8] = include_bytes!("../assets/app_icon_256.png");
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().ok()?;
    let mut buf = vec![0u8; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buf).ok()?;
    let raw = &buf[..info.buffer_size()];
    let rgba = match info.color_type {
        png::ColorType::Rgba => raw.to_vec(),
        png::ColorType::Rgb => raw
            .as_chunks::<3>()
            .0
            .iter()
            .flat_map(|&[r, g, b]| [r, g, b, 255])
            .collect(),
        _ => return None,
    };
    winit::window::Icon::from_rgba(rgba, info.width, info.height).ok()
}

fn capitalize_label(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

fn is_image_path(path: &Path) -> bool {
    path.extension()
        .and_then(|s| s.to_str())
        .is_some_and(|ext| {
            ext.eq_ignore_ascii_case("png")
                || ext.eq_ignore_ascii_case("jpg")
                || ext.eq_ignore_ascii_case("jpeg")
                || ext.eq_ignore_ascii_case("ktx2")
        })
}

enum LaunchAction {
    Run(LaunchArgs),
    Help,
    Version,
    Error(String),
}

fn print_help() {
    println!(
        "meshwatch {} — {}\n\n\
         USAGE:\n\
         \x20   meshwatch [OPTIONS] [FILES...]\n\n\
         ARGS:\n\
         \x20   [FILES...]                  One or more .glb/.gltf assets or textures to open\n\n\
         OPTIONS:\n\
         \x20   --headless                  Run windowless offscreen GPU MCP server (ideal for CI & AI agents)\n\
         \x20   --texture-root <DIR>        Extra root directory searched for external textures (repeatable)\n\
         \x20   --prefer-ktx2               Prefer sibling .ktx2 textures when glTF references .png/.jpg\n\
         \x20   --mcp-port <PORT>           Port for local Streamable HTTP MCP server (default: 7842, 0 disables)\n\
         \x20   --no-mcp                    Disable the embedded local MCP server\n\
         \x20   -h, --help                  Print help information and exit\n\
         \x20   -V, --version               Print version information and exit\n\n\
         For headless batch validation, summaries, diffs, and format conversion, use `meshwatch-cli`.",
        mw_core::about::VERSION,
        mw_core::about::DESCRIPTION
    );
}

fn parse_launch_args<I: IntoIterator<Item = String>>(iter: I) -> LaunchAction {
    let mut initial_paths = Vec::new();
    let mut texture_roots = Vec::new();
    let mut prefer_ktx2 = false;
    let mut headless = false;
    let mut mcp_port = std::env::var("MESHWATCH_MCP_PORT")
        .ok()
        .and_then(|s| s.parse::<u16>().ok())
        .or(Some(DEFAULT_MCP_PORT));

    let mut args = iter.into_iter();
    let mut positional_only = false;
    while let Some(arg) = args.next() {
        if positional_only {
            initial_paths.push(PathBuf::from(arg));
            continue;
        }
        if arg == "--" {
            positional_only = true;
        } else if arg == "-h" || arg == "--help" {
            return LaunchAction::Help;
        } else if arg == "-V" || arg == "--version" {
            return LaunchAction::Version;
        } else if arg == "--headless" {
            headless = true;
        } else if arg == "--no-mcp" {
            mcp_port = None;
        } else if arg == "--prefer-ktx2" {
            prefer_ktx2 = true;
        } else if arg == "--mcp-port" {
            match args.next().and_then(|v| v.parse::<u16>().ok()) {
                Some(p) => mcp_port = if p == 0 { None } else { Some(p) },
                None => {
                    return LaunchAction::Error(
                        "expected numeric port after --mcp-port".to_string(),
                    );
                }
            }
        } else if let Some(val) = arg.strip_prefix("--mcp-port=") {
            match val.parse::<u16>() {
                Ok(p) => mcp_port = if p == 0 { None } else { Some(p) },
                Err(_) => {
                    return LaunchAction::Error(format!("invalid port '{val}' for --mcp-port"));
                }
            }
        } else if arg == "--texture-root" {
            match args.next() {
                Some(val) => texture_roots.push(PathBuf::from(val)),
                None => {
                    return LaunchAction::Error(
                        "expected directory path after --texture-root".to_string(),
                    );
                }
            }
        } else if let Some(val) = arg.strip_prefix("--texture-root=") {
            texture_roots.push(PathBuf::from(val));
        } else if arg.starts_with("-psn_") {
            // macOS LaunchServices passes -psn_<id> when opening a .app bundle from Finder.
            continue;
        } else if arg.starts_with('-') {
            return LaunchAction::Error(format!(
                "unknown option '{arg}' (run `meshwatch --help` for usage)"
            ));
        } else {
            initial_paths.push(PathBuf::from(arg));
        }
    }

    LaunchAction::Run(LaunchArgs {
        initial_paths,
        texture_roots,
        prefer_ktx2,
        headless,
        mcp_port,
    })
}

fn run_headless(args: LaunchArgs) {
    let port = args.mcp_port.unwrap_or(DEFAULT_MCP_PORT);
    let renderer = match Renderer::new_headless() {
        Ok(r) => r,
        Err(err) => {
            eprintln!("error: failed to initialize headless GPU renderer: {err}");
            std::process::exit(1);
        }
    };
    let (tx, rx) = std::sync::mpsc::channel();
    let bound_port = match spawn_mcp_server_headless(port, tx) {
        Ok(p) => {
            eprintln!("meshwatch (headless) MCP server listening at http://127.0.0.1:{p}/mcp");
            p
        }
        Err(err) => {
            eprintln!("error: {err}");
            std::process::exit(1);
        }
    };

    let hud = HudState {
        mcp_port: Some(bound_port),
        hot_reload_enabled: false,
        ..Default::default()
    };
    let watcher = HotReloader::start(false, |_| {});
    let mut app = App {
        initial_paths: Vec::new(),
        extra_texture_roots: args.texture_roots,
        cli_prefer_ktx2: args.prefer_ktx2,
        event_proxy: None,
        window: None,
        renderer: Some(renderer),
        egui_ctx: egui::Context::default(),
        egui_state: None,
        tabs: Vec::new(),
        active_tab_id: None,
        compare_tab_id: None,
        next_tab_id: 1,
        fallback_camera: OrbitCamera::default(),
        fallback_settings: ViewSettings::default(),
        hud,
        preset: ValidationPreset::default(),
        recent: RecentFiles::load_default(),
        license: LicenseState::load_default(),
        watcher,
        next_load_id: 1,
        pending_loads: Vec::new(),
        latest_load_by_path: HashMap::new(),
        left_pressed: false,
        right_pressed: false,
        middle_pressed: false,
        modifiers: ModifiersState::empty(),
        last_cursor: None,
        last_frame_instant: Instant::now(),
    };

    for path in &args.initial_paths {
        if let Err(err) = app.load_path(path, true, None, &[], None) {
            eprintln!("warning: {err}");
        }
    }

    while let Ok(req) = rx.recv() {
        let result = app.handle_mcp_command(req.command);
        let _ = req.reply.send(result);
    }
}

fn main() {
    let args = match parse_launch_args(std::env::args().skip(1)) {
        LaunchAction::Run(a) => a,
        LaunchAction::Help => {
            print_help();
            return;
        }
        LaunchAction::Version => {
            println!("meshwatch {}", mw_core::about::VERSION);
            return;
        }
        LaunchAction::Error(msg) => {
            eprintln!("error: {msg}");
            std::process::exit(2);
        }
    };
    if args.headless {
        run_headless(args);
        return;
    }
    let event_loop = EventLoop::<AppEvent>::with_user_event()
        .build()
        .expect("failed to create event loop");

    #[cfg(target_os = "macos")]
    macos::install_finder_open_handler();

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

    let mut app = App::new(
        args.initial_paths,
        args.texture_roots,
        args.prefer_ktx2,
        active_port,
        event_loop.create_proxy(),
    );
    event_loop.run_app(&mut app).expect("event loop error");
}

#[cfg(test)]
mod launch_args_tests {
    use super::*;

    #[test]
    fn help_version_and_unknown_flags_parse_without_launching_gui() {
        assert!(matches!(
            parse_launch_args(["--help".to_string()]),
            LaunchAction::Help
        ));
        assert!(matches!(
            parse_launch_args(["-h".to_string()]),
            LaunchAction::Help
        ));
        assert!(matches!(
            parse_launch_args(["--version".to_string()]),
            LaunchAction::Version
        ));
        assert!(matches!(
            parse_launch_args(["-V".to_string()]),
            LaunchAction::Version
        ));
        assert!(matches!(
            parse_launch_args(["--bogus".to_string()]),
            LaunchAction::Error(_)
        ));
        assert!(matches!(
            parse_launch_args(["-psn_0_12345".to_string(), "model.glb".to_string()]),
            LaunchAction::Run(a) if a.initial_paths == vec![PathBuf::from("model.glb")]
        ));
    }
}
