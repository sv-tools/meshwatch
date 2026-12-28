use std::path::PathBuf;
use toml::Value;

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf()
}

fn check_dep_table(crate_path: &str, section: &str, table: &toml::map::Map<String, Value>) {
    for (dep_name, spec) in table {
        let Some(dep_table) = spec.as_table() else {
            panic!(
                "{crate_path}: [{section}] dependency '{dep_name}' must inherit from workspace (`{dep_name}.workspace = true`), found: {spec}"
            );
        };

        let is_workspace = dep_table
            .get("workspace")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        assert!(
            is_workspace,
            "{crate_path}: [{section}] dependency '{dep_name}' must set `workspace = true`"
        );

        for forbidden in ["version", "path", "git", "branch", "tag", "rev"] {
            assert!(
                !dep_table.contains_key(forbidden),
                "{crate_path}: [{section}] dependency '{dep_name}' must not define '{forbidden}' locally; define it in root [workspace.dependencies]"
            );
        }
    }
}

#[test]
fn all_workspace_crates_inherit_dependencies_from_workspace() {
    let root = workspace_root();
    let root_toml_str =
        std::fs::read_to_string(root.join("Cargo.toml")).expect("read root Cargo.toml");
    let root_toml: Value = toml::from_str(&root_toml_str).expect("parse root Cargo.toml");

    let members = root_toml
        .get("workspace")
        .and_then(|w| w.get("members"))
        .and_then(Value::as_array)
        .expect("root Cargo.toml must define [workspace].members");

    assert!(
        !members.is_empty(),
        "workspace must have at least one member"
    );

    for member in members {
        let member_rel = member.as_str().expect("workspace member must be string");
        let manifest_path = root.join(member_rel).join("Cargo.toml");
        let manifest_str = std::fs::read_to_string(&manifest_path)
            .unwrap_or_else(|e| panic!("read {}: {e}", manifest_path.display()));
        let manifest: Value = toml::from_str(&manifest_str)
            .unwrap_or_else(|e| panic!("parse {}: {e}", manifest_path.display()));

        let crate_label = format!("{member_rel}/Cargo.toml");

        for section in ["dependencies", "dev-dependencies", "build-dependencies"] {
            if let Some(table) = manifest.get(section).and_then(Value::as_table) {
                check_dep_table(&crate_label, section, table);
            }
        }

        if let Some(targets) = manifest.get("target").and_then(Value::as_table) {
            for (target_cfg, target_val) in targets {
                if let Some(target_table) = target_val.as_table() {
                    for section in ["dependencies", "dev-dependencies", "build-dependencies"] {
                        if let Some(table) = target_table.get(section).and_then(Value::as_table) {
                            let full_section = format!("target.{target_cfg}.{section}");
                            check_dep_table(&crate_label, &full_section, table);
                        }
                    }
                }
            }
        }
    }
}
