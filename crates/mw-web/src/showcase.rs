use glam::{Vec2, Vec3};
use mw_core::{
    AssetMetrics, BoundingBox, LoadedAsset, MaterialInfo, MemoryFootprint, MeshPrimitive,
    PivotMetrics, TextureData, TexturePixelFormat, TextureUsage, Vertex, analyze_topology,
    load_asset_from_bytes,
};
use std::f32::consts::{PI, TAU};

pub const SAMPLE_CUBE_VALID: &[u8] = include_bytes!("../../../assets/cube_valid.glb");
pub const SAMPLE_OPEN_BOX_ISSUES: &[u8] = include_bytes!("../../../assets/open_box_issues.glb");

/// Loads one of the built-in public showcase samples by ID.
pub fn load_builtin_sample(id: &str) -> Result<LoadedAsset, String> {
    match id {
        "calibrator" | "pbr_calibrator" | "default" => Ok(build_pbr_calibrator_asset()),
        "cube_valid" => load_asset_from_bytes("cube_valid.glb", SAMPLE_CUBE_VALID)
            .map_err(|e| format!("failed to load cube_valid.glb: {e}")),
        "open_box_issues" => load_asset_from_bytes("open_box_issues.glb", SAMPLE_OPEN_BOX_ISSUES)
            .map_err(|e| format!("failed to load open_box_issues.glb: {e}")),
        other => Err(format!(
            "unknown sample '{other}' (expected: calibrator, cube_valid, open_box_issues)"
        )),
    }
}

/// Generates a clean, watertight PBR calibration orb + pedestal asset with procedural
/// BaseColor, Normal, ORM (AO/Roughness/Metallic), and Emissive textures so visitors can
/// immediately inspect every shading channel, UV density, wireframe, and validation check.
pub fn build_pbr_calibrator_asset() -> LoadedAsset {
    let mut vertices = Vec::new();
    let mut indices = Vec::new();

    // 1. Watertight closed UV-sphere (elevated on a grounded pedestal, resting cleanly at Y=0)
    // Lower pedestal: watertight closed cylinder from y=0.0 to y=0.22, radius 0.62 -> 0.50
    push_watertight_frustum(
        &mut vertices,
        &mut indices,
        0.0,
        0.22,
        0.62,
        0.50,
        32,
        0.0,
        0.25,
    );

    // 2. Main PBR orb centered at y=0.92, radius=0.68 (watertight closed sphere)
    push_watertight_sphere(
        &mut vertices,
        &mut indices,
        Vec3::new(0.0, 0.92, 0.0),
        0.68,
        36,
        24,
        0.25,
        0.82,
    );

    // 3. Equatorial accent torus ring around the orb (watertight closed torus)
    push_watertight_torus(
        &mut vertices,
        &mut indices,
        Vec3::new(0.0, 0.92, 0.0),
        0.86,
        0.075,
        40,
        14,
        0.82,
        1.0,
    );

    let (base_tex, norm_tex, orm_tex, emit_tex) = build_procedural_pbr_textures(256);

    let prim = MeshPrimitive {
        name: "pbr_calibrator".to_string(),
        material_index: Some(0),
        vertices,
        indices,
    };

    let mut bounds = BoundingBox::empty();
    for v in &prim.vertices {
        bounds.expand(Vec3::from_array(v.position));
    }

    let primitives = vec![prim];
    let topology = analyze_topology(&primitives, 1e-4);
    let vertex_count = primitives[0].vertices.len();
    let triangle_count = primitives[0].indices.len() / 3;

    let textures = vec![base_tex, norm_tex, orm_tex, emit_tex];
    let geometry_bytes = (vertex_count * std::mem::size_of::<Vertex>()) as u64
        + (primitives[0].indices.len() * std::mem::size_of::<u32>()) as u64;
    let texture_bytes: u64 = textures
        .iter()
        .map(|t| ((t.width as u64 * t.height as u64 * 4) * 4) / 3)
        .sum();
    let vram = MemoryFootprint {
        geometry_bytes,
        texture_bytes,
        total_vram_bytes: geometry_bytes + texture_bytes,
    };

    let center = bounds.center();
    let pivot = PivotMetrics {
        floor_offset_y: bounds.min.y,
        origin_offset_xz: [center.x, center.z],
        origin_distance_xz: (center.x * center.x + center.z * center.z).sqrt(),
    };

    let materials = vec![MaterialInfo {
        index: Some(0),
        name: "CalibratorPBR".to_string(),
        base_color_factor: [1.0, 1.0, 1.0, 1.0],
        metallic_factor: 1.0,
        roughness_factor: 1.0,
        emissive_factor: [1.0, 1.0, 1.0],
        double_sided: false,
        base_color_texture: Some(0),
        normal_texture: Some(1),
        metallic_roughness_texture: Some(2),
        occlusion_texture: Some(2),
        emissive_texture: Some(3),
    }];

    LoadedAsset {
        name: "pbr_calibrator.glb".to_string(),
        path: None,
        primitives,
        materials,
        textures,
        external_buffers: Vec::new(),
        missing_textures: Vec::new(),
        ambiguous_textures: Vec::new(),
        animation: None,
        metrics: AssetMetrics {
            vertex_count,
            triangle_count,
            primitive_count: 1,
            material_count: 1,
            texture_count: 4,
            max_texture_width: 256,
            max_texture_height: 256,
            bounds,
            topology,
            vram,
            pivot,
            animation_count: 0,
            joint_count: 0,
        },
    }
}

#[allow(clippy::too_many_arguments)]
fn push_watertight_sphere(
    vertices: &mut Vec<Vertex>,
    indices: &mut Vec<u32>,
    center: Vec3,
    radius: f32,
    seg_u: usize,
    seg_v: usize,
    v_min: f32,
    v_max: f32,
) {
    let base = vertices.len() as u32;
    for iv in 0..=seg_v {
        let fv = iv as f32 / seg_v as f32;
        let phi = fv * PI;
        let sin_p = phi.sin();
        let cos_p = phi.cos();
        let v_uv = v_min + fv * (v_max - v_min);

        for iu in 0..=seg_u {
            let fu = iu as f32 / seg_u as f32;
            let theta = fu * TAU;
            let sin_t = theta.sin();
            let cos_t = theta.cos();

            let n = Vec3::new(sin_p * cos_t, cos_p, sin_p * sin_t).normalize();
            let p = center + n * radius;
            let t = Vec3::new(-sin_t, 0.0, cos_t).normalize_or(Vec3::X);

            vertices.push(Vertex {
                position: p.to_array(),
                normal: n.to_array(),
                tangent: [t.x, t.y, t.z, 1.0],
                uv: [fu, v_uv],
            });
        }
    }

    let stride = (seg_u + 1) as u32;
    for iv in 0..seg_v {
        for iu in 0..seg_u {
            let a = base + (iv as u32) * stride + (iu as u32);
            let b = a + 1;
            let c = a + stride;
            let d = c + 1;
            // Skip zero-area pole triangles so degenerate_triangle_count == 0
            if iv > 0 {
                indices.extend_from_slice(&[a, b, c]);
            }
            if iv + 1 < seg_v {
                indices.extend_from_slice(&[b, d, c]);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn push_watertight_torus(
    vertices: &mut Vec<Vertex>,
    indices: &mut Vec<u32>,
    center: Vec3,
    major_r: f32,
    minor_r: f32,
    seg_major: usize,
    seg_minor: usize,
    v_min: f32,
    v_max: f32,
) {
    let base = vertices.len() as u32;
    let tilt = 0.28_f32;
    let rot = glam::Quat::from_rotation_z(tilt);

    for im in 0..=seg_minor {
        let fm = im as f32 / seg_minor as f32;
        let phi = fm * TAU;
        let cos_p = phi.cos();
        let sin_p = phi.sin();
        let v_uv = v_min + fm * (v_max - v_min);

        for i_maj in 0..=seg_major {
            let f_maj = i_maj as f32 / seg_major as f32;
            let theta = f_maj * TAU;
            let cos_t = theta.cos();
            let sin_t = theta.sin();

            let r = major_r + minor_r * cos_p;
            let local_p = Vec3::new(r * cos_t, minor_r * sin_p, r * sin_t);
            let local_n = Vec3::new(cos_p * cos_t, sin_p, cos_p * sin_t).normalize();
            let local_t = Vec3::new(-sin_t, 0.0, cos_t).normalize();

            let p = center + rot * local_p;
            let n = (rot * local_n).normalize();
            let t = (rot * local_t).normalize();

            vertices.push(Vertex {
                position: p.to_array(),
                normal: n.to_array(),
                tangent: [t.x, t.y, t.z, 1.0],
                uv: [f_maj, v_uv],
            });
        }
    }

    let stride = (seg_major + 1) as u32;
    for im in 0..seg_minor {
        for i_maj in 0..seg_major {
            let a = base + (im as u32) * stride + (i_maj as u32);
            let b = a + 1;
            let c = a + stride;
            let d = c + 1;
            indices.extend_from_slice(&[a, c, b, b, c, d]);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn push_watertight_frustum(
    vertices: &mut Vec<Vertex>,
    indices: &mut Vec<u32>,
    y0: f32,
    y1: f32,
    r0: f32,
    r1: f32,
    segs: usize,
    v_min: f32,
    v_max: f32,
) {
    let slope_y = (r0 - r1) / (y1 - y0).max(1e-4);
    let side_base = vertices.len() as u32;
    for i in 0..=segs {
        let fu = i as f32 / segs as f32;
        let theta = fu * TAU;
        let (sin_t, cos_t) = theta.sin_cos();
        let n = Vec3::new(cos_t, slope_y, sin_t).normalize();
        let t = Vec3::new(-sin_t, 0.0, cos_t).normalize();

        vertices.push(Vertex {
            position: [r0 * cos_t, y0, r0 * sin_t],
            normal: n.to_array(),
            tangent: [t.x, t.y, t.z, 1.0],
            uv: [fu, v_min],
        });
        vertices.push(Vertex {
            position: [r1 * cos_t, y1, r1 * sin_t],
            normal: n.to_array(),
            tangent: [t.x, t.y, t.z, 1.0],
            uv: [fu, v_max],
        });
    }

    for i in 0..segs {
        let a = side_base + (i as u32) * 2;
        let b = a + 1;
        let c = a + 2;
        let d = a + 3;
        indices.extend_from_slice(&[a, b, c, c, b, d]);
    }

    // Bottom cap (y0, normal -Y)
    let bot_center = vertices.len() as u32;
    vertices.push(Vertex {
        position: [0.0, y0, 0.0],
        normal: [0.0, -1.0, 0.0],
        tangent: [1.0, 0.0, 0.0, 1.0],
        uv: [0.5, v_min],
    });
    let bot_ring = vertices.len() as u32;
    for i in 0..segs {
        let fu = i as f32 / segs as f32;
        let (sin_t, cos_t) = (fu * TAU).sin_cos();
        vertices.push(Vertex {
            position: [r0 * cos_t, y0, r0 * sin_t],
            normal: [0.0, -1.0, 0.0],
            tangent: [1.0, 0.0, 0.0, 1.0],
            uv: [
                0.5 + 0.4 * cos_t,
                v_min + (v_max - v_min) * (0.5 + 0.4 * sin_t),
            ],
        });
    }
    for i in 0..segs {
        let next = (i + 1) % segs;
        indices.extend_from_slice(&[bot_center, bot_ring + (i as u32), bot_ring + (next as u32)]);
    }

    // Top cap (y1, normal +Y)
    let top_center = vertices.len() as u32;
    vertices.push(Vertex {
        position: [0.0, y1, 0.0],
        normal: [0.0, 1.0, 0.0],
        tangent: [1.0, 0.0, 0.0, 1.0],
        uv: [0.5, v_max],
    });
    let top_ring = vertices.len() as u32;
    for i in 0..segs {
        let fu = i as f32 / segs as f32;
        let (sin_t, cos_t) = (fu * TAU).sin_cos();
        vertices.push(Vertex {
            position: [r1 * cos_t, y1, r1 * sin_t],
            normal: [0.0, 1.0, 0.0],
            tangent: [1.0, 0.0, 0.0, 1.0],
            uv: [
                0.5 + 0.4 * cos_t,
                v_min + (v_max - v_min) * (0.5 + 0.4 * sin_t),
            ],
        });
    }
    for i in 0..segs {
        let next = (i + 1) % segs;
        indices.extend_from_slice(&[top_center, top_ring + (next as u32), top_ring + (i as u32)]);
    }
}

fn build_procedural_pbr_textures(
    size: u32,
) -> (TextureData, TextureData, TextureData, TextureData) {
    let n = (size * size * 4) as usize;
    let mut base = vec![255u8; n];
    let mut norm = vec![255u8; n];
    let mut orm = vec![255u8; n];
    let mut emit = vec![255u8; n];

    for y in 0..size {
        let v = (y as f32 + 0.5) / size as f32;
        for x in 0..size {
            let u = (x as f32 + 0.5) / size as f32;
            let idx = ((y * size + x) * 4) as usize;

            // Band layout matches UV regions:
            // v < 0.25: dark brushed titanium pedestal
            // 0.25 <= v < 0.82: orb with horizontal metallic/roughness calibration bands & panel seams
            // v >= 0.82: orbital ring with glowing cyan emissive stripe
            let (albedo, metallic, roughness, ao, emissive, nx, ny) = if v < 0.25 {
                let brush = ((u * 64.0).sin() * 0.5 + 0.5) * 0.06;
                let seam = if (v - 0.125).abs() < 0.008 { 1.0 } else { 0.0 };
                let col = Vec3::new(0.18, 0.21, 0.26) + Vec3::splat(brush - seam * 0.07);
                (
                    col,
                    0.85_f32,
                    (0.32 + brush).clamp(0.15, 0.6),
                    1.0 - seam * 0.45,
                    Vec3::ZERO,
                    0.0_f32,
                    if (v - 0.125).abs() < 0.015 {
                        (v - 0.125).signum() * 0.45
                    } else {
                        0.0
                    },
                )
            } else if v < 0.82 {
                let orb_v = (v - 0.25) / 0.57;
                // Panel grid on sphere
                let panel_u = (u * 8.0).fract();
                let panel_v = (orb_v * 4.0).fract();
                let seam_u = panel_u < 0.03 || panel_u > 0.97;
                let seam_v = panel_v < 0.035 || panel_v > 0.965;
                let seam = if seam_u || seam_v { 1.0 } else { 0.0 };

                // Equatorial energy ring groove on the sphere
                let eq_dist = (orb_v - 0.5).abs();
                let eq_glow = if eq_dist < 0.032 {
                    (1.0 - eq_dist / 0.032).powf(1.5)
                } else {
                    0.0
                };

                // Rich slate-blue + gold-bronze accent bands showing PBR contrast
                let band_col = if orb_v < 0.36 {
                    Vec3::new(0.24, 0.50, 0.84) // anodized cobalt
                } else if orb_v < 0.64 {
                    Vec3::new(0.84, 0.64, 0.30) // brushed brass/gold
                } else {
                    Vec3::new(0.86, 0.88, 0.92) // satin ceramic
                };

                let met = if orb_v < 0.36 {
                    0.82
                } else if orb_v < 0.64 {
                    0.95
                } else {
                    0.08
                };
                // Smooth roughness gradient across U so specular response varies visibly
                let rough = (0.14 + 0.58 * (u * PI).sin().abs()).clamp(0.10, 0.78);
                let occ = (1.0_f32 - seam * 0.45).clamp(0.35, 1.0);

                // Subtle beveled normal bump along panel borders
                let dnx = if panel_u < 0.045 {
                    -0.42
                } else if panel_u > 0.955 {
                    0.42
                } else {
                    0.0
                };
                let dny = if panel_v < 0.05 {
                    -0.42
                } else if panel_v > 0.95 {
                    0.42
                } else {
                    0.0
                };

                let em = Vec3::new(0.18, 0.86, 1.0) * (eq_glow * 2.2);
                (
                    band_col * (1.0 - seam * 0.28),
                    met,
                    rough,
                    occ,
                    em,
                    dnx,
                    dny,
                )
            } else {
                let ring_v = (v - 0.82) / 0.18;
                let stripe = ((ring_v - 0.5).abs() < 0.14) && ((u * 12.0).fract() < 0.72);
                let col = if stripe {
                    Vec3::new(0.25, 0.92, 1.0)
                } else {
                    Vec3::new(0.16, 0.19, 0.25)
                };
                let em = if stripe {
                    Vec3::new(0.22, 0.88, 1.0) * 1.65
                } else {
                    Vec3::ZERO
                };
                (col, 0.9, 0.24, 1.0, em, 0.0, 0.0)
            };

            let srgb = Vec3::new(
                albedo.x.clamp(0.0, 1.0).powf(1.0 / 2.2),
                albedo.y.clamp(0.0, 1.0).powf(1.0 / 2.2),
                albedo.z.clamp(0.0, 1.0).powf(1.0 / 2.2),
            );
            base[idx] = (srgb.x * 255.0).round() as u8;
            base[idx + 1] = (srgb.y * 255.0).round() as u8;
            base[idx + 2] = (srgb.z * 255.0).round() as u8;
            base[idx + 3] = 255;

            let nvec = Vec3::new(nx, ny, (1.0 - nx * nx - ny * ny).max(0.01).sqrt()).normalize();
            norm[idx] = ((nvec.x * 0.5 + 0.5) * 255.0).round() as u8;
            norm[idx + 1] = ((nvec.y * 0.5 + 0.5) * 255.0).round() as u8;
            norm[idx + 2] = ((nvec.z * 0.5 + 0.5) * 255.0).round() as u8;
            norm[idx + 3] = 255;

            orm[idx] = (ao.clamp(0.0, 1.0) * 255.0).round() as u8;
            orm[idx + 1] = (roughness.clamp(0.0, 1.0) * 255.0).round() as u8;
            orm[idx + 2] = (metallic.clamp(0.0, 1.0) * 255.0).round() as u8;
            orm[idx + 3] = 255;

            let em_srgb = Vec2::new(0.0, 0.0);
            let _ = em_srgb;
            emit[idx] = (emissive.x.clamp(0.0, 1.0).powf(1.0 / 2.2) * 255.0).round() as u8;
            emit[idx + 1] = (emissive.y.clamp(0.0, 1.0).powf(1.0 / 2.2) * 255.0).round() as u8;
            emit[idx + 2] = (emissive.z.clamp(0.0, 1.0).powf(1.0 / 2.2) * 255.0).round() as u8;
            emit[idx + 3] = 255;
        }
    }

    (
        TextureData {
            index: 0,
            name: Some("calibrator_albedo.png".to_string()),
            width: size,
            height: size,
            format: TexturePixelFormat::Rgba8,
            rgba8: base,
            usages: vec![TextureUsage::BaseColor],
            is_external: false,
            source_path: None,
        },
        TextureData {
            index: 1,
            name: Some("calibrator_normal.png".to_string()),
            width: size,
            height: size,
            format: TexturePixelFormat::Rgba8,
            rgba8: norm,
            usages: vec![TextureUsage::Normal],
            is_external: false,
            source_path: None,
        },
        TextureData {
            index: 2,
            name: Some("calibrator_orm.png".to_string()),
            width: size,
            height: size,
            format: TexturePixelFormat::Rgba8,
            rgba8: orm,
            usages: vec![TextureUsage::MetallicRoughness, TextureUsage::Occlusion],
            is_external: false,
            source_path: None,
        },
        TextureData {
            index: 3,
            name: Some("calibrator_emissive.png".to_string()),
            width: size,
            height: size,
            format: TexturePixelFormat::Rgba8,
            rgba8: emit,
            usages: vec![TextureUsage::Emissive],
            is_external: false,
            source_path: None,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use mw_core::{CheckStatus, ValidationPreset, validate_asset};

    #[test]
    fn procedural_calibrator_is_watertight_and_passes_default_validation() {
        let asset = build_pbr_calibrator_asset();
        assert_eq!(asset.metrics.topology.open_edge_count, 0);
        assert_eq!(asset.metrics.topology.non_manifold_edge_count, 0);
        assert_eq!(asset.metrics.topology.degenerate_triangle_count, 0);
        assert!(asset.metrics.triangle_count > 1000);
        let report = validate_asset(&asset, &ValidationPreset::default());
        assert_eq!(report.overall, CheckStatus::Pass, "report: {report:?}");
    }

    #[test]
    fn builtin_samples_load_cleanly() {
        let cube = load_builtin_sample("cube_valid").unwrap();
        assert_eq!(cube.metrics.triangle_count, 12);
        let open_box = load_builtin_sample("open_box_issues").unwrap();
        assert!(open_box.metrics.topology.open_edge_count > 0);
    }
}
