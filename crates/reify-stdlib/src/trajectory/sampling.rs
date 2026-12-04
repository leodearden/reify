//! Pure-Rust trajectory sampling bridge — `to_trajectory_samples`.
//!
//! Implements the bridge from a parametric piecewise-polynomial profile
//! ([`super::spline::MultiJointSpline`]) to a sample-based
//! `MotionTrajectory` (a `Vec<RateSample>` with per-sample
//! (q̇, q̈) for every joint).
//!
//! PRD: docs/prds/v0_3/trajectory-input-shaping.md §4.2, §11 Phase 1 γ.
//!
//! # Scope / pure-Rust layer
//!
//! Like the sibling submodules (`spline.rs`, `impulse_shaper.rs`) this module
//! is a **pure-Rust f64 layer** — all inputs and outputs are plain Rust types
//! with no `reify_ir::Value` dependency. Its consumer is
//! `simulate::simulate_trajectory_core`; Value marshalling lives in
//! `marshal.rs`.

use super::spline::MultiJointSpline;

// ── Types ─────────────────────────────────────────────────────────────────────

/// A single time-stamped sample of a multi-joint trajectory's joint rates.
///
/// Each of `vels` and `accels` has length == joint count. Positions are not
/// sampled: `simulate::simulate_trajectory_core`, the consumer, runs its
/// forward pass on a fixed-transform link chain that never reads q.
#[derive(Debug, Clone)]
pub(crate) struct RateSample {
    /// Sample time on the profile's own (absolute) time axis, seconds.
    pub(crate) t: f64,
    /// Joint velocities q̇ at time t.
    pub(crate) vels: Vec<f64>,
    /// Joint accelerations q̈ at time t.
    pub(crate) accels: Vec<f64>,
}

/// A discretised motion trajectory: a time-ordered sequence of
/// [`RateSample`]s produced by [`to_trajectory_samples`].
#[derive(Debug, Clone)]
pub(crate) struct MotionTrajectory {
    pub(crate) samples: Vec<RateSample>,
}

impl MotionTrajectory {
    /// Return the sample times as a `Vec<f64>`.
    pub(crate) fn times(&self) -> Vec<f64> {
        self.samples.iter().map(|s| s.t).collect()
    }
}

// ── Core sampler ──────────────────────────────────────────────────────────────

/// Sample a `MultiJointSpline` uniformly at step `dt` seconds.
///
/// Produces a [`MotionTrajectory`] covering `spline.domain()` where:
/// - The first sample is at the domain's start.
/// - Interior samples are spaced exactly `dt` apart.
/// - The last sample is always exactly at the domain's end.
/// - Total sample count ≥ 2 for any `duration > 0`.
///
/// Returns `None` if `dt` is not finite, not positive, or the profile has
/// zero / non-finite duration.
pub(crate) fn to_trajectory_samples(
    spline: &MultiJointSpline,
    dt: f64,
) -> Option<MotionTrajectory> {
    // Validate dt.
    if !dt.is_finite() || dt <= 0.0 {
        return None;
    }

    let domain = spline.domain();
    let (t_start, t_end) = (*domain.start(), *domain.end());
    let d = t_end - t_start;
    if !d.is_finite() || d <= 0.0 {
        return None;
    }

    // Minimum gap between the last interior grid point and the endpoint.
    // Using a dt-relative threshold (rather than an absolute constant) ensures:
    //
    // 1. No near-coincident final knots: if the last grid point lands within
    //    `min_gap` of t_end we skip it and let the explicit endpoint close the
    //    interval — preventing ill-conditioned cubic fits where consecutive
    //    knot spacing approaches the SINGULAR_PIVOT threshold (~2.2e-10).
    //
    // 2. The ≥ 2 sample guarantee holds for all d > 0: t_start is emitted
    //    unconditionally before the loop, so even d ≤ 1e-9 trajectories
    //    contain at least the start and end samples.
    let min_gap = dt * 1e-6;

    // Always emit the profile start.
    let mut samples: Vec<RateSample> = vec![sample_at(spline, t_start)];

    // Emit t_start + dt, t_start + 2*dt, … while strictly below t_end - min_gap.
    let mut i: usize = 1;
    loop {
        let t = t_start + (i as f64) * dt;
        if t >= t_end - min_gap {
            break;
        }
        samples.push(sample_at(spline, t));
        i += 1;
    }

    // Always append the exact endpoint.
    // For d > 0, the start sample at t_start ≠ t_end, so no dedup is needed.
    samples.push(sample_at(spline, t_end));

    Some(MotionTrajectory { samples })
}

/// Build a single [`RateSample`] from `spline` at time `t`.
fn sample_at(spline: &MultiJointSpline, t: f64) -> RateSample {
    RateSample {
        t,
        vels: spline.eval_dot(t),
        accels: spline.eval_ddot(t),
    }
}

// ── Tests ─────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::spline::{BoundaryCondition, CubicSpline, MultiJointSpline};
    use super::super::test_polynomials::{cubic_p, cubic_dp, cubic_ddp};

    // ─── helpers ───────────────────────────────────────────────────────────────

    fn assert_close(a: f64, b: f64, tol: f64, msg: &str) {
        assert!(
            (a - b).abs() <= tol,
            "{msg}: |{a} - {b}| = {} > {tol}",
            (a - b).abs()
        );
    }

    /// Build a 2-joint cubic MultiJointSpline on [0, T] via CubicSpline::fit
    /// with clamped BC (start/end vel = 0 for simplicity).
    fn two_joint_cubic(knots: &[f64], j0_values: &[f64], j1_values: &[f64]) -> MultiJointSpline {
        let bc = BoundaryCondition::Clamped {
            start_vel: 0.0,
            end_vel: 0.0,
        };
        let s0 = CubicSpline::fit(knots, j0_values, &bc).expect("j0 spline fit");
        let s1 = CubicSpline::fit(knots, j1_values, &bc).expect("j1 spline fit");
        MultiJointSpline::new_cubic(vec![s0, s1]).expect("multi-joint cubic")
    }

    // ─── step-1: RED — core uniform-grid sampling ──────────────────────────────

    #[test]
    fn uniform_grid_divisible_dt() {
        // T=4.0, dt=0.5 → 9 samples at t=0, 0.5, 1.0, …, 4.0
        let t_cap = 4.0_f64;
        let dt = 0.5_f64;
        let knots = vec![0.0, 1.0, 2.5, t_cap];
        let j0_vals: Vec<f64> = knots.iter().map(|&t| cubic_p(t)).collect();
        let j1_vals: Vec<f64> = knots.iter().map(|&t| 2.0 * cubic_p(t)).collect();
        let spline = two_joint_cubic(&knots, &j0_vals, &j1_vals);

        let traj = to_trajectory_samples(&spline, dt).expect("should return Some");

        let expected_count = ((t_cap / dt).round() as usize) + 1; // 9
        assert_eq!(
            traj.samples.len(),
            expected_count,
            "sample count should be T/dt + 1"
        );

        // Grid correctness: first==0, last==T, consecutive diffs==dt.
        let times = traj.times();
        assert_close(times[0], 0.0, 1e-12, "first sample t");
        assert_close(*times.last().unwrap(), t_cap, 1e-12, "last sample t");
        for w in times.windows(2) {
            assert_close(w[1] - w[0], dt, 1e-12, "consecutive dt");
        }

        // Each sample carries the correct q̇/q̈ from the spline.
        for s in &traj.samples {
            assert_eq!(s.vels.len(), 2, "vels len == joint count");
            assert_eq!(s.accels.len(), 2, "accels len == joint count");
            let eval_dq = spline.eval_dot(s.t);
            let eval_ddq = spline.eval_ddot(s.t);
            for j in 0..2 {
                assert_close(s.vels[j], eval_dq[j], 1e-12, "vels match spline.eval_dot");
                assert_close(s.accels[j], eval_ddq[j], 1e-12, "accels match spline.eval_ddot");
            }
        }
    }

    // ─── step-3: RED — endpoint inclusion for non-divisible dt ────────────────

    #[test]
    fn endpoint_included_when_dt_does_not_divide_duration() {
        // T=1.0, dt=0.3 → floor(1.0/0.3)=3 interior points + 1 endpoint = 4 samples
        let t_cap = 1.0_f64;
        let dt = 0.3_f64;
        let knots = vec![0.0, 0.5, t_cap];
        let j0_vals: Vec<f64> = knots.iter().map(|&t| cubic_p(t)).collect();
        let j1_vals: Vec<f64> = knots.iter().map(|&t| -cubic_p(t)).collect();
        let spline = two_joint_cubic(&knots, &j0_vals, &j1_vals);

        let traj = to_trajectory_samples(&spline, dt).expect("should return Some");
        let times = traj.times();

        // floor(T/dt) = 3, but last 3*dt=0.9 ≠ T, so we need +1 endpoint → 4+1? Wait:
        // Interior grid: t=0, 0.3, 0.6, 0.9 (4 points, all < 1.0), then append 1.0.
        // Total = 5 samples.
        let expected_count = (t_cap / dt).floor() as usize + 2; // floor(1.0/0.3)+2 = 3+2 = 5
        assert_eq!(
            traj.samples.len(),
            expected_count,
            "sample count == floor(T/dt)+2"
        );

        // First t == 0.
        assert_close(times[0], 0.0, 1e-12, "first sample t");
        // Last t == T exactly.
        assert_close(*times.last().unwrap(), t_cap, 1e-12, "last sample t == T");
        // Interior consecutive diffs == dt (within 1e-12) except the final interval.
        for i in 0..times.len() - 2 {
            assert_close(times[i + 1] - times[i], dt, 1e-12, "interior dt spacing");
        }
        // Final interval > 0 and ≤ dt.
        let last_interval = times[times.len() - 1] - times[times.len() - 2];
        assert!(last_interval > 0.0, "final interval > 0");
        assert!(last_interval <= dt + 1e-12, "final interval ≤ dt");
        // Strictly increasing.
        for w in times.windows(2) {
            assert!(w[1] > w[0], "strictly increasing");
        }
    }

    // ─── non-zero-origin profile: samples its own absolute domain ─────────────

    /// A profile whose first knot is at t = 2 s is sampled over its own
    /// `[2, 3]` time axis, not over `[0, duration]`: the first sample is at the
    /// first waypoint's time, and every sample carries the real motion there.
    ///
    /// The fixture is a clamped cubic through `p(t)` with the exact end slopes,
    /// which reproduces `p` on `[2, 3]` exactly, so each sample is checked
    /// against the closed form.
    #[test]
    fn samples_span_absolute_domain_for_non_zero_origin_profile() {
        let knot_times = vec![2.0, 2.5, 3.0];
        let values: Vec<f64> = knot_times.iter().map(|&t| cubic_p(t)).collect();
        let bc = BoundaryCondition::Clamped {
            start_vel: cubic_dp(2.0),
            end_vel: cubic_dp(3.0),
        };
        let s = CubicSpline::fit(&knot_times, &values, &bc).expect("cubic fit");
        let spline = MultiJointSpline::new_cubic(vec![s]).expect("multi-joint");

        let dt = 0.25_f64;
        let traj = to_trajectory_samples(&spline, dt).expect("samples");
        let times = traj.times();

        assert_eq!(traj.samples.len(), 5, "[2, 3] at dt = 0.25 → 5 samples");
        assert_close(times[0], 2.0, 1e-12, "first sample t is the first knot");
        assert_close(*times.last().unwrap(), 3.0, 1e-12, "last sample t is the last knot");
        for w in times.windows(2) {
            assert_close(w[1] - w[0], dt, 1e-12, "consecutive dt");
        }

        for s in &traj.samples {
            assert_close(s.vels[0], cubic_dp(s.t), 1e-12, "sample.vels matches p'");
            assert_close(s.accels[0], cubic_ddp(s.t), 1e-12, "sample.accels matches p''");
        }
    }

    // ─── step-5: RED — invalid dt rejection ────────────────────────────────────

    #[test]
    fn invalid_dt_returns_none() {
        let knots = vec![0.0, 1.0, 2.0];
        let vals = vec![1.0, 2.0, 1.5];
        let bc = BoundaryCondition::Clamped {
            start_vel: 0.0,
            end_vel: 0.0,
        };
        let s = CubicSpline::fit(&knots, &vals, &bc).unwrap();
        let spline = MultiJointSpline::new_cubic(vec![s]).unwrap();

        assert!(
            to_trajectory_samples(&spline, 0.0).is_none(),
            "dt=0 must return None"
        );
        assert!(
            to_trajectory_samples(&spline, -0.5).is_none(),
            "dt<0 must return None"
        );
        assert!(
            to_trajectory_samples(&spline, f64::NAN).is_none(),
            "dt=NAN must return None"
        );
        assert!(
            to_trajectory_samples(&spline, f64::INFINITY).is_none(),
            "dt=Inf must return None"
        );
    }
}
