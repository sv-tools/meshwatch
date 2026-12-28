# Security Policy

## Supported Versions

Security fixes are applied to the latest release on the `main` branch.

## Reporting a Vulnerability

**Please do not report security vulnerabilities through public GitHub issues.**

Instead, use GitHub's private reporting channel:

- **GitHub Private Vulnerability Reporting:** https://github.com/sv-tools/meshwatch/security/advisories/new
- **Direct contact:** https://vilgelm.com

Please include as much detail as possible to help reproduce and assess the issue:

- Affected component (`mw-core`, `mw-cli`, `mw-app`, or the local MCP server)
- Minimal reproduction steps or malformed `.glb`/`.gltf`/image input (if applicable)
- Impact description and affected OS / version

## Scope Notes

- **Untrusted file parsing:** Crashes, panics, memory exhaustion, or path traversal when loading malformed `.glb`, `.gltf`, `.toml`, `.json`, or external texture files in `mw-core` / `mw-app` / `mw-cli` are in scope.
- **Local MCP server:** The embedded MCP server binds strictly to `127.0.0.1` and is intended for local single-user AI agent workflows (disable with `--no-mcp`). Cross-origin or local privilege-escalation issues against it are in scope.

You can expect an initial acknowledgement within a few days and coordinated disclosure once a fix is ready.
