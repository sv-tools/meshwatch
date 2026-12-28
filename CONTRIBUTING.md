# Contributing to meshwatch

Thank you for your interest in contributing to **meshwatch**!

## Contributor License Agreement (CLA)

Because **meshwatch** is dual-licensed (source-available under [LICENSE.md](LICENSE.md) for individuals, students, noncommercial use, and small indie teams, alongside paid commercial licenses), **Sergey Vilgelm** must hold full rights to relicense and distribute all contributions.

By submitting any contribution to this repository — including pull requests, commits, patches, code snippets, shaders, assets, or documentation ("Contribution") — you agree to the following terms:

1. **Grant of Full Rights (Copyright & Relicensing):** You hereby grant **Sergey Vilgelm** (and successors/assigns) a perpetual, worldwide, non-exclusive, no-charge, royalty-free, irrevocable copyright license to reproduce, prepare derivative works of, publicly display, publicly perform, sublicense, relicense (including under proprietary or paid commercial licenses), and distribute your Contribution and any derivative works in source or object form, under any terms chosen by Sergey Vilgelm.
2. **Grant of Patent License:** You hereby grant **Sergey Vilgelm** (and recipients of software distributed by Sergey Vilgelm) a perpetual, worldwide, non-exclusive, no-charge, royalty-free, irrevocable patent license to make, have made, use, offer to sell, sell, import, and otherwise transfer your Contribution, where such license applies to any patent claims licensable by you that are necessarily infringed by your Contribution alone or in combination with the project.
3. **Moral Rights Waiver:** To the fullest extent permitted by applicable law, you waive or agree not to assert any moral rights (including rights of attribution or integrity) against Sergey Vilgelm or licensees in connection with the exercise of the rights granted above.
4. **Representations:** You represent that:
   - Your Contribution is your original creation, or you have full legal authority and permission to submit it under these terms.
   - If your employer or another party has intellectual property rights in your work, you have obtained their permission to make the Contribution under these terms.
   - Your Contribution does not knowingly include third-party code or assets subject to incompatible licenses.
5. **No Obligation & As-Is:** Your Contribution is provided on an "AS IS" basis without warranties or conditions of any kind. Sergey Vilgelm is under no obligation to accept, merge, or use any Contribution.

If you do not agree to these terms, please do not submit contributions to this repository.

## Development Guidelines

- **Workspace dependencies:** All dependencies must be declared in root `Cargo.toml` under `[workspace.dependencies]` and inherited via `*.workspace = true` in member crates (see [AGENTS.md](AGENTS.md), enforced by `crates/mw-core/tests/workspace_rules.rs`).
- **Keep dependencies lean:** Avoid unnecessary abstractions or heavy crates.
- **Verify before opening a PR:**
  ```bash
  cargo clippy --workspace --all-targets -- -D warnings
  cargo test --workspace
  ```

For commercial licensing inquiries, contact **Sergey Vilgelm** at https://vilgelm.com.
