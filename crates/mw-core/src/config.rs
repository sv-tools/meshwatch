use crate::preset::{PresetError, ValidationPreset};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const PROJECT_CONFIG_FILENAME: &str = ".meshwatch.toml";

/// Result of resolving validation rules for a specific asset path.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ResolvedPreset {
    pub preset: ValidationPreset,
    /// Path to the discovered `.meshwatch.toml` file, if any.
    pub source_path: Option<PathBuf>,
    /// Glob patterns from `[[overrides]]` that matched the asset path, in application order.
    pub matched_overrides: Vec<String>,
}

impl ResolvedPreset {
    /// Returns the last (most specific / highest precedence) matched override glob, if any.
    pub fn matched_override(&self) -> Option<&str> {
        self.matched_overrides.last().map(String::as_str)
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
struct PresetPatch {
    name: Option<String>,
    description: Option<String>,
    orientation: Option<OrientationPatch>,
    geometry: Option<GeometryPatch>,
    topology: Option<TopologyPatch>,
    materials: Option<MaterialPatch>,
    textures: Option<TexturePatch>,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct ProjectConfigFile {
    #[serde(flatten)]
    base: PresetPatch,
    #[serde(default)]
    overrides: Vec<RuleOverride>,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct RuleOverride {
    glob: String,
    #[serde(flatten)]
    patch: PresetPatch,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct OrientationPatch {
    expected_up: Option<String>,
    expected_front: Option<String>,
    units: Option<String>,
    min_dimension_meters: Option<f32>,
    max_dimension_meters: Option<f32>,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct GeometryPatch {
    warn_triangles: Option<usize>,
    max_triangles: Option<usize>,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct TopologyPatch {
    require_watertight: Option<bool>,
    weld_epsilon_meters: Option<f32>,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct MaterialPatch {
    max_materials: Option<usize>,
    fail_on_excess: Option<bool>,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct TexturePatch {
    max_resolution: Option<u32>,
    require_base_color: Option<bool>,
    require_normal: Option<bool>,
    require_metallic_roughness: Option<bool>,
    fail_on_missing_maps: Option<bool>,
}

fn apply_patch(preset: &mut ValidationPreset, patch: &PresetPatch) {
    if let Some(n) = &patch.name {
        preset.name = n.clone();
    }
    if let Some(d) = &patch.description {
        preset.description = d.clone();
    }
    if let Some(o) = &patch.orientation {
        if let Some(v) = &o.expected_up {
            preset.orientation.expected_up = v.clone();
        }
        if let Some(v) = &o.expected_front {
            preset.orientation.expected_front = v.clone();
        }
        if let Some(v) = &o.units {
            preset.orientation.units = v.clone();
        }
        if let Some(v) = o.min_dimension_meters {
            preset.orientation.min_dimension_meters = v;
        }
        if let Some(v) = o.max_dimension_meters {
            preset.orientation.max_dimension_meters = v;
        }
    }
    if let Some(g) = &patch.geometry {
        if let Some(v) = g.max_triangles {
            preset.geometry.max_triangles = v;
            if g.warn_triangles.is_none() && preset.geometry.warn_triangles > v {
                preset.geometry.warn_triangles = v;
            }
        }
        if let Some(v) = g.warn_triangles {
            preset.geometry.warn_triangles = v;
        }
    }
    if let Some(t) = &patch.topology {
        if let Some(v) = t.require_watertight {
            preset.topology.require_watertight = v;
        }
        if let Some(v) = t.weld_epsilon_meters {
            preset.topology.weld_epsilon_meters = v;
        }
    }
    if let Some(m) = &patch.materials {
        if let Some(v) = m.max_materials {
            preset.materials.max_materials = v;
        }
        if let Some(v) = m.fail_on_excess {
            preset.materials.fail_on_excess = v;
        }
    }
    if let Some(tx) = &patch.textures {
        if let Some(v) = tx.max_resolution {
            preset.textures.max_resolution = v;
        }
        if let Some(v) = tx.require_base_color {
            preset.textures.require_base_color = v;
        }
        if let Some(v) = tx.require_normal {
            preset.textures.require_normal = v;
        }
        if let Some(v) = tx.require_metallic_roughness {
            preset.textures.require_metallic_roughness = v;
        }
        if let Some(v) = tx.fail_on_missing_maps {
            preset.textures.fail_on_missing_maps = v;
        }
    }
}

/// Walks up parent directories from `asset_path` searching for `.meshwatch.toml`.
///
/// Stops after checking a directory that contains `.git` (file or directory) or at filesystem root.
pub fn find_project_config(asset_path: &Path) -> Option<PathBuf> {
    let start_dir = if asset_path.is_dir() {
        asset_path.to_path_buf()
    } else {
        let parent = asset_path.parent()?;
        if parent.as_os_str().is_empty() {
            std::env::current_dir().ok()?
        } else {
            parent.to_path_buf()
        }
    };

    let canonical_start = std::fs::canonicalize(&start_dir).unwrap_or(start_dir);
    let mut cur: Option<&Path> = Some(canonical_start.as_path());

    while let Some(dir) = cur {
        let candidate = dir.join(PROJECT_CONFIG_FILENAME);
        if candidate.is_file() {
            return Some(candidate);
        }
        if dir.join(".git").exists() {
            break;
        }
        cur = dir.parent();
    }

    None
}

/// Resolves the effective `ValidationPreset` for `asset_path` by discovering the nearest
/// project `.meshwatch.toml` (stopping at `.git` or filesystem root) and applying matching
/// `[[overrides]]` globs in declaration order.
pub fn resolve_preset_for_asset(asset_path: &Path) -> Result<ResolvedPreset, PresetError> {
    let Some(config_path) = find_project_config(asset_path) else {
        return Ok(ResolvedPreset {
            preset: ValidationPreset::default(),
            source_path: None,
            matched_overrides: Vec::new(),
        });
    };

    let text = std::fs::read_to_string(&config_path)?;
    let cfg: ProjectConfigFile = toml::from_str(&text)?;

    let mut preset = ValidationPreset::default();
    apply_patch(&mut preset, &cfg.base);

    let rel_str = compute_relative_posix_path(&config_path, asset_path);
    let mut matched_overrides = Vec::new();

    for ov in &cfg.overrides {
        if glob_match(&ov.glob, &rel_str) {
            apply_patch(&mut preset, &ov.patch);
            matched_overrides.push(ov.glob.clone());
        }
    }

    Ok(ResolvedPreset {
        preset,
        source_path: Some(config_path),
        matched_overrides,
    })
}

fn compute_relative_posix_path(config_path: &Path, asset_path: &Path) -> String {
    let config_dir = config_path.parent().unwrap_or_else(|| Path::new("."));
    let canon_dir = std::fs::canonicalize(config_dir).unwrap_or_else(|_| config_dir.to_path_buf());
    let canon_asset = std::fs::canonicalize(asset_path).unwrap_or_else(|_| {
        if asset_path.is_absolute() {
            asset_path.to_path_buf()
        } else {
            std::env::current_dir()
                .map(|cwd| cwd.join(asset_path))
                .unwrap_or_else(|_| asset_path.to_path_buf())
        }
    });

    let rel = canon_asset.strip_prefix(&canon_dir).unwrap_or(asset_path);
    normalize_posix(rel.to_string_lossy().as_ref())
}

fn normalize_posix(raw: &str) -> String {
    let replaced = raw.replace('\\', "/");
    replaced
        .strip_prefix("./")
        .unwrap_or(&replaced)
        .trim_start_matches('/')
        .to_string()
}

/// Dependency-free path glob matcher supporting `*`, `?`, and `**` (zero or more directory segments).
///
/// Paths are normalized with `/` separators prior to matching.
pub fn glob_match(pattern: &str, path: &str) -> bool {
    let norm_pat = normalize_posix(pattern);
    let norm_path = normalize_posix(path);

    let pat_segs: Vec<&str> = norm_pat.split('/').filter(|s| !s.is_empty()).collect();
    let path_segs: Vec<&str> = norm_path.split('/').filter(|s| !s.is_empty()).collect();

    let mut memo = vec![vec![None; path_segs.len() + 1]; pat_segs.len() + 1];
    match_segments(&pat_segs, &path_segs, 0, 0, &mut memo)
}

fn match_segments(
    pat: &[&str],
    path: &[&str],
    pi: usize,
    si: usize,
    memo: &mut [Vec<Option<bool>>],
) -> bool {
    if let Some(cached) = memo[pi][si] {
        return cached;
    }

    let res = if pi == pat.len() {
        si == path.len()
    } else if pat[pi] == "**" {
        // `**` matches zero segments OR consumes one path segment and stays at `**`
        match_segments(pat, path, pi + 1, si, memo)
            || (si < path.len() && match_segments(pat, path, pi, si + 1, memo))
    } else if si < path.len() && match_single_segment(pat[pi], path[si]) {
        match_segments(pat, path, pi + 1, si + 1, memo)
    } else {
        false
    };

    memo[pi][si] = Some(res);
    res
}

/// Matches a single path segment with `*` (0+ chars) and `?` (1 char).
fn match_single_segment(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star_pi: Option<usize> = None;
    let mut star_ti = 0usize;

    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_pi = Some(pi);
            star_ti = ti;
            pi += 1;
        } else if let Some(sp) = star_pi {
            pi = sp + 1;
            star_ti += 1;
            ti = star_ti;
        } else {
            return false;
        }
    }

    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }

    pi == p.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glob_matcher_supports_star_question_and_doublestar() {
        assert!(glob_match("*.glb", "cube.glb"));
        assert!(!glob_match("*.glb", "sub/cube.glb"));
        assert!(glob_match("**/*.glb", "cube.glb"));
        assert!(glob_match("**/*.glb", "a/b/cube.glb"));
        assert!(glob_match("**/*_lod1.glb", "ship_lod1.glb"));
        assert!(glob_match("**/*_lod1.glb", "assets/ships/cruiser_lod1.glb"));
        assert!(!glob_match(
            "**/*_lod1.glb",
            "assets/ships/cruiser_lod0.glb"
        ));
        assert!(glob_match("assets/ships/**", "assets/ships/fighter.glb"));
        assert!(glob_match(
            "assets/ships/**",
            "assets/ships/capital/dreadnought.glb"
        ));
        assert!(!glob_match("assets/ships/**", "assets/props/crate.glb"));
        assert!(glob_match("lod?.glb", "lod0.glb"));
        assert!(!glob_match("lod?.glb", "lod10.glb"));
        assert!(glob_match("assets/**/hero_*.glb", "assets/hero_idle.glb"));
        assert!(glob_match(
            "assets/**/hero_*.glb",
            "assets/chars/v2/hero_idle.glb"
        ));
    }

    #[test]
    fn discovery_stops_at_git_boundary_and_merges_overrides_in_order() {
        let root = std::env::temp_dir().join("meshwatch_config_discovery_test");
        let _ = std::fs::remove_dir_all(&root);

        // Outer .meshwatch.toml outside a nested git repo should NOT be seen inside the nested git repo
        let outer_cfg = root.join(".meshwatch.toml");
        let repo = root.join("nested_repo");
        let ship_dir = repo.join("assets/ships");
        let prop_dir = repo.join("assets/props");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        std::fs::create_dir_all(&ship_dir).unwrap();
        std::fs::create_dir_all(&prop_dir).unwrap();

        std::fs::write(&outer_cfg, "[geometry]\nmax_triangles = 99999\n").unwrap();

        let prop_file = prop_dir.join("crate.glb");
        std::fs::write(&prop_file, b"").unwrap();

        // No .meshwatch.toml inside nested_repo -> stops at .git and falls back to default
        let fallback = resolve_preset_for_asset(&prop_file).expect("resolve fallback");
        assert!(fallback.source_path.is_none());
        assert_eq!(fallback.preset, ValidationPreset::default());

        // Now add .meshwatch.toml at nested_repo root with base + ordered overrides
        let repo_cfg = repo.join(".meshwatch.toml");
        std::fs::write(
            &repo_cfg,
            r#"
name = "Project Base"

[geometry]
max_triangles = 15000
warn_triangles = 12000

[textures]
max_resolution = 2048

[[overrides]]
glob = "assets/ships/**"
name = "Ships HD"
[overrides.geometry]
max_triangles = 40000
warn_triangles = 35000
[overrides.textures]
max_resolution = 4096
[overrides.topology]
require_watertight = false

[[overrides]]
glob = "**/*_lod1.glb"
name = "Ship LOD1"
[overrides.geometry]
max_triangles = 8000
"#,
        )
        .unwrap();

        // 1. Prop matches base only
        let prop_res = resolve_preset_for_asset(&prop_file).expect("resolve prop");
        assert!(prop_res.source_path.is_some());
        assert_eq!(prop_res.preset.name, "Project Base");
        assert_eq!(prop_res.preset.geometry.max_triangles, 15_000);
        assert_eq!(prop_res.preset.textures.max_resolution, 2048);
        assert!(prop_res.preset.topology.require_watertight);
        assert!(prop_res.matched_overrides.is_empty());

        // 2. Ship LOD0 matches first override
        let ship_lod0 = ship_dir.join("cruiser_lod0.glb");
        std::fs::write(&ship_lod0, b"").unwrap();
        let ship0_res = resolve_preset_for_asset(&ship_lod0).expect("resolve ship lod0");
        assert_eq!(ship0_res.preset.name, "Ships HD");
        assert_eq!(ship0_res.preset.geometry.max_triangles, 40_000);
        assert_eq!(ship0_res.preset.textures.max_resolution, 4096);
        assert!(!ship0_res.preset.topology.require_watertight);
        assert_eq!(ship0_res.matched_override(), Some("assets/ships/**"));

        // 3. Ship LOD1 matches BOTH overrides in order: inherits 4096 & require_watertight=false from ships/**, overrides max_triangles=8000 (clamping warn_triangles=8000)
        let ship_lod1 = ship_dir.join("cruiser_lod1.glb");
        std::fs::write(&ship_lod1, b"").unwrap();
        let ship1_res = resolve_preset_for_asset(&ship_lod1).expect("resolve ship lod1");
        assert_eq!(ship1_res.preset.name, "Ship LOD1");
        assert_eq!(ship1_res.preset.geometry.max_triangles, 8_000);
        assert_eq!(ship1_res.preset.geometry.warn_triangles, 8_000);
        assert_eq!(ship1_res.preset.textures.max_resolution, 4096);
        assert!(!ship1_res.preset.topology.require_watertight);
        assert_eq!(ship1_res.matched_overrides.len(), 2);
        assert_eq!(ship1_res.matched_override(), Some("**/*_lod1.glb"));

        let _ = std::fs::remove_dir_all(&root);
    }
}
