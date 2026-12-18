//! Shared channel occupancy presentation (login selector + in-game Channel window).
//!
//! Thresholds are presentation-only. Server admission remains authoritative.

/// Fill fraction and display color for a population bar.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct OccupancyBar {
    pub(crate) fill: f32,
    pub(crate) color: [f32; 4],
    pub(crate) known: bool,
}

/// Presentation thresholds (inclusive upper bounds for the band).
pub(crate) const OCCUPANCY_LOW_MAX: f32 = 0.45;
pub(crate) const OCCUPANCY_MEDIUM_MAX: f32 = 0.75;
pub(crate) const OCCUPANCY_HIGH_MAX: f32 = 0.99;

const COLOR_UNKNOWN: [f32; 4] = [0.55, 0.57, 0.60, 1.0];
const COLOR_LOW: [f32; 4] = [0.18, 0.55, 0.28, 1.0];
const COLOR_MEDIUM: [f32; 4] = [0.78, 0.62, 0.14, 1.0];
const COLOR_HIGH: [f32; 4] = [0.82, 0.40, 0.12, 1.0];
const COLOR_FULL: [f32; 4] = [0.72, 0.18, 0.14, 1.0];

#[must_use]
pub(crate) fn occupancy_bar(players: Option<u32>, capacity: Option<u32>) -> OccupancyBar {
    let (Some(players), Some(capacity)) = (players, capacity) else {
        return OccupancyBar {
            fill: 0.0,
            color: COLOR_UNKNOWN,
            known: false,
        };
    };
    if capacity == 0 {
        return OccupancyBar {
            fill: 0.0,
            color: COLOR_UNKNOWN,
            known: false,
        };
    }
    let fill = (players as f32 / capacity as f32).clamp(0.0, 1.0);
    let color = if players >= capacity {
        COLOR_FULL
    } else if fill <= OCCUPANCY_LOW_MAX {
        COLOR_LOW
    } else if fill <= OCCUPANCY_MEDIUM_MAX {
        COLOR_MEDIUM
    } else if fill <= OCCUPANCY_HIGH_MAX {
        COLOR_HIGH
    } else {
        COLOR_FULL
    };
    OccupancyBar {
        fill,
        color,
        known: true,
    }
}

#[must_use]
pub(crate) fn population_label(players: Option<u32>, capacity: Option<u32>) -> String {
    match (players, capacity) {
        (Some(players), Some(capacity)) if capacity > 0 => format!("{players} / {capacity}"),
        (Some(players), Some(0)) => format!("{players} / ?"),
        (Some(players), None) => format!("{players} / ?"),
        (None, Some(capacity)) if capacity > 0 => format!("? / {capacity}"),
        _ => "? / ?".to_owned(),
    }
}

#[must_use]
pub(crate) fn busy_label(
    status: purgatory_protocol::ChannelDirectoryRowStatus,
    players: u32,
    capacity: u32,
    current: bool,
) -> &'static str {
    if current {
        return "Current";
    }
    match status {
        purgatory_protocol::ChannelDirectoryRowStatus::Full => "Full",
        purgatory_protocol::ChannelDirectoryRowStatus::Down => "Unavailable",
        purgatory_protocol::ChannelDirectoryRowStatus::Up => {
            if capacity > 0 {
                let fill = players as f32 / capacity as f32;
                if fill > OCCUPANCY_MEDIUM_MAX {
                    "Busy"
                } else {
                    "Available"
                }
            } else {
                "Available"
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn occupancy_bands_and_unknown_population() {
        assert!(!occupancy_bar(None, Some(200)).known);
        assert!(!occupancy_bar(Some(10), None).known);
        assert!(!occupancy_bar(Some(1), Some(0)).known);
        let low = occupancy_bar(Some(20), Some(200));
        assert!(low.known);
        assert!((low.fill - 0.1).abs() < 1e-5);
        assert_eq!(low.color, COLOR_LOW);
        let mid = occupancy_bar(Some(100), Some(200));
        assert_eq!(mid.color, COLOR_MEDIUM);
        let high = occupancy_bar(Some(180), Some(200));
        assert_eq!(high.color, COLOR_HIGH);
        let full = occupancy_bar(Some(200), Some(200));
        assert_eq!(full.color, COLOR_FULL);
        assert_eq!(full.fill, 1.0);
    }

    #[test]
    fn population_label_never_fakes_zero_capacity() {
        assert_eq!(population_label(None, None), "? / ?");
        assert_eq!(population_label(Some(12), Some(200)), "12 / 200");
        assert_eq!(population_label(Some(3), None), "3 / ?");
    }
}
