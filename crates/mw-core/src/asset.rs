use glam::Vec3;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Interleaved mesh vertex in world space (meters, Y-up, +Z front).
#[derive(Debug, Clone, Copy, PartialEq)]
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

/// Decoded RGBA8 image texture alongside its original dimensions and PBR usages.
#[derive(Debug, Clone)]
pub struct TextureData {
    pub index: usize,
    pub name: Option<String>,
    pub width: u32,
    pub height: u32,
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
}

impl TopologyStats {
    pub fn is_watertight(&self) -> bool {
        self.triangle_count > 0 && self.open_edge_count == 0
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
}

/// Complete loaded asset ready for validation and rendering.
#[derive(Debug, Clone)]
pub struct LoadedAsset {
    pub name: String,
    pub path: Option<PathBuf>,
    pub primitives: Vec<MeshPrimitive>,
    pub materials: Vec<MaterialInfo>,
    pub textures: Vec<TextureData>,
    /// External texture URIs referenced by the glTF that could not be found or decoded.
    pub missing_textures: Vec<String>,
    pub metrics: AssetMetrics,
}
