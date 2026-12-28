struct CameraUniform {
    view_proj: mat4x4<f32>,
    camera_pos: vec4<f32>,
    // 0 = PBR Lit, 1 = Base Color, 2 = Normal, 3 = Metallic, 4 = Roughness,
    // 5 = Emissive, 6 = AO, 7 = UVs, 8 = Clay, 9 = Backfaces, 10 = UV Checker
    render_mode: u32,
    // 0 = Studio, 1 = Rim, 2 = Flat
    lighting_preset: u32,
    _pad1: u32,
    _pad2: u32,
};

struct MaterialUniform {
    base_color_factor: vec4<f32>,
    emissive_factor: vec4<f32>,
    metallic_factor: f32,
    roughness_factor: f32,
    has_normal_map: u32,
    _pad: u32,
};

struct SkinUniform {
    node_matrix: mat4x4<f32>,
    // 0 = static pass-through, 1 = rigid node transform, 2 = skeletal LBS
    mode: u32,
    joint_offset: u32,
    joint_count: u32,
    _pad: u32,
};

struct SkinWeight {
    joints: vec4<u32>,
    weights: vec4<f32>,
};

@group(0) @binding(0)
var<uniform> camera: CameraUniform;

@group(1) @binding(0)
var<uniform> material: MaterialUniform;
@group(1) @binding(1)
var base_color_tex: texture_2d<f32>;
@group(1) @binding(2)
var normal_tex: texture_2d<f32>;
@group(1) @binding(3)
var mr_tex: texture_2d<f32>;
@group(1) @binding(4)
var ao_tex: texture_2d<f32>;
@group(1) @binding(5)
var emissive_tex: texture_2d<f32>;
@group(1) @binding(6)
var mat_sampler: sampler;

@group(2) @binding(0)
var<uniform> skin_info: SkinUniform;
@group(2) @binding(1)
var<storage, read> joint_matrices: array<mat4x4<f32>>;
@group(2) @binding(2)
var<storage, read> skin_weights: array<SkinWeight>;

struct VertexInput {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) tangent: vec4<f32>,
    @location(3) uv: vec2<f32>,
};

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) world_normal: vec3<f32>,
    @location(2) world_tangent: vec4<f32>,
    @location(3) uv: vec2<f32>,
};

fn cofactor_normal_matrix(c0: vec3<f32>, c1: vec3<f32>, c2: vec3<f32>) -> mat3x3<f32> {
    let r0 = cross(c1, c2);
    let r1 = cross(c2, c0);
    let r2 = cross(c0, c1);
    let det = dot(c0, r0);
    if abs(det) <= 1e-8 {
        return mat3x3<f32>(
            vec3<f32>(1.0, 0.0, 0.0),
            vec3<f32>(0.0, 1.0, 0.0),
            vec3<f32>(0.0, 0.0, 1.0),
        );
    }
    if det < 0.0 {
        return mat3x3<f32>(-r0, -r1, -r2);
    }
    return mat3x3<f32>(r0, r1, r2);
}

fn safe_normalize(v: vec3<f32>, fallback: vec3<f32>) -> vec3<f32> {
    let len_sq = dot(v, v);
    if len_sq > 1e-12 {
        return v * inverseSqrt(len_sq);
    }
    return fallback;
}

@vertex
fn vs_main(in: VertexInput, @builtin(vertex_index) vid: u32) -> VertexOutput {
    var world_pos = in.position;
    var world_normal = safe_normalize(in.normal, vec3<f32>(0.0, 1.0, 0.0));
    var world_tangent = in.tangent;

    if skin_info.mode != 0u {
        var m = skin_info.node_matrix;
        if skin_info.mode == 2u {
            let sw = skin_weights[vid];
            let w = sw.weights;
            let w_sum = w.x + w.y + w.z + w.w;
            if w_sum > 1e-6 {
                let nw = w * (1.0 / w_sum);
                var acc = mat4x4<f32>(
                    vec4<f32>(0.0),
                    vec4<f32>(0.0),
                    vec4<f32>(0.0),
                    vec4<f32>(0.0),
                );
                let base = skin_info.joint_offset;
                let count = skin_info.joint_count;
                if nw.x > 0.0 && sw.joints.x < count {
                    acc = acc + joint_matrices[base + sw.joints.x] * nw.x;
                }
                if nw.y > 0.0 && sw.joints.y < count {
                    acc = acc + joint_matrices[base + sw.joints.y] * nw.y;
                }
                if nw.z > 0.0 && sw.joints.z < count {
                    acc = acc + joint_matrices[base + sw.joints.z] * nw.z;
                }
                if nw.w > 0.0 && sw.joints.w < count {
                    acc = acc + joint_matrices[base + sw.joints.w] * nw.w;
                }
                m = acc;
            }
        }

        world_pos = (m * vec4<f32>(in.position, 1.0)).xyz;
        let c0 = m[0].xyz;
        let c1 = m[1].xyz;
        let c2 = m[2].xyz;
        let linear = mat3x3<f32>(c0, c1, c2);
        let normal_mat = cofactor_normal_matrix(c0, c1, c2);
        world_normal = safe_normalize(normal_mat * in.normal, vec3<f32>(0.0, 1.0, 0.0));
        let tan_dir = safe_normalize(linear * in.tangent.xyz, vec3<f32>(1.0, 0.0, 0.0));
        world_tangent = vec4<f32>(tan_dir, in.tangent.w);
    }

    var out: VertexOutput;
    out.clip_position = camera.view_proj * vec4<f32>(world_pos, 1.0);
    out.world_pos = world_pos;
    out.world_normal = world_normal;
    out.world_tangent = world_tangent;
    out.uv = in.uv;
    return out;
}

const PI: f32 = 3.14159265359;

fn distribution_ggx(n: vec3<f32>, h: vec3<f32>, roughness: f32) -> f32 {
    let a = roughness * roughness;
    let a2 = a * a;
    let ndoth = max(dot(n, h), 0.0);
    let ndoth2 = ndoth * ndoth;
    let denom = ndoth2 * (a2 - 1.0) + 1.0;
    return a2 / max(PI * denom * denom, 0.0001);
}

fn geometry_schlick_ggx(ndotv: f32, roughness: f32) -> f32 {
    let r = roughness + 1.0;
    let k = (r * r) / 8.0;
    return ndotv / max(ndotv * (1.0 - k) + k, 0.0001);
}

fn geometry_smith(n: vec3<f32>, v: vec3<f32>, l: vec3<f32>, roughness: f32) -> f32 {
    let ndotv = max(dot(n, v), 0.0);
    let ndotl = max(dot(n, l), 0.0);
    return geometry_schlick_ggx(ndotv, roughness) * geometry_schlick_ggx(ndotl, roughness);
}

fn fresnel_schlick(cos_theta: f32, f0: vec3<f32>) -> vec3<f32> {
    return f0 + (1.0 - f0) * pow(clamp(1.0 - cos_theta, 0.0, 1.0), 5.0);
}

fn eval_dir_light(
    light_dir: vec3<f32>,
    radiance: vec3<f32>,
    n: vec3<f32>,
    v: vec3<f32>,
    albedo: vec3<f32>,
    metallic: f32,
    roughness: f32,
    f0: vec3<f32>,
) -> vec3<f32> {
    let l = normalize(light_dir);
    let h = normalize(v + l);
    let ndotl = max(dot(n, l), 0.0);
    if ndotl <= 0.0 {
        return vec3<f32>(0.0);
    }

    let ndf = distribution_ggx(n, h, roughness);
    let g = geometry_smith(n, v, l, roughness);
    let f = fresnel_schlick(max(dot(h, v), 0.0), f0);

    let ndotv = max(dot(n, v), 0.001);
    let specular = (ndf * g * f) / max(4.0 * ndotv * ndotl, 0.001);

    let ks = f;
    let kd = (vec3<f32>(1.0) - ks) * (1.0 - metallic);
    let diffuse = kd * albedo / PI;

    return (diffuse + specular) * radiance * ndotl;
}

fn aces_tonemap(x: vec3<f32>) -> vec3<f32> {
    let a = 2.51;
    let b = 0.03;
    let c = 2.43;
    let d = 0.59;
    let e = 0.14;
    return clamp((x * (a * x + b)) / (x * (c * x + d) + e), vec3<f32>(0.0), vec3<f32>(1.0));
}

fn eval_uv_checker(uv: vec2<f32>) -> vec3<f32> {
    let coarse = floor(uv * 8.0);
    let fine = floor(uv * 32.0);
    let c_check = abs((coarse.x + coarse.y) - 2.0 * floor((coarse.x + coarse.y) * 0.5));
    let f_check = abs((fine.x + fine.y) - 2.0 * floor((fine.x + fine.y) * 0.5));
    let uv_tint = vec3<f32>(fract(uv.x), fract(uv.y), 0.22);
    let checker_lum = mix(0.26, 0.88, c_check) * mix(0.86, 1.0, f_check);
    return mix(vec3<f32>(checker_lum), uv_tint * checker_lum * 1.15, 0.42);
}

fn eval_texel_density_checker(uv: vec2<f32>) -> vec3<f32> {
    let tile_uv = fract(uv);
    // Quadrant tinting for immediate orientation & flipped-UV identification
    let qx = step(0.5, tile_uv.x);
    let qy = step(0.5, tile_uv.y);
    var quad_color = vec3<f32>(0.90, 0.36, 0.34); // bottom-left: coral
    if qx > 0.5 && qy < 0.5 {
        quad_color = vec3<f32>(0.32, 0.66, 0.94); // bottom-right: sky blue
    } else if qx < 0.5 && qy > 0.5 {
        quad_color = vec3<f32>(0.34, 0.80, 0.54); // top-left: emerald
    } else if qx > 0.5 && qy > 0.5 {
        quad_color = vec3<f32>(0.94, 0.72, 0.28); // top-right: amber
    }

    // Multi-scale checkers: 8x8 macro + 32x32 micro
    let macro_id = floor(uv * 8.0);
    let micro_id = floor(uv * 32.0);
    let macro_odd = abs((macro_id.x + macro_id.y) - 2.0 * floor((macro_id.x + macro_id.y) * 0.5));
    let micro_odd = abs((micro_id.x + micro_id.y) - 2.0 * floor((micro_id.x + micro_id.y) * 0.5));

    let base_lum = mix(0.22, 0.90, macro_odd) * mix(0.84, 1.0, micro_odd);
    var col = mix(vec3<f32>(base_lum), quad_color * mix(0.32, 0.96, macro_odd), 0.46);

    // Orientation cue inside each 8x8 cell (bright corner marker at local U<0.22, V<0.22)
    let cell_uv = fract(uv * 8.0);
    if cell_uv.x < 0.18 && cell_uv.y < 0.18 {
        col = mix(col, vec3<f32>(1.0, 1.0, 1.0), 0.45);
    }

    // Crisp anti-aliased grid lines at 32x32, 8x8, and 1x1 tile boundaries
    let fw = max(fwidth(uv), vec2<f32>(0.0005));
    let g32 = abs(fract(uv * 32.0 - 0.5) - 0.5) / (fw * 32.0);
    let line32 = 1.0 - clamp(min(g32.x, g32.y), 0.0, 1.0);

    let g8 = abs(fract(uv * 8.0 - 0.5) - 0.5) / (fw * 8.0);
    let line8 = 1.0 - clamp(min(g8.x, g8.y), 0.0, 1.0);

    let g1 = abs(fract(uv - 0.5) - 0.5) / fw;
    let line1 = 1.0 - clamp(min(g1.x, g1.y), 0.0, 1.0);

    col = mix(col, vec3<f32>(0.10, 0.12, 0.16), line32 * 0.35);
    col = mix(col, vec3<f32>(0.04, 0.05, 0.08), line8 * 0.65);
    col = mix(col, vec3<f32>(1.0, 0.98, 0.90), line1 * 0.85);
    return col;
}

@fragment
fn fs_main(in: VertexOutput, @builtin(front_facing) is_front: bool) -> @location(0) vec4<f32> {
    let tex_albedo = textureSample(base_color_tex, mat_sampler, in.uv);
    let tex_mr = textureSample(mr_tex, mat_sampler, in.uv);
    let tex_normal = textureSample(normal_tex, mat_sampler, in.uv);
    let tex_ao = textureSample(ao_tex, mat_sampler, in.uv);
    let tex_emissive = textureSample(emissive_tex, mat_sampler, in.uv);

    let albedo = tex_albedo.rgb * material.base_color_factor.rgb;
    let metallic = clamp(tex_mr.b * material.metallic_factor, 0.0, 1.0);
    let roughness = clamp(tex_mr.g * material.roughness_factor, 0.04, 1.0);
    let ao = clamp(tex_ao.r, 0.0, 1.0);
    let emissive = tex_emissive.rgb * material.emissive_factor.rgb;

    var geom_n = normalize(in.world_normal);
    if !is_front {
        geom_n = -geom_n;
    }

    var n = geom_n;
    if material.has_normal_map != 0u {
        let t_raw = in.world_tangent.xyz - n * dot(n, in.world_tangent.xyz);
        let t_len = length(t_raw);
        if t_len > 0.0001 {
            let t = t_raw / t_len;
            let b = cross(n, t) * in.world_tangent.w;
            var map_n = tex_normal.xyz * 2.0 - vec3<f32>(1.0);
            if material.has_normal_map == 2u {
                // 2-channel BC5 normal map: reconstruct Z from unit hemisphere
                let xy = tex_normal.xy * 2.0 - vec2<f32>(1.0);
                let z = sqrt(max(0.0, 1.0 - dot(xy, xy)));
                map_n = vec3<f32>(xy, z);
            }
            n = normalize(t * map_n.x + b * map_n.y + n * map_n.z);
        }
    }

    // Isolated diagnostic / channel views
    if camera.render_mode == 1u {
        return vec4<f32>(albedo, 1.0);
    }
    if camera.render_mode == 2u {
        return vec4<f32>(n * 0.5 + vec3<f32>(0.5), 1.0);
    }
    if camera.render_mode == 3u {
        return vec4<f32>(vec3<f32>(metallic), 1.0);
    }
    if camera.render_mode == 4u {
        return vec4<f32>(vec3<f32>(roughness), 1.0);
    }
    if camera.render_mode == 5u {
        return vec4<f32>(aces_tonemap(emissive), 1.0);
    }
    if camera.render_mode == 6u {
        return vec4<f32>(vec3<f32>(ao), 1.0);
    }
    if camera.render_mode == 7u {
        return vec4<f32>(eval_uv_checker(in.uv), 1.0);
    }
    if camera.render_mode == 10u {
        return vec4<f32>(eval_texel_density_checker(in.uv), 1.0);
    }

    let v = normalize(camera.camera_pos.xyz - in.world_pos);

    // 8 = Clay (neutral matte studio shading for silhouette & normal inspection)
    if camera.render_mode == 8u {
        let clay_albedo = vec3<f32>(0.68, 0.70, 0.73);
        let clay_f0 = vec3<f32>(0.04);
        var clay_lo = vec3<f32>(0.0);
        clay_lo += eval_dir_light(vec3<f32>(0.6, 0.85, 0.7), vec3<f32>(2.4, 2.35, 2.25), n, v, clay_albedo, 0.0, 0.72, clay_f0);
        clay_lo += eval_dir_light(vec3<f32>(-0.8, 0.35, 0.3), vec3<f32>(0.65, 0.72, 0.85), n, v, clay_albedo, 0.0, 0.72, clay_f0);
        clay_lo += eval_dir_light(vec3<f32>(-0.2, 0.5, -0.9), vec3<f32>(0.55, 0.58, 0.62), n, v, clay_albedo, 0.0, 0.72, clay_f0);
        let hemi = mix(vec3<f32>(0.10), vec3<f32>(0.24), n.y * 0.5 + 0.5);
        return vec4<f32>(aces_tonemap(clay_albedo * hemi * 0.7 + clay_lo), 1.0);
    }

    // 9 = Backfaces / Winding check (front = slate neutral, backface = vivid magenta)
    if camera.render_mode == 9u {
        let ndotl = max(dot(geom_n, normalize(vec3<f32>(0.5, 0.85, 0.6))), 0.0);
        let ndotv = max(dot(geom_n, v), 0.0);
        let shade = 0.28 + 0.48 * ndotl + 0.24 * ndotv;
        if is_front {
            return vec4<f32>(vec3<f32>(0.34, 0.46, 0.60) * shade, 1.0);
        } else {
            return vec4<f32>(vec3<f32>(1.0, 0.10, 0.68) * (0.55 + 0.45 * shade), 1.0);
        }
    }

    // 0 = Full PBR Lit (Cook-Torrance + hemisphere ambient * AO + emissive)
    let f0 = mix(vec3<f32>(0.04), albedo, metallic);

    var lo = vec3<f32>(0.0);
    var sky = vec3<f32>(0.24, 0.28, 0.36);
    var ground = vec3<f32>(0.09, 0.08, 0.08);
    var amb_diff_scale = 0.65;
    var amb_spec_scale = 0.55;

    if camera.lighting_preset == 1u {
        // Rim preset: dramatic silhouette rim lighting + subtle key
        lo += eval_dir_light(vec3<f32>(0.35, 0.55, 0.85), vec3<f32>(0.75, 0.78, 0.85), n, v, albedo, metallic, roughness, f0);
        lo += eval_dir_light(vec3<f32>(-0.85, 0.65, -0.65), vec3<f32>(3.6, 4.1, 4.8), n, v, albedo, metallic, roughness, f0);
        lo += eval_dir_light(vec3<f32>(0.85, 0.45, -0.75), vec3<f32>(3.2, 2.5, 1.9), n, v, albedo, metallic, roughness, f0);
        sky = vec3<f32>(0.11, 0.14, 0.20);
        ground = vec3<f32>(0.04, 0.04, 0.05);
        amb_diff_scale = 0.45;
        amb_spec_scale = 0.70;
    } else if camera.lighting_preset == 2u {
        // Flat preset: even soft studio dome lighting for color & texture evaluation
        lo += eval_dir_light(vec3<f32>(0.4, 0.9, 0.5), vec3<f32>(1.05, 1.05, 1.05), n, v, albedo, metallic, roughness, f0);
        lo += eval_dir_light(vec3<f32>(-0.6, 0.4, -0.6), vec3<f32>(0.85, 0.85, 0.85), n, v, albedo, metallic, roughness, f0);
        lo += eval_dir_light(vec3<f32>(0.0, -0.8, 0.4), vec3<f32>(0.55, 0.55, 0.55), n, v, albedo, metallic, roughness, f0);
        sky = vec3<f32>(0.62, 0.63, 0.65);
        ground = vec3<f32>(0.44, 0.44, 0.45);
        amb_diff_scale = 1.05;
        amb_spec_scale = 0.40;
    } else {
        // Studio preset (default): warm key + cool fill + subtle back rim
        lo += eval_dir_light(vec3<f32>(0.6, 0.85, 0.7), vec3<f32>(2.8, 2.7, 2.5), n, v, albedo, metallic, roughness, f0);
        lo += eval_dir_light(vec3<f32>(-0.8, 0.35, 0.3), vec3<f32>(0.75, 0.88, 1.15), n, v, albedo, metallic, roughness, f0);
        lo += eval_dir_light(vec3<f32>(-0.2, 0.5, -0.9), vec3<f32>(0.9, 0.95, 1.0), n, v, albedo, metallic, roughness, f0);
    }

    // Simple hemisphere ambient + specular IBL approximation modulated by AO
    let hemi = mix(ground, sky, n.y * 0.5 + 0.5);
    let r = reflect(-v, n);
    let env_spec = mix(ground * 1.4, sky * 2.2, r.y * 0.5 + 0.5) * (1.0 - roughness * 0.75);
    let fresnel_env = fresnel_schlick(max(dot(n, v), 0.0), f0);
    let ambient = ((1.0 - metallic) * albedo * hemi * amb_diff_scale + fresnel_env * env_spec * amb_spec_scale) * ao;

    let color = aces_tonemap(ambient + lo + emissive);
    return vec4<f32>(color, 1.0);
}
