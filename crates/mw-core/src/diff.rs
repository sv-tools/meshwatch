use crate::config::{ProjectConfig, ProjectConfigCache, ResolvedPreset};
use crate::loader::{LoadOptions, load_asset_with_options};
use crate::validator::{CheckStatus, ValidationReport, validate_asset};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::Read;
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
    /// Optional precomputed content digest (used when callers construct snapshots directly).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_hash: Option<String>,
    /// Ordered files belonging to this asset (primary `.glb`/`.gltf`, external `.bin` buffers,
    /// and resolved external textures) for lazy size-checked, deduplicated `blake3` comparison.
    #[serde(skip)]
    pub content_files: Vec<PathBuf>,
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
    /// Subset of `changed_count` where file/texture bytes changed while all counts and statuses stayed equal.
    pub content_changed_count: usize,
    pub unchanged_count: usize,
    pub added: Vec<String>,
    pub removed: Vec<String>,
    /// Models whose primary file or external textures changed bytes without metric/status deltas.
    pub content_changed: Vec<String>,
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

    pub fn has_removals(&self) -> bool {
        self.removed_count > 0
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

    struct DiffJob {
        key: String,
        file: PathBuf,
        resolved: Result<(ResolvedPreset, Vec<PathBuf>), String>,
    }

    let mut config_cache = ProjectConfigCache::default();
    let mut roots_cache: std::collections::HashMap<(Option<PathBuf>, Vec<String>), Vec<PathBuf>> =
        std::collections::HashMap::new();
    let jobs: Vec<DiffJob> = entries
        .into_iter()
        .map(|(key, file)| {
            let resolved = match explicit_config {
                Some(cfg) => Ok(cfg.resolve_for_asset(&file)),
                None => config_cache.resolve_for_asset(&file).map_err(|e| {
                    format!("failed to load .meshwatch.toml for {}: {e}", file.display())
                }),
            }
            .map(|r| {
                let cache_key = (
                    r.source_path.clone(),
                    r.preset.textures.search_roots.clone(),
                );
                let base_roots = roots_cache
                    .entry(cache_key)
                    .or_insert_with(|| r.resolved_texture_roots())
                    .clone();
                (r, base_roots)
            });
            DiffJob {
                key,
                file,
                resolved,
            }
        })
        .collect();

    let eval_one = |job: DiffJob| {
        let DiffJob {
            key,
            file,
            resolved,
        } = job;
        let (resolved, mut roots) = match resolved {
            Ok(pair) => pair,
            Err(err) => {
                let content_files = vec![file.clone()];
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
                    content_hash: None,
                    content_files,
                    error: Some(err),
                };
            }
        };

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
                let content_files = collect_asset_content_files(&file, &asset);
                snapshot_from_report(key, file, &asset, &report, content_files)
            }
            Err(err) => {
                let content_files = vec![file.clone()];
                AssetSnapshot {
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
                    content_hash: None,
                    content_files,
                    error: Some(err.to_string()),
                }
            }
        }
    };

    #[cfg(not(target_arch = "wasm32"))]
    let snapshots: Vec<AssetSnapshot> = jobs.into_par_iter().map(eval_one).collect();
    #[cfg(target_arch = "wasm32")]
    let snapshots: Vec<AssetSnapshot> = jobs.into_iter().map(eval_one).collect();

    Ok(snapshots)
}

fn collect_asset_content_files(path: &Path, asset: &crate::asset::LoadedAsset) -> Vec<PathBuf> {
    let mut files = Vec::with_capacity(1 + asset.external_buffers.len() + asset.textures.len());
    files.push(path.to_path_buf());
    files.extend(asset.external_buffers.iter().cloned());

    let mut ext_textures: Vec<(usize, &Path)> = asset
        .textures
        .iter()
        .filter(|t| t.is_external)
        .filter_map(|t| t.source_path.as_deref().map(|p| (t.index, p)))
        .collect();
    ext_textures.sort_by_key(|(idx, _)| *idx);
    for (_, tex_path) in ext_textures {
        files.push(tex_path.to_path_buf());
    }
    files
}

fn snapshot_from_report(
    key: String,
    path: PathBuf,
    asset: &crate::asset::LoadedAsset,
    report: &ValidationReport,
    content_files: Vec<PathBuf>,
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
        content_hash: None,
        content_files,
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

    let all_keys: BTreeSet<&str> = old_map
        .keys()
        .chain(new_map.keys())
        .map(String::as_str)
        .collect();

    let mut added = Vec::new();
    let mut removed = Vec::new();
    let mut content_changed = Vec::new();
    let mut new_failures = Vec::new();
    let mut fixed_failures = Vec::new();
    let mut new_warnings = Vec::new();
    let mut fixed_warnings = Vec::new();
    let mut tri_deltas = Vec::new();
    let mut vram_deltas = Vec::new();
    let mut models = Vec::new();
    let mut changed_count = 0usize;
    let mut content_changed_count = 0usize;
    let mut unchanged_count = 0usize;
    // Matched pairs with identical metrics and validation rules that still need lazy content check.
    let mut pending_content_checks: Vec<(usize, &AssetSnapshot, &AssetSnapshot)> = Vec::new();

    for key in all_keys {
        match (old_map.get(key), new_map.get(key)) {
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
                        asset: key.to_string(),
                        rule: (*r).to_string(),
                        kind: "regressed".to_string(),
                    });
                }
                let mut ff = Vec::new();
                for r in old_fail.difference(&new_fail) {
                    ff.push((*r).to_string());
                    fixed_failures.push(RuleChange {
                        asset: key.to_string(),
                        rule: (*r).to_string(),
                        kind: "fixed".to_string(),
                    });
                }
                let mut nw = Vec::new();
                for r in new_warn.difference(&old_warn) {
                    nw.push((*r).to_string());
                    new_warnings.push(RuleChange {
                        asset: key.to_string(),
                        rule: (*r).to_string(),
                        kind: "regressed".to_string(),
                    });
                }
                let mut fw = Vec::new();
                for r in old_warn.difference(&new_warn) {
                    fw.push((*r).to_string());
                    fixed_warnings.push(RuleChange {
                        asset: key.to_string(),
                        rule: (*r).to_string(),
                        kind: "fixed".to_string(),
                    });
                }

                let t_delta = (new.triangles as i64) - (old.triangles as i64);
                let v_delta = (new.vertices as i64) - (old.vertices as i64);
                let vram_delta = (new.vram_bytes as i64) - (old.vram_bytes as i64);

                if t_delta != 0 {
                    tri_deltas.push(MetricDelta {
                        asset: key.to_string(),
                        old_value: old.triangles as u64,
                        new_value: new.triangles as u64,
                        delta: t_delta,
                    });
                }
                if vram_delta != 0 {
                    vram_deltas.push(MetricDelta {
                        asset: key.to_string(),
                        old_value: old.vram_bytes,
                        new_value: new.vram_bytes,
                        delta: vram_delta,
                    });
                }

                let metrics_or_rules_changed = t_delta != 0
                    || v_delta != 0
                    || vram_delta != 0
                    || !nf.is_empty()
                    || !ff.is_empty()
                    || !nw.is_empty()
                    || !fw.is_empty()
                    || old.status != new.status;
                let model_idx = models.len();
                let change = if metrics_or_rules_changed {
                    changed_count += 1;
                    "modified"
                } else {
                    pending_content_checks.push((model_idx, old, new));
                    "unchanged"
                };

                models.push(ModelDiff {
                    key: key.to_string(),
                    change: change.to_string(),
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
                added.push(key.to_string());
                for r in &new.failed_rules {
                    new_failures.push(RuleChange {
                        asset: key.to_string(),
                        rule: r.clone(),
                        kind: "added".to_string(),
                    });
                }
                for r in &new.warned_rules {
                    new_warnings.push(RuleChange {
                        asset: key.to_string(),
                        rule: r.clone(),
                        kind: "added".to_string(),
                    });
                }
                models.push(ModelDiff {
                    key: key.to_string(),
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
                removed.push(key.to_string());
                for r in &old.failed_rules {
                    fixed_failures.push(RuleChange {
                        asset: key.to_string(),
                        rule: r.clone(),
                        kind: "removed".to_string(),
                    });
                }
                for r in &old.warned_rules {
                    fixed_warnings.push(RuleChange {
                        asset: key.to_string(),
                        rule: r.clone(),
                        kind: "removed".to_string(),
                    });
                }
                models.push(ModelDiff {
                    key: key.to_string(),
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

    // Lazy content-hash pass: only inspect matched pairs whose metrics & validation rules were
    // identical, short-circuiting on file count / file size before hashing unique files once in parallel.
    let changed_indices = detect_content_only_changes(&pending_content_checks);
    for (model_idx, _, _) in &pending_content_checks {
        if changed_indices.contains(model_idx) {
            models[*model_idx].change = "content_changed".to_string();
            changed_count += 1;
            content_changed_count += 1;
            content_changed.push(models[*model_idx].key.clone());
        } else {
            unchanged_count += 1;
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
        content_changed_count,
        unchanged_count,
        added,
        removed,
        content_changed,
        new_failures,
        fixed_failures,
        new_warnings,
        fixed_warnings,
        top_triangle_deltas: tri_deltas,
        top_vram_deltas: vram_deltas,
        models,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct FileIdentity {
    len: u64,
    #[cfg(unix)]
    dev_ino: (u64, u64),
}

fn read_file_identity(path: &Path) -> Option<FileIdentity> {
    let meta = std::fs::metadata(path).ok()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Some(FileIdentity {
            len: meta.len(),
            dev_ino: (meta.dev(), meta.ino()),
        })
    }
    #[cfg(not(unix))]
    {
        Some(FileIdentity { len: meta.len() })
    }
}

fn same_physical_file(a: FileIdentity, b: FileIdentity) -> bool {
    #[cfg(unix)]
    {
        a.dev_ino == b.dev_ino
    }
    #[cfg(not(unix))]
    {
        let _ = (a, b);
        false
    }
}

fn detect_content_only_changes(
    candidates: &[(usize, &AssetSnapshot, &AssetSnapshot)],
) -> BTreeSet<usize> {
    let mut changed = BTreeSet::new();
    if candidates.is_empty() {
        return changed;
    }

    let mut meta_cache: HashMap<&Path, Option<FileIdentity>> = HashMap::new();
    let mut needs_hash_pairs: Vec<(usize, Vec<(&Path, &Path)>)> = Vec::new();
    let mut unique_paths_set: BTreeSet<&Path> = BTreeSet::new();

    for &(model_idx, old, new) in candidates {
        // Respect precomputed hashes when snapshots were constructed directly without file paths.
        if let (Some(a), Some(b)) = (&old.content_hash, &new.content_hash) {
            if a != b {
                changed.insert(model_idx);
            }
            continue;
        }
        if old.content_files.is_empty() && new.content_files.is_empty() {
            continue;
        }
        if old.content_files.len() != new.content_files.len() {
            changed.insert(model_idx);
            continue;
        }

        let mut model_pairs: Vec<(&Path, &Path)> = Vec::new();
        let mut quick_diff = false;
        for (p_old, p_new) in old.content_files.iter().zip(new.content_files.iter()) {
            let a = p_old.as_path();
            let b = p_new.as_path();
            if a == b {
                continue;
            }
            let id_a = *meta_cache.entry(a).or_insert_with(|| read_file_identity(a));
            let id_b = *meta_cache.entry(b).or_insert_with(|| read_file_identity(b));
            match (id_a, id_b) {
                (Some(ma), Some(mb)) => {
                    if same_physical_file(ma, mb) {
                        continue;
                    }
                    if ma.len != mb.len {
                        // Different file size guarantees different bytes — skip hashing completely.
                        quick_diff = true;
                        break;
                    }
                    model_pairs.push((a, b));
                }
                (None, None) => continue,
                _ => {
                    quick_diff = true;
                    break;
                }
            }
        }

        if quick_diff {
            changed.insert(model_idx);
        } else if !model_pairs.is_empty() {
            for &(a, b) in &model_pairs {
                unique_paths_set.insert(a);
                unique_paths_set.insert(b);
            }
            needs_hash_pairs.push((model_idx, model_pairs));
        }
    }

    if needs_hash_pairs.is_empty() {
        return changed;
    }

    // Hash every unique file at most once across the entire pack in parallel using SIMD blake3,
    // reusing a single 256 KiB read buffer per worker thread to minimize syscalls and allocations.
    const HASH_BUF_BYTES: usize = 256 * 1024;
    let unique_paths: Vec<&Path> = unique_paths_set.into_iter().collect();
    #[cfg(not(target_arch = "wasm32"))]
    let digests: HashMap<&Path, Option<blake3::Hash>> = unique_paths
        .into_par_iter()
        .map_init(
            || vec![0u8; HASH_BUF_BYTES],
            |buf, p| (p, hash_file_blake3(p, buf)),
        )
        .collect();
    #[cfg(target_arch = "wasm32")]
    let digests: HashMap<&Path, Option<blake3::Hash>> = {
        let mut buf = vec![0u8; HASH_BUF_BYTES];
        unique_paths
            .into_iter()
            .map(|p| (p, hash_file_blake3(p, &mut buf)))
            .collect()
    };

    for (model_idx, pairs) in needs_hash_pairs {
        let differs = pairs
            .into_iter()
            .any(|(a, b)| digests.get(a).copied().flatten() != digests.get(b).copied().flatten());
        if differs {
            changed.insert(model_idx);
        }
    }

    changed
}

fn hash_file_blake3(path: &Path, buf: &mut [u8]) -> Option<blake3::Hash> {
    let mut file = std::fs::File::open(path).ok()?;
    let mut hasher = blake3::Hasher::new();
    loop {
        let n = file.read(buf).ok()?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Some(hasher.finalize())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn empty_snapshot(key: &str) -> AssetSnapshot {
        AssetSnapshot {
            key: key.to_string(),
            path: PathBuf::from(key),
            status: CheckStatus::Pass,
            triangles: 12,
            vertices: 24,
            materials: 1,
            max_texture_dim: 256,
            open_edges: 0,
            non_manifold_edges: 0,
            degenerate_triangles: 0,
            vram_bytes: 1024,
            failed_rules: Vec::new(),
            warned_rules: Vec::new(),
            content_hash: None,
            content_files: Vec::new(),
            error: None,
        }
    }

    #[test]
    fn compute_diff_respects_precomputed_content_hash_and_size_short_circuit() {
        let mut old_a = empty_snapshot("a.glb");
        old_a.content_hash = Some("hash1".to_string());
        let mut new_a = empty_snapshot("a.glb");
        new_a.content_hash = Some("hash2".to_string());

        let mut old_b = empty_snapshot("b.glb");
        old_b.content_hash = Some("same".to_string());
        let mut new_b = empty_snapshot("b.glb");
        new_b.content_hash = Some("same".to_string());

        let report = compute_diff(
            PathBuf::from("old"),
            PathBuf::from("new"),
            &[old_a, old_b],
            &[new_a, new_b],
            5,
        );
        assert_eq!(report.content_changed_count, 1);
        assert_eq!(report.content_changed, vec!["a.glb".to_string()]);
        assert_eq!(report.unchanged_count, 1);
    }
}
