struct LineUniform {
    view_proj: mat4x4<f32>,
    depth_bias: f32,
    output_srgb: u32,
    _pad1: u32,
    _pad2: u32,
};

@group(0) @binding(0)
var<uniform> line_uniform: LineUniform;

struct LineVertex {
    @location(0) position: vec3<f32>,
    @location(1) color: vec4<f32>,
};

struct LineOut {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) color: vec4<f32>,
};

@vertex
fn vs_main(in: LineVertex) -> LineOut {
    var out: LineOut;
    var clip = line_uniform.view_proj * vec4<f32>(in.position, 1.0);
    clip.z -= line_uniform.depth_bias * clip.w;
    out.clip_position = clip;
    out.color = in.color;
    return out;
}

@fragment
fn fs_main(in: LineOut) -> @location(0) vec4<f32> {
    if line_uniform.output_srgb != 0u {
        let gamma = pow(max(in.color.rgb, vec3<f32>(0.0)), vec3<f32>(1.0 / 2.2));
        return vec4<f32>(gamma, in.color.a);
    }
    return in.color;
}
