//! Speaker delay measurement: the sweep, the correlation and (later) the detector.
//! The method and all parameter values are the same as in the web client
//! (`apps/client/src/lib/delayMeasurement`).

pub mod correlate;
pub mod detect;
pub mod params;
pub mod player;
pub mod recording;
pub mod sweep;
#[cfg(test)]
pub(crate) mod synth;
