use glam::{Mat4, Vec3};
use mw_core::BoundingBox;

#[derive(Debug, Clone)]
pub struct OrbitCamera {
    pub target: Vec3,
    pub distance: f32,
    pub yaw: f32,
    pub pitch: f32,
    pub fov_y: f32,
    pub near: f32,
    pub far: f32,
}

impl Default for OrbitCamera {
    fn default() -> Self {
        Self {
            target: Vec3::new(0.0, 0.5, 0.0),
            distance: 3.0,
            yaw: 0.65,
            pitch: 0.38,
            fov_y: 45.0_f32.to_radians(),
            near: 0.01,
            far: 500.0,
        }
    }
}

impl OrbitCamera {
    /// Auto-frames the camera around an asset's bounding box from a +Z front three-quarter view.
    pub fn frame_bounds(&mut self, bounds: BoundingBox) {
        if !bounds.is_valid() {
            *self = Self::default();
            return;
        }

        let center = bounds.center();
        let radius = bounds.radius().max(0.05);
        let half_fov = (self.fov_y * 0.5).max(0.1);
        let fit_distance = (radius / half_fov.sin()) * 1.35;

        self.target = center;
        self.distance = fit_distance.clamp(0.1, 2000.0);
        self.yaw = 0.65;
        self.pitch = 0.35;
        self.near = (self.distance * 0.005).clamp(0.001, 0.5);
        self.far = (self.distance * 50.0).max(100.0);
    }

    pub fn eye_position(&self) -> Vec3 {
        let cos_pitch = self.pitch.cos();
        let offset = Vec3::new(
            self.yaw.sin() * cos_pitch,
            self.pitch.sin(),
            self.yaw.cos() * cos_pitch,
        ) * self.distance;
        self.target + offset
    }

    pub fn view_matrix(&self) -> Mat4 {
        glam::camera::rh::view::look_at_mat4(self.eye_position(), self.target, Vec3::Y)
    }

    pub fn proj_matrix(&self, aspect: f32) -> Mat4 {
        glam::camera::rh::proj::directx::perspective(
            self.fov_y,
            aspect.max(0.01),
            self.near,
            self.far,
        )
    }

    pub fn view_proj(&self, aspect: f32) -> Mat4 {
        self.proj_matrix(aspect) * self.view_matrix()
    }

    pub fn orbit(&mut self, delta_x: f32, delta_y: f32) {
        let sensitivity = 0.007;
        self.yaw -= delta_x * sensitivity;
        self.pitch = (self.pitch + delta_y * sensitivity).clamp(-1.52, 1.52);
    }

    pub fn pan(&mut self, delta_x: f32, delta_y: f32, viewport_height: f32) {
        let forward = (self.target - self.eye_position()).normalize_or_zero();
        let right = forward.cross(Vec3::Y).normalize_or_zero();
        let up = right.cross(forward).normalize_or_zero();

        let scale = (2.0 * self.distance * (self.fov_y * 0.5).tan()) / viewport_height.max(1.0);
        self.target -= right * (delta_x * scale);
        self.target += up * (delta_y * scale);
    }

    pub fn zoom(&mut self, scroll_lines: f32) {
        let factor = (1.0 - scroll_lines * 0.12).clamp(0.5, 1.5);
        self.distance = (self.distance * factor).clamp(0.05, 5000.0);
        self.near = (self.distance * 0.005).clamp(0.001, 0.5);
        self.far = (self.distance * 50.0).max(100.0);
    }

    /// Sets camera orientation to a standard inspection angle (Y-up, +Z front).
    pub fn apply_preset(&mut self, preset: &str) -> Result<(), String> {
        let pi = std::f32::consts::PI;
        match preset.to_ascii_lowercase().as_str() {
            "front" => {
                self.yaw = 0.0;
                self.pitch = 0.05;
            }
            "back" => {
                self.yaw = pi;
                self.pitch = 0.05;
            }
            "right" => {
                self.yaw = pi * 0.5;
                self.pitch = 0.05;
            }
            "left" => {
                self.yaw = -pi * 0.5;
                self.pitch = 0.05;
            }
            "top" => {
                self.yaw = 0.0;
                self.pitch = 1.48;
            }
            "bottom" => {
                self.yaw = 0.0;
                self.pitch = -1.48;
            }
            "iso" | "three_quarter" | "default" => {
                self.yaw = 0.65;
                self.pitch = 0.35;
            }
            other => {
                return Err(format!(
                    "unknown camera preset '{other}' (expected: front, back, left, right, top, bottom, iso)"
                ));
            }
        }
        Ok(())
    }

    /// Auto-frames the camera tightly around an asset's bounding box while preserving the
    /// current `yaw` and `pitch`, filling approximately `fill_ratio` (e.g. `0.86`) of the viewport
    /// height/width without clipping any AABB corner.
    pub fn frame_bounds_tight(&mut self, bounds: BoundingBox, aspect: f32, fill_ratio: f32) {
        if !bounds.is_valid() {
            return;
        }

        let center = bounds.center();
        let aspect = aspect.max(0.01);
        let fill = fill_ratio.clamp(0.2, 0.98);
        let tan_half_y = (self.fov_y * 0.5).tan().max(0.05) * fill;
        let tan_half_x = tan_half_y * aspect;

        // Unit vector from target toward eye (same convention as eye_position)
        let cos_pitch = self.pitch.cos();
        let to_eye = Vec3::new(
            self.yaw.sin() * cos_pitch,
            self.pitch.sin(),
            self.yaw.cos() * cos_pitch,
        )
        .normalize_or(Vec3::Z);
        let forward = -to_eye;
        let right = forward.cross(Vec3::Y).normalize_or(Vec3::X);
        let up = right.cross(forward).normalize_or(Vec3::Y);

        let min = bounds.min;
        let max = bounds.max;
        let corners = [
            Vec3::new(min.x, min.y, min.z),
            Vec3::new(max.x, min.y, min.z),
            Vec3::new(min.x, max.y, min.z),
            Vec3::new(max.x, max.y, min.z),
            Vec3::new(min.x, min.y, max.z),
            Vec3::new(max.x, min.y, max.z),
            Vec3::new(min.x, max.y, max.z),
            Vec3::new(max.x, max.y, max.z),
        ];

        let mut required_dist = 0.05_f32;
        for c in corners {
            let rel = c - center;
            let px = rel.dot(right).abs();
            let py = rel.dot(up).abs();
            // Positive along to_eye means closer to the camera, so we must push the camera back by +pz
            let pz = rel.dot(to_eye);
            let dist_x = px / tan_half_x + pz;
            let dist_y = py / tan_half_y + pz;
            required_dist = required_dist.max(dist_x).max(dist_y);
        }

        self.target = center;
        self.distance = required_dist.clamp(0.08, 2000.0);
        self.update_clip_planes();
    }

    pub fn update_clip_planes(&mut self) {
        self.near = (self.distance * 0.005).clamp(0.001, 0.5);
        self.far = (self.distance * 50.0).max(100.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_bounds_centers_camera_and_produces_finite_matrix() {
        let mut cam = OrbitCamera::default();
        let bounds = BoundingBox {
            min: Vec3::new(-0.5, 0.0, -0.5),
            max: Vec3::new(0.5, 1.0, 0.5),
        };
        cam.frame_bounds(bounds);
        assert!((cam.target - Vec3::new(0.0, 0.5, 0.0)).length() < 1e-5);
        assert!(cam.distance > 1.5);
        let vp = cam.view_proj(16.0 / 9.0);
        assert!(vp.is_finite());

        // Tight framing brings the camera closer while keeping all 8 AABB corners inside clip space
        let loose_dist = cam.distance;
        cam.frame_bounds_tight(bounds, 4.0 / 3.0, 0.86);
        assert!(cam.distance < loose_dist);
        let tight_vp = cam.view_proj(4.0 / 3.0);
        for sx in [-0.5_f32, 0.5] {
            for sy in [0.0_f32, 1.0] {
                for sz in [-0.5_f32, 0.5] {
                    let clip = tight_vp * glam::Vec4::new(sx, sy, sz, 1.0);
                    let ndc = clip.truncate() / clip.w;
                    assert!(ndc.x.abs() <= 0.92, "ndc.x out of bounds: {}", ndc.x);
                    assert!(ndc.y.abs() <= 0.92, "ndc.y out of bounds: {}", ndc.y);
                }
            }
        }
    }
}
