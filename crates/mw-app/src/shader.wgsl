struct CameraUniform {
    view_proj: mat4x4<f32>,
    camera_pos: vec4<f32>,
    // 0 = PBR Lit, 1 = Base Color, 2 = Normal, 3 = Metallic, 4 = Roughness,
    // 5 = Emissive, 6 = AO, 7 = UVs, 8 = Clay, 9 = Backfaces
    render_mode: u32,
    _pad0: u32,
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

@vertex
fn vs_main(in: VertexInput) -> VertexOutput {
    var out: VertexOutput;
    out.clip_position = camera.view_proj * vec4<f32>(in.position, 1.0);
    out.world_pos = in.position;
    out.world_normal = normalize(in.normal);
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

fn eval_uv_checker(uv: vec2<f32>) -> vec3<f32> {
    let coarse = floor(uv * 8.0);
    let fine = floor(uv * 32.0);
    let c_check = abs((coarse.x + coarse.y) - 2.0 * floor((coarse.x + coarse.y) * 0.5));
    let f_check = abs((fine.x + fine.y) - 2.0 * floor((fine.x + fine.y) * 0.5));
    let uv_tint = vec3<f32>(fract(uv.x), fract(uv.y), 0.22);
    let checker_lum = mix(0.26, 0.88, c_check) * mix(0.86, 1.0, f_check);
    return mix(vec3<f32>(checker_lum), uv_tint * checker_lum * 1.15, 0.42);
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
            let map_n = tex_normal.xyz * 2.0 - vec3<f32>(1.0);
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
    // Warm key light from front-top-right (+Z/+Y/+X)
    lo += eval_dir_light(vec3<f32>(0.6, 0.85, 0.7), vec3<f32>(2.8, 2.7, 2.5), n, v, albedo, metallic, roughness, f0);
    // Cool fill light from left
    lo += eval_dir_light(vec3<f32>(-0.8, 0.35, 0.3), vec3<f32>(0.75, 0.88, 1.15), n, v, albedo, metallic, roughness, f0);
    // Subtle back rim light
    lo += eval_dir_light(vec3<f32>(-0.2, 0.5, -0.9), vec3<f32>(0.9, 0.95, 1.0), n, v, albedo, metallic, roughness, f0);

    // Simple hemisphere ambient + specular IBL approximation modulated by AO
    let sky = vec3<f32>(0.24, 0.28, 0.36);
    let ground = vec3<f32>(0.09, 0.08, 0.08);
    let hemi = mix(ground, sky, n.y * 0.5 + 0.5);
    let r = reflect(-v, n);
    let env_spec = mix(ground * 1.4, sky * 2.2, r.y * 0.5 + 0.5) * (1.0 - roughness * 0.75);
    let fresnel_env = fresnel_schlick(max(dot(n, v), 0.0), f0);
    let ambient = ((1.0 - metallic) * albedo * hemi * 0.65 + fresnel_env * env_spec * 0.55) * ao;

    let color = aces_tonemap(ambient + lo + emissive);
    return vec4<f32>(color, 1.0);
}
