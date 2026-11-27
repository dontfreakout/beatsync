//! Parameters of the delay measurement. They are identical to the web client
//! (`apps/client/src/lib/delayMeasurement/params.ts`), except the lower delay limit.

/// Number of sweeps in a round.
pub const SWEEP_COUNT: usize = 8;
/// Length of one sweep.
pub const SWEEP_MS: f64 = 50.0;
/// Raised-cosine fade at each end of a sweep.
pub const FADE_MS: f64 = 5.0;
/// Shortest gap between two sweep starts.
pub const GAP_MIN_MS: f64 = 350.0;
/// Longest gap between two sweep starts.
pub const GAP_MAX_MS: f64 = 550.0;
/// Silence before the first sweep.
pub const LEAD_MS: f64 = 300.0;
/// Capture time after the last possible arrival.
pub const TAIL_MS: f64 = 100.0;
/// Lowest delay that the measurement accepts.
pub const MIN_DELAY_MS: f64 = -20.0;
/// Highest delay that the measurement accepts.
pub const MAX_DELAY_MS: f64 = 1000.0;
/// Half width of the fine search window around the coarse arrival.
pub const SEARCH_HALF_MS: f64 = 5.0;
/// Half width of the window for the noise level.
pub const NOISE_HALF_MS: f64 = 20.0;
/// Smallest peak-to-noise ratio for a found sweep.
pub const PEAK_TO_NOISE_MIN: f64 = 8.0;
/// Fewest found sweeps for an accepted round.
pub const MIN_FOUND: usize = 6;
/// Largest spread of the arrival times for an accepted round.
pub const MAX_SPREAD_MS: f64 = 3.0;

/// The frequency band of a sweep round.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Band {
    NearUltrasonic,
    Audible,
}

impl Band {
    /// Frequency at the start of the sweep.
    pub fn start_hz(self) -> f64 {
        match self {
            Band::NearUltrasonic => 17000.0,
            Band::Audible => 1000.0,
        }
    }

    /// Frequency at the end of the sweep.
    pub fn end_hz(self) -> f64 {
        match self {
            Band::NearUltrasonic => 20000.0,
            Band::Audible => 8000.0,
        }
    }

    /// Peak amplitude of the played sweep, full scale is 1.0.
    pub fn level(self) -> f32 {
        match self {
            Band::NearUltrasonic => 0.3,
            Band::Audible => 0.1,
        }
    }
}

/// The rounds in order: the audible round runs only after a "not found" first round.
pub const ROUNDS: [Band; 2] = [Band::NearUltrasonic, Band::Audible];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_parameters_match_plan_1() {
        assert_eq!(SWEEP_COUNT, 8);
        assert_eq!(SWEEP_MS, 50.0);
        assert_eq!(FADE_MS, 5.0);
        assert_eq!(GAP_MIN_MS, 350.0);
        assert_eq!(GAP_MAX_MS, 550.0);
        assert_eq!(LEAD_MS, 300.0);
        assert_eq!(TAIL_MS, 100.0);
        assert_eq!(MIN_DELAY_MS, -20.0);
        assert_eq!(MAX_DELAY_MS, 1000.0);
        assert_eq!(SEARCH_HALF_MS, 5.0);
        assert_eq!(NOISE_HALF_MS, 20.0);
        assert_eq!(PEAK_TO_NOISE_MIN, 8.0);
        assert_eq!(MIN_FOUND, 6);
        assert_eq!(MAX_SPREAD_MS, 3.0);
        let near = Band::NearUltrasonic;
        assert_eq!(
            (near.start_hz(), near.end_hz(), near.level()),
            (17000.0, 20000.0, 0.3)
        );
        let audible = Band::Audible;
        assert_eq!(
            (audible.start_hz(), audible.end_hz(), audible.level()),
            (1000.0, 8000.0, 0.1)
        );
        assert_eq!(ROUNDS, [Band::NearUltrasonic, Band::Audible]);
        assert_eq!(
            serde_json::to_string(&Band::NearUltrasonic).unwrap(),
            "\"near-ultrasonic\""
        );
        assert_eq!(
            serde_json::to_string(&Band::Audible).unwrap(),
            "\"audible\""
        );
    }
}
