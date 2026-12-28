use crate::camera::OrbitCamera;
use bytemuck::{Pod, Zeroable};
use egui_wgpu::ScreenDescriptor;
use mw_core::{
    AnimationScratch, BoundingBox, FxBuildHasher, LoadedAsset, MaterialInfo, TextureData,
    TexturePixelFormat, Vertex,
};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use wgpu::util::DeviceExt;
use winit::window::Window;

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
    pub const PRIMARY: [Self; 5] = [
        Self::PbrLit,
        Self::BaseColor,
        Self::Normal,
        Self::Metallic,
        Self::Roughness,
    ];

    pub const DIAGNOSTIC: [Self; 6] = [
        Self::Emissive,
        Self::Ao,
        Self::Uvs,
        Self::UvChecker,
        Self::Clay,
        Self::Backfaces,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::PbrLit => "PBR Lit",
            Self::BaseColor => "Base Color",
            Self::Normal => "Normal",
            Self::Metallic => "Metallic",
            Self::Roughness => "Roughness",
            Self::Emissive => "Emissive",
            Self::Ao => "AO",
            Self::Uvs => "UVs",
            Self::UvChecker => "UV Checker",
            Self::Clay => "Clay",
            Self::Backfaces => "Backfaces",
        }
    }

    pub fn shortcut_label(self) -> &'static str {
        match self {
            Self::PbrLit => "1",
            Self::BaseColor => "2",
            Self::Normal => "3",
            Self::Metallic => "4",
            Self::Roughness => "5",
            Self::Emissive => "6",
            Self::Ao => "7",
            Self::Uvs => "8",
            Self::Clay => "9",
            Self::Backfaces => "0",
            Self::UvChecker => "U",
        }
    }

    pub fn is_diagnostic(self) -> bool {
        Self::DIAGNOSTIC.contains(&self)
    }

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
            "ao" | "occlusion" | "ambient_occlusion" => Ok(Self::Ao),
            "uvs" | "uv" => Ok(Self::Uvs),
            "uv_checker" | "uvchecker" | "checker" | "texel_density" => Ok(Self::UvChecker),
            "clay" | "matcap" => Ok(Self::Clay),
            "backfaces" | "backface" | "winding" => Ok(Self::Backfaces),
            other => Err(format!(
                "unknown render_mode '{other}' (expected: pbr_lit, base_color, normal, metallic, roughness, emissive, ao, uvs, uv_checker, clay, backfaces)"
            )),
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
    pub const ALL: [Self; 3] = [Self::Studio, Self::Rim, Self::Flat];

    pub fn label(self) -> &'static str {
        match self {
            Self::Studio => "Studio",
            Self::Rim => "Rim",
            Self::Flat => "Flat",
        }
    }

    pub fn as_id(self) -> &'static str {
        match self {
            Self::Studio => "studio",
            Self::Rim => "rim",
            Self::Flat => "flat",
        }
    }

    pub fn from_id(s: &str) -> Result<Self, String> {
        match s.to_ascii_lowercase().as_str() {
            "studio" | "default" => Ok(Self::Studio),
            "rim" | "dramatic" => Ok(Self::Rim),
            "flat" | "dome" | "even" => Ok(Self::Flat),
            other => Err(format!(
                "unknown lighting_preset '{other}' (expected: studio, rim, flat)"
            )),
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
    pub const ALL: [Self; 3] = [Self::Dark, Self::Gray, Self::Light];

    pub fn label(self) -> &'static str {
        match self {
            Self::Dark => "Dark",
            Self::Gray => "Gray",
            Self::Light => "Light",
        }
    }

    pub fn as_id(self) -> &'static str {
        match self {
            Self::Dark => "dark",
            Self::Gray => "gray",
            Self::Light => "light",
        }
    }

    pub fn from_id(s: &str) -> Result<Self, String> {
        match s.to_ascii_lowercase().as_str() {
            "dark" | "default" => Ok(Self::Dark),
            "gray" | "grey" | "neutral" => Ok(Self::Gray),
            "light" | "bright" | "white" => Ok(Self::Light),
            other => Err(format!(
                "unknown background_preset '{other}' (expected: dark, gray, light)"
            )),
        }
    }

    pub fn clear_color(self) -> wgpu::Color {
        match self {
            Self::Dark => wgpu::Color {
                r: 0.055,
                g: 0.062,
                b: 0.075,
                a: 1.0,
            },
            Self::Gray => wgpu::Color {
                r: 0.165,
                g: 0.175,
                b: 0.195,
                a: 1.0,
            },
            Self::Light => wgpu::Color {
                r: 0.68,
                g: 0.70,
                b: 0.74,
                a: 1.0,
            },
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
            turntable: false,
        }
    }
}

/// Describes single-viewport or synced side-by-side split rendering in physical pixels.
#[derive(Debug, Clone, Copy)]
pub enum SceneLayout {
    Single {
        tab_id: Option<u64>,
        viewport: Option<[f32; 4]>,
    },
    Split {
        left_tab_id: u64,
        right_tab_id: u64,
        viewport: [f32; 4],
    },
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct LineVertex {
    position: [f32; 3],
    color: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct CameraUniform {
    view_proj: [[f32; 4]; 4],
    camera_pos: [f32; 4],
    render_mode: u32,
    lighting_preset: u32,
    _pad: [u32; 2],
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
    _pad: [f32; 3],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct SkinUniform {
    node_matrix: [[f32; 4]; 4],
    mode: u32,
    joint_offset: u32,
    joint_count: u32,
    _pad: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct GpuSkinWeight {
    joints: [u32; 4],
    weights: [f32; 4],
}

struct GpuPrimitiveSkin {
    bind_group: wgpu::BindGroup,
    uniform_buffer: wgpu::Buffer,
    node_index: usize,
    mode: u32,
    joint_offset: u32,
    joint_count: u32,
}

struct GpuPrimitive {
    vertex_buffer: wgpu::Buffer,
    index_buffer: wgpu::Buffer,
    index_count: u32,
    material_slot: usize,
    double_sided: bool,
    skin: Option<GpuPrimitiveSkin>,
}

struct GpuScene {
    primitives: Vec<GpuPrimitive>,
    material_bind_groups: Vec<wgpu::BindGroup>,
    joint_matrices_buffer: Option<(wgpu::Buffer, usize)>,
    wireframe_buffer: Option<(wgpu::Buffer, u32)>,
    open_edges_buffer: Option<(wgpu::Buffer, u32)>,
    non_manifold_edges_buffer: Option<(wgpu::Buffer, u32)>,
    bounds_buffer: Option<(wgpu::Buffer, u32)>,
}

pub struct Renderer {
    surface: Option<wgpu::Surface<'static>>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    depth_view: wgpu::TextureView,

    camera_buffer: wgpu::Buffer,
    camera_bind_group: wgpu::BindGroup,

    grid_uniform_buffer: wgpu::Buffer,
    grid_bind_group: wgpu::BindGroup,
    overlay_uniform_buffer: wgpu::Buffer,
    overlay_bind_group: wgpu::BindGroup,

    material_bind_group_layout: wgpu::BindGroupLayout,
    skin_bind_group_layout: wgpu::BindGroupLayout,
    dummy_joint_buffer: wgpu::Buffer,
    dummy_skin_weights_buffer: wgpu::Buffer,
    static_skin_bind_group: wgpu::BindGroup,
    sampler: wgpu::Sampler,
    fallback_white: wgpu::TextureView,
    fallback_normal: wgpu::TextureView,
    supports_bc_textures: bool,

    mesh_pipeline_culled: wgpu::RenderPipeline,
    mesh_pipeline_double_sided: wgpu::RenderPipeline,
    line_pipeline: wgpu::RenderPipeline,

    grid_buffer: wgpu::Buffer,
    grid_vertex_count: u32,

    scenes: HashMap<u64, GpuScene>,
    egui_renderer: egui_wgpu::Renderer,
}

impl Renderer {
    fn request_adapter_with_fallback(
        instance: &wgpu::Instance,
        compatible_surface: Option<&wgpu::Surface<'_>>,
    ) -> Result<wgpu::Adapter, String> {
        if let Ok(adapter) =
            pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                compatible_surface,
                force_fallback_adapter: false,
                apply_limit_buckets: false,
            }))
        {
            return Ok(adapter);
        }
        // Fall back to a software adapter (e.g. Microsoft WARP DX12 on Windows VMs / CI runners).
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::LowPower,
            compatible_surface,
            force_fallback_adapter: true,
            apply_limit_buckets: false,
        }))
        .map_err(|e| format!("failed to acquire GPU adapter (including software fallback): {e}"))
    }

    pub fn new(window: Arc<Window>) -> Result<Self, String> {
        let size = window.inner_size();
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let surface = instance
            .create_surface(window)
            .map_err(|e| format!("failed to create wgpu surface: {e}"))?;

        let adapter = Self::request_adapter_with_fallback(&instance, Some(&surface))?;

        let caps = surface.get_capabilities(&adapter);
        let format = caps
            .formats
            .iter()
            .copied()
            .find(|f| f.is_srgb())
            .unwrap_or(caps.formats[0]);

        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width: size.width.max(1),
            height: size.height.max(1),
            present_mode: wgpu::PresentMode::AutoVsync,
            alpha_mode: caps.alpha_modes[0],
            view_formats: vec![],
            desired_maximum_frame_latency: 2,
            color_space: Default::default(),
        };
        Self::from_adapter(Some(surface), adapter, config)
    }

    /// Creates a windowless offscreen GPU renderer for `--headless` MCP & batch contact sheets.
    pub fn new_headless() -> Result<Self, String> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter = Self::request_adapter_with_fallback(&instance, None)?;

        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            width: 1280,
            height: 800,
            present_mode: wgpu::PresentMode::Fifo,
            alpha_mode: wgpu::CompositeAlphaMode::Opaque,
            view_formats: vec![],
            desired_maximum_frame_latency: 2,
            color_space: Default::default(),
        };
        Self::from_adapter(None, adapter, config)
    }

    fn from_adapter(
        surface: Option<wgpu::Surface<'static>>,
        adapter: wgpu::Adapter,
        config: wgpu::SurfaceConfiguration,
    ) -> Result<Self, String> {
        let supports_bc_textures = adapter
            .features()
            .contains(wgpu::Features::TEXTURE_COMPRESSION_BC);
        let required_features = if supports_bc_textures {
            wgpu::Features::TEXTURE_COMPRESSION_BC
        } else {
            wgpu::Features::empty()
        };
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("meshwatch-device"),
            required_features,
            ..Default::default()
        }))
        .map_err(|e| format!("failed to create GPU device: {e}"))?;

        if let Some(surface) = &surface {
            surface.configure(&device, &config);
        }

        let depth_view = create_depth_view(&device, config.width, config.height);

        let camera_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("camera-uniform"),
            contents: bytemuck::bytes_of(&CameraUniform {
                view_proj: glam::Mat4::IDENTITY.to_cols_array_2d(),
                camera_pos: [0.0, 1.0, 3.0, 1.0],
                render_mode: 0,
                lighting_preset: 0,
                _pad: [0; 2],
            }),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });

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

        let camera_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("camera-bg"),
            layout: &camera_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: camera_buffer.as_entire_binding(),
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
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });

        let grid_uniform_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("grid-uniform"),
            contents: bytemuck::bytes_of(&LineUniform {
                view_proj: glam::Mat4::IDENTITY.to_cols_array_2d(),
                depth_bias: 0.0,
                _pad: [0.0; 3],
            }),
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
            contents: bytemuck::bytes_of(&LineUniform {
                view_proj: glam::Mat4::IDENTITY.to_cols_array_2d(),
                depth_bias: 0.0008,
                _pad: [0.0; 3],
            }),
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
            wgpu::TextureFormat::Rgba8UnormSrgb,
        );
        let fallback_normal = create_solid_texture(
            &device,
            &queue,
            "fallback-normal",
            [128, 128, 255, 255],
            wgpu::TextureFormat::Rgba8Unorm,
        );

        let skin_bind_group_layout = create_skin_bind_group_layout(&device);
        let identity_mat = glam::Mat4::IDENTITY.to_cols_array_2d();
        let dummy_joint_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("dummy-joint-matrices"),
            contents: bytemuck::bytes_of(&identity_mat),
            usage: wgpu::BufferUsages::STORAGE,
        });
        let dummy_skin_weights_buffer =
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("dummy-skin-weights"),
                contents: bytemuck::bytes_of(&GpuSkinWeight {
                    joints: [0; 4],
                    weights: [0.0; 4],
                }),
                usage: wgpu::BufferUsages::STORAGE,
            });
        let static_skin_uniform = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("static-skin-uniform"),
            contents: bytemuck::bytes_of(&SkinUniform {
                node_matrix: identity_mat,
                mode: 0,
                joint_offset: 0,
                joint_count: 0,
                _pad: 0,
            }),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let static_skin_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("static-skin-bg"),
            layout: &skin_bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: static_skin_uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: dummy_joint_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: dummy_skin_weights_buffer.as_entire_binding(),
                },
            ],
        });

        let pbr_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("pbr-shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shader.wgsl").into()),
        });
        let mesh_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("mesh-pipeline-layout"),
            bind_group_layouts: &[
                Some(&camera_bgl),
                Some(&material_bind_group_layout),
                Some(&skin_bind_group_layout),
            ],
            immediate_size: 0,
        });

        let mesh_pipeline_culled = create_mesh_pipeline(
            &device,
            &mesh_pipeline_layout,
            &pbr_shader,
            config.format,
            Some(wgpu::Face::Back),
        );
        let mesh_pipeline_double_sided = create_mesh_pipeline(
            &device,
            &mesh_pipeline_layout,
            &pbr_shader,
            config.format,
            None,
        );

        let line_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("line-shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("lines.wgsl").into()),
        });
        let line_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("line-pipeline-layout"),
            bind_group_layouts: &[Some(&line_bgl)],
            immediate_size: 0,
        });
        let line_pipeline =
            create_line_pipeline(&device, &line_pipeline_layout, &line_shader, config.format);

        let grid_verts = build_grid_vertices();
        let grid_vertex_count = grid_verts.len() as u32;
        let grid_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("grid-vb"),
            contents: bytemuck::cast_slice(&grid_verts),
            usage: wgpu::BufferUsages::VERTEX,
        });

        let egui_renderer = egui_wgpu::Renderer::new(
            &device,
            config.format,
            egui_wgpu::RendererOptions {
                depth_stencil_format: None,
                msaa_samples: 1,
                dithering: true,
                predictable_texture_filtering: false,
            },
        );

        Ok(Self {
            surface,
            device,
            queue,
            config,
            depth_view,
            camera_buffer,
            camera_bind_group,
            grid_uniform_buffer,
            grid_bind_group,
            overlay_uniform_buffer,
            overlay_bind_group,
            material_bind_group_layout,
            skin_bind_group_layout,
            dummy_joint_buffer,
            dummy_skin_weights_buffer,
            static_skin_bind_group,
            sampler,
            fallback_white,
            fallback_normal,
            supports_bc_textures,
            mesh_pipeline_culled,
            mesh_pipeline_double_sided,
            line_pipeline,
            grid_buffer,
            grid_vertex_count,
            scenes: HashMap::new(),
            egui_renderer,
        })
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        if width == 0 || height == 0 {
            return;
        }
        self.config.width = width;
        self.config.height = height;
        if let Some(surface) = &self.surface {
            surface.configure(&self.device, &self.config);
        }
        self.depth_view = create_depth_view(&self.device, width, height);
    }

    pub fn viewport_size(&self) -> (u32, u32) {
        (self.config.width, self.config.height)
    }

    /// Uploads a loaded asset's geometry, materials, textures, wireframe, and open edges for a tab.
    ///
    /// Each texture is uploaded **once** with `Rgba8UnormSrgb` in `view_formats` so both linear
    /// and sRGB views alias the exact same GPU memory (halving VRAM and upload bandwidth).
    pub fn upload_asset(&mut self, tab_id: u64, asset: &LoadedAsset) {
        let mut srgb_views: Vec<wgpu::TextureView> = Vec::with_capacity(asset.textures.len());
        let mut linear_views: Vec<wgpu::TextureView> = Vec::with_capacity(asset.textures.len());
        for t in &asset.textures {
            let (linear, srgb) = upload_texture_shared_views(
                &self.device,
                &self.queue,
                t,
                self.supports_bc_textures,
                &self.fallback_white,
                &self.fallback_normal,
            );
            linear_views.push(linear);
            srgb_views.push(srgb);
        }

        let mut material_bind_groups = Vec::with_capacity(asset.materials.len() + 1);
        for mat in &asset.materials {
            material_bind_groups.push(self.create_material_bg(
                mat,
                &asset.textures,
                &srgb_views,
                &linear_views,
            ));
        }
        let default_slot = material_bind_groups.len();
        material_bind_groups.push(self.create_material_bg(
            &MaterialInfo::default(),
            &asset.textures,
            &srgb_views,
            &linear_views,
        ));

        let total_tris: usize = asset.primitives.iter().map(|p| p.indices.len() / 3).sum();
        let max_prim_tris: usize = asset
            .primitives
            .iter()
            .map(|p| p.indices.len() / 3)
            .max()
            .unwrap_or(0);

        // For animated assets, pre-evaluate t=0 pose and allocate one shared GPU joint palette buffer.
        let mut init_pose = AnimationScratch::default();
        let joint_matrices_buffer = asset.animation.as_ref().and_then(|anim| {
            anim.evaluate_pose_into(0, 0.0, &mut init_pose);
            let total_joints = anim.total_skin_joints();
            if total_joints == 0 {
                return None;
            }
            let init_mats = init_pose.gpu_joint_matrices();
            let buf = self
                .device
                .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("skin-joint-matrices"),
                    contents: bytemuck::cast_slice(init_mats),
                    usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                });
            Some((buf, init_mats.len()))
        });

        let mut primitives = Vec::with_capacity(asset.primitives.len());
        let mut wire_verts = Vec::with_capacity(total_tris.saturating_mul(3));
        let mut seen_edges: HashSet<u64, FxBuildHasher> = HashSet::with_capacity_and_hasher(
            max_prim_tris.saturating_mul(3) / 2 + 16,
            FxBuildHasher::default(),
        );
        let wire_color = [0.22, 0.85, 0.96, 0.72];

        for (prim_idx, prim) in asset.primitives.iter().enumerate() {
            let binding = asset
                .animation
                .as_ref()
                .and_then(|anim| anim.bindings.get(prim_idx))
                .and_then(Option::as_ref);

            // Animated primitives upload bind/local-pose vertices once and deform on the GPU.
            let gpu_verts: &[Vertex] = match binding {
                Some(b) => &b.local_vertices,
                None => &prim.vertices,
            };

            // `mw_core::Vertex` is `#[repr(C)]` + `Pod` — zero-copy GPU upload directly.
            let vertex_buffer = self
                .device
                .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("mesh-vb"),
                    contents: bytemuck::cast_slice(gpu_verts),
                    usage: wgpu::BufferUsages::VERTEX,
                });
            let index_buffer = self
                .device
                .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("mesh-ib"),
                    contents: bytemuck::cast_slice(&prim.indices),
                    usage: wgpu::BufferUsages::INDEX,
                });

            let skin = if let (Some(anim), Some(b)) = (asset.animation.as_ref(), binding) {
                let node_matrix = init_pose
                    .worlds()
                    .get(b.node_index)
                    .copied()
                    .unwrap_or(glam::Mat4::IDENTITY)
                    .to_cols_array_2d();

                let skinned = b.skin_index.and_then(|s_idx| {
                    let skin_data = anim.skins.get(s_idx)?;
                    if skin_data.joints.is_empty()
                        || b.joints.len() != b.local_vertices.len()
                        || b.weights.len() != b.local_vertices.len()
                    {
                        return None;
                    }
                    Some((anim.skin_joint_offset(s_idx), skin_data.joints.len() as u32))
                });

                let (mode, joint_offset, joint_count, weights_buf) =
                    if let Some((offset, count)) = skinned {
                        let gpu_weights: Vec<GpuSkinWeight> = b
                            .joints
                            .iter()
                            .zip(b.weights.iter())
                            .map(|(&j, &w)| GpuSkinWeight {
                                joints: [j[0] as u32, j[1] as u32, j[2] as u32, j[3] as u32],
                                weights: w,
                            })
                            .collect();
                        let buf =
                            self.device
                                .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                                    label: Some("skin-weights"),
                                    contents: bytemuck::cast_slice(&gpu_weights),
                                    usage: wgpu::BufferUsages::STORAGE,
                                });
                        (2u32, offset, count, Some(buf))
                    } else {
                        (1u32, 0u32, 0u32, None)
                    };

                let uniform_buffer =
                    self.device
                        .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                            label: Some("skin-uniform"),
                            contents: bytemuck::bytes_of(&SkinUniform {
                                node_matrix,
                                mode,
                                joint_offset,
                                joint_count,
                                _pad: 0,
                            }),
                            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                        });

                let joint_res = joint_matrices_buffer
                    .as_ref()
                    .map(|(buf, _)| buf.as_entire_binding())
                    .unwrap_or_else(|| self.dummy_joint_buffer.as_entire_binding());
                let weights_res = weights_buf
                    .as_ref()
                    .map(|buf| buf.as_entire_binding())
                    .unwrap_or_else(|| self.dummy_skin_weights_buffer.as_entire_binding());

                let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("skin-bg"),
                    layout: &self.skin_bind_group_layout,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: uniform_buffer.as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: joint_res,
                        },
                        wgpu::BindGroupEntry {
                            binding: 2,
                            resource: weights_res,
                        },
                    ],
                });

                Some(GpuPrimitiveSkin {
                    bind_group,
                    uniform_buffer,
                    node_index: b.node_index,
                    mode,
                    joint_offset,
                    joint_count,
                })
            } else {
                None
            };

            let material_slot = prim.material_index.unwrap_or(default_slot);
            let double_sided = prim
                .material_index
                .and_then(|idx| asset.materials.get(idx))
                .map(|m| m.double_sided)
                .unwrap_or(false);

            primitives.push(GpuPrimitive {
                vertex_buffer,
                index_buffer,
                index_count: prim.indices.len() as u32,
                material_slot,
                double_sided,
                skin,
            });

            // Deduplicate triangle wireframe edges with packed u64 keys + FxHash
            seen_edges.clear();
            for tri in prim.indices.as_chunks::<3>().0 {
                for (a, b) in [(tri[0], tri[1]), (tri[1], tri[2]), (tri[2], tri[0])] {
                    let (lo, hi) = if a < b { (a, b) } else { (b, a) };
                    let key = ((lo as u64) << 32) | (hi as u64);
                    if seen_edges.insert(key)
                        && let (Some(va), Some(vb)) =
                            (prim.vertices.get(a as usize), prim.vertices.get(b as usize))
                    {
                        wire_verts.push(LineVertex {
                            position: va.position,
                            color: wire_color,
                        });
                        wire_verts.push(LineVertex {
                            position: vb.position,
                            color: wire_color,
                        });
                    }
                }
            }
        }

        let wireframe_buffer = if wire_verts.is_empty() {
            None
        } else {
            let buf = self
                .device
                .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("wireframe-vb"),
                    contents: bytemuck::cast_slice(&wire_verts),
                    usage: wgpu::BufferUsages::VERTEX,
                });
            Some((buf, wire_verts.len() as u32))
        };

        let open_edge_verts: Vec<LineVertex> = asset
            .metrics
            .topology
            .open_edge_segments
            .iter()
            .flat_map(|&(a, b)| {
                let col = [1.0, 0.24, 0.14, 1.0];
                [
                    LineVertex {
                        position: a,
                        color: col,
                    },
                    LineVertex {
                        position: b,
                        color: col,
                    },
                ]
            })
            .collect();

        let open_edges_buffer = if open_edge_verts.is_empty() {
            None
        } else {
            let buf = self
                .device
                .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("open-edges-vb"),
                    contents: bytemuck::cast_slice(&open_edge_verts),
                    usage: wgpu::BufferUsages::VERTEX,
                });
            Some((buf, open_edge_verts.len() as u32))
        };

        let non_manifold_verts: Vec<LineVertex> = asset
            .metrics
            .topology
            .non_manifold_edge_segments
            .iter()
            .flat_map(|&(a, b)| {
                let col = [1.0, 0.78, 0.12, 1.0];
                [
                    LineVertex {
                        position: a,
                        color: col,
                    },
                    LineVertex {
                        position: b,
                        color: col,
                    },
                ]
            })
            .collect();

        let non_manifold_edges_buffer = if non_manifold_verts.is_empty() {
            None
        } else {
            let buf = self
                .device
                .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("non-manifold-edges-vb"),
                    contents: bytemuck::cast_slice(&non_manifold_verts),
                    usage: wgpu::BufferUsages::VERTEX,
                });
            Some((buf, non_manifold_verts.len() as u32))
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

        self.scenes.insert(
            tab_id,
            GpuScene {
                primitives,
                material_bind_groups,
                joint_matrices_buffer,
                wireframe_buffer,
                open_edges_buffer,
                non_manifold_edges_buffer,
                bounds_buffer,
            },
        );
    }

    /// Uploads only the evaluated skeleton joint palette and per-primitive node matrices (~1-2 KB)
    /// for GPU vertex skinning, eliminating per-frame CPU vertex deformation and VB streaming.
    pub fn update_animation_pose(
        &mut self,
        tab_id: u64,
        worlds: &[glam::Mat4],
        joint_matrices: &[[[f32; 4]; 4]],
    ) {
        let Some(scene) = self.scenes.get(&tab_id) else {
            return;
        };
        if let Some((buf, cap)) = &scene.joint_matrices_buffer {
            let count = joint_matrices.len().min(*cap);
            if count > 0 {
                self.queue
                    .write_buffer(buf, 0, bytemuck::cast_slice(&joint_matrices[..count]));
            }
        }
        for prim in &scene.primitives {
            let Some(skin) = &prim.skin else {
                continue;
            };
            let node_matrix = worlds
                .get(skin.node_index)
                .copied()
                .unwrap_or(glam::Mat4::IDENTITY)
                .to_cols_array_2d();
            self.queue.write_buffer(
                &skin.uniform_buffer,
                0,
                bytemuck::bytes_of(&SkinUniform {
                    node_matrix,
                    mode: skin.mode,
                    joint_offset: skin.joint_offset,
                    joint_count: skin.joint_count,
                    _pad: 0,
                }),
            );
        }
    }

    pub fn remove_scene(&mut self, tab_id: u64) {
        self.scenes.remove(&tab_id);
    }

    pub fn clear_scenes(&mut self) {
        self.scenes.clear();
    }

    fn create_material_bg(
        &self,
        mat: &MaterialInfo,
        textures: &[TextureData],
        srgb_views: &[wgpu::TextureView],
        linear_views: &[wgpu::TextureView],
    ) -> wgpu::BindGroup {
        let has_normal_map = match mat.normal_texture {
            None => 0u32,
            Some(idx) => {
                if textures
                    .get(idx)
                    .is_some_and(|t| t.format.is_two_channel_normal())
                {
                    2u32
                } else {
                    1u32
                }
            }
        };
        let uniform = MaterialUniform {
            base_color_factor: mat.base_color_factor,
            emissive_factor: [
                mat.emissive_factor[0],
                mat.emissive_factor[1],
                mat.emissive_factor[2],
                0.0,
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
            .and_then(|i| srgb_views.get(i))
            .unwrap_or(&self.fallback_white);
        let normal_view = mat
            .normal_texture
            .and_then(|i| linear_views.get(i))
            .unwrap_or(&self.fallback_normal);
        let mr_view = mat
            .metallic_roughness_texture
            .and_then(|i| linear_views.get(i))
            .unwrap_or(&self.fallback_white);
        // Use explicit occlusionTexture if set, or fall back to ORM-packed metallicRoughnessTexture
        let ao_idx = mat.occlusion_texture.or_else(|| {
            mat.metallic_roughness_texture.filter(|&i| {
                textures.get(i).is_some_and(|t| {
                    let name_is_orm = t.name.as_deref().is_some_and(|n| {
                        let lower = n.to_ascii_lowercase();
                        lower.contains("orm") || lower.contains("arm") || lower.contains("rma")
                    });
                    name_is_orm
                        || (t.format == TexturePixelFormat::Rgba8
                            && t.rgba8
                                .as_chunks::<4>()
                                .0
                                .iter()
                                .take(64)
                                .any(|px| px[0] > 0))
                })
            })
        });
        let ao_view = ao_idx
            .and_then(|i| linear_views.get(i))
            .unwrap_or(&self.fallback_white);
        let emissive_view = mat
            .emissive_texture
            .and_then(|i| srgb_views.get(i))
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

    pub fn render(
        &mut self,
        layout: SceneLayout,
        camera: &OrbitCamera,
        settings: ViewSettings,
        egui_ctx: &egui::Context,
        mut egui_output: egui::FullOutput,
        pixels_per_point: f32,
    ) -> Result<(), String> {
        // Always apply texture updates first so epaint's TexturesDelta drop guard stays clean
        // even if surface acquisition skips this frame.
        for (id, image_deltas) in egui_output.textures_delta.set.drain() {
            for image_delta in &image_deltas {
                self.egui_renderer
                    .update_texture(&self.device, &self.queue, id, image_delta);
            }
        }
        let Some(surface) = self.surface.as_ref() else {
            for id in egui_output.textures_delta.free.drain() {
                self.egui_renderer.free_texture(&id);
            }
            return Ok(());
        };
        let output = match surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(tex)
            | wgpu::CurrentSurfaceTexture::Suboptimal(tex) => tex,
            wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => {
                for id in egui_output.textures_delta.free.drain() {
                    self.egui_renderer.free_texture(&id);
                }
                return Ok(());
            }
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                surface.configure(&self.device, &self.config);
                for id in egui_output.textures_delta.free.drain() {
                    self.egui_renderer.free_texture(&id);
                }
                return Ok(());
            }
            wgpu::CurrentSurfaceTexture::Validation => {
                for id in egui_output.textures_delta.free.drain() {
                    self.egui_renderer.free_texture(&id);
                }
                return Err("wgpu surface validation error".to_string());
            }
        };

        let view = output
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());

        let aspect = aspect_for_layout(layout, self.config.width, self.config.height);
        self.write_frame_uniforms(camera, settings, aspect);

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("frame-encoder"),
            });

        self.encode_scene_pass(
            &mut encoder,
            &view,
            &self.depth_view,
            self.config.width,
            self.config.height,
            layout,
            settings,
        );

        // 2. egui HUD Pass
        let screen_descriptor = ScreenDescriptor {
            size_in_pixels: [self.config.width, self.config.height],
            pixels_per_point,
        };
        let paint_jobs = egui_ctx.tessellate(egui_output.shapes, egui_output.pixels_per_point);

        self.egui_renderer.update_buffers(
            &self.device,
            &self.queue,
            &mut encoder,
            &paint_jobs,
            &screen_descriptor,
        );

        self.encode_egui_pass(&mut encoder, &view, &paint_jobs, &screen_descriptor);

        for id in egui_output.textures_delta.free.drain() {
            self.egui_renderer.free_texture(&id);
        }

        self.queue.submit(std::iter::once(encoder.finish()));
        self.queue.present(output);
        Ok(())
    }

    /// Renders the current viewport (optionally including an egui HUD or overlay) offscreen
    /// and returns tightly packed RGBA8 pixels (`width * height * 4` bytes).
    #[allow(clippy::too_many_arguments)]
    pub fn capture_rgba(
        &mut self,
        layout: SceneLayout,
        width: u32,
        height: u32,
        camera: &OrbitCamera,
        settings: ViewSettings,
        egui_frame: Option<(&egui::Context, egui::FullOutput, f32)>,
    ) -> Result<(u32, u32, Vec<u8>), String> {
        let width = width.clamp(64, 3840);
        let height = height.clamp(64, 2160);

        let color_tex = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("screenshot-color"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.config.format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let color_view = color_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let depth_view = create_depth_view(&self.device, width, height);

        let aspect = aspect_for_layout(layout, width, height);
        self.write_frame_uniforms(camera, settings, aspect);

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("screenshot-encoder"),
            });

        self.encode_scene_pass(
            &mut encoder,
            &color_view,
            &depth_view,
            width,
            height,
            layout,
            settings,
        );

        let mut textures_to_free = Vec::new();
        if let Some((egui_ctx, mut egui_output, pixels_per_point)) = egui_frame {
            for (id, image_deltas) in egui_output.textures_delta.set.drain() {
                for image_delta in &image_deltas {
                    self.egui_renderer
                        .update_texture(&self.device, &self.queue, id, image_delta);
                }
            }
            textures_to_free.extend(egui_output.textures_delta.free.drain());

            let screen_descriptor = ScreenDescriptor {
                size_in_pixels: [width, height],
                pixels_per_point,
            };
            let paint_jobs = egui_ctx.tessellate(egui_output.shapes, egui_output.pixels_per_point);
            self.egui_renderer.update_buffers(
                &self.device,
                &self.queue,
                &mut encoder,
                &paint_jobs,
                &screen_descriptor,
            );
            self.encode_egui_pass(&mut encoder, &color_view, &paint_jobs, &screen_descriptor);
        }

        let unpadded_bpr = width * 4;
        let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let padded_bpr = unpadded_bpr.div_ceil(align) * align;
        let buffer_size = (padded_bpr as u64) * (height as u64);

        let readback_buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("screenshot-readback"),
            size: buffer_size,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });

        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &color_tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &readback_buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded_bpr),
                    rows_per_image: Some(height),
                },
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );

        self.queue.submit(std::iter::once(encoder.finish()));

        for id in &textures_to_free {
            self.egui_renderer.free_texture(id);
        }

        let slice = readback_buffer.slice(..);
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        slice.map_async(wgpu::MapMode::Read, move |res| {
            let _ = tx.send(res);
        });
        let _ = self.device.poll(wgpu::PollType::wait_indefinitely());
        rx.recv()
            .map_err(|e| format!("GPU readback channel error: {e}"))?
            .map_err(|e| format!("failed to map screenshot buffer: {e}"))?;

        let mapped = slice
            .get_mapped_range()
            .map_err(|e| format!("failed to read mapped screenshot range: {e}"))?;
        let is_bgra = matches!(
            self.config.format,
            wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Bgra8UnormSrgb
        );
        let row_bytes = unpadded_bpr as usize;
        let mut rgba = vec![255u8; row_bytes * (height as usize)];
        for (row, dst_row) in rgba.chunks_exact_mut(row_bytes).enumerate() {
            let start = row * (padded_bpr as usize);
            let src_row = &mapped[start..start + row_bytes];
            if is_bgra {
                for (dst, src) in dst_row
                    .as_chunks_mut::<4>()
                    .0
                    .iter_mut()
                    .zip(src_row.as_chunks::<4>().0.iter())
                {
                    dst[0] = src[2];
                    dst[1] = src[1];
                    dst[2] = src[0];
                }
            } else {
                dst_row.copy_from_slice(src_row);
                for dst in dst_row.as_chunks_mut::<4>().0 {
                    dst[3] = 255;
                }
            }
        }
        drop(mapped);
        readback_buffer.unmap();

        Ok((width, height, rgba))
    }

    /// Renders the current viewport (optionally including an egui HUD or report card) offscreen and encodes PNG bytes.
    #[allow(clippy::too_many_arguments)]
    pub fn capture_png(
        &mut self,
        layout: SceneLayout,
        width: u32,
        height: u32,
        camera: &OrbitCamera,
        settings: ViewSettings,
        egui_frame: Option<(&egui::Context, egui::FullOutput, f32)>,
    ) -> Result<Vec<u8>, String> {
        let (w, h, rgba) =
            self.capture_rgba(layout, width, height, camera, settings, egui_frame)?;
        encode_rgba_png(w, h, &rgba)
    }

    fn write_frame_uniforms(&self, camera: &OrbitCamera, settings: ViewSettings, aspect: f32) {
        let view_proj = camera.view_proj(aspect).to_cols_array_2d();
        let eye = camera.eye_position();

        self.queue.write_buffer(
            &self.camera_buffer,
            0,
            bytemuck::bytes_of(&CameraUniform {
                view_proj,
                camera_pos: [eye.x, eye.y, eye.z, 1.0],
                render_mode: settings.render_mode as u32,
                lighting_preset: settings.lighting_preset as u32,
                _pad: [0; 2],
            }),
        );
        self.queue.write_buffer(
            &self.grid_uniform_buffer,
            0,
            bytemuck::bytes_of(&LineUniform {
                view_proj,
                depth_bias: 0.0,
                _pad: [0.0; 3],
            }),
        );
        self.queue.write_buffer(
            &self.overlay_uniform_buffer,
            0,
            bytemuck::bytes_of(&LineUniform {
                view_proj,
                depth_bias: 0.0008,
                _pad: [0.0; 3],
            }),
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn encode_scene_pass(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        color_view: &wgpu::TextureView,
        depth_view: &wgpu::TextureView,
        target_w: u32,
        target_h: u32,
        layout: SceneLayout,
        settings: ViewSettings,
    ) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("scene-pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: color_view,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(settings.background_preset.clear_color()),
                    store: wgpu::StoreOp::Store,
                },
                depth_slice: None,
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: depth_view,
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

        match layout {
            SceneLayout::Single { tab_id, viewport } => {
                if let Some(vp) = viewport
                    && let Some((x, y, w, h)) = clamp_viewport(vp, target_w, target_h)
                {
                    pass.set_viewport(x as f32, y as f32, w as f32, h as f32, 0.0, 1.0);
                    pass.set_scissor_rect(x, y, w, h);
                }
                self.draw_scene_contents(&mut pass, tab_id, settings);
            }
            SceneLayout::Split {
                left_tab_id,
                right_tab_id,
                viewport,
            } => {
                if let Some((x, y, w, h)) = clamp_viewport(viewport, target_w, target_h)
                    && w >= 4
                {
                    let half_w = w / 2;
                    let right_w = w - half_w;

                    pass.set_viewport(x as f32, y as f32, half_w as f32, h as f32, 0.0, 1.0);
                    pass.set_scissor_rect(x, y, half_w, h);
                    self.draw_scene_contents(&mut pass, Some(left_tab_id), settings);

                    pass.set_viewport(
                        (x + half_w) as f32,
                        y as f32,
                        right_w as f32,
                        h as f32,
                        0.0,
                        1.0,
                    );
                    pass.set_scissor_rect(x + half_w, y, right_w, h);
                    self.draw_scene_contents(&mut pass, Some(right_tab_id), settings);
                }
            }
        }
    }

    fn draw_scene_contents(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        tab_id: Option<u64>,
        settings: ViewSettings,
    ) {
        if settings.show_grid {
            pass.set_pipeline(&self.line_pipeline);
            pass.set_bind_group(0, &self.grid_bind_group, &[]);
            pass.set_vertex_buffer(0, self.grid_buffer.slice(..));
            pass.draw(0..self.grid_vertex_count, 0..1);
        }

        if let Some(scene) = tab_id.and_then(|id| self.scenes.get(&id)) {
            let force_double_sided = settings.render_mode == RenderMode::Backfaces;
            let mut bound_double_sided: Option<bool> = None;
            let mut camera_bound = false;
            let mut static_skin_bound = false;
            for prim in &scene.primitives {
                let want_ds = prim.double_sided || force_double_sided;
                if bound_double_sided != Some(want_ds) {
                    let pipeline = if want_ds {
                        &self.mesh_pipeline_double_sided
                    } else {
                        &self.mesh_pipeline_culled
                    };
                    pass.set_pipeline(pipeline);
                    bound_double_sided = Some(want_ds);
                }
                if !camera_bound {
                    pass.set_bind_group(0, &self.camera_bind_group, &[]);
                    camera_bound = true;
                }
                pass.set_bind_group(1, &scene.material_bind_groups[prim.material_slot], &[]);
                if let Some(skin) = &prim.skin {
                    pass.set_bind_group(2, &skin.bind_group, &[]);
                    static_skin_bound = false;
                } else if !static_skin_bound {
                    pass.set_bind_group(2, &self.static_skin_bind_group, &[]);
                    static_skin_bound = true;
                }
                pass.set_vertex_buffer(0, prim.vertex_buffer.slice(..));
                pass.set_index_buffer(prim.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..prim.index_count, 0, 0..1);
            }

            let mut overlay_bound = false;
            let mut draw_overlay = |buf: &wgpu::Buffer, count: u32| {
                if !overlay_bound {
                    pass.set_pipeline(&self.line_pipeline);
                    pass.set_bind_group(0, &self.overlay_bind_group, &[]);
                    overlay_bound = true;
                }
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

    fn encode_egui_pass(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        color_view: &wgpu::TextureView,
        paint_jobs: &[egui::ClippedPrimitive],
        screen_descriptor: &ScreenDescriptor,
    ) {
        let pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("egui-pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: color_view,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
                depth_slice: None,
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        let mut pass = pass.forget_lifetime();
        self.egui_renderer
            .render(&mut pass, paint_jobs, screen_descriptor);
    }
}

pub(crate) fn encode_rgba_png(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder
            .write_header()
            .map_err(|e| format!("failed to write PNG header: {e}"))?;
        writer
            .write_image_data(rgba)
            .map_err(|e| format!("failed to encode PNG data: {e}"))?;
    }
    Ok(out)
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

fn create_skin_bind_group_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("skin-bgl"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: true },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 2,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: true },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
        ],
    })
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

/// Uploads a texture once and returns both Linear and sRGB views aliasing the same underlying
/// GPU texture allocation. Supports uncompressed RGBA8 as well as native GPU BC1/BC3/BC4/BC5/BC7
/// KTX2 textures when the adapter exposes `TEXTURE_COMPRESSION_BC`.
fn upload_texture_shared_views(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    tex: &TextureData,
    supports_bc: bool,
    fallback_white: &wgpu::TextureView,
    fallback_normal: &wgpu::TextureView,
) -> (wgpu::TextureView, wgpu::TextureView) {
    if tex.format.is_block_compressed() && !supports_bc {
        let fb = if tex.format.is_two_channel_normal() {
            fallback_normal.clone()
        } else {
            fallback_white.clone()
        };
        return (fb.clone(), fb);
    }

    let (base_fmt, srgb_fmt) = match tex.format {
        TexturePixelFormat::Rgba8 => (
            wgpu::TextureFormat::Rgba8Unorm,
            Some(wgpu::TextureFormat::Rgba8UnormSrgb),
        ),
        TexturePixelFormat::Bc1RgbaUnorm | TexturePixelFormat::Bc1RgbaUnormSrgb => (
            wgpu::TextureFormat::Bc1RgbaUnorm,
            Some(wgpu::TextureFormat::Bc1RgbaUnormSrgb),
        ),
        TexturePixelFormat::Bc3RgbaUnorm | TexturePixelFormat::Bc3RgbaUnormSrgb => (
            wgpu::TextureFormat::Bc3RgbaUnorm,
            Some(wgpu::TextureFormat::Bc3RgbaUnormSrgb),
        ),
        TexturePixelFormat::Bc4RUnorm => (wgpu::TextureFormat::Bc4RUnorm, None),
        TexturePixelFormat::Bc5RgUnorm => (wgpu::TextureFormat::Bc5RgUnorm, None),
        TexturePixelFormat::Bc7RgbaUnorm | TexturePixelFormat::Bc7RgbaUnormSrgb => (
            wgpu::TextureFormat::Bc7RgbaUnorm,
            Some(wgpu::TextureFormat::Bc7RgbaUnormSrgb),
        ),
    };

    let (tex_w, tex_h, bpr, rpi) = if tex.format.is_block_compressed() {
        let bx = tex.width.max(1).div_ceil(4);
        let by = tex.height.max(1).div_ceil(4);
        (bx * 4, by * 4, bx * tex.format.block_size_bytes(), by)
    } else {
        let w = tex.width.max(1);
        let h = tex.height.max(1);
        (w, h, 4 * w, h)
    };

    let expected_bytes = (bpr as usize) * (rpi as usize);
    if tex.rgba8.len() < expected_bytes {
        let fb = if tex.format.is_two_channel_normal() {
            fallback_normal.clone()
        } else {
            fallback_white.clone()
        };
        return (fb.clone(), fb);
    }

    let size = wgpu::Extent3d {
        width: tex_w,
        height: tex_h,
        depth_or_array_layers: 1,
    };
    let view_formats_arr = srgb_fmt.map(|f| [f]);
    let view_formats: &[wgpu::TextureFormat] = match &view_formats_arr {
        Some(arr) => arr.as_slice(),
        None => &[],
    };

    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: tex.name.as_deref(),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: base_fmt,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats,
    });
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        &tex.rgba8[..expected_bytes],
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(bpr),
            rows_per_image: Some(rpi),
        },
        size,
    );
    let linear_view = texture.create_view(&wgpu::TextureViewDescriptor {
        format: Some(base_fmt),
        ..Default::default()
    });
    let srgb_view = match srgb_fmt {
        Some(sf) => texture.create_view(&wgpu::TextureViewDescriptor {
            format: Some(sf),
            ..Default::default()
        }),
        None => linear_view.clone(),
    };
    (linear_view, srgb_view)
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
        label: Some("mesh-pipeline"),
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
        label: Some("line-pipeline"),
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

fn aspect_for_layout(layout: SceneLayout, target_w: u32, target_h: u32) -> f32 {
    match layout {
        SceneLayout::Single {
            viewport: Some([_, _, w, h]),
            ..
        } => w.max(1.0) / h.max(1.0),
        SceneLayout::Single { viewport: None, .. } => (target_w as f32) / (target_h.max(1) as f32),
        SceneLayout::Split {
            viewport: [_, _, w, h],
            ..
        } => (w * 0.5).max(1.0) / h.max(1.0),
    }
}

fn clamp_viewport(vp: [f32; 4], target_w: u32, target_h: u32) -> Option<(u32, u32, u32, u32)> {
    let x = vp[0].max(0.0).round() as u32;
    let y = vp[1].max(0.0).round() as u32;
    if x >= target_w || y >= target_h {
        return None;
    }
    let max_w = target_w - x;
    let max_h = target_h - y;
    let w = (vp[2].max(0.0).round() as u32).min(max_w);
    let h = (vp[3].max(0.0).round() as u32).min(max_h);
    if w == 0 || h == 0 {
        return None;
    }
    Some((x, y, w, h))
}

/// Builds 3D bounding-box wireframe edges plus an optional floor projection at Y=0 when off-floor.
fn build_bounds_vertices(bounds: BoundingBox) -> Vec<LineVertex> {
    if !bounds.is_valid() {
        return Vec::new();
    }
    let min = bounds.min;
    let max = bounds.max;
    let c = [
        [min.x, min.y, min.z], // 0
        [max.x, min.y, min.z], // 1
        [max.x, max.y, min.z], // 2
        [min.x, max.y, min.z], // 3
        [min.x, min.y, max.z], // 4
        [max.x, min.y, max.z], // 5
        [max.x, max.y, max.z], // 6
        [min.x, max.y, max.z], // 7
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

    // If asset bottom doesn't rest near Y=0, draw a subtle amber floor projection rectangle at Y=0.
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

/// Builds a 10m x 10m floor grid (1m spacing) with XYZ orientation axes (+Z arrow).
fn build_grid_vertices() -> Vec<LineVertex> {
    let mut verts = Vec::new();
    let half = 5i32;
    let minor = [0.22, 0.25, 0.30, 0.55];
    let major = [0.35, 0.39, 0.46, 0.8];

    for i in -half..=half {
        let f = i as f32;
        let col = if i == 0 { major } else { minor };
        // Lines parallel to Z
        if i != 0 {
            verts.push(LineVertex {
                position: [f, 0.0, -half as f32],
                color: col,
            });
            verts.push(LineVertex {
                position: [f, 0.0, half as f32],
                color: col,
            });
            // Lines parallel to X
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

    // Negative axes (muted)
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

    // +X axis (red)
    let x_col = [0.92, 0.28, 0.28, 1.0];
    verts.push(LineVertex {
        position: [0.0, 0.002, 0.0],
        color: x_col,
    });
    verts.push(LineVertex {
        position: [2.0, 0.002, 0.0],
        color: x_col,
    });

    // +Y axis (green, up)
    let y_col = [0.28, 0.88, 0.38, 1.0];
    verts.push(LineVertex {
        position: [0.0, 0.0, 0.0],
        color: y_col,
    });
    verts.push(LineVertex {
        position: [0.0, 1.5, 0.0],
        color: y_col,
    });

    // +Z axis (blue, front-facing arrow)
    let z_col = [0.28, 0.62, 1.0, 1.0];
    verts.push(LineVertex {
        position: [0.0, 0.002, 0.0],
        color: z_col,
    });
    verts.push(LineVertex {
        position: [0.0, 0.002, 2.0],
        color: z_col,
    });
    // Arrowhead on +Z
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shaders_compile_and_pipelines_validate_on_gpu() {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let Ok(adapter) = Renderer::request_adapter_with_fallback(&instance, None) else {
            return;
        };
        let (device, _queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
                .expect("create headless wgpu device");

        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);

        let camera_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("test-camera-bgl"),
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
        let material_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("test-material-bgl"),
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
            label: Some("test-line-bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });

        let skin_bgl = create_skin_bind_group_layout(&device);
        let pbr_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("pbr-shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shader.wgsl").into()),
        });
        let mesh_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("test-mesh-layout"),
            bind_group_layouts: &[Some(&camera_bgl), Some(&material_bgl), Some(&skin_bgl)],
            immediate_size: 0,
        });
        let _mesh_pipeline = create_mesh_pipeline(
            &device,
            &mesh_layout,
            &pbr_shader,
            wgpu::TextureFormat::Bgra8UnormSrgb,
            Some(wgpu::Face::Back),
        );

        let line_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("line-shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("lines.wgsl").into()),
        });
        let line_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("test-line-layout"),
            bind_group_layouts: &[Some(&line_bgl)],
            immediate_size: 0,
        });
        let _line_pipeline = create_line_pipeline(
            &device,
            &line_layout,
            &line_shader,
            wgpu::TextureFormat::Bgra8UnormSrgb,
        );

        let err = pollster::block_on(scope.pop());
        assert!(err.is_none(), "wgpu validation error: {err:?}");
    }

    #[test]
    fn render_modes_and_presets_roundtrip_ids() {
        assert_eq!(
            RenderMode::from_id("uv_checker").unwrap(),
            RenderMode::UvChecker
        );
        assert_eq!(RenderMode::UvChecker.as_id(), "uv_checker");
        assert!(RenderMode::UvChecker.is_diagnostic());

        for preset in LightingPreset::ALL {
            assert_eq!(LightingPreset::from_id(preset.as_id()).unwrap(), preset);
        }
        for bg in BackgroundPreset::ALL {
            assert_eq!(BackgroundPreset::from_id(bg.as_id()).unwrap(), bg);
        }

        // Split viewport computes half-width aspect ratio
        let split_aspect = aspect_for_layout(
            SceneLayout::Split {
                left_tab_id: 1,
                right_tab_id: 2,
                viewport: [0.0, 0.0, 1000.0, 500.0],
            },
            1280,
            800,
        );
        assert!((split_aspect - 1.0).abs() < 1e-5);

        // Grounded AABB emits 12 edges (24 line verts); floating AABB also emits 4 floor footprint edges (32 verts)
        let grounded = BoundingBox {
            min: glam::Vec3::new(-0.5, 0.0, -0.5),
            max: glam::Vec3::new(0.5, 1.0, 0.5),
        };
        assert_eq!(build_bounds_vertices(grounded).len(), 24);
        let floating = BoundingBox {
            min: glam::Vec3::new(-0.5, 0.5, -0.5),
            max: glam::Vec3::new(0.5, 1.5, 0.5),
        };
        assert_eq!(build_bounds_vertices(floating).len(), 32);
    }
}
