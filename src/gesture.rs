//! Touch gestures and palm rejection. Pure state machine: positions are screen pixels, times
//! seconds; the caller applies the returned actions to the camera.

use std::collections::HashSet;
use std::hash::Hash;

use crate::camera::Camera;

/// Touch is ignored while the pen is in proximity and for this long after it leaves.
pub const PEN_GRACE: f64 = 0.5;
/// A gesture already running when the pen arrives is taken to be the palm landing first; if it
/// started this recently its camera change is undone.
pub const PALM_LOOKBACK: f64 = 1.0;
pub const TAP_MAX_TIME: f64 = 0.3;
pub const TAP_MAX_MOVE: f64 = 20.0;
pub const DOUBLE_TAP_GAP: f64 = 0.35;
/// Two fingers only pan until their twist passes this angle or their spread changes by this
/// ratio; resting fingers jitter by a pixel or two, which would otherwise wobble the view.
pub const ROTATE_UNLOCK: f64 = 0.14; // ~8 degrees
pub const ZOOM_UNLOCK: f64 = 0.06; // ln(1.06), ~6 %

/// Similarity carrying the previous finger pair onto the current one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pinch {
    pub from: [f64; 2],
    pub to: [f64; 2],
    pub factor: f64,
    pub turn: f64,
}

impl Pinch {
    pub fn between(a0: [f64; 2], b0: [f64; 2], a1: [f64; 2], b1: [f64; 2]) -> Self {
        let from = [(a0[0] + b0[0]) * 0.5, (a0[1] + b0[1]) * 0.5];
        let to = [(a1[0] + b1[0]) * 0.5, (a1[1] + b1[1]) * 0.5];
        let v0 = [b0[0] - a0[0], b0[1] - a0[1]];
        let v1 = [b1[0] - a1[0], b1[1] - a1[1]];
        let (l0, l1) = (v0[0].hypot(v0[1]), v1[0].hypot(v1[1]));
        if l0 < 1.0 || l1 < 1.0 {
            return Self { from, to, factor: 1.0, turn: 0.0 };
        }
        let mut turn = v1[1].atan2(v1[0]) - v0[1].atan2(v0[0]);
        if turn > std::f64::consts::PI {
            turn -= 2.0 * std::f64::consts::PI;
        } else if turn < -std::f64::consts::PI {
            turn += 2.0 * std::f64::consts::PI;
        }
        Self { from, to, factor: l1 / l0, turn }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    Pan([f64; 2]),
    Pinch(Pinch),
    /// Undo the camera change of a gesture cancelled by palm rejection.
    Restore(Camera),
    Tap { fingers: usize },
    DoubleTapTwoFingers,
}

/// One Euro filter (Casiez et al. 2012): heavy smoothing when a finger rests, little lag when it
/// moves fast.
#[derive(Clone, Copy, Debug)]
struct OneEuro {
    x: [f64; 2],
    dx: [f64; 2],
    t: f64,
}

impl OneEuro {
    const MIN_CUTOFF: f64 = 0.8; // Hz
    const BETA: f64 = 0.01; // per px/s
    const D_CUTOFF: f64 = 1.0; // Hz

    fn new(x: [f64; 2], t: f64) -> Self {
        Self { x, dx: [0.0, 0.0], t }
    }

    fn alpha(cutoff: f64, dt: f64) -> f64 {
        let tau = 1.0 / (2.0 * std::f64::consts::PI * cutoff);
        1.0 / (1.0 + tau / dt)
    }

    fn filter(&mut self, x: [f64; 2], t: f64) -> [f64; 2] {
        let dt = (t - self.t).max(1e-3);
        self.t = t;
        let ad = Self::alpha(Self::D_CUTOFF, dt);
        for i in 0..2 {
            let raw = (x[i] - self.x[i]) / dt;
            self.dx[i] += ad * (raw - self.dx[i]);
        }
        let speed = self.dx[0].hypot(self.dx[1]);
        let a = Self::alpha(Self::MIN_CUTOFF + Self::BETA * speed, dt);
        for i in 0..2 {
            self.x[i] += a * (x[i] - self.x[i]);
        }
        self.x
    }
}

#[derive(Clone, Copy, Debug)]
struct Touch<K> {
    id: K,
    /// Filtered position.
    pos: [f64; 2],
    start: [f64; 2],
    filter: OneEuro,
}

#[derive(Clone, Copy, Debug)]
struct Gesture {
    start_t: f64,
    max_fingers: usize,
    max_move: f64,
    camera_at_start: Camera,
    turn_total: f64,
    log_zoom_total: f64,
    rotating: bool,
    zooming: bool,
}

pub struct Gestures<K> {
    touches: Vec<Touch<K>>,
    /// Fingers rejected as palm; ignored until they lift.
    ignored: HashSet<K>,
    gesture: Option<Gesture>,
    pen_near: bool,
    pen_left_at: f64,
    last_two_tap: f64,
}

impl<K: Copy + Eq + Hash> Default for Gestures<K> {
    fn default() -> Self {
        Self {
            touches: Vec::new(),
            ignored: HashSet::new(),
            gesture: None,
            pen_near: false,
            pen_left_at: f64::NEG_INFINITY,
            last_two_tap: f64::NEG_INFINITY,
        }
    }
}

impl<K: Copy + Eq + Hash> Gestures<K> {
    fn touch_blocked(&self, t: f64) -> bool {
        self.pen_near || t - self.pen_left_at < PEN_GRACE
    }

    pub fn pen_proximity(&mut self, near: bool, t: f64) -> Option<Action> {
        if !near {
            self.pen_near = false;
            self.pen_left_at = t;
            return None;
        }
        self.pen_near = true;
        let gesture = self.gesture.take()?;
        self.ignored.extend(self.touches.drain(..).map(|touch| touch.id));
        (t - gesture.start_t < PALM_LOOKBACK).then_some(Action::Restore(gesture.camera_at_start))
    }

    pub fn down(&mut self, id: K, pos: [f64; 2], t: f64, camera: &Camera) {
        if self.touch_blocked(t) {
            self.ignored.insert(id);
            return;
        }
        let g = self.gesture.get_or_insert(Gesture {
            start_t: t,
            max_fingers: 0,
            max_move: 0.0,
            camera_at_start: *camera,
            turn_total: 0.0,
            log_zoom_total: 0.0,
            rotating: false,
            zooming: false,
        });
        self.touches.push(Touch { id, pos, start: pos, filter: OneEuro::new(pos, t) });
        g.max_fingers = g.max_fingers.max(self.touches.len());
    }

    pub fn moved(&mut self, id: K, raw: [f64; 2], t: f64) -> Option<Action> {
        let i = self.touches.iter().position(|touch| touch.id == id)?;
        let before: Vec<[f64; 2]> = self.touches.iter().take(2).map(|touch| touch.pos).collect();
        let touch = &mut self.touches[i];
        touch.pos = touch.filter.filter(raw, t);
        let moved = (raw[0] - touch.start[0]).hypot(raw[1] - touch.start[1]);
        let pos = touch.pos;
        let g = self.gesture.as_mut()?;
        g.max_move = g.max_move.max(moved);
        match self.touches.len() {
            1 => Some(Action::Pan([pos[0] - before[0][0], pos[1] - before[0][1]])),
            // Only the first two fingers steer; a third is there for the three-finger tap.
            _ if i < 2 => {
                let mut p = Pinch::between(before[0], before[1], self.touches[0].pos, self.touches[1].pos);
                g.turn_total += p.turn;
                g.log_zoom_total += p.factor.ln();
                g.rotating |= g.turn_total.abs() > ROTATE_UNLOCK;
                g.zooming |= g.log_zoom_total.abs() > ZOOM_UNLOCK;
                if !g.rotating {
                    p.turn = 0.0;
                }
                if !g.zooming {
                    p.factor = 1.0;
                }
                Some(Action::Pinch(p))
            }
            _ => None,
        }
    }

    /// A finger lifted, or the compositor cancelled it.
    pub fn up(&mut self, id: K, t: f64) -> Option<Action> {
        if self.ignored.remove(&id) {
            return None;
        }
        let i = self.touches.iter().position(|touch| touch.id == id)?;
        self.touches.remove(i);
        if !self.touches.is_empty() {
            return None;
        }
        let g = self.gesture.take()?;
        if g.max_move > TAP_MAX_MOVE || t - g.start_t > TAP_MAX_TIME || g.max_fingers < 2 {
            return None;
        }
        if g.max_fingers == 2 {
            if t - self.last_two_tap < DOUBLE_TAP_GAP {
                self.last_two_tap = f64::NEG_INFINITY;
                return Some(Action::DoubleTapTwoFingers);
            }
            self.last_two_tap = t;
        }
        Some(Action::Tap { fingers: g.max_fingers })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cam() -> Camera {
        Camera::default()
    }

    /// Feeds a finger to the same spot long enough for the filter to settle.
    fn settle(g: &mut Gestures<u64>, id: u64, pos: [f64; 2], t0: f64) -> Option<Action> {
        let mut last = None;
        for k in 0..60 {
            last = g.moved(id, pos, t0 + k as f64 * 0.01);
        }
        last
    }

    #[test]
    fn one_finger_pans_to_where_the_finger_settles() {
        let mut g = Gestures::default();
        let mut cam = cam();
        g.down(1u64, [10.0, 10.0], 0.0, &cam);
        for k in 0..60 {
            if let Some(Action::Pan(d)) = g.moved(1, [110.0, 10.0], k as f64 * 0.01) {
                cam.pan(d);
            }
        }
        assert!((cam.offset[0] - 100.0).abs() < 0.5, "offset {:?}", cam.offset);
    }

    #[test]
    fn resting_fingers_with_jitter_do_not_rotate_or_zoom() {
        let mut g = Gestures::default();
        let mut cam = cam();
        g.down(1u64, [500.0, 500.0], 0.0, &cam);
        g.down(2, [700.0, 500.0], 0.0, &cam);
        // +-2 px noise at 100 Hz for two seconds.
        for k in 0..200 {
            let n = if k % 2 == 0 { 2.0 } else { -2.0 };
            for (id, x) in [(1u64, 500.0), (2, 700.0)] {
                if let Some(Action::Pinch(p)) = g.moved(id, [x + n, 500.0 - n], k as f64 * 0.01) {
                    cam.pinch(p.from, p.to, p.factor, p.turn);
                }
            }
        }
        assert_eq!(cam.angle, 0.0);
        assert_eq!(cam.scale, 1.0);
        assert!(cam.offset[0].abs() < 1.0 && cam.offset[1].abs() < 1.0, "offset {:?}", cam.offset);
    }

    #[test]
    fn a_deliberate_twist_and_spread_rotate_and_zoom() {
        let mut g = Gestures::default();
        let mut cam = cam();
        g.down(1u64, [500.0, 500.0], 0.0, &cam);
        g.down(2, [700.0, 500.0], 0.0, &cam);
        // Finger 2 swings 30 degrees around finger 1 while the spread grows to 300 px.
        for k in 1..=100 {
            let a = 30f64.to_radians() * k as f64 / 100.0;
            let r = 200.0 + 100.0 * k as f64 / 100.0;
            let t = k as f64 * 0.01;
            if let Some(Action::Pinch(p)) = g.moved(2, [500.0 + r * a.cos(), 500.0 + r * a.sin()], t) {
                cam.pinch(p.from, p.to, p.factor, p.turn);
            }
        }
        let end = [500.0 + 300.0 * 30f64.to_radians().cos(), 500.0 + 300.0 * 30f64.to_radians().sin()];
        if let Some(Action::Pinch(p)) = settle(&mut g, 2, end, 1.01) {
            cam.pinch(p.from, p.to, p.factor, p.turn);
        }
        assert!(cam.angle > 20f64.to_radians(), "angle {}", cam.angle.to_degrees());
        assert!(cam.scale > 1.3, "scale {}", cam.scale);
    }

    #[test]
    fn quick_still_two_and_three_finger_taps() {
        let mut g = Gestures::default();
        g.down(1u64, [0.0, 0.0], 0.0, &cam());
        g.down(2, [50.0, 0.0], 0.02, &cam());
        assert_eq!(g.up(1, 0.1), None);
        assert_eq!(g.up(2, 0.12), Some(Action::Tap { fingers: 2 }));

        for (id, x) in [(1u64, 0.0), (2, 40.0), (3, 80.0)] {
            g.down(id, [x, 0.0], 5.0, &cam());
        }
        g.up(1, 5.1);
        g.up(2, 5.1);
        assert_eq!(g.up(3, 5.1), Some(Action::Tap { fingers: 3 }));
    }

    #[test]
    fn slow_or_moving_touches_are_not_taps() {
        let mut g = Gestures::default();
        g.down(1u64, [0.0, 0.0], 0.0, &cam());
        g.down(2, [50.0, 0.0], 0.0, &cam());
        assert_eq!(g.up(1, 0.5), None);
        assert_eq!(g.up(2, 0.5), None, "too slow");

        g.down(1, [0.0, 0.0], 1.0, &cam());
        g.down(2, [50.0, 0.0], 1.0, &cam());
        g.moved(2, [90.0, 0.0], 1.05);
        g.up(1, 1.1);
        assert_eq!(g.up(2, 1.1), None, "moved too far");
    }

    #[test]
    fn two_quick_two_finger_taps_are_a_double_tap() {
        let mut g = Gestures::default();
        let tap = |g: &mut Gestures<u64>, t: f64| {
            g.down(1, [0.0, 0.0], t, &cam());
            g.down(2, [50.0, 0.0], t, &cam());
            g.up(1, t + 0.05);
            g.up(2, t + 0.05)
        };
        assert_eq!(tap(&mut g, 0.0), Some(Action::Tap { fingers: 2 }));
        assert_eq!(tap(&mut g, 0.2), Some(Action::DoubleTapTwoFingers));
        assert_eq!(tap(&mut g, 0.4), Some(Action::Tap { fingers: 2 }), "a third tap starts over");
    }

    #[test]
    fn touch_is_ignored_while_the_pen_is_near_and_shortly_after() {
        let mut g = Gestures::default();
        g.pen_proximity(true, 0.0);
        g.down(1u64, [0.0, 0.0], 0.1, &cam());
        assert_eq!(g.moved(1, [30.0, 0.0], 0.2), None);
        g.pen_proximity(false, 1.0);
        assert_eq!(g.moved(1, [60.0, 0.0], 1.05), None, "a palm finger stays ignored until it lifts");
        assert_eq!(g.up(1, 1.1), None);
        g.down(2, [0.0, 0.0], 1.2, &cam());
        assert_eq!(g.moved(2, [10.0, 0.0], 1.25), None, "inside the grace period");
        g.up(2, 1.3);
        g.down(3, [0.0, 0.0], 1.6, &cam());
        assert!(matches!(g.moved(3, [10.0, 0.0], 1.65), Some(Action::Pan(_))));
    }

    #[test]
    fn palm_that_landed_first_is_undone_when_the_pen_arrives() {
        let before = Camera { scale: 1.0, angle: 0.0, offset: [7.0, 8.0] };
        let mut g = Gestures::default();
        g.down(1u64, [0.0, 0.0], 0.0, &before);
        g.moved(1, [40.0, 0.0], 0.1);
        assert_eq!(g.pen_proximity(true, 0.3), Some(Action::Restore(before)));
        assert_eq!(g.moved(1, [80.0, 0.0], 0.4), None);

        let mut g = Gestures::default();
        g.down(1u64, [0.0, 0.0], 0.0, &before);
        assert_eq!(g.pen_proximity(true, 5.0), None, "a long deliberate pan is kept");
    }
}
