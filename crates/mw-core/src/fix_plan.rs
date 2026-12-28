use crate::asset::{LoadedAsset, TexturePixelFormat, TextureUsage, format_bytes};
use crate::preset::ValidationPreset;
use crate::validator::{CheckStatus, ValidationReport, embedded_uncompressed_texture_vram};
use serde::{Deserialize, Serialize};

/// A deterministic, actionable remediation step derived from validation findings so humans
/// or AI coding/DCC agents can fix failing or warning checks directly.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FixAction {
    pub rule: String,
    pub severity: CheckStatus,
    pub title: String,
    pub detail: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command_hint: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dcc_hint: Option<String>,
}

/// Builds a prioritized list of concrete remediation actions for any `FAIL` or `WARN` checks
/// in `report` (failures first, then warnings).
pub fn build_fix_plan(
    asset: &LoadedAsset,
    report: &ValidationReport,
    preset: &ValidationPreset,
) -> Vec<FixAction> {
    let mut actions = Vec::new();
    let m = &asset.metrics;

    for check in &report.checks {
        if check.status == CheckStatus::Pass {
            continue;
        }
        match check.id.as_str() {
            "geometry.triangles" => {
                let ratio =
                    (preset.geometry.max_triangles as f32) / (m.triangle_count.max(1) as f32);
                actions.push(FixAction {
                    rule: check.id.clone(),
                    severity: check.status,
                    title: format!(
                        "Reduce triangle count from {} to <= {}",
                        m.triangle_count, preset.geometry.max_triangles
                    ),
                    detail: format!(
                        "Current mesh exceeds triangle budget by {} tris (target decimation ratio {:.2}).",
                        m.triangle_count.saturating_sub(preset.geometry.max_triangles),
                        ratio.clamp(0.01, 0.99)
                    ),
                    command_hint: None,
                    dcc_hint: Some(format!(
                        "Blender: add Decimate modifier (Collapse, ratio {:.2}) and apply before exporting GLB.",
                        ratio.clamp(0.05, 0.95)
                    )),
                });
            }
            "geometry.vertices" => {
                let target = preset
                    .geometry
                    .max_vertices
                    .or(preset.geometry.warn_vertices)
                    .unwrap_or(0);
                actions.push(FixAction {
                    rule: check.id.clone(),
                    severity: check.status,
                    title: format!(
                        "Reduce vertex count from {} to <= {target}",
                        m.vertex_count
                    ),
                    detail: format!(
                        "{} rendered vertices ({} spatially welded) — split UVs or sharp edges increase vertex duplication.",
                        m.vertex_count, m.topology.welded_vertex_count
                    ),
                    command_hint: None,
                    dcc_hint: Some(
                        "Blender: reduce UV island seams, smooth normals where hard edges aren't needed, or decimate geometry."
                            .to_string(),
                    ),
                });
            }
            "topology.watertight" => {
                actions.push(FixAction {
                    rule: check.id.clone(),
                    severity: check.status,
                    title: format!("Close {} open boundary edge(s)", m.topology.open_edge_count),
                    detail: "Mesh has boundary edges belonging to only one triangle. If open edges are intentional (hair, cloth, thin panels), set `require_watertight = false` in `.meshwatch.toml`.".to_string(),
                    command_hint: Some("meshwatch-cli check <path> --allow-open-edges".to_string()),
                    dcc_hint: Some(
                        "Blender: Edit Mode -> Select All by Trait -> Non Manifold (Boundaries), then Merge by Distance (0.0001m) or Fill Holes."
                            .to_string(),
                    ),
                });
            }
            "topology.non_manifold" => {
                actions.push(FixAction {
                    rule: check.id.clone(),
                    severity: check.status,
                    title: format!(
                        "Fix {} non-manifold edge(s)",
                        m.topology.non_manifold_edge_count
                    ),
                    detail: "Edges shared by 3+ triangles or interior faces cause shading, culling, and collision artifacts.".to_string(),
                    command_hint: None,
                    dcc_hint: Some(
                        "Blender: Edit Mode -> Select All by Trait -> Non Manifold (Multiple Faces / Interior Faces) and remove interior faces or duplicate overlapping geometry."
                            .to_string(),
                    ),
                });
            }
            "topology.degenerate_triangles" => {
                actions.push(FixAction {
                    rule: check.id.clone(),
                    severity: check.status,
                    title: format!(
                        "Remove {} degenerate/collapsed triangle(s)",
                        m.topology.degenerate_triangle_count
                    ),
                    detail: "Zero-area or collapsed triangles waste vertex shading and produce NaN tangents/normals.".to_string(),
                    command_hint: None,
                    dcc_hint: Some(
                        "Blender: Edit Mode -> Mesh -> Clean Up -> Degenerate Dissolve (distance 0.0001m) and Delete Loose."
                            .to_string(),
                    ),
                });
            }
            "materials.count" => {
                actions.push(FixAction {
                    rule: check.id.clone(),
                    severity: check.status,
                    title: format!(
                        "Consolidate {} material slots to <= {}",
                        m.material_count, preset.materials.max_materials
                    ),
                    detail: "Each material slot adds a GPU draw call and pipeline/bind-group switch.".to_string(),
                    command_hint: None,
                    dcc_hint: Some(
                        "Combine materials onto a shared texture atlas or bake multi-material surfaces into one PBR material."
                            .to_string(),
                    ),
                });
            }
            "textures.resolution" => {
                let limit = preset.textures.max_resolution;
                let oversized: Vec<String> = asset
                    .textures
                    .iter()
                    .filter(|t| t.width > limit || t.height > limit)
                    .map(|t| {
                        format!(
                            "{} ({}x{})",
                            t.name.as_deref().unwrap_or("unnamed"),
                            t.width,
                            t.height
                        )
                    })
                    .collect();
                actions.push(FixAction {
                    rule: check.id.clone(),
                    severity: check.status,
                    title: format!("Downscale oversized texture(s) to <= {limit}x{limit}"),
                    detail: format!("Oversized: {}", oversized.join(", ")),
                    command_hint: None,
                    dcc_hint: Some(format!(
                        "Resize listed textures to at most {limit}x{limit} px (or adjust `[textures] max_resolution` in `.meshwatch.toml` for HD overrides)."
                    )),
                });
            }
            "textures.missing" => {
                actions.push(FixAction {
                    rule: check.id.clone(),
                    severity: check.status,
                    title: format!(
                        "Resolve {} missing external texture file(s)",
                        asset.missing_textures.len()
                    ),
                    detail: format!("Missing URIs: {}", asset.missing_textures.join(", ")),
                    command_hint: Some(
                        "meshwatch-cli check <path> --texture-root <dir>".to_string(),
                    ),
                    dcc_hint: Some(
                        "Verify relative texture paths exist next to the asset (or under an ancestor pack root), or configure `search_roots` inside a matching `[[overrides]]` block in `.meshwatch.toml`."
                            .to_string(),
                    ),
                });
            }
            "textures.pbr_maps" => {
                actions.push(FixAction {
                    rule: check.id.clone(),
                    severity: check.status,
                    title: check.summary.clone(),
                    detail: check.detail.clone().unwrap_or_default(),
                    command_hint: None,
                    dcc_hint: Some(
                        "Bind the missing PBR texture slot(s) in the glTF material, or disable the requirement under `[textures]` in `.meshwatch.toml` if intentional."
                            .to_string(),
                    ),
                });
            }
            "textures.ambiguous" => {
                actions.push(FixAction {
                    rule: check.id.clone(),
                    severity: check.status,
                    title: "Disambiguate duplicate external texture matches".to_string(),
                    detail: check.detail.clone().unwrap_or_default(),
                    command_hint: None,
                    dcc_hint: Some(
                        "Avoid setting `[textures] search_roots` at the top level of `.meshwatch.toml`; move `search_roots` into specific `[[overrides]]` blocks (note: ancestor pack dirs like `assets/hd` are discovered automatically)."
                            .to_string(),
                    ),
                });
            }
            "textures.embedded_uncompressed" => {
                let (count, rgba_bytes, bc_bytes) = embedded_uncompressed_texture_vram(asset);
                let has_normal = asset.textures.iter().any(|t| {
                    !t.is_external
                        && t.format == TexturePixelFormat::Rgba8
                        && t.usages.contains(&TextureUsage::Normal)
                });
                let ktx_hint = if has_normal {
                    "toktx --t2 --genmipmap --encode uastc --normal_mode tmp_nrm.ktx2 <in_nrm.png> && ktx transcode --target bc5 tmp_nrm.ktx2 <out_nrm_bc5.ktx2>  # sRGB albedo -> BC7: toktx --t2 --genmipmap --encode uastc --assign_oetf srgb tmp.ktx2 <in.png> && ktx transcode --target bc7 tmp.ktx2 <out_bc7.ktx2>"
                } else {
                    "toktx --t2 --genmipmap --encode uastc --assign_oetf srgb tmp.ktx2 <in.png> && ktx transcode --target bc7 tmp.ktx2 <out_bc7.ktx2>"
                };
                actions.push(FixAction {
                    rule: check.id.clone(),
                    severity: check.status,
                    title: format!(
                        "Compress {count} embedded PNG/JPG texture(s) to KTX2 (BC7/BC5)"
                    ),
                    detail: format!(
                        "Reduces texture VRAM from {} to {} (saving {}). Note: `toktx --encode uastc` outputs Basis Universal UASTC which requires transcoding (`ktx transcode --target bc7` / `--target bc5`) for engines that load only native GPU BC7/BC5 blocks.",
                        format_bytes(rgba_bytes),
                        format_bytes(bc_bytes),
                        format_bytes(rgba_bytes.saturating_sub(bc_bytes))
                    ),
                    command_hint: Some(ktx_hint.to_string()),
                    dcc_hint: Some(
                        "Export external native BC7 (color/ORM) and BC5 (normal) KTX2 textures (transcode UASTC via `ktx transcode --target bc7|bc5` if your engine does not transcode UASTC at runtime), then enable `[textures] prefer_ktx2 = true`."
                            .to_string(),
                    ),
                });
            }
            "orientation.scale" => {
                let floor = m.pivot.floor_offset_y;
                actions.push(FixAction {
                    rule: check.id.clone(),
                    severity: check.status,
                    title: "Fix asset scale or floor/pivot placement".to_string(),
                    detail: check.summary.clone(),
                    command_hint: None,
                    dcc_hint: Some(format!(
                        "Blender: Apply Scale (Ctrl+A -> Scale) in meters (1 unit = 1m) and shift mesh Z/Y so lowest point rests at Y=0 (current floor offset {:+.3}m).",
                        floor
                    )),
                });
            }
            _ => {
                actions.push(FixAction {
                    rule: check.id.clone(),
                    severity: check.status,
                    title: check.label.clone(),
                    detail: check.summary.clone(),
                    command_hint: None,
                    dcc_hint: None,
                });
            }
        }
    }

    // Sort FAIL actions before WARN actions while preserving deterministic rule order
    actions.sort_by_key(|a| std::cmp::Reverse(a.severity));
    actions
}
