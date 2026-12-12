//! Presentation-only resource meter animation (HP now; reusable for MP/STA/XP).

use std::time::Duration;

/// Main fill eases toward authority in about this long.
const FILL_RESPONSE: Duration = Duration::from_millis(140);
/// Damage trail lags behind the main fill for readability.
const TRAIL_RESPONSE: Duration = Duration::from_millis(320);

/// Smooth fill/trail presentation for a single resource meter.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ResourceMeterAnimator {
    current: f32,
    max: f32,
    fill: f32,
    trail: f32,
    initialized: bool,
}

impl Default for ResourceMeterAnimator {
    fn default() -> Self {
        Self {
            current: 0.0,
            max: 0.0,
            fill: 0.0,
            trail: 0.0,
            initialized: false,
        }
    }
}

impl ResourceMeterAnimator {
    /// Snap to authority (character entry, switch, reconnect, invalidated state).
    pub(crate) fn reset(&mut self, current: f32, max: f32) {
        let (current, max) = sanitize(current, max);
        self.current = current;
        self.max = max;
        self.fill = current;
        self.trail = current;
        self.initialized = true;
    }

    pub(crate) fn clear(&mut self) {
        *self = Self::default();
    }

    /// Authoritative value updates immediately for numerics; fill/trail retarget.
    pub(crate) fn set_authoritative(&mut self, current: f32, max: f32) {
        let (current, max) = sanitize(current, max);
        if !self.initialized || (self.max - max).abs() > f32::EPSILON {
            self.reset(current, max);
            return;
        }
        self.current = current;
        self.max = max;
        if current > self.fill {
            // Healing: trail catches up immediately so it never leads the fill.
            self.trail = self.trail.max(current);
        }
    }

    pub(crate) fn tick(&mut self, dt: Duration) {
        if !self.initialized {
            return;
        }
        let dt = if dt.is_zero() {
            return;
        } else {
            dt
        };
        self.fill = approach(self.fill, self.current, dt, FILL_RESPONSE);
        let trail_target = self.current.max(self.fill);
        self.trail = approach(self.trail, trail_target, dt, TRAIL_RESPONSE);
        if self.current <= 0.0 {
            // Death: do not leave misleading residual fill/trail.
            self.fill = 0.0;
            self.trail = 0.0;
        }
    }

    #[must_use]
    pub(crate) fn numeric(&self) -> Option<(f32, f32)> {
        self.initialized.then_some((self.current, self.max))
    }

    /// Animated main fill amount (same units as current).
    #[must_use]
    pub(crate) fn visual_current(&self) -> f32 {
        self.fill.clamp(0.0, self.max.max(0.0))
    }

    /// Optional delayed damage trail sitting above the main fill.
    #[must_use]
    pub(crate) fn trail_current(&self) -> Option<f32> {
        if !self.initialized || self.max <= 0.0 {
            return None;
        }
        let trail = self.trail.clamp(0.0, self.max);
        (trail > self.fill + 0.01).then_some(trail)
    }
}

fn sanitize(current: f32, max: f32) -> (f32, f32) {
    let max = if max.is_finite() && max > 0.0 {
        max
    } else {
        0.0
    };
    let current = if current.is_finite() {
        current.clamp(0.0, max)
    } else {
        0.0
    };
    (current, max)
}

fn approach(current: f32, target: f32, dt: Duration, response: Duration) -> f32 {
    if !current.is_finite() {
        return target;
    }
    if response.is_zero() {
        return target;
    }
    let alpha = 1.0 - (-dt.as_secs_f32() / response.as_secs_f32()).exp();
    current + (target - current) * alpha.clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numeric_follows_authority_immediately_while_fill_lags() {
        let mut meter = ResourceMeterAnimator::default();
        meter.set_authoritative(100.0, 100.0);
        meter.set_authoritative(40.0, 100.0);
        assert_eq!(meter.numeric(), Some((40.0, 100.0)));
        assert!(meter.visual_current() > 40.0);
        meter.tick(FILL_RESPONSE);
        assert!(meter.visual_current() < 70.0);
        for _ in 0..20 {
            meter.tick(FILL_RESPONSE);
        }
        assert!((meter.visual_current() - 40.0).abs() < 0.5);
    }

    #[test]
    fn damage_leaves_a_trail_above_fill() {
        let mut meter = ResourceMeterAnimator::default();
        meter.set_authoritative(100.0, 100.0);
        meter.set_authoritative(50.0, 100.0);
        meter.tick(Duration::from_millis(50));
        let trail = meter.trail_current().expect("trail");
        assert!(trail > meter.visual_current());
    }

    #[test]
    fn death_clears_misleading_fill() {
        let mut meter = ResourceMeterAnimator::default();
        meter.set_authoritative(10.0, 100.0);
        meter.set_authoritative(0.0, 100.0);
        meter.tick(Duration::from_millis(16));
        assert_eq!(meter.visual_current(), 0.0);
        assert!(meter.trail_current().is_none());
    }

    #[test]
    fn reset_snaps_without_interpolation() {
        let mut meter = ResourceMeterAnimator::default();
        meter.set_authoritative(100.0, 100.0);
        meter.set_authoritative(20.0, 100.0);
        meter.reset(80.0, 100.0);
        assert_eq!(meter.visual_current(), 80.0);
        assert!(meter.trail_current().is_none());
    }
}
