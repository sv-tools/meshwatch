struct CameraUniform {
    view_proj: mat4x4<f32>,
    camera_pos: vec4<f32>,
    // 0 = PBR Lit, 1 = Base Color, 2 = Normal, 3 = Metallic, 4 = Roughness,
    // 5 = Emissive, 6 = AO, 7 = UVs, 8 = Clay, 9 = Backfaces, 10 = UV Checker
    render_mode: u32,
    // 0 = Studio, 1 = Rim, 2 = Flat
    lighting_preset: u32,
    // 1 when rendering to a non-sRGB WebGL2 canvas format so shader encodes sRGB
    output_srgb: u32,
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

fn safe_normalize(v: vec3<f32>, fallback: vec3<f32>) -> vec3<f32> {
    let len_sq = dot(v, v);
    if len_sq > 1e-12 {
        return v * inverseSqrt(len_sq);
    }
    return fallback;
}

@vertex
fn vs_main(in: VertexInput) -> VertexOutput {
    var out: VertexOutput;
    out.clip_position = camera.view_proj * vec4<f32>(in.position, 1.0);
    out.world_pos = in.position;
    out.world_normal = safe_normalize(in.normal, vec3<f32>(0.0, 1.0, 0.0));
    out.world_tangent = in.tangent;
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

fn finish_color(linear: vec3<f32>) -> vec4<f32> {
    if camera.output_srgb != 0u {
        let gamma = pow(max(linear, vec3<f32>(0.0)), vec3<f32>(1.0 / 2.2));
        return vec4<f32>(gamma, 1.0);
    }
    return vec4<f32>(linear, 1.0);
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
    let qx = step(0.5, tile_uv.x);
    let qy = step(0.5, tile_uv.y);
    var quad_color = vec3<f32>(0.90, 0.36, 0.34);
    if qx > 0.5 && qy < 0.5 {
        quad_color = vec3<f32>(0.32, 0.66, 0.94);
    } else if qx < 0.5 && qy > 0.5 {
        quad_color = vec3<f32>(0.34, 0.80, 0.54);
    } else if qx > 0.5 && qy > 0.5 {
        quad_color = vec3<f32>(0.94, 0.72, 0.28);
    }

    let macro_id = floor(uv * 8.0);
    let micro_id = floor(uv * 32.0);
    let macro_odd = abs((macro_id.x + macro_id.y) - 2.0 * floor((macro_id.x + macro_id.y) * 0.5));
    let micro_odd = abs((micro_id.x + micro_id.y) - 2.0 * floor((micro_id.x + micro_id.y) * 0.5));

    let base_lum = mix(0.22, 0.90, macro_odd) * mix(0.84, 1.0, micro_odd);
    var col = mix(vec3<f32>(base_lum), quad_color * mix(0.32, 0.96, macro_odd), 0.46);

    let cell_uv = fract(uv * 8.0);
    if cell_uv.x < 0.18 && cell_uv.y < 0.18 {
        col = mix(col, vec3<f32>(1.0, 1.0, 1.0), 0.45);
    }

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
                let xy = tex_normal.xy * 2.0 - vec2<f32>(1.0);
                let z = sqrt(max(0.0, 1.0 - dot(xy, xy)));
                map_n = vec3<f32>(xy, z);
            }
            n = normalize(t * map_n.x + b * map_n.y + n * map_n.z);
        }
    }

    if camera.render_mode == 1u {
        return finish_color(albedo);
    }
    if camera.render_mode == 2u {
        return finish_color(n * 0.5 + vec3<f32>(0.5));
    }
    if camera.render_mode == 3u {
        return finish_color(vec3<f32>(metallic));
    }
    if camera.render_mode == 4u {
        return finish_color(vec3<f32>(roughness));
    }
    if camera.render_mode == 5u {
        return finish_color(aces_tonemap(emissive));
    }
    if camera.render_mode == 6u {
        return finish_color(vec3<f32>(ao));
    }
    if camera.render_mode == 7u {
        return finish_color(eval_uv_checker(in.uv));
    }
    if camera.render_mode == 10u {
        return finish_color(eval_texel_density_checker(in.uv));
    }

    let v = normalize(camera.camera_pos.xyz - in.world_pos);

    if camera.render_mode == 8u {
        let clay_albedo = vec3<f32>(0.68, 0.70, 0.73);
        let clay_f0 = vec3<f32>(0.04);
        var clay_lo = vec3<f32>(0.0);
        clay_lo += eval_dir_light(vec3<f32>(0.6, 0.85, 0.7), vec3<f32>(2.4, 2.35, 2.25), n, v, clay_albedo, 0.0, 0.72, clay_f0);
        clay_lo += eval_dir_light(vec3<f32>(-0.8, 0.35, 0.3), vec3<f32>(0.65, 0.72, 0.85), n, v, clay_albedo, 0.0, 0.72, clay_f0);
        clay_lo += eval_dir_light(vec3<f32>(-0.2, 0.5, -0.9), vec3<f32>(0.55, 0.58, 0.62), n, v, clay_albedo, 0.0, 0.72, clay_f0);
        let hemi = mix(vec3<f32>(0.10), vec3<f32>(0.24), n.y * 0.5 + 0.5);
        return finish_color(aces_tonemap(clay_albedo * hemi * 0.7 + clay_lo));
    }

    if camera.render_mode == 9u {
        let ndotl = max(dot(geom_n, normalize(vec3<f32>(0.5, 0.85, 0.6))), 0.0);
        let ndotv = max(dot(geom_n, v), 0.0);
        let shade = 0.28 + 0.48 * ndotl + 0.24 * ndotv;
        if is_front {
            return finish_color(vec3<f32>(0.34, 0.46, 0.60) * shade);
        } else {
            return finish_color(vec3<f32>(1.0, 0.10, 0.68) * (0.55 + 0.45 * shade));
        }
    }

    let f0 = mix(vec3<f32>(0.04), albedo, metallic);

    var lo = vec3<f32>(0.0);
    var sky = vec3<f32>(0.24, 0.28, 0.36);
    var ground = vec3<f32>(0.09, 0.08, 0.08);
    var amb_diff_scale = 0.65;
    var amb_spec_scale = 0.55;

    if camera.lighting_preset == 1u {
        lo += eval_dir_light(vec3<f32>(0.35, 0.55, 0.85), vec3<f32>(0.75, 0.78, 0.85), n, v, albedo, metallic, roughness, f0);
        lo += eval_dir_light(vec3<f32>(-0.85, 0.65, -0.65), vec3<f32>(3.6, 4.1, 4.8), n, v, albedo, metallic, roughness, f0);
        lo += eval_dir_light(vec3<f32>(0.85, 0.45, -0.75), vec3<f32>(3.2, 2.5, 1.9), n, v, albedo, metallic, roughness, f0);
        sky = vec3<f32>(0.11, 0.14, 0.20);
        ground = vec3<f32>(0.04, 0.04, 0.05);
        amb_diff_scale = 0.45;
        amb_spec_scale = 0.70;
    } else if camera.lighting_preset == 2u {
        lo += eval_dir_light(vec3<f32>(0.4, 0.9, 0.5), vec3<f32>(1.05, 1.05, 1.05), n, v, albedo, metallic, roughness, f0);
        lo += eval_dir_light(vec3<f32>(-0.6, 0.4, -0.6), vec3<f32>(0.85, 0.85, 0.85), n, v, albedo, metallic, roughness, f0);
        lo += eval_dir_light(vec3<f32>(0.0, -0.8, 0.4), vec3<f32>(0.55, 0.55, 0.55), n, v, albedo, metallic, roughness, f0);
        sky = vec3<f32>(0.62, 0.63, 0.65);
        ground = vec3<f32>(0.44, 0.44, 0.45);
        amb_diff_scale = 1.05;
        amb_spec_scale = 0.40;
    } else {
        lo += eval_dir_light(vec3<f32>(0.6, 0.85, 0.7), vec3<f32>(2.8, 2.7, 2.5), n, v, albedo, metallic, roughness, f0);
        lo += eval_dir_light(vec3<f32>(-0.8, 0.35, 0.3), vec3<f32>(0.75, 0.88, 1.15), n, v, albedo, metallic, roughness, f0);
        lo += eval_dir_light(vec3<f32>(-0.2, 0.5, -0.9), vec3<f32>(0.9, 0.95, 1.0), n, v, albedo, metallic, roughness, f0);
    }

    let hemi = mix(ground, sky, n.y * 0.5 + 0.5);
    let r = reflect(-v, n);
    let env_spec = mix(ground * 1.4, sky * 2.2, r.y * 0.5 + 0.5) * (1.0 - roughness * 0.75);
    let fresnel_env = fresnel_schlick(max(dot(n, v), 0.0), f0);
    let ambient = ((1.0 - metallic) * albedo * hemi * amb_diff_scale + fresnel_env * env_spec * amb_spec_scale) * ao;

    let color = aces_tonemap(ambient + lo + emissive);
    return finish_color(color);
}
