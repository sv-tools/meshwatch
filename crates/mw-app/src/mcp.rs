use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::mpsc::{self, Sender, SyncSender};
use std::thread;
use std::time::Duration;
use winit::event_loop::EventLoopProxy;

pub const DEFAULT_MCP_PORT: u16 = 7842;

#[cfg(target_os = "macos")]
#[derive(Debug, Clone, Copy)]
pub enum MenuExportKind {
    Glb,
    Obj,
    Stl,
    Ply,
    ScreenshotPng,
    ReportCardPng,
    ReportJson,
}

pub struct LoadedBackgroundAsset {
    pub asset: mw_core::LoadedAsset,
    pub resolved_preset: mw_core::ResolvedPreset,
    pub preset_error: Option<String>,
    pub report: mw_core::ValidationReport,
}

pub struct BackgroundLoadResult {
    pub request_id: u64,
    pub path: PathBuf,
    pub canonical_path: PathBuf,
    pub frame_camera: bool,
    pub hot_reload_tab_id: Option<u64>,
    pub result: Result<LoadedBackgroundAsset, String>,
}

impl std::fmt::Debug for BackgroundLoadResult {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BackgroundLoadResult")
            .field("request_id", &self.request_id)
            .field("path", &self.path)
            .field("frame_camera", &self.frame_camera)
            .field("hot_reload_tab_id", &self.hot_reload_tab_id)
            .field("ok", &self.result.is_ok())
            .finish()
    }
}

#[derive(Debug)]
pub enum AppEvent {
    Mcp(McpRequest),
    HotReloadTab(u64),
    AssetLoaded(Box<BackgroundLoadResult>),
    #[cfg(target_os = "macos")]
    OpenFiles(Vec<PathBuf>),
    #[cfg(target_os = "macos")]
    ExportActive {
        kind: MenuExportKind,
        path: PathBuf,
    },
    #[cfg(target_os = "macos")]
    ReloadActive,
    #[cfg(target_os = "macos")]
    CloseActiveTab,
    #[cfg(target_os = "macos")]
    ClearRecentFiles,
    #[cfg(target_os = "macos")]
    ShowLicenseDialog,
}

#[derive(Debug)]
pub struct McpRequest {
    pub command: McpCommand,
    pub reply: SyncSender<Result<McpToolOutput, String>>,
}

#[derive(Debug)]
pub enum McpCommand {
    GetState,
    LoadAsset {
        path: PathBuf,
        frame_camera: bool,
        preset: Option<PathBuf>,
        texture_roots: Vec<PathBuf>,
        prefer_ktx2: Option<bool>,
    },
    AttachTexture {
        path: PathBuf,
        channel: Option<String>,
        material_index: Option<usize>,
    },
    SelectTab {
        tab_id: Option<u64>,
        index: Option<usize>,
        name: Option<String>,
    },
    CloseTab {
        tab_id: Option<u64>,
        index: Option<usize>,
        all: bool,
    },
    SetView {
        render_mode: Option<String>,
        show_wireframe: Option<bool>,
        show_grid: Option<bool>,
        show_open_edges: Option<bool>,
        show_bounds: Option<bool>,
        show_inspector: Option<bool>,
        lighting_preset: Option<String>,
        background_preset: Option<String>,
        turntable: Option<bool>,
    },
    SetCamera {
        preset: Option<String>,
        yaw_rad: Option<f32>,
        pitch_rad: Option<f32>,
        distance: Option<f32>,
        target: Option<[f32; 3]>,
        frame: bool,
    },
    SetValidationRules {
        max_triangles: Option<usize>,
        warn_triangles: Option<usize>,
        max_vertices: Option<usize>,
        warn_vertices: Option<usize>,
        max_materials: Option<usize>,
        max_texture_resolution: Option<u32>,
        require_watertight: Option<bool>,
        max_non_manifold_edges: Option<usize>,
        max_degenerate_triangles: Option<usize>,
        reset_default: bool,
    },
    TakeScreenshot {
        width: Option<u32>,
        height: Option<u32>,
        include_hud: bool,
        show_grid: Option<bool>,
        show_open_edges: Option<bool>,
        tight_frame: Option<bool>,
        render_modes: Vec<String>,
        camera_presets: Vec<String>,
        save_path: Option<PathBuf>,
    },
    InspectContactSheet {
        path: PathBuf,
        preset: Option<PathBuf>,
        texture_roots: Vec<PathBuf>,
        prefer_ktx2: Option<bool>,
        width: Option<u32>,
        height: Option<u32>,
        show_grid: Option<bool>,
        show_open_edges: Option<bool>,
        tight_frame: Option<bool>,
        render_modes: Vec<String>,
        camera_presets: Vec<String>,
        save_path: Option<PathBuf>,
    },
    DiffAssets {
        old_path: PathBuf,
        new_path: PathBuf,
        preset: Option<PathBuf>,
        texture_roots: Vec<PathBuf>,
        prefer_ktx2: bool,
        top: usize,
    },
}

#[derive(Debug)]
pub enum McpToolOutput {
    Json(Value),
    Screenshot { png_bytes: Vec<u8>, summary: Value },
}

#[derive(Clone)]
enum McpDispatcher {
    EventLoop(EventLoopProxy<AppEvent>),
    Channel(Sender<McpRequest>),
}

/// Starts a lightweight local Streamable HTTP MCP server on `127.0.0.1:<port>` backed by a winit EventLoop.
pub fn spawn_mcp_server(port: u16, proxy: EventLoopProxy<AppEvent>) -> Result<u16, String> {
    spawn_mcp_server_with_dispatcher(port, McpDispatcher::EventLoop(proxy))
}

/// Starts the local Streamable HTTP MCP server on `127.0.0.1:<port>` for `--headless` offscreen mode.
pub fn spawn_mcp_server_headless(port: u16, tx: Sender<McpRequest>) -> Result<u16, String> {
    spawn_mcp_server_with_dispatcher(port, McpDispatcher::Channel(tx))
}

fn spawn_mcp_server_with_dispatcher(port: u16, dispatcher: McpDispatcher) -> Result<u16, String> {
    let listener = TcpListener::bind(("127.0.0.1", port))
        .map_err(|e| format!("failed to bind MCP server on 127.0.0.1:{port}: {e}"))?;
    let bound_port = listener.local_addr().map(|a| a.port()).unwrap_or(port);

    thread::Builder::new()
        .name("meshwatch-mcp".to_string())
        .spawn(move || {
            for stream in listener.incoming().flatten() {
                let disp = dispatcher.clone();
                thread::spawn(move || {
                    let _ = handle_connection(stream, disp, bound_port);
                });
            }
        })
        .map_err(|e| format!("failed to spawn MCP server thread: {e}"))?;

    Ok(bound_port)
}

fn handle_connection(
    mut stream: TcpStream,
    dispatcher: McpDispatcher,
    port: u16,
) -> std::io::Result<()> {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));

    let mut reader = BufReader::new(stream.try_clone()?);
    let mut request_line = String::new();
    if reader.read_line(&mut request_line)? == 0 {
        return Ok(());
    }

    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let raw_path = parts.next().unwrap_or("/");
    let path = raw_path.split('?').next().unwrap_or("/");

    let mut content_length = 0usize;
    let mut line = String::new();
    loop {
        line.clear();
        if reader.read_line(&mut line)? == 0 {
            break;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            break;
        }
        if let Some((name, val)) = trimmed.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
            && let Ok(len) = val.trim().parse::<usize>()
        {
            content_length = len;
        }
    }

    const MAX_MCP_BODY_BYTES: usize = 8 * 1024 * 1024;
    if content_length > MAX_MCP_BODY_BYTES {
        let resp = jsonrpc_error(
            Value::Null,
            -32600,
            format!("request body {content_length} bytes exceeds {MAX_MCP_BODY_BYTES} byte limit"),
        );
        return write_http_response(
            &mut stream,
            "413 Payload Too Large",
            "application/json",
            resp.to_string().as_bytes(),
        );
    }

    let mut body = vec![0u8; content_length];
    if !body.is_empty() {
        reader.read_exact(&mut body)?;
    }

    match (method, path) {
        ("OPTIONS", _) => write_http_response(&mut stream, "204 No Content", "text/plain", b""),
        ("GET", "/health") => {
            let payload = json!({
                "status": "ok",
                "server": "meshwatch",
                "mcp_url": format!("http://127.0.0.1:{port}/mcp"),
            });
            write_http_response(
                &mut stream,
                "200 OK",
                "application/json",
                payload.to_string().as_bytes(),
            )
        }
        ("DELETE", "/mcp") => write_http_response(&mut stream, "204 No Content", "text/plain", b""),
        ("POST", "/mcp") | ("POST", "/") => {
            let req: Value = match serde_json::from_slice(&body) {
                Ok(v) => v,
                Err(err) => {
                    let resp = jsonrpc_error(Value::Null, -32700, format!("Parse error: {err}"));
                    return write_http_response(
                        &mut stream,
                        "400 Bad Request",
                        "application/json",
                        resp.to_string().as_bytes(),
                    );
                }
            };

            match handle_jsonrpc(&req, &dispatcher) {
                Some(resp) => write_http_response(
                    &mut stream,
                    "200 OK",
                    "application/json",
                    resp.to_string().as_bytes(),
                ),
                None => write_http_response(&mut stream, "202 Accepted", "text/plain", b""),
            }
        }
        _ => write_http_response(
            &mut stream,
            "404 Not Found",
            "application/json",
            br#"{"error":"not found; POST JSON-RPC 2.0 to /mcp"}"#,
        ),
    }
}

fn write_http_response(
    stream: &mut TcpStream,
    status: &str,
    content_type: &str,
    body: &[u8],
) -> std::io::Result<()> {
    let headers = format!(
        "HTTP/1.1 {status}\r\n\
         Content-Type: {content_type}\r\n\
         Content-Length: {}\r\n\
         Mcp-Session-Id: meshwatch-local\r\n\
         Access-Control-Allow-Origin: *\r\n\
         Access-Control-Allow-Methods: GET, POST, DELETE, OPTIONS\r\n\
         Access-Control-Allow-Headers: Content-Type, Accept, Mcp-Session-Id, MCP-Protocol-Version\r\n\
         Connection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(headers.as_bytes())?;
    stream.write_all(body)?;
    stream.flush()
}

fn handle_jsonrpc(req: &Value, dispatcher: &McpDispatcher) -> Option<Value> {
    let method = req.get("method").and_then(Value::as_str).unwrap_or("");
    let id = req.get("id").cloned();

    // JSON-RPC notifications have no "id" and expect no response payload.
    if id.is_none() || method == "notifications/initialized" || method == "notifications/cancelled"
    {
        return None;
    }
    let id = id.unwrap();

    match method {
        "initialize" => {
            let client_version = req
                .pointer("/params/protocolVersion")
                .and_then(Value::as_str)
                .unwrap_or("2025-03-26");
            Some(jsonrpc_ok(
                id,
                json!({
                    "protocolVersion": client_version,
                    "capabilities": {
                        "tools": {
                            "listChanged": false
                        }
                    },
                    "serverInfo": {
                        "name": "meshwatch",
                        "version": env!("CARGO_PKG_VERSION")
                    },
                    "instructions": "Control the live meshwatch .glb/.gltf 3D asset inspector: load assets, orbit/preset the camera, toggle PBR channels/wireframe/grid/open-edge overlays, adjust validation rules, and capture PNG screenshots to visually inspect the model."
                }),
            ))
        }
        "ping" => Some(jsonrpc_ok(id, json!({}))),
        "tools/list" => Some(jsonrpc_ok(id, json!({ "tools": tool_definitions() }))),
        "tools/call" => {
            let tool_name = req
                .pointer("/params/name")
                .and_then(Value::as_str)
                .unwrap_or("");
            let args = req
                .pointer("/params/arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));

            let cmd = match parse_tool_call(tool_name, &args) {
                Ok(c) => c,
                Err(msg) => {
                    return Some(jsonrpc_ok(
                        id,
                        json!({
                            "content": [{ "type": "text", "text": msg }],
                            "isError": true
                        }),
                    ));
                }
            };

            let result = dispatch_to_app(dispatcher, cmd);
            let payload = match result {
                Ok(McpToolOutput::Json(val)) => json!({
                    "content": [{
                        "type": "text",
                        "text": serde_json::to_string_pretty(&val).unwrap_or_else(|_| val.to_string())
                    }],
                    "isError": false
                }),
                Ok(McpToolOutput::Screenshot { png_bytes, summary }) => {
                    let b64 = encode_base64(&png_bytes);
                    json!({
                        "content": [
                            {
                                "type": "image",
                                "data": b64,
                                "mimeType": "image/png"
                            },
                            {
                                "type": "text",
                                "text": serde_json::to_string_pretty(&summary).unwrap_or_else(|_| summary.to_string())
                            }
                        ],
                        "isError": false
                    })
                }
                Err(err) => json!({
                    "content": [{ "type": "text", "text": err }],
                    "isError": true
                }),
            };
            Some(jsonrpc_ok(id, payload))
        }
        _ => Some(jsonrpc_error(
            id,
            -32601,
            format!("Method not found: {method}"),
        )),
    }
}

fn dispatch_to_app(
    dispatcher: &McpDispatcher,
    command: McpCommand,
) -> Result<McpToolOutput, String> {
    let (tx, rx) = mpsc::sync_channel(1);
    let req = McpRequest { command, reply: tx };
    match dispatcher {
        McpDispatcher::EventLoop(proxy) => proxy
            .send_event(AppEvent::Mcp(req))
            .map_err(|_| "meshwatch event loop is closed".to_string())?,
        McpDispatcher::Channel(sender) => sender
            .send(req)
            .map_err(|_| "meshwatch headless loop is closed".to_string())?,
    }
    rx.recv_timeout(Duration::from_secs(30))
        .map_err(|e| format!("timed out waiting for meshwatch response: {e}"))?
}

fn parse_tool_call(name: &str, args: &Value) -> Result<McpCommand, String> {
    match name {
        "get_state" => Ok(McpCommand::GetState),
        "load_asset" => {
            let path = args
                .get("path")
                .and_then(Value::as_str)
                .ok_or_else(|| "missing required string argument 'path'".to_string())?;
            let frame_camera = args
                .get("frame_camera")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            let texture_roots = args
                .get("texture_roots")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(PathBuf::from)
                        .collect()
                })
                .unwrap_or_default();
            let preset = args
                .get("preset")
                .and_then(Value::as_str)
                .map(PathBuf::from);
            let prefer_ktx2 = args.get("prefer_ktx2").and_then(Value::as_bool);
            Ok(McpCommand::LoadAsset {
                path: PathBuf::from(path),
                frame_camera,
                preset,
                texture_roots,
                prefer_ktx2,
            })
        }
        "attach_texture" => {
            let path = args
                .get("path")
                .and_then(Value::as_str)
                .ok_or_else(|| "missing required string argument 'path'".to_string())?;
            Ok(McpCommand::AttachTexture {
                path: PathBuf::from(path),
                channel: args
                    .get("channel")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                material_index: args
                    .get("material_index")
                    .and_then(Value::as_u64)
                    .map(|v| v as usize),
            })
        }
        "select_tab" => Ok(McpCommand::SelectTab {
            tab_id: args.get("tab_id").and_then(Value::as_u64),
            index: args
                .get("index")
                .and_then(Value::as_u64)
                .map(|v| v as usize),
            name: args.get("name").and_then(Value::as_str).map(str::to_string),
        }),
        "close_tab" => Ok(McpCommand::CloseTab {
            tab_id: args.get("tab_id").and_then(Value::as_u64),
            index: args
                .get("index")
                .and_then(Value::as_u64)
                .map(|v| v as usize),
            all: args.get("all").and_then(Value::as_bool).unwrap_or(false),
        }),
        "set_view" => Ok(McpCommand::SetView {
            render_mode: args
                .get("render_mode")
                .and_then(Value::as_str)
                .map(str::to_string),
            show_wireframe: args.get("show_wireframe").and_then(Value::as_bool),
            show_grid: args.get("show_grid").and_then(Value::as_bool),
            show_open_edges: args.get("show_open_edges").and_then(Value::as_bool),
            show_bounds: args.get("show_bounds").and_then(Value::as_bool),
            show_inspector: args.get("show_inspector").and_then(Value::as_bool),
            lighting_preset: args
                .get("lighting_preset")
                .and_then(Value::as_str)
                .map(str::to_string),
            background_preset: args
                .get("background_preset")
                .and_then(Value::as_str)
                .map(str::to_string),
            turntable: args.get("turntable").and_then(Value::as_bool),
        }),
        "set_camera" => {
            let yaw_rad = args
                .get("yaw_deg")
                .and_then(Value::as_f64)
                .map(|d| (d as f32).to_radians())
                .or_else(|| args.get("yaw").and_then(Value::as_f64).map(|r| r as f32));
            let pitch_rad = args
                .get("pitch_deg")
                .and_then(Value::as_f64)
                .map(|d| (d as f32).to_radians())
                .or_else(|| args.get("pitch").and_then(Value::as_f64).map(|r| r as f32));
            let distance = args
                .get("distance")
                .and_then(Value::as_f64)
                .map(|d| d as f32);
            let target = match args.get("target").and_then(Value::as_array) {
                Some(arr) if arr.len() == 3 => {
                    let x = arr[0].as_f64().ok_or("target[0] must be a number")? as f32;
                    let y = arr[1].as_f64().ok_or("target[1] must be a number")? as f32;
                    let z = arr[2].as_f64().ok_or("target[2] must be a number")? as f32;
                    Some([x, y, z])
                }
                Some(_) => return Err("'target' must be a 3-element [x, y, z] array".to_string()),
                None => None,
            };
            Ok(McpCommand::SetCamera {
                preset: args
                    .get("preset")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                yaw_rad,
                pitch_rad,
                distance,
                target,
                frame: args.get("frame").and_then(Value::as_bool).unwrap_or(false),
            })
        }
        "set_validation_rules" => Ok(McpCommand::SetValidationRules {
            max_triangles: args
                .get("max_triangles")
                .and_then(Value::as_u64)
                .map(|v| v as usize),
            warn_triangles: args
                .get("warn_triangles")
                .and_then(Value::as_u64)
                .map(|v| v as usize),
            max_vertices: args
                .get("max_vertices")
                .and_then(Value::as_u64)
                .map(|v| v as usize),
            warn_vertices: args
                .get("warn_vertices")
                .and_then(Value::as_u64)
                .map(|v| v as usize),
            max_materials: args
                .get("max_materials")
                .and_then(Value::as_u64)
                .map(|v| v as usize),
            max_texture_resolution: args
                .get("max_texture_resolution")
                .and_then(Value::as_u64)
                .map(|v| v as u32),
            require_watertight: args.get("require_watertight").and_then(Value::as_bool),
            max_non_manifold_edges: args
                .get("max_non_manifold_edges")
                .and_then(Value::as_u64)
                .map(|v| v as usize),
            max_degenerate_triangles: args
                .get("max_degenerate_triangles")
                .and_then(Value::as_u64)
                .map(|v| v as usize),
            reset_default: args
                .get("reset_default")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        }),
        "take_screenshot" => {
            let render_modes = args
                .get("render_modes")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            let camera_presets = args
                .get("camera_presets")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            Ok(McpCommand::TakeScreenshot {
                width: args.get("width").and_then(Value::as_u64).map(|v| v as u32),
                height: args.get("height").and_then(Value::as_u64).map(|v| v as u32),
                include_hud: args
                    .get("include_hud")
                    .and_then(Value::as_bool)
                    .unwrap_or(true),
                show_grid: args.get("show_grid").and_then(Value::as_bool),
                show_open_edges: args.get("show_open_edges").and_then(Value::as_bool),
                tight_frame: args.get("tight_frame").and_then(Value::as_bool),
                render_modes,
                camera_presets,
                save_path: args
                    .get("save_path")
                    .and_then(Value::as_str)
                    .map(PathBuf::from),
            })
        }
        "inspect_contact_sheet" => {
            let path = args
                .get("path")
                .and_then(Value::as_str)
                .ok_or_else(|| "missing required string argument 'path'".to_string())?;
            let preset = args
                .get("preset")
                .and_then(Value::as_str)
                .map(PathBuf::from);
            let texture_roots = args
                .get("texture_roots")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(PathBuf::from)
                        .collect()
                })
                .unwrap_or_default();
            let render_modes = args
                .get("render_modes")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            let camera_presets = args
                .get("camera_presets")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            Ok(McpCommand::InspectContactSheet {
                path: PathBuf::from(path),
                preset,
                texture_roots,
                prefer_ktx2: args.get("prefer_ktx2").and_then(Value::as_bool),
                width: args.get("width").and_then(Value::as_u64).map(|v| v as u32),
                height: args.get("height").and_then(Value::as_u64).map(|v| v as u32),
                show_grid: args.get("show_grid").and_then(Value::as_bool),
                show_open_edges: args.get("show_open_edges").and_then(Value::as_bool),
                tight_frame: args.get("tight_frame").and_then(Value::as_bool),
                render_modes,
                camera_presets,
                save_path: args
                    .get("save_path")
                    .and_then(Value::as_str)
                    .map(PathBuf::from),
            })
        }
        "diff_assets" => {
            let old_path = args
                .get("old_path")
                .and_then(Value::as_str)
                .ok_or_else(|| "missing required string argument 'old_path'".to_string())?;
            let new_path = args
                .get("new_path")
                .and_then(Value::as_str)
                .ok_or_else(|| "missing required string argument 'new_path'".to_string())?;
            let texture_roots = args
                .get("texture_roots")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(PathBuf::from)
                        .collect()
                })
                .unwrap_or_default();
            Ok(McpCommand::DiffAssets {
                old_path: PathBuf::from(old_path),
                new_path: PathBuf::from(new_path),
                preset: args
                    .get("preset")
                    .and_then(Value::as_str)
                    .map(PathBuf::from),
                texture_roots,
                prefer_ktx2: args
                    .get("prefer_ktx2")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                top: args
                    .get("top")
                    .and_then(Value::as_u64)
                    .map(|v| v as usize)
                    .unwrap_or(5),
            })
        }
        other => Err(format!("unknown tool: {other}")),
    }
}

fn tool_definitions() -> Value {
    json!([
        {
            "name": "get_state",
            "description": "Get the current meshwatch viewer state: loaded asset metrics, bounding box, topology stats, validation report, camera parameters, and view toggles.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }
        },
        {
            "name": "load_asset",
            "description": "Open a .glb or .gltf asset from a local file path in a tab (reusing and reloading its existing tab if that path is already open) and run validation.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": {
                        "type": "string",
                        "description": "Path to a .glb or .gltf file on disk."
                    },
                    "frame_camera": {
                        "type": "boolean",
                        "description": "Auto-frame the camera around the newly loaded asset (default true)."
                    },
                    "preset": {
                        "type": "string",
                        "description": "Optional .meshwatch.toml (supports [[overrides]] globs for assets outside the config directory) or .json preset file."
                    },
                    "texture_roots": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Optional extra root directories searched for external texture URIs (in addition to [textures] search_roots in .meshwatch.toml)."
                    },
                    "prefer_ktx2": {
                        "type": "boolean",
                        "description": "Prefer a sibling .ktx2 texture when glTF references .png/.jpg (overrides .meshwatch.toml [textures] prefer_ktx2 when set)."
                    }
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
                    "path": {
                        "type": "string",
                        "description": "Path to a .png or .jpg texture file on disk."
                    },
                    "channel": {
                        "type": "string",
                        "enum": ["auto", "base_color", "normal", "metallic_roughness", "occlusion", "emissive"],
                        "description": "Target PBR texture slot (default 'auto' infers from filename suffix such as _albedo, _normal, _orm)."
                    },
                    "material_index": {
                        "type": "integer",
                        "minimum": 0,
                        "description": "Optional target material index (omit to apply to all materials)."
                    }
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
                    "tab_id": { "type": "integer", "minimum": 1, "description": "Unique tab ID from get_state." },
                    "index": { "type": "integer", "minimum": 0, "description": "0-based tab index." },
                    "name": { "type": "string", "description": "Asset filename or substring match." }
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
                    "all": { "type": "boolean", "description": "Close all open tabs." }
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
                    "render_mode": {
                        "type": "string",
                        "enum": ["pbr_lit", "base_color", "normal", "metallic", "roughness", "emissive", "ao", "uvs", "uv_checker", "clay", "backfaces"],
                        "description": "Active PBR shading or isolated channel/diagnostic view."
                    },
                    "show_wireframe": {
                        "type": "boolean",
                        "description": "Toggle triangle wireframe overlay."
                    },
                    "show_grid": {
                        "type": "boolean",
                        "description": "Toggle 1m floor grid and XYZ orientation axes."
                    },
                    "show_open_edges": {
                        "type": "boolean",
                        "description": "Toggle red open-edge and amber non-manifold edge highlights."
                    },
                    "show_bounds": {
                        "type": "boolean",
                        "description": "Toggle 3D bounding-box wireframe overlay."
                    },
                    "show_inspector": {
                        "type": "boolean",
                        "description": "Show or hide the right-hand inspector & validation panel."
                    },
                    "lighting_preset": {
                        "type": "string",
                        "enum": ["studio", "rim", "flat"],
                        "description": "Procedural studio lighting rig preset."
                    },
                    "background_preset": {
                        "type": "string",
                        "enum": ["dark", "gray", "light"],
                        "description": "Viewport backdrop color preset."
                    },
                    "turntable": {
                        "type": "boolean",
                        "description": "Toggle continuous smooth turntable yaw rotation."
                    }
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
                    "preset": {
                        "type": "string",
                        "enum": ["front", "back", "left", "right", "top", "bottom", "iso"],
                        "description": "Standard viewpoint angle (+Z front, Y-up)."
                    },
                    "yaw_deg": {
                        "type": "number",
                        "description": "Horizontal orbit angle in degrees (0 = +Z front, 90 = +X right)."
                    },
                    "pitch_deg": {
                        "type": "number",
                        "description": "Vertical elevation angle in degrees (-85 to +85)."
                    },
                    "yaw": {
                        "type": "number",
                        "description": "Horizontal orbit angle in radians (overridden if yaw_deg is provided)."
                    },
                    "pitch": {
                        "type": "number",
                        "description": "Vertical elevation angle in radians (overridden if pitch_deg is provided)."
                    },
                    "distance": {
                        "type": "number",
                        "description": "Distance from camera to orbit target in meters."
                    },
                    "target": {
                        "type": "array",
                        "items": { "type": "number" },
                        "minItems": 3,
                        "maxItems": 3,
                        "description": "Orbit target position [x, y, z] in meters."
                    },
                    "frame": {
                        "type": "boolean",
                        "description": "Auto-frame the camera around the currently loaded asset before applying any angle overrides."
                    }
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
                    "reset_default": {
                        "type": "boolean",
                        "description": "Reset all rules back to the default game asset preset."
                    }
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
                    "width": {
                        "type": "integer",
                        "minimum": 64,
                        "maximum": 3840,
                        "description": "Output image width in pixels (single view: 64..=3840, default window width; multi-view contact sheet: per-tile width 128..=1920, default 640)."
                    },
                    "height": {
                        "type": "integer",
                        "minimum": 64,
                        "maximum": 2160,
                        "description": "Output image height in pixels (single view: 64..=2160, default window height; multi-view contact sheet: per-tile height 128..=1920, default 480)."
                    },
                    "include_hud": {
                        "type": "boolean",
                        "description": "Include the toolbar and inspector HUD overlay on single-view captures (default true; set false for a clean 3D-only render). Ignored on multi-view contact sheets."
                    },
                    "show_grid": {
                        "type": "boolean",
                        "description": "Override visibility of the 1m floor grid and XYZ axes for this capture only (does not alter live viewer state)."
                    },
                    "show_open_edges": {
                        "type": "boolean",
                        "description": "Override visibility of red open-edge and amber non-manifold edge lines for this capture only. On contact sheets, defaults to false when the active preset allows open edges (require_watertight = false)."
                    },
                    "tight_frame": {
                        "type": "boolean",
                        "description": "Tightly frame the active model's bounding box to fill ~86% of the tile/frame (default true on multi-view contact sheets, false on single-view captures)."
                    },
                    "render_modes": {
                        "type": "array",
                        "items": {
                            "type": "string",
                            "enum": ["pbr_lit", "base_color", "normal", "metallic", "roughness", "emissive", "ao", "uvs", "uv_checker", "clay", "backfaces"]
                        },
                        "description": "Optional list of render modes to render side-by-side in a single labeled contact sheet PNG (e.g. ['pbr_lit', 'base_color', 'normal', 'roughness'])."
                    },
                    "camera_presets": {
                        "type": "array",
                        "items": {
                            "type": "string",
                            "enum": ["front", "back", "left", "right", "top", "bottom", "iso"]
                        },
                        "description": "Optional list of camera presets to capture in a single labeled contact sheet PNG. When combined with render_modes, produces a camera-rows x mode-columns grid (up to 16 tiles)."
                    },
                    "save_path": {
                        "type": "string",
                        "description": "Optional file path where the captured PNG will also be saved."
                    }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "inspect_contact_sheet",
            "description": "One-call visual QA tool: loads and validates a .glb/.gltf asset, renders a tightly-framed labeled multi-view contact sheet PNG (defaulting to pbr_lit, normal, roughness, uv_checker with grid hidden), and returns the PNG image alongside validation report, metrics, textures, and an actionable fix_plan.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Path to a .glb or .gltf file on disk." },
                    "preset": { "type": "string", "description": "Optional .meshwatch.toml (supports [[overrides]] globs for external packs) or .json preset file." },
                    "texture_roots": { "type": "array", "items": { "type": "string" } },
                    "prefer_ktx2": { "type": "boolean" },
                    "width": { "type": "integer", "minimum": 128, "maximum": 1920, "description": "Per-tile width in pixels (default 640)." },
                    "height": { "type": "integer", "minimum": 128, "maximum": 1920, "description": "Per-tile height in pixels (default 480)." },
                    "show_grid": { "type": "boolean", "description": "Show 1m floor grid and XYZ axes (default false for clean contact sheets)." },
                    "show_open_edges": { "type": "boolean", "description": "Show red open-edge and amber non-manifold lines (defaults to false when the resolved preset has require_watertight = false)." },
                    "tight_frame": { "type": "boolean", "description": "Tightly frame the model in each tile (default true)." },
                    "render_modes": {
                        "type": "array",
                        "items": {
                            "type": "string",
                            "enum": ["pbr_lit", "base_color", "normal", "metallic", "roughness", "emissive", "ao", "uvs", "uv_checker", "clay", "backfaces"]
                        }
                    },
                    "camera_presets": {
                        "type": "array",
                        "items": {
                            "type": "string",
                            "enum": ["front", "back", "left", "right", "top", "bottom", "iso"]
                        }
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
                    "old_path": { "type": "string", "description": "Baseline (old) file or pack directory." },
                    "new_path": { "type": "string", "description": "Updated (new) file or pack directory." },
                    "preset": { "type": "string", "description": "Optional .meshwatch.toml or preset file path." },
                    "texture_roots": { "type": "array", "items": { "type": "string" } },
                    "prefer_ktx2": { "type": "boolean" },
                    "top": { "type": "integer", "minimum": 0, "maximum": 100, "description": "Max top triangle/VRAM deltas to list (default 5)." }
                },
                "required": ["old_path", "new_path"],
                "additionalProperties": false
            }
        }
    ])
}

fn jsonrpc_ok(id: Value, result: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result
    })
}

fn jsonrpc_error(id: Value, code: i32, message: String) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": message
        }
    })
}

fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    let (chunks, rem) = input.as_chunks::<3>();
    for &[a, b, c] in chunks {
        let n = ((a as u32) << 16) | ((b as u32) << 8) | (c as u32);
        out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 6) & 0x3f) as usize] as char);
        out.push(TABLE[(n & 0x3f) as usize] as char);
    }
    match *rem {
        [a] => {
            let n = (a as u32) << 16;
            out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
            out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
            out.push('=');
            out.push('=');
        }
        [a, b] => {
            let n = ((a as u32) << 16) | ((b as u32) << 8);
            out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
            out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
            out.push(TABLE[((n >> 6) & 0x3f) as usize] as char);
            out.push('=');
        }
        _ => {}
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_encodes_rfc4648_vectors() {
        assert_eq!(encode_base64(b""), "");
        assert_eq!(encode_base64(b"f"), "Zg==");
        assert_eq!(encode_base64(b"fo"), "Zm8=");
        assert_eq!(encode_base64(b"foo"), "Zm9v");
        assert_eq!(encode_base64(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn parse_tool_calls_accepts_camera_and_screenshot_args() {
        let cmd = parse_tool_call(
            "set_camera",
            &json!({ "preset": "front", "yaw_deg": 45.0, "frame": true }),
        )
        .unwrap();
        assert!(matches!(
            cmd,
            McpCommand::SetCamera {
                preset: Some(_),
                yaw_rad: Some(_),
                frame: true,
                ..
            }
        ));

        let shot = parse_tool_call(
            "take_screenshot",
            &json!({
                "width": 800,
                "height": 600,
                "include_hud": false,
                "show_grid": false,
                "show_open_edges": false,
                "tight_frame": true,
                "render_modes": ["pbr_lit", "normal"],
                "camera_presets": ["front", "back"]
            }),
        )
        .unwrap();
        assert!(matches!(
            shot,
            McpCommand::TakeScreenshot {
                width: Some(800),
                height: Some(600),
                include_hud: false,
                show_grid: Some(false),
                show_open_edges: Some(false),
                tight_frame: Some(true),
                ref render_modes,
                ref camera_presets,
                save_path: None
            } if render_modes == &["pbr_lit", "normal"] && camera_presets == &["front", "back"]
        ));

        let view = parse_tool_call(
            "set_view",
            &json!({
                "render_mode": "uv_checker",
                "show_bounds": true,
                "lighting_preset": "rim",
                "background_preset": "gray",
                "turntable": true
            }),
        )
        .unwrap();
        assert!(matches!(
            view,
            McpCommand::SetView {
                render_mode: Some(_),
                show_bounds: Some(true),
                lighting_preset: Some(_),
                background_preset: Some(_),
                turntable: Some(true),
                ..
            }
        ));

        let sheet = parse_tool_call(
            "inspect_contact_sheet",
            &json!({
                "path": "/tmp/model.glb",
                "preset": "/tmp/.meshwatch.toml",
                "show_open_edges": false,
                "show_grid": false
            }),
        )
        .unwrap();
        assert!(matches!(
            sheet,
            McpCommand::InspectContactSheet {
                ref path,
                preset: Some(ref p),
                show_grid: Some(false),
                show_open_edges: Some(false),
                ..
            } if path == &PathBuf::from("/tmp/model.glb") && p == &PathBuf::from("/tmp/.meshwatch.toml")
        ));
    }
}
