## Summary

<!-- Briefly describe what this PR changes and why. -->

## Verification

- [ ] `cargo fmt --all -- --check`
- [ ] `cargo clippy --workspace --all-targets -- -D warnings`
- [ ] `cargo test --workspace`
- [ ] All dependencies are declared in root `Cargo.toml` (`[workspace.dependencies]`) and inherited via `*.workspace = true` (see [AGENTS.md](https://github.com/sv-tools/meshwatch/blob/main/AGENTS.md))
- [ ] Any test assets added to `assets/` are tiny and original / CC0

## Contributor License Agreement (Required)

- [ ] I have read and agree to the Contributor License Agreement in [CONTRIBUTING.md](https://github.com/sv-tools/meshwatch/blob/main/CONTRIBUTING.md), granting Sergey Vilgelm full rights to use, modify, sublicense, and relicense this contribution (including under commercial licenses).
