use crate::config::{ProjectConfig, ProjectConfigCache, ResolvedPreset};
use crate::loader::{LoadOptions, load_asset_with_options};
use crate::validator::{CheckStatus, ValidationReport, validate_asset};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

#[cfg(not(target_arch = "wasm32"))]
use rayon::prelude::*;

/// Compact snapshot of a single validated asset used for pack/file diffing.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AssetSnapshot {
    pub key: String,
    pub path: PathBuf,
    pub status: CheckStatus,
    pub triangles: usize,
    pub vertices: usize,
    pub materials: usize,
    pub max_texture_dim: u32,
    pub open_edges: usize,
    pub non_manifold_edges: usize,
    pub degenerate_triangles: usize,
    pub vram_bytes: u64,
    pub failed_rules: Vec<String>,
    pub warned_rules: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PackTotals {
    pub assets: usize,
    pub passed: usize,
    pub warned: usize,
    pub failed: usize,
    pub triangles: u64,
    pub vertices: u64,
    pub vram_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuleChange {
    pub asset: String,
    pub rule: String,
    pub kind: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MetricDelta {
    pub asset: String,
    pub old_value: u64,
    pub new_value: u64,
    pub delta: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelDiff {
    pub key: String,
    pub change: String,
    pub old_status: Option<CheckStatus>,
    pub new_status: Option<CheckStatus>,
    pub triangle_delta: i64,
    pub vertex_delta: i64,
    pub vram_delta: i64,
    pub new_failures: Vec<String>,
    pub fixed_failures: Vec<String>,
    pub new_warnings: Vec<String>,
    pub fixed_warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiffReport {
    pub old_root: PathBuf,
    pub new_root: PathBuf,
    pub old_totals: PackTotals,
    pub new_totals: PackTotals,
    pub added_count: usize,
    pub removed_count: usize,
    pub changed_count: usize,
    pub unchanged_count: usize,
    pub added: Vec<String>,
    pub removed: Vec<String>,
    pub new_failures: Vec<RuleChange>,
    pub fixed_failures: Vec<RuleChange>,
    pub new_warnings: Vec<RuleChange>,
    pub fixed_warnings: Vec<RuleChange>,
    pub top_triangle_deltas: Vec<MetricDelta>,
    pub top_vram_deltas: Vec<MetricDelta>,
    pub models: Vec<ModelDiff>,
}

impl DiffReport {
    pub fn has_regressions(&self) -> bool {
        !self.new_failures.is_empty()
    }
}

/// Evaluates and compares two `.glb`/`.gltf` files or two asset pack directories.
pub fn diff_paths(
    old_root: &Path,
    new_root: &Path,
    explicit_config: Option<&ProjectConfig>,
    cli_texture_roots: &[PathBuf],
    cli_prefer_ktx2: bool,
    top: usize,
) -> Result<DiffReport, String> {
    if !old_root.exists() {
        return Err(format!("old path does not exist: {}", old_root.display()));
    }
    if !new_root.exists() {
        return Err(format!("new path does not exist: {}", new_root.display()));
    }

    let old_snaps = scan_and_validate(
        old_root,
        explicit_config,
        cli_texture_roots,
        cli_prefer_ktx2,
    )?;
    let new_snaps = scan_and_validate(
        new_root,
        explicit_config,
        cli_texture_roots,
        cli_prefer_ktx2,
    )?;

    Ok(compute_diff(
        old_root.to_path_buf(),
        new_root.to_path_buf(),
        &old_snaps,
        &new_snaps,
        top,
    ))
}

fn scan_and_validate(
    root: &Path,
    explicit_config: Option<&ProjectConfig>,
    cli_texture_roots: &[PathBuf],
    cli_prefer_ktx2: bool,
) -> Result<Vec<AssetSnapshot>, String> {
    let entries: Vec<(String, PathBuf)> = if root.is_dir() {
        let mut files = Vec::new();
        collect_gltf_recursive(root, &mut files)?;
        files.sort();
        files
            .into_iter()
            .map(|p| {
                let rel = p
                    .strip_prefix(root)
                    .unwrap_or(&p)
                    .to_string_lossy()
                    .replace('\\', "/");
                (rel, p)
            })
            .collect()
    } else {
        let key = root
            .file_name()
            .and_then(|s| s.to_str())
            .map(str::to_string)
            .unwrap_or_else(|| root.display().to_string());
        vec![(key, root.to_path_buf())]
    };

    let mut config_cache = ProjectConfigCache::default();
    let jobs: Vec<(String, PathBuf, Result<ResolvedPreset, String>)> = entries
        .into_iter()
        .map(|(key, file)| {
            let resolved = match explicit_config {
                Some(cfg) => Ok(cfg.resolve_for_asset(&file)),
                None => config_cache.resolve_for_asset(&file).map_err(|e| {
                    format!("failed to load .meshwatch.toml for {}: {e}", file.display())
                }),
            };
            (key, file, resolved)
        })
        .collect();

    let eval_one = |(key, file, resolved): (String, PathBuf, Result<ResolvedPreset, String>)| {
        let resolved = match resolved {
            Ok(r) => r,
            Err(err) => {
                return AssetSnapshot {
                    key,
                    path: file,
                    status: CheckStatus::Fail,
                    triangles: 0,
                    vertices: 0,
                    materials: 0,
                    max_texture_dim: 0,
                    open_edges: 0,
                    non_manifold_edges: 0,
                    degenerate_triangles: 0,
                    vram_bytes: 0,
                    failed_rules: vec!["asset.load".to_string()],
                    warned_rules: Vec::new(),
                    error: Some(err),
                };
            }
        };

        let mut roots = resolved.resolved_texture_roots();
        for r in cli_texture_roots {
            if !roots.contains(r) {
                roots.push(r.clone());
            }
        }
        let prefer_ktx2 = cli_prefer_ktx2 || resolved.preset.textures.prefer_ktx2;
        let opts = LoadOptions::metadata_only_with_roots(roots).with_prefer_ktx2(prefer_ktx2);

        match load_asset_with_options(&file, opts) {
            Ok(asset) => {
                let report = validate_asset(&asset, &resolved.preset);
                snapshot_from_report(key, file, &asset, &report)
            }
            Err(err) => AssetSnapshot {
                key,
                path: file,
                status: CheckStatus::Fail,
                triangles: 0,
                vertices: 0,
                materials: 0,
                max_texture_dim: 0,
                open_edges: 0,
                non_manifold_edges: 0,
                degenerate_triangles: 0,
                vram_bytes: 0,
                failed_rules: vec!["asset.load".to_string()],
                warned_rules: Vec::new(),
                error: Some(err.to_string()),
            },
        }
    };

    #[cfg(not(target_arch = "wasm32"))]
    let snapshots: Vec<AssetSnapshot> = jobs.into_par_iter().map(eval_one).collect();
    #[cfg(target_arch = "wasm32")]
    let snapshots: Vec<AssetSnapshot> = jobs.into_iter().map(eval_one).collect();

    Ok(snapshots)
}

fn snapshot_from_report(
    key: String,
    path: PathBuf,
    asset: &crate::asset::LoadedAsset,
    report: &ValidationReport,
) -> AssetSnapshot {
    let m = &asset.metrics;
    let failed_rules = report
        .checks
        .iter()
        .filter(|c| c.status == CheckStatus::Fail)
        .map(|c| c.id.clone())
        .collect();
    let warned_rules = report
        .checks
        .iter()
        .filter(|c| c.status == CheckStatus::Warn)
        .map(|c| c.id.clone())
        .collect();
    AssetSnapshot {
        key,
        path,
        status: report.overall,
        triangles: m.triangle_count,
        vertices: m.vertex_count,
        materials: m.material_count,
        max_texture_dim: m.max_texture_width.max(m.max_texture_height),
        open_edges: m.topology.open_edge_count,
        non_manifold_edges: m.topology.non_manifold_edge_count,
        degenerate_triangles: m.topology.degenerate_triangle_count,
        vram_bytes: m.vram.total_vram_bytes,
        failed_rules,
        warned_rules,
        error: None,
    }
}

fn collect_gltf_recursive(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    let entries = std::fs::read_dir(dir)
        .map_err(|e| format!("failed to read directory {}: {e}", dir.display()))?;
    let mut subdirs = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|e| format!("failed to read entry in {}: {e}", dir.display()))?;
        let path = entry.path();
        if path.is_dir() {
            let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
            if !name.starts_with('.') {
                subdirs.push(path);
            }
        } else if path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("glb") || ext.eq_ignore_ascii_case("gltf"))
        {
            out.push(path);
        }
    }
    subdirs.sort();
    for sub in subdirs {
        collect_gltf_recursive(&sub, out)?;
    }
    Ok(())
}

fn sum_totals(snaps: &[AssetSnapshot]) -> PackTotals {
    let mut t = PackTotals {
        assets: snaps.len(),
        ..Default::default()
    };
    for s in snaps {
        match s.status {
            CheckStatus::Pass => t.passed += 1,
            CheckStatus::Warn => t.warned += 1,
            CheckStatus::Fail => t.failed += 1,
        }
        t.triangles += s.triangles as u64;
        t.vertices += s.vertices as u64;
        t.vram_bytes += s.vram_bytes;
    }
    t
}

/// Computes a structured diff between two snapshot slices (pure, deterministic).
pub fn compute_diff(
    old_root: PathBuf,
    new_root: PathBuf,
    old_snaps: &[AssetSnapshot],
    new_snaps: &[AssetSnapshot],
    top: usize,
) -> DiffReport {
    let old_totals = sum_totals(old_snaps);
    let new_totals = sum_totals(new_snaps);

    // For single-file comparison where filenames differ (e.g. old_v1.glb vs new_v2.glb),
    // align them directly under one pair instead of reporting 1 removed + 1 added.
    let single_file_pair =
        !old_root.is_dir() && !new_root.is_dir() && old_snaps.len() == 1 && new_snaps.len() == 1;

    let mut old_map: BTreeMap<String, &AssetSnapshot> = BTreeMap::new();
    let mut new_map: BTreeMap<String, &AssetSnapshot> = BTreeMap::new();

    if single_file_pair {
        let label = if old_snaps[0].key == new_snaps[0].key {
            old_snaps[0].key.clone()
        } else {
            format!("{} -> {}", old_snaps[0].key, new_snaps[0].key)
        };
        old_map.insert(label.clone(), &old_snaps[0]);
        new_map.insert(label, &new_snaps[0]);
    } else {
        for s in old_snaps {
            old_map.insert(s.key.clone(), s);
        }
        for s in new_snaps {
            new_map.insert(s.key.clone(), s);
        }
    }

    let all_keys: BTreeSet<String> = old_map.keys().chain(new_map.keys()).cloned().collect();

    let mut added = Vec::new();
    let mut removed = Vec::new();
    let mut new_failures = Vec::new();
    let mut fixed_failures = Vec::new();
    let mut new_warnings = Vec::new();
    let mut fixed_warnings = Vec::new();
    let mut tri_deltas = Vec::new();
    let mut vram_deltas = Vec::new();
    let mut models = Vec::new();
    let mut changed_count = 0usize;
    let mut unchanged_count = 0usize;

    for key in all_keys {
        match (old_map.get(&key), new_map.get(&key)) {
            (Some(old), Some(new)) => {
                let old_fail: BTreeSet<&str> =
                    old.failed_rules.iter().map(String::as_str).collect();
                let new_fail: BTreeSet<&str> =
                    new.failed_rules.iter().map(String::as_str).collect();
                let old_warn: BTreeSet<&str> =
                    old.warned_rules.iter().map(String::as_str).collect();
                let new_warn: BTreeSet<&str> =
                    new.warned_rules.iter().map(String::as_str).collect();

                let mut nf = Vec::new();
                for r in new_fail.difference(&old_fail) {
                    nf.push((*r).to_string());
                    new_failures.push(RuleChange {
                        asset: key.clone(),
                        rule: (*r).to_string(),
                        kind: "regressed".to_string(),
                    });
                }
                let mut ff = Vec::new();
                for r in old_fail.difference(&new_fail) {
                    ff.push((*r).to_string());
                    fixed_failures.push(RuleChange {
                        asset: key.clone(),
                        rule: (*r).to_string(),
                        kind: "fixed".to_string(),
                    });
                }
                let mut nw = Vec::new();
                for r in new_warn.difference(&old_warn) {
                    nw.push((*r).to_string());
                    new_warnings.push(RuleChange {
                        asset: key.clone(),
                        rule: (*r).to_string(),
                        kind: "regressed".to_string(),
                    });
                }
                let mut fw = Vec::new();
                for r in old_warn.difference(&new_warn) {
                    fw.push((*r).to_string());
                    fixed_warnings.push(RuleChange {
                        asset: key.clone(),
                        rule: (*r).to_string(),
                        kind: "fixed".to_string(),
                    });
                }

                let t_delta = (new.triangles as i64) - (old.triangles as i64);
                let v_delta = (new.vertices as i64) - (old.vertices as i64);
                let vram_delta = (new.vram_bytes as i64) - (old.vram_bytes as i64);

                if t_delta != 0 {
                    tri_deltas.push(MetricDelta {
                        asset: key.clone(),
                        old_value: old.triangles as u64,
                        new_value: new.triangles as u64,
                        delta: t_delta,
                    });
                }
                if vram_delta != 0 {
                    vram_deltas.push(MetricDelta {
                        asset: key.clone(),
                        old_value: old.vram_bytes,
                        new_value: new.vram_bytes,
                        delta: vram_delta,
                    });
                }

                let is_changed = t_delta != 0
                    || v_delta != 0
                    || vram_delta != 0
                    || !nf.is_empty()
                    || !ff.is_empty()
                    || !nw.is_empty()
                    || !fw.is_empty()
                    || old.status != new.status;
                if is_changed {
                    changed_count += 1;
                } else {
                    unchanged_count += 1;
                }

                models.push(ModelDiff {
                    key,
                    change: if is_changed {
                        "modified".to_string()
                    } else {
                        "unchanged".to_string()
                    },
                    old_status: Some(old.status),
                    new_status: Some(new.status),
                    triangle_delta: t_delta,
                    vertex_delta: v_delta,
                    vram_delta,
                    new_failures: nf,
                    fixed_failures: ff,
                    new_warnings: nw,
                    fixed_warnings: fw,
                });
            }
            (None, Some(new)) => {
                added.push(key.clone());
                for r in &new.failed_rules {
                    new_failures.push(RuleChange {
                        asset: key.clone(),
                        rule: r.clone(),
                        kind: "added".to_string(),
                    });
                }
                for r in &new.warned_rules {
                    new_warnings.push(RuleChange {
                        asset: key.clone(),
                        rule: r.clone(),
                        kind: "added".to_string(),
                    });
                }
                models.push(ModelDiff {
                    key,
                    change: "added".to_string(),
                    old_status: None,
                    new_status: Some(new.status),
                    triangle_delta: new.triangles as i64,
                    vertex_delta: new.vertices as i64,
                    vram_delta: new.vram_bytes as i64,
                    new_failures: new.failed_rules.clone(),
                    fixed_failures: Vec::new(),
                    new_warnings: new.warned_rules.clone(),
                    fixed_warnings: Vec::new(),
                });
            }
            (Some(old), None) => {
                removed.push(key.clone());
                for r in &old.failed_rules {
                    fixed_failures.push(RuleChange {
                        asset: key.clone(),
                        rule: r.clone(),
                        kind: "removed".to_string(),
                    });
                }
                for r in &old.warned_rules {
                    fixed_warnings.push(RuleChange {
                        asset: key.clone(),
                        rule: r.clone(),
                        kind: "removed".to_string(),
                    });
                }
                models.push(ModelDiff {
                    key,
                    change: "removed".to_string(),
                    old_status: Some(old.status),
                    new_status: None,
                    triangle_delta: -(old.triangles as i64),
                    vertex_delta: -(old.vertices as i64),
                    vram_delta: -(old.vram_bytes as i64),
                    new_failures: Vec::new(),
                    fixed_failures: old.failed_rules.clone(),
                    new_warnings: Vec::new(),
                    fixed_warnings: old.warned_rules.clone(),
                });
            }
            (None, None) => {}
        }
    }

    tri_deltas.sort_by(|a, b| {
        b.delta
            .unsigned_abs()
            .cmp(&a.delta.unsigned_abs())
            .then_with(|| a.asset.cmp(&b.asset))
    });
    vram_deltas.sort_by(|a, b| {
        b.delta
            .unsigned_abs()
            .cmp(&a.delta.unsigned_abs())
            .then_with(|| a.asset.cmp(&b.asset))
    });
    if top > 0 {
        tri_deltas.truncate(top);
        vram_deltas.truncate(top);
    } else {
        tri_deltas.clear();
        vram_deltas.clear();
    }

    DiffReport {
        old_root,
        new_root,
        old_totals,
        new_totals,
        added_count: added.len(),
        removed_count: removed.len(),
        changed_count,
        unchanged_count,
        added,
        removed,
        new_failures,
        fixed_failures,
        new_warnings,
        fixed_warnings,
        top_triangle_deltas: tri_deltas,
        top_vram_deltas: vram_deltas,
        models,
    }
}
