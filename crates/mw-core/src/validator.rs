use crate::asset::LoadedAsset;
use crate::preset::ValidationPreset;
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
    let checks = vec![
        check_triangles(asset, preset),
        check_topology(asset, preset),
        check_materials(asset, preset),
        check_texture_resolution(asset, preset),
        check_pbr_maps(asset, preset),
        check_orientation_and_scale(asset, preset),
    ];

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

fn check_topology(asset: &LoadedAsset, preset: &ValidationPreset) -> CheckResult {
    let topo = if (preset.topology.weld_epsilon_meters - 1e-4).abs() > f32::EPSILON {
        analyze_topology(&asset.primitives, preset.topology.weld_epsilon_meters)
    } else {
        asset.metrics.topology.clone()
    };

    let (status, summary) = if topo.open_edge_count > 0 {
        let status = if preset.topology.require_watertight {
            CheckStatus::Fail
        } else {
            CheckStatus::Warn
        };
        (
            status,
            format!("{} open boundary edge(s) detected", topo.open_edge_count),
        )
    } else if topo.non_manifold_edge_count > 0 {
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

    let (status, summary) = if !asset.missing_textures.is_empty() {
        let status = if preset.textures.fail_on_missing_maps {
            CheckStatus::Fail
        } else {
            CheckStatus::Warn
        };
        (
            status,
            format!(
                "{} unresolved external texture URI(s)",
                asset.missing_textures.len()
            ),
        )
    } else if missing.is_empty() {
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

    let mut detail = format!(
        "Base Color: {}, Normal: {}, Metallic-Roughness: {}",
        if has_base_color { "yes" } else { "no" },
        if has_normal { "yes" } else { "no" },
        if has_mr { "yes" } else { "no" }
    );
    if !asset.missing_textures.is_empty() {
        detail.push_str(&format!(
            "; unresolved: {}",
            asset.missing_textures.join(", ")
        ));
    }

    CheckResult {
        id: "textures.pbr_maps".to_string(),
        label: "PBR Texture Maps".to_string(),
        status,
        summary,
        detail: Some(detail),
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
                "{:.2} x {:.2} x {:.2} m ({}-up, {} front)",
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
        "Bounds min ({:.2}, {:.2}, {:.2}) to max ({:.2}, {:.2}, {:.2}) m (min dim {:.3} m); Floor Y: {:+.3} m ({floor_note}), XZ origin offset: ({:+.2}, {:+.2}) m",
        bounds.min.x,
        bounds.min.y,
        bounds.min.z,
        bounds.max.x,
        bounds.max.y,
        bounds.max.z,
        min_dim,
        pivot.floor_offset_y,
        pivot.origin_offset_xz[0],
        pivot.origin_offset_xz[1]
    ));

    CheckResult {
        id: "orientation.scale".to_string(),
        label: "Units & Scale".to_string(),
        status,
        summary,
        detail,
    }
}
