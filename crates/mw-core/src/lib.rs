pub mod about;
pub mod asset;
pub mod loader;
pub mod preset;
pub mod topology;
pub mod validator;

pub use asset::{
    AssetMetrics, BoundingBox, LoadedAsset, MaterialInfo, MeshPrimitive, TextureData, TextureUsage,
    TopologyStats, Vertex,
};
pub use loader::{
    LoadError, attach_external_texture, infer_texture_usage_from_path, load_asset,
    load_asset_from_bytes,
};
pub use preset::{
    GeometryRules, MaterialRules, OrientationRules, PresetError, TextureRules, TopologyRules,
    ValidationPreset,
};
pub use topology::analyze_topology;
pub use validator::{CheckResult, CheckStatus, ValidationReport, validate_asset};
