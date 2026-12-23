//! Meteomodem M10 y M20: 4800 bits por segundo, cada uno en dos símbolos (Manchester), y diferencial. El
//! primer byte es el largo, el segundo el modelo, y termina con una suma de control propia.

use super::{Fix, Framer, Motion, Raw, Reader, be, bytes_msb, le};

/// La M20 va a 9600 símbolos por segundo y la M10 a 9616: el seguimiento del reloj compensa la diferencia.
const BAUD: f64 = 9_606.0;
const SYNC: u64 = 0b1001_1001_1001_1001_0100_1100_1001_1001;
/// La trama más larga, con datos de otros instrumentos.
const LONG: usize = 0x80;

pub fn framer(rate: f64) -> Framer {
    Framer::new(rate, BAUD, (SYNC, 32), 4_500.0, 16 * LONG)
}

/// Suma de control de los dos modelos.
fn check(data: &[u8]) -> u16 {
    data.iter().fold(0, |c, &b| {
        let b = b.rotate_right(1);
        let b = b ^ b >> 2;
        let bit = |i: u16| (c >> i & 1) as u8;
        let t =
            (c & 0x3F) as u8 | (bit(0) ^ bit(2) ^ bit(4)) << 6 | (bit(1) ^ bit(3) ^ bit(5)) << 7;
        let s = (c >> 7) as u8;
        (c & 0xFF) << 8 | u16::from(b ^ t ^ s ^ s >> 2)
    })
}

/// Lectura de un divisor resistivo: cuánto más es la tensión total que la medida.
fn ratio(adc: u32) -> f64 {
    (4095.0 - f64::from(adc)) / f64::from(adc)
}

/// Temperatura del aire, con el termistor en una de tres escalas.
fn air(scale: usize, adc: u32) -> Option<f64> {
    let series = *[12.1e3, 36.5e3, 475.0e3].get(scale)?;
    let parallel = [f64::INFINITY, 330.0e3, 2_000.0e3][scale];
    if adc == 0 {
        return None;
    }
    let l = (series / (ratio(adc) - series / parallel)).ln();
    let t = 1.0
        / (1.07303516e-3 + 2.41296733e-4 * l + 2.26744154e-6 * l * l + 6.52855181e-8 * l * l * l)
        - 273.15;
    (-120.0..60.0).contains(&t).then_some(t)
}

/// Humedad de la M10: un capacitor comparado con una referencia de 55 %.
fn humidity_m10(f: &[u8], air: f64) -> Option<f64> {
    let reference = le(&f[0x32..0x35]);
    if reference == 0 {
        return None;
    }
    let mut rh = (f64::from(le(&f[0x35..0x38])) / f64::from(reference) - 0.8955) / 0.002;
    if air < 0.0 {
        rh -= air / 5.5;
    }
    if air < -30.0 {
        rh *= 1.0 + (-30.0 - air) / 75.0;
    }
    Some(rh.clamp(0.0, 100.0))
}

/// Humedad de la M20, con la calibración que transmite y la temperatura del sensor.
fn humidity_m20(f: &[u8]) -> Option<f64> {
    let (value, adc) = (le(&f[2..4]), le(&f[6..8]));
    if value >= 48_000 || adc == 0 || adc >= 4095 {
        return None;
    }
    let r = 22.1e3 / ratio(adc);
    let sensor = 1.0 / (1.0 / 298.15 + (r / 2.2e3).ln() / 3650.0) - 273.15;
    let scale = 6.4e8 / (f64::from(le(&f[0x2F..0x31])) + 80_000.0);
    let x = 4.16e9 / ((f64::from(value) + 80_000.0) * scale * (1.0 - 5.8e-4 * (sensor - 25.0)));
    let rh = 10.087 * x * x * x - 211.62 * x * x + 1388.2 * x - 2797.0;
    (-20.0..120.0).contains(&rh).then(|| rh.clamp(0.0, 100.0))
}

pub struct M10;

impl M10 {
    fn parse(f: &[u8]) -> Option<Fix> {
        let len = usize::from(*f.first()?);
        if !(0x43..LONG).contains(&len) || f.len() <= len {
            return None;
        }
        if check(&f[..len - 1]) != u16::from_be_bytes([f[len - 1], f[len]]) {
            return None;
        }
        match f[1] {
            0x20 => Some(Self::m20(f, len)),
            0x9F | 0x8F if len >= 0x64 && f[2] == 0x20 => Some(Self::m10(f)),
            0xAF if len >= 0x64 => Some(Self::m10_plus(f)),
            _ => None,
        }
    }

    fn m20(f: &[u8], len: usize) -> Fix {
        let at = |i: usize, n: usize| be(&f[i..i + n]) as f64;
        let id = le(&f[0x12..0x15]);
        let ym = id & 0x7F;
        let serial = format!(
            "{}{:02}-{}-{}{:04}",
            ym / 12,
            ym % 12 + 1,
            (id >> 7 & 7) + 1,
            id >> 23 & 1,
            id >> 10 & 0x1FFF
        );
        // La escala del termistor va en los bits de arriba.
        let raw = le(&f[4..6]);
        let (scale, adc) = match raw {
            0..4096 => (0, raw),
            4096..8192 => (1, raw - 4096),
            _ => (2, raw - 8192),
        };
        // La parte más fina de la presión solo la mandan las versiones nuevas.
        let version = f[(len - 2).min(0x43)];
        let fine = if (0x07..=0x20).contains(&version) {
            f[0x16]
        } else {
            0
        };
        let pressure = f64::from(le(&f[0x24..0x26]) << 8 | u32::from(fine)) / 4096.0;
        Fix {
            kind: "M20".into(),
            serial,
            frame: Some(u32::from(f[0x15])),
            lat: at(0x1C, 4) / 1e6,
            lon: at(0x20, 4) / 1e6,
            alt: at(0x08, 3) / 100.0,
            motion: Some(Motion::new(
                at(0x0B, 2) / 100.0,
                at(0x0D, 2) / 100.0,
                at(0x18, 2) / 100.0,
            )),
            temperature: air(scale, adc),
            humidity: humidity_m20(f),
            pressure: (0.5..1_100.0).contains(&pressure).then_some(pressure),
            battery: Some(f64::from(f[0x26]) * 3.3 / 255.0),
            satellites: None,
        }
    }

    /// Lo que comparten las M10, con cualquier GPS.
    fn m10_common(f: &[u8]) -> Fix {
        let s = &f[0x5D..0x62];
        let last = le(&s[3..5]);
        let temperature = le(&f[0x3F..0x41])
            .checked_sub(0xA000)
            .and_then(|adc| air(usize::from(f[0x3E]), adc));
        Fix {
            kind: "M10".into(),
            serial: format!(
                "{:X}{:02}-{:X}-{}{:04}",
                s[2] >> 4,
                s[2] & 0xF,
                s[0] & 0xF,
                last >> 13 & 7,
                last & 0x1FFF
            ),
            frame: Some(u32::from(f[0x62])),
            temperature,
            humidity: temperature.and_then(|t| humidity_m10(f, t)),
            battery: Some(2.709 * f64::from(le(&f[0x45..0x47])) * 2.5 / 1023.0),
            ..Default::default()
        }
    }

    fn m10(f: &[u8]) -> Fix {
        let at = |i: usize, n: usize| be(&f[i..i + n]) as f64;
        const TURN: f64 = 360.0 / 4_294_967_296.0;
        Fix {
            lat: at(0x0E, 4) * TURN,
            lon: at(0x12, 4) * TURN,
            alt: at(0x16, 4) / 1000.0,
            motion: Some(Motion::new(
                at(0x04, 2) / 200.0,
                at(0x06, 2) / 200.0,
                at(0x08, 2) / 200.0,
            )),
            satellites: Some(u32::from(f[0x1E])),
            ..Self::m10_common(f)
        }
    }

    fn m10_plus(f: &[u8]) -> Fix {
        let at = |i: usize, n: usize| be(&f[i..i + n]) as f64;
        Fix {
            kind: "M10+".into(),
            lat: at(0x04, 4) / 1e6,
            lon: at(0x08, 4) / 1e6,
            alt: at(0x0C, 3) / 100.0,
            motion: Some(Motion::new(
                at(0x0F, 2) / 100.0,
                at(0x11, 2) / 100.0,
                at(0x13, 2) / 100.0,
            )),
            ..Self::m10_common(f)
        }
    }
}

impl Reader for M10 {
    fn read(&mut self, raw: &Raw) -> Option<Fix> {
        let mut before = None;
        let bits: Vec<bool> = raw
            .symbols
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| {
                let bit = c[1] >= c[0];
                // El primero, que no tiene con qué compararse, es siempre 0.
                let same = before.is_some_and(|b| b == bit);
                before = Some(bit);
                same
            })
            .collect();
        Self::parse(&bytes_msb(&bits))
    }
}
