use crate::asset::{MeshPrimitive, Vertex};
use glam::{Mat3, Mat4, Quat, Vec3};
#[cfg(not(target_arch = "wasm32"))]
use rayon::prelude::*;

#[cfg(not(target_arch = "wasm32"))]
const PARALLEL_SKIN_VERTEX_THRESHOLD: usize = 16_384;

/// glTF animation sampler interpolation mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Interpolation {
    Linear,
    Step,
    CubicSpline,
}

/// Animated transform channel payload.
#[derive(Debug, Clone)]
pub enum ChannelProperty {
    Translation(Vec<[f32; 3]>),
    Rotation(Vec<[f32; 4]>),
    Scale(Vec<[f32; 3]>),
}

/// Single node TRS keyframe track inside an animation clip.
#[derive(Debug, Clone)]
pub struct AnimationChannel {
    pub target_node: usize,
    pub times: Vec<f32>,
    pub interpolation: Interpolation,
    pub property: ChannelProperty,
}

/// Parsed glTF animation clip.
#[derive(Debug, Clone)]
pub struct AnimationClip {
    pub name: String,
    pub duration: f32,
    pub channels: Vec<AnimationChannel>,
}

/// Scene hierarchy node with pre-normalized rest-pose TRS transform.
#[derive(Debug, Clone)]
pub struct SceneNode {
    pub index: usize,
    pub name: Option<String>,
    pub parent: Option<usize>,
    pub rest_translation: Vec3,
    pub rest_rotation: Quat,
    pub rest_scale: Vec3,
}

/// Parsed glTF skin (joints + pre-parsed inverse bind matrices).
#[derive(Debug, Clone)]
pub struct SkinData {
    pub joints: Vec<usize>,
    pub inverse_bind_matrices: Vec<Mat4>,
}

/// Per-primitive binding for evaluating node/skin animation without modifying static assets.
#[derive(Debug, Clone)]
pub struct PrimitiveAnimationBinding {
    pub node_index: usize,
    pub skin_index: Option<usize>,
    pub local_vertices: Vec<Vertex>,
    pub joints: Vec<[u16; 4]>,
    pub weights: Vec<[f32; 4]>,
}

/// Reusable scratch buffers for zero-allocation per-frame animation evaluation & skinning.
#[derive(Debug, Default)]
pub struct AnimationScratch {
    translations: Vec<Vec3>,
    rotations: Vec<Quat>,
    scales: Vec<Vec3>,
    locals: Vec<Mat4>,
    worlds: Vec<Mat4>,
    computed: Vec<bool>,
    skin_matrices: Vec<Vec<Mat4>>,
    gpu_joint_matrices: Vec<[[f32; 4]; 4]>,
    pub output_vertices: Vec<Vec<Vertex>>,
}

impl AnimationScratch {
    /// World-space node transform matrices from the most recent pose evaluation.
    pub fn worlds(&self) -> &[Mat4] {
        &self.worlds
    }

    /// Flattened column-major joint palette (`joint_world * inverse_bind_matrix`) across all skins
    /// for zero-copy GPU skinning uploads.
    pub fn gpu_joint_matrices(&self) -> &[[[f32; 4]; 4]] {
        &self.gpu_joint_matrices
    }
}

/// Complete animation & skinning data attached to an animated `LoadedAsset`.
#[derive(Debug, Clone)]
pub struct AnimationData {
    pub nodes: Vec<SceneNode>,
    pub clips: Vec<AnimationClip>,
    pub skins: Vec<SkinData>,
    pub joint_count: usize,
    pub bindings: Vec<Option<PrimitiveAnimationBinding>>,
}

impl AnimationData {
    /// Evaluates world-space transform matrices for every scene node into `scratch.worlds`.
    fn evaluate_world_transforms_into(
        &self,
        clip_index: usize,
        time: f32,
        scratch: &mut AnimationScratch,
    ) {
        let count = self.nodes.len();
        scratch.translations.clear();
        scratch.rotations.clear();
        scratch.scales.clear();
        scratch.translations.reserve(count);
        scratch.rotations.reserve(count);
        scratch.scales.reserve(count);

        for n in &self.nodes {
            scratch.translations.push(n.rest_translation);
            scratch.rotations.push(n.rest_rotation);
            scratch.scales.push(n.rest_scale);
        }

        if let Some(clip) = self.clips.get(clip_index) {
            let t = if clip.duration > 0.0 {
                time.clamp(0.0, clip.duration)
            } else {
                0.0
            };

            for ch in &clip.channels {
                if ch.target_node >= count || ch.times.is_empty() {
                    continue;
                }
                match &ch.property {
                    ChannelProperty::Translation(vals) => {
                        if let Some(v) = sample_vec3(&ch.times, vals, ch.interpolation, t) {
                            scratch.translations[ch.target_node] = v;
                        }
                    }
                    ChannelProperty::Rotation(vals) => {
                        if let Some(q) = sample_quat(&ch.times, vals, ch.interpolation, t) {
                            scratch.rotations[ch.target_node] = q;
                        }
                    }
                    ChannelProperty::Scale(vals) => {
                        if let Some(v) = sample_vec3(&ch.times, vals, ch.interpolation, t) {
                            scratch.scales[ch.target_node] = v;
                        }
                    }
                }
            }
        }

        scratch.locals.clear();
        scratch.locals.reserve(count);
        for i in 0..count {
            scratch.locals.push(Mat4::from_scale_rotation_translation(
                scratch.scales[i],
                scratch.rotations[i],
                scratch.translations[i],
            ));
        }

        scratch.worlds.resize(count, Mat4::IDENTITY);
        scratch.computed.clear();
        scratch.computed.resize(count, false);

        for idx in 0..count {
            resolve_world_matrix(
                idx,
                &self.nodes,
                &scratch.locals,
                &mut scratch.worlds,
                &mut scratch.computed,
            );
        }
    }

    /// Evaluates world-space node transforms and flattened skin joint matrices into `scratch`
    /// for zero-copy GPU vertex skinning (~1-2 KB upload per frame instead of full vertex streams).
    pub fn evaluate_pose_into(&self, clip_index: usize, time: f32, scratch: &mut AnimationScratch) {
        self.evaluate_world_transforms_into(clip_index, time, scratch);

        let total_joints = self.total_skin_joints();
        scratch.gpu_joint_matrices.clear();
        scratch.gpu_joint_matrices.reserve(total_joints);
        for skin in &self.skins {
            for (j_idx, &node_idx) in skin.joints.iter().enumerate() {
                let joint_world = scratch
                    .worlds
                    .get(node_idx)
                    .copied()
                    .unwrap_or(Mat4::IDENTITY);
                let inv_bind = skin
                    .inverse_bind_matrices
                    .get(j_idx)
                    .copied()
                    .unwrap_or(Mat4::IDENTITY);
                scratch
                    .gpu_joint_matrices
                    .push((joint_world * inv_bind).to_cols_array_2d());
            }
        }
    }

    /// Total number of joint palette entries across all skins in this asset.
    pub fn total_skin_joints(&self) -> usize {
        self.skins.iter().map(|s| s.joints.len()).sum()
    }

    /// Starting index of `skin_index` within the flattened `gpu_joint_matrices` palette.
    pub fn skin_joint_offset(&self, skin_index: usize) -> u32 {
        self.skins
            .iter()
            .take(skin_index)
            .map(|s| s.joints.len())
            .sum::<usize>() as u32
    }

    /// Evaluates world-space transform matrices for every scene node at `time` seconds in `clip_index`.
    pub fn evaluate_world_transforms(&self, clip_index: usize, time: f32) -> Vec<Mat4> {
        let mut scratch = AnimationScratch::default();
        self.evaluate_world_transforms_into(clip_index, time, &mut scratch);
        scratch.worlds
    }

    /// Evaluates animated world-space vertices into `scratch.output_vertices` with zero steady-state allocations.
    pub fn compute_animated_vertices_into(
        &self,
        clip_index: usize,
        time: f32,
        primitives: &[MeshPrimitive],
        scratch: &mut AnimationScratch,
    ) {
        self.evaluate_world_transforms_into(clip_index, time, scratch);

        // Precompute skin joint matrices per skin into reusable buffers
        if scratch.skin_matrices.len() < self.skins.len() {
            scratch
                .skin_matrices
                .resize_with(self.skins.len(), Vec::new);
        }
        for (skin_idx, skin) in self.skins.iter().enumerate() {
            let mats = &mut scratch.skin_matrices[skin_idx];
            mats.clear();
            mats.reserve(skin.joints.len());
            for (j_idx, &node_idx) in skin.joints.iter().enumerate() {
                let joint_world = scratch
                    .worlds
                    .get(node_idx)
                    .copied()
                    .unwrap_or(Mat4::IDENTITY);
                let inv_bind = skin
                    .inverse_bind_matrices
                    .get(j_idx)
                    .copied()
                    .unwrap_or(Mat4::IDENTITY);
                mats.push(joint_world * inv_bind);
            }
        }

        if scratch.output_vertices.len() != primitives.len() {
            scratch
                .output_vertices
                .resize_with(primitives.len(), Vec::new);
        }

        for (prim_idx, prim) in primitives.iter().enumerate() {
            let out = &mut scratch.output_vertices[prim_idx];
            out.clear();

            let Some(Some(binding)) = self.bindings.get(prim_idx) else {
                out.extend_from_slice(&prim.vertices);
                continue;
            };

            let v_len = binding.local_vertices.len();
            out.reserve(v_len);

            if let Some(skin_idx) = binding.skin_index
                && let Some(joint_mats) = scratch.skin_matrices.get(skin_idx)
                && !joint_mats.is_empty()
                && binding.joints.len() == v_len
                && binding.weights.len() == v_len
            {
                let fallback_world = scratch
                    .worlds
                    .get(binding.node_index)
                    .copied()
                    .unwrap_or(Mat4::IDENTITY);

                let skin_one = |((v, &j), &w): ((&Vertex, &[u16; 4]), &[f32; 4])| {
                    let w_sum = w[0] + w[1] + w[2] + w[3];
                    let skin_mat = if w_sum > 1e-6 {
                        let inv_sum = 1.0 / w_sum;
                        let mut acc = Mat4::ZERO;
                        for k in 0..4 {
                            let wk = w[k] * inv_sum;
                            if wk > 0.0
                                && let Some(&jm) = joint_mats.get(j[k] as usize)
                            {
                                acc += jm * wk;
                            }
                        }
                        acc
                    } else {
                        fallback_world
                    };
                    transform_vertex_fast(v, skin_mat)
                };

                #[cfg(not(target_arch = "wasm32"))]
                if v_len >= PARALLEL_SKIN_VERTEX_THRESHOLD {
                    binding
                        .local_vertices
                        .par_iter()
                        .zip(binding.joints.par_iter())
                        .zip(binding.weights.par_iter())
                        .map(skin_one)
                        .collect_into_vec(out);
                    continue;
                }
                for item in binding
                    .local_vertices
                    .iter()
                    .zip(binding.joints.iter())
                    .zip(binding.weights.iter())
                {
                    out.push(skin_one(item));
                }
                continue;
            }

            let world = scratch
                .worlds
                .get(binding.node_index)
                .copied()
                .unwrap_or(Mat4::IDENTITY);
            let linear = Mat3::from_mat4(world);
            let normal_mat = cofactor_normal_matrix(linear);

            for v in &binding.local_vertices {
                let pos = world.transform_point3(Vec3::from_array(v.position));
                let norm = (normal_mat * Vec3::from_array(v.normal))
                    .try_normalize()
                    .unwrap_or(Vec3::Y);
                let tan_dir = (linear * Vec3::new(v.tangent[0], v.tangent[1], v.tangent[2]))
                    .try_normalize()
                    .unwrap_or(Vec3::X);
                out.push(Vertex {
                    position: pos.to_array(),
                    normal: norm.to_array(),
                    tangent: [tan_dir.x, tan_dir.y, tan_dir.z, v.tangent[3]],
                    uv: v.uv,
                });
            }
        }
    }

    /// Computes animated world-space vertex buffers for all primitives at `time` seconds.
    pub fn compute_animated_vertices(
        &self,
        clip_index: usize,
        time: f32,
        primitives: &[MeshPrimitive],
    ) -> Vec<Vec<Vertex>> {
        let mut scratch = AnimationScratch::default();
        self.compute_animated_vertices_into(clip_index, time, primitives, &mut scratch);
        scratch.output_vertices
    }
}

/// Computes the signed cofactor matrix of `linear` (equals `|det| * linear^-T`), avoiding full
/// matrix inversion and division when the resulting normal is normalized immediately after.
#[inline(always)]
fn cofactor_normal_matrix(linear: Mat3) -> Mat3 {
    let c0 = linear.x_axis;
    let c1 = linear.y_axis;
    let c2 = linear.z_axis;
    let r0 = c1.cross(c2);
    let r1 = c2.cross(c0);
    let r2 = c0.cross(c1);
    let det = c0.dot(r0);
    if det.abs() <= 1e-8 {
        return Mat3::IDENTITY;
    }
    if det < 0.0 {
        Mat3::from_cols(-r0, -r1, -r2)
    } else {
        Mat3::from_cols(r0, r1, r2)
    }
}

#[inline(always)]
fn transform_vertex_fast(v: &Vertex, mat: Mat4) -> Vertex {
    let linear = Mat3::from_mat4(mat);
    let normal_mat = cofactor_normal_matrix(linear);
    let pos = mat.transform_point3(Vec3::from_array(v.position));
    let norm = (normal_mat * Vec3::from_array(v.normal))
        .try_normalize()
        .unwrap_or(Vec3::Y);
    let tan_dir = (linear * Vec3::new(v.tangent[0], v.tangent[1], v.tangent[2]))
        .try_normalize()
        .unwrap_or(Vec3::X);
    Vertex {
        position: pos.to_array(),
        normal: norm.to_array(),
        tangent: [tan_dir.x, tan_dir.y, tan_dir.z, v.tangent[3]],
        uv: v.uv,
    }
}

fn resolve_world_matrix(
    idx: usize,
    nodes: &[SceneNode],
    locals: &[Mat4],
    worlds: &mut [Mat4],
    computed: &mut [bool],
) -> Mat4 {
    if computed[idx] {
        return worlds[idx];
    }
    // Mark early to prevent infinite recursion on malformed cyclic glTF node graphs.
    computed[idx] = true;
    let world = match nodes[idx].parent {
        Some(parent) if parent < nodes.len() => {
            let parent_world = resolve_world_matrix(parent, nodes, locals, worlds, computed);
            parent_world * locals[idx]
        }
        _ => locals[idx],
    };
    worlds[idx] = world;
    world
}

fn find_keyframe_interval(times: &[f32], t: f32) -> (usize, usize, f32) {
    let n = times.len();
    if n <= 1 || t <= times[0] {
        return (0, 0, 0.0);
    }
    if t >= times[n - 1] {
        return (n - 1, n - 1, 0.0);
    }
    let idx = times.partition_point(|&kt| kt <= t).saturating_sub(1);
    let next = (idx + 1).min(n - 1);
    let dt = times[next] - times[idx];
    let alpha = if dt > 1e-7 {
        ((t - times[idx]) / dt).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (idx, next, alpha)
}

fn value_index(key_idx: usize, interp: Interpolation, len: usize) -> Option<usize> {
    let raw = match interp {
        Interpolation::CubicSpline => key_idx * 3 + 1,
        Interpolation::Linear | Interpolation::Step => key_idx,
    };
    if raw < len { Some(raw) } else { None }
}

fn sample_vec3(times: &[f32], vals: &[[f32; 3]], interp: Interpolation, t: f32) -> Option<Vec3> {
    if times.is_empty() || vals.is_empty() {
        return None;
    }
    let (i0, i1, alpha) = find_keyframe_interval(times, t);
    let v0 = Vec3::from_array(vals[value_index(i0, interp, vals.len())?]);
    if i0 == i1 || interp == Interpolation::Step {
        return Some(v0);
    }
    let v1 = Vec3::from_array(vals[value_index(i1, interp, vals.len())?]);
    if interp == Interpolation::CubicSpline && i0 * 3 + 2 < vals.len() && i1 * 3 < vals.len() {
        let dt = (times[i1] - times[i0]).max(0.0);
        let out_tan = Vec3::from_array(vals[i0 * 3 + 2]) * dt;
        let in_tan = Vec3::from_array(vals[i1 * 3]) * dt;
        let s = alpha;
        let s2 = s * s;
        let s3 = s2 * s;
        let h00 = 2.0 * s3 - 3.0 * s2 + 1.0;
        let h10 = s3 - 2.0 * s2 + s;
        let h01 = -2.0 * s3 + 3.0 * s2;
        let h11 = s3 - s2;
        return Some(v0 * h00 + out_tan * h10 + v1 * h01 + in_tan * h11);
    }
    Some(v0.lerp(v1, alpha))
}

fn sample_quat(times: &[f32], vals: &[[f32; 4]], interp: Interpolation, t: f32) -> Option<Quat> {
    if times.is_empty() || vals.is_empty() {
        return None;
    }
    let (i0, i1, alpha) = find_keyframe_interval(times, t);
    let q0 = Quat::from_array(vals[value_index(i0, interp, vals.len())?]).normalize();
    if i0 == i1 || interp == Interpolation::Step {
        return Some(q0);
    }
    let q1 = Quat::from_array(vals[value_index(i1, interp, vals.len())?]).normalize();
    Some(q0.slerp(q1, alpha))
}
