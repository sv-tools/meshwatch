use crate::animation::{
    AnimationChannel, AnimationClip, AnimationData, ChannelProperty, Interpolation,
    PrimitiveAnimationBinding, SceneNode, SkinData,
};
use crate::asset::{
    AmbiguousTexture, AssetMetrics, BoundingBox, LoadedAsset, MaterialInfo, MemoryFootprint,
    MeshPrimitive, PivotMetrics, TextureData, TexturePixelFormat, TextureUsage, Vertex,
};
use crate::ktx2;
use crate::topology::analyze_topology;
use glam::{Mat3, Mat4, Quat, Vec2, Vec3};
use gltf::mesh::Mode;
#[cfg(not(target_arch = "wasm32"))]
use rayon::prelude::*;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use thiserror::Error;

const DEFAULT_WELD_EPSILON: f32 = 1e-4;
const MAX_ANCESTOR_SEARCH_DEPTH: usize = 6;

/// Controls how much work `load_asset_with_options` performs and where external textures are searched.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadOptions {
    /// When `true` (default), textures are decoded to RGBA8 (or mip-0 GPU BCn blocks for KTX2).
    /// When `false`, only image headers are parsed to read `(width, height)` and format, skipping
    /// full decompression (~50-100x faster for headless CLI validation).
    pub decode_pixels: bool,
    /// Extra root directories searched when resolving external texture URIs (checked after the
    /// model's own directory and before ancestor fallback).
    pub texture_search_roots: Vec<PathBuf>,
    /// When `true`, prefer a sibling `.ktx2` file of the same stem when a glTF references `.png`/`.jpg`.
    pub prefer_ktx2: bool,
}

impl Default for LoadOptions {
    fn default() -> Self {
        Self {
            decode_pixels: true,
            texture_search_roots: Vec::new(),
            prefer_ktx2: false,
        }
    }
}

impl LoadOptions {
    pub const METADATA_ONLY: Self = Self {
        decode_pixels: false,
        texture_search_roots: Vec::new(),
        prefer_ktx2: false,
    };

    pub fn with_texture_roots(roots: Vec<PathBuf>) -> Self {
        Self {
            decode_pixels: true,
            texture_search_roots: roots,
            prefer_ktx2: false,
        }
    }

    pub fn metadata_only_with_roots(roots: Vec<PathBuf>) -> Self {
        Self {
            decode_pixels: false,
            texture_search_roots: roots,
            prefer_ktx2: false,
        }
    }

    pub fn with_prefer_ktx2(mut self, prefer: bool) -> Self {
        self.prefer_ktx2 = prefer;
        self
    }
}

#[derive(Debug, Error)]
pub enum LoadError {
    #[error("failed to load glTF/GLB asset: {0}")]
    Gltf(#[from] gltf::Error),
    #[error("failed to load image {path}: {source}")]
    Image {
        path: PathBuf,
        #[source]
        source: image::ImageError,
    },
    #[error("failed to load KTX2 texture {path}: {message}")]
    Ktx2 { path: PathBuf, message: String },
    #[error("asset contains no renderable triangle primitives")]
    EmptyAsset,
}

/// Loads a `.glb` or `.gltf` file from disk, flattening scene transforms into world space.
///
/// External texture URIs are resolved relative to the model directory and ancestor asset roots
/// (automatically falling back from `.ktx2` to sibling `.png`/`.jpg` files). When materials have
/// unbound PBR slots, sibling maps such as `<stem>_albedo.png`, `<stem>_normal.png`, and
/// `<stem>_orm.png` are also auto-discovered.
pub fn load_asset(path: impl AsRef<Path>) -> Result<LoadedAsset, LoadError> {
    load_asset_with_options(path, LoadOptions::default())
}

/// Loads a `.glb` or `.gltf` file reading only texture dimensions (headers) without
/// decoding RGBA8 pixel data — ideal for headless CLI validation & inspection.
pub fn load_asset_metadata(path: impl AsRef<Path>) -> Result<LoadedAsset, LoadError> {
    load_asset_with_options(path, LoadOptions::METADATA_ONLY)
}

/// Loads a `.glb` or `.gltf` file with custom [`LoadOptions`].
pub fn load_asset_with_options(
    path: impl AsRef<Path>,
    options: LoadOptions,
) -> Result<LoadedAsset, LoadError> {
    let path = path.as_ref();
    let gltf = gltf::Gltf::open(path)?;
    let base_dir = path.parent();
    let buffers = gltf::import_buffers(&gltf.document, base_dir, gltf.blob)?;
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("unnamed.glb")
        .to_string();
    build_loaded_asset(
        name,
        Some(path.to_path_buf()),
        gltf.document,
        buffers,
        options,
    )
}

/// Loads a `.glb` binary buffer from memory.
pub fn load_asset_from_bytes(
    name: impl Into<String>,
    bytes: &[u8],
) -> Result<LoadedAsset, LoadError> {
    let gltf = gltf::Gltf::from_slice(bytes)?;
    let buffers = gltf::import_buffers(&gltf.document, None, gltf.blob)?;
    build_loaded_asset(
        name.into(),
        None,
        gltf.document,
        buffers,
        LoadOptions::default(),
    )
}

/// Infers a PBR texture channel from an image filename (e.g. `*_normal.png`, `*_orm.png`).
pub fn infer_texture_usage_from_path(path: &Path) -> TextureUsage {
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    if has_any_suffix(
        &stem,
        &[
            "_normal", "-normal", "_norm", "-norm", "_nrm", "-nrm", "_nor",
        ],
    ) {
        TextureUsage::Normal
    } else if has_any_suffix(
        &stem,
        &[
            "_orm",
            "-orm",
            "_arm",
            "-arm",
            "_rma",
            "-rma",
            "_mr",
            "-mr",
            "_metallic_roughness",
            "_metallicroughness",
            "_roughness",
            "_metallic",
        ],
    ) {
        TextureUsage::MetallicRoughness
    } else if has_any_suffix(&stem, &["_emissive", "-emissive", "_emit"]) {
        TextureUsage::Emissive
    } else if has_any_suffix(&stem, &["_ao", "-ao", "_occlusion", "-occlusion"]) {
        TextureUsage::Occlusion
    } else {
        TextureUsage::BaseColor
    }
}

/// Loads an external image file (`.png`, `.jpg`, `.jpeg`) and binds it to the given PBR slot.
pub fn attach_external_texture(
    asset: &mut LoadedAsset,
    path: impl AsRef<Path>,
    usage: TextureUsage,
    material_index: Option<usize>,
) -> Result<usize, LoadError> {
    let path = path.as_ref();
    let decoded = decode_image_file(path)?;
    let tex_index = asset.textures.len();
    let tex_name = path
        .file_name()
        .and_then(|s| s.to_str())
        .map(str::to_string);

    asset.textures.push(TextureData {
        index: tex_index,
        name: tex_name,
        width: decoded.width,
        height: decoded.height,
        format: decoded.format,
        rgba8: decoded.rgba8,
        usages: vec![usage],
        source_path: Some(path.to_path_buf()),
        is_external: true,
    });

    if asset.materials.is_empty() {
        asset.materials.push(MaterialInfo {
            index: Some(0),
            ..MaterialInfo::default()
        });
        for prim in &mut asset.primitives {
            if prim.material_index.is_none() {
                prim.material_index = Some(0);
            }
        }
    }

    let targets: Vec<usize> = match material_index {
        Some(idx) if idx < asset.materials.len() => vec![idx],
        _ => (0..asset.materials.len()).collect(),
    };

    for idx in targets {
        let mat = &mut asset.materials[idx];
        match usage {
            TextureUsage::BaseColor => mat.base_color_texture = Some(tex_index),
            TextureUsage::Normal => mat.normal_texture = Some(tex_index),
            TextureUsage::MetallicRoughness => mat.metallic_roughness_texture = Some(tex_index),
            TextureUsage::Occlusion => mat.occlusion_texture = Some(tex_index),
            TextureUsage::Emissive => {
                mat.emissive_texture = Some(tex_index);
                if mat.emissive_factor == [0.0, 0.0, 0.0] {
                    mat.emissive_factor = [1.0, 1.0, 1.0];
                }
            }
        }
    }

    refresh_texture_metrics(asset);
    Ok(tex_index)
}

fn build_loaded_asset(
    name: String,
    path: Option<PathBuf>,
    document: gltf::Document,
    buffers: Vec<gltf::buffer::Data>,
    options: LoadOptions,
) -> Result<LoadedAsset, LoadError> {
    let base_dir = path.as_deref().and_then(Path::parent);
    let mut external_buffers: Vec<PathBuf> = Vec::new();
    if let Some(dir) = base_dir {
        for buf in document.buffers() {
            if let gltf::buffer::Source::Uri(uri) = buf.source()
                && !uri.is_empty()
                && !uri.starts_with("data:")
            {
                let decoded_uri = percent_decode(uri);
                let buf_path = dir.join(decoded_uri);
                if !external_buffers.contains(&buf_path) {
                    external_buffers.push(buf_path);
                }
            }
        }
    }
    let (mut textures, image_remap, missing_textures, ambiguous_textures) = load_document_images(
        &document,
        &buffers,
        base_dir,
        &options.texture_search_roots,
        options.decode_pixels,
        options.prefer_ktx2,
    );

    let mut materials: Vec<MaterialInfo> = Vec::new();
    for mat in document.materials() {
        let pbr = mat.pbr_metallic_roughness();
        let remap = |src_idx: usize| image_remap.get(src_idx).copied().flatten();

        let base_color_texture = pbr
            .base_color_texture()
            .and_then(|info| remap(info.texture().source().index()));
        let metallic_roughness_texture = pbr
            .metallic_roughness_texture()
            .and_then(|info| remap(info.texture().source().index()));
        let normal_texture = mat
            .normal_texture()
            .and_then(|info| remap(info.texture().source().index()));
        let occlusion_texture = mat
            .occlusion_texture()
            .and_then(|info| remap(info.texture().source().index()));
        let emissive_texture = mat
            .emissive_texture()
            .and_then(|info| remap(info.texture().source().index()));

        record_usage(&mut textures, base_color_texture, TextureUsage::BaseColor);
        record_usage(&mut textures, normal_texture, TextureUsage::Normal);
        record_usage(
            &mut textures,
            metallic_roughness_texture,
            TextureUsage::MetallicRoughness,
        );
        record_usage(&mut textures, occlusion_texture, TextureUsage::Occlusion);
        record_usage(&mut textures, emissive_texture, TextureUsage::Emissive);

        let mat_index = mat.index();
        let mat_name = mat
            .name()
            .map(str::to_string)
            .unwrap_or_else(|| format!("Material {}", mat_index.unwrap_or(0)));

        materials.push(MaterialInfo {
            index: mat_index,
            name: mat_name,
            base_color_factor: pbr.base_color_factor(),
            metallic_factor: pbr.metallic_factor(),
            roughness_factor: pbr.roughness_factor(),
            emissive_factor: mat.emissive_factor(),
            base_color_texture,
            normal_texture,
            metallic_roughness_texture,
            occlusion_texture,
            emissive_texture,
            double_sided: mat.double_sided(),
        });
    }

    let clips = parse_animations(&document, &buffers);
    let has_animations = !clips.is_empty();
    let (skins, joint_count) = parse_skins(&document, &buffers);

    let mut primitives = Vec::new();
    let mut anim_bindings: Vec<Option<PrimitiveAnimationBinding>> = Vec::new();

    if let Some(scene) = document
        .default_scene()
        .or_else(|| document.scenes().next())
    {
        for node in scene.nodes() {
            visit_node(
                &node,
                Mat4::IDENTITY,
                &buffers,
                has_animations,
                &mut primitives,
                &mut anim_bindings,
            );
        }
    } else {
        for mesh in document.meshes() {
            extract_mesh(
                &mesh,
                Mat4::IDENTITY,
                None,
                None,
                &buffers,
                false,
                &mut primitives,
                &mut anim_bindings,
            );
        }
    }

    if primitives.is_empty() {
        return Err(LoadError::EmptyAsset);
    }

    // Auto-discover sibling PBR maps (e.g. `<stem>_albedo.png`, `<stem>_normal.png`, `<stem>_orm.png`)
    // when materials have unbound slots.
    if let Some(model_path) = path.as_deref() {
        discover_sibling_textures(
            model_path,
            &mut primitives,
            &mut materials,
            &mut textures,
            options.decode_pixels,
            options.prefer_ktx2,
        );
    }

    let mut bounds = BoundingBox::empty();
    for prim in &primitives {
        for v in &prim.vertices {
            bounds.expand(Vec3::from_array(v.position));
        }
    }

    let topology = analyze_topology(&primitives, DEFAULT_WELD_EPSILON);

    let has_default_material_prim = primitives.iter().any(|p| p.material_index.is_none());
    let material_count = if materials.is_empty() && has_default_material_prim {
        1
    } else {
        materials.len() + usize::from(has_default_material_prim && !materials.is_empty())
    };

    let (max_texture_width, max_texture_height) = textures.iter().fold((0u32, 0u32), |acc, t| {
        (acc.0.max(t.width), acc.1.max(t.height))
    });

    let vram = MemoryFootprint::compute(&primitives, &textures);
    let pivot = PivotMetrics::from_bounds(bounds);
    let animation_count = clips.len();

    let animation = if has_animations {
        let nodes = parse_scene_nodes(&document);
        Some(AnimationData {
            nodes,
            clips,
            skins,
            joint_count,
            bindings: anim_bindings,
        })
    } else {
        None
    };

    let metrics = AssetMetrics {
        triangle_count: topology.triangle_count,
        vertex_count: topology.vertex_count,
        primitive_count: primitives.len(),
        material_count,
        texture_count: textures.len(),
        max_texture_width,
        max_texture_height,
        bounds,
        topology,
        vram,
        pivot,
        animation_count,
        joint_count,
    };

    Ok(LoadedAsset {
        name,
        path,
        primitives,
        materials,
        textures,
        external_buffers,
        missing_textures,
        ambiguous_textures,
        metrics,
        animation,
    })
}

struct DecodedImage {
    width: u32,
    height: u32,
    format: TexturePixelFormat,
    rgba8: Vec<u8>,
}

enum ImageJob<'a> {
    Embedded {
        tex_name: Option<String>,
        bytes: &'a [u8],
    },
    DataUri {
        tex_name: Option<String>,
        rest: &'a str,
    },
    ExternalFile {
        tex_name: Option<String>,
        uri: String,
        resolved: PathBuf,
    },
    Missing(String),
}

enum ImageJobOutput {
    Loaded {
        tex_name: Option<String>,
        decoded: DecodedImage,
        source_path: Option<PathBuf>,
        is_external: bool,
    },
    Missing(String),
    None,
}

fn execute_image_job(job: ImageJob<'_>, decode_pixels: bool) -> ImageJobOutput {
    match job {
        ImageJob::Embedded { tex_name, bytes } => {
            let res = if decode_pixels {
                decode_image_bytes(bytes)
            } else {
                read_image_dimensions_bytes(bytes)
            };
            match res {
                Ok(decoded) => ImageJobOutput::Loaded {
                    tex_name,
                    decoded,
                    source_path: None,
                    is_external: false,
                },
                Err(_) => ImageJobOutput::None,
            }
        }
        ImageJob::DataUri { tex_name, rest } => match decode_data_uri(rest, decode_pixels) {
            Ok(decoded) => ImageJobOutput::Loaded {
                tex_name,
                decoded,
                source_path: None,
                is_external: false,
            },
            Err(_) => ImageJobOutput::None,
        },
        ImageJob::ExternalFile {
            tex_name,
            uri,
            resolved,
        } => {
            let res = if decode_pixels {
                decode_image_file(&resolved)
            } else {
                read_image_dimensions_file(&resolved)
            };
            match res {
                Ok(decoded) => ImageJobOutput::Loaded {
                    tex_name,
                    decoded,
                    source_path: Some(resolved),
                    is_external: true,
                },
                Err(_) => ImageJobOutput::Missing(format!(
                    "{uri} (failed to decode {})",
                    resolved.display()
                )),
            }
        }
        ImageJob::Missing(uri) => ImageJobOutput::Missing(uri),
    }
}

fn load_document_images(
    document: &gltf::Document,
    buffers: &[gltf::buffer::Data],
    base_dir: Option<&Path>,
    extra_roots: &[PathBuf],
    decode_pixels: bool,
    prefer_ktx2: bool,
) -> (
    Vec<TextureData>,
    Vec<Option<usize>>,
    Vec<String>,
    Vec<AmbiguousTexture>,
) {
    let img_count = document.images().len();
    let mut jobs: Vec<ImageJob<'_>> = Vec::with_capacity(img_count);
    let mut ambiguous = Vec::new();

    for img in document.images() {
        let tex_name = img.name().map(str::to_string);
        match img.source() {
            gltf::image::Source::View { view, .. } => {
                let buf = &buffers[view.buffer().index()].0;
                let start = view.offset();
                let end = start + view.length();
                if end <= buf.len() {
                    jobs.push(ImageJob::Embedded {
                        tex_name,
                        bytes: &buf[start..end],
                    });
                } else {
                    jobs.push(ImageJob::Missing(
                        tex_name.unwrap_or_else(|| "embedded_image".to_string()),
                    ));
                }
            }
            gltf::image::Source::Uri { uri, .. } => {
                if let Some(rest) = uri.strip_prefix("data:") {
                    jobs.push(ImageJob::DataUri { tex_name, rest });
                } else if base_dir.is_some() || !extra_roots.is_empty() {
                    match resolve_external_uri(
                        base_dir,
                        extra_roots,
                        uri,
                        decode_pixels,
                        prefer_ktx2,
                    ) {
                        Some(resolved) => {
                            if !resolved.alternatives.is_empty() {
                                ambiguous.push(AmbiguousTexture {
                                    uri: uri.to_string(),
                                    selected: resolved.selected.clone(),
                                    alternatives: resolved.alternatives,
                                });
                            }
                            jobs.push(ImageJob::ExternalFile {
                                tex_name,
                                uri: uri.to_string(),
                                resolved: resolved.selected,
                            });
                        }
                        None => jobs.push(ImageJob::Missing(uri.to_string())),
                    }
                } else {
                    jobs.push(ImageJob::Missing(uri.to_string()));
                }
            }
        }
    }

    // Parallelize full pixel decoding across cores on native via rayon work-stealing.
    #[cfg(not(target_arch = "wasm32"))]
    let outputs: Vec<ImageJobOutput> = if decode_pixels && jobs.len() >= 2 {
        jobs.into_par_iter()
            .map(|job| execute_image_job(job, true))
            .collect()
    } else {
        jobs.into_iter()
            .map(|job| execute_image_job(job, decode_pixels))
            .collect()
    };
    #[cfg(target_arch = "wasm32")]
    let outputs: Vec<ImageJobOutput> = jobs
        .into_iter()
        .map(|job| execute_image_job(job, decode_pixels))
        .collect();

    let mut textures = Vec::with_capacity(outputs.len());
    let mut remap = Vec::with_capacity(outputs.len());
    let mut missing = Vec::new();

    for out in outputs {
        match out {
            ImageJobOutput::Loaded {
                tex_name,
                decoded,
                source_path,
                is_external,
            } => {
                let idx = textures.len();
                let fallback_name = source_path
                    .as_deref()
                    .and_then(|p| p.file_name())
                    .and_then(|s| s.to_str())
                    .map(str::to_string);
                textures.push(TextureData {
                    index: idx,
                    name: tex_name.or(fallback_name),
                    width: decoded.width,
                    height: decoded.height,
                    format: decoded.format,
                    rgba8: decoded.rgba8,
                    usages: Vec::new(),
                    source_path,
                    is_external,
                });
                remap.push(Some(idx));
            }
            ImageJobOutput::Missing(msg) => {
                missing.push(msg);
                remap.push(None);
            }
            ImageJobOutput::None => {
                remap.push(None);
            }
        }
    }

    (textures, remap, missing, ambiguous)
}

struct ResolvedExternalUri {
    selected: PathBuf,
    alternatives: Vec<PathBuf>,
}

/// Resolves an external glTF image URI against `base_dir`, explicit `extra_roots`
/// (from `[textures] search_roots` / `--texture-root`), and up to `MAX_ANCESTOR_SEARCH_DEPTH`
/// parent directories.
///
/// - For `.ktx2` URIs, loads `.ktx2` directly (falling back to sibling `.png`/`.jpg` when
///   supercompressed or absent).
/// - When `prefer_ktx2` is `true` and the URI points to `.png`/`.jpg`/`.jpeg`, prefers a sibling
///   `.ktx2` in the same root when usable.
/// - Scans all candidate roots so ambiguous multi-root matches are surfaced as warnings.
fn resolve_external_uri(
    base_dir: Option<&Path>,
    extra_roots: &[PathBuf],
    uri: &str,
    decode_pixels: bool,
    prefer_ktx2: bool,
) -> Option<ResolvedExternalUri> {
    let decoded_uri = percent_decode(uri);
    let rel = Path::new(&decoded_uri);
    let is_ktx2 = ktx2::is_ktx2_path(rel);
    let is_raster = rel.extension().and_then(|s| s.to_str()).is_some_and(|e| {
        e.eq_ignore_ascii_case("png")
            || e.eq_ignore_ascii_case("jpg")
            || e.eq_ignore_ascii_case("jpeg")
    });

    let mut candidate_roots: Vec<&Path> =
        Vec::with_capacity(extra_roots.len() + MAX_ANCESTOR_SEARCH_DEPTH + 1);
    if let Some(dir) = base_dir {
        candidate_roots.push(dir);
    }
    for extra in extra_roots {
        if !candidate_roots.contains(&extra.as_path()) {
            candidate_roots.push(extra.as_path());
        }
    }
    if let Some(dir) = base_dir {
        let mut cur = dir.parent();
        for _ in 0..MAX_ANCESTOR_SEARCH_DEPTH {
            let Some(parent) = cur else { break };
            if !candidate_roots.contains(&parent) {
                candidate_roots.push(parent);
            }
            cur = parent.parent();
        }
    }

    let ktx2_usable = |path: &Path| -> bool {
        if !path.is_file() {
            return false;
        }
        if !decode_pixels {
            return true;
        }
        ktx2::read_ktx2_header_file(path).is_ok_and(|hdr| hdr.is_directly_gpu_loadable())
    };

    let mut matches: Vec<PathBuf> = Vec::new();
    let mut seen_canon: Vec<PathBuf> = Vec::new();

    for root in candidate_roots {
        let full = root.join(rel);
        let found_in_root: Option<PathBuf> = if is_ktx2 {
            if ktx2_usable(&full) {
                Some(full)
            } else {
                ["png", "jpg", "jpeg"]
                    .into_iter()
                    .map(|ext| full.with_extension(ext))
                    .find(|alt| alt.is_file())
            }
        } else if prefer_ktx2 && is_raster {
            let ktx = full.with_extension("ktx2");
            if ktx2_usable(&ktx) {
                Some(ktx)
            } else if full.is_file() {
                Some(full)
            } else {
                None
            }
        } else if full.is_file() {
            Some(full)
        } else {
            None
        };

        if let Some(hit) = found_in_root {
            let canon = std::fs::canonicalize(&hit).unwrap_or_else(|_| hit.clone());
            if !seen_canon.contains(&canon) {
                seen_canon.push(canon);
                matches.push(hit);
            }
        }
    }

    let mut iter = matches.into_iter();
    let selected = iter.next()?;
    let alternatives: Vec<PathBuf> = iter.collect();
    Some(ResolvedExternalUri {
        selected,
        alternatives,
    })
}

fn discover_sibling_textures(
    model_path: &Path,
    primitives: &mut [MeshPrimitive],
    materials: &mut Vec<MaterialInfo>,
    textures: &mut Vec<TextureData>,
    decode_pixels: bool,
    prefer_ktx2: bool,
) {
    let Some(dir) = model_path.parent() else {
        return;
    };
    let Some(raw_stem) = model_path.file_stem().and_then(|s| s.to_str()) else {
        return;
    };

    let needs_bc = materials.is_empty() || materials.iter().any(|m| m.base_color_texture.is_none());
    let needs_nrm = materials.is_empty() || materials.iter().any(|m| m.normal_texture.is_none());
    let needs_mr = materials.is_empty()
        || materials
            .iter()
            .any(|m| m.metallic_roughness_texture.is_none());
    let needs_emissive =
        materials.is_empty() || materials.iter().any(|m| m.emissive_texture.is_none());
    let needs_ao = materials.is_empty() || materials.iter().any(|m| m.occlusion_texture.is_none());
    if !needs_bc && !needs_nrm && !needs_mr && !needs_emissive && !needs_ao {
        return;
    }

    let mut stems = vec![raw_stem.to_string()];
    if let Some(stripped) = strip_lod_suffix(raw_stem)
        && stripped != raw_stem
    {
        stems.push(stripped.to_string());
    }

    let search_dirs: Vec<PathBuf> = {
        let mut dirs = vec![dir.to_path_buf()];
        let sub = dir.join("textures");
        if sub.is_dir() {
            dirs.push(sub);
        }
        dirs
    };

    let bc_path = if needs_bc {
        find_sibling_map(
            &search_dirs,
            &stems,
            &[
                "_albedo",
                "_basecolor",
                "_base_color",
                "_diffuse",
                "_color",
                "_col",
                "_bc",
            ],
            prefer_ktx2,
        )
    } else {
        None
    };
    let nrm_path = if needs_nrm {
        find_sibling_map(
            &search_dirs,
            &stems,
            &["_normal", "_norm", "_nrm", "_nor"],
            prefer_ktx2,
        )
    } else {
        None
    };
    let mr_path = if needs_mr {
        find_sibling_map(
            &search_dirs,
            &stems,
            &[
                "_orm",
                "_arm",
                "_rma",
                "_mr",
                "_metallic_roughness",
                "_metallicroughness",
            ],
            prefer_ktx2,
        )
    } else {
        None
    };
    let emissive_path = if needs_emissive {
        find_sibling_map(&search_dirs, &stems, &["_emissive", "_emit"], prefer_ktx2)
    } else {
        None
    };
    let ao_path = if needs_ao {
        find_sibling_map(&search_dirs, &stems, &["_ao", "_occlusion"], prefer_ktx2)
    } else {
        None
    };

    let found: Vec<(PathBuf, TextureUsage)> = [
        bc_path.map(|p| (p, TextureUsage::BaseColor)),
        nrm_path.map(|p| (p, TextureUsage::Normal)),
        mr_path.map(|p| (p, TextureUsage::MetallicRoughness)),
        emissive_path.map(|p| (p, TextureUsage::Emissive)),
        ao_path.map(|p| (p, TextureUsage::Occlusion)),
    ]
    .into_iter()
    .flatten()
    .collect();

    if found.is_empty() {
        return;
    }

    if materials.is_empty() {
        materials.push(MaterialInfo {
            index: Some(0),
            ..MaterialInfo::default()
        });
        for prim in primitives {
            if prim.material_index.is_none() {
                prim.material_index = Some(0);
            }
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    let decoded_siblings: Vec<(PathBuf, TextureUsage, Option<DecodedImage>)> =
        if decode_pixels && found.len() >= 2 {
            found
                .into_par_iter()
                .map(|(p, usage)| {
                    let img = decode_image_file(&p).ok();
                    (p, usage, img)
                })
                .collect()
        } else {
            found
                .into_iter()
                .map(|(p, usage)| {
                    let img = if decode_pixels {
                        decode_image_file(&p).ok()
                    } else {
                        read_image_dimensions_file(&p).ok()
                    };
                    (p, usage, img)
                })
                .collect()
        };
    #[cfg(target_arch = "wasm32")]
    let decoded_siblings: Vec<(PathBuf, TextureUsage, Option<DecodedImage>)> = found
        .into_iter()
        .map(|(p, usage)| {
            let img = if decode_pixels {
                decode_image_file(&p).ok()
            } else {
                read_image_dimensions_file(&p).ok()
            };
            (p, usage, img)
        })
        .collect();

    for (p, usage, decoded) in decoded_siblings {
        let Some(decoded) = decoded else {
            continue;
        };
        let idx = textures.len();
        let name = p.file_name().and_then(|s| s.to_str()).map(str::to_string);
        textures.push(TextureData {
            index: idx,
            name,
            width: decoded.width,
            height: decoded.height,
            format: decoded.format,
            rgba8: decoded.rgba8,
            usages: vec![usage],
            source_path: Some(p),
            is_external: true,
        });
        for mat in materials.iter_mut() {
            match usage {
                TextureUsage::BaseColor if mat.base_color_texture.is_none() => {
                    mat.base_color_texture = Some(idx);
                }
                TextureUsage::Normal if mat.normal_texture.is_none() => {
                    mat.normal_texture = Some(idx);
                }
                TextureUsage::MetallicRoughness if mat.metallic_roughness_texture.is_none() => {
                    mat.metallic_roughness_texture = Some(idx);
                }
                TextureUsage::Emissive if mat.emissive_texture.is_none() => {
                    mat.emissive_texture = Some(idx);
                    if mat.emissive_factor == [0.0, 0.0, 0.0] {
                        mat.emissive_factor = [1.0, 1.0, 1.0];
                    }
                }
                TextureUsage::Occlusion if mat.occlusion_texture.is_none() => {
                    mat.occlusion_texture = Some(idx);
                }
                _ => {}
            }
        }
    }
}

fn find_sibling_map(
    dirs: &[PathBuf],
    stems: &[String],
    suffixes: &[&str],
    prefer_ktx2: bool,
) -> Option<PathBuf> {
    let exts: [&str; 4] = if prefer_ktx2 {
        ["ktx2", "png", "jpg", "jpeg"]
    } else {
        ["png", "jpg", "jpeg", "ktx2"]
    };
    for dir in dirs {
        for stem in stems {
            for suffix in suffixes {
                for ext in exts {
                    let candidate = dir.join(format!("{stem}{suffix}.{ext}"));
                    if candidate.is_file() {
                        return Some(candidate);
                    }
                }
            }
        }
    }
    None
}

fn strip_lod_suffix(stem: &str) -> Option<&str> {
    let lower = stem.to_ascii_lowercase();
    for sep in ["_lod", "-lod"] {
        if let Some(pos) = lower.rfind(sep) {
            let tail = &lower[pos + sep.len()..];
            if !tail.is_empty() && tail.bytes().all(|b| b.is_ascii_digit()) {
                return Some(&stem[..pos]);
            }
        }
    }
    None
}

fn has_any_suffix(s: &str, suffixes: &[&str]) -> bool {
    suffixes.iter().any(|suf| s.ends_with(suf))
}

fn refresh_texture_metrics(asset: &mut LoadedAsset) {
    let (max_w, max_h) = asset.textures.iter().fold((0u32, 0u32), |acc, t| {
        (acc.0.max(t.width), acc.1.max(t.height))
    });
    asset.metrics.texture_count = asset.textures.len();
    asset.metrics.max_texture_width = max_w;
    asset.metrics.max_texture_height = max_h;
    asset.metrics.vram = MemoryFootprint::compute(&asset.primitives, &asset.textures);
}

fn decode_image_file(path: &Path) -> Result<DecodedImage, LoadError> {
    if ktx2::is_ktx2_path(path) {
        let (hdr, format, data) =
            ktx2::read_ktx2_mip0_file(path).map_err(|message| LoadError::Ktx2 {
                path: path.to_path_buf(),
                message,
            })?;
        return Ok(DecodedImage {
            width: hdr.width,
            height: hdr.height,
            format,
            rgba8: data,
        });
    }
    let img = image::open(path).map_err(|source| LoadError::Image {
        path: path.to_path_buf(),
        source,
    })?;
    let rgba = img.into_rgba8();
    let (width, height) = rgba.dimensions();
    Ok(DecodedImage {
        width,
        height,
        format: TexturePixelFormat::Rgba8,
        rgba8: rgba.into_raw(),
    })
}

fn read_image_dimensions_file(path: &Path) -> Result<DecodedImage, LoadError> {
    if ktx2::is_ktx2_path(path) {
        let hdr = ktx2::read_ktx2_header_file(path).map_err(|message| LoadError::Ktx2 {
            path: path.to_path_buf(),
            message,
        })?;
        return Ok(DecodedImage {
            width: hdr.width,
            height: hdr.height,
            format: hdr.pixel_format().unwrap_or(TexturePixelFormat::Rgba8),
            rgba8: Vec::new(),
        });
    }
    let reader = image::ImageReader::open(path)
        .map_err(|io| LoadError::Image {
            path: path.to_path_buf(),
            source: image::ImageError::IoError(io),
        })?
        .with_guessed_format()
        .map_err(|io| LoadError::Image {
            path: path.to_path_buf(),
            source: image::ImageError::IoError(io),
        })?;
    let (width, height) = reader
        .into_dimensions()
        .map_err(|source| LoadError::Image {
            path: path.to_path_buf(),
            source,
        })?;
    Ok(DecodedImage {
        width,
        height,
        format: TexturePixelFormat::Rgba8,
        rgba8: Vec::new(),
    })
}

fn decode_image_bytes(bytes: &[u8]) -> Result<DecodedImage, String> {
    if ktx2::has_ktx2_magic(bytes) {
        let (hdr, format, data) = ktx2::read_ktx2_mip0_bytes(bytes)?;
        return Ok(DecodedImage {
            width: hdr.width,
            height: hdr.height,
            format,
            rgba8: data,
        });
    }
    let img = image::load_from_memory(bytes).map_err(|e| e.to_string())?;
    let rgba = img.into_rgba8();
    let (width, height) = rgba.dimensions();
    Ok(DecodedImage {
        width,
        height,
        format: TexturePixelFormat::Rgba8,
        rgba8: rgba.into_raw(),
    })
}

fn read_image_dimensions_bytes(bytes: &[u8]) -> Result<DecodedImage, String> {
    if ktx2::has_ktx2_magic(bytes) {
        let hdr = ktx2::parse_ktx2_header(bytes)?;
        return Ok(DecodedImage {
            width: hdr.width,
            height: hdr.height,
            format: hdr.pixel_format().unwrap_or(TexturePixelFormat::Rgba8),
            rgba8: Vec::new(),
        });
    }
    let reader = image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| e.to_string())?;
    let (width, height) = reader.into_dimensions().map_err(|e| e.to_string())?;
    Ok(DecodedImage {
        width,
        height,
        format: TexturePixelFormat::Rgba8,
        rgba8: Vec::new(),
    })
}

fn decode_data_uri(rest: &str, decode_pixels: bool) -> Result<DecodedImage, String> {
    let (meta, payload) = rest
        .split_once(',')
        .ok_or_else(|| "invalid data URI".to_string())?;
    if !meta.ends_with(";base64") {
        return Err("non-base64 data URI not supported".to_string());
    }
    let bytes = decode_base64(payload)?;
    if decode_pixels {
        decode_image_bytes(&bytes).map_err(|e| e.to_string())
    } else {
        read_image_dimensions_bytes(&bytes).map_err(|e| e.to_string())
    }
}

fn decode_base64(input: &str) -> Result<Vec<u8>, String> {
    let mut buf = Vec::with_capacity(input.len() * 3 / 4);
    let mut vals = [0u8; 4];
    let mut count = 0usize;

    for b in input.bytes() {
        if b.is_ascii_whitespace() {
            continue;
        }
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => 64,
            _ => return Err("invalid base64 character".to_string()),
        };
        vals[count] = v;
        count += 1;
        if count == 4 {
            let a = vals[0];
            let b1 = vals[1];
            let c = vals[2];
            let d = vals[3];
            buf.push((a << 2) | (b1 >> 4));
            if c != 64 {
                buf.push((b1 << 4) | (c >> 2));
            }
            if d != 64 {
                buf.push((c << 6) | d);
            }
            count = 0;
        }
    }
    Ok(buf)
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3])
            && let Ok(val) = u8::from_str_radix(hex, 16)
        {
            out.push(val);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn record_usage(textures: &mut [TextureData], image_index: Option<usize>, usage: TextureUsage) {
    if let Some(idx) = image_index
        && let Some(tex) = textures.get_mut(idx)
        && !tex.usages.contains(&usage)
    {
        tex.usages.push(usage);
    }
}

fn parse_scene_nodes(document: &gltf::Document) -> Vec<SceneNode> {
    let mut nodes: Vec<SceneNode> = document
        .nodes()
        .map(|node| {
            let (t, r, s) = node.transform().decomposed();
            SceneNode {
                index: node.index(),
                name: node.name().map(str::to_string),
                parent: None,
                rest_translation: Vec3::from_array(t),
                rest_rotation: Quat::from_array(r).normalize(),
                rest_scale: Vec3::from_array(s),
            }
        })
        .collect();

    for node in document.nodes() {
        let parent_idx = node.index();
        for child in node.children() {
            if let Some(child_slot) = nodes.get_mut(child.index()) {
                child_slot.parent = Some(parent_idx);
            }
        }
    }
    nodes
}

fn parse_skins(
    document: &gltf::Document,
    buffers: &[gltf::buffer::Data],
) -> (Vec<SkinData>, usize) {
    let mut skins = Vec::new();
    let mut unique_joints = std::collections::HashSet::new();

    for skin in document.skins() {
        let joints: Vec<usize> = skin.joints().map(|j| j.index()).collect();
        for &j in &joints {
            unique_joints.insert(j);
        }
        let reader = skin.reader(|buffer| Some(&buffers[buffer.index()]));
        let inverse_bind_matrices: Vec<Mat4> = reader
            .read_inverse_bind_matrices()
            .map(|iter| iter.map(|m| Mat4::from_cols_array_2d(&m)).collect())
            .unwrap_or_else(|| vec![Mat4::IDENTITY; joints.len()]);
        skins.push(SkinData {
            joints,
            inverse_bind_matrices,
        });
    }

    (skins, unique_joints.len())
}

fn parse_animations(
    document: &gltf::Document,
    buffers: &[gltf::buffer::Data],
) -> Vec<AnimationClip> {
    let mut clips = Vec::new();

    for (idx, anim) in document.animations().enumerate() {
        let mut channels = Vec::new();
        let mut duration = 0.0_f32;

        for channel in anim.channels() {
            let target_node = channel.target().node().index();
            let interpolation = match channel.sampler().interpolation() {
                gltf::animation::Interpolation::Linear => Interpolation::Linear,
                gltf::animation::Interpolation::Step => Interpolation::Step,
                gltf::animation::Interpolation::CubicSpline => Interpolation::CubicSpline,
            };

            let reader = channel.reader(|buffer| Some(&buffers[buffer.index()]));
            let Some(inputs) = reader.read_inputs() else {
                continue;
            };
            let times: Vec<f32> = inputs.collect();
            if times.is_empty() {
                continue;
            }
            if let Some(&max_t) = times.last() {
                duration = duration.max(max_t);
            }

            let Some(outputs) = reader.read_outputs() else {
                continue;
            };
            let property = match outputs {
                gltf::animation::util::ReadOutputs::Translations(iter) => {
                    ChannelProperty::Translation(iter.collect())
                }
                gltf::animation::util::ReadOutputs::Rotations(iter) => {
                    ChannelProperty::Rotation(iter.into_f32().collect())
                }
                gltf::animation::util::ReadOutputs::Scales(iter) => {
                    ChannelProperty::Scale(iter.collect())
                }
                gltf::animation::util::ReadOutputs::MorphTargetWeights(_) => continue,
            };

            channels.push(AnimationChannel {
                target_node,
                times,
                interpolation,
                property,
            });
        }

        if !channels.is_empty() {
            let name = anim
                .name()
                .filter(|s| !s.trim().is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| format!("Clip {}", idx + 1));
            clips.push(AnimationClip {
                name,
                duration,
                channels,
            });
        }
    }

    clips
}

fn visit_node(
    node: &gltf::Node,
    parent_transform: Mat4,
    buffers: &[gltf::buffer::Data],
    capture_anim: bool,
    out_primitives: &mut Vec<MeshPrimitive>,
    out_bindings: &mut Vec<Option<PrimitiveAnimationBinding>>,
) {
    let local = Mat4::from_cols_array_2d(&node.transform().matrix());
    let world = parent_transform * local;

    if let Some(mesh) = node.mesh() {
        let skin_index = node.skin().map(|s| s.index());
        extract_mesh(
            &mesh,
            world,
            Some(node.index()),
            skin_index,
            buffers,
            capture_anim,
            out_primitives,
            out_bindings,
        );
    }

    for child in node.children() {
        visit_node(
            &child,
            world,
            buffers,
            capture_anim,
            out_primitives,
            out_bindings,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn extract_mesh(
    mesh: &gltf::Mesh,
    world: Mat4,
    node_index: Option<usize>,
    skin_index: Option<usize>,
    buffers: &[gltf::buffer::Data],
    capture_anim: bool,
    out_primitives: &mut Vec<MeshPrimitive>,
    out_bindings: &mut Vec<Option<PrimitiveAnimationBinding>>,
) {
    let linear = Mat3::from_mat4(world);
    let det = linear.determinant();
    let flip_winding = det < 0.0;
    let normal_matrix = if det.abs() > 1e-8 {
        linear.inverse().transpose()
    } else {
        Mat3::IDENTITY
    };

    let mesh_name = mesh
        .name()
        .map(str::to_string)
        .unwrap_or_else(|| format!("Mesh {}", mesh.index()));

    for (prim_idx, prim) in mesh.primitives().enumerate() {
        let reader = prim.reader(|buffer| Some(&buffers[buffer.index()]));
        let Some(positions_iter) = reader.read_positions() else {
            continue;
        };

        let local_positions: Vec<Vec3> = positions_iter.map(Vec3::from_array).collect();
        if local_positions.is_empty() {
            continue;
        }
        let is_identity = world == Mat4::IDENTITY;

        let raw_indices: Vec<u32> = match reader.read_indices() {
            Some(iter) => iter.into_u32().collect(),
            None => (0..local_positions.len() as u32).collect(),
        };

        let mut indices = triangulate(prim.mode(), raw_indices);
        if indices.len() < 3 {
            continue;
        }

        if flip_winding {
            for tri in indices.as_chunks_mut::<3>().0 {
                tri.swap(1, 2);
            }
        }

        let uvs: Vec<Vec2> = reader
            .read_tex_coords(0)
            .map(|tc| tc.into_f32().map(Vec2::from_array).collect())
            .unwrap_or_else(|| vec![Vec2::ZERO; local_positions.len()]);

        let local_normals: Vec<Vec3> = match reader.read_normals() {
            Some(iter) => iter
                .map(|n| Vec3::from_array(n).try_normalize().unwrap_or(Vec3::Y))
                .collect(),
            None => compute_normals(&local_positions, &indices),
        };

        let local_tangents: Vec<[f32; 4]> = match reader.read_tangents() {
            Some(iter) => iter.collect(),
            None => compute_tangents(&local_positions, &local_normals, &uvs, &indices),
        };

        let vert_count = local_positions.len();
        let vertices: Vec<Vertex> = if is_identity {
            (0..vert_count)
                .map(|i| Vertex {
                    position: local_positions[i].to_array(),
                    normal: local_normals.get(i).copied().unwrap_or(Vec3::Y).to_array(),
                    tangent: local_tangents
                        .get(i)
                        .copied()
                        .unwrap_or([1.0, 0.0, 0.0, 1.0]),
                    uv: uvs.get(i).copied().unwrap_or(Vec2::ZERO).to_array(),
                })
                .collect()
        } else {
            (0..vert_count)
                .map(|i| {
                    let pos = world.transform_point3(local_positions[i]);
                    let n = local_normals.get(i).copied().unwrap_or(Vec3::Y);
                    let norm = (normal_matrix * n).try_normalize().unwrap_or(Vec3::Y);
                    let t = local_tangents
                        .get(i)
                        .copied()
                        .unwrap_or([1.0, 0.0, 0.0, 1.0]);
                    let dir = (linear * Vec3::new(t[0], t[1], t[2]))
                        .try_normalize()
                        .unwrap_or(Vec3::X);
                    let w = if flip_winding { -t[3] } else { t[3] };
                    Vertex {
                        position: pos.to_array(),
                        normal: norm.to_array(),
                        tangent: [dir.x, dir.y, dir.z, w],
                        uv: uvs.get(i).copied().unwrap_or(Vec2::ZERO).to_array(),
                    }
                })
                .collect()
        };

        if capture_anim {
            if let Some(n_idx) = node_index {
                let local_vertices = if is_identity {
                    vertices.clone()
                } else {
                    (0..vert_count)
                        .map(|i| Vertex {
                            position: local_positions[i].to_array(),
                            normal: local_normals.get(i).copied().unwrap_or(Vec3::Y).to_array(),
                            tangent: local_tangents
                                .get(i)
                                .copied()
                                .unwrap_or([1.0, 0.0, 0.0, 1.0]),
                            uv: uvs.get(i).copied().unwrap_or(Vec2::ZERO).to_array(),
                        })
                        .collect()
                };
                let joints: Vec<[u16; 4]> = reader
                    .read_joints(0)
                    .map(|j| j.into_u16().collect())
                    .unwrap_or_default();
                let weights: Vec<[f32; 4]> = reader
                    .read_weights(0)
                    .map(|w| w.into_f32().collect())
                    .unwrap_or_default();

                out_bindings.push(Some(PrimitiveAnimationBinding {
                    node_index: n_idx,
                    skin_index,
                    local_vertices,
                    joints,
                    weights,
                }));
            } else {
                out_bindings.push(None);
            }
        }

        out_primitives.push(MeshPrimitive {
            name: format!("{mesh_name}[{prim_idx}]"),
            vertices,
            indices,
            material_index: prim.material().index(),
        });
    }
}

fn triangulate(mode: Mode, mut indices: Vec<u32>) -> Vec<u32> {
    match mode {
        Mode::Triangles => {
            let valid_len = indices.len() - (indices.len() % 3);
            indices.truncate(valid_len);
            indices
        }
        Mode::TriangleStrip => {
            if indices.len() < 3 {
                return Vec::new();
            }
            let mut out = Vec::with_capacity((indices.len() - 2) * 3);
            for i in 0..(indices.len() - 2) {
                if i % 2 == 0 {
                    out.extend_from_slice(&[indices[i], indices[i + 1], indices[i + 2]]);
                } else {
                    out.extend_from_slice(&[indices[i + 1], indices[i], indices[i + 2]]);
                }
            }
            out
        }
        Mode::TriangleFan => {
            if indices.len() < 3 {
                return Vec::new();
            }
            let mut out = Vec::with_capacity((indices.len() - 2) * 3);
            for i in 1..(indices.len() - 1) {
                out.extend_from_slice(&[indices[0], indices[i], indices[i + 1]]);
            }
            out
        }
        _ => Vec::new(),
    }
}

fn compute_normals(positions: &[Vec3], indices: &[u32]) -> Vec<Vec3> {
    let mut accum = vec![Vec3::ZERO; positions.len()];
    for tri in indices.as_chunks::<3>().0 {
        let (i0, i1, i2) = (tri[0] as usize, tri[1] as usize, tri[2] as usize);
        if i0 >= positions.len() || i1 >= positions.len() || i2 >= positions.len() {
            continue;
        }
        let e1 = positions[i1] - positions[i0];
        let e2 = positions[i2] - positions[i0];
        let face_normal = e1.cross(e2);
        accum[i0] += face_normal;
        accum[i1] += face_normal;
        accum[i2] += face_normal;
    }
    for n in &mut accum {
        *n = n.try_normalize().unwrap_or(Vec3::Y);
    }
    accum
}

fn compute_tangents(
    positions: &[Vec3],
    normals: &[Vec3],
    uvs: &[Vec2],
    indices: &[u32],
) -> Vec<[f32; 4]> {
    let count = positions.len();
    let mut tan1 = vec![Vec3::ZERO; count];
    let mut tan2 = vec![Vec3::ZERO; count];

    for tri in indices.as_chunks::<3>().0 {
        let (i0, i1, i2) = (tri[0] as usize, tri[1] as usize, tri[2] as usize);
        if i0 >= count || i1 >= count || i2 >= count {
            continue;
        }
        let p0 = positions[i0];
        let p1 = positions[i1];
        let p2 = positions[i2];
        let uv0 = uvs.get(i0).copied().unwrap_or(Vec2::ZERO);
        let uv1 = uvs.get(i1).copied().unwrap_or(Vec2::ZERO);
        let uv2 = uvs.get(i2).copied().unwrap_or(Vec2::ZERO);

        let e1 = p1 - p0;
        let e2 = p2 - p0;
        let du1 = uv1.x - uv0.x;
        let dv1 = uv1.y - uv0.y;
        let du2 = uv2.x - uv0.x;
        let dv2 = uv2.y - uv0.y;

        let det = du1 * dv2 - du2 * dv1;
        if det.abs() < 1e-8 {
            continue;
        }
        let inv_det = 1.0 / det;
        let sdir = (e1 * dv2 - e2 * dv1) * inv_det;
        let tdir = (e2 * du1 - e1 * du2) * inv_det;

        tan1[i0] += sdir;
        tan1[i1] += sdir;
        tan1[i2] += sdir;
        tan2[i0] += tdir;
        tan2[i1] += tdir;
        tan2[i2] += tdir;
    }

    (0..count)
        .map(|i| {
            let n = normals.get(i).copied().unwrap_or(Vec3::Y);
            let t = tan1[i];
            let ortho = t - n * n.dot(t);
            if let Some(dir) = ortho.try_normalize() {
                let handedness = if n.cross(dir).dot(tan2[i]) < 0.0 {
                    -1.0
                } else {
                    1.0
                };
                [dir.x, dir.y, dir.z, handedness]
            } else {
                let fallback = if n.y.abs() < 0.99 { Vec3::Y } else { Vec3::X };
                let dir = fallback.cross(n).normalize_or_zero();
                [dir.x, dir.y, dir.z, 1.0]
            }
        })
        .collect()
}
