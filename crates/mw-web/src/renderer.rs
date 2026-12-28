#![cfg(target_arch = "wasm32")]

use crate::camera::OrbitCamera;
use bytemuck::{Pod, Zeroable};
use mw_core::{
    AnimationScratch, BoundingBox, FxBuildHasher, LoadedAsset, MaterialInfo, TextureData,
    TexturePixelFormat, TextureUsage, Vertex,
};
use std::collections::HashSet;
use wgpu::util::DeviceExt;

const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum RenderMode {
    PbrLit = 0,
    BaseColor = 1,
    Normal = 2,
    Metallic = 3,
    Roughness = 4,
    Emissive = 5,
    Ao = 6,
    Uvs = 7,
    Clay = 8,
    Backfaces = 9,
    UvChecker = 10,
}

impl RenderMode {
    pub fn as_id(self) -> &'static str {
        match self {
            Self::PbrLit => "pbr_lit",
            Self::BaseColor => "base_color",
            Self::Normal => "normal",
            Self::Metallic => "metallic",
            Self::Roughness => "roughness",
            Self::Emissive => "emissive",
            Self::Ao => "ao",
            Self::Uvs => "uvs",
            Self::UvChecker => "uv_checker",
            Self::Clay => "clay",
            Self::Backfaces => "backfaces",
        }
    }

    pub fn from_id(s: &str) -> Result<Self, String> {
        match s.to_ascii_lowercase().as_str() {
            "pbr_lit" | "pbr" | "lit" => Ok(Self::PbrLit),
            "base_color" | "basecolor" | "albedo" => Ok(Self::BaseColor),
            "normal" | "normals" => Ok(Self::Normal),
            "metallic" | "metal" => Ok(Self::Metallic),
            "roughness" | "rough" => Ok(Self::Roughness),
            "emissive" | "emit" => Ok(Self::Emissive),
            "ao" | "occlusion" => Ok(Self::Ao),
            "uvs" | "uv" => Ok(Self::Uvs),
            "uv_checker" | "checker" => Ok(Self::UvChecker),
            "clay" => Ok(Self::Clay),
            "backfaces" | "backface" => Ok(Self::Backfaces),
            other => Err(format!("unknown render_mode '{other}'")),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum LightingPreset {
    Studio = 0,
    Rim = 1,
    Flat = 2,
}

impl LightingPreset {
    pub fn as_id(self) -> &'static str {
        match self {
            Self::Studio => "studio",
            Self::Rim => "rim",
            Self::Flat => "flat",
        }
    }

    pub fn from_id(s: &str) -> Result<Self, String> {
        match s.to_ascii_lowercase().as_str() {
            "studio" => Ok(Self::Studio),
            "rim" => Ok(Self::Rim),
            "flat" => Ok(Self::Flat),
            other => Err(format!("unknown lighting_preset '{other}'")),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum BackgroundPreset {
    Dark = 0,
    Gray = 1,
    Light = 2,
}

impl BackgroundPreset {
    pub fn as_id(self) -> &'static str {
        match self {
            Self::Dark => "dark",
            Self::Gray => "gray",
            Self::Light => "light",
        }
    }

    pub fn from_id(s: &str) -> Result<Self, String> {
        match s.to_ascii_lowercase().as_str() {
            "dark" => Ok(Self::Dark),
            "gray" | "grey" => Ok(Self::Gray),
            "light" => Ok(Self::Light),
            other => Err(format!("unknown background_preset '{other}'")),
        }
    }

    pub fn clear_color(self, output_srgb: bool) -> wgpu::Color {
        let (r, g, b): (f64, f64, f64) = match self {
            Self::Dark => (0.055, 0.062, 0.075),
            Self::Gray => (0.165, 0.175, 0.195),
            Self::Light => (0.68, 0.70, 0.74),
        };
        if output_srgb {
            wgpu::Color { r, g, b, a: 1.0 }
        } else {
            wgpu::Color {
                r: r.powf(2.2),
                g: g.powf(2.2),
                b: b.powf(2.2),
                a: 1.0,
            }
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct ViewSettings {
    pub render_mode: RenderMode,
    pub show_wireframe: bool,
    pub show_grid: bool,
    pub show_open_edges: bool,
    pub show_bounds: bool,
    pub lighting_preset: LightingPreset,
    pub background_preset: BackgroundPreset,
    pub turntable: bool,
}

impl Default for ViewSettings {
    fn default() -> Self {
        Self {
            render_mode: RenderMode::PbrLit,
            show_wireframe: false,
            show_grid: true,
            show_open_edges: true,
            show_bounds: false,
            lighting_preset: LightingPreset::Studio,
            background_preset: BackgroundPreset::Dark,
            turntable: true,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct CameraUniform {
    view_proj: [[f32; 4]; 4],
    camera_pos: [f32; 4],
    render_mode: u32,
    lighting_preset: u32,
    output_srgb: u32,
    _pad2: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct MaterialUniform {
    base_color_factor: [f32; 4],
    emissive_factor: [f32; 4],
    metallic_factor: f32,
    roughness_factor: f32,
    has_normal_map: u32,
    _pad: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct LineUniform {
    view_proj: [[f32; 4]; 4],
    depth_bias: f32,
    output_srgb: u32,
    _pad1: u32,
    _pad2: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct LineVertex {
    position: [f32; 3],
    color: [f32; 4],
}

struct GpuMesh {
    vertex_buffer: wgpu::Buffer,
    index_buffer: wgpu::Buffer,
    index_count: u32,
    material_index: usize,
    double_sided: bool,
}

struct UploadedScene {
    meshes: Vec<GpuMesh>,
    material_bind_groups: Vec<wgpu::BindGroup>,
    wireframe_buffer: Option<(wgpu::Buffer, u32)>,
    open_edges_buffer: Option<(wgpu::Buffer, u32)>,
    non_manifold_edges_buffer: Option<(wgpu::Buffer, u32)>,
    bounds_buffer: Option<(wgpu::Buffer, u32)>,
    wireframe_edges: Vec<[u32; 2]>,
}

pub struct WebRenderer {
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    depth_view: wgpu::TextureView,
    backend_name: &'static str,
    adapter_name: String,
    supports_bc: bool,
    output_srgb: bool,

    mesh_pipeline_cull: wgpu::RenderPipeline,
    mesh_pipeline_nocull: wgpu::RenderPipeline,
    line_pipeline: wgpu::RenderPipeline,

    camera_buffer: wgpu::Buffer,
    camera_bind_group: wgpu::BindGroup,
    material_bind_group_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    fallback_white: wgpu::TextureView,
    fallback_normal: wgpu::TextureView,

    grid_uniform_buffer: wgpu::Buffer,
    grid_bind_group: wgpu::BindGroup,
    overlay_uniform_buffer: wgpu::Buffer,
    overlay_bind_group: wgpu::BindGroup,
    grid_buffer: wgpu::Buffer,
    grid_vertex_count: u32,

    scene: Option<UploadedScene>,
}

impl WebRenderer {
    /// Initializes wgpu on the given HTMLCanvasElement, preferring WebGPU and cleanly falling back to WebGL2.
    pub async fn new(
        canvas: web_sys::HtmlCanvasElement,
        width: u32,
        height: u32,
    ) -> Result<Self, String> {
        let width = width.max(1);
        let height = height.max(1);

        // Probe WebGPU adapter BEFORE calling canvas.getContext('webgpu'), so if WebGPU is
        // unavailable or blocklisted we leave the canvas untouched for WebGL2!
        let mut chosen: Option<(wgpu::Surface<'static>, wgpu::Adapter, &'static str)> = None;

        let webgpu_available = web_sys::window()
            .and_then(|w| js_sys::Reflect::get(&w.navigator(), &"gpu".into()).ok())
            .is_some_and(|v| !v.is_undefined() && !v.is_null());

        if webgpu_available {
            let gpu_instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
                backends: wgpu::Backends::BROWSER_WEBGPU,
                ..wgpu::InstanceDescriptor::new_without_display_handle()
            });
            if let Ok(probe_adapter) = gpu_instance
                .request_adapter(&wgpu::RequestAdapterOptions {
                    power_preference: wgpu::PowerPreference::HighPerformance,
                    compatible_surface: None,
                    force_fallback_adapter: false,
                    apply_limit_buckets: false,
                })
                .await
            {
                drop(probe_adapter);
                if let Ok(surface) =
                    gpu_instance.create_surface(wgpu::SurfaceTarget::Canvas(canvas.clone()))
                    && let Ok(adapter) = gpu_instance
                        .request_adapter(&wgpu::RequestAdapterOptions {
                            power_preference: wgpu::PowerPreference::HighPerformance,
                            compatible_surface: Some(&surface),
                            force_fallback_adapter: false,
                            apply_limit_buckets: false,
                        })
                        .await
                {
                    chosen = Some((surface, adapter, "WebGPU"));
                }
            }
        }

        let (surface, adapter, backend_name) = match chosen {
            Some(v) => v,
            None => {
                let gl_instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
                    backends: wgpu::Backends::GL,
                    ..wgpu::InstanceDescriptor::new_without_display_handle()
                });
                let surface = gl_instance
                    .create_surface(wgpu::SurfaceTarget::Canvas(canvas))
                    .map_err(|e| format!("failed to create WebGL2 surface: {e}"))?;
                let adapter = gl_instance
                    .request_adapter(&wgpu::RequestAdapterOptions {
                        power_preference: wgpu::PowerPreference::HighPerformance,
                        compatible_surface: Some(&surface),
                        force_fallback_adapter: false,
                        apply_limit_buckets: false,
                    })
                    .await
                    .map_err(|e| format!("no WebGPU or WebGL2 adapter available: {e}"))?;
                (surface, adapter, "WebGL2")
            }
        };

        let adapter_info = adapter.get_info();
        let adapter_name = if adapter_info.name.is_empty() {
            backend_name.to_string()
        } else {
            adapter_info.name
        };

        let supports_bc = adapter
            .features()
            .contains(wgpu::Features::TEXTURE_COMPRESSION_BC);
        let required_features = if supports_bc {
            wgpu::Features::TEXTURE_COMPRESSION_BC
        } else {
            wgpu::Features::empty()
        };

        let required_limits = if backend_name == "WebGL2" {
            wgpu::Limits::downlevel_webgl2_defaults().using_resolution(adapter.limits())
        } else {
            wgpu::Limits::default().using_resolution(adapter.limits())
        };

        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("mw-web-device"),
                required_features,
                required_limits,
                ..Default::default()
            })
            .await
            .map_err(|e| format!("failed to create {backend_name} device: {e}"))?;

        let caps = surface.get_capabilities(&adapter);
        let format = caps
            .formats
            .iter()
            .copied()
            .find(wgpu::TextureFormat::is_srgb)
            .or_else(|| caps.formats.first().copied())
            .ok_or_else(|| "surface reported no supported texture formats".to_string())?;
        let output_srgb = !format.is_srgb();

        let alpha_mode = caps
            .alpha_modes
            .first()
            .copied()
            .unwrap_or(wgpu::CompositeAlphaMode::Opaque);

        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width,
            height,
            present_mode: wgpu::PresentMode::Fifo,
            alpha_mode,
            view_formats: vec![],
            desired_maximum_frame_latency: 2,
            color_space: Default::default(),
        };
        surface.configure(&device, &config);

        let depth_view = create_depth_view(&device, width, height);

        let camera_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("camera-bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });

        let material_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("material-bgl"),
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Uniform,
                            has_dynamic_offset: false,
                            min_binding_size: None,
                        },
                        count: None,
                    },
                    texture_layout_entry(1),
                    texture_layout_entry(2),
                    texture_layout_entry(3),
                    texture_layout_entry(4),
                    texture_layout_entry(5),
                    wgpu::BindGroupLayoutEntry {
                        binding: 6,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                        count: None,
                    },
                ],
            });

        let line_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("line-bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });

        let mesh_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("pbr-web-shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shader_web.wgsl").into()),
        });
        let mesh_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("mesh-pipeline-layout"),
            bind_group_layouts: &[Some(&camera_bgl), Some(&material_bind_group_layout)],
            immediate_size: 0,
        });
        let mesh_pipeline_cull = create_mesh_pipeline(
            &device,
            &mesh_pipeline_layout,
            &mesh_shader,
            format,
            Some(wgpu::Face::Back),
        );
        let mesh_pipeline_nocull =
            create_mesh_pipeline(&device, &mesh_pipeline_layout, &mesh_shader, format, None);

        let line_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("line-web-shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("lines.wgsl").into()),
        });
        let line_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("line-pipeline-layout"),
            bind_group_layouts: &[Some(&line_bgl)],
            immediate_size: 0,
        });
        let line_pipeline =
            create_line_pipeline(&device, &line_pipeline_layout, &line_shader, format);

        let camera_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("camera-uniform"),
            contents: bytemuck::bytes_of(&CameraUniform::zeroed()),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let camera_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("camera-bg"),
            layout: &camera_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: camera_buffer.as_entire_binding(),
            }],
        });

        let grid_uniform_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("grid-uniform"),
            contents: bytemuck::bytes_of(&LineUniform::zeroed()),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let grid_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("grid-bg"),
            layout: &line_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: grid_uniform_buffer.as_entire_binding(),
            }],
        });

        let overlay_uniform_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("overlay-uniform"),
            contents: bytemuck::bytes_of(&LineUniform::zeroed()),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let overlay_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("overlay-bg"),
            layout: &line_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: overlay_uniform_buffer.as_entire_binding(),
            }],
        });

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("pbr-sampler"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            address_mode_w: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });

        let fallback_white = create_solid_texture(
            &device,
            &queue,
            "fallback-white",
            [255, 255, 255, 255],
            wgpu::TextureFormat::Rgba8Unorm,
        );
        let fallback_normal = create_solid_texture(
            &device,
            &queue,
            "fallback-normal",
            [128, 128, 255, 255],
            wgpu::TextureFormat::Rgba8Unorm,
        );

        let grid_verts = build_grid_vertices();
        let grid_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("grid-vb"),
            contents: bytemuck::cast_slice(&grid_verts),
            usage: wgpu::BufferUsages::VERTEX,
        });

        Ok(Self {
            surface,
            device,
            queue,
            config,
            depth_view,
            backend_name,
            adapter_name,
            supports_bc,
            output_srgb,
            mesh_pipeline_cull,
            mesh_pipeline_nocull,
            line_pipeline,
            camera_buffer,
            camera_bind_group,
            material_bind_group_layout,
            sampler,
            fallback_white,
            fallback_normal,
            grid_uniform_buffer,
            grid_bind_group,
            overlay_uniform_buffer,
            overlay_bind_group,
            grid_buffer,
            grid_vertex_count: grid_verts.len() as u32,
            scene: None,
        })
    }

    pub fn backend_name(&self) -> &'static str {
        self.backend_name
    }

    pub fn adapter_name(&self) -> &str {
        &self.adapter_name
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        let w = width.max(1);
        let h = height.max(1);
        if self.config.width == w && self.config.height == h {
            return;
        }
        self.config.width = w;
        self.config.height = h;
        self.surface.configure(&self.device, &self.config);
        self.depth_view = create_depth_view(&self.device, w, h);
    }

    pub fn upload_asset(&mut self, asset: &LoadedAsset) {
        // Upload each texture with the format matching its usage (no view_formats aliasing, 100% WebGL2 safe)
        let mut srgb_views: Vec<Option<wgpu::TextureView>> =
            Vec::with_capacity(asset.textures.len());
        let mut linear_views: Vec<Option<wgpu::TextureView>> =
            Vec::with_capacity(asset.textures.len());

        for tex in &asset.textures {
            let needs_srgb = tex.usages.is_empty()
                || tex
                    .usages
                    .iter()
                    .any(|u| matches!(u, TextureUsage::BaseColor | TextureUsage::Emissive));
            let needs_linear = tex.usages.iter().any(|u| {
                matches!(
                    u,
                    TextureUsage::Normal
                        | TextureUsage::MetallicRoughness
                        | TextureUsage::Occlusion
                )
            });

            let srgb = if needs_srgb {
                Some(upload_texture_single(
                    &self.device,
                    &self.queue,
                    tex,
                    true,
                    self.supports_bc,
                    &self.fallback_white,
                    &self.fallback_normal,
                ))
            } else {
                None
            };
            let linear = if needs_linear {
                Some(upload_texture_single(
                    &self.device,
                    &self.queue,
                    tex,
                    false,
                    self.supports_bc,
                    &self.fallback_white,
                    &self.fallback_normal,
                ))
            } else {
                None
            };
            srgb_views.push(srgb);
            linear_views.push(linear);
        }

        let mut material_bind_groups = Vec::new();
        if asset.materials.is_empty() {
            material_bind_groups.push(self.build_material_bind_group(
                &MaterialInfo::default(),
                &asset.textures,
                &srgb_views,
                &linear_views,
            ));
        } else {
            for mat in &asset.materials {
                material_bind_groups.push(self.build_material_bind_group(
                    mat,
                    &asset.textures,
                    &srgb_views,
                    &linear_views,
                ));
            }
        }

        let mut meshes = Vec::with_capacity(asset.primitives.len());
        let mut wire_verts = Vec::new();
        let mut wireframe_edges = Vec::new();
        let mut vertex_offset = 0u32;

        for prim in &asset.primitives {
            let vb = self
                .device
                .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("mesh-vb"),
                    contents: bytemuck::cast_slice(&prim.vertices),
                    usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                });
            let ib = self
                .device
                .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("mesh-ib"),
                    contents: bytemuck::cast_slice(&prim.indices),
                    usage: wgpu::BufferUsages::INDEX,
                });
            let mat_idx = prim
                .material_index
                .filter(|&i| i < material_bind_groups.len())
                .unwrap_or(0);
            let double_sided = asset.materials.get(mat_idx).is_some_and(|m| m.double_sided);

            meshes.push(GpuMesh {
                vertex_buffer: vb,
                index_buffer: ib,
                index_count: prim.indices.len() as u32,
                material_index: mat_idx,
                double_sided,
            });

            let mut seen = HashSet::<(u32, u32), FxBuildHasher>::default();
            let wire_col = [0.76, 0.84, 0.96, 0.40];
            for tri in prim.indices.as_chunks::<3>().0 {
                for &(a, b) in &[(tri[0], tri[1]), (tri[1], tri[2]), (tri[2], tri[0])] {
                    let key = if a < b { (a, b) } else { (b, a) };
                    if seen.insert(key)
                        && let (Some(va), Some(vb_v)) =
                            (prim.vertices.get(a as usize), prim.vertices.get(b as usize))
                    {
                        wireframe_edges.push([vertex_offset + a, vertex_offset + b]);
                        wire_verts.push(LineVertex {
                            position: va.position,
                            color: wire_col,
                        });
                        wire_verts.push(LineVertex {
                            position: vb_v.position,
                            color: wire_col,
                        });
                    }
                }
            }
            vertex_offset += prim.vertices.len() as u32;
        }

        let wireframe_buffer = if wire_verts.is_empty() {
            None
        } else {
            let buf = self
                .device
                .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("wireframe-vb"),
                    contents: bytemuck::cast_slice(&wire_verts),
                    usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                });
            Some((buf, wire_verts.len() as u32))
        };

        let open_edges_buffer = if asset.metrics.topology.open_edge_segments.is_empty() {
            None
        } else {
            let col = [1.0, 0.24, 0.28, 0.95];
            let mut verts = Vec::with_capacity(asset.metrics.topology.open_edge_segments.len() * 2);
            for &(a, b) in &asset.metrics.topology.open_edge_segments {
                verts.push(LineVertex {
                    position: a,
                    color: col,
                });
                verts.push(LineVertex {
                    position: b,
                    color: col,
                });
            }
            let buf = self
                .device
                .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("open-edges-vb"),
                    contents: bytemuck::cast_slice(&verts),
                    usage: wgpu::BufferUsages::VERTEX,
                });
            Some((buf, verts.len() as u32))
        };

        let non_manifold_edges_buffer =
            if asset.metrics.topology.non_manifold_edge_segments.is_empty() {
                None
            } else {
                let col = [1.0, 0.72, 0.14, 0.98];
                let mut verts =
                    Vec::with_capacity(asset.metrics.topology.non_manifold_edge_segments.len() * 2);
                for &(a, b) in &asset.metrics.topology.non_manifold_edge_segments {
                    verts.push(LineVertex {
                        position: a,
                        color: col,
                    });
                    verts.push(LineVertex {
                        position: b,
                        color: col,
                    });
                }
                let buf = self
                    .device
                    .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("non-manifold-vb"),
                        contents: bytemuck::cast_slice(&verts),
                        usage: wgpu::BufferUsages::VERTEX,
                    });
                Some((buf, verts.len() as u32))
            };

        let bounds_verts = build_bounds_vertices(asset.metrics.bounds);
        let bounds_buffer = if bounds_verts.is_empty() {
            None
        } else {
            let buf = self
                .device
                .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("bounds-vb"),
                    contents: bytemuck::cast_slice(&bounds_verts),
                    usage: wgpu::BufferUsages::VERTEX,
                });
            Some((buf, bounds_verts.len() as u32))
        };

        self.scene = Some(UploadedScene {
            meshes,
            material_bind_groups,
            wireframe_buffer,
            open_edges_buffer,
            non_manifold_edges_buffer,
            bounds_buffer,
            wireframe_edges,
        });
    }

    pub fn update_animation_cpu(
        &mut self,
        asset: &LoadedAsset,
        clip_index: usize,
        time: f32,
        scratch: &mut AnimationScratch,
    ) {
        let (Some(anim), Some(scene)) = (asset.animation.as_ref(), self.scene.as_mut()) else {
            return;
        };
        anim.compute_animated_vertices_into(clip_index, time, &asset.primitives, scratch);
        let mut all_positions: Vec<[f32; 3]> = Vec::new();
        for (verts, gpu_mesh) in scratch.output_vertices.iter().zip(scene.meshes.iter()) {
            self.queue
                .write_buffer(&gpu_mesh.vertex_buffer, 0, bytemuck::cast_slice(verts));
            if scene.wireframe_buffer.is_some() {
                all_positions.extend(verts.iter().map(|v| v.position));
            }
        }
        if let Some((wire_buf, _)) = &scene.wireframe_buffer
            && !all_positions.is_empty()
        {
            let wire_col = [0.76, 0.84, 0.96, 0.40];
            let mut verts = Vec::with_capacity(scene.wireframe_edges.len() * 2);
            for &[a, b] in &scene.wireframe_edges {
                if let (Some(&pa), Some(&pb)) =
                    (all_positions.get(a as usize), all_positions.get(b as usize))
                {
                    verts.push(LineVertex {
                        position: pa,
                        color: wire_col,
                    });
                    verts.push(LineVertex {
                        position: pb,
                        color: wire_col,
                    });
                }
            }
            self.queue
                .write_buffer(wire_buf, 0, bytemuck::cast_slice(&verts));
        }
    }

    fn build_material_bind_group(
        &self,
        mat: &MaterialInfo,
        textures: &[TextureData],
        srgb_views: &[Option<wgpu::TextureView>],
        linear_views: &[Option<wgpu::TextureView>],
    ) -> wgpu::BindGroup {
        let has_normal_map = match mat.normal_texture.and_then(|i| textures.get(i)) {
            Some(tex) if tex.format.is_two_channel_normal() => 2,
            Some(_) => 1,
            None => 0,
        };
        let uniform = MaterialUniform {
            base_color_factor: mat.base_color_factor,
            emissive_factor: [
                mat.emissive_factor[0],
                mat.emissive_factor[1],
                mat.emissive_factor[2],
                1.0,
            ],
            metallic_factor: mat.metallic_factor,
            roughness_factor: mat.roughness_factor,
            has_normal_map,
            _pad: 0,
        };
        let uniform_buf = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("material-uniform"),
                contents: bytemuck::bytes_of(&uniform),
                usage: wgpu::BufferUsages::UNIFORM,
            });

        let base_view = mat
            .base_color_texture
            .and_then(|i| srgb_views.get(i).and_then(Option::as_ref))
            .unwrap_or(&self.fallback_white);
        let normal_view = mat
            .normal_texture
            .and_then(|i| linear_views.get(i).and_then(Option::as_ref))
            .unwrap_or(&self.fallback_normal);
        let mr_view = mat
            .metallic_roughness_texture
            .and_then(|i| linear_views.get(i).and_then(Option::as_ref))
            .unwrap_or(&self.fallback_white);
        let ao_view = mat
            .occlusion_texture
            .or(mat.metallic_roughness_texture)
            .and_then(|i| linear_views.get(i).and_then(Option::as_ref))
            .unwrap_or(&self.fallback_white);
        let emissive_view = mat
            .emissive_texture
            .and_then(|i| srgb_views.get(i).and_then(Option::as_ref))
            .unwrap_or(&self.fallback_white);

        self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("material-bg"),
            layout: &self.material_bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(base_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(normal_view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(mr_view),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(ao_view),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::TextureView(emissive_view),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        })
    }

    pub fn render(&mut self, camera: &OrbitCamera, settings: ViewSettings) -> Result<(), String> {
        let output = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(tex)
            | wgpu::CurrentSurfaceTexture::Suboptimal(tex) => tex,
            wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => {
                return Ok(());
            }
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                self.surface.configure(&self.device, &self.config);
                return Ok(());
            }
            wgpu::CurrentSurfaceTexture::Validation => {
                return Err("wgpu surface validation error".to_string());
            }
        };

        let view = output
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());

        let aspect = (self.config.width as f32) / (self.config.height.max(1) as f32);
        let view_proj = camera.view_proj(aspect).to_cols_array_2d();
        let eye = camera.eye_position();
        let srgb_flag = u32::from(self.output_srgb);

        self.queue.write_buffer(
            &self.camera_buffer,
            0,
            bytemuck::bytes_of(&CameraUniform {
                view_proj,
                camera_pos: [eye.x, eye.y, eye.z, 1.0],
                render_mode: settings.render_mode as u32,
                lighting_preset: settings.lighting_preset as u32,
                output_srgb: srgb_flag,
                _pad2: 0,
            }),
        );
        self.queue.write_buffer(
            &self.grid_uniform_buffer,
            0,
            bytemuck::bytes_of(&LineUniform {
                view_proj,
                depth_bias: 0.0,
                output_srgb: srgb_flag,
                _pad1: 0,
                _pad2: 0,
            }),
        );
        self.queue.write_buffer(
            &self.overlay_uniform_buffer,
            0,
            bytemuck::bytes_of(&LineUniform {
                view_proj,
                depth_bias: 0.0008,
                output_srgb: srgb_flag,
                _pad1: 0,
                _pad2: 0,
            }),
        );

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("web-frame-encoder"),
            });

        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("web-scene-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(
                            settings.background_preset.clear_color(self.output_srgb),
                        ),
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });

            if settings.show_grid {
                pass.set_pipeline(&self.line_pipeline);
                pass.set_bind_group(0, &self.grid_bind_group, &[]);
                pass.set_vertex_buffer(0, self.grid_buffer.slice(..));
                pass.draw(0..self.grid_vertex_count, 0..1);
            }

            if let Some(scene) = &self.scene {
                let force_nocull = settings.render_mode == RenderMode::Backfaces;
                for mesh in &scene.meshes {
                    let pipeline = if force_nocull || mesh.double_sided {
                        &self.mesh_pipeline_nocull
                    } else {
                        &self.mesh_pipeline_cull
                    };
                    pass.set_pipeline(pipeline);
                    pass.set_bind_group(0, &self.camera_bind_group, &[]);
                    pass.set_bind_group(1, &scene.material_bind_groups[mesh.material_index], &[]);
                    pass.set_vertex_buffer(0, mesh.vertex_buffer.slice(..));
                    pass.set_index_buffer(mesh.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(0..mesh.index_count, 0, 0..1);
                }

                let mut draw_overlay = |buf: &wgpu::Buffer, count: u32| {
                    pass.set_pipeline(&self.line_pipeline);
                    pass.set_bind_group(0, &self.overlay_bind_group, &[]);
                    pass.set_vertex_buffer(0, buf.slice(..));
                    pass.draw(0..count, 0..1);
                };

                if settings.show_wireframe
                    && let Some((buf, count)) = &scene.wireframe_buffer
                {
                    draw_overlay(buf, *count);
                }
                if settings.show_bounds
                    && let Some((buf, count)) = &scene.bounds_buffer
                {
                    draw_overlay(buf, *count);
                }
                if settings.show_open_edges {
                    if let Some((buf, count)) = &scene.open_edges_buffer {
                        draw_overlay(buf, *count);
                    }
                    if let Some((buf, count)) = &scene.non_manifold_edges_buffer {
                        draw_overlay(buf, *count);
                    }
                }
            }
        }

        self.queue.submit(std::iter::once(encoder.finish()));
        self.queue.present(output);
        Ok(())
    }
}

fn texture_layout_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

fn create_depth_view(device: &wgpu::Device, width: u32, height: u32) -> wgpu::TextureView {
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("depth-texture"),
        size: wgpu::Extent3d {
            width: width.max(1),
            height: height.max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: DEPTH_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    tex.create_view(&wgpu::TextureViewDescriptor::default())
}

fn create_solid_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    label: &str,
    rgba: [u8; 4],
    format: wgpu::TextureFormat,
) -> wgpu::TextureView {
    let size = wgpu::Extent3d {
        width: 1,
        height: 1,
        depth_or_array_layers: 1,
    };
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        &rgba,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(4),
            rows_per_image: Some(1),
        },
        size,
    );
    texture.create_view(&wgpu::TextureViewDescriptor::default())
}

fn upload_texture_single(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    tex: &TextureData,
    want_srgb: bool,
    supports_bc: bool,
    fallback_white: &wgpu::TextureView,
    fallback_normal: &wgpu::TextureView,
) -> wgpu::TextureView {
    if tex.format.is_block_compressed() && !supports_bc {
        return if tex.format.is_two_channel_normal() {
            fallback_normal.clone()
        } else {
            fallback_white.clone()
        };
    }

    let format = match tex.format {
        TexturePixelFormat::Rgba8 => {
            if want_srgb {
                wgpu::TextureFormat::Rgba8UnormSrgb
            } else {
                wgpu::TextureFormat::Rgba8Unorm
            }
        }
        TexturePixelFormat::Bc1RgbaUnorm | TexturePixelFormat::Bc1RgbaUnormSrgb => {
            if want_srgb {
                wgpu::TextureFormat::Bc1RgbaUnormSrgb
            } else {
                wgpu::TextureFormat::Bc1RgbaUnorm
            }
        }
        TexturePixelFormat::Bc3RgbaUnorm | TexturePixelFormat::Bc3RgbaUnormSrgb => {
            if want_srgb {
                wgpu::TextureFormat::Bc3RgbaUnormSrgb
            } else {
                wgpu::TextureFormat::Bc3RgbaUnorm
            }
        }
        TexturePixelFormat::Bc4RUnorm => wgpu::TextureFormat::Bc4RUnorm,
        TexturePixelFormat::Bc5RgUnorm => wgpu::TextureFormat::Bc5RgUnorm,
        TexturePixelFormat::Bc7RgbaUnorm | TexturePixelFormat::Bc7RgbaUnormSrgb => {
            if want_srgb {
                wgpu::TextureFormat::Bc7RgbaUnormSrgb
            } else {
                wgpu::TextureFormat::Bc7RgbaUnorm
            }
        }
    };

    let (w, h, bpr, rows) = if tex.format.is_block_compressed() {
        let bw = tex.width.div_ceil(4).max(1);
        let bh = tex.height.div_ceil(4).max(1);
        (bw * 4, bh * 4, bw * tex.format.block_size_bytes(), bh)
    } else {
        (
            tex.width.max(1),
            tex.height.max(1),
            tex.width.max(1) * 4,
            tex.height.max(1),
        )
    };

    if tex.rgba8.len() < (bpr as usize) * (rows as usize) {
        return fallback_white.clone();
    }

    let size = wgpu::Extent3d {
        width: w,
        height: h,
        depth_or_array_layers: 1,
    };
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: tex.name.as_deref(),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        &tex.rgba8[..(bpr as usize) * (rows as usize)],
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(bpr),
            rows_per_image: Some(rows),
        },
        size,
    );
    texture.create_view(&wgpu::TextureViewDescriptor::default())
}

fn create_mesh_pipeline(
    device: &wgpu::Device,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    format: wgpu::TextureFormat,
    cull_mode: Option<wgpu::Face>,
) -> wgpu::RenderPipeline {
    let vertex_layout = wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<Vertex>() as wgpu::BufferAddress,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &[
            wgpu::VertexAttribute {
                offset: 0,
                shader_location: 0,
                format: wgpu::VertexFormat::Float32x3,
            },
            wgpu::VertexAttribute {
                offset: 12,
                shader_location: 1,
                format: wgpu::VertexFormat::Float32x3,
            },
            wgpu::VertexAttribute {
                offset: 24,
                shader_location: 2,
                format: wgpu::VertexFormat::Float32x4,
            },
            wgpu::VertexAttribute {
                offset: 40,
                shader_location: 3,
                format: wgpu::VertexFormat::Float32x2,
            },
        ],
    };

    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("web-mesh-pipeline"),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_main"),
            compilation_options: Default::default(),
            buffers: &[Some(vertex_layout)],
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some("fs_main"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: Some(wgpu::BlendState::REPLACE),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            strip_index_format: None,
            front_face: wgpu::FrontFace::Ccw,
            cull_mode,
            unclipped_depth: false,
            polygon_mode: wgpu::PolygonMode::Fill,
            conservative: false,
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: DEPTH_FORMAT,
            depth_write_enabled: Some(true),
            depth_compare: Some(wgpu::CompareFunction::Less),
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        }),
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache: None,
    })
}

fn create_line_pipeline(
    device: &wgpu::Device,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    format: wgpu::TextureFormat,
) -> wgpu::RenderPipeline {
    let vertex_layout = wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<LineVertex>() as wgpu::BufferAddress,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &[
            wgpu::VertexAttribute {
                offset: 0,
                shader_location: 0,
                format: wgpu::VertexFormat::Float32x3,
            },
            wgpu::VertexAttribute {
                offset: 12,
                shader_location: 1,
                format: wgpu::VertexFormat::Float32x4,
            },
        ],
    };

    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("web-line-pipeline"),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_main"),
            compilation_options: Default::default(),
            buffers: &[Some(vertex_layout)],
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some("fs_main"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::LineList,
            strip_index_format: None,
            front_face: wgpu::FrontFace::Ccw,
            cull_mode: None,
            unclipped_depth: false,
            polygon_mode: wgpu::PolygonMode::Fill,
            conservative: false,
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: DEPTH_FORMAT,
            depth_write_enabled: Some(false),
            depth_compare: Some(wgpu::CompareFunction::LessEqual),
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        }),
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache: None,
    })
}

fn build_bounds_vertices(bounds: BoundingBox) -> Vec<LineVertex> {
    if !bounds.is_valid() {
        return Vec::new();
    }
    let min = bounds.min;
    let max = bounds.max;
    let c = [
        [min.x, min.y, min.z],
        [max.x, min.y, min.z],
        [max.x, max.y, min.z],
        [min.x, max.y, min.z],
        [min.x, min.y, max.z],
        [max.x, min.y, max.z],
        [max.x, max.y, max.z],
        [min.x, max.y, max.z],
    ];
    let box_col = [0.28, 0.90, 0.65, 0.92];
    let edges = [
        (0, 1),
        (1, 2),
        (2, 3),
        (3, 0),
        (4, 5),
        (5, 6),
        (6, 7),
        (7, 4),
        (0, 4),
        (1, 5),
        (2, 6),
        (3, 7),
    ];

    let mut verts = Vec::with_capacity(32);
    for (a, b) in edges {
        verts.push(LineVertex {
            position: c[a],
            color: box_col,
        });
        verts.push(LineVertex {
            position: c[b],
            color: box_col,
        });
    }

    if min.y.abs() > 0.005 {
        let floor_col = [0.95, 0.72, 0.25, 0.55];
        let f = [
            [min.x, 0.003, min.z],
            [max.x, 0.003, min.z],
            [max.x, 0.003, max.z],
            [min.x, 0.003, max.z],
        ];
        for (a, b) in [(0, 1), (1, 2), (2, 3), (3, 0)] {
            verts.push(LineVertex {
                position: f[a],
                color: floor_col,
            });
            verts.push(LineVertex {
                position: f[b],
                color: floor_col,
            });
        }
    }

    verts
}

fn build_grid_vertices() -> Vec<LineVertex> {
    let mut verts = Vec::new();
    let half = 5i32;
    let minor = [0.22, 0.25, 0.30, 0.55];
    let major = [0.35, 0.39, 0.46, 0.80];

    for i in -half..=half {
        let f = i as f32;
        let col = if i == 0 { major } else { minor };
        if i != 0 {
            verts.push(LineVertex {
                position: [f, 0.0, -half as f32],
                color: col,
            });
            verts.push(LineVertex {
                position: [f, 0.0, half as f32],
                color: col,
            });
            verts.push(LineVertex {
                position: [-half as f32, 0.0, f],
                color: col,
            });
            verts.push(LineVertex {
                position: [half as f32, 0.0, f],
                color: col,
            });
        }
    }

    verts.push(LineVertex {
        position: [-half as f32, 0.0, 0.0],
        color: major,
    });
    verts.push(LineVertex {
        position: [0.0, 0.0, 0.0],
        color: major,
    });
    verts.push(LineVertex {
        position: [0.0, 0.0, -half as f32],
        color: major,
    });
    verts.push(LineVertex {
        position: [0.0, 0.0, 0.0],
        color: major,
    });

    // +X (red)
    let x_col = [0.92, 0.28, 0.28, 1.0];
    verts.push(LineVertex {
        position: [0.0, 0.002, 0.0],
        color: x_col,
    });
    verts.push(LineVertex {
        position: [2.0, 0.002, 0.0],
        color: x_col,
    });

    // +Y (green)
    let y_col = [0.28, 0.88, 0.38, 1.0];
    verts.push(LineVertex {
        position: [0.0, 0.0, 0.0],
        color: y_col,
    });
    verts.push(LineVertex {
        position: [0.0, 1.5, 0.0],
        color: y_col,
    });

    // +Z (blue, front arrow)
    let z_col = [0.28, 0.62, 1.0, 1.0];
    verts.push(LineVertex {
        position: [0.0, 0.002, 0.0],
        color: z_col,
    });
    verts.push(LineVertex {
        position: [0.0, 0.002, 2.0],
        color: z_col,
    });
    verts.push(LineVertex {
        position: [0.0, 0.002, 2.0],
        color: z_col,
    });
    verts.push(LineVertex {
        position: [-0.14, 0.002, 1.78],
        color: z_col,
    });
    verts.push(LineVertex {
        position: [0.0, 0.002, 2.0],
        color: z_col,
    });
    verts.push(LineVertex {
        position: [0.14, 0.002, 1.78],
        color: z_col,
    });

    verts
}
