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

#[test]
fn preset_accepts_project_config_with_overrides_outside_dir_and_summary_reports_rules_and_peaks() {
    let tmp = std::env::temp_dir().join("meshwatch_cli_preset_summary_test");
    let cfg_dir = tmp.join("repo");
    let pack_dir = tmp.join("external_pack/assets/hd/models/species");
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&cfg_dir).unwrap();
    std::fs::create_dir_all(&pack_dir).unwrap();

    let valid = workspace_root().join("assets/cube_valid.glb");
    let open_box = workspace_root().join("assets/open_box_issues.glb");
    std::fs::copy(&valid, pack_dir.join("ok.glb")).unwrap();
    std::fs::copy(&open_box, pack_dir.join("bad_one.glb")).unwrap();
    std::fs::copy(&open_box, pack_dir.join("bad_two.glb")).unwrap();

    let cfg_path = cfg_dir.join(".meshwatch.toml");
    std::fs::write(
        &cfg_path,
        r#"
name = "External Base"

[[overrides]]
glob = "**/assets/hd/models/species/**"
name = "Species Override"
[overrides.geometry]
max_triangles = 100
"#,
    )
    .unwrap();

    // --preset accepts full .meshwatch.toml with [[overrides]] on external pack, and --summary prints grouped rules + peaks
    let out_sum = Command::new(cli_bin())
        .args([
            "check",
            tmp.join("external_pack").to_str().unwrap(),
            "-r",
            "--preset",
            cfg_path.to_str().unwrap(),
            "--summary",
            "--top",
            "1",
        ])
        .output()
        .expect("run check --preset .meshwatch.toml --summary");
    assert_eq!(out_sum.status.code(), Some(1));
    let stdout = String::from_utf8_lossy(&out_sum.stdout);
    assert!(
        stdout.contains("meshwatch batch summary"),
        "stdout={stdout}"
    );
    assert!(stdout.contains("Issues by Rule:"), "stdout={stdout}");
    assert!(
        stdout.contains("topology.watertight: 2 models"),
        "stdout={stdout}"
    );
    assert!(stdout.contains("... and 1 more"), "stdout={stdout}");
    assert!(stdout.contains("Peak Metrics"), "stdout={stdout}");

    // --config alias + --json emits unified summary.by_rule, summary.peaks, and per-asset textures array
    let out_json = Command::new(cli_bin())
        .args([
            "check",
            tmp.join("external_pack").to_str().unwrap(),
            "-r",
            "--config",
            cfg_path.to_str().unwrap(),
            "--json",
            "--top",
            "2",
        ])
        .output()
        .expect("run check --config --json");
    assert_eq!(out_json.status.code(), Some(1));
    let parsed: serde_json::Value = serde_json::from_slice(&out_json.stdout).expect("parse json");
    assert_eq!(parsed["total"], 3);
    assert_eq!(parsed["passed"], 1);
    assert_eq!(parsed["failed"], 2);
    let results = parsed["results"].as_array().unwrap();
    assert!(results.iter().all(|r| r["preset"] == "Species Override"
        && r["matched_override"] == "**/assets/hd/models/species/**"
        && r["textures"].is_array()));
    let by_rule = parsed["summary"]["by_rule"].as_array().unwrap();
    let wt_rule = by_rule
        .iter()
        .find(|g| g["rule"] == "topology.watertight")
        .expect("watertight group in summary");
    assert_eq!(wt_rule["count"], 2);
    assert_eq!(wt_rule["worst"].as_array().unwrap().len(), 2);
    assert!(
        parsed["summary"]["peaks"]["triangles"]["value"]
            .as_u64()
            .unwrap()
            >= 10
    );
    assert!(
        parsed["summary"]["peaks"]["vram_bytes"]["value"]
            .as_u64()
            .unwrap()
            > 0
    );
    // Zero-valued peaks report asset=null in JSON and "none" in --summary text
    assert!(parsed["summary"]["peaks"]["non_manifold_edges"]["asset"].is_null());
    assert!(stdout.contains("Non-Manifold Edges:"));
    assert!(stdout.contains("0  none"));

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn cli_diff_compares_packs_and_files_for_deltas_and_regressions() {
    let tmp = std::env::temp_dir().join("meshwatch_cli_diff_test");
    let old_pack = tmp.join("old_pack");
    let new_pack = tmp.join("new_pack");
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&old_pack).unwrap();
    std::fs::create_dir_all(&new_pack).unwrap();

    let valid = workspace_root().join("assets/cube_valid.glb");
    let open_box = workspace_root().join("assets/open_box_issues.glb");

    // old_pack: a.glb (failing open_box), b.glb (valid cube), removed.glb (valid cube)
    std::fs::copy(&open_box, old_pack.join("a.glb")).unwrap();
    std::fs::copy(&valid, old_pack.join("b.glb")).unwrap();
    std::fs::copy(&valid, old_pack.join("removed.glb")).unwrap();

    // new_pack: a.glb (FIXED -> valid cube), b.glb (REGRESSED -> open_box), added.glb (valid cube)
    std::fs::copy(&valid, new_pack.join("a.glb")).unwrap();
    std::fs::copy(&open_box, new_pack.join("b.glb")).unwrap();
    std::fs::copy(&valid, new_pack.join("added.glb")).unwrap();

    let out = Command::new(cli_bin())
        .args([
            "diff",
            old_pack.to_str().unwrap(),
            new_pack.to_str().unwrap(),
            "--summary",
        ])
        .output()
        .expect("run meshwatch-cli diff --summary");
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("New Failures (1):"), "stdout={stdout}");
    assert!(stdout.contains("Fixed Failures (1):"), "stdout={stdout}");
    assert!(
        stdout.contains("Largest Triangle Deltas:"),
        "stdout={stdout}"
    );
    assert!(stdout.contains("Largest VRAM Deltas:"), "stdout={stdout}");

    // --fail-on-regression exits 1 when new failures exist
    let out_gate = Command::new(cli_bin())
        .args([
            "diff",
            old_pack.to_str().unwrap(),
            new_pack.to_str().unwrap(),
            "--fail-on-regression",
            "--json",
        ])
        .output()
        .expect("run meshwatch-cli diff --fail-on-regression --json");
    assert_eq!(out_gate.status.code(), Some(1));
    let parsed: serde_json::Value = serde_json::from_slice(&out_gate.stdout).unwrap();
    assert_eq!(parsed["added_count"], 1);
    assert_eq!(parsed["removed_count"], 1);
    assert_eq!(parsed["new_failures"].as_array().unwrap().len(), 1);
    assert_eq!(parsed["fixed_failures"].as_array().unwrap().len(), 1);

    // Single-file check --fix-plan prints actionable Blender hints
    let out_fix = Command::new(cli_bin())
        .args(["check", "--fix-plan", open_box.to_str().unwrap()])
        .output()
        .expect("run check --fix-plan");
    assert_eq!(out_fix.status.code(), Some(1));
    let fix_stdout = String::from_utf8_lossy(&out_fix.stdout);
    assert!(fix_stdout.contains("Fix Plan:"), "stdout={fix_stdout}");
    assert!(fix_stdout.contains("Blender:"), "stdout={fix_stdout}");

    let _ = std::fs::remove_dir_all(&tmp);
}
