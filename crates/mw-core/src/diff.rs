use crate::config::{ProjectConfig, ProjectConfigCache, ResolvedPreset};
use crate::loader::{LoadOptions, load_asset_with_options};
use crate::validator::{CheckStatus, ValidationReport, validate_asset};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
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
    /// Deterministic SHA-256 content digest across the primary asset file, any external `.bin`
    /// buffers, and all resolved external textures.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_hash: Option<String>,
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
                let content_hash = compute_file_only_hash(&file);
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
                    content_hash,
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
                let content_hash = compute_asset_content_hash(&file, &asset);
                snapshot_from_report(key, file, &asset, &report, content_hash)
            }
            Err(err) => AssetSnapshot {
                key,
                path: file.clone(),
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
                content_hash: compute_file_only_hash(&file),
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
    content_hash: Option<String>,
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
        content_hash,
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
                let bytes_changed = match (&old.content_hash, &new.content_hash) {
                    (Some(a), Some(b)) => a != b,
                    _ => false,
                };
                let change = if metrics_or_rules_changed {
                    changed_count += 1;
                    "modified"
                } else if bytes_changed {
                    changed_count += 1;
                    content_changed_count += 1;
                    content_changed.push(key.to_string());
                    "content_changed"
                } else {
                    unchanged_count += 1;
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

fn compute_file_only_hash(path: &Path) -> Option<String> {
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 16 * 1024];
    hash_file_tagged(&mut hasher, b"primary\0", path, &mut buf).ok()?;
    Some(hex_digest(&hasher.finalize()))
}

fn compute_asset_content_hash(path: &Path, asset: &crate::asset::LoadedAsset) -> Option<String> {
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 16 * 1024];
    hash_file_tagged(&mut hasher, b"primary\0", path, &mut buf).ok()?;

    // Include any external `.bin` buffers referenced by `.gltf` assets.
    for (idx, buf_path) in asset.external_buffers.iter().enumerate() {
        hasher.update(b"buffer\0");
        hasher.update(&(idx as u64).to_le_bytes());
        if hash_file_tagged(&mut hasher, b"bytes\0", buf_path, &mut buf).is_err() {
            hasher.update(b"missing\0");
        }
    }

    // Include all resolved external textures in deterministic texture-index order,
    // caching per-file digests so a shared texture (e.g. ORM + AO) is only read once.
    let mut ext_textures: Vec<(usize, &Path)> = asset
        .textures
        .iter()
        .filter(|t| t.is_external)
        .filter_map(|t| t.source_path.as_deref().map(|p| (t.index, p)))
        .collect();
    ext_textures.sort_by_key(|(idx, _)| *idx);
    let mut file_digests: std::collections::HashMap<&Path, Option<[u8; 32]>> =
        std::collections::HashMap::with_capacity(ext_textures.len());
    for (idx, tex_path) in ext_textures {
        hasher.update(b"texture\0");
        hasher.update(&(idx as u64).to_le_bytes());
        let digest = *file_digests.entry(tex_path).or_insert_with(|| {
            let mut fh = Sha256::new();
            hash_file_tagged(&mut fh, b"bytes\0", tex_path, &mut buf)
                .ok()
                .map(|()| fh.finalize())
        });
        match digest {
            Some(d) => hasher.update(&d),
            None => hasher.update(b"missing\0"),
        }
    }

    Some(hex_digest(&hasher.finalize()))
}

fn hash_file_tagged(
    hasher: &mut Sha256,
    tag: &[u8],
    path: &Path,
    buf: &mut [u8],
) -> std::io::Result<()> {
    let mut file = std::fs::File::open(path)?;
    hasher.update(tag);
    let mut total_len = 0u64;
    loop {
        let n = file.read(buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        total_len += n as u64;
    }
    hasher.update(&total_len.to_le_bytes());
    Ok(())
}

fn hex_digest(digest: &[u8; 32]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(64);
    for &b in digest {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

/// Minimal zero-dependency streaming SHA-256 (FIPS 180-4) for asset content digests.
struct Sha256 {
    state: [u32; 8],
    buf: [u8; 64],
    buf_len: usize,
    total_bits: u64,
}

impl Sha256 {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];

    fn new() -> Self {
        Self {
            state: [
                0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
                0x5be0cd19,
            ],
            buf: [0u8; 64],
            buf_len: 0,
            total_bits: 0,
        }
    }

    fn update(&mut self, mut data: &[u8]) {
        self.total_bits = self.total_bits.wrapping_add((data.len() as u64) * 8);
        if self.buf_len > 0 {
            let take = (64 - self.buf_len).min(data.len());
            self.buf[self.buf_len..self.buf_len + take].copy_from_slice(&data[..take]);
            self.buf_len += take;
            data = &data[take..];
            if self.buf_len == 64 {
                let block = self.buf;
                self.compress(&block);
                self.buf_len = 0;
            }
        }
        let (chunks, rem) = data.as_chunks::<64>();
        for block in chunks {
            self.compress(block);
        }
        if !rem.is_empty() {
            self.buf[..rem.len()].copy_from_slice(rem);
            self.buf_len = rem.len();
        }
    }

    fn finalize(mut self) -> [u8; 32] {
        let total_bits = self.total_bits;
        self.buf[self.buf_len] = 0x80;
        self.buf_len += 1;
        if self.buf_len > 56 {
            self.buf[self.buf_len..64].fill(0);
            let block = self.buf;
            self.compress(&block);
            self.buf_len = 0;
        }
        self.buf[self.buf_len..56].fill(0);
        self.buf[56..64].copy_from_slice(&total_bits.to_be_bytes());
        let block = self.buf;
        self.compress(&block);

        let mut out = [0u8; 32];
        for (i, word) in self.state.iter().enumerate() {
            out[i * 4..(i + 1) * 4].copy_from_slice(&word.to_be_bytes());
        }
        out
    }

    fn compress(&mut self, block: &[u8; 64]) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                block[i * 4],
                block[i * 4 + 1],
                block[i * 4 + 2],
                block[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }

        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = self.state;
        for (&ki, &wi) in Self::K.iter().zip(w.iter()) {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(ki)
                .wrapping_add(wi);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }

        self.state[0] = self.state[0].wrapping_add(a);
        self.state[1] = self.state[1].wrapping_add(b);
        self.state[2] = self.state[2].wrapping_add(c);
        self.state[3] = self.state[3].wrapping_add(d);
        self.state[4] = self.state[4].wrapping_add(e);
        self.state[5] = self.state[5].wrapping_add(f);
        self.state[6] = self.state[6].wrapping_add(g);
        self.state[7] = self.state[7].wrapping_add(h);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_matches_nist_vectors() {
        let mut h = Sha256::new();
        assert_eq!(
            hex_digest(&h.finalize()),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        h = Sha256::new();
        h.update(b"abc");
        assert_eq!(
            hex_digest(&h.finalize()),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        // Test multi-chunk streaming across 64-byte boundaries
        let mut h2 = Sha256::new();
        let msg = b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq";
        h2.update(&msg[..17]);
        h2.update(&msg[17..]);
        assert_eq!(
            hex_digest(&h2.finalize()),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
    }
}
