use crate::asset::{LoadedAsset, TextureData, TexturePixelFormat};
use glam::Vec3;
use image::{ImageBuffer, ImageFormat, Rgba};
#[cfg(not(target_arch = "wasm32"))]
use rayon::prelude::*;
use serde_json::{Value, json};
use std::fs::File;
use std::io::{BufWriter, Cursor, Write};
use std::path::{Path, PathBuf};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum ExportError {
    #[error("I/O error writing {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("failed to encode PNG texture: {0}")]
    Image(#[from] image::ImageError),
    #[error("cannot encode GPU block-compressed texture ({0}) to PNG during export")]
    CompressedTextureExport(&'static str),
    #[error("asset has no geometry to export")]
    EmptyAsset,
    #[error("unsupported export format '{0}' (supported: .glb, .obj, .stl, .ply)")]
    UnsupportedFormat(String),
}

/// Supported 3D geometry export formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportFormat {
    Glb,
    Obj,
    Stl,
    Ply,
}

impl ExportFormat {
    pub fn from_path(path: &Path) -> Result<Self, ExportError> {
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        match ext.as_str() {
            "glb" => Ok(Self::Glb),
            "obj" => Ok(Self::Obj),
            "stl" => Ok(Self::Stl),
            "ply" => Ok(Self::Ply),
            other => Err(ExportError::UnsupportedFormat(other.to_string())),
        }
    }
}

/// Exports a loaded asset by inferring the format from the output file extension.
pub fn export_asset(asset: &LoadedAsset, path: impl AsRef<Path>) -> Result<(), ExportError> {
    let path = path.as_ref();
    match ExportFormat::from_path(path)? {
        ExportFormat::Glb => export_glb(asset, path),
        ExportFormat::Obj => export_obj(asset, path),
        ExportFormat::Stl => export_stl(asset, path),
        ExportFormat::Ply => export_ply(asset, path),
    }
}

/// Exports a self-contained GLB 2.0 binary file with all active textures embedded as PNG.
pub fn export_glb(asset: &LoadedAsset, path: impl AsRef<Path>) -> Result<(), ExportError> {
    let bytes = encode_glb_bytes(asset)?;
    write_file_bytes(path.as_ref(), &bytes)
}

/// Encodes a loaded asset as a self-contained GLB 2.0 binary buffer.
pub fn encode_glb_bytes(asset: &LoadedAsset) -> Result<Vec<u8>, ExportError> {
    if asset.primitives.is_empty() {
        return Err(ExportError::EmptyAsset);
    }

    let est_geo_bytes: usize = asset
        .primitives
        .iter()
        .map(|p| p.vertices.len() * 48 + p.indices.len() * 4 + 32)
        .sum();
    let mut bin = Vec::<u8>::with_capacity(est_geo_bytes);
    let mut buffer_views = Vec::<Value>::new();
    let mut accessors = Vec::<Value>::new();

    const ARRAY_BUFFER: u32 = 34962;
    const ELEMENT_ARRAY_BUFFER: u32 = 34963;

    let align_bin = |bin: &mut Vec<u8>| {
        let rem = bin.len() & 3;
        if rem != 0 {
            bin.resize(bin.len() + (4 - rem), 0);
        }
    };

    let push_view_meta =
        |buffer_views: &mut Vec<Value>, offset: usize, len: usize, target: Option<u32>| -> usize {
            let mut view = json!({
                "buffer": 0,
                "byteOffset": offset,
                "byteLength": len,
            });
            if let Some(t) = target {
                view["target"] = json!(t);
            }
            let idx = buffer_views.len();
            buffer_views.push(view);
            idx
        };

    // Pack mesh primitives directly into `bin` without intermediate attribute Vecs
    let mut gltf_primitives = Vec::with_capacity(asset.primitives.len());
    for prim in &asset.primitives {
        if prim.vertices.is_empty() || prim.indices.is_empty() {
            continue;
        }

        let mut min_p = [f32::INFINITY; 3];
        let mut max_p = [f32::NEG_INFINITY; 3];

        // POSITION
        align_bin(&mut bin);
        let pos_off = bin.len();
        for v in &prim.vertices {
            for axis in 0..3 {
                min_p[axis] = min_p[axis].min(v.position[axis]);
                max_p[axis] = max_p[axis].max(v.position[axis]);
            }
            for f in v.position {
                bin.extend_from_slice(&f.to_le_bytes());
            }
        }
        let bv_pos = push_view_meta(
            &mut buffer_views,
            pos_off,
            bin.len() - pos_off,
            Some(ARRAY_BUFFER),
        );

        // NORMAL
        align_bin(&mut bin);
        let nrm_off = bin.len();
        for v in &prim.vertices {
            for f in v.normal {
                bin.extend_from_slice(&f.to_le_bytes());
            }
        }
        let bv_nrm = push_view_meta(
            &mut buffer_views,
            nrm_off,
            bin.len() - nrm_off,
            Some(ARRAY_BUFFER),
        );

        // TANGENT
        align_bin(&mut bin);
        let tan_off = bin.len();
        for v in &prim.vertices {
            for f in v.tangent {
                bin.extend_from_slice(&f.to_le_bytes());
            }
        }
        let bv_tan = push_view_meta(
            &mut buffer_views,
            tan_off,
            bin.len() - tan_off,
            Some(ARRAY_BUFFER),
        );

        // TEXCOORD_0
        align_bin(&mut bin);
        let uv_off = bin.len();
        for v in &prim.vertices {
            for f in v.uv {
                bin.extend_from_slice(&f.to_le_bytes());
            }
        }
        let bv_uv = push_view_meta(
            &mut buffer_views,
            uv_off,
            bin.len() - uv_off,
            Some(ARRAY_BUFFER),
        );

        // INDICES
        align_bin(&mut bin);
        let idx_off = bin.len();
        #[cfg(target_endian = "little")]
        bin.extend_from_slice(bytemuck::cast_slice(&prim.indices));
        #[cfg(not(target_endian = "little"))]
        for &i in &prim.indices {
            bin.extend_from_slice(&i.to_le_bytes());
        }
        let bv_idx = push_view_meta(
            &mut buffer_views,
            idx_off,
            bin.len() - idx_off,
            Some(ELEMENT_ARRAY_BUFFER),
        );

        let vcount = prim.vertices.len();
        let icount = prim.indices.len();

        let acc_pos = accessors.len();
        accessors.push(json!({
            "bufferView": bv_pos,
            "componentType": 5126,
            "count": vcount,
            "type": "VEC3",
            "min": min_p,
            "max": max_p,
        }));
        let acc_nrm = accessors.len();
        accessors.push(json!({
            "bufferView": bv_nrm,
            "componentType": 5126,
            "count": vcount,
            "type": "VEC3",
        }));
        let acc_tan = accessors.len();
        accessors.push(json!({
            "bufferView": bv_tan,
            "componentType": 5126,
            "count": vcount,
            "type": "VEC4",
        }));
        let acc_uv = accessors.len();
        accessors.push(json!({
            "bufferView": bv_uv,
            "componentType": 5126,
            "count": vcount,
            "type": "VEC2",
        }));
        let acc_idx = accessors.len();
        accessors.push(json!({
            "bufferView": bv_idx,
            "componentType": 5125,
            "count": icount,
            "type": "SCALAR",
        }));

        let mut prim_obj = json!({
            "attributes": {
                "POSITION": acc_pos,
                "NORMAL": acc_nrm,
                "TANGENT": acc_tan,
                "TEXCOORD_0": acc_uv,
            },
            "indices": acc_idx,
        });
        if let Some(mat_idx) = prim.material_index
            && mat_idx < asset.materials.len()
        {
            prim_obj["material"] = json!(mat_idx);
        }
        gltf_primitives.push(prim_obj);
    }

    if gltf_primitives.is_empty() {
        return Err(ExportError::EmptyAsset);
    }

    // Embed all loaded textures as PNG bufferViews (parallelized across cores on native via rayon)
    let mut gltf_images = Vec::with_capacity(asset.textures.len());
    let mut gltf_textures = Vec::with_capacity(asset.textures.len());
    #[cfg(not(target_arch = "wasm32"))]
    let use_parallel_png = asset.textures.len() >= 2;
    #[cfg(target_arch = "wasm32")]
    let use_parallel_png = false;

    if use_parallel_png {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let encoded_pngs: Vec<Vec<u8>> = asset
                .textures
                .par_iter()
                .map(|tex| {
                    let mut buf = Vec::new();
                    encode_texture_png_into(tex, &mut buf)?;
                    Ok(buf)
                })
                .collect::<Result<Vec<_>, ExportError>>()?;
            let total_png_bytes: usize = encoded_pngs.iter().map(|b| b.len() + 4).sum();
            bin.reserve(total_png_bytes);
            for (tex, png_bytes) in asset.textures.iter().zip(encoded_pngs) {
                align_bin(&mut bin);
                let tex_off = bin.len();
                bin.extend_from_slice(&png_bytes);
                let bv = push_view_meta(&mut buffer_views, tex_off, png_bytes.len(), None);
                let img_idx = gltf_images.len();
                let mut img_obj = json!({
                    "bufferView": bv,
                    "mimeType": "image/png",
                });
                if let Some(name) = &tex.name {
                    img_obj["name"] = json!(name);
                }
                gltf_images.push(img_obj);
                gltf_textures.push(json!({ "source": img_idx }));
            }
        }
    } else {
        for tex in &asset.textures {
            align_bin(&mut bin);
            let tex_off = bin.len();
            encode_texture_png_into(tex, &mut bin)?;
            let bv = push_view_meta(&mut buffer_views, tex_off, bin.len() - tex_off, None);
            let img_idx = gltf_images.len();
            let mut img_obj = json!({
                "bufferView": bv,
                "mimeType": "image/png",
            });
            if let Some(name) = &tex.name {
                img_obj["name"] = json!(name);
            }
            gltf_images.push(img_obj);
            gltf_textures.push(json!({ "source": img_idx }));
        }
    }

    // Serialize materials
    let mut gltf_materials = Vec::with_capacity(asset.materials.len());
    for mat in &asset.materials {
        let mut pbr = json!({
            "baseColorFactor": mat.base_color_factor,
            "metallicFactor": mat.metallic_factor,
            "roughnessFactor": mat.roughness_factor,
        });
        if let Some(idx) = mat.base_color_texture
            && idx < gltf_textures.len()
        {
            pbr["baseColorTexture"] = json!({ "index": idx });
        }
        if let Some(idx) = mat.metallic_roughness_texture
            && idx < gltf_textures.len()
        {
            pbr["metallicRoughnessTexture"] = json!({ "index": idx });
        }

        let mut mat_obj = json!({
            "name": mat.name,
            "pbrMetallicRoughness": pbr,
            "doubleSided": mat.double_sided,
        });
        if let Some(idx) = mat.normal_texture
            && idx < gltf_textures.len()
        {
            mat_obj["normalTexture"] = json!({ "index": idx });
        }
        if let Some(idx) = mat.occlusion_texture
            && idx < gltf_textures.len()
        {
            mat_obj["occlusionTexture"] = json!({ "index": idx });
        }
        if let Some(idx) = mat.emissive_texture
            && idx < gltf_textures.len()
        {
            mat_obj["emissiveTexture"] = json!({ "index": idx });
        }
        if mat.emissive_factor != [0.0, 0.0, 0.0] {
            mat_obj["emissiveFactor"] = json!(mat.emissive_factor);
        }
        gltf_materials.push(mat_obj);
    }

    align_bin(&mut bin);

    let mut root = json!({
        "asset": {
            "version": "2.0",
            "generator": format!("meshwatch {}", crate::about::VERSION),
        },
        "scene": 0,
        "scenes": [{ "nodes": [0] }],
        "nodes": [{ "name": asset.name, "mesh": 0 }],
        "meshes": [{ "name": asset.name, "primitives": gltf_primitives }],
        "buffers": [{ "byteLength": bin.len() }],
        "bufferViews": buffer_views,
        "accessors": accessors,
    });
    if !gltf_materials.is_empty() {
        root["materials"] = json!(gltf_materials);
    }
    if !gltf_textures.is_empty() {
        root["textures"] = json!(gltf_textures);
        root["images"] = json!(gltf_images);
    }

    let mut json_bytes = serde_json::to_vec(&root).expect("serialize glTF JSON");
    while !json_bytes.len().is_multiple_of(4) {
        json_bytes.push(b' ');
    }

    let total_len = 12 + 8 + json_bytes.len() + 8 + bin.len();
    let mut glb = Vec::with_capacity(total_len);
    // GLB header: magic "glTF", version 2, total byte length
    glb.extend_from_slice(&0x46546C67u32.to_le_bytes());
    glb.extend_from_slice(&2u32.to_le_bytes());
    glb.extend_from_slice(&(total_len as u32).to_le_bytes());
    // JSON chunk
    glb.extend_from_slice(&(json_bytes.len() as u32).to_le_bytes());
    glb.extend_from_slice(&0x4E4F534Au32.to_le_bytes());
    glb.extend_from_slice(&json_bytes);
    // BIN chunk
    glb.extend_from_slice(&(bin.len() as u32).to_le_bytes());
    glb.extend_from_slice(&0x004E4942u32.to_le_bytes());
    glb.extend_from_slice(&bin);

    Ok(glb)
}

/// Exports the asset to Wavefront OBJ (`.obj`) alongside a companion `.mtl` file and base-color PNGs.
pub fn export_obj(asset: &LoadedAsset, path: impl AsRef<Path>) -> Result<(), ExportError> {
    if asset.primitives.is_empty() {
        return Err(ExportError::EmptyAsset);
    }
    let obj_path = path.as_ref();
    let mtl_path = obj_path.with_extension("mtl");
    let mtl_filename = mtl_path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("material.mtl");
    let base_stem = obj_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("mesh");
    let out_dir = obj_path.parent().unwrap_or_else(|| Path::new("."));

    // Precompute sanitized material names once
    let safe_mat_names: Vec<String> = asset
        .materials
        .iter()
        .enumerate()
        .map(|(idx, mat)| sanitize_obj_name(&mat.name, idx))
        .collect();

    // Write companion .mtl (and any referenced base-color textures as PNGs in parallel)
    if !asset.materials.is_empty() {
        let mut mtl_out = create_buffered_file(&mtl_path)?;
        let map_io = |source| ExportError::Io {
            path: mtl_path.clone(),
            source,
        };
        let mut tex_jobs: Vec<(&TextureData, PathBuf)> = Vec::new();
        writeln!(mtl_out, "# Exported by meshwatch").map_err(map_io)?;
        for (idx, mat) in asset.materials.iter().enumerate() {
            let safe_name = &safe_mat_names[idx];
            let c = mat.base_color_factor;
            writeln!(mtl_out, "\nnewmtl {safe_name}").map_err(map_io)?;
            writeln!(mtl_out, "Kd {:.5} {:.5} {:.5}", c[0], c[1], c[2]).map_err(map_io)?;
            writeln!(mtl_out, "d {:.5}", c[3]).map_err(map_io)?;
            if mat.emissive_factor != [0.0, 0.0, 0.0] {
                let e = mat.emissive_factor;
                writeln!(mtl_out, "Ke {:.5} {:.5} {:.5}", e[0], e[1], e[2]).map_err(map_io)?;
            }
            if let Some(tex_idx) = mat.base_color_texture
                && let Some(tex) = asset.textures.get(tex_idx)
            {
                let tex_file = format!("{base_stem}_{safe_name}_albedo.png");
                tex_jobs.push((tex, out_dir.join(&tex_file)));
                writeln!(mtl_out, "map_Kd {tex_file}").map_err(map_io)?;
            }
        }
        mtl_out.flush().map_err(map_io)?;

        #[cfg(not(target_arch = "wasm32"))]
        if tex_jobs.len() >= 2 {
            tex_jobs.par_iter().try_for_each(|(tex, dest_path)| {
                let mut png_bytes = Vec::new();
                encode_texture_png_into(tex, &mut png_bytes)?;
                write_file_bytes(dest_path, &png_bytes)
            })?;
        } else {
            for (tex, dest_path) in tex_jobs {
                let mut png_bytes = Vec::new();
                encode_texture_png_into(tex, &mut png_bytes)?;
                write_file_bytes(&dest_path, &png_bytes)?;
            }
        }
        #[cfg(target_arch = "wasm32")]
        for (tex, dest_path) in tex_jobs {
            let mut png_bytes = Vec::new();
            encode_texture_png_into(tex, &mut png_bytes)?;
            write_file_bytes(&dest_path, &png_bytes)?;
        }
    }

    let mut obj_out = create_buffered_file(obj_path)?;
    let map_io = |source| ExportError::Io {
        path: obj_path.to_path_buf(),
        source,
    };
    writeln!(obj_out, "# Exported by meshwatch").map_err(map_io)?;
    if !asset.materials.is_empty() {
        writeln!(obj_out, "mtllib {mtl_filename}").map_err(map_io)?;
    }

    let mut vertex_offset = 1usize;
    for (prim_idx, prim) in asset.primitives.iter().enumerate() {
        let safe_prim = sanitize_obj_name(&prim.name, prim_idx);
        writeln!(obj_out, "\ng {safe_prim}").map_err(map_io)?;
        if let Some(mat_idx) = prim.material_index
            && let Some(mat_name) = safe_mat_names.get(mat_idx)
        {
            writeln!(obj_out, "usemtl {mat_name}").map_err(map_io)?;
        }

        for v in &prim.vertices {
            writeln!(
                obj_out,
                "v {:.6} {:.6} {:.6}",
                v.position[0], v.position[1], v.position[2]
            )
            .map_err(map_io)?;
        }
        for v in &prim.vertices {
            // OBJ uses bottom-left UV origin while glTF uses top-left
            writeln!(obj_out, "vt {:.6} {:.6}", v.uv[0], 1.0 - v.uv[1]).map_err(map_io)?;
        }
        for v in &prim.vertices {
            writeln!(
                obj_out,
                "vn {:.6} {:.6} {:.6}",
                v.normal[0], v.normal[1], v.normal[2]
            )
            .map_err(map_io)?;
        }

        for tri in prim.indices.as_chunks::<3>().0 {
            let a = vertex_offset + tri[0] as usize;
            let b = vertex_offset + tri[1] as usize;
            let c = vertex_offset + tri[2] as usize;
            writeln!(obj_out, "f {a}/{a}/{a} {b}/{b}/{b} {c}/{c}/{c}").map_err(map_io)?;
        }

        vertex_offset += prim.vertices.len();
    }

    obj_out.flush().map_err(map_io)
}

/// Exports the asset's triangles to a binary STL file (meters scale).
pub fn export_stl(asset: &LoadedAsset, path: impl AsRef<Path>) -> Result<(), ExportError> {
    let tri_count: usize = asset.primitives.iter().map(|p| p.indices.len() / 3).sum();
    if tri_count == 0 {
        return Err(ExportError::EmptyAsset);
    }

    let path = path.as_ref();
    let mut out = create_buffered_file(path)?;
    let map_io = |source| ExportError::Io {
        path: path.to_path_buf(),
        source,
    };

    let mut header = [0u8; 80];
    let title = b"Exported by meshwatch (meters, Y-up)";
    let copy_len = title.len().min(80);
    header[..copy_len].copy_from_slice(&title[..copy_len]);
    out.write_all(&header).map_err(map_io)?;
    out.write_all(&(tri_count as u32).to_le_bytes())
        .map_err(map_io)?;

    let mut rec = [0u8; 50];
    for prim in &asset.primitives {
        for tri in prim.indices.as_chunks::<3>().0 {
            let Some(v0) = prim.vertices.get(tri[0] as usize) else {
                continue;
            };
            let Some(v1) = prim.vertices.get(tri[1] as usize) else {
                continue;
            };
            let Some(v2) = prim.vertices.get(tri[2] as usize) else {
                continue;
            };
            let p0 = Vec3::from_array(v0.position);
            let p1 = Vec3::from_array(v1.position);
            let p2 = Vec3::from_array(v2.position);
            let normal = (p1 - p0).cross(p2 - p0).normalize_or_zero();

            let mut off = 0;
            for vec in [normal, p0, p1, p2] {
                for f in vec.to_array() {
                    rec[off..off + 4].copy_from_slice(&f.to_le_bytes());
                    off += 4;
                }
            }
            rec[48] = 0;
            rec[49] = 0;
            out.write_all(&rec).map_err(map_io)?;
        }
    }

    out.flush().map_err(map_io)
}

/// Exports the asset to binary little-endian PLY (`.ply`) with positions, normals, and UVs.
pub fn export_ply(asset: &LoadedAsset, path: impl AsRef<Path>) -> Result<(), ExportError> {
    let vert_count: usize = asset.primitives.iter().map(|p| p.vertices.len()).sum();
    let tri_count: usize = asset.primitives.iter().map(|p| p.indices.len() / 3).sum();
    if vert_count == 0 || tri_count == 0 {
        return Err(ExportError::EmptyAsset);
    }

    let path = path.as_ref();
    let mut out = create_buffered_file(path)?;
    let map_io = |source| ExportError::Io {
        path: path.to_path_buf(),
        source,
    };

    write!(
        out,
        "ply\n\
         format binary_little_endian 1.0\n\
         comment Exported by meshwatch\n\
         element vertex {vert_count}\n\
         property float x\n\
         property float y\n\
         property float z\n\
         property float nx\n\
         property float ny\n\
         property float nz\n\
         property float s\n\
         property float t\n\
         element face {tri_count}\n\
         property list uchar uint vertex_indices\n\
         end_header\n"
    )
    .map_err(map_io)?;

    let mut vbuf = [0u8; 32];
    for prim in &asset.primitives {
        for v in &prim.vertices {
            let fields = [
                v.position[0],
                v.position[1],
                v.position[2],
                v.normal[0],
                v.normal[1],
                v.normal[2],
                v.uv[0],
                v.uv[1],
            ];
            for (i, f) in fields.into_iter().enumerate() {
                vbuf[i * 4..i * 4 + 4].copy_from_slice(&f.to_le_bytes());
            }
            out.write_all(&vbuf).map_err(map_io)?;
        }
    }

    let mut fbuf = [0u8; 13];
    fbuf[0] = 3u8;
    let mut base = 0u32;
    for prim in &asset.primitives {
        for tri in prim.indices.as_chunks::<3>().0 {
            fbuf[1..5].copy_from_slice(&(base + tri[0]).to_le_bytes());
            fbuf[5..9].copy_from_slice(&(base + tri[1]).to_le_bytes());
            fbuf[9..13].copy_from_slice(&(base + tri[2]).to_le_bytes());
            out.write_all(&fbuf).map_err(map_io)?;
        }
        base += prim.vertices.len() as u32;
    }

    out.flush().map_err(map_io)
}

/// Zero-copy PNG encoder borrowing `tex.rgba8` directly without cloning the pixel buffer.
fn encode_texture_png_into(tex: &TextureData, dest: &mut Vec<u8>) -> Result<(), ExportError> {
    if tex.format != TexturePixelFormat::Rgba8 {
        return Err(ExportError::CompressedTextureExport(tex.format.label()));
    }
    let img = ImageBuffer::<Rgba<u8>, &[u8]>::from_raw(tex.width, tex.height, tex.rgba8.as_slice())
        .ok_or_else(|| {
            ExportError::Image(image::ImageError::Parameter(
                image::error::ParameterError::from_kind(
                    image::error::ParameterErrorKind::DimensionMismatch,
                ),
            ))
        })?;
    let mut cursor = Cursor::new(dest);
    cursor.set_position(cursor.get_ref().len() as u64);
    img.write_to(&mut cursor, ImageFormat::Png)?;
    Ok(())
}

fn sanitize_obj_name(raw: &str, fallback_idx: usize) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if cleaned.is_empty() {
        format!("item_{fallback_idx}")
    } else {
        cleaned
    }
}

fn create_buffered_file(path: &Path) -> Result<BufWriter<File>, ExportError> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|source| ExportError::Io {
            path: parent.to_path_buf(),
            source,
        })?;
    }
    let file = File::create(path).map_err(|source| ExportError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    Ok(BufWriter::with_capacity(64 * 1024, file))
}

fn write_file_bytes(path: &Path, data: &[u8]) -> Result<(), ExportError> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|source| ExportError::Io {
            path: parent.to_path_buf(),
            source,
        })?;
    }
    std::fs::write(path, data).map_err(|source| ExportError::Io {
        path: path.to_path_buf(),
        source,
    })
}
