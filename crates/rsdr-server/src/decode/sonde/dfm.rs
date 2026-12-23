//! Graw DFM06, DFM09 y DFM17: 1250 bits por segundo, cada uno en dos símbolos (Manchester). Cada trama trae
//! un canal de configuración (los sensores y el número de serie, repartidos) y dos paquetes de datos de los nueve
//! que hacen falta para la posición: sale una por segundo.
//!
//! Todo va en palabras de Hamming de 8 bits con 4 de datos: se elige la que más se parece a lo recibido.

use super::{Fix, Framer, Motion, Raw, Reader};

const BAUD: f64 = 2_500.0;
const SYNC: u64 = 0b1001_1010_1001_1001_0101_1010_0101_0101;
/// Palabras del canal de configuración y de cada paquete de datos.
const CONFIG: usize = 7;
const DATA: usize = 13;
const BITS: usize = 8 * (CONFIG + 2 * DATA);
/// Bits corregidos a partir de los que ya no se confía en un paquete.
const MAX_FIXED: usize = 4;
/// Tramas que sirve cada dato.
const FRESH: u32 = 6;

pub fn framer(rate: f64) -> Framer {
    Framer::new(rate, BAUD, (SYNC, 32), 2_400.0, 2 * BITS)
}

/// Hamming (8,4): los cuatro bits de datos y los cuatro de control.
const fn encode(v: u8) -> u8 {
    let (a, b, c, d) = (v >> 3 & 1, v >> 2 & 1, v >> 1 & 1, v & 1);
    v << 4 | (b ^ c ^ d) << 3 | (a ^ c ^ d) << 2 | (a ^ b ^ d) << 1 | (a ^ b ^ c)
}

/// Los datos de un bloque de `size` palabras, que viajan intercaladas, y cuántos bits estaban mal.
fn block(soft: &[f32], size: usize) -> (Vec<u8>, usize) {
    let mut wrong = 0;
    let data = (0..size)
        .map(|i| {
            let word: [f32; 8] = std::array::from_fn(|j| soft[size * j + i]);
            let alike = |v: u8| -> f32 {
                (0..8)
                    .map(|j| {
                        if encode(v) >> (7 - j) & 1 == 1 {
                            word[j]
                        } else {
                            -word[j]
                        }
                    })
                    .sum()
            };
            let best = (0..16)
                .max_by(|a, b| alike(*a).total_cmp(&alike(*b)))
                .unwrap_or(0);
            wrong += (0..8)
                .filter(|&j| (encode(best) >> (7 - j) & 1 == 1) != (word[j] > 0.0))
                .count();
            best
        })
        .collect();
    (data, wrong)
}

/// `count` grupos de 4 bits desde `from`, como un número.
fn number(nibbles: &[u8], from: usize, count: usize) -> u32 {
    nibbles[from..from + count]
        .iter()
        .fold(0, |v, &n| v << 4 | u32::from(n))
}

/// Número de 24 bits con el exponente en los 4 de arriba.
fn float(v: u32) -> f64 {
    f64::from(v & 0xF_FFFF) / f64::from(1 << (v >> 20 & 0xF))
}

#[derive(Default)]
pub struct Dfm {
    /// Tramas recibidas.
    count: u32,
    /// Los nueve paquetes de datos y cuándo llegó cada uno.
    packets: [Option<(Vec<u8>, u32)>; 9],
    /// Canales de configuración, sin el número.
    channels: [Option<u32>; 16],
    /// El último canal, que trae el número de serie.
    last_channel: usize,
    /// Las dos mitades del número de serie.
    halves: [Option<u32>; 2],
    serial: Option<u32>,
    /// Qué canal lo trae: distingue los modelos.
    family: usize,
    old: bool,
}

impl Dfm {
    fn read_serial(&mut self, serial: u32, family: usize, old: bool) {
        if self.serial.is_some_and(|s| s != serial) {
            // Es otra: lo que había no sirve.
            self.channels = Default::default();
            self.packets = Default::default();
        }
        self.serial = Some(serial);
        (self.family, self.old) = (family, old);
    }

    fn config(&mut self, c: &[u8]) {
        let (id, value) = (usize::from(c[0]), number(c, 1, 6));
        self.channels[id] = Some(value);
        // Los DFM06 anuncian con un canal vacío (5A o 5B) que el siguiente trae el número, en decimal.
        let old = id > 4 && value & 0xF_FFFF == 0 && matches!(value >> 20, 0xA | 0xB);
        if old {
            self.last_channel = id + 1;
            self.old = true;
            return;
        }
        if self.old && id == self.last_channel {
            if (0..6).all(|i| value >> (4 * i) & 0xF < 10) && value != 0 {
                self.read_serial(value, id, true);
            } else {
                self.old = false;
            }
            return;
        }
        // Los demás mandan la mitad en cada vuelta, en el canal más alto: C, cuatro cifras y cuál es.
        let half = (value & 0xF) as usize;
        if id > 5 && id >= self.last_channel && matches!(value >> 20, 0xC | 0x0) && half < 2 {
            if id > self.last_channel {
                self.halves = [None; 2];
            }
            self.last_channel = id;
            self.halves[half] = Some(value >> 4 & 0xFFFF);
            if let [Some(high), Some(low)] = self.halves {
                self.halves = [None; 2];
                self.read_serial(high << 16 | low, id, false);
            }
        }
    }

    /// Modelo, y si la sonda tiene sensor de presión (que corre de lugar a los demás).
    fn model(&self, serial: u32, inverted: bool) -> (&'static str, bool) {
        let sixth = self.channels[6].map_or(0.0, float);
        match self.family {
            6 => ("DFM06", false),
            7 | 8 if self.old => ("DFM06P", true),
            7 | 8 => ("PS-15", false),
            // El mismo canal en los dos: el DFM17 transmite con los tonos al revés.
            0xA if serial >= 23_000_000 && inverted => ("DFM17", false),
            0xA => ("DFM09", false),
            0xB => ("DFM17", false),
            0xC if sixth > 0.0 && sixth < 220e3 => ("DFM09P", true),
            0xC => ("DFM17", false),
            0xD => ("DFM17P", true),
            _ => ("DFM", false),
        }
    }

    /// Temperatura, con un termistor entre dos resistencias de referencia.
    fn temperature(&self, model: &str, pressure: bool) -> Option<f64> {
        let at = if pressure { [1, 5, 6] } else { [0, 3, 4] };
        let [f, f1, f2] = at.map(|i| self.channels[i].map(float));
        let (f, f1, f2) = (f?, f1?, f2?);
        let reference = if model.starts_with("DFM17") {
            332e3
        } else {
            220e3
        };
        if model == "DFM" || f * f1 * f2 == 0.0 {
            return None;
        }
        let r = (f - f1) * reference / f2;
        let l = r.ln();
        let t = 1.0
            / (1.09698417e-3
                + 2.39564629e-4 * l
                + 2.48821437e-6 * l * l
                + 5.84354921e-8 * l * l * l)
            - 273.15;
        (r > 0.0 && (-120.0..60.0).contains(&t)).then_some(t)
    }

    fn fix(&self, inverted: bool) -> Option<Fix> {
        let serial = self.serial?;
        let get = |i: usize| {
            let (p, at) = self.packets[i].as_ref()?;
            (self.count - at < FRESH).then_some(p.as_slice())
        };
        let first = get(0)?;
        let signed = |i: usize, from: usize| -> Option<f64> {
            Some(f64::from(number(get(i)?, from, 8) as i32))
        };
        let short = |i: usize| -> Option<u16> { Some(number(get(i)?, 8, 4) as u16) };
        // Según el modo, los datos van en un paquete o en el siguiente.
        let shift = match number(first, 4, 2) {
            2 => 1,
            3 | 4 => 0,
            _ => return None,
        };
        let motion = Motion {
            speed: f64::from(short(if shift == 1 { 2 } else { 0 })? as i16) / 100.0,
            course: f64::from(short(if shift == 1 { 3 } else { 1 })?) / 100.0,
            climb: Some(f64::from(short(if shift == 1 { 4 } else { 2 })? as i16) / 100.0),
        };
        let (model, pressure) = self.model(serial, inverted);
        // Los que llevan un procesador más nuevo mandan la tensión de la batería.
        let battery = (!self.old && self.family >= 0xA)
            .then(|| self.channels[if pressure { 7 } else { 5 }])
            .flatten()
            .map(|v| f64::from(v >> 4 & 0xFFFF) / 1000.0)
            .filter(|v| (1.0..12.0).contains(v));
        Some(Fix {
            kind: model.into(),
            serial: if self.old {
                format!("{serial:06X}")
            } else {
                serial.to_string()
            },
            frame: Some(number(first, 6, 2)),
            lat: signed(1 + shift, 0)? / 1e7,
            lon: signed(2 + shift, 0)? / 1e7,
            alt: signed(3 + shift, 0)? / 100.0,
            motion: Some(motion),
            temperature: self.temperature(model, pressure),
            battery,
            satellites: get(8)
                .map(|p| number(p, 8, 2))
                .filter(|n| (1..40).contains(n)),
            ..Default::default()
        })
    }
}

impl Reader for Dfm {
    fn read(&mut self, raw: &Raw) -> Option<Fix> {
        // El segundo símbolo de cada par es el bit.
        let soft: Vec<f32> = raw
            .symbols
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| (c[1] - c[0]).clamp(-2.0, 2.0))
            .collect();
        self.count += 1;
        let (config, wrong) = block(&soft[..8 * CONFIG], CONFIG);
        if wrong == 0 {
            self.config(&config);
        }
        let mut fix = None;
        for data in soft[8 * CONFIG..].as_chunks::<{ 8 * DATA }>().0 {
            let (packet, wrong) = block(data, DATA);
            let id = usize::from(packet[12]);
            if wrong > MAX_FIXED || id > 8 {
                continue;
            }
            self.packets[id] = Some((packet, self.count));
            // El último: ya están todos.
            if id == 8 {
                fix = self.fix(raw.inverted);
            }
        }
        fix
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hamming_corrects_one_bit() {
        for v in 0..16u8 {
            for wrong in 0..8 {
                let w = encode(v) ^ 1 << wrong;
                let soft: Vec<f32> = (0..8)
                    .map(|j| if w >> (7 - j) & 1 == 1 { 1.0 } else { -1.0 })
                    .collect();
                assert_eq!(block(&soft, 1), (vec![v], 1));
            }
        }
    }
}
