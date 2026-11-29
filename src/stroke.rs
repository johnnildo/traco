//! Stroke model: raw pen samples in, renderable segments out.

use bytemuck::{Pod, Zeroable};

#[derive(Clone, Copy, Debug)]
pub struct Sample {
    /// World units (= physical pixels at zoom 1).
    pub x: f32,
    pub y: f32,
    /// 0..1, already normalised.
    pub pressure: f32,
    /// Degrees, as the compositor reports them. Stored for later brushes, unused by the round pen.
    #[allow(dead_code)]
    pub tilt: [f32; 2],
    /// Seconds since app start.
    pub t: f64,
}

/// One GPU instance: a tapered capsule from `p0` (radius `r[0]`) to `p1` (radius `r[1]`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct Segment {
    pub p0: [f32; 2],
    pub p1: [f32; 2],
    pub r: [f32; 2],
    pub color: [f32; 4],
}

#[derive(Clone, Copy, Debug)]
pub struct Brush {
    pub max_radius: f32,
    /// Radius at zero pressure, as a fraction of `max_radius`.
    pub min_frac: f32,
    /// > 1 keeps headroom at the top: the Surface pen sits at 0.75-1.0 under a firm press.
    pub gamma: f32,
    /// Linear RGBA, premultiplied (alpha is 1 in M0).
    pub color: [f32; 4],
}

impl Brush {
    pub fn radius(&self, pressure: f32) -> f32 {
        let p = pressure.clamp(0.0, 1.0).powf(self.gamma);
        self.max_radius * (self.min_frac + (1.0 - self.min_frac) * p)
    }
}

pub struct Stroke {
    pub samples: Vec<Sample>,
    /// Radii in world units: the brush is sized on screen at the zoom the stroke was drawn at.
    pub brush: Brush,
    /// World units per screen pixel when the stroke was drawn.
    px: f32,
}

impl Stroke {
    /// `scale` is the camera zoom (screen pixels per world unit) at the start of the stroke.
    pub fn new(brush: Brush, first: Sample, scale: f32) -> Self {
        let px = 1.0 / scale;
        let brush = Brush { max_radius: brush.max_radius * px, ..brush };
        Self { samples: vec![first], brush, px }
    }

    /// Samples closer than half a pixel to the previous one only update its pressure:
    /// coincident points would break the centripetal spline's parameterisation.
    pub fn push(&mut self, s: Sample) {
        // The contact event arrives before the first pressure reading, so the first sample is 0.
        if self.samples.len() == 1 && self.samples[0].pressure == 0.0 {
            self.samples[0].pressure = s.pressure;
        }
        let px = self.px;
        let last = self.samples.last_mut().expect("stroke has a first sample");
        if (s.x - last.x).hypot(s.y - last.y) < 0.5 * px {
            last.pressure = last.pressure.max(s.pressure);
            return;
        }
        self.samples.push(s);
    }

    /// The pen reports only ~45 times a second, so the polyline is refined with a
    /// centripetal Catmull-Rom spline before it becomes segments.
    pub fn tessellate(&self, out: &mut Vec<Segment>) {
        let s = &self.samples;
        let color = self.brush.color;
        if s.len() == 1 {
            let r = self.brush.radius(s[0].pressure);
            let p = [s[0].x, s[0].y];
            out.push(Segment { p0: p, p1: p, r: [r, r], color });
            return;
        }
        let pt = |i: usize| [s[i].x, s[i].y];
        let mut prev = pt(0);
        let mut prev_r = self.brush.radius(s[0].pressure);
        for i in 0..s.len() - 1 {
            let p1 = pt(i);
            let p2 = pt(i + 1);
            // Phantom end points continue the line straight instead of duplicating samples.
            let p0 = if i > 0 { pt(i - 1) } else { sub(scale(p1, 2.0), p2) };
            let p3 = if i + 2 < s.len() { pt(i + 2) } else { sub(scale(p2, 2.0), p1) };
            let len = dist(p1, p2);
            let steps = (len / (1.5 * self.px)).ceil().clamp(1.0, 64.0) as usize;
            for k in 1..=steps {
                let t = k as f32 / steps as f32;
                let p = centripetal(p0, p1, p2, p3, t);
                let pressure = s[i].pressure + (s[i + 1].pressure - s[i].pressure) * t;
                let r = self.brush.radius(pressure);
                out.push(Segment { p0: prev, p1: p, r: [prev_r, r], color });
                prev = p;
                prev_r = r;
            }
        }
    }
}

fn centripetal(p0: [f32; 2], p1: [f32; 2], p2: [f32; 2], p3: [f32; 2], t: f32) -> [f32; 2] {
    let knot = |a, b| dist(a, b).max(1e-3).sqrt();
    let t0 = 0.0;
    let t1 = t0 + knot(p0, p1);
    let t2 = t1 + knot(p1, p2);
    let t3 = t2 + knot(p2, p3);
    let tt = t1 + (t2 - t1) * t;
    let lerp = |a: [f32; 2], b: [f32; 2], ta: f32, tb: f32| {
        let w = (tt - ta) / (tb - ta);
        [a[0] + (b[0] - a[0]) * w, a[1] + (b[1] - a[1]) * w]
    };
    let a1 = lerp(p0, p1, t0, t1);
    let a2 = lerp(p1, p2, t1, t2);
    let a3 = lerp(p2, p3, t2, t3);
    let b1 = lerp(a1, a2, t0, t2);
    let b2 = lerp(a2, a3, t1, t3);
    lerp(b1, b2, t1, t2)
}

fn sub(a: [f32; 2], b: [f32; 2]) -> [f32; 2] {
    [a[0] - b[0], a[1] - b[1]]
}

fn scale(a: [f32; 2], k: f32) -> [f32; 2] {
    [a[0] * k, a[1] * k]
}

fn dist(a: [f32; 2], b: [f32; 2]) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

#[cfg(test)]
mod tests {
    use super::*;

    const BRUSH: Brush = Brush { max_radius: 5.0, min_frac: 0.1, gamma: 1.8, color: [0.0, 0.0, 0.0, 1.0] };

    fn sample(x: f32, y: f32, pressure: f32) -> Sample {
        Sample { x, y, pressure, tilt: [0.0, 0.0], t: 0.0 }
    }

    #[test]
    fn radius_follows_pressure_curve() {
        assert_eq!(BRUSH.radius(0.0), 0.5);
        assert_eq!(BRUSH.radius(1.0), 5.0);
        assert!(BRUSH.radius(0.75) < 0.75 * 5.0, "gamma > 1 leaves headroom");
        assert_eq!(BRUSH.radius(2.0), 5.0, "clamped");
    }

    #[test]
    fn brush_is_sized_on_screen_at_the_current_zoom() {
        let zoomed_in = Stroke::new(BRUSH, sample(0.0, 0.0, 1.0), 4.0);
        assert_eq!(zoomed_in.brush.radius(1.0), 5.0 / 4.0);
    }

    #[test]
    fn first_sample_takes_the_first_real_pressure() {
        let mut stroke = Stroke::new(BRUSH, sample(0.0, 0.0, 0.0), 1.0);
        stroke.push(sample(10.0, 0.0, 0.6));
        assert_eq!(stroke.samples[0].pressure, 0.6);
    }

    #[test]
    fn tap_is_a_dot() {
        let stroke = Stroke::new(BRUSH, sample(10.0, 10.0, 1.0), 1.0);
        let mut out = Vec::new();
        stroke.tessellate(&mut out);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].p0, out[0].p1);
    }

    #[test]
    fn spline_passes_through_samples_and_is_continuous() {
        let mut stroke = Stroke::new(BRUSH, sample(0.0, 0.0, 0.2), 1.0);
        for (x, y) in [(30.0, 5.0), (60.0, 40.0), (65.0, 90.0)] {
            stroke.push(sample(x, y, 0.8));
        }
        let mut out = Vec::new();
        stroke.tessellate(&mut out);
        for w in out.windows(2) {
            assert_eq!(w[0].p1, w[1].p0);
            assert!(dist(w[0].p0, w[0].p1) <= 3.0, "refined to short segments");
        }
        for s in &stroke.samples {
            let hit = out.iter().any(|g| dist(g.p1, [s.x, s.y]) < 1e-3 || dist(g.p0, [s.x, s.y]) < 1e-3);
            assert!(hit, "sample ({}, {}) lies on the curve", s.x, s.y);
        }
    }

    #[test]
    fn near_duplicate_samples_are_merged() {
        let mut stroke = Stroke::new(BRUSH, sample(0.0, 0.0, 0.2), 1.0);
        stroke.push(sample(0.2, 0.1, 0.9));
        assert_eq!(stroke.samples.len(), 1);
        assert_eq!(stroke.samples[0].pressure, 0.9);
    }
}
