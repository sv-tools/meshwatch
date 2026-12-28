use clap::{Parser, Subcommand};
use mw_core::{
    CheckStatus, ProjectConfigCache, ResolvedPreset, ValidationPreset, export_asset, format_bytes,
    load_asset, load_asset_metadata, resolve_preset_for_asset, validate_asset,
};
use rayon::prelude::*;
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

        /// Optional validation preset file (.toml or .json)
        #[arg(long)]
        preset: Option<PathBuf>,

        /// Override maximum triangle budget
        #[arg(long)]
        budget: Option<usize>,

        /// Override soft warning triangle threshold
        #[arg(long)]
        warn_budget: Option<usize>,

        /// Override maximum material slot count
        #[arg(long)]
        max_materials: Option<usize>,

        /// Override maximum texture dimension in pixels (width & height)
        #[arg(long)]
        max_texture_res: Option<u32>,

        /// Allow open boundary edges without failing
        #[arg(long)]
        allow_open_edges: bool,

        /// Treat warnings as failures (non-zero exit code)
        #[arg(long)]
        strict: bool,

        /// Emit machine-readable JSON output
        #[arg(long)]
        json: bool,
    },

    /// Print detailed geometry, material, and texture specs without failing on rules
    Inspect {
        /// Path to the .glb or .gltf asset
        path: PathBuf,

        /// Emit machine-readable JSON output
        #[arg(long)]
        json: bool,
    },

    /// Bridge MCP JSON-RPC over stdio to a running meshwatch GUI MCP server
    Mcp {
        /// Host of the running meshwatch MCP server
        #[arg(long, default_value = "127.0.0.1")]
        host: String,

        /// Port of the running meshwatch MCP server (defaults to MESHWATCH_MCP_PORT or 7842)
        #[arg(long)]
        port: Option<u16>,
    },

    /// Convert/repack a .glb/.gltf asset to .glb (self-contained), .obj, .stl, or .ply
    Convert {
        /// Source .glb or .gltf asset path
        input: PathBuf,

        /// Destination file path (.glb, .obj, .stl, or .ply)
        output: PathBuf,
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
            max_materials,
            max_texture_res,
            allow_open_edges,
            strict,
            json,
        } => run_check(
            paths,
            recursive,
            preset,
            budget,
            warn_budget,
            max_materials,
            max_texture_res,
            allow_open_edges,
            strict,
            json,
        ),
        Command::Inspect { path, json } => run_inspect(path, json),
        Command::Mcp { host, port } => {
            let resolved_port = port
                .or_else(|| {
                    std::env::var("MESHWATCH_MCP_PORT")
                        .ok()
                        .and_then(|s| s.parse::<u16>().ok())
                })
                .unwrap_or(7842);
            run_mcp_stdio_bridge(&host, resolved_port)
        }
        Command::Convert { input, output } => run_convert(input, output),
        Command::About { json } => run_about(json),
    }
}

#[derive(Debug, Clone, Copy)]
struct CliRuleOverrides {
    budget: Option<usize>,
    warn_budget: Option<usize>,
    max_materials: Option<usize>,
    max_texture_res: Option<u32>,
    allow_open_edges: bool,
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
        if let Some(max_mats) = self.max_materials {
            preset.materials.max_materials = max_mats;
        }
        if let Some(max_res) = self.max_texture_res {
            preset.textures.max_resolution = max_res;
        }
        if self.allow_open_edges {
            preset.topology.require_watertight = false;
        }
    }
}

fn resolve_effective_preset(
    asset_path: &Path,
    explicit_preset: Option<&ValidationPreset>,
    overrides: CliRuleOverrides,
) -> Result<ResolvedPreset, String> {
    let mut resolved = match explicit_preset {
        Some(p) => ResolvedPreset {
            preset: p.clone(),
            source_path: None,
            matched_overrides: Vec::new(),
        },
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

#[allow(clippy::too_many_arguments)]
fn run_check(
    paths: Vec<PathBuf>,
    recursive: bool,
    preset_path: Option<PathBuf>,
    budget: Option<usize>,
    warn_budget: Option<usize>,
    max_materials: Option<usize>,
    max_texture_res: Option<u32>,
    allow_open_edges: bool,
    strict: bool,
    json: bool,
) -> ExitCode {
    let explicit_preset = match preset_path {
        Some(p) => match ValidationPreset::from_file(&p) {
            Ok(loaded) => Some(loaded),
            Err(err) => {
                eprintln!("error: failed to load preset {}: {err}", p.display());
                return ExitCode::from(2);
            }
        },
        None => None,
    };

    let overrides = CliRuleOverrides {
        budget,
        warn_budget,
        max_materials,
        max_texture_res,
        allow_open_edges,
    };

    let is_batch = paths.len() > 1 || paths.iter().any(|p| p.is_dir());
    if !is_batch {
        return run_check_single(&paths[0], explicit_preset.as_ref(), overrides, strict, json);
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

    run_check_batch(&files, explicit_preset.as_ref(), overrides, strict, json)
}

fn run_check_single(
    path: &Path,
    explicit_preset: Option<&ValidationPreset>,
    overrides: CliRuleOverrides,
    strict: bool,
    json: bool,
) -> ExitCode {
    let resolved = match resolve_effective_preset(path, explicit_preset, overrides) {
        Ok(r) => r,
        Err(err) => {
            eprintln!("error: {err}");
            return ExitCode::from(2);
        }
    };

    let asset = match load_asset_metadata(path) {
        Ok(a) => a,
        Err(err) => {
            eprintln!("error: failed to load {}: {err}", path.display());
            return ExitCode::from(2);
        }
    };

    let report = validate_asset(&asset, &resolved.preset);

    if json {
        let mut payload = serde_json::json!({
            "asset": asset.name,
            "path": path,
            "metrics": asset.metrics,
            "report": report,
        });
        if let Some(src) = &resolved.source_path {
            payload["preset_source"] = serde_json::json!(src);
        }
        if let Some(ov) = resolved.matched_override() {
            payload["matched_override"] = serde_json::json!(ov);
        }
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

struct BatchRow {
    path: PathBuf,
    display_name: String,
    status: CheckStatus,
    tris: Option<usize>,
    open_edges: Option<usize>,
    max_tex: Option<(u32, u32)>,
    summary: String,
    json_entry: serde_json::Value,
}

fn run_check_batch(
    files: &[PathBuf],
    explicit_preset: Option<&ValidationPreset>,
    overrides: CliRuleOverrides,
    strict: bool,
    json: bool,
) -> ExitCode {
    let mut saw_project_config = false;
    let mut config_cache = ProjectConfigCache::default();

    // Resolve presets sequentially first so ProjectConfigCache reuses directory lookups lock-free.
    let jobs: Vec<(&PathBuf, String, Result<ResolvedPreset, String>)> = files
        .iter()
        .map(|file| {
            let display_name = file
                .file_name()
                .and_then(|s| s.to_str())
                .map(str::to_string)
                .unwrap_or_else(|| file.display().to_string());

            let resolved = match explicit_preset {
                Some(p) => {
                    let mut preset = p.clone();
                    overrides.apply(&mut preset);
                    Ok(ResolvedPreset {
                        preset,
                        source_path: None,
                        matched_overrides: Vec::new(),
                    })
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
            };
            if let Ok(r) = &resolved
                && r.source_path.is_some()
            {
                saw_project_config = true;
            }
            (file, display_name, resolved)
        })
        .collect();

    // Parse & validate all assets in parallel while preserving deterministic input order.
    let rows: Vec<BatchRow> = jobs
        .into_par_iter()
        .map(|(file, display_name, resolved)| {
            let resolved = match resolved {
                Ok(r) => r,
                Err(err) => {
                    let json_entry = serde_json::json!({
                        "asset": display_name,
                        "path": file,
                        "status": CheckStatus::Fail,
                        "error": err,
                    });
                    return BatchRow {
                        path: file.clone(),
                        display_name,
                        status: CheckStatus::Fail,
                        tris: None,
                        open_edges: None,
                        max_tex: None,
                        summary: err,
                        json_entry,
                    };
                }
            };

            match load_asset_metadata(file) {
                Ok(asset) => {
                    let report = validate_asset(&asset, &resolved.preset);
                    let summary = summarize_batch_report(&report);
                    let mut json_entry = serde_json::json!({
                        "asset": asset.name,
                        "path": file,
                        "preset": report.preset_name,
                        "status": report.overall,
                        "metrics": asset.metrics,
                        "report": report,
                    });
                    if let Some(src) = &resolved.source_path {
                        json_entry["preset_source"] = serde_json::json!(src);
                    }
                    if let Some(ov) = resolved.matched_override() {
                        json_entry["matched_override"] = serde_json::json!(ov);
                    }
                    BatchRow {
                        path: file.clone(),
                        display_name,
                        status: report.overall,
                        tris: Some(asset.metrics.triangle_count),
                        open_edges: Some(asset.metrics.topology.open_edge_count),
                        max_tex: Some((
                            asset.metrics.max_texture_width,
                            asset.metrics.max_texture_height,
                        )),
                        summary,
                        json_entry,
                    }
                }
                Err(err) => {
                    let msg = format!("load error: {err}");
                    let json_entry = serde_json::json!({
                        "asset": display_name,
                        "path": file,
                        "status": CheckStatus::Fail,
                        "error": err.to_string(),
                    });
                    BatchRow {
                        path: file.clone(),
                        display_name,
                        status: CheckStatus::Fail,
                        tris: None,
                        open_edges: None,
                        max_tex: None,
                        summary: msg,
                        json_entry,
                    }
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

    let preset_label = if let Some(p) = explicit_preset {
        p.name.clone()
    } else if saw_project_config {
        "auto (.meshwatch.toml)".to_string()
    } else {
        ValidationPreset::default().name
    };

    if json {
        let payload = serde_json::json!({
            "preset": preset_label,
            "total": rows.len(),
            "passed": passed,
            "warned": warned,
            "failed": failed,
            "results": rows.iter().map(|r| &r.json_entry).collect::<Vec<_>>(),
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

fn run_inspect(path: PathBuf, json: bool) -> ExitCode {
    let asset = match load_asset_metadata(&path) {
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
            "textures": asset.textures.iter().map(|t| serde_json::json!({
                "index": t.index,
                "name": t.name,
                "width": t.width,
                "height": t.height,
                "usages": t.usages,
            })).collect::<Vec<_>>(),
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
        println!(
            "  - #{} {} ({}x{}, {}) {:?}",
            tex.index,
            tex.name.as_deref().unwrap_or("unnamed"),
            tex.width,
            tex.height,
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

    ExitCode::SUCCESS
}

fn run_convert(input: PathBuf, output: PathBuf) -> ExitCode {
    let asset = match load_asset(&input) {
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

fn run_mcp_stdio_bridge(host: &str, port: u16) -> ExitCode {
    let stdin = io::stdin();
    let mut stdout = io::stdout();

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
                if ensure_app_running(port).is_ok() {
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

    ExitCode::SUCCESS
}

fn ensure_app_running(port: u16) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let app_bin = exe.with_file_name("meshwatch");
    if !app_bin.exists() {
        return Err(format!("sibling binary not found at {}", app_bin.display()));
    }

    ProcessCommand::new(&app_bin)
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
            return Ok(());
        }
        thread::sleep(Duration::from_millis(80));
    }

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
                    "frame_camera": { "type": "boolean", "description": "Auto-frame the camera around the newly loaded asset (default true)." }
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
                    "max_materials": { "type": "integer", "minimum": 1 },
                    "max_texture_resolution": { "type": "integer", "minimum": 16 },
                    "require_watertight": { "type": "boolean" },
                    "reset_default": { "type": "boolean" }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "take_screenshot",
            "description": "Render and capture the live 3D viewport (with or without the egui HUD) as a PNG image returned directly to the AI agent, optionally saving it to disk.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "width": { "type": "integer", "minimum": 64, "maximum": 3840 },
                    "height": { "type": "integer", "minimum": 64, "maximum": 2160 },
                    "include_hud": { "type": "boolean" },
                    "save_path": { "type": "string" }
                },
                "additionalProperties": false
            }
        }
    ])
}

fn post_jsonrpc(host: &str, port: u16, body: &[u8]) -> Result<Option<Vec<u8>>, String> {
    let addr = format!("{host}:{port}");
    let mut stream = TcpStream::connect(&addr).map_err(|e| e.to_string())?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(15)));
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

    let mut resp_body = Vec::new();
    if let Some(len) = content_length {
        resp_body.resize(len, 0);
        reader
            .read_exact(&mut resp_body)
            .map_err(|e| e.to_string())?;
    } else {
        reader
            .read_to_end(&mut resp_body)
            .map_err(|e| e.to_string())?;
    }
    Ok(Some(resp_body))
}
