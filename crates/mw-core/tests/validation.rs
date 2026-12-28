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

#[test]
fn vertex_limits_and_allowed_open_edges_and_topology_caps_work() {
    use mw_core::{RuleSeverity, resolve_preset_for_asset};

    // 1. Vertex limits (cube_valid.glb has 24 vertices)
    let cube = load_asset(workspace_root().join("assets/cube_valid.glb")).unwrap();
    let mut preset = ValidationPreset::default();
    preset.geometry.warn_vertices = Some(20);
    preset.geometry.max_vertices = Some(30);
    let warn_rep = validate_asset(&cube, &preset);
    let v_check = warn_rep
        .checks
        .iter()
        .find(|c| c.id == "geometry.vertices")
        .unwrap();
    assert_eq!(v_check.status, CheckStatus::Warn);

    preset.geometry.max_vertices = Some(16);
    let fail_rep = validate_asset(&cube, &preset);
    let v_check_fail = fail_rep
        .checks
        .iter()
        .find(|c| c.id == "geometry.vertices")
        .unwrap();
    assert_eq!(v_check_fail.status, CheckStatus::Fail);

    // 2. require_watertight = false passes open edges cleanly (instead of warning),
    //    while explicit open_edges_severity = Warn still warns.
    let open_box = load_asset(workspace_root().join("assets/open_box_issues.glb")).unwrap();
    let mut allow_open = ValidationPreset::default();
    allow_open.topology.require_watertight = false;
    allow_open.materials.max_materials = 2;
    allow_open.textures.require_base_color = false;
    allow_open.textures.require_normal = false;
    allow_open.textures.require_metallic_roughness = false;
    let pass_rep = validate_asset(&open_box, &allow_open);
    assert_eq!(pass_rep.overall, CheckStatus::Pass, "{pass_rep:#?}");
    let topo = pass_rep
        .checks
        .iter()
        .find(|c| c.id == "topology.watertight")
        .unwrap();
    assert_eq!(topo.status, CheckStatus::Pass);
    assert!(topo.summary.contains("allowed"));

    allow_open.topology.open_edges_severity = Some(RuleSeverity::Warn);
    let warn_open_rep = validate_asset(&open_box, &allow_open);
    assert_eq!(warn_open_rep.overall, CheckStatus::Warn);

    // 3. max_non_manifold_edges and max_degenerate_triangles work independently of require_watertight
    let mut synthetic = open_box.clone();
    synthetic.metrics.topology.non_manifold_edge_count = 5;
    synthetic.metrics.topology.degenerate_triangle_count = 12;
    allow_open.topology.open_edges_severity = None;
    allow_open.topology.max_non_manifold_edges = Some(0);
    allow_open.topology.max_degenerate_triangles = Some(10);
    let topo_cap_rep = validate_asset(&synthetic, &allow_open);
    assert_eq!(topo_cap_rep.overall, CheckStatus::Fail);
    assert_eq!(
        topo_cap_rep
            .checks
            .iter()
            .find(|c| c.id == "topology.non_manifold")
            .unwrap()
            .status,
        CheckStatus::Fail
    );
    assert_eq!(
        topo_cap_rep
            .checks
            .iter()
            .find(|c| c.id == "topology.degenerate_triangles")
            .unwrap()
            .status,
        CheckStatus::Fail
    );

    // 4. Orientation check explicitly notes convention / informational status
    let orient = pass_rep
        .checks
        .iter()
        .find(|c| c.id == "orientation.scale")
        .unwrap();
    assert!(orient.summary.contains("convention:"));
    assert!(orient.detail.as_deref().unwrap().contains("informational"));

    // 5. Unknown key in .meshwatch.toml is rejected with key + file path
    let tmp = std::env::temp_dir().join("meshwatch_unknown_key_test");
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(tmp.join(".git")).unwrap();
    let cfg = tmp.join(".meshwatch.toml");
    std::fs::write(&cfg, "[geometry]\nmax_triangels = 5000\n").unwrap();
    let dummy = tmp.join("asset.glb");
    std::fs::write(&dummy, b"").unwrap();
    let err = resolve_preset_for_asset(&dummy).unwrap_err();
    let msg = err.to_string();
    assert!(msg.contains("max_triangels"), "unexpected error: {msg}");
    assert!(msg.contains(".meshwatch.toml"), "unexpected error: {msg}");
    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn texture_search_roots_resolve_external_ktx2_for_metadata_and_gpu_load() {
    use mw_core::{
        LoadOptions, TexturePixelFormat, ktx2::KTX2_MAGIC, load_asset_with_options,
        resolve_preset_for_asset,
    };

    let tmp = std::env::temp_dir().join("meshwatch_ktx2_roots_test");
    let _ = std::fs::remove_dir_all(&tmp);
    let models_dir = tmp.join("assets/hd/models/species");
    let tex_dir = tmp.join("assets/hd/textures/species");
    std::fs::create_dir_all(tmp.join(".git")).unwrap();
    std::fs::create_dir_all(&models_dir).unwrap();
    std::fs::create_dir_all(&tex_dir).unwrap();

    // Write a valid 8x8 BC7 sRGB KTX2 file (4 blocks * 16 bytes = 64 bytes)
    let mut ktx = vec![0u8; 104];
    ktx[..12].copy_from_slice(&KTX2_MAGIC);
    ktx[12..16].copy_from_slice(&146u32.to_le_bytes()); // VK_FORMAT_BC7_SRGB_BLOCK
    ktx[16..20].copy_from_slice(&1u32.to_le_bytes());
    ktx[20..24].copy_from_slice(&8u32.to_le_bytes());
    ktx[24..28].copy_from_slice(&8u32.to_le_bytes());
    ktx[36..40].copy_from_slice(&1u32.to_le_bytes());
    ktx[40..44].copy_from_slice(&1u32.to_le_bytes());
    ktx[44..48].copy_from_slice(&0u32.to_le_bytes()); // uncompressed
    ktx[80..88].copy_from_slice(&104u64.to_le_bytes());
    ktx[88..96].copy_from_slice(&64u64.to_le_bytes());
    ktx[96..104].copy_from_slice(&64u64.to_le_bytes());
    ktx.extend_from_slice(&[0xAAu8; 64]);
    std::fs::write(tex_dir.join("hero_albedo.ktx2"), &ktx).unwrap();

    // Write minimal glTF referencing textures/species/hero_albedo.ktx2
    let mut bin = Vec::new();
    for p in [[0.0f32, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]] {
        for f in p {
            bin.extend_from_slice(&f.to_le_bytes());
        }
    }
    for i in [0u32, 1, 2] {
        bin.extend_from_slice(&i.to_le_bytes());
    }
    std::fs::write(models_dir.join("hero.bin"), &bin).unwrap();
    let gltf_json = serde_json::json!({
        "asset": { "version": "2.0" },
        "scene": 0,
        "scenes": [{ "nodes": [0] }],
        "nodes": [{ "mesh": 0 }],
        "meshes": [{
            "primitives": [{
                "attributes": { "POSITION": 0 },
                "indices": 1,
                "material": 0
            }]
        }],
        "materials": [{
            "name": "HeroMat",
            "pbrMetallicRoughness": {
                "baseColorTexture": { "index": 0 }
            }
        }],
        "textures": [{ "source": 0 }],
        "images": [{ "uri": "textures/species/hero_albedo.ktx2" }],
        "buffers": [{ "uri": "hero.bin", "byteLength": bin.len() }],
        "bufferViews": [
            { "buffer": 0, "byteOffset": 0, "byteLength": 36 },
            { "buffer": 0, "byteOffset": 36, "byteLength": 12 }
        ],
        "accessors": [
            { "bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3", "min": [0, 0, 0], "max": [1, 1, 0] },
            { "bufferView": 1, "componentType": 5125, "count": 3, "type": "SCALAR" }
        ]
    });
    let gltf_path = models_dir.join("hero.gltf");
    std::fs::write(&gltf_path, serde_json::to_vec_pretty(&gltf_json).unwrap()).unwrap();

    // Configure search_roots with a glob in .meshwatch.toml
    std::fs::write(
        tmp.join(".meshwatch.toml"),
        "[textures]\nsearch_roots = [\"assets/*\"]\nmax_resolution = 4\n",
    )
    .unwrap();

    let resolved = resolve_preset_for_asset(&gltf_path).unwrap();
    let roots = resolved.resolved_texture_roots();
    assert!(!roots.is_empty());

    // Metadata-only load resolves KTX2 header and fails max_resolution=4 (8x8 > 4)
    let meta_asset = load_asset_with_options(
        &gltf_path,
        LoadOptions::metadata_only_with_roots(roots.clone()),
    )
    .unwrap();
    assert!(meta_asset.missing_textures.is_empty());
    assert_eq!(meta_asset.textures.len(), 1);
    assert_eq!(meta_asset.textures[0].width, 8);
    assert_eq!(meta_asset.textures[0].height, 8);
    assert_eq!(
        meta_asset.textures[0].format,
        TexturePixelFormat::Bc7RgbaUnormSrgb
    );
    let rep = validate_asset(&meta_asset, &resolved.preset);
    assert_eq!(
        rep.checks
            .iter()
            .find(|c| c.id == "textures.resolution")
            .unwrap()
            .status,
        CheckStatus::Fail
    );

    // Full GPU load reads mip0 BC7 payload cleanly
    let full_asset =
        load_asset_with_options(&gltf_path, LoadOptions::with_texture_roots(roots)).unwrap();
    assert_eq!(full_asset.textures[0].rgba8.len(), 64);

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn prefer_ktx2_lowers_vram_and_ambiguous_texture_roots_emit_warning() {
    use mw_core::{
        LoadOptions, ProjectConfig, TexturePixelFormat, ktx2::KTX2_MAGIC, load_asset_with_options,
    };

    let tmp = std::env::temp_dir().join("meshwatch_prefer_ktx2_and_ambiguous_test");
    let _ = std::fs::remove_dir_all(&tmp);
    let pack_dir = tmp.join("external_pack/assets/hd/models/species");
    let tex_dir = tmp.join("external_pack/assets/hd/textures/species");
    let extra_root_tex_dir = tmp.join("other_root/textures/species");
    let config_dir = tmp.join("repo_config");
    std::fs::create_dir_all(&pack_dir).unwrap();
    std::fs::create_dir_all(&tex_dir).unwrap();
    std::fs::create_dir_all(&extra_root_tex_dir).unwrap();
    std::fs::create_dir_all(&config_dir).unwrap();

    // Write a valid 16x16 RGBA PNG (uncompressed VRAM ~1365 bytes with mips)
    let mut png_bytes = Vec::new();
    let img = image::RgbaImage::from_pixel(16, 16, image::Rgba([200, 200, 200, 255]));
    img.write_to(
        &mut std::io::Cursor::new(&mut png_bytes),
        image::ImageFormat::Png,
    )
    .unwrap();
    let png_path = tex_dir.join("coat_albedo.png");
    std::fs::write(&png_path, &png_bytes).unwrap();
    // Duplicate PNG in a second root to test ambiguous match warning
    std::fs::write(extra_root_tex_dir.join("coat_albedo.png"), &png_bytes).unwrap();

    // Write a sibling 16x16 BC7 sRGB KTX2 (4x4 blocks = 16 blocks * 16B = 256 bytes, ~4x smaller VRAM)
    let mut ktx = vec![0u8; 104];
    ktx[..12].copy_from_slice(&KTX2_MAGIC);
    ktx[12..16].copy_from_slice(&146u32.to_le_bytes()); // VK_FORMAT_BC7_SRGB_BLOCK
    ktx[16..20].copy_from_slice(&1u32.to_le_bytes());
    ktx[20..24].copy_from_slice(&16u32.to_le_bytes());
    ktx[24..28].copy_from_slice(&16u32.to_le_bytes());
    ktx[36..40].copy_from_slice(&1u32.to_le_bytes());
    ktx[40..44].copy_from_slice(&1u32.to_le_bytes());
    ktx[44..48].copy_from_slice(&0u32.to_le_bytes());
    ktx[80..88].copy_from_slice(&104u64.to_le_bytes());
    ktx[88..96].copy_from_slice(&256u64.to_le_bytes());
    ktx[96..104].copy_from_slice(&256u64.to_le_bytes());
    ktx.extend_from_slice(&[0x55u8; 256]);
    let ktx_path = tex_dir.join("coat_albedo.ktx2");
    std::fs::write(&ktx_path, &ktx).unwrap();

    // Minimal glTF referencing textures/species/coat_albedo.png
    let mut bin = Vec::new();
    for p in [[0.0f32, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]] {
        for f in p {
            bin.extend_from_slice(&f.to_le_bytes());
        }
    }
    for i in [0u32, 1, 2] {
        bin.extend_from_slice(&i.to_le_bytes());
    }
    std::fs::write(pack_dir.join("coat.bin"), &bin).unwrap();
    let gltf_json = serde_json::json!({
        "asset": { "version": "2.0" },
        "scene": 0,
        "scenes": [{ "nodes": [0] }],
        "nodes": [{ "mesh": 0 }],
        "meshes": [{
            "primitives": [{
                "attributes": { "POSITION": 0 },
                "indices": 1,
                "material": 0
            }]
        }],
        "materials": [{
            "name": "CoatMat",
            "pbrMetallicRoughness": {
                "baseColorTexture": { "index": 0 }
            }
        }],
        "textures": [{ "source": 0 }],
        "images": [{ "uri": "textures/species/coat_albedo.png" }],
        "buffers": [{ "uri": "coat.bin", "byteLength": bin.len() }],
        "bufferViews": [
            { "buffer": 0, "byteOffset": 0, "byteLength": 36 },
            { "buffer": 0, "byteOffset": 36, "byteLength": 12 }
        ],
        "accessors": [
            { "bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3", "min": [0, 0, 0], "max": [1, 1, 0] },
            { "bufferView": 1, "componentType": 5125, "count": 3, "type": "SCALAR" }
        ]
    });
    let gltf_path = pack_dir.join("coat.gltf");
    std::fs::write(&gltf_path, serde_json::to_vec_pretty(&gltf_json).unwrap()).unwrap();

    // Without prefer_ktx2: loads PNG as RGBA8 (auto-discovered in ancestor assets/hd without search_roots!)
    let png_asset = load_asset_with_options(
        &gltf_path,
        LoadOptions::metadata_only_with_roots(Vec::new()),
    )
    .unwrap();
    assert_eq!(png_asset.textures.len(), 1);
    assert_eq!(png_asset.textures[0].format, TexturePixelFormat::Rgba8);
    assert_eq!(
        png_asset.textures[0].source_path.as_deref(),
        Some(png_path.as_path())
    );
    assert!(png_asset.ambiguous_textures.is_empty());

    // With prefer_ktx2 = true: swaps to sibling .ktx2 and reduces texture VRAM estimate by ~4x
    let ktx_asset = load_asset_with_options(
        &gltf_path,
        LoadOptions::metadata_only_with_roots(Vec::new()).with_prefer_ktx2(true),
    )
    .unwrap();
    assert_eq!(
        ktx_asset.textures[0].format,
        TexturePixelFormat::Bc7RgbaUnormSrgb
    );
    assert_eq!(
        ktx_asset.textures[0].source_path.as_deref(),
        Some(ktx_path.as_path())
    );
    assert!(
        ktx_asset.metrics.vram.texture_bytes < png_asset.metrics.vram.texture_bytes / 3,
        "expected KTX2 BC7 VRAM ({}) to be much smaller than RGBA8 PNG VRAM ({})",
        ktx_asset.metrics.vram.texture_bytes,
        png_asset.metrics.vram.texture_bytes
    );

    // Adding an extra search root containing another copy triggers textures.ambiguous WARN
    let amb_asset = load_asset_with_options(
        &gltf_path,
        LoadOptions::metadata_only_with_roots(vec![tmp.join("other_root")]),
    )
    .unwrap();
    assert_eq!(amb_asset.ambiguous_textures.len(), 1);
    let rep = validate_asset(&amb_asset, &ValidationPreset::default());
    let amb_check = rep
        .checks
        .iter()
        .find(|c| c.id == "textures.ambiguous")
        .expect("textures.ambiguous check present");
    assert_eq!(amb_check.status, CheckStatus::Warn);

    // ProjectConfig::from_file placed OUTSIDE the pack still matches **/assets/hd/models/species/**
    let cfg_path = config_dir.join(".meshwatch.toml");
    std::fs::write(
        &cfg_path,
        r#"
name = "Outer Base"
[textures]
prefer_ktx2 = false

[[overrides]]
glob = "**/assets/hd/models/species/**"
name = "HD Species"
[overrides.textures]
prefer_ktx2 = true
max_resolution = 4096
"#,
    )
    .unwrap();
    let cfg = ProjectConfig::from_file(&cfg_path).unwrap();
    let resolved = cfg.resolve_for_asset(&gltf_path);
    assert_eq!(resolved.preset.name, "HD Species");
    assert_eq!(
        resolved.matched_override(),
        Some("**/assets/hd/models/species/**")
    );
    assert!(resolved.preset.textures.prefer_ktx2);

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn missing_textures_rule_is_separate_and_embedded_uncompressed_warns_with_bc_savings() {
    use mw_core::{
        AssetMetrics, BoundingBox, LoadedAsset, MaterialInfo, MemoryFootprint, PivotMetrics,
        TextureData, TexturePixelFormat, TextureUsage, TopologyStats, build_fix_plan,
    };

    // Synthetic asset with 1 missing external URI and 1 large embedded 2048x2048 RGBA8 PNG (21.3 MB VRAM -> 5.3 MB BC7)
    let asset = LoadedAsset {
        name: "embedded_heavy.glb".to_string(),
        path: None,
        primitives: Vec::new(),
        materials: vec![MaterialInfo {
            index: Some(0),
            name: "Mat".to_string(),
            base_color_factor: [1.0; 4],
            metallic_factor: 0.0,
            roughness_factor: 1.0,
            emissive_factor: [0.0; 3],
            double_sided: false,
            base_color_texture: Some(0),
            normal_texture: None,
            metallic_roughness_texture: None,
            occlusion_texture: None,
            emissive_texture: None,
        }],
        textures: vec![TextureData {
            index: 0,
            name: Some("albedo_2k.png".to_string()),
            width: 2048,
            height: 2048,
            format: TexturePixelFormat::Rgba8,
            rgba8: Vec::new(),
            usages: vec![TextureUsage::BaseColor],
            is_external: false,
            source_path: None,
        }],
        external_buffers: Vec::new(),
        missing_textures: vec!["textures/missing_norm.png".to_string()],
        ambiguous_textures: Vec::new(),
        animation: None,
        metrics: AssetMetrics {
            vertex_count: 24,
            triangle_count: 12,
            primitive_count: 1,
            material_count: 1,
            texture_count: 1,
            max_texture_width: 2048,
            max_texture_height: 2048,
            bounds: BoundingBox {
                min: glam::Vec3::new(-0.5, 0.0, -0.5),
                max: glam::Vec3::new(0.5, 1.0, 0.5),
            },
            topology: TopologyStats::default(),
            vram: MemoryFootprint {
                geometry_bytes: 1024,
                texture_bytes: 22_369_621,
                total_vram_bytes: 22_370_645,
            },
            pivot: PivotMetrics::default(),
            animation_count: 0,
            joint_count: 0,
        },
    };

    let preset = ValidationPreset::default();
    let report = validate_asset(&asset, &preset);

    // textures.missing is its own rule, separate from textures.pbr_maps
    let missing_chk = report
        .checks
        .iter()
        .find(|c| c.id == "textures.missing")
        .expect("textures.missing emitted");
    assert_eq!(missing_chk.status, CheckStatus::Warn);
    assert!(missing_chk.summary.contains("1 unresolved"));

    let pbr_chk = report
        .checks
        .iter()
        .find(|c| c.id == "textures.pbr_maps")
        .expect("textures.pbr_maps emitted");
    assert!(pbr_chk.summary.contains("Missing PBR maps: Normal"));
    assert!(!pbr_chk.summary.contains("unresolved"));

    // Large 2K embedded RGBA8 triggers textures.embedded_uncompressed WARN with BC7/BC5 savings
    let emb_chk = report
        .checks
        .iter()
        .find(|c| c.id == "textures.embedded_uncompressed")
        .expect("textures.embedded_uncompressed emitted");
    assert_eq!(emb_chk.status, CheckStatus::Warn);
    assert!(emb_chk.summary.contains("BC7/BC5"));
    assert!(emb_chk.summary.contains("saving"));

    // Disabling warn_embedded_uncompressed_mb = 0.0 suppresses the warning
    let mut disabled = preset.clone();
    disabled.textures.warn_embedded_uncompressed_mb = 0.0;
    let rep_disabled = validate_asset(&asset, &disabled);
    assert!(
        !rep_disabled
            .checks
            .iter()
            .any(|c| c.id == "textures.embedded_uncompressed")
    );

    // Fix plan emits actionable items for missing files, missing PBR maps, and native BC7/BC5 transcoding
    let fixes = build_fix_plan(&asset, &report, &preset);
    assert!(fixes.iter().any(|f| f.rule == "textures.missing"));
    let emb_fix = fixes
        .iter()
        .find(|f| f.rule == "textures.embedded_uncompressed")
        .expect("embedded fix action");
    let cmd = emb_fix.command_hint.as_deref().expect("ktx command hint");
    assert!(
        cmd.contains("ktx transcode --target bc7"),
        "expected native BC7 transcode step, got: {cmd}"
    );
    assert!(
        emb_fix.detail.contains("UASTC") && emb_fix.detail.contains("transcoding"),
        "expected UASTC transcoding caveat, got: {}",
        emb_fix.detail
    );
}
