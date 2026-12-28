use crate::asset::{LoadedAsset, TextureData};
use glam::Vec3;
use image::{ImageFormat, RgbaImage};
use serde_json::{Value, json};
use std::io::{Cursor, Write};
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

    let mut bin = Vec::<u8>::new();
    let mut buffer_views = Vec::<Value>::new();
    let mut accessors = Vec::<Value>::new();

    let mut push_view = |data: &[u8], target: Option<u32>| -> usize {
        while !bin.len().is_multiple_of(4) {
            bin.push(0);
        }
        let offset = bin.len();
        bin.extend_from_slice(data);
        let mut view = json!({
            "buffer": 0,
            "byteOffset": offset,
            "byteLength": data.len(),
        });
        if let Some(t) = target {
            view["target"] = json!(t);
        }
        let idx = buffer_views.len();
        buffer_views.push(view);
        idx
    };

    // Pack mesh primitives
    let mut gltf_primitives = Vec::with_capacity(asset.primitives.len());
    for prim in &asset.primitives {
        if prim.vertices.is_empty() || prim.indices.is_empty() {
            continue;
        }

        let mut pos_bytes = Vec::with_capacity(prim.vertices.len() * 12);
        let mut nrm_bytes = Vec::with_capacity(prim.vertices.len() * 12);
        let mut tan_bytes = Vec::with_capacity(prim.vertices.len() * 16);
        let mut uv_bytes = Vec::with_capacity(prim.vertices.len() * 8);

        let mut min_p = [f32::INFINITY; 3];
        let mut max_p = [f32::NEG_INFINITY; 3];

        for v in &prim.vertices {
            for axis in 0..3 {
                min_p[axis] = min_p[axis].min(v.position[axis]);
                max_p[axis] = max_p[axis].max(v.position[axis]);
            }
            for f in v.position {
                pos_bytes.extend_from_slice(&f.to_le_bytes());
            }
            for f in v.normal {
                nrm_bytes.extend_from_slice(&f.to_le_bytes());
            }
            for f in v.tangent {
                tan_bytes.extend_from_slice(&f.to_le_bytes());
            }
            for f in v.uv {
                uv_bytes.extend_from_slice(&f.to_le_bytes());
            }
        }

        let mut idx_bytes = Vec::with_capacity(prim.indices.len() * 4);
        for &i in &prim.indices {
            idx_bytes.extend_from_slice(&i.to_le_bytes());
        }

        const ARRAY_BUFFER: u32 = 34962;
        const ELEMENT_ARRAY_BUFFER: u32 = 34963;

        let bv_pos = push_view(&pos_bytes, Some(ARRAY_BUFFER));
        let bv_nrm = push_view(&nrm_bytes, Some(ARRAY_BUFFER));
        let bv_tan = push_view(&tan_bytes, Some(ARRAY_BUFFER));
        let bv_uv = push_view(&uv_bytes, Some(ARRAY_BUFFER));
        let bv_idx = push_view(&idx_bytes, Some(ELEMENT_ARRAY_BUFFER));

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

    // Embed all loaded textures as PNG bufferViews
    let mut gltf_images = Vec::with_capacity(asset.textures.len());
    let mut gltf_textures = Vec::with_capacity(asset.textures.len());
    for tex in &asset.textures {
        let png_bytes = encode_texture_png(tex)?;
        let bv = push_view(&png_bytes, None);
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

    while !bin.len().is_multiple_of(4) {
        bin.push(0);
    }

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

    // Write companion .mtl (and any referenced base-color textures as PNGs)
    let mut mtl = String::from("# Exported by meshwatch\n");
    for (idx, mat) in asset.materials.iter().enumerate() {
        let safe_name = sanitize_obj_name(&mat.name, idx);
        let c = mat.base_color_factor;
        mtl.push_str(&format!("\nnewmtl {safe_name}\n"));
        mtl.push_str(&format!("Kd {:.5} {:.5} {:.5}\n", c[0], c[1], c[2]));
        mtl.push_str(&format!("d {:.5}\n", c[3]));
        if mat.emissive_factor != [0.0, 0.0, 0.0] {
            let e = mat.emissive_factor;
            mtl.push_str(&format!("Ke {:.5} {:.5} {:.5}\n", e[0], e[1], e[2]));
        }
        if let Some(tex_idx) = mat.base_color_texture
            && let Some(tex) = asset.textures.get(tex_idx)
        {
            let tex_file = format!("{base_stem}_{safe_name}_albedo.png");
            let png_bytes = encode_texture_png(tex)?;
            write_file_bytes(&out_dir.join(&tex_file), &png_bytes)?;
            mtl.push_str(&format!("map_Kd {tex_file}\n"));
        }
    }
    if !asset.materials.is_empty() {
        write_file_bytes(&mtl_path, mtl.as_bytes())?;
    }

    let mut obj = String::from("# Exported by meshwatch\n");
    if !asset.materials.is_empty() {
        obj.push_str(&format!("mtllib {mtl_filename}\n"));
    }

    let mut vertex_offset = 1usize;
    for (prim_idx, prim) in asset.primitives.iter().enumerate() {
        obj.push_str(&format!(
            "\ng {}\n",
            sanitize_obj_name(&prim.name, prim_idx)
        ));
        if let Some(mat_idx) = prim.material_index
            && let Some(mat) = asset.materials.get(mat_idx)
        {
            obj.push_str(&format!(
                "usemtl {}\n",
                sanitize_obj_name(&mat.name, mat_idx)
            ));
        }

        for v in &prim.vertices {
            obj.push_str(&format!(
                "v {:.6} {:.6} {:.6}\n",
                v.position[0], v.position[1], v.position[2]
            ));
        }
        for v in &prim.vertices {
            // OBJ uses bottom-left UV origin while glTF uses top-left
            obj.push_str(&format!("vt {:.6} {:.6}\n", v.uv[0], 1.0 - v.uv[1]));
        }
        for v in &prim.vertices {
            obj.push_str(&format!(
                "vn {:.6} {:.6} {:.6}\n",
                v.normal[0], v.normal[1], v.normal[2]
            ));
        }

        for tri in prim.indices.as_chunks::<3>().0 {
            let a = vertex_offset + tri[0] as usize;
            let b = vertex_offset + tri[1] as usize;
            let c = vertex_offset + tri[2] as usize;
            obj.push_str(&format!("f {a}/{a}/{a} {b}/{b}/{b} {c}/{c}/{c}\n"));
        }

        vertex_offset += prim.vertices.len();
    }

    write_file_bytes(obj_path, obj.as_bytes())
}

/// Exports the asset's triangles to a binary STL file (meters scale).
pub fn export_stl(asset: &LoadedAsset, path: impl AsRef<Path>) -> Result<(), ExportError> {
    let tri_count: usize = asset.primitives.iter().map(|p| p.indices.len() / 3).sum();
    if tri_count == 0 {
        return Err(ExportError::EmptyAsset);
    }

    let mut out = Vec::with_capacity(84 + tri_count * 50);
    let mut header = [0u8; 80];
    let title = b"Exported by meshwatch (meters, Y-up)";
    let copy_len = title.len().min(80);
    header[..copy_len].copy_from_slice(&title[..copy_len]);
    out.extend_from_slice(&header);
    out.extend_from_slice(&(tri_count as u32).to_le_bytes());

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

            for vec in [normal, p0, p1, p2] {
                for f in vec.to_array() {
                    out.extend_from_slice(&f.to_le_bytes());
                }
            }
            out.extend_from_slice(&0u16.to_le_bytes());
        }
    }

    write_file_bytes(path.as_ref(), &out)
}

/// Exports the asset to binary little-endian PLY (`.ply`) with positions, normals, and UVs.
pub fn export_ply(asset: &LoadedAsset, path: impl AsRef<Path>) -> Result<(), ExportError> {
    let vert_count: usize = asset.primitives.iter().map(|p| p.vertices.len()).sum();
    let tri_count: usize = asset.primitives.iter().map(|p| p.indices.len() / 3).sum();
    if vert_count == 0 || tri_count == 0 {
        return Err(ExportError::EmptyAsset);
    }

    let mut out = Vec::with_capacity(256 + vert_count * 32 + tri_count * 13);
    writeln!(out, "ply").ok();
    writeln!(out, "format binary_little_endian 1.0").ok();
    writeln!(out, "comment Exported by meshwatch").ok();
    writeln!(out, "element vertex {vert_count}").ok();
    writeln!(out, "property float x").ok();
    writeln!(out, "property float y").ok();
    writeln!(out, "property float z").ok();
    writeln!(out, "property float nx").ok();
    writeln!(out, "property float ny").ok();
    writeln!(out, "property float nz").ok();
    writeln!(out, "property float s").ok();
    writeln!(out, "property float t").ok();
    writeln!(out, "element face {tri_count}").ok();
    writeln!(out, "property list uchar uint vertex_indices").ok();
    writeln!(out, "end_header").ok();

    for prim in &asset.primitives {
        for v in &prim.vertices {
            for f in [
                v.position[0],
                v.position[1],
                v.position[2],
                v.normal[0],
                v.normal[1],
                v.normal[2],
                v.uv[0],
                v.uv[1],
            ] {
                out.extend_from_slice(&f.to_le_bytes());
            }
        }
    }

    let mut base = 0u32;
    for prim in &asset.primitives {
        for tri in prim.indices.as_chunks::<3>().0 {
            out.push(3u8);
            out.extend_from_slice(&(base + tri[0]).to_le_bytes());
            out.extend_from_slice(&(base + tri[1]).to_le_bytes());
            out.extend_from_slice(&(base + tri[2]).to_le_bytes());
        }
        base += prim.vertices.len() as u32;
    }

    write_file_bytes(path.as_ref(), &out)
}

fn encode_texture_png(tex: &TextureData) -> Result<Vec<u8>, ExportError> {
    let img = RgbaImage::from_raw(tex.width, tex.height, tex.rgba8.clone()).ok_or_else(|| {
        ExportError::Image(image::ImageError::Parameter(
            image::error::ParameterError::from_kind(
                image::error::ParameterErrorKind::DimensionMismatch,
            ),
        ))
    })?;
    let mut buf = Vec::new();
    img.write_to(&mut Cursor::new(&mut buf), ImageFormat::Png)?;
    Ok(buf)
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
