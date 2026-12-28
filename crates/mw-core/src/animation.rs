use crate::asset::{MeshPrimitive, Vertex};
use glam::{Mat3, Mat4, Quat, Vec3};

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

/// Scene hierarchy node with rest-pose TRS transform.
#[derive(Debug, Clone)]
pub struct SceneNode {
    pub index: usize,
    pub name: Option<String>,
    pub parent: Option<usize>,
    pub rest_translation: [f32; 3],
    pub rest_rotation: [f32; 4],
    pub rest_scale: [f32; 3],
}

/// Parsed glTF skin (joints + inverse bind matrices).
#[derive(Debug, Clone)]
pub struct SkinData {
    pub joints: Vec<usize>,
    pub inverse_bind_matrices: Vec<[[f32; 4]; 4]>,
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
    /// Evaluates world-space transform matrices for every scene node at `time` seconds in `clip_index`.
    pub fn evaluate_world_transforms(&self, clip_index: usize, time: f32) -> Vec<Mat4> {
        let count = self.nodes.len();
        let mut translations: Vec<Vec3> = self
            .nodes
            .iter()
            .map(|n| Vec3::from_array(n.rest_translation))
            .collect();
        let mut rotations: Vec<Quat> = self
            .nodes
            .iter()
            .map(|n| Quat::from_array(n.rest_rotation).normalize())
            .collect();
        let mut scales: Vec<Vec3> = self
            .nodes
            .iter()
            .map(|n| Vec3::from_array(n.rest_scale))
            .collect();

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
                            translations[ch.target_node] = v;
                        }
                    }
                    ChannelProperty::Rotation(vals) => {
                        if let Some(q) = sample_quat(&ch.times, vals, ch.interpolation, t) {
                            rotations[ch.target_node] = q;
                        }
                    }
                    ChannelProperty::Scale(vals) => {
                        if let Some(v) = sample_vec3(&ch.times, vals, ch.interpolation, t) {
                            scales[ch.target_node] = v;
                        }
                    }
                }
            }
        }

        let locals: Vec<Mat4> = (0..count)
            .map(|i| {
                Mat4::from_scale_rotation_translation(scales[i], rotations[i], translations[i])
            })
            .collect();

        let mut worlds = vec![Mat4::IDENTITY; count];
        let mut computed = vec![false; count];
        for idx in 0..count {
            resolve_world_matrix(idx, &self.nodes, &locals, &mut worlds, &mut computed);
        }
        worlds
    }

    /// Computes animated world-space vertex buffers for all primitives at `time` seconds.
    pub fn compute_animated_vertices(
        &self,
        clip_index: usize,
        time: f32,
        primitives: &[MeshPrimitive],
    ) -> Vec<Vec<Vertex>> {
        let worlds = self.evaluate_world_transforms(clip_index, time);

        // Precompute skin joint matrices per skin
        let skin_matrices: Vec<Vec<Mat4>> = self
            .skins
            .iter()
            .map(|skin| {
                skin.joints
                    .iter()
                    .enumerate()
                    .map(|(j_idx, &node_idx)| {
                        let joint_world = worlds.get(node_idx).copied().unwrap_or(Mat4::IDENTITY);
                        let inv_bind = skin
                            .inverse_bind_matrices
                            .get(j_idx)
                            .map(Mat4::from_cols_array_2d)
                            .unwrap_or(Mat4::IDENTITY);
                        joint_world * inv_bind
                    })
                    .collect()
            })
            .collect();

        primitives
            .iter()
            .enumerate()
            .map(|(prim_idx, prim)| {
                let Some(Some(binding)) = self.bindings.get(prim_idx) else {
                    return prim.vertices.clone();
                };

                if let Some(skin_idx) = binding.skin_index
                    && let Some(joint_mats) = skin_matrices.get(skin_idx)
                    && !joint_mats.is_empty()
                    && binding.joints.len() == binding.local_vertices.len()
                    && binding.weights.len() == binding.local_vertices.len()
                {
                    return binding
                        .local_vertices
                        .iter()
                        .enumerate()
                        .map(|(vi, v)| {
                            let j = binding.joints[vi];
                            let w = binding.weights[vi];
                            let w_sum = w[0] + w[1] + w[2] + w[3];
                            let skin_mat = if w_sum > 1e-6 {
                                let mut acc = Mat4::ZERO;
                                for k in 0..4 {
                                    let wk = w[k] / w_sum;
                                    if wk > 0.0
                                        && let Some(&jm) = joint_mats.get(j[k] as usize)
                                    {
                                        acc += jm * wk;
                                    }
                                }
                                acc
                            } else {
                                worlds
                                    .get(binding.node_index)
                                    .copied()
                                    .unwrap_or(Mat4::IDENTITY)
                            };
                            transform_vertex(v, skin_mat)
                        })
                        .collect();
                }

                let world = worlds
                    .get(binding.node_index)
                    .copied()
                    .unwrap_or(Mat4::IDENTITY);
                let linear = Mat3::from_mat4(world);
                let det = linear.determinant();
                let normal_mat = if det.abs() > 1e-8 {
                    linear.inverse().transpose()
                } else {
                    Mat3::IDENTITY
                };

                binding
                    .local_vertices
                    .iter()
                    .map(|v| {
                        let pos = world.transform_point3(Vec3::from_array(v.position));
                        let norm = (normal_mat * Vec3::from_array(v.normal))
                            .try_normalize()
                            .unwrap_or(Vec3::Y);
                        let tan_dir = (linear
                            * Vec3::new(v.tangent[0], v.tangent[1], v.tangent[2]))
                        .try_normalize()
                        .unwrap_or(Vec3::X);
                        Vertex {
                            position: pos.to_array(),
                            normal: norm.to_array(),
                            tangent: [tan_dir.x, tan_dir.y, tan_dir.z, v.tangent[3]],
                            uv: v.uv,
                        }
                    })
                    .collect()
            })
            .collect()
    }
}

fn transform_vertex(v: &Vertex, mat: Mat4) -> Vertex {
    let linear = Mat3::from_mat4(mat);
    let det = linear.determinant();
    let normal_mat = if det.abs() > 1e-8 {
        linear.inverse().transpose()
    } else {
        Mat3::IDENTITY
    };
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
