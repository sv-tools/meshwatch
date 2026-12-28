use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum PresetError {
    #[error("failed to read preset file {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("failed to parse TOML config {path}: {source}")]
    Toml {
        path: PathBuf,
        #[source]
        source: toml::de::Error,
    },
    #[error("failed to parse JSON preset {path}: {source}")]
    Json {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
}

/// Severity behavior for configurable validation rules.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RuleSeverity {
    Off,
    Warn,
    Fail,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ValidationPreset {
    pub name: String,
    pub description: String,
    pub orientation: OrientationRules,
    pub geometry: GeometryRules,
    pub topology: TopologyRules,
    pub materials: MaterialRules,
    pub textures: TextureRules,
}

impl Default for ValidationPreset {
    fn default() -> Self {
        Self {
            name: "Default Game Asset".to_string(),
            description:
                "Meters scale, Y-up, +Z front, <= 12k tris, watertight manifold, single material, <= 2K PBR maps."
                    .to_string(),
            orientation: OrientationRules::default(),
            geometry: GeometryRules::default(),
            topology: TopologyRules::default(),
            materials: MaterialRules::default(),
            textures: TextureRules::default(),
        }
    }
}

impl ValidationPreset {
    /// Loads a validation preset from a `.toml` or `.json` file.
    pub fn from_file(path: impl AsRef<Path>) -> Result<Self, PresetError> {
        let path = path.as_ref();
        let text = std::fs::read_to_string(path).map_err(|source| PresetError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .map(|s| s.to_ascii_lowercase());
        if ext.as_deref() == Some("json") {
            serde_json::from_str(&text).map_err(|source| PresetError::Json {
                path: path.to_path_buf(),
                source,
            })
        } else {
            toml::from_str(&text).map_err(|source| PresetError::Toml {
                path: path.to_path_buf(),
                source,
            })
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct OrientationRules {
    /// Informational convention label (e.g. "Y"); not enforced geometrically.
    pub expected_up: String,
    /// Informational convention label (e.g. "+Z"); not enforced geometrically.
    pub expected_front: String,
    pub units: String,
    pub min_dimension_meters: f32,
    pub max_dimension_meters: f32,
}

impl Default for OrientationRules {
    fn default() -> Self {
        Self {
            expected_up: "Y".to_string(),
            expected_front: "+Z".to_string(),
            units: "meters".to_string(),
            min_dimension_meters: 0.01,
            max_dimension_meters: 100.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct GeometryRules {
    pub warn_triangles: usize,
    pub max_triangles: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warn_vertices: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_vertices: Option<usize>,
}

impl Default for GeometryRules {
    fn default() -> Self {
        Self {
            warn_triangles: 10_000,
            max_triangles: 12_000,
            warn_vertices: None,
            max_vertices: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TopologyRules {
    pub require_watertight: bool,
    pub weld_epsilon_meters: f32,
    /// Optional explicit severity for open boundary edges (`"off"`, `"warn"`, `"fail"`).
    /// When omitted, defaults to `"fail"` if `require_watertight` is true, or `"off"` (allowed) if false.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open_edges_severity: Option<RuleSeverity>,
    /// Optional hard limit on non-manifold edges (evaluated independently of `require_watertight`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_non_manifold_edges: Option<usize>,
    /// Optional hard limit on degenerate/collapsed triangles (evaluated independently of `require_watertight`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_degenerate_triangles: Option<usize>,
}

impl TopologyRules {
    pub fn effective_open_edges_severity(&self) -> RuleSeverity {
        self.open_edges_severity.unwrap_or({
            if self.require_watertight {
                RuleSeverity::Fail
            } else {
                RuleSeverity::Off
            }
        })
    }
}

impl Default for TopologyRules {
    fn default() -> Self {
        Self {
            require_watertight: true,
            weld_epsilon_meters: 0.0001,
            open_edges_severity: None,
            max_non_manifold_edges: None,
            max_degenerate_triangles: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MaterialRules {
    pub max_materials: usize,
    pub fail_on_excess: bool,
}

impl Default for MaterialRules {
    fn default() -> Self {
        Self {
            max_materials: 1,
            fail_on_excess: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TextureRules {
    pub max_resolution: u32,
    pub require_base_color: bool,
    pub require_normal: bool,
    pub require_metallic_roughness: bool,
    pub fail_on_missing_maps: bool,
    /// Extra directories (relative to `.meshwatch.toml`, glob wildcards supported) searched for external texture URIs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub search_roots: Vec<String>,
    /// When `true`, prefer a sibling `.ktx2` file of the same stem when a glTF references `.png`/`.jpg`
    /// (for accurate compressed BCn VRAM estimation and native GPU loading).
    #[serde(default)]
    pub prefer_ktx2: bool,
    /// Warn when total VRAM of embedded uncompressed (PNG/JPG RGBA8) textures exceeds this
    /// threshold in MiB (default `16.0`; set `0.0` to disable).
    #[serde(default = "default_warn_embedded_uncompressed_mb")]
    pub warn_embedded_uncompressed_mb: f32,
}

fn default_warn_embedded_uncompressed_mb() -> f32 {
    16.0
}

impl Default for TextureRules {
    fn default() -> Self {
        Self {
            max_resolution: 2048,
            require_base_color: true,
            require_normal: true,
            require_metallic_roughness: true,
            fail_on_missing_maps: false,
            search_roots: Vec::new(),
            prefer_ktx2: false,
            warn_embedded_uncompressed_mb: default_warn_embedded_uncompressed_mb(),
        }
    }
}
