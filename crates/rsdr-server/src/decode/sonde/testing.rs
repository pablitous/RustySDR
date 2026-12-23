//! Pruebas con señales armadas acá, y con grabaciones reales si están (`RSDR_SONDES`, una carpeta con los archivos
//! de <http://rfhead.net/sondes/sonde_samples.tar.gz>).

use super::*;

/// Recibe una señal como lo haría el receptor, y devuelve lo que informa.
pub fn receive(iq: &[Complex32], rate: u64) -> Vec<Decoded> {
    let t = Tuning {
        center: 402_500_000,
        rate,
        offset: 0.0,
    };
    let mut s = Sonde::new(t).unwrap();
    let mut out = Vec::new();
    for (i, b) in iq.chunks(4096).enumerate() {
        let now = 1_700_000_000_000 + (i * 4096) as i64 * 1000 / rate as i64;
        s.process(b, now, &mut out);
    }
    out.into_iter()
        .filter_map(|o| match o {
            DspOutput::Decoded(d) => Some(*d),
            _ => None,
        })
        .collect()
}

#[test]
#[ignore = "necesita las grabaciones"]
fn recordings() {
    let dir = std::env::var("RSDR_SONDES").expect("RSDR_SONDES");
    let noise: f32 = std::env::var("NOISE").map_or(0.0, |v| v.parse().unwrap());
    let only = std::env::var("ONLY").unwrap_or_default();
    for name in ["rs41", "dfm09", "m10", "m20", "mts01"] {
        let Ok(raw) = std::fs::read(format!("{dir}/{name}_96k_float.bin")) else {
            continue;
        };
        if !name.contains(&only) {
            continue;
        }
        let mut iq: Vec<Complex32> = raw
            .as_chunks::<8>()
            .0
            .iter()
            .map(|c| {
                let v = |i: usize| f32::from_le_bytes([c[i], c[i + 1], c[i + 2], c[i + 3]]);
                Complex32::new(v(0), v(4))
            })
            .collect();
        let power = iq.iter().map(|z| z.norm_sqr()).sum::<f32>() / iq.len() as f32;
        let mut next = super::super::text::testing::noise(noise * power.sqrt());
        iq.iter_mut()
            .for_each(|z| *z += Complex32::new(next(), next()));
        let list = receive(&iq, 96_000);
        println!("{name}: {} en {} s", list.len(), iq.len() / 96_000);
        let first = list.first().map_or(0, |d| d.time - 1_700_000_000_000);
        println!("  la primera a los {first} ms");
        for d in list.iter().take(2).chain(list.iter().rev().take(1)) {
            println!(
                "  {:?} {:?} {} {}",
                d.lat,
                d.lon,
                d.freq,
                d.sonde.as_ref().unwrap()
            );
        }
    }
}
