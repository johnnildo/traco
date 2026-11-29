//! World <-> screen transform: screen = scale * R(angle) * world + offset, in physical pixels.

pub const MIN_SCALE: f64 = 0.05;
pub const MAX_SCALE: f64 = 40.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera {
    pub scale: f64,
    /// Radians, counter-clockwise on screen is negative because y points down.
    pub angle: f64,
    pub offset: [f64; 2],
}

impl Default for Camera {
    fn default() -> Self {
        Self { scale: 1.0, angle: 0.0, offset: [0.0, 0.0] }
    }
}

impl Camera {
    #[allow(dead_code)] // only tests use it until the on-canvas cursor
    pub fn to_screen(&self, w: [f64; 2]) -> [f64; 2] {
        let (s, c) = self.angle.sin_cos();
        let (s, c) = (s * self.scale, c * self.scale);
        [c * w[0] - s * w[1] + self.offset[0], s * w[0] + c * w[1] + self.offset[1]]
    }

    pub fn to_world(&self, p: [f64; 2]) -> [f64; 2] {
        let d = [p[0] - self.offset[0], p[1] - self.offset[1]];
        let (s, c) = self.angle.sin_cos();
        [(c * d[0] + s * d[1]) / self.scale, (-s * d[0] + c * d[1]) / self.scale]
    }

    pub fn pan(&mut self, d: [f64; 2]) {
        self.offset[0] += d[0];
        self.offset[1] += d[1];
    }

    pub fn zoom_about(&mut self, p: [f64; 2], factor: f64) {
        self.pinch(p, p, factor, 0.0);
    }

    /// Sets the rotation to `angle` while the world point under screen point `p` stays put.
    pub fn set_angle_about(&mut self, p: [f64; 2], angle: f64) {
        self.pinch(p, p, 1.0, angle - self.angle);
    }

    /// screen' = factor * R(turn) * (screen - from) + to, with the zoom clamped to the limits.
    pub fn pinch(&mut self, from: [f64; 2], to: [f64; 2], factor: f64, turn: f64) {
        let new_scale = (self.scale * factor).clamp(MIN_SCALE, MAX_SCALE);
        let factor = new_scale / self.scale;
        let (s, c) = turn.sin_cos();
        let d = sub(self.offset, from);
        self.offset = [factor * (c * d[0] - s * d[1]) + to[0], factor * (s * d[0] + c * d[1]) + to[1]];
        self.scale = new_scale;
        self.angle = wrap_angle(self.angle + turn);
    }

    /// Column-major 2x2 linear part and translation for the shader: (a, b, c, d, tx, ty) with
    /// x' = a*x + c*y + tx, y' = b*x + d*y + ty.
    pub fn matrix(&self) -> [f32; 6] {
        let (s, c) = self.angle.sin_cos();
        let k = self.scale;
        [(k * c) as f32, (k * s) as f32, (-k * s) as f32, (k * c) as f32, self.offset[0] as f32, self.offset[1] as f32]
    }
}

fn wrap_angle(a: f64) -> f64 {
    use std::f64::consts::PI;
    (a + PI).rem_euclid(2.0 * PI) - PI
}

fn sub(a: [f64; 2], b: [f64; 2]) -> [f64; 2] {
    [a[0] - b[0], a[1] - b[1]]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: [f64; 2], b: [f64; 2]) -> bool {
        (a[0] - b[0]).abs() < 1e-6 && (a[1] - b[1]).abs() < 1e-6
    }

    #[test]
    fn world_screen_round_trip() {
        let cam = Camera { scale: 2.5, angle: 0.7, offset: [120.0, -40.0] };
        let w = [13.0, -7.5];
        assert!(close(cam.to_world(cam.to_screen(w)), w));
    }

    #[test]
    fn pinch_keeps_world_points_under_the_fingers() {
        let mut cam = Camera { scale: 1.3, angle: 0.2, offset: [10.0, 20.0] };
        let (a0, b0) = ([100.0, 100.0], [300.0, 150.0]);
        let (a1, b1) = ([120.0, 90.0], [280.0, 260.0]);
        let wa = cam.to_world(a0);
        let wb = cam.to_world(b0);
        let p = crate::gesture::Pinch::between(a0, b0, a1, b1);
        cam.pinch(p.from, p.to, p.factor, p.turn);
        assert!(close(cam.to_screen(wa), a1));
        assert!(close(cam.to_screen(wb), b1));
    }

    #[test]
    fn zoom_is_clamped_and_keeps_the_anchor() {
        let mut cam = Camera::default();
        let p = [400.0, 300.0];
        let w = cam.to_world(p);
        cam.zoom_about(p, 1e6);
        assert_eq!(cam.scale, MAX_SCALE);
        assert!(close(cam.to_screen(w), p));
        cam.zoom_about(p, 1e-9);
        assert_eq!(cam.scale, MIN_SCALE);
    }

    #[test]
    fn set_angle_about_resets_rotation_in_place() {
        let mut cam = Camera { scale: 1.0, angle: 1.1, offset: [0.0, 0.0] };
        let p = [500.0, 500.0];
        let w = cam.to_world(p);
        cam.set_angle_about(p, 0.0);
        assert!(cam.angle.abs() < 1e-12);
        assert!(close(cam.to_screen(w), p));
    }

    #[test]
    fn matrix_matches_to_screen() {
        let cam = Camera { scale: 3.0, angle: -0.4, offset: [5.0, 6.0] };
        let [a, b, c, d, tx, ty] = cam.matrix().map(f64::from);
        let w = [2.0, 9.0];
        let s = cam.to_screen(w);
        assert!((a * w[0] + c * w[1] + tx - s[0]).abs() < 1e-4);
        assert!((b * w[0] + d * w[1] + ty - s[1]).abs() < 1e-4);
    }
}
