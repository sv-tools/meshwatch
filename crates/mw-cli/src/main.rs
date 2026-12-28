use clap::{Parser, Subcommand};
use mw_core::{CheckStatus, ValidationPreset, export_asset, load_asset, validate_asset};
use std::io::{self, BufRead, BufReader, IsTerminal, Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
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
    /// Validate a .glb/.gltf asset against a budget & topology preset
    Check {
        /// Path to the .glb or .gltf asset
        path: PathBuf,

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
            path,
            preset,
            budget,
            warn_budget,
            max_materials,
            max_texture_res,
            allow_open_edges,
            strict,
            json,
        } => run_check(
            path,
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

#[allow(clippy::too_many_arguments)]
fn run_check(
    path: PathBuf,
    preset_path: Option<PathBuf>,
    budget: Option<usize>,
    warn_budget: Option<usize>,
    max_materials: Option<usize>,
    max_texture_res: Option<u32>,
    allow_open_edges: bool,
    strict: bool,
    json: bool,
) -> ExitCode {
    let mut preset = match preset_path {
        Some(p) => match ValidationPreset::from_file(&p) {
            Ok(loaded) => loaded,
            Err(err) => {
                eprintln!("error: failed to load preset {}: {err}", p.display());
                return ExitCode::from(2);
            }
        },
        None => ValidationPreset::default(),
    };

    if let Some(max_tris) = budget {
        preset.geometry.max_triangles = max_tris;
        if preset.geometry.warn_triangles > max_tris {
            preset.geometry.warn_triangles = max_tris;
        }
    }
    if let Some(warn_tris) = warn_budget {
        preset.geometry.warn_triangles = warn_tris;
    }
    if let Some(max_mats) = max_materials {
        preset.materials.max_materials = max_mats;
    }
    if let Some(max_res) = max_texture_res {
        preset.textures.max_resolution = max_res;
    }
    if allow_open_edges {
        preset.topology.require_watertight = false;
    }

    let asset = match load_asset(&path) {
        Ok(a) => a,
        Err(err) => {
            eprintln!("error: failed to load {}: {err}", path.display());
            return ExitCode::from(2);
        }
    };

    let report = validate_asset(&asset, &preset);

    if json {
        let payload = serde_json::json!({
            "asset": asset.name,
            "path": path,
            "metrics": asset.metrics,
            "report": report,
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
            "Materials:  {} | Textures: {} (max {}x{})",
            asset.metrics.material_count,
            asset.metrics.texture_count,
            asset.metrics.max_texture_width,
            asset.metrics.max_texture_height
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

fn run_inspect(path: PathBuf, json: bool) -> ExitCode {
    let asset = match load_asset(&path) {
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
            "description": "Change render channel mode and visual overlays in the viewer.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "render_mode": { "type": "string", "enum": ["pbr_lit", "base_color", "normal", "metallic", "roughness", "emissive", "ao", "uvs", "clay", "backfaces"] },
                    "show_wireframe": { "type": "boolean" },
                    "show_grid": { "type": "boolean" },
                    "show_open_edges": { "type": "boolean" },
                    "show_inspector": { "type": "boolean" }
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
