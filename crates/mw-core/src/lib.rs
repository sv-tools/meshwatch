pub mod about;
pub mod animation;
pub mod asset;
pub mod config;
pub mod diff;
pub mod export;
pub mod fix_plan;
pub mod ktx2;
pub mod loader;
pub mod preset;
pub mod topology;
pub mod validator;

pub use animation::{
    AnimationChannel, AnimationClip, AnimationData, AnimationScratch, ChannelProperty,
    Interpolation, PrimitiveAnimationBinding, SceneNode, SkinData,
};
pub use asset::{
    AmbiguousTexture, AssetMetrics, BoundingBox, LoadedAsset, MaterialInfo, MemoryFootprint,
    MeshPrimitive, PivotMetrics, TextureData, TexturePixelFormat, TextureUsage, TopologyStats,
    Vertex, format_bytes,
};
pub use config::{
    PROJECT_CONFIG_FILENAME, ProjectConfig, ProjectConfigCache, ResolvedPreset,
    find_project_config, glob_match, resolve_preset_for_asset, resolve_search_roots,
};
pub use diff::{
    AssetSnapshot, DiffReport, MetricDelta, ModelDiff, PackTotals, RuleChange, compute_diff,
    diff_paths,
};
pub use export::{
    ExportError, ExportFormat, encode_glb_bytes, export_asset, export_glb, export_obj, export_ply,
    export_stl,
};
pub use fix_plan::{FixAction, build_fix_plan};
pub use loader::{
    LoadError, LoadOptions, attach_external_texture, infer_texture_usage_from_path, load_asset,
    load_asset_from_bytes, load_asset_metadata, load_asset_with_options,
};
pub use preset::{
    GeometryRules, MaterialRules, OrientationRules, PresetError, RuleSeverity, TextureRules,
    TopologyRules, ValidationPreset,
};
pub use topology::{FxBuildHasher, FxHasher, analyze_topology};
pub use validator::{
    CheckResult, CheckStatus, ValidationReport, embedded_uncompressed_texture_vram, validate_asset,
};
