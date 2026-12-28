use std::path::PathBuf;
use std::process::Command;

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf()
}

fn cli_bin() -> &'static str {
    env!("CARGO_BIN_EXE_meshwatch-cli")
}

#[test]
fn single_file_check_preserves_existing_format_and_unified_json_envelope() {
    let valid = workspace_root().join("assets/cube_valid.glb");
    let out = Command::new(cli_bin())
        .args(["check", valid.to_str().unwrap()])
        .output()
        .expect("run meshwatch-cli check");
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("meshwatch check:"));
    assert!(stdout.contains("Result: [PASS]"));

    // Single-file --json uses the exact same {preset, total, passed, warned, failed, results} layout as batch
    let out_json = Command::new(cli_bin())
        .args(["check", "--json", valid.to_str().unwrap()])
        .output()
        .expect("run meshwatch-cli check --json");
    assert!(out_json.status.success());
    let parsed: serde_json::Value =
        serde_json::from_slice(&out_json.stdout).expect("parse single-file JSON");
    assert_eq!(parsed["total"], 1);
    assert_eq!(parsed["passed"], 1);
    assert_eq!(parsed["warned"], 0);
    assert_eq!(parsed["failed"], 0);
    let results = parsed["results"].as_array().expect("results array");
    assert_eq!(results.len(), 1);
    assert_eq!(results[0]["asset"], "cube_valid.glb");
    assert_eq!(results[0]["status"], "pass");
}

#[test]
fn batch_directory_check_reports_table_json_and_exit_codes() {
    let assets_dir = workspace_root().join("assets");

    // Default rules: cube_valid passes, open_box_issues fails -> exit code 1
    let out = Command::new(cli_bin())
        .args(["check", assets_dir.to_str().unwrap()])
        .output()
        .expect("run batch check on assets/");
    assert_eq!(out.status.code(), Some(1));
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("meshwatch batch check"));
    assert!(stdout.contains("cube_valid.glb"));
    assert!(stdout.contains("open_box_issues.glb"));
    assert!(stdout.contains("1 passed, 0 warned, 1 failed"));

    // With --allow-open-edges: open_box_issues becomes WARN -> exit 0 without --strict, exit 1 with --strict
    let out_warn = Command::new(cli_bin())
        .args([
            "check",
            "--allow-open-edges",
            "--json",
            assets_dir.to_str().unwrap(),
        ])
        .output()
        .expect("run batch check --json");
    assert!(out_warn.status.success());
    let parsed: serde_json::Value =
        serde_json::from_slice(&out_warn.stdout).expect("parse batch JSON");
    assert_eq!(parsed["total"], 2);
    assert_eq!(parsed["passed"], 1);
    assert_eq!(parsed["warned"], 1);
    assert_eq!(parsed["failed"], 0);

    let out_strict = Command::new(cli_bin())
        .args([
            "check",
            "--allow-open-edges",
            "--strict",
            assets_dir.to_str().unwrap(),
        ])
        .output()
        .expect("run batch check --strict");
    assert_eq!(out_strict.status.code(), Some(1));
}

#[test]
fn recursive_directory_check_discovers_nested_assets() {
    let tmp = std::env::temp_dir().join("meshwatch_cli_recursive_test");
    let nested = tmp.join("sub/lod");
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&nested).expect("create nested dir");

    let valid = workspace_root().join("assets/cube_valid.glb");
    std::fs::copy(&valid, tmp.join("root.glb")).expect("copy root.glb");
    std::fs::copy(&valid, nested.join("nested.glb")).expect("copy nested.glb");

    // Non-recursive finds only 1
    let out_flat = Command::new(cli_bin())
        .args(["check", "--json", tmp.to_str().unwrap()])
        .output()
        .expect("run non-recursive check");
    assert!(out_flat.status.success());
    let flat_json: serde_json::Value = serde_json::from_slice(&out_flat.stdout).unwrap();
    assert_eq!(flat_json["total"], 1);

    // Recursive (-r) finds both
    let out_rec = Command::new(cli_bin())
        .args(["check", "-r", "--json", tmp.to_str().unwrap()])
        .output()
        .expect("run recursive check");
    assert!(out_rec.status.success());
    let rec_json: serde_json::Value = serde_json::from_slice(&out_rec.stdout).unwrap();
    assert_eq!(rec_json["total"], 2);
    assert_eq!(rec_json["passed"], 2);

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn project_meshwatch_toml_auto_discovers_and_applies_glob_overrides_in_batch() {
    let tmp = std::env::temp_dir().join("meshwatch_cli_project_toml_test");
    let props_dir = tmp.join("props");
    let open_dir = tmp.join("open_ok");
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(tmp.join(".git")).expect("create .git marker");
    std::fs::create_dir_all(&props_dir).expect("create props dir");
    std::fs::create_dir_all(&open_dir).expect("create open_ok dir");

    let valid = workspace_root().join("assets/cube_valid.glb");
    let open_box = workspace_root().join("assets/open_box_issues.glb");
    std::fs::copy(&valid, props_dir.join("cube.glb")).unwrap();
    std::fs::copy(&open_box, open_dir.join("box.glb")).unwrap();

    // Allow open edges & 2 materials & optional PBR maps ONLY under open_ok/**
    std::fs::write(
        tmp.join(".meshwatch.toml"),
        r#"
name = "Repo Default"

[[overrides]]
glob = "open_ok/**"
name = "Open Box Allowed"
[overrides.topology]
require_watertight = false
[overrides.materials]
max_materials = 2
[overrides.textures]
require_base_color = false
require_normal = false
require_metallic_roughness = false
"#,
    )
    .unwrap();

    let out = Command::new(cli_bin())
        .args(["check", "-r", "--strict", "--json", tmp.to_str().unwrap()])
        .output()
        .expect("run batch check with .meshwatch.toml");
    assert!(
        out.status.success(),
        "expected both assets to pass cleanly under --strict; stdout={} stderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let parsed: serde_json::Value = serde_json::from_slice(&out.stdout).expect("parse json");
    assert_eq!(parsed["total"], 2);
    assert_eq!(parsed["passed"], 2);
    assert_eq!(parsed["warned"], 0);
    assert_eq!(parsed["failed"], 0);
    assert_eq!(parsed["preset"], "auto (.meshwatch.toml)");
    let results = parsed["results"].as_array().unwrap();
    let box_res = results.iter().find(|r| r["asset"] == "box.glb").unwrap();
    assert_eq!(box_res["preset"], "Open Box Allowed");
    assert_eq!(box_res["matched_override"], "open_ok/**");
    let cube_res = results.iter().find(|r| r["asset"] == "cube.glb").unwrap();
    assert_eq!(cube_res["preset"], "Repo Default");

    // Explicit --budget 4 overrides .meshwatch.toml and causes failure
    let out_override = Command::new(cli_bin())
        .args([
            "check",
            "--budget",
            "4",
            props_dir.join("cube.glb").to_str().unwrap(),
        ])
        .output()
        .expect("run single check with --budget override");
    assert_eq!(out_override.status.code(), Some(1));

    // Explicit --max-vertices 12 fails cube.glb (24 vertices)
    let out_verts = Command::new(cli_bin())
        .args([
            "check",
            "--max-vertices",
            "12",
            props_dir.join("cube.glb").to_str().unwrap(),
        ])
        .output()
        .expect("run single check with --max-vertices");
    assert_eq!(out_verts.status.code(), Some(1));

    let _ = std::fs::remove_dir_all(&tmp);
}
