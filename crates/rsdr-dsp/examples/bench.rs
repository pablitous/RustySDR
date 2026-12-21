//! Mide cuánto CPU usa un oyente por modo: `cargo run --release -p rsdr-dsp --example bench`.
use rsdr_dsp::{Complex32, DemodChain, DemodParams, Mode};
use std::time::Instant;

fn main() {
    let rate = 2_400_000.0;
    let iq: Vec<Complex32> = (0..rate as usize)
        .map(|i| Complex32::from_polar(0.1, i as f32 * 0.37))
        .collect();
    for mode in Mode::ALL {
        let mut p = DemodParams::new(mode);
        p.offset_hz = 123_456.0;
        let mut chain = DemodChain::new(rate, p);
        let mut out = Vec::new();
        let t = Instant::now();
        for block in iq.chunks(48_000) {
            chain.process(block, &mut out);
        }
        let secs = t.elapsed().as_secs_f64();
        println!(
            "{:>4}: {:5.1} % de un núcleo por oyente (1 s de señal a 2.4 MS/s en {:.0} ms)",
            mode,
            secs * 100.0,
            secs * 1000.0
        );
    }
}
