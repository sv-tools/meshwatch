use crate::preset::{PresetError, ValidationPreset};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::collections::HashMap;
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

struct ParsedProjectConfig {
    canon_dir: PathBuf,
    base_preset: ValidationPreset,
    overrides: Vec<RuleOverride>,
}

/// Reusable cache for batch validation so `.meshwatch.toml` is discovered and parsed once per repo.
#[derive(Default)]
pub struct ProjectConfigCache {
    dir_to_config: HashMap<PathBuf, Option<PathBuf>>,
    parsed_configs: HashMap<PathBuf, ParsedProjectConfig>,
}

impl ProjectConfigCache {
    pub fn resolve_for_asset(&mut self, asset_path: &Path) -> Result<ResolvedPreset, PresetError> {
        let start_dir = start_directory_for(asset_path);
        let config_path = match start_dir {
            Some(dir) => {
                if let Some(cached) = self.dir_to_config.get(&dir) {
                    cached.clone()
                } else {
                    let found = find_project_config_from_dir(&dir);
                    self.dir_to_config.insert(dir, found.clone());
                    found
                }
            }
            None => None,
        };

        let Some(config_path) = config_path else {
            return Ok(ResolvedPreset {
                preset: ValidationPreset::default(),
                source_path: None,
                matched_overrides: Vec::new(),
            });
        };

        if !self.parsed_configs.contains_key(&config_path) {
            let parsed = load_parsed_config(&config_path)?;
            self.parsed_configs.insert(config_path.clone(), parsed);
        }

        let parsed = &self.parsed_configs[&config_path];
        Ok(evaluate_parsed_config(parsed, &config_path, asset_path))
    }
}

fn load_parsed_config(config_path: &Path) -> Result<ParsedProjectConfig, PresetError> {
    let text = std::fs::read_to_string(config_path)?;
    let cfg: ProjectConfigFile = toml::from_str(&text)?;

    let mut base_preset = ValidationPreset::default();
    apply_patch(&mut base_preset, &cfg.base);

    let config_dir = config_path.parent().unwrap_or_else(|| Path::new("."));
    let canon_dir = std::fs::canonicalize(config_dir).unwrap_or_else(|_| config_dir.to_path_buf());

    Ok(ParsedProjectConfig {
        canon_dir,
        base_preset,
        overrides: cfg.overrides,
    })
}

fn evaluate_parsed_config(
    parsed: &ParsedProjectConfig,
    config_path: &Path,
    asset_path: &Path,
) -> ResolvedPreset {
    let mut preset = parsed.base_preset.clone();
    let rel_str = compute_relative_posix_path(&parsed.canon_dir, asset_path);
    let mut matched_overrides = Vec::new();

    for ov in &parsed.overrides {
        if glob_match(&ov.glob, &rel_str) {
            apply_patch(&mut preset, &ov.patch);
            matched_overrides.push(ov.glob.clone());
        }
    }

    ResolvedPreset {
        preset,
        source_path: Some(config_path.to_path_buf()),
        matched_overrides,
    }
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

fn start_directory_for(asset_path: &Path) -> Option<PathBuf> {
    if asset_path.is_dir() {
        Some(asset_path.to_path_buf())
    } else {
        let parent = asset_path.parent()?;
        if parent.as_os_str().is_empty() {
            std::env::current_dir().ok()
        } else {
            Some(parent.to_path_buf())
        }
    }
}

fn find_project_config_from_dir(start_dir: &Path) -> Option<PathBuf> {
    let canonical_start =
        std::fs::canonicalize(start_dir).unwrap_or_else(|_| start_dir.to_path_buf());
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

/// Walks up parent directories from `asset_path` searching for `.meshwatch.toml`.
///
/// Stops after checking a directory that contains `.git` (file or directory) or at filesystem root.
pub fn find_project_config(asset_path: &Path) -> Option<PathBuf> {
    let start_dir = start_directory_for(asset_path)?;
    find_project_config_from_dir(&start_dir)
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

    let parsed = load_parsed_config(&config_path)?;
    Ok(evaluate_parsed_config(&parsed, &config_path, asset_path))
}

fn compute_relative_posix_path(canon_dir: &Path, asset_path: &Path) -> String {
    let canon_asset = std::fs::canonicalize(asset_path).unwrap_or_else(|_| {
        if asset_path.is_absolute() {
            asset_path.to_path_buf()
        } else {
            std::env::current_dir()
                .map(|cwd| cwd.join(asset_path))
                .unwrap_or_else(|_| asset_path.to_path_buf())
        }
    });

    let rel = canon_asset.strip_prefix(canon_dir).unwrap_or(asset_path);
    normalize_posix(rel.to_string_lossy().as_ref()).into_owned()
}

fn normalize_posix(raw: &str) -> Cow<'_, str> {
    let trimmed = raw
        .strip_prefix("./")
        .unwrap_or(raw)
        .trim_start_matches('/');
    if trimmed.contains('\\') {
        let replaced = trimmed.replace('\\', "/");
        Cow::Owned(
            replaced
                .strip_prefix("./")
                .unwrap_or(&replaced)
                .trim_start_matches('/')
                .to_string(),
        )
    } else {
        Cow::Borrowed(trimmed)
    }
}

/// Dependency-free, iterative path glob matcher supporting `*`, `?`, and `**`
/// (zero or more directory segments) without nested heap allocations.
pub fn glob_match(pattern: &str, path: &str) -> bool {
    let norm_pat = normalize_posix(pattern);
    let norm_path = normalize_posix(path);

    let pat_segs: Vec<&str> = norm_pat.split('/').filter(|s| !s.is_empty()).collect();
    let path_segs: Vec<&str> = norm_path.split('/').filter(|s| !s.is_empty()).collect();

    let (mut pi, mut si) = (0usize, 0usize);
    let mut star_pi: Option<usize> = None;
    let mut star_si = 0usize;

    while si < path_segs.len() {
        if pi < pat_segs.len() && pat_segs[pi] == "**" {
            star_pi = Some(pi);
            star_si = si;
            pi += 1;
        } else if pi < pat_segs.len() && match_single_segment(pat_segs[pi], path_segs[si]) {
            pi += 1;
            si += 1;
        } else if let Some(sp) = star_pi {
            pi = sp + 1;
            star_si += 1;
            si = star_si;
        } else {
            return false;
        }
    }

    while pi < pat_segs.len() && pat_segs[pi] == "**" {
        pi += 1;
    }

    pi == pat_segs.len()
}

/// Matches a single path segment with `*` (0+ chars) and `?` (1 char) without allocating `Vec<char>`.
fn match_single_segment(pattern: &str, text: &str) -> bool {
    if pattern == "*" {
        return true;
    }
    if pattern.is_ascii() && text.is_ascii() {
        let p = pattern.as_bytes();
        let t = text.as_bytes();
        let (mut pi, mut ti) = (0usize, 0usize);
        let mut star_pi: Option<usize> = None;
        let mut star_ti = 0usize;

        while ti < t.len() {
            if pi < p.len() && (p[pi] == b'?' || p[pi] == t[ti]) {
                pi += 1;
                ti += 1;
            } else if pi < p.len() && p[pi] == b'*' {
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
        while pi < p.len() && p[pi] == b'*' {
            pi += 1;
        }
        return pi == p.len();
    }

    // Unicode fallback using byte-offset cursors (zero allocation)
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star_pi: Option<usize> = None;
    let mut star_ti = 0usize;

    while ti < text.len() {
        let tc = text[ti..].chars().next().unwrap();
        if pi < pattern.len() {
            let pc = pattern[pi..].chars().next().unwrap();
            if pc == '?' || pc == tc {
                pi += pc.len_utf8();
                ti += tc.len_utf8();
                continue;
            }
            if pc == '*' {
                star_pi = Some(pi);
                star_ti = ti;
                pi += 1;
                continue;
            }
        }
        if let Some(sp) = star_pi {
            pi = sp + 1;
            let skip_c = text[star_ti..].chars().next().unwrap();
            star_ti += skip_c.len_utf8();
            ti = star_ti;
        } else {
            return false;
        }
    }

    while pi < pattern.len() && pattern.as_bytes()[pi] == b'*' {
        pi += 1;
    }

    pi == pattern.len()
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

        let fallback = resolve_preset_for_asset(&prop_file).expect("resolve fallback");
        assert!(fallback.source_path.is_none());
        assert_eq!(fallback.preset, ValidationPreset::default());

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
name = "LOD1 Budget"
[overrides.geometry]
max_triangles = 9000
"#,
        )
        .unwrap();

        let ship_file = ship_dir.join("frigate.glb");
        let ship_lod1 = ship_dir.join("frigate_lod1.glb");
        std::fs::write(&ship_file, b"").unwrap();
        std::fs::write(&ship_lod1, b"").unwrap();

        let mut cache = ProjectConfigCache::default();

        let res_prop = cache.resolve_for_asset(&prop_file).expect("resolve prop");
        assert_eq!(res_prop.preset.name, "Project Base");
        assert_eq!(res_prop.preset.geometry.max_triangles, 15000);
        assert!(res_prop.matched_overrides.is_empty());

        let res_ship = cache.resolve_for_asset(&ship_file).expect("resolve ship");
        assert_eq!(res_ship.preset.name, "Ships HD");
        assert_eq!(res_ship.preset.geometry.max_triangles, 40000);
        assert_eq!(res_ship.preset.textures.max_resolution, 4096);
        assert!(!res_ship.preset.topology.require_watertight);
        assert_eq!(res_ship.matched_override(), Some("assets/ships/**"));

        let res_lod1 = cache.resolve_for_asset(&ship_lod1).expect("resolve lod1");
        assert_eq!(res_lod1.preset.name, "LOD1 Budget");
        assert_eq!(res_lod1.preset.geometry.max_triangles, 9000);
        assert_eq!(res_lod1.preset.geometry.warn_triangles, 9000);
        assert_eq!(res_lod1.preset.textures.max_resolution, 4096);
        assert_eq!(res_lod1.matched_overrides.len(), 2);

        let _ = std::fs::remove_dir_all(&root);
    }
}
