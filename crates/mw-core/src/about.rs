//! Shared application and author metadata for CLI and desktop UI About sections.

pub const APP_NAME: &str = "meshwatch";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const DESCRIPTION: &str = "Fast, local-first, zero-telemetry .glb/.gltf 3D asset inspector and validator built with Rust and native wgpu.";
pub const AUTHOR_NAME: &str = "Sergey Vilgelm";
pub const AUTHOR_BIO: &str = "Principal Software Engineer (Python, Go, Rust)";
pub const REPO_URL: &str = "https://github.com/sv-tools/meshwatch";
pub const WEBSITE_URL: &str = "https://vilgelm.com";
pub const SPONSOR_URL: &str = "https://github.com/sponsors/SVilgelm";
pub const SPONSOR_ONE_TIME_URL: &str = "https://github.com/sponsors/SVilgelm?frequency=one-time";
pub const LICENSE: &str = "PolyForm Small Business (Custom: <10 people, <$10K/yr)";
