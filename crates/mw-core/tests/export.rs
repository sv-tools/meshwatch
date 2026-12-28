use mw_core::{
    CheckStatus, ValidationPreset, encode_glb_bytes, export_obj, export_ply, export_stl,
    load_asset, load_asset_from_bytes, validate_asset,
};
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
fn glb_roundtrip_preserves_geometry_materials_textures_and_validation() {
    let src = load_asset(workspace_root().join("assets/cube_valid.glb")).expect("load fixture");
    let glb_bytes = encode_glb_bytes(&src).expect("encode glb");
    let reloaded = load_asset_from_bytes("roundtrip.glb", &glb_bytes).expect("reload glb");

    assert_eq!(reloaded.metrics.triangle_count, src.metrics.triangle_count);
    assert_eq!(reloaded.metrics.vertex_count, src.metrics.vertex_count);
    assert_eq!(reloaded.metrics.material_count, src.metrics.material_count);
    assert_eq!(reloaded.metrics.texture_count, src.metrics.texture_count);
    assert_eq!(
        reloaded.metrics.topology.open_edge_count,
        src.metrics.topology.open_edge_count
    );

    let report = validate_asset(&reloaded, &ValidationPreset::default());
    assert_eq!(report.overall, CheckStatus::Pass, "report: {report:#?}");
}

#[test]
fn export_obj_stl_and_ply_produce_valid_outputs() {
    let src = load_asset(workspace_root().join("assets/cube_valid.glb")).expect("load fixture");
    let tmp = std::env::temp_dir().join("meshwatch_export_tests");
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).expect("create temp dir");

    let obj_path = tmp.join("cube.obj");
    export_obj(&src, &obj_path).expect("export obj");
    let obj_text = std::fs::read_to_string(&obj_path).expect("read obj");
    assert!(obj_text.contains("mtllib cube.mtl"));
    assert!(obj_text.contains("v "));
    assert!(obj_text.contains("f "));
    assert!(tmp.join("cube.mtl").is_file());

    let stl_path = tmp.join("cube.stl");
    export_stl(&src, &stl_path).expect("export stl");
    let stl_bytes = std::fs::read(&stl_path).expect("read stl");
    assert_eq!(stl_bytes.len(), 84 + 12 * 50);

    let ply_path = tmp.join("cube.ply");
    export_ply(&src, &ply_path).expect("export ply");
    let ply_bytes = std::fs::read(&ply_path).expect("read ply");
    let header_str = String::from_utf8_lossy(&ply_bytes[..ply_bytes.len().min(320)]);
    assert!(header_str.starts_with("ply\nformat binary_little_endian 1.0"));
    assert!(header_str.contains("element vertex 24"));
    assert!(header_str.contains("element face 12"));

    let _ = std::fs::remove_dir_all(&tmp);
}
