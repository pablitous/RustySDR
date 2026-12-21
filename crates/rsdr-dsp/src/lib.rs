//! DSP de rsdr: cascada, filtros, demoduladores y códecs de audio.

pub mod adpcm;
pub mod agc;
pub mod demod;
pub mod fir;
pub mod nco;
pub mod rds;
pub mod resample;
pub mod waterfall;

pub use demod::{DemodChain, DemodParams, Mode};
pub use num_complex::Complex32;
pub use rds::Rds;
pub use waterfall::{WaterfallFft, channel_noise, quantize_db, reduce_row};
