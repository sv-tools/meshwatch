# Repository Rules

## Workspace Dependency Management (All Crates)

- **All dependencies MUST be declared at the workspace root** in `[workspace.dependencies]` inside `/Cargo.toml` (including internal path crates, external crates, `dev-dependencies`, and `build-dependencies`).
- **Member crates (`crates/*/Cargo.toml`) MUST inherit dependencies from the workspace** using `foo.workspace = true` (or `foo = { workspace = true, features = [...] }` / `optional = true` when crate-specific flags are required).
- **Never declare raw `version`, `path`, or `git` dependency specifications inside any member crate's `Cargo.toml`.**
- Member crate package metadata (`version`, `edition`, `license-file`) must likewise inherit from `[workspace.package]` via `*.workspace = true`.
- This rule is enforced automatically by `crates/mw-core/tests/workspace_rules.rs` during `cargo test --workspace`.
