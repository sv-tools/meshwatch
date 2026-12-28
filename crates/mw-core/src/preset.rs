use serde::{Deserialize, Serialize};
use std::path::Path;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum PresetError {
    #[error("failed to read preset file: {0}")]
    Io(#[from] std::io::Error),
    #[error("failed to parse TOML preset: {0}")]
    Toml(#[from] toml::de::Error),
    #[error("failed to parse JSON preset: {0}")]
    Json(#[from] serde_json::Error),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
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
        let text = std::fs::read_to_string(path)?;
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .map(|s| s.to_ascii_lowercase());
        if ext.as_deref() == Some("json") {
            Ok(serde_json::from_str(&text)?)
        } else {
            Ok(toml::from_str(&text)?)
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct OrientationRules {
    pub expected_up: String,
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
#[serde(default)]
pub struct GeometryRules {
    pub warn_triangles: usize,
    pub max_triangles: usize,
}

impl Default for GeometryRules {
    fn default() -> Self {
        Self {
            warn_triangles: 10_000,
            max_triangles: 12_000,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TopologyRules {
    pub require_watertight: bool,
    pub weld_epsilon_meters: f32,
}

impl Default for TopologyRules {
    fn default() -> Self {
        Self {
            require_watertight: true,
            weld_epsilon_meters: 0.0001,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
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
#[serde(default)]
pub struct TextureRules {
    pub max_resolution: u32,
    pub require_base_color: bool,
    pub require_normal: bool,
    pub require_metallic_roughness: bool,
    pub fail_on_missing_maps: bool,
}

impl Default for TextureRules {
    fn default() -> Self {
        Self {
            max_resolution: 2048,
            require_base_color: true,
            require_normal: true,
            require_metallic_roughness: true,
            fail_on_missing_maps: false,
        }
    }
}
