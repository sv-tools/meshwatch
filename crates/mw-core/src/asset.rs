use crate::animation::AnimationData;
use bytemuck::{Pod, Zeroable};
use glam::Vec3;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Interleaved mesh vertex in world space (meters, Y-up, +Z front).
///
/// `#[repr(C)]` + `Pod` matches the GPU vertex buffer layout directly for zero-copy uploads.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
pub struct Vertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    /// Tangent vector `(x, y, z)` and bitangent handedness `w` (`+1.0` or `-1.0`).
    pub tangent: [f32; 4],
    pub uv: [f32; 2],
}

/// Axis-aligned bounding box in meters.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct BoundingBox {
    pub min: Vec3,
    pub max: Vec3,
}

impl Default for BoundingBox {
    fn default() -> Self {
        Self::empty()
    }
}

impl BoundingBox {
    pub fn empty() -> Self {
        Self {
            min: Vec3::splat(f32::INFINITY),
            max: Vec3::splat(f32::NEG_INFINITY),
        }
    }

    pub fn expand(&mut self, point: Vec3) {
        self.min = self.min.min(point);
        self.max = self.max.max(point);
    }

    pub fn is_valid(&self) -> bool {
        self.min.is_finite()
            && self.max.is_finite()
            && self.min.x <= self.max.x
            && self.min.y <= self.max.y
            && self.min.z <= self.max.z
    }

    /// Dimensions `(width_x, height_y, depth_z)` in meters.
    pub fn size(&self) -> Vec3 {
        if self.is_valid() {
            self.max - self.min
        } else {
            Vec3::ZERO
        }
    }

    pub fn center(&self) -> Vec3 {
        if self.is_valid() {
            (self.min + self.max) * 0.5
        } else {
            Vec3::ZERO
        }
    }

    /// Bounding sphere radius around `center()`.
    pub fn radius(&self) -> f32 {
        if self.is_valid() {
            (self.size() * 0.5).length()
        } else {
            0.0
        }
    }
}

/// How an image texture is referenced by glTF PBR materials.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TextureUsage {
    BaseColor,
    Normal,
    MetallicRoughness,
    Occlusion,
    Emissive,
}

/// Pixel or GPU block-compressed format stored in [`TextureData::rgba8`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TexturePixelFormat {
    #[default]
    Rgba8,
    Bc1RgbaUnorm,
    Bc1RgbaUnormSrgb,
    Bc3RgbaUnorm,
    Bc3RgbaUnormSrgb,
    Bc4RUnorm,
    Bc5RgUnorm,
    Bc7RgbaUnorm,
    Bc7RgbaUnormSrgb,
}

impl TexturePixelFormat {
    pub fn is_block_compressed(self) -> bool {
        !matches!(self, Self::Rgba8)
    }

    pub fn is_two_channel_normal(self) -> bool {
        matches!(self, Self::Bc5RgUnorm)
    }

    pub fn block_size_bytes(self) -> u32 {
        match self {
            Self::Rgba8 => 4,
            Self::Bc1RgbaUnorm | Self::Bc1RgbaUnormSrgb | Self::Bc4RUnorm => 8,
            Self::Bc3RgbaUnorm
            | Self::Bc3RgbaUnormSrgb
            | Self::Bc5RgUnorm
            | Self::Bc7RgbaUnorm
            | Self::Bc7RgbaUnormSrgb => 16,
        }
    }

    pub fn mip0_byte_size(self, width: u32, height: u32) -> u64 {
        let w = width.max(1) as u64;
        let h = height.max(1) as u64;
        if self.is_block_compressed() {
            let bx = w.div_ceil(4);
            let by = h.div_ceil(4);
            bx * by * (self.block_size_bytes() as u64)
        } else {
            w * h * 4
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Rgba8 => "RGBA8",
            Self::Bc1RgbaUnorm => "BC1",
            Self::Bc1RgbaUnormSrgb => "BC1 sRGB",
            Self::Bc3RgbaUnorm => "BC3",
            Self::Bc3RgbaUnormSrgb => "BC3 sRGB",
            Self::Bc4RUnorm => "BC4",
            Self::Bc5RgUnorm => "BC5",
            Self::Bc7RgbaUnorm => "BC7",
            Self::Bc7RgbaUnormSrgb => "BC7 sRGB",
        }
    }
}

/// Decoded RGBA8 or GPU block-compressed (KTX2 BCn) image texture alongside metadata and usages.
#[derive(Debug, Clone)]
pub struct TextureData {
    pub index: usize,
    pub name: Option<String>,
    pub width: u32,
    pub height: u32,
    pub format: TexturePixelFormat,
    /// Raw mip-0 pixel data: RGBA8 bytes when `format == Rgba8`, or raw GPU block bytes for BCn KTX2.
    pub rgba8: Vec<u8>,
    pub usages: Vec<TextureUsage>,
    pub source_path: Option<PathBuf>,
    pub is_external: bool,
}

/// Extracted PBR metallic-roughness material metadata.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MaterialInfo {
    pub index: Option<usize>,
    pub name: String,
    pub base_color_factor: [f32; 4],
    pub metallic_factor: f32,
    pub roughness_factor: f32,
    pub emissive_factor: [f32; 3],
    pub base_color_texture: Option<usize>,
    pub normal_texture: Option<usize>,
    pub metallic_roughness_texture: Option<usize>,
    pub occlusion_texture: Option<usize>,
    pub emissive_texture: Option<usize>,
    pub double_sided: bool,
}

impl Default for MaterialInfo {
    fn default() -> Self {
        Self {
            index: None,
            name: "Default".to_string(),
            base_color_factor: [1.0, 1.0, 1.0, 1.0],
            metallic_factor: 0.0,
            roughness_factor: 1.0,
            emissive_factor: [0.0, 0.0, 0.0],
            base_color_texture: None,
            normal_texture: None,
            metallic_roughness_texture: None,
            occlusion_texture: None,
            emissive_texture: None,
            double_sided: false,
        }
    }
}

/// Single renderable mesh primitive transformed into world space.
#[derive(Debug, Clone)]
pub struct MeshPrimitive {
    pub name: String,
    pub vertices: Vec<Vertex>,
    pub indices: Vec<u32>,
    pub material_index: Option<usize>,
}

/// Manifold / watertightness metrics computed via spatially welded vertices.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TopologyStats {
    pub vertex_count: usize,
    pub welded_vertex_count: usize,
    pub triangle_count: usize,
    pub unique_edge_count: usize,
    pub open_edge_count: usize,
    pub non_manifold_edge_count: usize,
    pub degenerate_triangle_count: usize,
    /// Representative 3D endpoints of open boundary edges for viewport highlighting.
    #[serde(skip)]
    pub open_edge_segments: Vec<([f32; 3], [f32; 3])>,
    /// Representative 3D endpoints of non-manifold edges (shared by >2 triangles).
    #[serde(skip)]
    pub non_manifold_edge_segments: Vec<([f32; 3], [f32; 3])>,
}

impl TopologyStats {
    pub fn is_watertight(&self) -> bool {
        self.triangle_count > 0 && self.open_edge_count == 0
    }
}

/// Estimated GPU VRAM footprint for geometry and decoded textures (including mipmap chain ~4/3x).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryFootprint {
    pub geometry_bytes: u64,
    pub texture_bytes: u64,
    pub total_vram_bytes: u64,
}

impl MemoryFootprint {
    /// Interleaved GPU vertex stride: position (12) + normal (12) + tangent (16) + uv (8) = 48 bytes.
    pub const GPU_VERTEX_STRIDE_BYTES: u64 = 48;

    pub fn compute(primitives: &[MeshPrimitive], textures: &[TextureData]) -> Self {
        let geometry_bytes: u64 = primitives
            .iter()
            .map(|p| {
                (p.vertices.len() as u64) * Self::GPU_VERTEX_STRIDE_BYTES
                    + (p.indices.len() as u64) * 4
            })
            .sum();

        let texture_bytes: u64 = textures
            .iter()
            .map(|t| {
                let base = t.format.mip0_byte_size(t.width, t.height);
                base + (base / 3)
            })
            .sum();

        Self {
            geometry_bytes,
            texture_bytes,
            total_vram_bytes: geometry_bytes + texture_bytes,
        }
    }
}

/// Formats a byte count into a human-readable string (e.g., `12.4 MB`, `512 KB`, `840 B`).
pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.2} MB", b / MB)
    } else if b >= KB {
        format!("{:.1} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

/// Pivot / floor alignment metrics relative to world origin `(0, 0, 0)` and ground plane `Y = 0`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct PivotMetrics {
    /// Minimum Y coordinate in meters (`0.0` = resting on floor, `>0` floating, `<0` sunk below floor).
    pub floor_offset_y: f32,
    /// Bounding box center `[x, z]` offset from world origin in meters.
    pub origin_offset_xz: [f32; 2],
    /// Euclidean XZ distance from world origin `(0, 0)` in meters.
    pub origin_distance_xz: f32,
}

impl PivotMetrics {
    pub fn from_bounds(bounds: BoundingBox) -> Self {
        if !bounds.is_valid() {
            return Self::default();
        }
        let center = bounds.center();
        let dist = (center.x * center.x + center.z * center.z).sqrt();
        Self {
            floor_offset_y: bounds.min.y,
            origin_offset_xz: [center.x, center.z],
            origin_distance_xz: dist,
        }
    }
}

/// High-level summary metrics extracted from a loaded `.glb`/`.gltf` asset.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AssetMetrics {
    pub triangle_count: usize,
    pub vertex_count: usize,
    pub primitive_count: usize,
    pub material_count: usize,
    pub texture_count: usize,
    pub max_texture_width: u32,
    pub max_texture_height: u32,
    pub bounds: BoundingBox,
    pub topology: TopologyStats,
    pub vram: MemoryFootprint,
    pub pivot: PivotMetrics,
    pub animation_count: usize,
    pub joint_count: usize,
}

/// Records an external texture URI that matched multiple distinct files across candidate search roots.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AmbiguousTexture {
    pub uri: String,
    pub selected: PathBuf,
    pub alternatives: Vec<PathBuf>,
}

/// Complete loaded asset ready for validation and rendering.
#[derive(Debug, Clone)]
pub struct LoadedAsset {
    pub name: String,
    pub path: Option<PathBuf>,
    pub primitives: Vec<MeshPrimitive>,
    pub materials: Vec<MaterialInfo>,
    pub textures: Vec<TextureData>,
    /// External `.bin` buffer files referenced by `.gltf` assets (empty for self-contained `.glb`).
    pub external_buffers: Vec<PathBuf>,
    /// External texture URIs referenced by the glTF that could not be found or decoded.
    pub missing_textures: Vec<String>,
    /// External texture URIs that matched more than one distinct file across search roots.
    pub ambiguous_textures: Vec<AmbiguousTexture>,
    pub metrics: AssetMetrics,
    /// Optional animation clips & skinning data (None for static meshes).
    pub animation: Option<AnimationData>,
}
