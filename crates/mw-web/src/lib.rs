pub mod camera;
#[cfg(target_arch = "wasm32")]
mod renderer;
pub mod showcase;

#[cfg(target_arch = "wasm32")]
mod web_api {
    use crate::camera::OrbitCamera;
    use crate::renderer::{
        BackgroundPreset, LightingPreset, RenderMode, ViewSettings, WebRenderer,
    };
    use crate::showcase::load_builtin_sample;
    use mw_core::{
        AnimationScratch, LoadedAsset, ValidationPreset, ValidationReport, format_bytes,
        load_asset_from_bytes, validate_asset,
    };
    use serde_json::json;
    use wasm_bindgen::prelude::*;

    #[wasm_bindgen]
    pub struct MeshwatchWeb {
        renderer: WebRenderer,
        camera: OrbitCamera,
        settings: ViewSettings,
        preset: ValidationPreset,
        asset: Option<LoadedAsset>,
        report: Option<ValidationReport>,
        anim_clip: usize,
        anim_time: f32,
        anim_playing: bool,
        anim_scratch: AnimationScratch,
    }

    #[wasm_bindgen]
    impl MeshwatchWeb {
        /// Creates a new WebGPU (with automatic WebGL2 fallback) inspector bound to `canvas`.
        pub async fn create(
            canvas: web_sys::HtmlCanvasElement,
            width: u32,
            height: u32,
        ) -> Result<MeshwatchWeb, JsValue> {
            std::panic::set_hook(Box::new(|info| {
                web_sys::console::error_1(&JsValue::from_str(&format!("meshwatch panic: {info}")));
            }));

            let renderer = WebRenderer::new(canvas, width, height)
                .await
                .map_err(|e| JsValue::from_str(&e))?;

            let mut app = MeshwatchWeb {
                renderer,
                camera: OrbitCamera::default(),
                settings: ViewSettings::default(),
                preset: ValidationPreset::default(),
                asset: None,
                report: None,
                anim_clip: 0,
                anim_time: 0.0,
                anim_playing: true,
                anim_scratch: AnimationScratch::default(),
            };
            let _ = app.load_sample("calibrator");
            Ok(app)
        }

        pub fn backend_name(&self) -> String {
            self.renderer.backend_name().to_string()
        }

        pub fn load_sample(&mut self, id: &str) -> Result<String, JsValue> {
            let loaded = load_builtin_sample(id).map_err(|e| JsValue::from_str(&e))?;
            self.set_loaded_asset(loaded);
            Ok(self.state_json())
        }

        pub fn load_glb_bytes(&mut self, name: &str, bytes: &[u8]) -> Result<String, JsValue> {
            let loaded = load_asset_from_bytes(name, bytes)
                .map_err(|e| JsValue::from_str(&format!("Failed to load {name}: {e}")))?;
            self.set_loaded_asset(loaded);
            Ok(self.state_json())
        }

        pub fn resize(&mut self, width: u32, height: u32) {
            self.renderer.resize(width, height);
        }

        pub fn orbit(&mut self, dx: f32, dy: f32) {
            self.camera.orbit(dx, dy);
        }

        pub fn pan(&mut self, dx: f32, dy: f32, viewport_height: f32) {
            self.camera.pan(dx, dy, viewport_height);
        }

        pub fn zoom(&mut self, scroll_lines: f32) {
            self.camera.zoom(scroll_lines);
        }

        pub fn set_camera_preset(&mut self, preset: &str) -> Result<(), JsValue> {
            self.camera
                .apply_preset(preset)
                .map_err(|e| JsValue::from_str(&e))
        }

        pub fn frame_camera(&mut self) {
            if let Some(asset) = &self.asset {
                self.camera.frame_bounds(asset.metrics.bounds);
            } else {
                self.camera = OrbitCamera::default();
            }
        }

        pub fn set_render_mode(&mut self, mode: &str) -> Result<String, JsValue> {
            self.settings.render_mode =
                RenderMode::from_id(mode).map_err(|e| JsValue::from_str(&e))?;
            Ok(self.state_json())
        }

        pub fn set_lighting_preset(&mut self, preset: &str) -> Result<String, JsValue> {
            self.settings.lighting_preset =
                LightingPreset::from_id(preset).map_err(|e| JsValue::from_str(&e))?;
            Ok(self.state_json())
        }

        pub fn set_background_preset(&mut self, preset: &str) -> Result<String, JsValue> {
            self.settings.background_preset =
                BackgroundPreset::from_id(preset).map_err(|e| JsValue::from_str(&e))?;
            Ok(self.state_json())
        }

        pub fn set_overlay(&mut self, name: &str, enabled: bool) -> Result<String, JsValue> {
            match name {
                "wireframe" => self.settings.show_wireframe = enabled,
                "grid" => self.settings.show_grid = enabled,
                "open_edges" => self.settings.show_open_edges = enabled,
                "bounds" => self.settings.show_bounds = enabled,
                "turntable" => self.settings.turntable = enabled,
                other => return Err(JsValue::from_str(&format!("unknown overlay '{other}'"))),
            }
            Ok(self.state_json())
        }

        pub fn set_animation_playing(&mut self, playing: bool) {
            self.anim_playing = playing;
        }

        pub fn set_animation_clip(&mut self, clip_index: usize) {
            self.anim_clip = clip_index;
            self.anim_time = 0.0;
            self.apply_current_animation_pose();
        }

        pub fn set_animation_time(&mut self, time: f32) {
            self.anim_time = time.max(0.0);
            self.apply_current_animation_pose();
        }

        pub fn set_validation_rules(
            &mut self,
            max_triangles: u32,
            max_materials: u32,
            max_texture_res: u32,
            require_watertight: bool,
        ) -> String {
            self.preset.geometry.max_triangles = (max_triangles as usize).max(1);
            if self.preset.geometry.warn_triangles > self.preset.geometry.max_triangles {
                self.preset.geometry.warn_triangles = self.preset.geometry.max_triangles;
            }
            self.preset.materials.max_materials = (max_materials as usize).max(1);
            self.preset.textures.max_resolution = max_texture_res.max(16);
            self.preset.topology.require_watertight = require_watertight;
            self.preset.topology.open_edges_severity = None;
            if let Some(asset) = &self.asset {
                self.report = Some(validate_asset(asset, &self.preset));
            }
            self.state_json()
        }

        pub fn reset_validation_rules(&mut self) -> String {
            self.preset = ValidationPreset::default();
            if let Some(asset) = &self.asset {
                self.report = Some(validate_asset(asset, &self.preset));
            }
            self.state_json()
        }

        pub fn step_and_render(&mut self, dt_secs: f32, is_dragging: bool) -> Result<(), JsValue> {
            let dt = dt_secs.clamp(0.0, 0.1);
            if self.settings.turntable && !is_dragging {
                self.camera.yaw += dt * 0.45;
            }

            if self.anim_playing
                && let Some(asset) = &self.asset
                && let Some(anim) = &asset.animation
                && let Some(clip) = anim.clips.get(self.anim_clip)
                && clip.duration > 0.0
            {
                self.anim_time = (self.anim_time + dt) % clip.duration;
                self.renderer.update_animation_cpu(
                    asset,
                    self.anim_clip,
                    self.anim_time,
                    &mut self.anim_scratch,
                );
            }

            self.renderer
                .render(&self.camera, self.settings)
                .map_err(|e| JsValue::from_str(&e))
        }

        pub fn state_json(&self) -> String {
            let asset_val = self.asset.as_ref().map(|a| {
                let sz = a.metrics.bounds.size();
                let clips: Vec<serde_json::Value> = a
                    .animation
                    .as_ref()
                    .map(|anim| {
                        anim.clips
                            .iter()
                            .enumerate()
                            .map(|(i, c)| {
                                json!({
                                    "index": i,
                                    "name": c.name,
                                    "duration": c.duration,
                                })
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                json!({
                    "name": a.name,
                    "triangles": a.metrics.triangle_count,
                    "vertices": a.metrics.vertex_count,
                    "welded_vertices": a.metrics.topology.welded_vertex_count,
                    "primitives": a.metrics.primitive_count,
                    "materials": a.metrics.material_count,
                    "textures": a.metrics.texture_count,
                    "max_texture_width": a.metrics.max_texture_width,
                    "max_texture_height": a.metrics.max_texture_height,
                    "open_edges": a.metrics.topology.open_edge_count,
                    "non_manifold_edges": a.metrics.topology.non_manifold_edge_count,
                    "degenerate_triangles": a.metrics.topology.degenerate_triangle_count,
                    "vram_human": format_bytes(a.metrics.vram.total_vram_bytes),
                    "vram_geometry_human": format_bytes(a.metrics.vram.geometry_bytes),
                    "vram_textures_human": format_bytes(a.metrics.vram.texture_bytes),
                    "dimensions": [sz.x, sz.y, sz.z],
                    "floor_offset_y": a.metrics.pivot.floor_offset_y,
                    "texture_list": a.textures.iter().map(|t| json!({
                        "index": t.index,
                        "name": t.name,
                        "width": t.width,
                        "height": t.height,
                        "format": t.format.label(),
                        "usages": t.usages,
                    })).collect::<Vec<_>>(),
                    "animation_clips": clips,
                })
            });

            json!({
                "version": mw_core::about::VERSION,
                "backend": self.renderer.backend_name(),
                "adapter": self.renderer.adapter_name(),
                "asset": asset_val,
                "report": self.report,
                "view": {
                    "render_mode": self.settings.render_mode.as_id(),
                    "lighting_preset": self.settings.lighting_preset.as_id(),
                    "background_preset": self.settings.background_preset.as_id(),
                    "wireframe": self.settings.show_wireframe,
                    "grid": self.settings.show_grid,
                    "open_edges": self.settings.show_open_edges,
                    "bounds": self.settings.show_bounds,
                    "turntable": self.settings.turntable,
                },
                "rules": {
                    "max_triangles": self.preset.geometry.max_triangles,
                    "max_materials": self.preset.materials.max_materials,
                    "max_texture_res": self.preset.textures.max_resolution,
                    "require_watertight": self.preset.topology.require_watertight,
                },
                "animation": {
                    "clip_index": self.anim_clip,
                    "time": self.anim_time,
                    "playing": self.anim_playing,
                }
            })
            .to_string()
        }
    }

    impl MeshwatchWeb {
        fn set_loaded_asset(&mut self, loaded: LoadedAsset) {
            self.camera.frame_bounds(loaded.metrics.bounds);
            self.report = Some(validate_asset(&loaded, &self.preset));
            self.renderer.upload_asset(&loaded);
            self.anim_clip = 0;
            self.anim_time = 0.0;
            self.anim_playing = loaded.animation.is_some();
            self.asset = Some(loaded);
            self.apply_current_animation_pose();
        }

        fn apply_current_animation_pose(&mut self) {
            if let Some(asset) = &self.asset {
                self.renderer.update_animation_cpu(
                    asset,
                    self.anim_clip,
                    self.anim_time,
                    &mut self.anim_scratch,
                );
            }
        }
    }
}
