//! Vaisala RS41: 4800 bits por segundo. Una trama por segundo, tapada con una secuencia fija y con
//! Reed-Solomon, que trae bloques de datos sueltos, cada uno con su CRC.
//!
//! Los sensores vienen sin calibrar. La calibración viaja de a 16 bytes por trama, en 51 partes: la
//! temperatura aparece a los pocos segundos, y la humedad, cuando están todas (menos de un minuto).

use super::{Fix, Framer, Motion, Raw, Reader, le};
use rsdr_dsp::rs;

const BAUD: f64 = 4_800.0;
const SYNC: u64 = 0b0000100001101101010100111000100001000100011010010100100000011111;
/// La trama normal y la que trae datos de otros instrumentos, con el sincronismo.
const SHORT: usize = 320;
const LONG: usize = 518;
const HEAD: usize = 8;
/// Bytes de control de cada una de las dos palabras de Reed-Solomon, y dónde empiezan los datos.
const CHECK: usize = 24;
const DATA: usize = HEAD + 2 * CHECK;

const MASK: [u8; 64] = [
    0x96, 0x83, 0x3E, 0x51, 0xB1, 0x49, 0x08, 0x98, 0x32, 0x05, 0x59, 0x0E, 0xF9, 0x44, 0xC6, 0x26,
    0x21, 0x60, 0xC2, 0xEA, 0x79, 0x5D, 0x6D, 0xA1, 0x54, 0x69, 0x47, 0x0C, 0xDC, 0xE8, 0x5C, 0xF1,
    0xF7, 0x76, 0x82, 0x7F, 0x07, 0x99, 0xA2, 0x2C, 0x93, 0x7C, 0x30, 0x63, 0xF5, 0x10, 0x2E, 0x61,
    0xD0, 0xBC, 0xB4, 0xB6, 0x06, 0xAA, 0xF4, 0x23, 0x78, 0x6E, 0x3B, 0xAE, 0xBF, 0x7B, 0x4C, 0xC1,
];

pub fn framer(rate: f64) -> Framer {
    Framer::new(rate, BAUD, (SYNC, 64), 1_800.0, 8 * (LONG - HEAD))
}

/// Partes de la calibración, de 16 bytes.
const PARTS: usize = 51;

struct Calibration {
    bytes: [u8; 16 * PARTS],
    have: [bool; PARTS],
}

impl Default for Calibration {
    fn default() -> Self {
        Self {
            bytes: [0; 16 * PARTS],
            have: [false; PARTS],
        }
    }
}

impl Calibration {
    /// `N` números desde un lugar, si ya llegaron.
    fn read<const N: usize>(&self, at: usize) -> Option<[f64; N]> {
        let end = at + 4 * N;
        if !self.have[at / 16..=(end - 1) / 16].iter().all(|h| *h) {
            return None;
        }
        Some(std::array::from_fn(|i| {
            f64::from(f32::from_bits(le(&self.bytes[at + 4 * i..][..4])))
        }))
    }

    /// Modelo: `RS41-SG`, `RS41-SGP`…
    fn model(&self) -> Option<String> {
        if !self.have[0x21] || !self.have[0x22] {
            return None;
        }
        let name = &self.bytes[0x218..0x222];
        let end = name.iter().position(|&c| c == 0).unwrap_or(name.len());
        let name = std::str::from_utf8(&name[..end]).ok()?.trim();
        (name.starts_with("RS41") && name.bytes().all(|c| c.is_ascii_graphic()))
            .then(|| name.to_string())
    }
}

/// Medida de un sensor entre sus dos referencias.
type Measure = [f64; 3];

/// Temperatura de un sensor de platino. `at`: dónde está su calibración.
fn temperature(cal: &Calibration, m: Measure, at: usize) -> Option<f64> {
    let [r1, r2] = cal.read::<2>(61)?;
    let [p0, p1, p2, c0, c1, c2] = cal.read::<6>(at)?;
    let [f, f1, f2] = m;
    if f1 == f2 {
        return None;
    }
    let gain = (f2 - f1) / (r2 - r1);
    let offset = (f1 * r2 - f2 * r1) / (f2 - f1);
    let r = (f / gain - offset) * c0;
    let t = (p0 + p1 * r + p2 * r * r + c1) * (1.0 + c2);
    (-120.0..80.0).contains(&t).then_some(t)
}

/// Presión de vapor de saturación, según Hyland y Wexler.
fn saturation(celsius: f64) -> f64 {
    let t = celsius + 273.15;
    (-5800.2206 / t + 1.3914993 + 6.5459673 * t.ln() - 4.8640239e-2 * t + 4.1764768e-5 * t * t
        - 1.4452093e-8 * t * t * t)
        .exp()
}

/// Presión (hPa) que corresponde a una altura en la atmósfera estándar.
fn standard_pressure(h: f64) -> f64 {
    const K: f64 = 9.80665 * 0.0289644 / 8.31446;
    let (p, t, lapse, base) = match h {
        _ if h > 32_000.0 => (8.6802, 228.65, 0.0028, 32_000.0),
        _ if h > 20_000.0 => (54.7489, 216.65, 0.001, 20_000.0),
        _ if h > 11_000.0 => (226.321, 216.65, 0.0, 11_000.0),
        _ => (1013.25, 288.15, -0.0065, 0.0),
    };
    if lapse == 0.0 {
        p * (-K * (h - base) / t).exp()
    } else {
        p * (1.0 + lapse * (h - base) / t).powf(-K / lapse)
    }
}

/// Humedad relativa, con la temperatura del aire, la del sensor y la presión (hPa).
fn humidity(cal: &Calibration, m: Measure, air: f64, sensor: f64, pressure: f64) -> Option<f64> {
    let [c1, c2] = cal.read::<2>(69)?;
    let [h0, h1] = cal.read::<2>(117)?;
    let matrix = cal.read::<42>(125)?;
    let by_pressure = cal.read::<3>(678)?;
    let by_heat = cal.read::<12>(698)?;
    let [f, f1, f2] = m;
    if f1 == f2 {
        return None;
    }
    let capacity = c1 + (c2 - c1) * (f - f1) / (f2 - f1);
    let mut cp = (capacity / h0 - 1.0) * h1;
    let t = (sensor - 20.0) / 180.0;
    let p = pressure / 1000.0;
    let mut power = 1.0;
    let mut correction = 0.0;
    for j in 0..3 {
        let b = by_pressure[j];
        let bp = b * (p / (1.0 + b * p) - power / (1.0 + b));
        power *= cp;
        let bt: f64 = (0..4).map(|k| by_heat[4 * j + k] * t.powi(k as i32)).sum();
        correction += bp * bt;
    }
    cp -= correction;
    let rh: f64 = (0..7)
        .flat_map(|j| (0..6).map(move |k| (j, k)))
        .map(|(j, k)| cp.powi(j) * t.powi(k) * matrix[(6 * j + k) as usize])
        .sum();
    let rh = rh * saturation(sensor) / saturation(air);
    rh.is_finite().then(|| rh.clamp(0.0, 100.0))
}

/// Posición y velocidad desde el centro de la Tierra → latitud, longitud, altura y movimiento.
fn geodetic(x: [f64; 3], v: [f64; 3]) -> (f64, f64, f64, Motion) {
    const A: f64 = 6_378_137.0;
    const B: f64 = 6_356_752.314_245_18;
    let e2 = 1.0 - B * B / (A * A);
    let lon = x[1].atan2(x[0]);
    let p = x[0].hypot(x[1]);
    let t = (x[2] * A).atan2(p * B);
    let lat =
        (x[2] + (A * A / (B * B) - 1.0) * B * t.sin().powi(3)).atan2(p - e2 * A * t.cos().powi(3));
    let r = A / (1.0 - e2 * lat.sin().powi(2)).sqrt();
    let alt = p / lat.cos() - r;
    let ((sa, ca), (so, co)) = (lat.sin_cos(), lon.sin_cos());
    let north = -v[0] * sa * co - v[1] * sa * so + v[2] * ca;
    let east = -v[0] * so + v[1] * co;
    let up = v[0] * ca * co + v[1] * ca * so + v[2] * sa;
    (
        lat.to_degrees(),
        lon.to_degrees(),
        alt,
        Motion::new(east, north, up),
    )
}

fn crc(data: &[u8]) -> u16 {
    data.iter().fold(0xFFFF, |c, &b| {
        (0..8).fold(c ^ u16::from(b) << 8, |c, _| {
            if c & 0x8000 != 0 {
                c << 1 ^ 0x1021
            } else {
                c << 1
            }
        })
    })
}

/// Corrige las dos palabras de Reed-Solomon, que van intercaladas. El largo lo dice el primer byte de los datos.
fn correct(frame: &mut [u8]) -> Option<usize> {
    let len = match (frame[DATA] ^ 0x0F).count_ones() {
        0..4 => SHORT,
        _ => LONG,
    };
    let size = (len - DATA) / 2;
    for word in 0..2 {
        // El primer byte es el término de menor grado.
        let mut block = [0; rs::N];
        for i in 0..CHECK {
            block[rs::N - 1 - i] = frame[HEAD + word * CHECK + i];
        }
        for i in 0..size {
            block[rs::N - 1 - CHECK - i] = frame[DATA + 2 * i + word];
        }
        rs::VAISALA.correct(&mut block, CHECK, 0)?;
        // Un error corregido donde no hay nada: era otra cosa.
        if block[..rs::N - CHECK - size].iter().any(|&b| b != 0) {
            return None;
        }
        for i in 0..size {
            frame[DATA + 2 * i + word] = block[rs::N - 1 - CHECK - i];
        }
    }
    Some(len)
}

/// Los bloques de la trama con el CRC bien: tipo y datos. Si no se pudo corregir, se buscan igual.
fn blocks(frame: &[u8]) -> Vec<(u8, &[u8])> {
    let mut list = Vec::new();
    let mut at = DATA + 1;
    while let Some(&[kind, len]) = frame.get(at..at + 2) {
        let end = at + 2 + usize::from(len);
        let Some(check) = frame.get(end..end + 2) else {
            break;
        };
        let data = &frame[at + 2..end];
        if u32::from(crc(data)) == le(check) {
            list.push((kind, data));
        } else if list.is_empty() {
            break;
        }
        at = end + 2;
    }
    list
}

#[derive(Default)]
pub struct Rs41 {
    serial: String,
    cal: Calibration,
}

impl Rs41 {
    /// `frame`: la trama completa, ya sin la máscara.
    fn parse(&mut self, frame: &mut [u8]) -> Option<Fix> {
        let len = correct(frame).unwrap_or(SHORT);
        let blocks = blocks(&frame[..len]);
        let find = |k: u8| blocks.iter().find(|b| b.0 == k).map(|b| b.1);
        // Número de trama, de serie, batería y una parte de la calibración.
        let status = find(0x79).filter(|b| b.len() >= 40)?;
        let serial = std::str::from_utf8(&status[2..10]).ok()?.trim();
        if serial.len() < 6 || !serial.bytes().all(|c| c.is_ascii_alphanumeric()) {
            return None;
        }
        if serial != self.serial {
            self.serial = serial.to_string();
            self.cal = Calibration::default();
        }
        let part = usize::from(status[23]);
        if part < PARTS {
            self.cal.bytes[16 * part..][..16].copy_from_slice(&status[24..40]);
            self.cal.have[part] = true;
        }
        // Posición: el bloque de siempre, o el de los modelos nuevos.
        let place = find(0x7B)
            .or_else(|| find(0x82))
            .filter(|b| b.len() >= 18)?;
        let x = std::array::from_fn(|i| f64::from(le(&place[4 * i..][..4]) as i32) / 100.0);
        let v = std::array::from_fn(|i| f64::from(le(&place[12 + 2 * i..][..2]) as i16) / 100.0);
        if x.iter().all(|v| *v == 0.0) {
            return None;
        }
        let (lat, lon, alt, motion) = geodetic(x, v);
        // Sensores: aire, humedad y temperatura del sensor de humedad.
        let sensors = find(0x7A).or_else(|| find(0x7F)).filter(|b| b.len() >= 27);
        let measure = |i: usize| -> Option<Measure> {
            let b = &sensors?[9 * i..][..9];
            Some(std::array::from_fn(|k| f64::from(le(&b[3 * k..][..3]))))
        };
        let air = measure(0).and_then(|m| temperature(&self.cal, m, 77));
        let sensor = measure(2).and_then(|m| temperature(&self.cal, m, 293));
        let humidity = measure(1)
            .zip(air)
            .zip(sensor)
            .and_then(|((m, air), sensor)| {
                humidity(&self.cal, m, air, sensor, standard_pressure(alt))
            });
        Some(Fix {
            kind: self.cal.model().unwrap_or_else(|| "RS41".into()),
            serial: self.serial.clone(),
            frame: Some(le(&status[..2])),
            lat,
            lon,
            alt,
            motion: Some(motion),
            temperature: air,
            humidity,
            pressure: None,
            battery: Some(f64::from(status[10]) / 10.0),
            satellites: find(0x7B).and_then(|b| b.get(18)).map(|&n| u32::from(n)),
        })
    }
}

impl Reader for Rs41 {
    fn read(&mut self, raw: &Raw) -> Option<Fix> {
        let mut frame = vec![0u8; HEAD];
        frame.extend(raw.symbols.as_chunks::<8>().0.iter().map(|c| {
            // El primer bit es el menos importante.
            c.iter().rev().fold(0u8, |v, &s| v << 1 | u8::from(s > 0.0))
        }));
        for (i, b) in frame.iter_mut().enumerate().skip(HEAD) {
            *b ^= MASK[i % 64];
        }
        self.parse(&mut frame)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn position_from_the_center_of_the_earth() {
        // Ezeiza, a 1000 m, yendo hacia el este a 10 m/s y subiendo a 5.
        let (lat, lon) = (-34.8222f64.to_radians(), -58.5358f64.to_radians());
        let (a, b) = (6_378_137.0f64, 6_356_752.314_245_18f64);
        let e2 = 1.0 - b * b / (a * a);
        let n = a / (1.0 - e2 * lat.sin().powi(2)).sqrt();
        let x = [
            (n + 1000.0) * lat.cos() * lon.cos(),
            (n + 1000.0) * lat.cos() * lon.sin(),
            (n * (1.0 - e2) + 1000.0) * lat.sin(),
        ];
        let up = [lat.cos() * lon.cos(), lat.cos() * lon.sin(), lat.sin()];
        let east = [-lon.sin(), lon.cos(), 0.0];
        let v = std::array::from_fn(|i| 5.0 * up[i] + 10.0 * east[i]);
        let (la, lo, alt, m) = geodetic(x, v);
        assert!((la + 34.8222).abs() < 1e-7 && (lo + 58.5358).abs() < 1e-7);
        assert!((alt - 1000.0).abs() < 0.01, "{alt}");
        assert!((m.speed - 10.0).abs() < 1e-6 && (m.course - 90.0).abs() < 1e-4);
        assert!((m.climb.unwrap() - 5.0).abs() < 1e-6);
    }

    #[test]
    fn standard_atmosphere() {
        for (h, p) in [
            (0.0, 1013.25),
            (5_500.0, 505.1),
            (15_000.0, 120.4),
            (30_000.0, 11.7),
        ] {
            assert!((standard_pressure(h) / p - 1.0).abs() < 0.01, "{h}");
        }
    }

    /// Una trama: la sonda S1234567 a 34° sur.
    fn frame() -> Vec<u8> {
        let mut f = vec![0u8; LONG];
        f[DATA] = 0x0F;
        let mut at = DATA + 1;
        let mut add = |f: &mut Vec<u8>, kind: u8, data: &[u8]| {
            f[at] = kind;
            f[at + 1] = data.len() as u8;
            f[at + 2..][..data.len()].copy_from_slice(data);
            let c = crc(data).to_le_bytes();
            f[at + 2 + data.len()..][..2].copy_from_slice(&c);
            at += data.len() + 4;
        };
        let mut status = [0u8; 40];
        status[0] = 77;
        status[2..10].copy_from_slice(b"S1234567");
        status[10] = 29;
        add(&mut f, 0x79, &status);
        let mut place = [0u8; 21];
        for (i, v) in [276_100_000i32, -451_200_000, -355_200_000]
            .iter()
            .enumerate()
        {
            place[4 * i..][..4].copy_from_slice(&v.to_le_bytes());
        }
        place[18] = 9;
        add(&mut f, 0x7B, &place);
        for word in 0..2 {
            let mut block = [0; rs::N];
            for i in 0..132 {
                block[rs::N - 1 - CHECK - i] = f[DATA + 2 * i + word];
            }
            rs::VAISALA.encode(&mut block, CHECK);
            for i in 0..CHECK {
                f[HEAD + word * CHECK + i] = block[rs::N - 1 - i];
            }
        }
        f
    }

    /// Con hasta 12 bytes mal en cada palabra.
    #[test]
    fn corrects_a_damaged_frame() {
        let mut f = frame();
        let clean = Rs41::default().parse(&mut f.clone()).unwrap();
        assert_eq!((clean.serial.as_str(), clean.frame), ("S1234567", Some(77)));
        assert_eq!((clean.battery, clean.satellites), (Some(2.9), Some(9)));
        assert!((clean.lat + 34.0).abs() < 1.0, "{clean:?}");
        for i in 0..24 {
            f[DATA + 1 + 11 * i] ^= 0x5A;
        }
        assert_eq!(Rs41::default().parse(&mut f).unwrap(), clean);
    }

    /// La señal entera, corrida 1,5 kHz y con ruido, por todo el receptor.
    #[test]
    fn receives_a_signal() {
        let (rate, sps) = (96_000.0f64, 20);
        let mut bits: Vec<bool> = (0..64).map(|i| SYNC >> (63 - i) & 1 == 1).collect();
        for (i, b) in frame().iter().enumerate().skip(HEAD) {
            bits.extend((0..8).map(|k| (b ^ MASK[i % 64]) >> k & 1 == 1));
        }
        let mut hz = vec![0.0f64; 3_000];
        hz.extend(
            bits.iter()
                .flat_map(|b| [if *b { 2_400.0 } else { -2_400.0 }; 20]),
        );
        hz.resize(hz.len() + 9_600, 0.0);
        let mut next = crate::decode::text::testing::noise(0.1);
        let mut phase = 0.0;
        let iq: Vec<_> = hz
            .windows(sps / 2)
            .map(|w| {
                phase += (w.iter().sum::<f64>() / w.len() as f64 + 1_500.0) / rate
                    * std::f64::consts::TAU;
                num_complex::Complex32::from_polar(1.0, phase as f32)
                    + num_complex::Complex32::new(next(), next())
            })
            .collect();
        let got = crate::decode::sonde::testing::receive(&iq, rate as u64);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].callsign.as_deref(), Some("S1234567"));
        assert!(got[0].freq.abs_diff(402_501_500) <= 500, "{}", got[0].freq);
        assert!((got[0].lat.unwrap() + 34.0).abs() < 1.0);
    }
}
