//! Modo S (aviones, 1090 MHz): de la señal de radio a los mensajes de 56 o 112 bits.
//!
//! Son pulsos de medio microsegundo. Empieza con cuatro que no cambian nunca, y después cada bit
//! dura 1 µs: es un 1 si la potencia está en la primera mitad, y un 0 si está en la segunda. Para
//! que ande con cualquier tasa de muestreo, cada pulso se mide entre dos instantes cualesquiera
//! con la suma acumulada de la amplitud.

use num_complex::Complex32;

/// Tasa mínima con la que se puede separar un pulso del siguiente.
pub const MIN_RATE: f64 = 2_000_000.0;

/// Los pulsos del comienzo (µs), y los lugares que tienen que estar en silencio.
const PULSES: [f64; 4] = [0.0, 1.0, 3.5, 4.5];
const QUIET: [(f64, f64); 4] = [(0.5, 1.0), (1.5, 3.5), (4.0, 4.5), (5.0, 8.0)];
const PREAMBLE: f64 = 8.0;
const LONG: usize = 112;
const SHORT: usize = 56;
/// Cuánto se recuerda un avión, para reconocer los mensajes que no traen control propio (s).
const REMEMBER: f64 = 60.0;

#[derive(Clone, Debug, PartialEq)]
pub struct ModeSFrame {
    /// 7 o 14 bytes.
    pub bytes: Vec<u8>,
    /// Dirección del avión.
    pub icao: u32,
    /// Potencia de los pulsos (dBFS).
    pub level: f32,
}

/// Resto de los 24 bits de control: 0 si está todo bien.
pub fn parity(bytes: &[u8]) -> u32 {
    let mut rest = 0u32;
    for &b in bytes {
        rest ^= u32::from(b) << 16;
        for _ in 0..8 {
            rest <<= 1;
            if rest & 0x100_0000 != 0 {
                rest ^= 0x1FF_F409;
            }
        }
    }
    // Los últimos 24 bits ya son el control: se les descuenta el desplazamiento.
    rest & 0xFF_FFFF
}

pub struct ModeS {
    /// Muestras por microsegundo.
    per_us: f64,
    /// Suma acumulada de la amplitud; `sums[i]` es la de las muestras anteriores a `i`.
    sums: Vec<f64>,
    /// Muestras descartadas del principio, para medir el tiempo.
    dropped: u64,
    /// Aviones que se escucharon, y cuándo (en muestras).
    known: std::collections::HashMap<u32, u64>,
    /// Resto que deja cada bit equivocado de un mensaje largo.
    errors: Vec<u32>,
}

impl ModeS {
    pub fn new(rate: f64) -> Self {
        let errors = (0..LONG)
            .map(|i| {
                let mut b = [0u8; LONG / 8];
                b[i / 8] = 0x80 >> (i % 8);
                syndrome(&b)
            })
            .collect();
        Self {
            per_us: rate / 1e6,
            sums: vec![0.0],
            dropped: 0,
            known: Default::default(),
            errors,
        }
    }

    pub fn process(&mut self, iq: &[Complex32], out: &mut Vec<ModeSFrame>) {
        let mut total = *self.sums.last().expect("nunca está vacía");
        self.sums.reserve(iq.len());
        for z in iq {
            total += f64::from(z.norm_sqr().sqrt());
            self.sums.push(total);
        }
        let whole = ((PREAMBLE + LONG as f64 + 2.0) * self.per_us).ceil() as usize;
        let mut i = 1;
        while i + whole < self.sums.len() {
            match self.frame_at(i) {
                Some((frame, end)) => {
                    out.push(frame);
                    i = end;
                }
                None => i += 1,
            }
        }
        let drop = i - 1;
        self.dropped += drop as u64;
        let start = self.sums[drop];
        self.sums.drain(..drop);
        // Se resta lo anterior para que la suma no crezca para siempre.
        self.sums.iter_mut().for_each(|s| *s -= start);
        let (now, limit) = (self.dropped, (REMEMBER * self.per_us * 1e6) as u64);
        self.known.retain(|_, t| now.saturating_sub(*t) < limit);
    }

    /// Amplitud promedio de `from` a `to` µs después de la muestra `at`.
    fn mean(&self, at: f64, from: f64, to: f64) -> f64 {
        let sum = |us: f64| {
            let x = at + us * self.per_us;
            let i = x as usize;
            self.sums[i] + (self.sums[i + 1] - self.sums[i]) * (x - i as f64)
        };
        (sum(to) - sum(from)) / ((to - from) * self.per_us)
    }

    /// Cuánto se parece lo que empieza en `at` a un comienzo, y la amplitud de los pulsos.
    fn preamble(&self, at: f64) -> Option<(f64, f64)> {
        let pulses = PULSES.map(|p| self.mean(at, p, p + 0.5));
        let weak = pulses.iter().copied().fold(f64::MAX, f64::min);
        let quiet = QUIET.iter().map(|&(a, b)| self.mean(at, a, b) * (b - a));
        let quiet = quiet.sum::<f64>() / 6.0;
        (weak > 1.4 * quiet).then(|| {
            let level = pulses.iter().sum::<f64>() / 4.0;
            (level - quiet, level)
        })
    }

    fn frame_at(&mut self, i: usize) -> Option<(ModeSFrame, usize)> {
        // Descarte rápido: el primer pulso tiene que ser más fuerte que el hueco que le sigue.
        let at = i as f64;
        if self.mean(at, 0.0, 0.5) <= self.mean(at, 0.5, 1.0) {
            return None;
        }
        self.preamble(at)?;
        // El momento justo, en quintos de muestra.
        let (mut best, mut level) = ((f64::MIN, at), 0.0);
        for k in -4..=6 {
            let t = at + f64::from(k) * 0.2;
            if let Some((score, l)) = self.preamble(t)
                && score > best.0
            {
                (best, level) = ((score, t), l);
            }
        }
        for nudge in [0.0, 0.2, -0.2, 0.4, -0.4] {
            let at = best.1 + nudge;
            let bit = |k: usize| {
                let us = PREAMBLE + k as f64;
                self.mean(at, us, us + 0.5) > self.mean(at, us + 0.5, us + 1.0)
            };
            let mut bytes = Vec::with_capacity(LONG / 8);
            bytes.push((0..8).fold(0, |v, k| v << 1 | u8::from(bit(k))));
            let len = if bytes[0] & 0x80 != 0 { LONG } else { SHORT };
            for b in 1..len / 8 {
                bytes.push((0..8).fold(0, |v, k| v << 1 | u8::from(bit(8 * b + k))));
            }
            let when = self.dropped + i as u64;
            if let Some(icao) = self.check(&mut bytes, when) {
                let end = at + (PREAMBLE + len as f64) * self.per_us;
                let frame = ModeSFrame {
                    bytes,
                    icao,
                    level: 20.0 * level.max(1e-10).log10() as f32,
                };
                return Some((frame, end as usize));
            }
        }
        None
    }

    /// Comprueba el mensaje, corrige un bit si hace falta, y devuelve de qué avión es.
    fn check(&mut self, bytes: &mut [u8], now: u64) -> Option<u32> {
        let rest = syndrome(bytes);
        let own = |b: &[u8]| u32::from_be_bytes([0, b[1], b[2], b[3]]);
        let icao = match bytes[0] >> 3 {
            17 | 18 => {
                if rest != 0 {
                    // Los primeros bits dicen qué mensaje es: esos no se corrigen.
                    let wrong = self.errors.iter().skip(5).position(|&e| e == rest)? + 5;
                    bytes[wrong / 8] ^= 0x80 >> (wrong % 8);
                    // Con un avión que ya se conoce, casi no hay riesgo de inventarlo.
                    if !self.known.contains_key(&own(bytes)) {
                        return None;
                    }
                }
                own(bytes)
            }
            // En las respuestas a un radar, el resto dice a cuál.
            11 if rest < 80 => own(bytes),
            // En las demás el resto es la dirección: vale si es de un avión conocido.
            0 | 4 | 5 | 16 | 20 | 21 if self.known.contains_key(&rest) => rest,
            _ => return None,
        };
        if icao == 0 {
            return None;
        }
        self.known.insert(icao, now);
        Some(icao)
    }
}

/// Diferencia entre el control que trae el mensaje y el que le corresponde.
fn syndrome(bytes: &[u8]) -> u32 {
    let (data, sent) = bytes.split_at(bytes.len() - 3);
    parity(data) ^ u32::from_be_bytes([0, sent[0], sent[1], sent[2]])
}

/// Señales de prueba.
pub mod testing {
    use super::*;

    /// La amplitud de un mensaje, con la potencia repartida entre las muestras que toca cada pulso.
    pub fn pulses(bytes: &[u8], rate: f64, delay: f64) -> Vec<f32> {
        let us = rate / 1e6;
        let mut starts: Vec<f64> = PULSES.to_vec();
        for k in 0..bytes.len() * 8 {
            let one = bytes[k / 8] >> (7 - k % 8) & 1 == 1;
            starts.push(PREAMBLE + k as f64 + if one { 0.0 } else { 0.5 });
        }
        let len = ((PREAMBLE + bytes.len() as f64 * 8.0) * us + delay).ceil() as usize + 1;
        let mut out = vec![0.0; len];
        for s in starts {
            let (from, to) = (s * us + delay, (s + 0.5) * us + delay);
            for (i, x) in out.iter_mut().enumerate() {
                let covered = to.min(i as f64 + 1.0) - from.max(i as f64);
                *x += covered.max(0.0) as f32;
            }
        }
        out
    }

    /// Completa los 3 bytes de control.
    pub fn sign(mut bytes: Vec<u8>) -> Vec<u8> {
        let p = parity(&bytes).to_be_bytes();
        bytes.extend(&p[1..]);
        bytes
    }
}

#[cfg(test)]
mod tests {
    use super::testing::*;
    use super::*;

    fn noise(len: usize, level: f32, seed: &mut u64) -> Vec<Complex32> {
        let mut next = || {
            *seed ^= *seed << 13;
            *seed ^= *seed >> 7;
            *seed ^= *seed << 17;
            (*seed >> 40) as f32 / (1u64 << 24) as f32
        };
        (0..len)
            .map(|_| {
                let r = level * (-next().max(1e-9).ln()).sqrt();
                Complex32::from_polar(r, std::f32::consts::TAU * next())
            })
            .collect()
    }

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len() / 2)
            .map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap())
            .collect()
    }

    #[test]
    fn known_message_checks() {
        // Ejemplo del libro "The 1090 MHz Riddle".
        let m = hex("8D4840D6202CC371C32CE0576098");
        assert_eq!(syndrome(&m), 0);
        assert_eq!(sign(m[..11].to_vec()), m);
    }

    #[test]
    fn reads_at_any_rate_and_phase() {
        let long = hex("8D4840D6202CC371C32CE0576098");
        // Una respuesta corta del mismo avión: su control va mezclado con la dirección.
        let mut short = sign(vec![0x20, 0x00, 0x17, 0x18]);
        for (b, a) in short[4..].iter_mut().zip([0x48, 0x40, 0xD6]) {
            *b ^= a;
        }
        for rate in [2.0e6, 2.4e6, 2.56e6, 3.2e6] {
            for step in 0..5 {
                let delay = f64::from(step) * 0.2;
                let mut seed = 99 + step as u64;
                // A 2 MS/s un pulso puede quedar repartido entre dos muestras.
                let level = if rate < 2.1e6 { 0.01 } else { 0.03 };
                let mut x = noise(4_000, level, &mut seed);
                for (at, m) in [(700, &short), (1_500, &long), (2_500, &short)] {
                    for (z, a) in x[at..].iter_mut().zip(pulses(m, rate, delay)) {
                        *z += Complex32::from_polar(0.3 * a, at as f32);
                    }
                }
                let mut d = ModeS::new(rate);
                let mut got = Vec::new();
                for c in x.chunks(777) {
                    d.process(c, &mut got);
                }
                let all: Vec<_> = got.iter().map(|f| (f.icao, f.bytes.clone())).collect();
                // La primera corta no se puede comprobar: todavía no se conoce al avión.
                assert_eq!(
                    all,
                    [(0x4840D6, long.clone()), (0x4840D6, short.clone())],
                    "{rate} {delay}"
                );
            }
        }
    }

    /// `MODES_FILE`: IQ de 8 bits; `MODES_RATE`: muestras por segundo (2 millones si falta).
    #[test]
    #[ignore = "necesita una grabación"]
    fn real_recording() {
        let raw = std::fs::read(std::env::var("MODES_FILE").unwrap()).unwrap();
        let rate = std::env::var("MODES_RATE").map_or(2e6, |r| r.parse().unwrap());
        let mut iq: Vec<Complex32> = raw
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| Complex32::new(f32::from(c[0]) - 127.5, f32::from(c[1]) - 127.5) / 127.5)
            .collect();
        iq.resize(iq.len() + 1_000, Complex32::default());
        let mut d = ModeS::new(rate);
        let mut got = Vec::new();
        let start = std::time::Instant::now();
        d.process(&iq, &mut got);
        for f in &got {
            let hex: String = f.bytes.iter().map(|b| format!("{b:02x}")).collect();
            println!("*{hex}; {:06x} {:.1}", f.icao, f.level);
        }
        let len = iq.len() as f64 / rate;
        println!(
            "{} mensajes en {len:.2} s, en {:?}",
            got.len(),
            start.elapsed()
        );
    }

    #[test]
    fn noise_invents_nothing() {
        let mut d = ModeS::new(2.4e6);
        let mut got = Vec::new();
        let mut seed = 5;
        for _ in 0..10 {
            d.process(&noise(1_200_000, 0.1, &mut seed), &mut got);
        }
        assert_eq!(got, []);
    }
}
