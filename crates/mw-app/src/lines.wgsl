struct LineUniform {
    view_proj: mat4x4<f32>,
    depth_bias: f32,
    _pad0: f32,
    _pad1: f32,
    _pad2: f32,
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
    return in.color;
}
