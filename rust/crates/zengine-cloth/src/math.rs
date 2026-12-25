//! Small vector and rotation helpers of the solver.

use zengine_math::{Quat, Vec3};

/// The step the strengths of [`zengine_scene::components::Cloth`] are given for.
pub(crate) const REFERENCE_STEP: f32 = 1.0 / 90.0;

/// A strength per reference step as one per step of `dt`: what is left of an error after the same time is the same.
pub(crate) fn per_step(k: f32, dt: f32) -> f32 {
    if k >= 1.0 {
        1.0
    } else if k <= 0.0 {
        0.0
    } else {
        1.0 - (1.0 - k).powf(dt / REFERENCE_STEP)
    }
}

/// The same for a spring (a force): it moves by the acceleration times the step squared, so the frequency of the
/// motion does not depend on the step.
pub(crate) fn spring_step(k: f32, dt: f32) -> f32 {
    let r = dt / REFERENCE_STEP;
    (k * r * r).clamp(0.0, 1.0)
}

/// Exact transition of a damped oscillator around a fixed target for one substep.
/// All spring roots are at depth zero, so they share these four coefficients.
#[derive(Clone, Copy)]
pub(crate) struct Spring {
    xx: f32,
    xv: f32,
    vx: f32,
    vv: f32,
}

impl Spring {
    pub(crate) fn new(strength: f32, damping: f32, dt: f32) -> Self {
        if strength >= 1.0 {
            return Self { xx: 0.0, xv: 0.0, vx: 0.0, vv: 0.0 };
        }
        // Work in reference steps. Preserve the decay envelope of the 90 Hz position solver:
        // its position/velocity transition has determinant (1 - strength) * (1 - 0.2 * damping).
        let k = -(-strength.max(0.0)).ln_1p();
        let decay = 0.5 * (k - (-0.2 * damping.clamp(0.0, 1.0)).ln_1p());
        let t = dt / REFERENCE_STEP;
        let d = k - decay * decay;
        let w = d.abs().sqrt();
        let (c, s) = if w < 1e-5 {
            (1.0, t)
        } else if d > 0.0 {
            ((w * t).cos(), (w * t).sin() / w)
        } else {
            ((w * t).cosh(), (w * t).sinh() / w)
        };
        let envelope = (-decay * t).exp();
        Self {
            xx: envelope * (c + decay * s),
            xv: envelope * s * REFERENCE_STEP,
            vx: -envelope * s * k / REFERENCE_STEP,
            vv: envelope * (c - decay * s),
        }
    }

    pub(crate) fn advance(self, x: Vec3, v: Vec3) -> (Vec3, Vec3) {
        (x * self.xx + v * self.xv, x * self.vx + v * self.vv)
    }
}

/// A unit vector at a right angle to the unit vector `v`.
pub(crate) fn orthogonal(v: Vec3) -> Vec3 {
    let other = if v.x.abs() < 0.9 { Vec3::RIGHT } else { Vec3::UP };
    v.cross(other).normalize()
}

/// The shortest rotation taking the direction of `from` to that of `to` (identity when either is zero).
pub(crate) fn from_to(from: Vec3, to: Vec3) -> Quat {
    let (a, b) = (from.normalize(), to.normalize());
    if a == Vec3::ZERO || b == Vec3::ZERO {
        return Quat::IDENTITY;
    }
    let d = a.dot(b);
    if d < -0.999_999 {
        let axis = orthogonal(a);
        return Quat::new(axis.x, axis.y, axis.z, 0.0);
    }
    let c = a.cross(b);
    Quat::new(c.x, c.y, c.z, 1.0 + d).normalized()
}

/// The unit vector `from` turned the share `t` of the way to the unit vector `to`.
pub(crate) fn turn_toward(from: Vec3, to: Vec3, t: f32) -> Vec3 {
    if t >= 1.0 {
        return to;
    }
    let mixed = from + (to - from) * t;
    let len = mixed.length();
    if len > 1e-5 {
        mixed / len
    } else {
        // Opposite directions: any way round.
        from_to(from, orthogonal(from)).rotate(from)
    }
}

/// The angle between two unit vectors, radians.
pub(crate) fn angle_between(a: Vec3, b: Vec3) -> f32 {
    a.cross(b).length().atan2(a.dot(b))
}

/// The share `t` of the rotation `q`.
pub(crate) fn part_of(q: Quat, t: f32) -> Quat {
    if t >= 1.0 {
        q
    } else if t <= 0.0 {
        Quat::IDENTITY
    } else {
        Quat::slerp(Quat::IDENTITY, q, t)
    }
}

/// The angle a rotation turns by, radians in 0..=pi.
pub(crate) fn angle_of(q: Quat) -> f32 {
    let q = q.normalized();
    2.0 * Vec3::new(q.x, q.y, q.z).length().atan2(q.w.abs())
}

pub(crate) fn finite(v: Vec3) -> bool {
    v.x.is_finite() && v.y.is_finite() && v.z.is_finite()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: Vec3, b: Vec3) -> bool {
        (a - b).length() < 1e-4
    }

    #[test]
    fn rotations_between_directions() {
        let (x, y) = (Vec3::RIGHT, Vec3::UP);
        assert!(close(from_to(x, y).rotate(x), y));
        assert!(close(from_to(x * 3.0, y * 0.5).rotate(x), y));
        assert!(close(from_to(x, -x).rotate(x), -x));
        assert_eq!(from_to(x, Vec3::ZERO), Quat::IDENTITY);
        assert!((angle_of(from_to(x, y)) - std::f32::consts::FRAC_PI_2).abs() < 1e-4);
        assert!((angle_between(x, y) - std::f32::consts::FRAC_PI_2).abs() < 1e-4);
        assert!(close(turn_toward(x, y, 1.0), y));
        assert!(turn_toward(x, -x, 0.5).dot(x).abs() < 1.0 - 1e-3);
    }

    #[test]
    fn spring_impulse_is_independent_of_substep_rate() {
        for k in [0.001, 0.05, 0.25, 0.99, 1.0] {
            let run = |hz: usize| {
                let step = Spring::new(k, 0.6, 1.0 / hz as f32);
                let mut state = (Vec3::UP * 0.03, Vec3::RIGHT);
                for _ in 0..hz / 10 {
                    state = step.advance(state.0, state.1);
                }
                state
            };
            let (x, v) = run(240);
            for hz in [30, 60, 90, 120] {
                let (p, speed) = run(hz);
                assert!(close(x, p) && close(v, speed), "k={k}, hz={hz}");
            }
        }
    }

    #[test]
    fn strengths_follow_the_step() {
        assert!((per_step(0.5, REFERENCE_STEP) - 0.5).abs() < 1e-6);
        // Two short steps leave what one step of twice the length leaves.
        let half = per_step(0.5, REFERENCE_STEP * 0.5);
        assert!(((1.0 - half) * (1.0 - half) - 0.5).abs() < 1e-5);
        assert_eq!((per_step(1.0, 0.001), per_step(0.0, 0.1)), (1.0, 0.0));
        assert!((spring_step(0.05, REFERENCE_STEP * 2.0) - 0.2).abs() < 1e-6);
        assert_eq!(spring_step(0.5, 0.1), 1.0);
    }
}
