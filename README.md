# meshwatch

Fast, local-first, zero-telemetry `.glb` / `.gltf` asset inspector and validator built in Rust with native `wgpu` (Metal on macOS, DirectX 12 / Vulkan on Windows, WebGPU + WebGL2 in browser) and `egui`.

**Live Browser Demo (WebAssembly):** https://meshwatch.vilgelm.com (runs 100% locally in your browser — drag and drop any `.glb` with zero uploads).

## Workspace Structure

- `crates/mw-core` — Shared `.glb`/`.gltf` loader, world-space geometry & bounding-box computation, spatially welded manifold/open-edge analyzer, and TOML/JSON rule validator.
- `crates/mw-cli` (`meshwatch-cli`) — Headless CLI validator & asset spec inspector for terminal workflows and CI.
- `crates/mw-app` (`meshwatch`) — Native macOS & Windows `wgpu` + `winit` + `egui` viewer with drag-and-drop loading, native Open/Save dialogs, orbit camera, wireframe & open-edge overlays, and PBR channel views.
- `crates/mw-web` — WebAssembly (`wasm32-unknown-unknown`) browser inspector with WebGPU + automatic WebGL2 fallback, auto-deployed via GitHub Pages to [meshwatch.vilgelm.com](https://meshwatch.vilgelm.com).
- `presets/default_game_asset.toml` — Default validation preset (meters scale, Y-up, +Z front, `<= 12,000` tris, watertight manifold, single material, `<= 2048x2048` PBR maps).
- `assets/` — Lightweight `.glb` fixtures for automated tests and quick dogfooding.

## Install

### Homebrew (macOS arm64 & Linux)

```bash
brew install sv-tools/apps/meshwatch
```

- **macOS (Apple Silicon)**: installs both `meshwatch` (native Metal GUI) and `meshwatch-cli` (headless validator + MCP stdio bridge).
- **Linux (`x86_64` & `arm64`)**: installs `meshwatch-cli`.

### Windows (`x86_64`)

Download the portable `meshwatch-<version>-x86_64-pc-windows-msvc.zip` archive from [GitHub Releases](https://github.com/sv-tools/meshwatch/releases) (contains both `meshwatch.exe` and `meshwatch-cli.exe`, verified with SHA-256 checksums, keyless Cosign bundles, and SLSA provenance).

Prebuilt macOS `.app.zip`, Linux tarballs, Windows portable `.zip`, SHA-256 checksums, keyless Cosign bundles, and SLSA build provenance attestations are all published on [GitHub Releases](https://github.com/sv-tools/meshwatch/releases).

## Quick Start

### Headless CLI Validator (`mw-cli`)

```bash
# Validate against default rules or project `.meshwatch.toml`
meshwatch-cli check assets/cube_valid.glb

# Batch-validate an entire directory recursively (parallel via rayon; exits 1 on failure)
meshwatch-cli check assets/ --recursive

# Grouped batch summary (warnings/failures by rule + worst N offenders + peak metrics + per-rule fix hints)
meshwatch-cli check assets/ -r --summary --fix-plan --top 5

# Compare two packs or files (content hashes including external textures, triangle/VRAM deltas, added/removed models, new/fixed failures)
meshwatch-cli diff old_pack/ new_pack/ --preset .meshwatch.toml --prefer-ktx2 --summary --fail-on-regression --fail-on-removed

# Pass a full .meshwatch.toml project config (including [[overrides]]) explicitly — works even for packs outside the repo
meshwatch-cli check /path/to/external-pack -r --preset .meshwatch.toml --summary

# Override budgets, vertex/topology limits, KTX2 VRAM preference, or external texture roots
meshwatch-cli check assets/ \
  -r \
  --budget 12000 \
  --max-vertices 20000 \
  --max-non-manifold-edges 0 \
  --max-degenerate-triangles 40 \
  --texture-root assets/hd \
  --prefer-ktx2 \
  --allow-open-edges \
  --strict

# Machine-readable JSON output (unified {preset, total, passed, warned, failed, summary, results} schema for 1 or N files)
meshwatch-cli check assets/cube_valid.glb --json

# Detailed geometry / material / texture (with resolved source_path & KTX2 BCn formats) / VRAM / animation dump
meshwatch-cli inspect assets/cube_valid.glb --prefer-ktx2 --texture-root assets/hd

# Convert / repack into self-contained .glb or .obj / .stl / .ply
meshwatch-cli convert assets/cube_valid.glb out.obj
```

### Project Configuration (`.meshwatch.toml`)

Place a `.meshwatch.toml` at your repository root (auto-discovered walking up to `.git`), or pass it explicitly via `--preset <file>` / `--config <file>` to configure per-asset-type budgets and external texture roots for both `meshwatch-cli` and `meshwatch` (including MCP `load_asset`). Unknown keys are rejected with a clear parse error naming the file and field.

- **Override glob matching**: Assets inside the config's directory are matched against their relative POSIX path (e.g. `props/crate.glb`). Assets **outside** the config's directory (such as external asset packs validated with `--preset .meshwatch.toml`) are matched against their canonical POSIX path without a leading `/`, so globs starting with `**/` (for example `**/assets/hd/models/species/**`) match regardless of where the pack lives on disk.
- **Scoping `search_roots` (important)**: Pack-internal textures under ancestor directories (such as a pack's own `assets/hd/textures/...` next to `assets/hd/models/...`) are discovered **automatically** without configuring `search_roots`. **Avoid setting `search_roots` at the top level** if your project mixes low-poly and HD textures that share filenames — a top-level `search_roots` can cause low-poly models to pick up higher-resolution HD textures of the same name. Instead, set `search_roots` only inside specific `[[overrides]]` sections that need cross-directory lookup. When an external texture URI matches files in more than one search root, `meshwatch` emits a `textures.ambiguous` warning listing both the selected file and all alternatives.

```toml
name = "Project Base"

[orientation]
# Informational convention labels (verified visually in the viewer); min/max dimensions are actively checked.
expected_up = "Y"
expected_front = "+Z"
units = "meters"
min_dimension_meters = 0.01
max_dimension_meters = 100.0

[geometry]
warn_triangles = 10000
max_triangles = 12000
warn_vertices = 12000
max_vertices = 16000

[topology]
require_watertight = true
# Optional explicit open-edge severity: "off" | "warn" | "fail" (defaults to "fail" when require_watertight=true, "off" when false)
# open_edges_severity = "warn"
max_non_manifold_edges = 0
max_degenerate_triangles = 40

[textures]
max_resolution = 2048
# Prefer a sibling .ktx2 file when the glTF references .png/.jpg (gives accurate compressed BCn VRAM estimates & GPU loading)
prefer_ktx2 = true
# Warn when embedded uncompressed (PNG/JPG) textures inside a .glb exceed this VRAM threshold in MiB (default 16.0; 0 disables)
warn_embedded_uncompressed_mb = 16.0

[[overrides]]
glob = "**/assets/hd/models/**"
name = "HD Pack"
[overrides.textures]
# Scope search_roots per override rather than at the top level (note: ancestor pack dirs like assets/hd are already auto-discovered)
# search_roots = ["shared/hd_textures"]
max_resolution = 4096

[[overrides]]
glob = "**/*_lod1.glb"
name = "LOD1"
[overrides.geometry]
max_triangles = 4000
max_vertices = 6000
[overrides.topology]
require_watertight = false
```

### Native Viewer (`mw-app` / `meshwatch`)

```bash
# Launch with one or more .glb/.gltf files, optional extra texture search roots, and --prefer-ktx2
meshwatch --prefer-ktx2 --texture-root assets/hd assets/cube_valid.glb

# Run headless offscreen GPU MCP server (no GUI window; ideal for CI & AI agents)
meshwatch --headless --mcp-port 7842
```

#### Viewer Controls & Features
- **Left Drag**: Orbit camera · **Right / Middle / Shift+Left Drag**: Pan · **Scroll**: Zoom
- **Drag & Drop**: Drop `.glb`/`.gltf` models or external `.png`/`.jpg`/`.ktx2` (uncompressed GPU BC1/BC3/BC4/BC5/BC7/RGBA8) PBR textures directly into the window
- **`1`–`0` & `U`**: Switch render channels (`1` PBR Lit, `2` Base Color, `3` Normal, `4` Metallic, `5` Roughness, `6` Emissive, `7` AO, `8` UVs, `9` Clay, `0` Backfaces, `U` UV Checker)
- **`W` / `G` / `B` / `O`**: Toggle Wireframe, 1m Floor Grid, 3D Bounding Box, and Open (red) + Non-Manifold (amber) Edge overlays
- **`Space` / `P` / `R` / `I`**: Toggle Turntable spin, Play/Pause GPU-skinned glTF animations, Re-frame camera, and collapse/expand Inspector
- **Compare & Hot Reload**: Split-screen LOD comparison with locked cameras & live deltas, automatic file-watching (`Auto-reload`), `.meshwatch.toml` per-project glob budgets, and one-click PNG **Validation Report Card** export (`Card` button or `File → Export ▸`)

## MCP Server (AI Agent Control + Screenshots)

`meshwatch` embeds a local Streamable HTTP MCP server on `http://127.0.0.1:7842/mcp` by default (override with `--mcp-port <PORT>` or `MESHWATCH_MCP_PORT`, or disable with `--no-mcp`).

- **Streamable HTTP clients**: connect directly to `http://127.0.0.1:7842/mcp` (launch with `meshwatch --headless` for windowless offscreen GPU rendering)
- **Stdio MCP clients**: run `meshwatch-cli mcp` (or `meshwatch-cli mcp --headless` / `MESHWATCH_HEADLESS=1` to auto-launch headless without popping open a window — auto-launched headless servers shut down automatically when the MCP client disconnects; use `--exit-with-client` to apply the same behavior in GUI mode)

### Available MCP Tools
- `get_state` — Inspect loaded asset metrics, bounding box, topology, validation report, camera, and view state.
- `load_asset` — Load a `.glb`/`.gltf` file into the live viewer (with optional `preset`, `texture_roots`, and `prefer_ktx2`) and validate it.
- `set_view` — Switch `render_mode` (`pbr_lit`, `base_color`, `normal`, `metallic`, `roughness`, `emissive`, `ao`, `uvs`, `uv_checker`, `clay`, `backfaces`) and toggle `show_wireframe`, `show_grid`, `show_open_edges`, `show_bounds`, `lighting_preset`, `background_preset`, `turntable`, and `show_inspector`.
- `set_camera` — Orbit/frame the camera via `preset` (`front`, `back`, `left`, `right`, `top`, `bottom`, `iso`), `yaw_deg`, `pitch_deg`, `distance`, `target`, or `frame`.
- `set_validation_rules` — Live-update triangle/vertex/material/texture/topology rules or reset to default.
- `take_screenshot` — Render the 3D viewport to PNG, returning an MCP `image` block and metadata (including clamping notes if requested dimensions exceed bounds). Supports single views (`include_hud`, `show_grid`, `show_open_edges`, `tight_frame`) and tightly-framed, crisply-labeled **multi-view contact sheets** via `render_modes` and/or `camera_presets` (open edges automatically hide on contact sheets when the active preset has `require_watertight = false`).
- `inspect_contact_sheet` — One-call visual QA: loads & validates an asset (with optional `preset`, `texture_roots`, `prefer_ktx2`, `show_grid`, `show_open_edges`), renders a tightly-framed labeled multi-view contact sheet PNG (defaulting to `pbr_lit`, `normal`, `roughness`, `uv_checker` with grid hidden), and returns the PNG together with metrics, validation report, resolved textures, and an actionable `fix_plan`.
- `diff_assets` — Compare two `.glb`/`.gltf` files or pack directories and return content-hash changes, triangle/vertex/VRAM deltas, and new/fixed failures and warnings.

## Running Tests

```bash
cargo test --workspace
```

## License & Support

Source-available under the [Meshwatch Small Business & Indie License](LICENSE.md) (adapted from PolyForm Small Business 1.0.0): free for individuals, students, noncommercial use, and indie/small businesses with **fewer than 10 individuals** and **less than $10,000 USD annual gross revenue**.

If `meshwatch` saves you time — or your organization exceeds the Small Business limit — you can support development with a voluntary **$10 one-time** contribution or a **$500 commercial team license** via [GitHub Sponsors](https://github.com/sponsors/SVilgelm?frequency=one-time) (honor system: no license keys or online verification). For custom invoicing or multi-studio terms, reach out via https://vilgelm.com.

## Contributing

By submitting a pull request or other contribution, you agree to the Contributor License Agreement in [CONTRIBUTING.md](CONTRIBUTING.md), granting Sergey Vilgelm full rights to use, modify, sublicense, and relicense your contribution (including under commercial licenses).
