//! DSP de rsdr: cascada, filtros, demoduladores y códecs de audio.

pub mod adpcm;
pub mod agc;
pub mod channel;
pub mod demod;
pub mod denoise;
pub mod fir;
pub mod gmsk;
pub mod lrpt;
pub mod modes;
pub mod nco;
pub mod rds;
pub mod resample;
pub mod rs;
pub mod uat;
pub mod vdl2;
pub mod viterbi;
pub mod waterfall;

pub use demod::{DemodChain, DemodParams, Mode};
pub use denoise::Reduction;
pub use num_complex::Complex32;
pub use rds::Rds;
pub use waterfall::{AudioSpectrum, WaterfallFft, channel_noise, quantize_db, reduce_row};
