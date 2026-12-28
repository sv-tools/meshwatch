# meshwatch

Fast, local-first, zero-telemetry `.glb` / `.gltf` asset inspector and validator built in Rust with native `wgpu` (Metal on macOS) and `egui`.

## Workspace Structure

- `crates/mw-core` — Shared `.glb`/`.gltf` loader, world-space geometry & bounding-box computation, spatially welded manifold/open-edge analyzer, and TOML/JSON rule validator.
- `crates/mw-cli` (`meshwatch-cli`) — Headless CLI validator & asset spec inspector for terminal workflows and CI.
- `crates/mw-app` (`meshwatch`) — Native macOS `wgpu` + `winit` + `egui` viewer with drag-and-drop loading, orbit camera, wireframe & open-edge overlays, and PBR channel views.
- `presets/default_game_asset.toml` — Default validation preset (meters scale, Y-up, +Z front, `<= 12,000` tris, watertight manifold, single material, `<= 2048x2048` PBR maps).
- `assets/` — Lightweight `.glb` fixtures for automated tests and quick dogfooding.

## Install

### Homebrew (macOS arm64 & Linux)

```bash
brew install sv-tools/apps/meshwatch
```

- **macOS (Apple Silicon)**: installs both `meshwatch` (native Metal GUI) and `meshwatch-cli` (headless validator + MCP stdio bridge).
- **Linux (`x86_64` & `arm64`)**: installs `meshwatch-cli`.

Prebuilt tarballs, SHA-256 checksums, keyless Cosign bundles, and SLSA build provenance attestations are also published on [GitHub Releases](https://github.com/sv-tools/meshwatch/releases).

## Quick Start

### Headless CLI Validator (`mw-cli`)

```bash
# Validate against default rules or project `.meshwatch.toml`
cargo run -p mw-cli -- check assets/cube_valid.glb

# Batch-validate an entire directory recursively (exits 1 on any failure)
cargo run -p mw-cli -- check assets/ --recursive

# Override budgets or supply a custom preset
cargo run -p mw-cli -- check assets/cube_valid.glb --budget 12000 --preset presets/default_game_asset.toml

# Machine-readable JSON output
cargo run -p mw-cli -- check assets/cube_valid.glb --json

# Detailed geometry / material / texture / VRAM / animation dump
cargo run -p mw-cli -- inspect assets/cube_valid.glb

# Convert / repack into self-contained .glb or .obj / .stl / .ply
cargo run -p mw-cli -- convert assets/cube_valid.glb out.obj
```

### Native Viewer (`mw-app` / `meshwatch`)

```bash
# Launch with one or more .glb/.gltf files (or launch bare and drag-and-drop)
cargo run -p mw-app -- assets/cube_valid.glb
```

#### Viewer Controls & Features
- **Left Drag**: Orbit camera · **Right / Middle / Shift+Left Drag**: Pan · **Scroll**: Zoom
- **Drag & Drop**: Drop `.glb`/`.gltf` models or external `.png`/`.jpg` PBR textures directly into the window
- **`1`–`0` & `U`**: Switch render channels (`1` PBR Lit, `2` Base Color, `3` Normal, `4` Metallic, `5` Roughness, `6` Emissive, `7` AO, `8` UVs, `9` Clay, `0` Backfaces, `U` UV Checker)
- **`W` / `G` / `B` / `O`**: Toggle Wireframe, 1m Floor Grid, 3D Bounding Box, and Open (red) + Non-Manifold (amber) Edge overlays
- **`Space` / `P` / `R` / `I`**: Toggle Turntable spin, Play/Pause glTF animations, Re-frame camera, and collapse/expand Inspector
- **Compare & Hot Reload**: Split-screen LOD comparison with locked cameras & live deltas, automatic file-watching (`Auto-reload`), `.meshwatch.toml` per-project glob budgets, and one-click PNG **Validation Report Card** export (`Card` button or `File → Export ▸`)

## MCP Server (AI Agent Control + Screenshots)

`meshwatch` embeds a local Streamable HTTP MCP server on `http://127.0.0.1:7842/mcp` by default (override with `--mcp-port <PORT>` or `MESHWATCH_MCP_PORT`, or disable with `--no-mcp`).

- **Streamable HTTP clients**: connect directly to `http://127.0.0.1:7842/mcp`
- **Stdio MCP clients**: run `meshwatch-cli mcp` (bridges stdin/stdout JSON-RPC to the running `meshwatch` instance, auto-launching `meshwatch` on demand)

### Available MCP Tools
- `get_state` — Inspect loaded asset metrics, bounding box, topology, validation report, camera, and view state.
- `load_asset` — Load a `.glb`/`.gltf` file into the live viewer and validate it.
- `set_view` — Switch `render_mode` (`pbr_lit`, `base_color`, `normal`, `metallic`, `roughness`) and toggle `show_wireframe`, `show_grid`, `show_open_edges`, and `show_inspector`.
- `set_camera` — Orbit/frame the camera via `preset` (`front`, `back`, `left`, `right`, `top`, `bottom`, `iso`), `yaw_deg`, `pitch_deg`, `distance`, `target`, or `frame`.
- `set_validation_rules` — Live-update triangle/material/texture/watertightness rules or reset to default.
- `take_screenshot` — Render the live 3D viewport (with or without HUD via `include_hud`) to PNG, returning an MCP `image` block directly to the AI agent and optionally saving to `save_path`.

## Running Tests

```bash
cargo test --workspace
```

## License & Support

Source-available under the [Meshwatch Small Business & Indie License](LICENSE.md) (adapted from PolyForm Small Business 1.0.0): free for individuals, students, noncommercial use, and indie/small businesses with **fewer than 10 individuals** and **less than $10,000 USD annual gross revenue**.

If `meshwatch` saves you time — or your organization exceeds the Small Business limit — you can support development with a voluntary **$10 one-time** contribution or a **$500 commercial team license** via [GitHub Sponsors](https://github.com/sponsors/SVilgelm?frequency=one-time) (honor system: no license keys or online verification). For custom invoicing or multi-studio terms, reach out via https://vilgelm.com.

## Contributing

By submitting a pull request or other contribution, you agree to the Contributor License Agreement in [CONTRIBUTING.md](CONTRIBUTING.md), granting Sergey Vilgelm full rights to use, modify, sublicense, and relicense your contribution (including under commercial licenses).
