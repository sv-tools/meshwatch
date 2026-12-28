use clap::{Parser, Subcommand};
use mw_core::{
    CheckStatus, DiffReport, FixAction, LoadOptions, LoadedAsset, ProjectConfig,
    ProjectConfigCache, ResolvedPreset, ValidationPreset, ValidationReport, build_fix_plan,
    diff_paths, embedded_uncompressed_texture_vram, export_asset, format_bytes,
    load_asset_with_options, resolve_preset_for_asset, validate_asset,
};
use rayon::prelude::*;
use std::collections::BTreeMap;
use std::io::{self, BufRead, BufReader, IsTerminal, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Command as ProcessCommand, ExitCode, Stdio};
use std::thread;
use std::time::{Duration, Instant};

#[derive(Debug, Parser)]
#[command(
    name = "meshwatch-cli",
    version,
    about = mw_core::about::DESCRIPTION,
    after_help = "Author:     Sergey Vilgelm — Principal Software Engineer (Python, Go, Rust)\nRepository: https://github.com/sv-tools/meshwatch\nWebsite:    https://vilgelm.com\nSponsor:    https://github.com/sponsors/SVilgelm"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Validate one or more .glb/.gltf assets or folders against a budget & topology preset
    Check {
        /// One or more .glb/.gltf files or directories to validate
        #[arg(required = true)]
        paths: Vec<PathBuf>,

        /// Recursively scan directories for .glb and .gltf files
        #[arg(short = 'r', long)]
        recursive: bool,

        /// Optional validation preset or project config file (.toml with optional [[overrides]], or .json)
        #[arg(long, visible_alias = "config")]
        preset: Option<PathBuf>,

        /// Override maximum triangle budget
        #[arg(long)]
        budget: Option<usize>,

        /// Override soft warning triangle threshold
        #[arg(long)]
        warn_budget: Option<usize>,

        /// Override maximum vertex budget
        #[arg(long)]
        max_vertices: Option<usize>,

        /// Override soft warning vertex threshold
        #[arg(long)]
        warn_vertices: Option<usize>,

        /// Override maximum material slot count
        #[arg(long)]
        max_materials: Option<usize>,

        /// Override maximum texture dimension in pixels (width & height)
        #[arg(long)]
        max_texture_res: Option<u32>,

        /// Extra root directory searched for external texture URIs (repeatable)
        #[arg(long = "texture-root")]
        texture_roots: Vec<PathBuf>,

        /// Prefer a sibling .ktx2 texture when glTF references .png/.jpg (for compressed VRAM estimates)
        #[arg(long)]
        prefer_ktx2: bool,

        /// Warn when embedded uncompressed PNG/JPG texture VRAM exceeds this threshold in MiB (0 disables)
        #[arg(long)]
        warn_embedded_mb: Option<f32>,

        /// Allow open boundary edges without failing or warning
        #[arg(long)]
        allow_open_edges: bool,

        /// Maximum allowed non-manifold edges (independent of require_watertight)
        #[arg(long)]
        max_non_manifold_edges: Option<usize>,

        /// Maximum allowed degenerate/collapsed triangles (independent of require_watertight)
        #[arg(long)]
        max_degenerate_triangles: Option<usize>,

        /// Treat warnings as failures (non-zero exit code)
        #[arg(long)]
        strict: bool,

        /// Show a grouped summary of warnings/failures by rule plus peak metrics across all checked models
        #[arg(long)]
        summary: bool,

        /// Include concrete remediation actions (Blender/KTX2 hints) for failing or warning checks
        #[arg(long)]
        fix_plan: bool,

        /// Maximum worst offenders listed per rule in --summary output (and JSON summary)
        #[arg(long, default_value_t = 5)]
        top: usize,

        /// Emit machine-readable JSON output (unified schema for single or batch checks)
        #[arg(long)]
        json: bool,
    },

    /// Compare two .glb/.gltf files or asset pack directories (triangles, VRAM, new/fixed failures)
    Diff {
        /// Baseline (old) .glb/.gltf file or pack directory
        old: PathBuf,

        /// Updated (new) .glb/.gltf file or pack directory
        new: PathBuf,

        /// Optional validation preset or project config file (.toml with optional [[overrides]], or .json)
        #[arg(long, visible_alias = "config")]
        preset: Option<PathBuf>,

        /// Extra root directory searched for external texture URIs (repeatable)
        #[arg(long = "texture-root")]
        texture_roots: Vec<PathBuf>,

        /// Prefer a sibling .ktx2 texture when glTF references .png/.jpg
        #[arg(long)]
        prefer_ktx2: bool,

        /// Recursively scan directories (enabled by default for directory diffs)
        #[arg(short = 'r', long)]
        recursive: bool,

        /// Print concise summary (totals, new/fixed failures, and top metric deltas)
        #[arg(long)]
        summary: bool,

        /// Maximum largest triangle/VRAM deltas listed (default 5)
        #[arg(long, default_value_t = 5)]
        top: usize,

        /// Exit with code 1 if any new validation failures were introduced
        #[arg(long)]
        fail_on_regression: bool,

        /// Exit with code 1 if any models present in <OLD> are missing from <NEW>
        #[arg(long)]
        fail_on_removed: bool,

        /// Emit machine-readable JSON output
        #[arg(long)]
        json: bool,
    },

    /// Print detailed geometry, material, and texture specs without failing on rules
    Inspect {
        /// Path to the .glb or .gltf asset
        path: PathBuf,

        /// Optional validation preset or project config file (.toml with optional [[overrides]], or .json)
        #[arg(long, visible_alias = "config")]
        preset: Option<PathBuf>,

        /// Extra root directory searched for external texture URIs (repeatable)
        #[arg(long = "texture-root")]
        texture_roots: Vec<PathBuf>,

        /// Prefer a sibling .ktx2 texture when glTF references .png/.jpg
        #[arg(long)]
        prefer_ktx2: bool,

        /// Emit machine-readable JSON output
        #[arg(long)]
        json: bool,
    },

    /// Bridge MCP JSON-RPC over stdio to a running meshwatch MCP server (GUI or headless)
    Mcp {
        /// Host of the running meshwatch MCP server
        #[arg(long, default_value = "127.0.0.1")]
        host: String,

        /// Port of the running meshwatch MCP server (defaults to MESHWATCH_MCP_PORT or 7842)
        #[arg(long)]
        port: Option<u16>,

        /// Auto-launch meshwatch in headless offscreen GPU mode (no GUI window) when starting on demand;
        /// automatically stops the auto-launched headless process when the MCP client disconnects
        #[arg(long)]
        headless: bool,

        /// Stop the meshwatch process auto-launched by this bridge when stdin closes (always on in --headless mode)
        #[arg(long)]
        exit_with_client: bool,
    },

    /// Convert/repack a .glb/.gltf asset to .glb (self-contained), .obj, .stl, or .ply
    Convert {
        /// Source .glb or .gltf asset path
        input: PathBuf,

        /// Destination file path (.glb, .obj, .stl, or .ply)
        output: PathBuf,

        /// Optional validation preset or project config file (.toml with optional [[overrides]], or .json)
        #[arg(long, visible_alias = "config")]
        preset: Option<PathBuf>,

        /// Extra root directory searched for external texture URIs (repeatable)
        #[arg(long = "texture-root")]
        texture_roots: Vec<PathBuf>,

        /// Prefer a sibling .ktx2 texture when glTF references .png/.jpg
        #[arg(long)]
        prefer_ktx2: bool,
    },

    /// Display application info, author bio, repository, and website links
    About {
        /// Emit machine-readable JSON output
        #[arg(long)]
        json: bool,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();

    match cli.command {
        Command::Check {
            paths,
            recursive,
            preset,
            budget,
            warn_budget,
            max_vertices,
            warn_vertices,
            max_materials,
            max_texture_res,
            texture_roots,
            prefer_ktx2,
            warn_embedded_mb,
            allow_open_edges,
            max_non_manifold_edges,
            max_degenerate_triangles,
            strict,
            summary,
            fix_plan,
            top,
            json,
        } => {
            let overrides = CliRuleOverrides {
                budget,
                warn_budget,
                max_vertices,
                warn_vertices,
                max_materials,
                max_texture_res,
                prefer_ktx2,
                warn_embedded_mb,
                allow_open_edges,
                max_non_manifold_edges,
                max_degenerate_triangles,
            };
            run_check(
                paths,
                recursive,
                preset,
                overrides,
                &texture_roots,
                strict,
                summary,
                fix_plan,
                top,
                json,
            )
        }
        Command::Diff {
            old,
            new,
            preset,
            texture_roots,
            prefer_ktx2,
            recursive: _,
            summary,
            top,
            fail_on_regression,
            fail_on_removed,
            json,
        } => run_diff(
            &old,
            &new,
            preset,
            &texture_roots,
            prefer_ktx2,
            summary,
            top,
            fail_on_regression,
            fail_on_removed,
            json,
        ),
        Command::Inspect {
            path,
            preset,
            texture_roots,
            prefer_ktx2,
            json,
        } => run_inspect(path, preset, &texture_roots, prefer_ktx2, json),
        Command::Mcp {
            host,
            port,
            headless,
            exit_with_client,
        } => {
            let resolved_port = port
                .or_else(|| {
                    std::env::var("MESHWATCH_MCP_PORT")
                        .ok()
                        .and_then(|s| s.parse::<u16>().ok())
                })
                .unwrap_or(7842);
            let use_headless = headless
                || std::env::var("MESHWATCH_HEADLESS")
                    .ok()
                    .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
            run_mcp_stdio_bridge(
                &host,
                resolved_port,
                use_headless,
                use_headless || exit_with_client,
            )
        }
        Command::Convert {
            input,
            output,
            preset,
            texture_roots,
            prefer_ktx2,
        } => run_convert(input, output, preset, &texture_roots, prefer_ktx2),
        Command::About { json } => run_about(json),
    }
}

#[derive(Debug, Clone, Copy)]
struct CliRuleOverrides {
    budget: Option<usize>,
    warn_budget: Option<usize>,
    max_vertices: Option<usize>,
    warn_vertices: Option<usize>,
    max_materials: Option<usize>,
    max_texture_res: Option<u32>,
    prefer_ktx2: bool,
    warn_embedded_mb: Option<f32>,
    allow_open_edges: bool,
    max_non_manifold_edges: Option<usize>,
    max_degenerate_triangles: Option<usize>,
}

impl CliRuleOverrides {
    fn apply(self, preset: &mut ValidationPreset) {
        if let Some(max_tris) = self.budget {
            preset.geometry.max_triangles = max_tris;
            if preset.geometry.warn_triangles > max_tris {
                preset.geometry.warn_triangles = max_tris;
            }
        }
        if let Some(warn_tris) = self.warn_budget {
            preset.geometry.warn_triangles = warn_tris;
        }
        if let Some(max_verts) = self.max_vertices {
            preset.geometry.max_vertices = Some(max_verts);
            if self.warn_vertices.is_none()
                && let Some(w) = preset.geometry.warn_vertices
                && w > max_verts
            {
                preset.geometry.warn_vertices = Some(max_verts);
            }
        }
        if let Some(warn_verts) = self.warn_vertices {
            preset.geometry.warn_vertices = Some(warn_verts);
        }
        if let Some(max_mats) = self.max_materials {
            preset.materials.max_materials = max_mats;
        }
        if let Some(max_res) = self.max_texture_res {
            preset.textures.max_resolution = max_res;
        }
        if self.prefer_ktx2 {
            preset.textures.prefer_ktx2 = true;
        }
        if let Some(mb) = self.warn_embedded_mb {
            preset.textures.warn_embedded_uncompressed_mb = mb.max(0.0);
        }
        if self.allow_open_edges {
            preset.topology.require_watertight = false;
            preset.topology.open_edges_severity = None;
        }
        if let Some(max_nm) = self.max_non_manifold_edges {
            preset.topology.max_non_manifold_edges = Some(max_nm);
        }
        if let Some(max_deg) = self.max_degenerate_triangles {
            preset.topology.max_degenerate_triangles = Some(max_deg);
        }
    }
}

fn collect_texture_roots(resolved: &ResolvedPreset, cli_roots: &[PathBuf]) -> Vec<PathBuf> {
    let mut roots = resolved.resolved_texture_roots();
    for r in cli_roots {
        if !roots.contains(r) {
            roots.push(r.clone());
        }
    }
    roots
}

fn resolve_effective_preset(
    asset_path: &Path,
    explicit_config: Option<&ProjectConfig>,
    overrides: CliRuleOverrides,
) -> Result<ResolvedPreset, String> {
    let mut resolved = match explicit_config {
        Some(cfg) => cfg.resolve_for_asset(asset_path),
        None => resolve_preset_for_asset(asset_path).map_err(|err| {
            format!(
                "failed to load .meshwatch.toml for {}: {err}",
                asset_path.display()
            )
        })?,
    };
    overrides.apply(&mut resolved.preset);
    Ok(resolved)
}

fn textures_to_json(asset: &LoadedAsset) -> Vec<serde_json::Value> {
    asset
        .textures
        .iter()
        .map(|t| {
            serde_json::json!({
                "index": t.index,
                "name": t.name,
                "width": t.width,
                "height": t.height,
                "format": t.format.label(),
                "usages": t.usages,
                "is_external": t.is_external,
                "source_path": t.source_path,
            })
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn run_check(
    paths: Vec<PathBuf>,
    recursive: bool,
    preset_path: Option<PathBuf>,
    overrides: CliRuleOverrides,
    cli_texture_roots: &[PathBuf],
    strict: bool,
    summary_mode: bool,
    fix_plan: bool,
    top: usize,
    json: bool,
) -> ExitCode {
    let explicit_config = match preset_path {
        Some(p) => match ProjectConfig::from_file(&p) {
            Ok(loaded) => Some(loaded),
            Err(err) => {
                eprintln!("error: failed to load preset {}: {err}", p.display());
                return ExitCode::from(2);
            }
        },
        None => None,
    };

    let is_batch = paths.len() > 1 || paths.iter().any(|p| p.is_dir());
    if !is_batch && !summary_mode {
        return run_check_single(
            &paths[0],
            explicit_config.as_ref(),
            overrides,
            cli_texture_roots,
            strict,
            fix_plan,
            top,
            json,
        );
    }

    let files = match collect_asset_files(&paths, recursive) {
        Ok(list) => list,
        Err(err) => {
            eprintln!("error: {err}");
            return ExitCode::from(2);
        }
    };

    if files.is_empty() {
        eprintln!("error: no .glb or .gltf files found in the specified path(s)");
        return ExitCode::from(2);
    }

    run_check_batch(
        &files,
        explicit_config.as_ref(),
        overrides,
        cli_texture_roots,
        strict,
        summary_mode,
        fix_plan,
        top,
        json,
    )
}

#[allow(clippy::too_many_arguments)]
fn run_check_single(
    path: &Path,
    explicit_config: Option<&ProjectConfig>,
    overrides: CliRuleOverrides,
    cli_texture_roots: &[PathBuf],
    strict: bool,
    show_fix_plan: bool,
    top: usize,
    json: bool,
) -> ExitCode {
    let resolved = match resolve_effective_preset(path, explicit_config, overrides) {
        Ok(r) => r,
        Err(err) => {
            eprintln!("error: {err}");
            return ExitCode::from(2);
        }
    };

    let texture_roots = collect_texture_roots(&resolved, cli_texture_roots);
    let load_opts = LoadOptions::metadata_only_with_roots(texture_roots)
        .with_prefer_ktx2(resolved.preset.textures.prefer_ktx2);
    let asset = match load_asset_with_options(path, load_opts) {
        Ok(a) => a,
        Err(err) => {
            eprintln!("error: failed to load {}: {err}", path.display());
            return ExitCode::from(2);
        }
    };

    let report = validate_asset(&asset, &resolved.preset);
    let fixes = if show_fix_plan || json {
        build_fix_plan(&asset, &report, &resolved.preset)
    } else {
        Vec::new()
    };

    if json {
        let mut entry = serde_json::json!({
            "asset": asset.name,
            "path": path,
            "preset": report.preset_name,
            "status": report.overall,
            "metrics": asset.metrics,
            "textures": textures_to_json(&asset),
            "missing_textures": asset.missing_textures,
            "ambiguous_textures": asset.ambiguous_textures,
            "report": report,
        });
        if show_fix_plan || !fixes.is_empty() {
            entry["fix_plan"] = serde_json::json!(&fixes);
        }
        if let Some(src) = &resolved.source_path {
            entry["preset_source"] = serde_json::json!(src);
        }
        if let Some(ov) = resolved.matched_override() {
            entry["matched_override"] = serde_json::json!(ov);
        }
        let row = BatchRow::from_loaded(
            path.to_path_buf(),
            &asset,
            &resolved.preset,
            &report,
            fixes,
            entry,
        );
        let summary_data = build_batch_summary(std::slice::from_ref(&row), top);
        let (passed, warned, failed) = match report.overall {
            CheckStatus::Pass => (1usize, 0usize, 0usize),
            CheckStatus::Warn => (0, 1, 0),
            CheckStatus::Fail => (0, 0, 1),
        };
        let payload = serde_json::json!({
            "preset": report.preset_name,
            "total": 1,
            "passed": passed,
            "warned": warned,
            "failed": failed,
            "summary": summary_data.to_json(),
            "results": [row.json_entry],
        });
        match serde_json::to_string_pretty(&payload) {
            Ok(s) => println!("{s}"),
            Err(err) => {
                eprintln!("error: failed to serialize JSON: {err}");
                return ExitCode::from(2);
            }
        }
    } else {
        let use_color = use_ansi_color();
        let size = asset.metrics.bounds.size();
        println!("meshwatch check: {}", path.display());
        println!("Preset:     {}", report.preset_name);
        if let Some(src) = &resolved.source_path {
            if let Some(ov) = resolved.matched_override() {
                println!("Config:     {} (override: {ov})", src.display());
            } else {
                println!("Config:     {}", src.display());
            }
        }
        println!(
            "Geometry:   {} tris | {} verts ({} welded) | {} primitive(s)",
            asset.metrics.triangle_count,
            asset.metrics.vertex_count,
            asset.metrics.topology.welded_vertex_count,
            asset.metrics.primitive_count
        );
        println!(
            "Dimensions: {:.3} x {:.3} x {:.3} m (W x H x D)",
            size.x, size.y, size.z
        );
        println!(
            "Materials:  {} | Textures: {} (max {}x{}) | Est. VRAM: {}",
            asset.metrics.material_count,
            asset.metrics.texture_count,
            asset.metrics.max_texture_width,
            asset.metrics.max_texture_height,
            format_bytes(asset.metrics.vram.total_vram_bytes)
        );
        println!();

        for check in &report.checks {
            let badge = format_badge(check.status, use_color);
            println!("  {badge} {:<20} {}", check.label, check.summary);
            if let Some(detail) = &check.detail {
                println!("         {detail}");
            }
        }

        if show_fix_plan && !fixes.is_empty() {
            println!("\nFix Plan:");
            for fix in &fixes {
                let badge = format_badge(fix.severity, use_color);
                println!("  {badge} {} — {}", fix.rule, fix.title);
                if !fix.detail.is_empty() {
                    println!("         {}", fix.detail);
                }
                if let Some(cmd) = &fix.command_hint {
                    println!("         cmd: {cmd}");
                }
                if let Some(dcc) = &fix.dcc_hint {
                    println!("         tip: {dcc}");
                }
            }
        }

        println!();
        let overall_badge = format_badge(report.overall, use_color);
        println!("Result: {overall_badge}");
    }

    let failed = match report.overall {
        CheckStatus::Pass => false,
        CheckStatus::Warn => strict,
        CheckStatus::Fail => true,
    };

    if failed {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    }
}

fn collect_asset_files(inputs: &[PathBuf], recursive: bool) -> Result<Vec<PathBuf>, String> {
    let mut out = Vec::new();
    for input in inputs {
        if input.is_dir() {
            scan_dir_for_assets(input, recursive, &mut out)?;
        } else if input.exists() {
            out.push(input.clone());
        } else {
            return Err(format!("path does not exist: {}", input.display()));
        }
    }
    out.sort();
    out.dedup();
    Ok(out)
}

fn scan_dir_for_assets(dir: &Path, recursive: bool, out: &mut Vec<PathBuf>) -> Result<(), String> {
    let entries = std::fs::read_dir(dir)
        .map_err(|e| format!("failed to read directory {}: {e}", dir.display()))?;

    let mut subdirs = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|e| format!("failed to read entry in {}: {e}", dir.display()))?;
        let path = entry.path();
        if path.is_dir() {
            if recursive {
                let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
                if !name.starts_with('.') {
                    subdirs.push(path);
                }
            }
        } else if is_gltf_path(&path) {
            out.push(path);
        }
    }

    subdirs.sort();
    for sub in subdirs {
        scan_dir_for_assets(&sub, true, out)?;
    }
    Ok(())
}

fn is_gltf_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("glb") || ext.eq_ignore_ascii_case("gltf"))
}

#[derive(Debug, Clone)]
struct RuleViolation {
    rule: String,
    label: String,
    status: CheckStatus,
    value: Option<u64>,
    limit: Option<u64>,
    summary: String,
}

#[derive(Debug, Clone, Copy)]
struct RowMetrics {
    triangles: usize,
    vertices: usize,
    materials: usize,
    max_texture_dim: u32,
    open_edges: usize,
    non_manifold_edges: usize,
    degenerate_triangles: usize,
    vram_bytes: u64,
}

struct BatchRow {
    path: PathBuf,
    display_name: String,
    status: CheckStatus,
    tris: Option<usize>,
    open_edges: Option<usize>,
    max_tex: Option<(u32, u32)>,
    metrics: Option<RowMetrics>,
    violations: Vec<RuleViolation>,
    fix_plan: Vec<FixAction>,
    summary: String,
    json_entry: serde_json::Value,
}

impl BatchRow {
    fn from_loaded(
        path: PathBuf,
        asset: &LoadedAsset,
        preset: &ValidationPreset,
        report: &ValidationReport,
        fix_plan: Vec<FixAction>,
        json_entry: serde_json::Value,
    ) -> Self {
        let display_name = path
            .file_name()
            .and_then(|s| s.to_str())
            .map(str::to_string)
            .unwrap_or_else(|| asset.name.clone());
        let m = &asset.metrics;
        let max_dim = m.max_texture_width.max(m.max_texture_height);
        let violations = report
            .checks
            .iter()
            .filter(|c| c.status != CheckStatus::Pass)
            .map(|c| {
                let (value, limit) = extract_rule_value_and_limit(&c.id, asset, preset);
                RuleViolation {
                    rule: c.id.clone(),
                    label: c.label.clone(),
                    status: c.status,
                    value,
                    limit,
                    summary: c.summary.clone(),
                }
            })
            .collect();
        Self {
            path,
            display_name,
            status: report.overall,
            tris: Some(m.triangle_count),
            open_edges: Some(m.topology.open_edge_count),
            max_tex: Some((m.max_texture_width, m.max_texture_height)),
            metrics: Some(RowMetrics {
                triangles: m.triangle_count,
                vertices: m.vertex_count,
                materials: m.material_count,
                max_texture_dim: max_dim,
                open_edges: m.topology.open_edge_count,
                non_manifold_edges: m.topology.non_manifold_edge_count,
                degenerate_triangles: m.topology.degenerate_triangle_count,
                vram_bytes: m.vram.total_vram_bytes,
            }),
            violations,
            fix_plan,
            summary: summarize_batch_report(report),
            json_entry,
        }
    }

    fn from_error(
        path: PathBuf,
        display_name: String,
        msg: String,
        json_entry: serde_json::Value,
    ) -> Self {
        Self {
            path,
            display_name,
            status: CheckStatus::Fail,
            tris: None,
            open_edges: None,
            max_tex: None,
            metrics: None,
            violations: vec![RuleViolation {
                rule: "asset.load".to_string(),
                label: "Asset Load".to_string(),
                status: CheckStatus::Fail,
                value: None,
                limit: None,
                summary: msg.clone(),
            }],
            fix_plan: Vec::new(),
            summary: msg,
            json_entry,
        }
    }
}

fn extract_rule_value_and_limit(
    rule_id: &str,
    asset: &LoadedAsset,
    preset: &ValidationPreset,
) -> (Option<u64>, Option<u64>) {
    let m = &asset.metrics;
    match rule_id {
        "geometry.triangles" => (
            Some(m.triangle_count as u64),
            Some(preset.geometry.max_triangles as u64),
        ),
        "geometry.vertices" => (
            Some(m.vertex_count as u64),
            preset
                .geometry
                .max_vertices
                .or(preset.geometry.warn_vertices)
                .map(|v| v as u64),
        ),
        "topology.watertight" => {
            let v = if m.topology.open_edge_count > 0 {
                m.topology.open_edge_count
            } else {
                m.topology.non_manifold_edge_count
            };
            (Some(v as u64), Some(0))
        }
        "topology.non_manifold" => (
            Some(m.topology.non_manifold_edge_count as u64),
            preset.topology.max_non_manifold_edges.map(|v| v as u64),
        ),
        "topology.degenerate_triangles" => (
            Some(m.topology.degenerate_triangle_count as u64),
            preset.topology.max_degenerate_triangles.map(|v| v as u64),
        ),
        "materials.count" => (
            Some(m.material_count as u64),
            Some(preset.materials.max_materials as u64),
        ),
        "textures.resolution" => (
            Some(m.max_texture_width.max(m.max_texture_height) as u64),
            Some(preset.textures.max_resolution as u64),
        ),
        "textures.pbr_maps" => {
            let mut missing_slots = 0u64;
            let has_bc = asset
                .materials
                .iter()
                .any(|m| m.base_color_texture.is_some());
            let has_nrm = asset.materials.iter().any(|m| m.normal_texture.is_some());
            let has_mr = asset
                .materials
                .iter()
                .any(|m| m.metallic_roughness_texture.is_some());
            if preset.textures.require_base_color && !has_bc {
                missing_slots += 1;
            }
            if preset.textures.require_normal && !has_nrm {
                missing_slots += 1;
            }
            if preset.textures.require_metallic_roughness && !has_mr {
                missing_slots += 1;
            }
            (Some(missing_slots.max(1)), Some(0))
        }
        "textures.missing" => (Some(asset.missing_textures.len() as u64), Some(0)),
        "textures.ambiguous" => (Some(asset.ambiguous_textures.len() as u64), Some(0)),
        "textures.embedded_uncompressed" => {
            let (_, rgba_bytes, _) = embedded_uncompressed_texture_vram(asset);
            let limit_bytes =
                (preset.textures.warn_embedded_uncompressed_mb as f64 * 1024.0 * 1024.0).round()
                    as u64;
            (Some(rgba_bytes), Some(limit_bytes))
        }
        _ => (None, None),
    }
}

#[derive(Debug, Clone)]
struct PeakRecord {
    value: u64,
    asset: String,
    path: PathBuf,
}

impl PeakRecord {
    fn display_owner(&self) -> &str {
        if self.value == 0 {
            "none"
        } else {
            self.asset.as_str()
        }
    }

    fn to_json(&self) -> serde_json::Value {
        if self.value == 0 {
            serde_json::json!({
                "value": 0,
                "asset": serde_json::Value::Null,
                "path": serde_json::Value::Null,
            })
        } else {
            serde_json::json!({
                "value": self.value,
                "asset": self.asset,
                "path": self.path,
            })
        }
    }
}

#[derive(Debug, Clone)]
struct RuleOffender {
    asset: String,
    path: PathBuf,
    value: Option<u64>,
    limit: Option<u64>,
    summary: String,
}

#[derive(Debug, Clone)]
struct RuleGroupSummary {
    rule: String,
    label: String,
    status: CheckStatus,
    count: usize,
    common_limit: Option<u64>,
    worst: Vec<RuleOffender>,
    fix_hint: Option<FixAction>,
}

#[derive(Debug, Clone, Default)]
struct BatchPeaks {
    triangles: Option<PeakRecord>,
    vertices: Option<PeakRecord>,
    materials: Option<PeakRecord>,
    max_texture_dim: Option<PeakRecord>,
    open_edges: Option<PeakRecord>,
    non_manifold_edges: Option<PeakRecord>,
    degenerate_triangles: Option<PeakRecord>,
    vram_bytes: Option<PeakRecord>,
}

impl BatchPeaks {
    fn consider(slot: &mut Option<PeakRecord>, value: u64, row: &BatchRow) {
        if slot.as_ref().is_none_or(|cur| value > cur.value) {
            *slot = Some(PeakRecord {
                value,
                asset: row.display_name.clone(),
                path: row.path.clone(),
            });
        }
    }

    fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "triangles": self.triangles.as_ref().map(PeakRecord::to_json),
            "vertices": self.vertices.as_ref().map(PeakRecord::to_json),
            "materials": self.materials.as_ref().map(PeakRecord::to_json),
            "max_texture_dim": self.max_texture_dim.as_ref().map(PeakRecord::to_json),
            "open_edges": self.open_edges.as_ref().map(PeakRecord::to_json),
            "non_manifold_edges": self.non_manifold_edges.as_ref().map(PeakRecord::to_json),
            "degenerate_triangles": self.degenerate_triangles.as_ref().map(PeakRecord::to_json),
            "vram_bytes": self.vram_bytes.as_ref().map(PeakRecord::to_json),
        })
    }
}

struct BatchSummary {
    by_rule: Vec<RuleGroupSummary>,
    peaks: BatchPeaks,
}

impl BatchSummary {
    fn to_json(&self) -> serde_json::Value {
        let by_rule: Vec<serde_json::Value> = self
            .by_rule
            .iter()
            .map(|g| {
                let worst: Vec<serde_json::Value> = g
                    .worst
                    .iter()
                    .map(|o| {
                        serde_json::json!({
                            "asset": o.asset,
                            "path": o.path,
                            "value": o.value,
                            "limit": o.limit,
                            "summary": o.summary,
                        })
                    })
                    .collect();
                let mut entry = serde_json::json!({
                    "rule": g.rule,
                    "label": g.label,
                    "status": g.status,
                    "count": g.count,
                    "limit": g.common_limit,
                    "worst": worst,
                });
                if let Some(hint) = &g.fix_hint {
                    entry["fix_plan"] = serde_json::json!(hint);
                }
                entry
            })
            .collect();
        serde_json::json!({
            "by_rule": by_rule,
            "peaks": self.peaks.to_json(),
        })
    }
}

fn build_batch_summary(rows: &[BatchRow], top: usize) -> BatchSummary {
    let mut peaks = BatchPeaks::default();
    struct RuleGroupAcc {
        label: String,
        offenders: Vec<RuleOffender>,
        fix_hint: Option<FixAction>,
    }

    // Key: (rule_id, status) so FAIL and WARN for the same rule stay clearly separated.
    let mut grouped: BTreeMap<(String, CheckStatus), RuleGroupAcc> = BTreeMap::new();

    for row in rows {
        if let Some(m) = row.metrics {
            BatchPeaks::consider(&mut peaks.triangles, m.triangles as u64, row);
            BatchPeaks::consider(&mut peaks.vertices, m.vertices as u64, row);
            BatchPeaks::consider(&mut peaks.materials, m.materials as u64, row);
            BatchPeaks::consider(&mut peaks.max_texture_dim, m.max_texture_dim as u64, row);
            BatchPeaks::consider(&mut peaks.open_edges, m.open_edges as u64, row);
            BatchPeaks::consider(
                &mut peaks.non_manifold_edges,
                m.non_manifold_edges as u64,
                row,
            );
            BatchPeaks::consider(
                &mut peaks.degenerate_triangles,
                m.degenerate_triangles as u64,
                row,
            );
            BatchPeaks::consider(&mut peaks.vram_bytes, m.vram_bytes, row);
        }

        for v in &row.violations {
            let entry = grouped
                .entry((v.rule.clone(), v.status))
                .or_insert_with(|| RuleGroupAcc {
                    label: v.label.clone(),
                    offenders: Vec::new(),
                    fix_hint: None,
                });
            entry.offenders.push(RuleOffender {
                asset: row.display_name.clone(),
                path: row.path.clone(),
                value: v.value,
                limit: v.limit,
                summary: v.summary.clone(),
            });
            if let Some(action) = row
                .fix_plan
                .iter()
                .find(|a| a.rule == v.rule && a.severity == v.status)
            {
                // Prefer an action that has a command_hint (e.g., normal_mode + sRGB BC7 hint).
                let replace = match &entry.fix_hint {
                    None => true,
                    Some(existing) => {
                        existing.command_hint.is_none() && action.command_hint.is_some()
                    }
                };
                if replace {
                    entry.fix_hint = Some(action.clone());
                }
            }
        }
    }

    let mut by_rule: Vec<RuleGroupSummary> = grouped
        .into_iter()
        .map(|((rule, status), acc)| {
            let RuleGroupAcc {
                label,
                mut offenders,
                fix_hint,
            } = acc;
            let count = offenders.len();
            let first_limit = offenders.first().and_then(|o| o.limit);
            let common_limit =
                first_limit.filter(|&lim| offenders.iter().all(|o| o.limit == Some(lim)));
            offenders.sort_by(|a, b| {
                b.value
                    .cmp(&a.value)
                    .then_with(|| a.asset.cmp(&b.asset))
                    .then_with(|| a.path.cmp(&b.path))
            });
            if top > 0 && offenders.len() > top {
                offenders.truncate(top);
            } else if top == 0 {
                offenders.clear();
            }
            RuleGroupSummary {
                rule,
                label,
                status,
                count,
                common_limit,
                worst: offenders,
                fix_hint,
            }
        })
        .collect();

    // Sort: FAIL before WARN, then highest count first, then rule ID ascending.
    by_rule.sort_by(|a, b| {
        b.status
            .cmp(&a.status)
            .then_with(|| b.count.cmp(&a.count))
            .then_with(|| a.rule.cmp(&b.rule))
    });

    BatchSummary { by_rule, peaks }
}

#[allow(clippy::too_many_arguments)]
fn print_batch_summary(
    preset_label: &str,
    total: usize,
    passed: usize,
    warned: usize,
    failed: usize,
    summary: &BatchSummary,
    show_fix_plan: bool,
    use_color: bool,
) {
    println!("meshwatch batch summary — {total} asset(s) (Preset: {preset_label})");
    println!("Total: {total} asset(s) — {passed} passed, {warned} warned, {failed} failed");

    if summary.by_rule.is_empty() {
        println!("\nNo warnings or failures across all {total} asset(s).");
    } else {
        println!("\nIssues by Rule:");
        for group in &summary.by_rule {
            let badge = format_badge(group.status, use_color);
            let noun = if group.count == 1 { "model" } else { "models" };
            let is_bytes_rule = group.rule == "textures.embedded_uncompressed";
            let limit_suffix = match group.common_limit {
                Some(lim) if lim > 0 && is_bytes_rule => format!(" (limit {})", format_bytes(lim)),
                Some(lim) if lim > 0 => format!(" (limit {lim})"),
                _ => String::new(),
            };
            println!(
                "  {badge} {}: {} {noun}{limit_suffix}",
                group.rule, group.count
            );
            for off in &group.worst {
                let val_str = off
                    .value
                    .map(|v| {
                        if is_bytes_rule {
                            format!("{:>10}", format_bytes(v))
                        } else {
                            format!("{v:>8}")
                        }
                    })
                    .unwrap_or_else(|| "       -".to_string());
                let extra = if is_bytes_rule {
                    format!("  ({})", off.summary)
                } else if group.common_limit.is_none() {
                    if let Some(lim) = off.limit {
                        format!("  (limit {lim})")
                    } else {
                        format!("  ({})", off.summary)
                    }
                } else {
                    String::new()
                };
                println!("    {val_str}  {}{extra}", off.asset);
            }
            if group.count > group.worst.len() {
                println!("    ... and {} more", group.count - group.worst.len());
            }
            if show_fix_plan && let Some(fix) = &group.fix_hint {
                if let Some(cmd) = &fix.command_hint {
                    println!("    Cmd:  {cmd}");
                }
                if let Some(dcc) = &fix.dcc_hint {
                    println!("    Fix:  {dcc}");
                }
            }
        }
    }

    let p = &summary.peaks;
    if p.triangles.is_some() {
        println!("\nPeak Metrics (across {total} asset(s)):");
        if let Some(r) = &p.triangles {
            println!(
                "  {:<22} {:>10}  {}",
                "Triangles:",
                r.value,
                r.display_owner()
            );
        }
        if let Some(r) = &p.vertices {
            println!(
                "  {:<22} {:>10}  {}",
                "Vertices:",
                r.value,
                r.display_owner()
            );
        }
        if let Some(r) = &p.materials {
            println!(
                "  {:<22} {:>10}  {}",
                "Materials:",
                r.value,
                r.display_owner()
            );
        }
        if let Some(r) = &p.max_texture_dim {
            let dim = if r.value == 0 {
                "0 px".to_string()
            } else {
                format!("{} px", r.value)
            };
            println!(
                "  {:<22} {:>10}  {}",
                "Max Texture Dim:",
                dim,
                r.display_owner()
            );
        }
        if let Some(r) = &p.open_edges {
            println!(
                "  {:<22} {:>10}  {}",
                "Open Edges:",
                r.value,
                r.display_owner()
            );
        }
        if let Some(r) = &p.non_manifold_edges {
            println!(
                "  {:<22} {:>10}  {}",
                "Non-Manifold Edges:",
                r.value,
                r.display_owner()
            );
        }
        if let Some(r) = &p.degenerate_triangles {
            println!(
                "  {:<22} {:>10}  {}",
                "Degenerate Triangles:",
                r.value,
                r.display_owner()
            );
        }
        if let Some(r) = &p.vram_bytes {
            println!(
                "  {:<22} {:>10}  {}",
                "Est. VRAM:",
                format_bytes(r.value),
                r.display_owner()
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn run_check_batch(
    files: &[PathBuf],
    explicit_config: Option<&ProjectConfig>,
    overrides: CliRuleOverrides,
    cli_texture_roots: &[PathBuf],
    strict: bool,
    summary_mode: bool,
    show_fix_plan: bool,
    top: usize,
    json: bool,
) -> ExitCode {
    struct BatchJob<'a> {
        file: &'a PathBuf,
        display_name: String,
        resolved: Result<(ResolvedPreset, Vec<PathBuf>), String>,
    }

    let mut saw_project_config = false;
    let mut config_cache = ProjectConfigCache::default();
    let mut roots_cache: std::collections::HashMap<(Option<PathBuf>, Vec<String>), Vec<PathBuf>> =
        std::collections::HashMap::new();

    // Resolve presets sequentially first so ProjectConfigCache and search_roots glob expansion are reused lock-free.
    let jobs: Vec<BatchJob<'_>> = files
        .iter()
        .map(|file| {
            let display_name = file
                .file_name()
                .and_then(|s| s.to_str())
                .map(str::to_string)
                .unwrap_or_else(|| file.display().to_string());

            let resolved = match explicit_config {
                Some(cfg) => {
                    let mut r = cfg.resolve_for_asset(file);
                    overrides.apply(&mut r.preset);
                    Ok(r)
                }
                None => config_cache
                    .resolve_for_asset(file)
                    .map(|mut r| {
                        overrides.apply(&mut r.preset);
                        r
                    })
                    .map_err(|err| {
                        format!(
                            "failed to load .meshwatch.toml for {}: {err}",
                            file.display()
                        )
                    }),
            }
            .map(|r| {
                if r.source_path.is_some() {
                    saw_project_config = true;
                }
                let cache_key = (
                    r.source_path.clone(),
                    r.preset.textures.search_roots.clone(),
                );
                let mut texture_roots = roots_cache
                    .entry(cache_key)
                    .or_insert_with(|| r.resolved_texture_roots())
                    .clone();
                for root in cli_texture_roots {
                    if !texture_roots.contains(root) {
                        texture_roots.push(root.clone());
                    }
                }
                (r, texture_roots)
            });
            BatchJob {
                file,
                display_name,
                resolved,
            }
        })
        .collect();

    // Parse & validate all assets in parallel while preserving deterministic input order.
    let rows: Vec<BatchRow> = jobs
        .into_par_iter()
        .map(|job| {
            let BatchJob {
                file,
                display_name,
                resolved,
            } = job;
            let (resolved, texture_roots) = match resolved {
                Ok(pair) => pair,
                Err(err) => {
                    let json_entry = serde_json::json!({
                        "asset": display_name,
                        "path": file,
                        "status": CheckStatus::Fail,
                        "error": err,
                    });
                    return BatchRow::from_error(file.clone(), display_name, err, json_entry);
                }
            };

            let load_opts = LoadOptions::metadata_only_with_roots(texture_roots)
                .with_prefer_ktx2(resolved.preset.textures.prefer_ktx2);
            match load_asset_with_options(file, load_opts) {
                Ok(asset) => {
                    let report = validate_asset(&asset, &resolved.preset);
                    let mut json_entry = serde_json::json!({
                        "asset": asset.name,
                        "path": file,
                        "preset": report.preset_name,
                        "status": report.overall,
                        "metrics": asset.metrics,
                        "textures": textures_to_json(&asset),
                        "missing_textures": asset.missing_textures,
                        "ambiguous_textures": asset.ambiguous_textures,
                        "report": report,
                    });
                    let fixes = if show_fix_plan {
                        build_fix_plan(&asset, &report, &resolved.preset)
                    } else {
                        Vec::new()
                    };
                    if !fixes.is_empty() {
                        json_entry["fix_plan"] = serde_json::json!(&fixes);
                    }
                    if let Some(src) = &resolved.source_path {
                        json_entry["preset_source"] = serde_json::json!(src);
                    }
                    if let Some(ov) = resolved.matched_override() {
                        json_entry["matched_override"] = serde_json::json!(ov);
                    }
                    BatchRow::from_loaded(
                        file.clone(),
                        &asset,
                        &resolved.preset,
                        &report,
                        fixes,
                        json_entry,
                    )
                }
                Err(err) => {
                    let msg = format!("load error: {err}");
                    let json_entry = serde_json::json!({
                        "asset": display_name,
                        "path": file,
                        "status": CheckStatus::Fail,
                        "error": err.to_string(),
                    });
                    BatchRow::from_error(file.clone(), display_name, msg, json_entry)
                }
            }
        })
        .collect();

    let mut passed = 0usize;
    let mut warned = 0usize;
    let mut failed = 0usize;
    for row in &rows {
        match row.status {
            CheckStatus::Pass => passed += 1,
            CheckStatus::Warn => warned += 1,
            CheckStatus::Fail => failed += 1,
        }
    }

    let preset_label = if let Some(cfg) = explicit_config {
        cfg.base_preset().name.clone()
    } else if saw_project_config {
        "auto (.meshwatch.toml)".to_string()
    } else {
        ValidationPreset::default().name
    };

    let summary_data = build_batch_summary(&rows, top);

    if json {
        let payload = serde_json::json!({
            "preset": preset_label,
            "total": rows.len(),
            "passed": passed,
            "warned": warned,
            "failed": failed,
            "summary": summary_data.to_json(),
            "results": rows.iter().map(|r| &r.json_entry).collect::<Vec<_>>(),
        });
        match serde_json::to_string_pretty(&payload) {
            Ok(s) => println!("{s}"),
            Err(err) => {
                eprintln!("error: failed to serialize JSON: {err}");
                return ExitCode::from(2);
            }
        }
    } else if summary_mode {
        print_batch_summary(
            &preset_label,
            rows.len(),
            passed,
            warned,
            failed,
            &summary_data,
            show_fix_plan,
            use_ansi_color(),
        );
    } else {
        let use_color = use_ansi_color();
        // Disambiguate duplicate filenames by showing parent/name when needed
        let mut name_counts = std::collections::HashMap::<&str, usize>::new();
        for r in &rows {
            *name_counts.entry(r.display_name.as_str()).or_insert(0) += 1;
        }
        let labels: Vec<String> = rows
            .iter()
            .map(|r| {
                if name_counts
                    .get(r.display_name.as_str())
                    .copied()
                    .unwrap_or(0)
                    > 1
                {
                    r.path.display().to_string()
                } else {
                    r.display_name.clone()
                }
            })
            .collect();
        let file_col_w = labels
            .iter()
            .map(|s| s.len())
            .max()
            .unwrap_or(10)
            .clamp(10, 42);

        println!(
            "meshwatch batch check — {} asset(s) (Preset: {preset_label})",
            rows.len(),
        );
        println!();
        println!(
            "  {:<6}  {:<width$}  {:>8}  {:>6}  {:>9}  SUMMARY",
            "STATUS",
            "FILE",
            "TRIS",
            "OPEN",
            "MAX TEX",
            width = file_col_w
        );
        println!(
            "  {:-<6}  {:-<width$}  {:->8}  {:->6}  {:->9}  {:-<28}",
            "",
            "",
            "",
            "",
            "",
            "",
            width = file_col_w
        );

        for (row, label) in rows.iter().zip(labels.iter()) {
            let badge = format_badge(row.status, use_color);
            let tris_str = row
                .tris
                .map(|v| v.to_string())
                .unwrap_or_else(|| "-".to_string());
            let open_str = row
                .open_edges
                .map(|v| v.to_string())
                .unwrap_or_else(|| "-".to_string());
            let tex_str = match row.max_tex {
                Some((0, 0)) => "none".to_string(),
                Some((w, h)) => format!("{w}x{h}"),
                None => "-".to_string(),
            };
            let truncated = if label.len() > file_col_w {
                format!("…{}", &label[label.len() - (file_col_w - 1)..])
            } else {
                label.clone()
            };
            let summary = &row.summary;
            println!(
                "  {badge}  {:<width$}  {:>8}  {:>6}  {:>9}  {summary}",
                truncated,
                tris_str,
                open_str,
                tex_str,
                width = file_col_w
            );
        }

        println!();
        println!(
            "Total: {} asset(s) — {} passed, {} warned, {} failed",
            rows.len(),
            passed,
            warned,
            failed
        );
        if show_fix_plan {
            let rule_fixes: Vec<&RuleGroupSummary> = summary_data
                .by_rule
                .iter()
                .filter(|g| g.fix_hint.is_some())
                .collect();
            if !rule_fixes.is_empty() {
                println!("\nFix Plan (by rule):");
                for group in rule_fixes {
                    let badge = format_badge(group.status, use_color);
                    let noun = if group.count == 1 { "model" } else { "models" };
                    println!("  {badge} {} ({} {noun})", group.rule, group.count);
                    if let Some(fix) = &group.fix_hint {
                        if let Some(cmd) = &fix.command_hint {
                            println!("    Cmd:  {cmd}");
                        }
                        if let Some(dcc) = &fix.dcc_hint {
                            println!("    Fix:  {dcc}");
                        }
                    }
                }
            }
        }
    }

    let any_failed = failed > 0 || (strict && warned > 0);
    if any_failed {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    }
}

fn summarize_batch_report(report: &mw_core::ValidationReport) -> String {
    let issues: Vec<String> = report
        .checks
        .iter()
        .filter(|c| c.status != CheckStatus::Pass)
        .map(|c| format!("{}: {}", c.label, c.summary))
        .collect();
    if issues.is_empty() {
        "All checks passed".to_string()
    } else {
        issues.join("; ")
    }
}

fn run_inspect(
    path: PathBuf,
    preset_path: Option<PathBuf>,
    cli_texture_roots: &[PathBuf],
    cli_prefer_ktx2: bool,
    json: bool,
) -> ExitCode {
    let resolved = match preset_path {
        Some(p) => match ProjectConfig::from_file(&p) {
            Ok(cfg) => Ok(cfg.resolve_for_asset(&path)),
            Err(err) => {
                eprintln!("error: failed to load preset {}: {err}", p.display());
                return ExitCode::from(2);
            }
        },
        None => resolve_preset_for_asset(&path).map_err(|e| e.to_string()),
    };
    let (mut texture_roots, config_prefer_ktx2) = match resolved {
        Ok(r) => (r.resolved_texture_roots(), r.preset.textures.prefer_ktx2),
        Err(_) => (Vec::new(), false),
    };
    for r in cli_texture_roots {
        if !texture_roots.contains(r) {
            texture_roots.push(r.clone());
        }
    }
    let load_opts = LoadOptions::metadata_only_with_roots(texture_roots)
        .with_prefer_ktx2(cli_prefer_ktx2 || config_prefer_ktx2);
    let asset = match load_asset_with_options(&path, load_opts) {
        Ok(a) => a,
        Err(err) => {
            eprintln!("error: failed to load {}: {err}", path.display());
            return ExitCode::from(2);
        }
    };

    if json {
        let payload = serde_json::json!({
            "asset": asset.name,
            "path": path,
            "metrics": asset.metrics,
            "materials": asset.materials,
            "textures": textures_to_json(&asset),
            "missing_textures": asset.missing_textures,
            "ambiguous_textures": asset.ambiguous_textures,
        });
        match serde_json::to_string_pretty(&payload) {
            Ok(s) => println!("{s}"),
            Err(err) => {
                eprintln!("error: failed to serialize JSON: {err}");
                return ExitCode::from(2);
            }
        }
        return ExitCode::SUCCESS;
    }

    let m = &asset.metrics;
    let size = m.bounds.size();
    println!("Asset:      {} ({})", asset.name, path.display());
    println!("Triangles:  {}", m.triangle_count);
    println!(
        "Vertices:   {} ({} welded)",
        m.vertex_count, m.topology.welded_vertex_count
    );
    println!("Primitives: {}", m.primitive_count);
    println!(
        "Bounds:     {:.3} x {:.3} x {:.3} m (min [{:.2}, {:.2}, {:.2}], max [{:.2}, {:.2}, {:.2}])",
        size.x,
        size.y,
        size.z,
        m.bounds.min.x,
        m.bounds.min.y,
        m.bounds.min.z,
        m.bounds.max.x,
        m.bounds.max.y,
        m.bounds.max.z
    );
    println!(
        "Topology:   {} unique edges, {} open edges, {} non-manifold, {} degenerate tris",
        m.topology.unique_edge_count,
        m.topology.open_edge_count,
        m.topology.non_manifold_edge_count,
        m.topology.degenerate_triangle_count
    );
    println!(
        "Est. VRAM:  {} (geometry {}, textures {})",
        format_bytes(m.vram.total_vram_bytes),
        format_bytes(m.vram.geometry_bytes),
        format_bytes(m.vram.texture_bytes)
    );
    println!(
        "Pivot:      floor Y {:+.3} m, XZ origin offset ({:+.2}, {:+.2}) m",
        m.pivot.floor_offset_y, m.pivot.origin_offset_xz[0], m.pivot.origin_offset_xz[1]
    );
    if m.animation_count > 0 || m.joint_count > 0 {
        println!(
            "Animation:  {} clip(s), {} joint(s)",
            m.animation_count, m.joint_count
        );
    }

    println!("\nMaterials ({}):", asset.materials.len());
    for mat in &asset.materials {
        println!(
            "  - {} (base_color: {:?}, metallic: {:.2}, roughness: {:.2}, maps: bc={:?} nrm={:?} mr={:?})",
            mat.name,
            mat.base_color_factor,
            mat.metallic_factor,
            mat.roughness_factor,
            mat.base_color_texture,
            mat.normal_texture,
            mat.metallic_roughness_texture
        );
    }

    println!("\nTextures ({}):", asset.textures.len());
    for tex in &asset.textures {
        let origin = if tex.is_external {
            "external"
        } else {
            "embedded"
        };
        let src_suffix = tex
            .source_path
            .as_ref()
            .map(|p| format!(" -> {}", p.display()))
            .unwrap_or_default();
        println!(
            "  - #{} {} ({}x{}, {}, {}) {:?}{src_suffix}",
            tex.index,
            tex.name.as_deref().unwrap_or("unnamed"),
            tex.width,
            tex.height,
            tex.format.label(),
            origin,
            tex.usages
        );
    }
    if !asset.missing_textures.is_empty() {
        println!(
            "\nMissing External Textures ({}):",
            asset.missing_textures.len()
        );
        for uri in &asset.missing_textures {
            println!("  - {uri}");
        }
    }
    if !asset.ambiguous_textures.is_empty() {
        println!(
            "\nAmbiguous External Textures ({}):",
            asset.ambiguous_textures.len()
        );
        for amb in &asset.ambiguous_textures {
            let alts: Vec<String> = amb
                .alternatives
                .iter()
                .map(|p| p.display().to_string())
                .collect();
            println!(
                "  - '{}' -> {} (also found: {})",
                amb.uri,
                amb.selected.display(),
                alts.join(", ")
            );
        }
    }

    ExitCode::SUCCESS
}

fn run_convert(
    input: PathBuf,
    output: PathBuf,
    preset_path: Option<PathBuf>,
    cli_texture_roots: &[PathBuf],
    cli_prefer_ktx2: bool,
) -> ExitCode {
    let resolved = match preset_path {
        Some(p) => match ProjectConfig::from_file(&p) {
            Ok(cfg) => Ok(cfg.resolve_for_asset(&input)),
            Err(err) => {
                eprintln!("error: failed to load preset {}: {err}", p.display());
                return ExitCode::from(2);
            }
        },
        None => resolve_preset_for_asset(&input).map_err(|e| e.to_string()),
    };
    let (mut texture_roots, config_prefer_ktx2) = match resolved {
        Ok(r) => (r.resolved_texture_roots(), r.preset.textures.prefer_ktx2),
        Err(_) => (Vec::new(), false),
    };
    for r in cli_texture_roots {
        if !texture_roots.contains(r) {
            texture_roots.push(r.clone());
        }
    }
    let load_opts = LoadOptions::with_texture_roots(texture_roots)
        .with_prefer_ktx2(cli_prefer_ktx2 || config_prefer_ktx2);
    let asset = match load_asset_with_options(&input, load_opts) {
        Ok(a) => a,
        Err(err) => {
            eprintln!("error: failed to load {}: {err}", input.display());
            return ExitCode::from(2);
        }
    };
    if let Err(err) = export_asset(&asset, &output) {
        eprintln!("error: failed to export {}: {err}", output.display());
        return ExitCode::from(2);
    }
    println!(
        "Exported {} ({} tris, {} tex) -> {}",
        asset.name,
        asset.metrics.triangle_count,
        asset.metrics.texture_count,
        output.display()
    );
    ExitCode::SUCCESS
}

fn run_about(json: bool) -> ExitCode {
    use mw_core::about;

    if json {
        let payload = serde_json::json!({
            "name": about::APP_NAME,
            "version": about::VERSION,
            "description": about::DESCRIPTION,
            "license": about::LICENSE,
            "author": {
                "name": about::AUTHOR_NAME,
                "bio": about::AUTHOR_BIO,
                "website": about::WEBSITE_URL,
            },
            "repository": about::REPO_URL,
            "sponsor": about::SPONSOR_URL,
        });
        match serde_json::to_string_pretty(&payload) {
            Ok(s) => println!("{s}"),
            Err(err) => {
                eprintln!("error: failed to serialize JSON: {err}");
                return ExitCode::from(2);
            }
        }
        return ExitCode::SUCCESS;
    }

    println!("{} v{}", about::APP_NAME, about::VERSION);
    println!("{}", about::DESCRIPTION);
    println!();
    println!("About Me:");
    println!("  {} — {}", about::AUTHOR_NAME, about::AUTHOR_BIO);
    println!();
    println!("Links:");
    println!("  Repository: {}", about::REPO_URL);
    println!("  Website:    {}", about::WEBSITE_URL);
    println!("  Sponsor:    {}", about::SPONSOR_URL);
    println!("  License:    {}", about::LICENSE);

    ExitCode::SUCCESS
}

fn use_ansi_color() -> bool {
    std::env::var_os("NO_COLOR").is_none() && std::io::stdout().is_terminal()
}

fn format_badge(status: CheckStatus, color: bool) -> String {
    if !color {
        return format!("[{}]", status.label());
    }
    match status {
        CheckStatus::Pass => "\x1b[32m[PASS]\x1b[0m".to_string(),
        CheckStatus::Warn => "\x1b[33m[WARN]\x1b[0m".to_string(),
        CheckStatus::Fail => "\x1b[31m[FAIL]\x1b[0m".to_string(),
    }
}

#[allow(clippy::too_many_arguments)]
fn run_diff(
    old: &Path,
    new: &Path,
    preset_path: Option<PathBuf>,
    cli_texture_roots: &[PathBuf],
    prefer_ktx2: bool,
    summary_only: bool,
    top: usize,
    fail_on_regression: bool,
    fail_on_removed: bool,
    json: bool,
) -> ExitCode {
    let explicit_config = match preset_path {
        Some(p) => match ProjectConfig::from_file(&p) {
            Ok(cfg) => Some(cfg),
            Err(err) => {
                eprintln!("error: failed to load preset {}: {err}", p.display());
                return ExitCode::from(2);
            }
        },
        None => None,
    };

    let report = match diff_paths(
        old,
        new,
        explicit_config.as_ref(),
        cli_texture_roots,
        prefer_ktx2,
        top,
    ) {
        Ok(r) => r,
        Err(err) => {
            eprintln!("error: {err}");
            return ExitCode::from(2);
        }
    };

    if json {
        match serde_json::to_string_pretty(&report) {
            Ok(s) => println!("{s}"),
            Err(err) => {
                eprintln!("error: failed to serialize diff JSON: {err}");
                return ExitCode::from(2);
            }
        }
    } else {
        print_diff_report(&report, summary_only, use_ansi_color());
    }

    let regressed = fail_on_regression && report.has_regressions();
    let removed_fail = fail_on_removed && report.has_removals();
    if regressed || removed_fail {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    }
}

fn format_signed_count(delta: i64) -> String {
    if delta > 0 {
        format!("+{delta}")
    } else {
        format!("{delta}")
    }
}

fn format_signed_bytes(delta: i64) -> String {
    if delta == 0 {
        "0 B".to_string()
    } else if delta > 0 {
        format!("+{}", format_bytes(delta as u64))
    } else {
        format!("-{}", format_bytes(delta.unsigned_abs()))
    }
}

fn print_diff_report(report: &DiffReport, summary_only: bool, use_color: bool) {
    let o = &report.old_totals;
    let n = &report.new_totals;
    let tri_delta = (n.triangles as i64) - (o.triangles as i64);
    let vert_delta = (n.vertices as i64) - (o.vertices as i64);
    let vram_delta = (n.vram_bytes as i64) - (o.vram_bytes as i64);

    println!(
        "meshwatch diff: {} -> {}",
        report.old_root.display(),
        report.new_root.display()
    );
    let metric_modified = report
        .changed_count
        .saturating_sub(report.content_changed_count);
    let mod_summary = if report.content_changed_count > 0 {
        format!(
            "{metric_modified} modified, {} content changed",
            report.content_changed_count
        )
    } else {
        format!("{} modified", report.changed_count)
    };
    println!(
        "Models:    {} -> {} ({} added, {} removed, {mod_summary}, {} unchanged)",
        o.assets, n.assets, report.added_count, report.removed_count, report.unchanged_count
    );
    println!(
        "Status:    pass {} -> {} | warn {} -> {} | fail {} -> {}",
        o.passed, n.passed, o.warned, n.warned, o.failed, n.failed
    );
    println!(
        "Triangles: {} -> {} ({})",
        o.triangles,
        n.triangles,
        format_signed_count(tri_delta)
    );
    println!(
        "Vertices:  {} -> {} ({})",
        o.vertices,
        n.vertices,
        format_signed_count(vert_delta)
    );
    println!(
        "Est. VRAM: {} -> {} ({})",
        format_bytes(o.vram_bytes),
        format_bytes(n.vram_bytes),
        format_signed_bytes(vram_delta)
    );

    if !report.new_failures.is_empty() {
        let badge = format_badge(CheckStatus::Fail, use_color);
        println!("\nNew Failures ({}):", report.new_failures.len());
        for ch in &report.new_failures {
            println!("  {badge} {}  {} ({})", ch.rule, ch.asset, ch.kind);
        }
    }
    if !report.fixed_failures.is_empty() {
        let badge = format_badge(CheckStatus::Pass, use_color);
        println!("\nFixed Failures ({}):", report.fixed_failures.len());
        for ch in &report.fixed_failures {
            println!("  {badge} {}  {} ({})", ch.rule, ch.asset, ch.kind);
        }
    }
    if !report.new_warnings.is_empty() {
        let badge = format_badge(CheckStatus::Warn, use_color);
        println!("\nNew Warnings ({}):", report.new_warnings.len());
        for ch in &report.new_warnings {
            println!("  {badge} {}  {} ({})", ch.rule, ch.asset, ch.kind);
        }
    }
    if !report.fixed_warnings.is_empty() {
        let badge = format_badge(CheckStatus::Pass, use_color);
        println!("\nFixed Warnings ({}):", report.fixed_warnings.len());
        for ch in &report.fixed_warnings {
            println!("  {badge} {}  {} ({})", ch.rule, ch.asset, ch.kind);
        }
    }

    if !report.top_triangle_deltas.is_empty() {
        println!("\nLargest Triangle Deltas:");
        for d in &report.top_triangle_deltas {
            println!(
                "  {:>10}  {} ({} -> {})",
                format_signed_count(d.delta),
                d.asset,
                d.old_value,
                d.new_value
            );
        }
    }
    if !report.top_vram_deltas.is_empty() {
        println!("\nLargest VRAM Deltas:");
        for d in &report.top_vram_deltas {
            println!(
                "  {:>12}  {} ({} -> {})",
                format_signed_bytes(d.delta),
                d.asset,
                format_bytes(d.old_value),
                format_bytes(d.new_value)
            );
        }
    }

    if summary_only && !report.content_changed.is_empty() {
        println!("\nContent Changed ({}):", report.content_changed.len());
        for key in &report.content_changed {
            println!("  content changed  {key}");
        }
    }

    if !summary_only {
        let changed: Vec<_> = report
            .models
            .iter()
            .filter(|m| m.change != "unchanged")
            .collect();
        if !changed.is_empty() {
            println!("\nChanged Models ({}):", changed.len());
            for m in changed {
                let status_str = match (m.old_status, m.new_status) {
                    (Some(a), Some(b)) if a == b => b.label().to_string(),
                    (Some(a), Some(b)) => format!("{}->{}", a.label(), b.label()),
                    (None, Some(b)) => format!("+{}", b.label()),
                    (Some(a), None) => format!("-{}", a.label()),
                    (None, None) => "-".to_string(),
                };
                let change_label = if m.change == "content_changed" {
                    "content changed"
                } else {
                    m.change.as_str()
                };
                println!(
                    "  {:<15}  {:<10}  tris {:>8}  vram {:>11}  {}",
                    change_label,
                    status_str,
                    format_signed_count(m.triangle_delta),
                    format_signed_bytes(m.vram_delta),
                    m.key
                );
            }
        }
    }
}

struct ChildGuard(Option<std::process::Child>);

impl Drop for ChildGuard {
    fn drop(&mut self) {
        if let Some(mut child) = self.0.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn run_mcp_stdio_bridge(host: &str, port: u16, headless: bool, stop_on_exit: bool) -> ExitCode {
    let stdin = io::stdin();
    let mut stdout = io::stdout();
    let mut child_guard = ChildGuard(None);

    for line_res in stdin.lock().lines() {
        let Ok(line) = line_res else {
            break;
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        let parsed = serde_json::from_str::<serde_json::Value>(trimmed).ok();
        let method = parsed
            .as_ref()
            .and_then(|v| v.get("method"))
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let id = parsed.as_ref().and_then(|v| v.get("id").cloned());

        // Never pop open a GUI window during MCP handshake / discovery; answer locally if app isn't running.
        let mut resp = post_jsonrpc(host, port, trimmed.as_bytes());
        if resp.is_err() {
            if method == "tools/call" && host == "127.0.0.1" {
                if let Ok(child) = ensure_app_running(port, headless) {
                    if stop_on_exit {
                        child_guard.0 = Some(child);
                    }
                    resp = post_jsonrpc(host, port, trimmed.as_bytes());
                }
            } else if let Some(local) =
                handle_offline_handshake(method, id.clone(), parsed.as_ref())
            {
                let _ = writeln!(stdout, "{local}");
                let _ = stdout.flush();
                continue;
            } else if id.is_none() {
                continue;
            }
        }

        match resp {
            Ok(Some(resp_body)) => {
                if let Ok(text) = std::str::from_utf8(&resp_body) {
                    let compact = text.trim();
                    if !compact.is_empty() {
                        let _ = writeln!(stdout, "{compact}");
                        let _ = stdout.flush();
                    }
                }
            }
            Ok(None) => {}
            Err(err) => {
                if let Some(id) = id {
                    let error_resp = serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "error": {
                            "code": -32000,
                            "message": format!("failed to reach meshwatch at http://{host}:{port}/mcp: {err}")
                        }
                    });
                    let _ = writeln!(stdout, "{error_resp}");
                    let _ = stdout.flush();
                }
            }
        }
    }

    drop(child_guard);
    ExitCode::SUCCESS
}

fn ensure_app_running(port: u16, headless: bool) -> Result<std::process::Child, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let app_name = if cfg!(windows) {
        "meshwatch.exe"
    } else {
        "meshwatch"
    };
    let app_bin = exe.with_file_name(app_name);
    if !app_bin.exists() {
        return Err(format!("sibling binary not found at {}", app_bin.display()));
    }

    let mut cmd = ProcessCommand::new(&app_bin);
    if headless {
        cmd.arg("--headless");
    }
    let mut child = cmd
        .arg("--mcp-port")
        .arg(port.to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("failed to launch {}: {e}", app_bin.display()))?;

    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if TcpStream::connect(("127.0.0.1", port)).is_ok() {
            thread::sleep(Duration::from_millis(120));
            return Ok(child);
        }
        thread::sleep(Duration::from_millis(80));
    }

    let _ = child.kill();
    let _ = child.wait();
    Err(format!(
        "meshwatch did not start listening on 127.0.0.1:{port} within 5s"
    ))
}

fn handle_offline_handshake(
    method: &str,
    id: Option<serde_json::Value>,
    req: Option<&serde_json::Value>,
) -> Option<serde_json::Value> {
    let id = id?;
    match method {
        "initialize" => {
            let version = req
                .and_then(|v| v.pointer("/params/protocolVersion"))
                .and_then(|v| v.as_str())
                .unwrap_or("2025-03-26");
            Some(serde_json::json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "protocolVersion": version,
                    "capabilities": { "tools": { "listChanged": false } },
                    "serverInfo": {
                        "name": "meshwatch",
                        "version": env!("CARGO_PKG_VERSION")
                    },
                    "instructions": "Control the meshwatch .glb/.gltf 3D asset inspector: load assets, orbit/preset the camera, toggle PBR channels/wireframe/grid/open-edge overlays, adjust validation rules, and capture PNG screenshots. Calling any tool launches meshwatch automatically if it is not already open."
                }
            }))
        }
        "ping" => Some(serde_json::json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {}
        })),
        "tools/list" => Some(serde_json::json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": { "tools": fallback_tool_definitions() }
        })),
        _ => None,
    }
}

fn fallback_tool_definitions() -> serde_json::Value {
    serde_json::json!([
        {
            "name": "get_state",
            "description": "Get the current meshwatch viewer state: loaded asset metrics, bounding box, topology stats, validation report, camera parameters, and view toggles.",
            "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false }
        },
        {
            "name": "load_asset",
            "description": "Open a .glb or .gltf asset from a local file path in a tab (reusing and reloading its existing tab if that path is already open) and run validation.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Path to a .glb or .gltf file on disk." },
                    "frame_camera": { "type": "boolean", "description": "Auto-frame the camera around the newly loaded asset (default true)." },
                    "preset": { "type": "string", "description": "Optional .meshwatch.toml (supports [[overrides]]) or .json preset file." },
                    "texture_roots": { "type": "array", "items": { "type": "string" } },
                    "prefer_ktx2": { "type": "boolean", "description": "Prefer a sibling .ktx2 texture when glTF references .png/.jpg." }
                },
                "required": ["path"],
                "additionalProperties": false
            }
        },
        {
            "name": "attach_texture",
            "description": "Attach or replace an external .png/.jpg PBR texture on the active asset tab and refresh rendering & validation.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "channel": { "type": "string", "enum": ["auto", "base_color", "normal", "metallic_roughness", "occlusion", "emissive"] },
                    "material_index": { "type": "integer", "minimum": 0 }
                },
                "required": ["path"],
                "additionalProperties": false
            }
        },
        {
            "name": "select_tab",
            "description": "Switch the active asset tab by tab_id, 0-based index, or filename.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "tab_id": { "type": "integer", "minimum": 1 },
                    "index": { "type": "integer", "minimum": 0 },
                    "name": { "type": "string" }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "close_tab",
            "description": "Close an open asset tab by tab_id or 0-based index, close the active tab if omitted, or close all tabs when all=true.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "tab_id": { "type": "integer", "minimum": 1 },
                    "index": { "type": "integer", "minimum": 0 },
                    "all": { "type": "boolean" }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "set_view",
            "description": "Change render channel mode, lighting/background presets, turntable spin, and visual overlays in the viewer.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "render_mode": { "type": "string", "enum": ["pbr_lit", "base_color", "normal", "metallic", "roughness", "emissive", "ao", "uvs", "uv_checker", "clay", "backfaces"] },
                    "show_wireframe": { "type": "boolean" },
                    "show_grid": { "type": "boolean" },
                    "show_open_edges": { "type": "boolean" },
                    "show_bounds": { "type": "boolean" },
                    "show_inspector": { "type": "boolean" },
                    "lighting_preset": { "type": "string", "enum": ["studio", "rim", "flat"] },
                    "background_preset": { "type": "string", "enum": ["dark", "gray", "light"] },
                    "turntable": { "type": "boolean" }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "set_camera",
            "description": "Position or orbit the 3D inspection camera using presets, angles, distance, target, or auto-framing.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "preset": { "type": "string", "enum": ["front", "back", "left", "right", "top", "bottom", "iso"] },
                    "yaw_deg": { "type": "number" },
                    "pitch_deg": { "type": "number" },
                    "yaw": { "type": "number" },
                    "pitch": { "type": "number" },
                    "distance": { "type": "number" },
                    "target": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "frame": { "type": "boolean" }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "set_validation_rules",
            "description": "Update active validation budget rules and immediately re-run validation on the loaded asset.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "max_triangles": { "type": "integer", "minimum": 1 },
                    "warn_triangles": { "type": "integer", "minimum": 1 },
                    "max_vertices": { "type": "integer", "minimum": 1 },
                    "warn_vertices": { "type": "integer", "minimum": 1 },
                    "max_materials": { "type": "integer", "minimum": 1 },
                    "max_texture_resolution": { "type": "integer", "minimum": 16 },
                    "require_watertight": { "type": "boolean" },
                    "max_non_manifold_edges": { "type": "integer", "minimum": 0 },
                    "max_degenerate_triangles": { "type": "integer", "minimum": 0 },
                    "reset_default": { "type": "boolean" }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "take_screenshot",
            "description": "Render and capture the live 3D viewport (single view or labeled multi-view contact sheet via render_modes and/or camera_presets) as a PNG image returned directly to the AI agent, optionally saving it to disk.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "width": { "type": "integer", "minimum": 64, "maximum": 3840 },
                    "height": { "type": "integer", "minimum": 64, "maximum": 2160 },
                    "include_hud": { "type": "boolean" },
                    "show_grid": { "type": "boolean" },
                    "show_open_edges": { "type": "boolean" },
                    "tight_frame": { "type": "boolean" },
                    "render_modes": {
                        "type": "array",
                        "items": { "type": "string", "enum": ["pbr_lit", "base_color", "normal", "metallic", "roughness", "emissive", "ao", "uvs", "uv_checker", "clay", "backfaces"] }
                    },
                    "camera_presets": {
                        "type": "array",
                        "items": { "type": "string", "enum": ["front", "back", "left", "right", "top", "bottom", "iso"] }
                    },
                    "save_path": { "type": "string" }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "inspect_contact_sheet",
            "description": "Load and validate a .glb/.gltf asset, render a tightly-framed labeled multi-view contact sheet PNG, and return the image together with validation report, metrics, textures, and an actionable fix_plan in one call.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "preset": { "type": "string" },
                    "texture_roots": { "type": "array", "items": { "type": "string" } },
                    "prefer_ktx2": { "type": "boolean" },
                    "width": { "type": "integer", "minimum": 128, "maximum": 1920 },
                    "height": { "type": "integer", "minimum": 128, "maximum": 1920 },
                    "show_grid": { "type": "boolean" },
                    "show_open_edges": { "type": "boolean" },
                    "tight_frame": { "type": "boolean" },
                    "render_modes": {
                        "type": "array",
                        "items": { "type": "string", "enum": ["pbr_lit", "base_color", "normal", "metallic", "roughness", "emissive", "ao", "uvs", "uv_checker", "clay", "backfaces"] }
                    },
                    "camera_presets": {
                        "type": "array",
                        "items": { "type": "string", "enum": ["front", "back", "left", "right", "top", "bottom", "iso"] }
                    },
                    "save_path": { "type": "string" }
                },
                "required": ["path"],
                "additionalProperties": false
            }
        },
        {
            "name": "diff_assets",
            "description": "Compare two .glb/.gltf files or asset pack directories and return triangle, vertex, VRAM deltas plus new/fixed validation failures and warnings.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "old_path": { "type": "string" },
                    "new_path": { "type": "string" },
                    "preset": { "type": "string" },
                    "texture_roots": { "type": "array", "items": { "type": "string" } },
                    "prefer_ktx2": { "type": "boolean" },
                    "top": { "type": "integer", "minimum": 0, "maximum": 100 }
                },
                "required": ["old_path", "new_path"],
                "additionalProperties": false
            }
        }
    ])
}

fn post_jsonrpc(host: &str, port: u16, body: &[u8]) -> Result<Option<Vec<u8>>, String> {
    let addr = format!("{host}:{port}");
    let mut stream = TcpStream::connect(&addr).map_err(|e| e.to_string())?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(35)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));

    let req = format!(
        "POST /mcp HTTP/1.1\r\n\
         Host: {addr}\r\n\
         Content-Type: application/json\r\n\
         Accept: application/json\r\n\
         Content-Length: {}\r\n\
         Connection: close\r\n\r\n",
        body.len()
    );
    stream
        .write_all(req.as_bytes())
        .map_err(|e| e.to_string())?;
    stream.write_all(body).map_err(|e| e.to_string())?;
    stream.flush().map_err(|e| e.to_string())?;

    let mut reader = BufReader::new(stream);
    let mut status_line = String::new();
    reader
        .read_line(&mut status_line)
        .map_err(|e| e.to_string())?;
    let status_code: u16 = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(500);

    let mut content_length: Option<usize> = None;
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header).map_err(|e| e.to_string())? == 0 {
            break;
        }
        let trimmed = header.trim();
        if trimmed.is_empty() {
            break;
        }
        if let Some((name, val)) = trimmed.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
            && let Ok(len) = val.trim().parse::<usize>()
        {
            content_length = Some(len);
        }
    }

    if status_code == 202 || status_code == 204 {
        return Ok(None);
    }

    const MAX_RESP_BYTES: usize = 64 * 1024 * 1024;
    let mut resp_body = Vec::new();
    if let Some(len) = content_length {
        if len > MAX_RESP_BYTES {
            return Err(format!("response body {len} bytes exceeds limit"));
        }
        resp_body.reserve_exact(len);
        reader
            .take(len as u64)
            .read_to_end(&mut resp_body)
            .map_err(|e| e.to_string())?;
    } else {
        reader
            .take(MAX_RESP_BYTES as u64)
            .read_to_end(&mut resp_body)
            .map_err(|e| e.to_string())?;
    }
    Ok(Some(resp_body))
}
