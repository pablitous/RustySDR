//! Meteosis MTS01: 1200 bits por segundo. Cada trama es un texto, con los datos separados por comas, y un CRC.

use super::{Fix, Framer, Motion, Raw, Reader, bytes_msb, le};

const BAUD: f64 = 1_200.0;
const SYNC: u64 = 0xAAAA_B42B;
/// El texto empieza después de un byte de relleno.
const TEXT: usize = 128;

pub fn framer(rate: f64) -> Framer {
    Framer::new(rate, BAUD, (SYNC, 32), 640.0, 8 * (1 + TEXT + 2))
}

/// CRC-16 con el polinomio 0x8005, y el resultado con los bits al revés.
fn crc(data: &[u8]) -> u16 {
    let c = data.iter().fold(0xFFFFu16, |c, &b| {
        (0..8).fold(c ^ u16::from(b) << 8, |c, _| {
            if c >> 15 == 1 {
                c << 1 ^ 0x8005
            } else {
                c << 1
            }
        })
    });
    c.reverse_bits()
}

pub struct Mts01;

impl Mts01 {
    fn parse(f: &[u8]) -> Option<Fix> {
        let (text, check) = (f.get(1..1 + TEXT)?, f.get(1 + TEXT..3 + TEXT)?);
        if u32::from(crc(text)) != le(check) {
            return None;
        }
        let end = text.iter().position(|&c| c == 0).unwrap_or(TEXT);
        let text = std::str::from_utf8(&text[..end]).ok()?;
        let fields: Vec<&str> = text.split(',').map(str::trim).collect();
        let number = |i: usize| fields.get(i)?.parse::<f64>().ok();
        let serial = fields.first().filter(|s| !s.is_empty())?;
        // Temperatura: un termistor, en kilo-ohms.
        let temperature = number(11)
            .filter(|r| *r > 0.0)
            .map(|r| 1.0 / (1.0 / 273.15 + (r / 15.0).ln() / 3000.0) - 273.15)
            .filter(|t| (-120.0..60.0).contains(t));
        Some(Fix {
            kind: "MTS01".into(),
            serial: serial.chars().take(12).collect(),
            frame: number(2).map(|n| n as u32),
            lat: number(5)?,
            lon: number(6)?,
            alt: number(7)?,
            // La velocidad vertical no la manda.
            motion: number(9).zip(number(8)).map(|(speed, course)| Motion {
                speed,
                course,
                climb: None,
            }),
            temperature,
            battery: number(4).map(|mv| mv / 1000.0),
            ..Default::default()
        })
    }
}

impl Reader for Mts01 {
    fn read(&mut self, raw: &Raw) -> Option<Fix> {
        let bits: Vec<bool> = raw.symbols.iter().map(|s| *s > 0.0).collect();
        Self::parse(&bytes_msb(&bits))
    }
}
