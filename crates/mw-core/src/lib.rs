pub mod about;
pub mod animation;
pub mod asset;
pub mod config;
pub mod export;
pub mod loader;
pub mod preset;
pub mod topology;
pub mod validator;

pub use animation::{
    AnimationChannel, AnimationClip, AnimationData, ChannelProperty, Interpolation,
    PrimitiveAnimationBinding, SceneNode, SkinData,
};
pub use asset::{
    AssetMetrics, BoundingBox, LoadedAsset, MaterialInfo, MemoryFootprint, MeshPrimitive,
    PivotMetrics, TextureData, TextureUsage, TopologyStats, Vertex, format_bytes,
};
pub use config::{
    PROJECT_CONFIG_FILENAME, ResolvedPreset, find_project_config, glob_match,
    resolve_preset_for_asset,
};
pub use export::{
    ExportError, ExportFormat, encode_glb_bytes, export_asset, export_glb, export_obj, export_ply,
    export_stl,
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
