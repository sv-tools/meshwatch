use mw_core::{
    MeshPrimitive, Vertex, analyze_topology, format_bytes, load_asset, load_asset_from_bytes,
};
use serde_json::json;
use std::path::PathBuf;

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf()
}

fn make_vertex(pos: [f32; 3]) -> Vertex {
    Vertex {
        position: pos,
        normal: [0.0, 1.0, 0.0],
        tangent: [1.0, 0.0, 0.0, 1.0],
        uv: [0.0, 0.0],
    }
}

#[test]
fn vram_and_pivot_metrics_are_computed_for_cube_fixture() {
    let asset =
        load_asset(workspace_root().join("assets/cube_valid.glb")).expect("load cube_valid.glb");

    // 24 verts * 48 bytes + 36 indices * 4 bytes = 1152 + 144 = 1296 bytes
    assert_eq!(asset.metrics.vram.geometry_bytes, 24 * 48 + 36 * 4);
    // 3 textures of 64x64 RGBA8: each base = 16384, + 16384/3 (5461) = 21845 -> * 3 = 65535
    let expected_tex: u64 = 3 * (64 * 64 * 4 + (64 * 64 * 4) / 3);
    assert_eq!(asset.metrics.vram.texture_bytes, expected_tex);
    assert_eq!(
        asset.metrics.vram.total_vram_bytes,
        asset.metrics.vram.geometry_bytes + expected_tex
    );

    assert!(format_bytes(512).ends_with(" B"));
    assert!(format_bytes(2048).ends_with(" KB"));
    assert!(format_bytes(3 * 1024 * 1024).ends_with(" MB"));

    // Pivot metrics match bounding box
    assert!((asset.metrics.pivot.floor_offset_y - asset.metrics.bounds.min.y).abs() < 1e-6);
    let center = asset.metrics.bounds.center();
    assert!((asset.metrics.pivot.origin_offset_xz[0] - center.x).abs() < 1e-6);
    assert!((asset.metrics.pivot.origin_offset_xz[1] - center.z).abs() < 1e-6);
    assert_eq!(asset.metrics.animation_count, 0);
    assert!(asset.animation.is_none());
}

#[test]
fn topology_emits_non_manifold_edge_segments() {
    // 3 triangles sharing the edge (0,0,0) -> (1,0,0)
    let prim = MeshPrimitive {
        name: "fin".to_string(),
        vertices: vec![
            make_vertex([0.0, 0.0, 0.0]),
            make_vertex([1.0, 0.0, 0.0]),
            make_vertex([0.5, 1.0, 0.0]),
            make_vertex([0.5, 0.0, 1.0]),
            make_vertex([0.5, -1.0, 0.0]),
        ],
        indices: vec![0, 1, 2, 0, 1, 3, 0, 1, 4],
        material_index: None,
    };

    let stats = analyze_topology(&[prim], 1e-4);
    assert_eq!(stats.triangle_count, 3);
    assert_eq!(stats.non_manifold_edge_count, 1);
    assert_eq!(stats.non_manifold_edge_segments.len(), 1);
    assert_eq!(stats.open_edge_count, 6);
    assert_eq!(stats.open_edge_segments.len(), 6);

    let (a, b) = stats.non_manifold_edge_segments[0];
    let endpoints = [a, b];
    assert!(endpoints.contains(&[0.0, 0.0, 0.0]));
    assert!(endpoints.contains(&[1.0, 0.0, 0.0]));
}

/// Builds a minimal synthetic GLB 2.0 with a single triangle animated along +X from 0 to 2m over 1s.
fn build_synthetic_animated_glb() -> Vec<u8> {
    let mut bin = Vec::<u8>::new();
    let mut push_floats = |vals: &[f32]| -> (usize, usize) {
        while !bin.len().is_multiple_of(4) {
            bin.push(0);
        }
        let offset = bin.len();
        for &v in vals {
            bin.extend_from_slice(&v.to_le_bytes());
        }
        (offset, vals.len() * 4)
    };

    // Triangle positions (3 verts)
    let (pos_off, pos_len) = push_floats(&[
        0.0, 0.0, 0.0, // v0
        1.0, 0.0, 0.0, // v1
        0.0, 1.0, 0.0, // v2
    ]);
    // Keyframe times [0.0, 1.0]
    let (time_off, time_len) = push_floats(&[0.0, 1.0]);
    // Translation values: [0,0,0] -> [2,0,0]
    let (trans_off, trans_len) = push_floats(&[0.0, 0.0, 0.0, 2.0, 0.0, 0.0]);
    // Step scale values: [1,1,1] -> [2,2,2]
    let (scale_off, scale_len) = push_floats(&[1.0, 1.0, 1.0, 2.0, 2.0, 2.0]);

    while !bin.len().is_multiple_of(4) {
        bin.push(0);
    }

    let root = json!({
        "asset": { "version": "2.0" },
        "scene": 0,
        "scenes": [{ "nodes": [0] }],
        "nodes": [{
            "name": "Mover",
            "mesh": 0,
            "translation": [0.0, 0.0, 0.0]
        }],
        "meshes": [{
            "name": "TriMesh",
            "primitives": [{
                "attributes": { "POSITION": 0 }
            }]
        }],
        "animations": [{
            "name": "SlideX",
            "samplers": [
                { "input": 1, "output": 2, "interpolation": "LINEAR" },
                { "input": 1, "output": 3, "interpolation": "STEP" }
            ],
            "channels": [
                { "sampler": 0, "target": { "node": 0, "path": "translation" } },
                { "sampler": 1, "target": { "node": 0, "path": "scale" } }
            ]
        }],
        "buffers": [{ "byteLength": bin.len() }],
        "bufferViews": [
            { "buffer": 0, "byteOffset": pos_off, "byteLength": pos_len, "target": 34962 },
            { "buffer": 0, "byteOffset": time_off, "byteLength": time_len },
            { "buffer": 0, "byteOffset": trans_off, "byteLength": trans_len },
            { "buffer": 0, "byteOffset": scale_off, "byteLength": scale_len }
        ],
        "accessors": [
            {
                "bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3",
                "min": [0.0, 0.0, 0.0], "max": [1.0, 1.0, 0.0]
            },
            {
                "bufferView": 1, "componentType": 5126, "count": 2, "type": "SCALAR",
                "min": [0.0], "max": [1.0]
            },
            {
                "bufferView": 2, "componentType": 5126, "count": 2, "type": "VEC3"
            },
            {
                "bufferView": 3, "componentType": 5126, "count": 2, "type": "VEC3"
            }
        ]
    });

    let mut json_bytes = serde_json::to_vec(&root).expect("serialize gltf json");
    while !json_bytes.len().is_multiple_of(4) {
        json_bytes.push(b' ');
    }

    let total_len = 12 + 8 + json_bytes.len() + 8 + bin.len();
    let mut glb = Vec::with_capacity(total_len);
    glb.extend_from_slice(&0x46546C67u32.to_le_bytes());
    glb.extend_from_slice(&2u32.to_le_bytes());
    glb.extend_from_slice(&(total_len as u32).to_le_bytes());
    glb.extend_from_slice(&(json_bytes.len() as u32).to_le_bytes());
    glb.extend_from_slice(&0x4E4F534Au32.to_le_bytes());
    glb.extend_from_slice(&json_bytes);
    glb.extend_from_slice(&(bin.len() as u32).to_le_bytes());
    glb.extend_from_slice(&0x004E4942u32.to_le_bytes());
    glb.extend_from_slice(&bin);
    glb
}

#[test]
fn synthetic_animated_glb_parses_and_evaluates_keyframes() {
    let glb = build_synthetic_animated_glb();
    let asset = load_asset_from_bytes("animated_tri.glb", &glb).expect("load animated glb");

    assert_eq!(asset.metrics.animation_count, 1);
    let anim = asset.animation.as_ref().expect("animation data present");
    assert_eq!(anim.clips.len(), 1);
    assert_eq!(anim.clips[0].name, "SlideX");
    assert!((anim.clips[0].duration - 1.0).abs() < 1e-6);

    // At t = 0.5: linear translation = [1.0, 0, 0], step scale still = [1, 1, 1]
    let verts_half = anim.compute_animated_vertices(0, 0.5, &asset.primitives);
    assert_eq!(verts_half.len(), 1);
    assert!((verts_half[0][0].position[0] - 1.0).abs() < 1e-5);
    assert!((verts_half[0][1].position[0] - 2.0).abs() < 1e-5);
    assert!((verts_half[0][2].position[1] - 1.0).abs() < 1e-5);

    // At t = 1.0: linear translation = [2.0, 0, 0], step scale = [2, 2, 2]
    let verts_end = anim.compute_animated_vertices(0, 1.0, &asset.primitives);
    assert!((verts_end[0][0].position[0] - 2.0).abs() < 1e-5);
    assert!((verts_end[0][1].position[0] - 4.0).abs() < 1e-5);
    assert!((verts_end[0][2].position[1] - 2.0).abs() < 1e-5);
}
