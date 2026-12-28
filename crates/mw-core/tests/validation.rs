use mw_core::{CheckStatus, ValidationPreset, load_asset, validate_asset};
use std::path::PathBuf;

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf()
}

#[test]
fn default_preset_matches_toml_file() {
    let toml_path = workspace_root().join("presets/default_game_asset.toml");
    let from_file = ValidationPreset::from_file(&toml_path).expect("parse default preset toml");
    assert_eq!(from_file, ValidationPreset::default());
}

#[test]
fn valid_cube_passes_all_default_checks() {
    let path = workspace_root().join("assets/cube_valid.glb");
    let asset = load_asset(&path).expect("load cube_valid.glb");

    assert_eq!(asset.metrics.triangle_count, 12);
    assert_eq!(asset.metrics.vertex_count, 24);
    assert_eq!(asset.metrics.material_count, 1);
    assert_eq!(asset.metrics.texture_count, 3);
    assert_eq!(asset.metrics.max_texture_width, 64);
    assert_eq!(asset.metrics.max_texture_height, 64);
    assert_eq!(asset.metrics.topology.welded_vertex_count, 8);
    assert_eq!(asset.metrics.topology.open_edge_count, 0);
    assert!(asset.metrics.topology.is_watertight());

    let size = asset.metrics.bounds.size();
    assert!((size.x - 1.0).abs() < 1e-4);
    assert!((size.y - 1.0).abs() < 1e-4);
    assert!((size.z - 1.0).abs() < 1e-4);

    let report = validate_asset(&asset, &ValidationPreset::default());
    assert_eq!(report.overall, CheckStatus::Pass, "report: {report:#?}");
    assert!(report.passed());
}

#[test]
fn open_box_fails_watertight_and_warns_materials_and_maps() {
    let path = workspace_root().join("assets/open_box_issues.glb");
    let asset = load_asset(&path).expect("load open_box_issues.glb");

    assert_eq!(asset.metrics.triangle_count, 10);
    assert_eq!(asset.metrics.material_count, 2);
    assert_eq!(asset.metrics.topology.open_edge_count, 4);
    assert!(!asset.metrics.topology.is_watertight());

    let report = validate_asset(&asset, &ValidationPreset::default());
    assert_eq!(report.overall, CheckStatus::Fail);
    assert!(!report.passed());

    let topo = report
        .checks
        .iter()
        .find(|c| c.id == "topology.watertight")
        .unwrap();
    assert_eq!(topo.status, CheckStatus::Fail);

    let mats = report
        .checks
        .iter()
        .find(|c| c.id == "materials.count")
        .unwrap();
    assert_eq!(mats.status, CheckStatus::Warn);

    let maps = report
        .checks
        .iter()
        .find(|c| c.id == "textures.pbr_maps")
        .unwrap();
    assert_eq!(maps.status, CheckStatus::Warn);
}

#[test]
fn tight_budget_override_fails_triangle_and_texture_checks() {
    let path = workspace_root().join("assets/cube_valid.glb");
    let asset = load_asset(&path).expect("load cube_valid.glb");

    let mut preset = ValidationPreset::default();
    preset.geometry.max_triangles = 8;
    preset.textures.max_resolution = 32;

    let report = validate_asset(&asset, &preset);
    assert_eq!(report.overall, CheckStatus::Fail);

    let tri_check = report
        .checks
        .iter()
        .find(|c| c.id == "geometry.triangles")
        .unwrap();
    assert_eq!(tri_check.status, CheckStatus::Fail);

    let tex_check = report
        .checks
        .iter()
        .find(|c| c.id == "textures.resolution")
        .unwrap();
    assert_eq!(tex_check.status, CheckStatus::Fail);
}
