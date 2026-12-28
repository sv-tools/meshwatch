use crate::asset::{LoadedAsset, TexturePixelFormat, TextureUsage, TopologyStats, format_bytes};
use crate::preset::{RuleSeverity, ValidationPreset};
use crate::topology::analyze_topology;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CheckStatus {
    Pass,
    Warn,
    Fail,
}

impl CheckStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Pass => "PASS",
            Self::Warn => "WARN",
            Self::Fail => "FAIL",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CheckResult {
    pub id: String,
    pub label: String,
    pub status: CheckStatus,
    pub summary: String,
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ValidationReport {
    pub asset_name: String,
    pub preset_name: String,
    pub overall: CheckStatus,
    pub checks: Vec<CheckResult>,
}

impl ValidationReport {
    pub fn passed(&self) -> bool {
        self.overall != CheckStatus::Fail
    }
}

/// Validates a loaded asset against a validation preset.
pub fn validate_asset(asset: &LoadedAsset, preset: &ValidationPreset) -> ValidationReport {
    let mut checks = Vec::with_capacity(9);
    checks.push(check_triangles(asset, preset));
    if preset.geometry.max_vertices.is_some() || preset.geometry.warn_vertices.is_some() {
        checks.push(check_vertices(asset, preset));
    }

    let topo = if (preset.topology.weld_epsilon_meters - 1e-4).abs() > f32::EPSILON {
        analyze_topology(&asset.primitives, preset.topology.weld_epsilon_meters)
    } else {
        asset.metrics.topology.clone()
    };
    checks.push(check_topology(&topo, preset));
    if let Some(limit) = preset.topology.max_non_manifold_edges {
        checks.push(check_non_manifold_edges(&topo, limit));
    }
    if let Some(limit) = preset.topology.max_degenerate_triangles {
        checks.push(check_degenerate_triangles(&topo, limit));
    }

    checks.push(check_materials(asset, preset));
    checks.push(check_texture_resolution(asset, preset));
    checks.push(check_pbr_maps(asset, preset));
    if !asset.missing_textures.is_empty() {
        checks.push(check_missing_textures(asset, preset));
    }
    if !asset.ambiguous_textures.is_empty() {
        checks.push(check_ambiguous_textures(asset));
    }
    if let Some(check) = check_embedded_uncompressed_textures(asset, preset) {
        checks.push(check);
    }
    checks.push(check_orientation_and_scale(asset, preset));

    let overall = checks
        .iter()
        .map(|c| c.status)
        .max()
        .unwrap_or(CheckStatus::Pass);

    ValidationReport {
        asset_name: asset.name.clone(),
        preset_name: preset.name.clone(),
        overall,
        checks,
    }
}

fn check_triangles(asset: &LoadedAsset, preset: &ValidationPreset) -> CheckResult {
    let tris = asset.metrics.triangle_count;
    let warn = preset.geometry.warn_triangles;
    let max = preset.geometry.max_triangles;

    let (status, summary) = if tris > max {
        (
            CheckStatus::Fail,
            format!("{tris} tris exceeds hard budget ({max})"),
        )
    } else if tris > warn {
        (
            CheckStatus::Warn,
            format!("{tris} tris exceeds soft warning ({warn}), hard limit {max}"),
        )
    } else {
        (CheckStatus::Pass, format!("{tris} / {max} tris"))
    };

    CheckResult {
        id: "geometry.triangles".to_string(),
        label: "Triangle Budget".to_string(),
        status,
        summary,
        detail: Some(format!(
            "{} vertices across {} primitive(s)",
            asset.metrics.vertex_count, asset.metrics.primitive_count
        )),
    }
}

fn check_vertices(asset: &LoadedAsset, preset: &ValidationPreset) -> CheckResult {
    let verts = asset.metrics.vertex_count;
    let max = preset.geometry.max_vertices;
    let warn = preset.geometry.warn_vertices;

    let (status, summary) = match (warn, max) {
        (_, Some(m)) if verts > m => (
            CheckStatus::Fail,
            format!("{verts} verts exceeds hard budget ({m})"),
        ),
        (Some(w), Some(m)) if verts > w => (
            CheckStatus::Warn,
            format!("{verts} verts exceeds soft warning ({w}), hard limit {m}"),
        ),
        (Some(w), None) if verts > w => (
            CheckStatus::Warn,
            format!("{verts} verts exceeds soft warning ({w})"),
        ),
        (_, Some(m)) => (CheckStatus::Pass, format!("{verts} / {m} verts")),
        (Some(w), None) => (CheckStatus::Pass, format!("{verts} verts (warn > {w})")),
        (None, None) => (CheckStatus::Pass, format!("{verts} verts")),
    };

    CheckResult {
        id: "geometry.vertices".to_string(),
        label: "Vertex Budget".to_string(),
        status,
        summary,
        detail: Some(format!(
            "{} spatially welded vertices across {} primitive(s)",
            asset.metrics.topology.welded_vertex_count, asset.metrics.primitive_count
        )),
    }
}

fn check_topology(topo: &TopologyStats, preset: &ValidationPreset) -> CheckResult {
    let open_sev = preset.topology.effective_open_edges_severity();
    let dedicated_nm_check = preset.topology.max_non_manifold_edges.is_some();

    let (status, summary) = if topo.open_edge_count > 0 {
        match open_sev {
            RuleSeverity::Fail => (
                CheckStatus::Fail,
                format!("{} open boundary edge(s) detected", topo.open_edge_count),
            ),
            RuleSeverity::Warn => (
                CheckStatus::Warn,
                format!("{} open boundary edge(s) detected", topo.open_edge_count),
            ),
            RuleSeverity::Off => {
                if !dedicated_nm_check && topo.non_manifold_edge_count > 0 {
                    (
                        CheckStatus::Warn,
                        format!(
                            "{} open edge(s) (allowed), {} non-manifold edge(s)",
                            topo.open_edge_count, topo.non_manifold_edge_count
                        ),
                    )
                } else {
                    (
                        CheckStatus::Pass,
                        format!("{} open boundary edge(s) (allowed)", topo.open_edge_count),
                    )
                }
            }
        }
    } else if !dedicated_nm_check && topo.non_manifold_edge_count > 0 {
        (
            CheckStatus::Warn,
            format!(
                "0 open edges, {} non-manifold edge(s)",
                topo.non_manifold_edge_count
            ),
        )
    } else {
        (
            CheckStatus::Pass,
            "Watertight manifold (0 open edges)".to_string(),
        )
    };

    let detail = Some(format!(
        "{} welded vertices, {} unique edges, {} non-manifold, {} degenerate tris",
        topo.welded_vertex_count,
        topo.unique_edge_count,
        topo.non_manifold_edge_count,
        topo.degenerate_triangle_count
    ));

    CheckResult {
        id: "topology.watertight".to_string(),
        label: "Watertight Manifold".to_string(),
        status,
        summary,
        detail,
    }
}

fn check_non_manifold_edges(topo: &TopologyStats, limit: usize) -> CheckResult {
    let count = topo.non_manifold_edge_count;
    let (status, summary) = if count > limit {
        (
            CheckStatus::Fail,
            format!("{count} non-manifold edge(s) exceed limit ({limit})"),
        )
    } else {
        (
            CheckStatus::Pass,
            format!("{count} / {limit} non-manifold edge(s)"),
        )
    };

    CheckResult {
        id: "topology.non_manifold".to_string(),
        label: "Non-Manifold Edges".to_string(),
        status,
        summary,
        detail: Some(format!(
            "{} unique edges analyzed across {} welded vertices",
            topo.unique_edge_count, topo.welded_vertex_count
        )),
    }
}

fn check_degenerate_triangles(topo: &TopologyStats, limit: usize) -> CheckResult {
    let count = topo.degenerate_triangle_count;
    let (status, summary) = if count > limit {
        (
            CheckStatus::Fail,
            format!("{count} degenerate triangle(s) exceed limit ({limit})"),
        )
    } else {
        (
            CheckStatus::Pass,
            format!("{count} / {limit} degenerate triangle(s)"),
        )
    };

    CheckResult {
        id: "topology.degenerate_triangles".to_string(),
        label: "Degenerate Triangles".to_string(),
        status,
        summary,
        detail: Some(format!("{} total triangles analyzed", topo.triangle_count)),
    }
}

fn check_materials(asset: &LoadedAsset, preset: &ValidationPreset) -> CheckResult {
    let count = asset.metrics.material_count;
    let max = preset.materials.max_materials;

    let (status, summary) = if count > max {
        let status = if preset.materials.fail_on_excess {
            CheckStatus::Fail
        } else {
            CheckStatus::Warn
        };
        (
            status,
            format!("{count} material slot(s) exceeds budget ({max})"),
        )
    } else {
        (
            CheckStatus::Pass,
            format!("{count} / {max} material slot(s)"),
        )
    };

    let detail = if asset.materials.is_empty() {
        Some("Using implicit glTF default material".to_string())
    } else {
        let names: Vec<&str> = asset.materials.iter().map(|m| m.name.as_str()).collect();
        Some(format!("Materials: {}", names.join(", ")))
    };

    CheckResult {
        id: "materials.count".to_string(),
        label: "Material Slots".to_string(),
        status,
        summary,
        detail,
    }
}

fn check_texture_resolution(asset: &LoadedAsset, preset: &ValidationPreset) -> CheckResult {
    let limit = preset.textures.max_resolution;
    let oversized: Vec<String> = asset
        .textures
        .iter()
        .filter(|t| t.width > limit || t.height > limit)
        .map(|t| {
            let name = t.name.as_deref().unwrap_or("unnamed");
            format!("#{} ({name}): {}x{}", t.index, t.width, t.height)
        })
        .collect();

    if !oversized.is_empty() {
        return CheckResult {
            id: "textures.resolution".to_string(),
            label: "Texture Resolution".to_string(),
            status: CheckStatus::Fail,
            summary: format!("{} texture(s) exceed {limit}x{limit}", oversized.len()),
            detail: Some(oversized.join("; ")),
        };
    }

    let summary = if asset.textures.is_empty() {
        format!("0 embedded textures (limit {limit}x{limit})")
    } else {
        format!(
            "{} texture(s), max {}x{} (limit {limit}x{limit})",
            asset.textures.len(),
            asset.metrics.max_texture_width,
            asset.metrics.max_texture_height
        )
    };

    CheckResult {
        id: "textures.resolution".to_string(),
        label: "Texture Resolution".to_string(),
        status: CheckStatus::Pass,
        summary,
        detail: None,
    }
}

fn check_pbr_maps(asset: &LoadedAsset, preset: &ValidationPreset) -> CheckResult {
    let has_base_color = asset
        .materials
        .iter()
        .any(|m| m.base_color_texture.is_some());
    let has_normal = asset.materials.iter().any(|m| m.normal_texture.is_some());
    let has_mr = asset
        .materials
        .iter()
        .any(|m| m.metallic_roughness_texture.is_some());

    let mut missing = Vec::new();
    if preset.textures.require_base_color && !has_base_color {
        missing.push("Base Color");
    }
    if preset.textures.require_normal && !has_normal {
        missing.push("Normal");
    }
    if preset.textures.require_metallic_roughness && !has_mr {
        missing.push("Metallic-Roughness");
    }

    let (status, summary) = if missing.is_empty() {
        (
            CheckStatus::Pass,
            "All required PBR maps present".to_string(),
        )
    } else {
        let status = if preset.textures.fail_on_missing_maps {
            CheckStatus::Fail
        } else {
            CheckStatus::Warn
        };
        (status, format!("Missing PBR maps: {}", missing.join(", ")))
    };

    let detail = format!(
        "Base Color: {}, Normal: {}, Metallic-Roughness: {}",
        if has_base_color { "yes" } else { "no" },
        if has_normal { "yes" } else { "no" },
        if has_mr { "yes" } else { "no" }
    );

    CheckResult {
        id: "textures.pbr_maps".to_string(),
        label: "PBR Texture Maps".to_string(),
        status,
        summary,
        detail: Some(detail),
    }
}

fn check_missing_textures(asset: &LoadedAsset, preset: &ValidationPreset) -> CheckResult {
    let status = if preset.textures.fail_on_missing_maps {
        CheckStatus::Fail
    } else {
        CheckStatus::Warn
    };
    CheckResult {
        id: "textures.missing".to_string(),
        label: "Missing Texture Files".to_string(),
        status,
        summary: format!(
            "{} unresolved external texture URI(s)",
            asset.missing_textures.len()
        ),
        detail: Some(asset.missing_textures.join(", ")),
    }
}

/// Computes `(count, rgba8_vram_bytes, bc7_bc5_vram_bytes)` across all embedded uncompressed
/// (PNG/JPG RGBA8) textures in `asset`, including 1.33x mipmap chain overhead.
pub fn embedded_uncompressed_texture_vram(asset: &LoadedAsset) -> (usize, u64, u64) {
    let mut count = 0usize;
    let mut rgba_bytes = 0u64;
    let mut bc_bytes = 0u64;
    for tex in &asset.textures {
        if !tex.is_external && tex.format == TexturePixelFormat::Rgba8 {
            count += 1;
            let base_rgba = (tex.width as u64) * (tex.height as u64) * 4;
            rgba_bytes += base_rgba + base_rgba / 3;
            // BC7 (color/ORM/emissive) and BC5 (normal) are both 16 bytes per 4x4 block (1 B/px)
            let bw = (tex.width as u64).div_ceil(4).max(1);
            let bh = (tex.height as u64).div_ceil(4).max(1);
            let base_bc = bw * bh * 16;
            bc_bytes += base_bc + base_bc / 3;
        }
    }
    (count, rgba_bytes, bc_bytes)
}

fn check_embedded_uncompressed_textures(
    asset: &LoadedAsset,
    preset: &ValidationPreset,
) -> Option<CheckResult> {
    let limit_mb = preset.textures.warn_embedded_uncompressed_mb;
    if limit_mb <= 0.0 {
        return None;
    }
    let threshold_bytes = (limit_mb as f64 * 1024.0 * 1024.0).round() as u64;
    let (count, rgba_bytes, bc_bytes) = embedded_uncompressed_texture_vram(asset);
    if count == 0 || rgba_bytes <= threshold_bytes {
        return None;
    }
    let savings = rgba_bytes.saturating_sub(bc_bytes);
    let per_tex: Vec<String> = asset
        .textures
        .iter()
        .filter(|t| !t.is_external && t.format == TexturePixelFormat::Rgba8)
        .map(|t| {
            let base_rgba = (t.width as u64) * (t.height as u64) * 4;
            let r_vram = base_rgba + base_rgba / 3;
            let bw = (t.width as u64).div_ceil(4).max(1);
            let bh = (t.height as u64).div_ceil(4).max(1);
            let base_bc = bw * bh * 16;
            let b_vram = base_bc + base_bc / 3;
            let target_fmt = if t.usages.contains(&TextureUsage::Normal) {
                "BC5"
            } else {
                "BC7"
            };
            format!(
                "#{} {} ({}x{}): {} -> {} ({target_fmt})",
                t.index,
                t.name.as_deref().unwrap_or("unnamed"),
                t.width,
                t.height,
                format_bytes(r_vram),
                format_bytes(b_vram)
            )
        })
        .collect();

    Some(CheckResult {
        id: "textures.embedded_uncompressed".to_string(),
        label: "Embedded Textures".to_string(),
        status: CheckStatus::Warn,
        summary: format!(
            "{count} embedded uncompressed texture(s) use {} VRAM ({} as BC7/BC5, saving {})",
            format_bytes(rgba_bytes),
            format_bytes(bc_bytes),
            format_bytes(savings)
        ),
        detail: Some(per_tex.join("; ")),
    })
}

fn check_ambiguous_textures(asset: &LoadedAsset) -> CheckResult {
    let count = asset.ambiguous_textures.len();
    let details: Vec<String> = asset
        .ambiguous_textures
        .iter()
        .map(|a| {
            let alts: Vec<String> = a
                .alternatives
                .iter()
                .map(|p| p.display().to_string())
                .collect();
            format!(
                "{} -> {} (also found: {})",
                a.uri,
                a.selected.display(),
                alts.join(", ")
            )
        })
        .collect();

    CheckResult {
        id: "textures.ambiguous".to_string(),
        label: "Ambiguous Textures".to_string(),
        status: CheckStatus::Warn,
        summary: format!("{count} external texture URI(s) matched multiple files"),
        detail: Some(details.join("; ")),
    }
}

fn check_orientation_and_scale(asset: &LoadedAsset, preset: &ValidationPreset) -> CheckResult {
    let bounds = asset.metrics.bounds;
    if !bounds.is_valid() {
        return CheckResult {
            id: "orientation.scale".to_string(),
            label: "Units & Scale".to_string(),
            status: CheckStatus::Fail,
            summary: "Invalid or empty bounding box".to_string(),
            detail: None,
        };
    }

    let size = bounds.size();
    let max_dim = size.max_element();
    let min_dim = size.min_element();
    let rules = &preset.orientation;

    let (status, summary) = if max_dim > rules.max_dimension_meters {
        (
            CheckStatus::Warn,
            format!(
                "{:.2} x {:.2} x {:.2} m exceeds {:.1} m (check cm/mm export scale)",
                size.x, size.y, size.z, rules.max_dimension_meters
            ),
        )
    } else if max_dim < rules.min_dimension_meters {
        (
            CheckStatus::Warn,
            format!(
                "{:.4} x {:.4} x {:.4} m is smaller than {:.3} m",
                size.x, size.y, size.z, rules.min_dimension_meters
            ),
        )
    } else {
        (
            CheckStatus::Pass,
            format!(
                "{:.2} x {:.2} x {:.2} m (convention: {}-up, {} front — visual check)",
                size.x, size.y, size.z, rules.expected_up, rules.expected_front
            ),
        )
    };

    let pivot = asset.metrics.pivot;
    let floor_note = if pivot.floor_offset_y.abs() <= 0.01 {
        "grounded"
    } else if pivot.floor_offset_y > 0.0 {
        "above Y=0"
    } else {
        "below Y=0"
    };

    let detail = Some(format!(
        "Bounds min ({:.2}, {:.2}, {:.2}) to max ({:.2}, {:.2}, {:.2}) m (min dim {:.3} m); Floor Y: {:+.3} m ({floor_note}), XZ origin offset: ({:+.2}, {:+.2}) m; orientation ({}-up, {} front) is informational only",
        bounds.min.x,
        bounds.min.y,
        bounds.min.z,
        bounds.max.x,
        bounds.max.y,
        bounds.max.z,
        min_dim,
        pivot.floor_offset_y,
        pivot.origin_offset_xz[0],
        pivot.origin_offset_xz[1],
        rules.expected_up,
        rules.expected_front
    ));

    CheckResult {
        id: "orientation.scale".to_string(),
        label: "Units & Scale".to_string(),
        status,
        summary,
        detail,
    }
}
