//! Speaker delay measurement: the sweep, the correlation, the detector and the flow.
//! The method and all parameter values are the same as in the web client
//! (`apps/client/src/lib/delayMeasurement`).

pub mod correlate;
pub mod detect;
pub mod measure;
pub mod params;
pub mod player;
pub mod recording;
pub mod sweep;
#[cfg(test)]
pub(crate) mod synth;
