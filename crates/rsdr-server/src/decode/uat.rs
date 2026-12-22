//! UAT (978 MHz): lo mismo que ADS-B para los aviones chicos en Estados Unidos. Los mensajes que trae
//! [`rsdr_dsp::uat`], interpretados: en uno solo viene todo.

use super::DigitalMode;
use super::adsb::{Planes, Track, bits};
use super::iq::{IqMode, Tuning};
use crate::dsp::DspOutput;
use num_complex::Complex32;
use rsdr_core::Text;
use rsdr_dsp::uat::{MIN_RATE, UatFrame};

pub const FREQ: u64 = 978_000_000;

pub struct Uat {
    demod: rsdr_dsp::uat::Uat,
    frames: Vec<UatFrame>,
    planes: Planes,
}

impl Uat {
    pub fn new(t: Tuning) -> Result<Self, Text> {
        if t.center.abs_diff(FREQ) > 200_000 {
            return Err(rsdr_core::text!(
                "UAT se transmite en 978 MHz: elegí un perfil con ese centro.",
                "UAT is transmitted on 978 MHz: choose a profile with that center."
            ));
        }
        if (t.rate as f64) < MIN_RATE {
            return Err(rsdr_core::text!(
                "UAT necesita un perfil con un ancho de banda de 2 MHz o más.",
                "UAT needs a profile with a bandwidth of 2 MHz or more."
            ));
        }
        Ok(Self {
            demod: rsdr_dsp::uat::Uat::new(t.rate as f64),
            frames: Vec::new(),
            planes: Planes::default(),
        })
    }
}

impl IqMode for Uat {
    fn process(&mut self, iq: &[Complex32], now: i64, out: &mut Vec<DspOutput>) {
        self.demod.process(iq, &mut self.frames);
        for f in self.frames.drain(..) {
            self.planes
                .take(bits(&f.bytes, 8, 24), f.level, now, |t| read(t, &f.bytes));
        }
        self.planes.report(DigitalMode::Uat, 1, now, out);
    }
}

fn read(t: &mut Track, b: &[u8]) {
    let kind = b[0] >> 3;
    if kind <= 10 {
        state(t, b);
    }
    if matches!(kind, 1 | 3) && b.len() >= 27 {
        identity(t, b);
    }
}

/// Posición, altura y velocidad.
fn state(t: &mut Track, b: &[u8]) {
    let (lat, lon) = (bits(b, 32, 23), bits(b, 55, 24));
    let accuracy = b[11] & 15;
    if accuracy != 0 || lat != 0 || lon != 0 {
        let degrees = |v: u32| f64::from(v) * 360.0 / f64::from(1 << 24);
        let wrap = |v: f64, top: f64| if v > top { v - 2.0 * top } else { v };
        let place = (wrap(degrees(lat), 90.0), wrap(degrees(lon), 180.0));
        if place.0.abs() <= 90.0 {
            t.position = Some(place);
        }
    }
    let altitude = bits(b, 80, 12) as i32;
    t.info.altitude_ft = (altitude != 0).then(|| (altitude - 1) * 25 - 1_000);
    let situation = b[12] >> 6;
    t.info.on_ground = situation == 2;
    let round = |v: f64| (v * 10.0).round() / 10.0;
    match situation {
        0 | 1 => {
            let unit = if situation == 1 { 4.0 } else { 1.0 };
            let part = |from| {
                let v = bits(b, from + 1, 10);
                let one = if bits(b, from, 1) == 1 { -unit } else { unit };
                (v != 0).then(|| f64::from(v - 1) * one)
            };
            if let (Some(north), Some(east)) = (part(99), part(110)) {
                t.info.speed_kn = Some(north.hypot(east).round());
                if (north, east) != (0.0, 0.0) {
                    t.info.course = Some(round(east.atan2(north).to_degrees().rem_euclid(360.0)));
                }
            }
            let climb = bits(b, 123, 9) as i32;
            if climb != 0 {
                let one = if bits(b, 122, 1) == 1 { -64 } else { 64 };
                t.info.climb_fpm = Some((climb - 1) * one);
            }
        }
        2 => {
            let speed = bits(b, 100, 10);
            t.info.speed_kn = (speed != 0).then(|| f64::from(speed - 1));
            t.info.climb_fpm = None;
            if bits(b, 110, 2) != 0 {
                t.info.course = Some(round(f64::from(bits(b, 112, 9)) * 360.0 / 512.0));
            }
        }
        _ => {}
    }
}

/// Categoría, y el vuelo o el código del transpondedor.
fn identity(t: &mut Track, b: &[u8]) {
    const LETTERS: &[u8; 40] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ  ..";
    let digits: Vec<usize> = b[17..23]
        .as_chunks::<2>()
        .0
        .iter()
        .flat_map(|w| {
            let v = usize::from(u16::from_be_bytes(*w));
            [v / 1600 % 40, v / 40 % 40, v % 40]
        })
        .collect();
    let class = digits[0];
    if (1..24).contains(&class) {
        t.info.category = Some(format!("{}{}", ['A', 'B', 'C'][class / 8], class % 8));
    }
    let name: String = digits[1..]
        .iter()
        .map(|&d| char::from(LETTERS[d]))
        .collect();
    let name = name.trim();
    if name.is_empty() {
        return;
    }
    if b[26] & 2 != 0 {
        t.info.flight = Some(name.into());
    } else {
        t.info.squawk = Some(name.into());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len() / 2)
            .map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap())
            .collect()
    }

    fn plane(hex_message: &str) -> Track {
        let mut t = Track::default();
        read(&mut t, &hex(hex_message));
        t
    }

    /// Del ejemplo que trae dump978, con lo que él lee.
    #[test]
    fn same_as_dump978() {
        let t = plane("00a66ef135445d525a0c0519119021204800");
        let (lat, lon) = t.position.unwrap();
        assert!((lat - 37.45338).abs() < 1e-5, "{lat}");
        assert!((lon + 122.09643).abs() < 1e-5, "{lon}");
        assert_eq!(t.info.altitude_ft, Some(1_000));
        // 99 nudos al sur y 65 al este, bajando.
        assert_eq!(
            (t.info.speed_kn, t.info.climb_fpm),
            (Some(118.0), Some(-192))
        );
        assert!((t.info.course.unwrap() - 146.7).abs() < 0.1);
    }

    #[test]
    fn follows_a_plane_over_the_air() {
        let tuning = Tuning {
            center: FREQ,
            rate: 2_400_000,
            offset: 0.0,
        };
        let mut u = Uat::new(tuning).unwrap();
        let mut x = vec![Complex32::default(); 500];
        x.extend(rsdr_dsp::uat::modulate(
            &hex("00a66ef135445d525a0c0519119021204800"),
            2.4e6,
            3_000.0,
        ));
        x.resize(x.len() + 3_000, Complex32::default());
        let mut out = Vec::new();
        u.process(&x, 1_000, &mut out);
        let [DspOutput::Decoded(d)] = &out[..] else {
            panic!("{}", out.len());
        };
        assert_eq!(d.callsign.as_deref(), Some("A66EF1"));
        assert_eq!((d.mode.as_str(), d.freq), ("uat", FREQ));
        assert!(d.lat.is_some());
    }

    /// `UAT_TXT`: mensajes como los escribe dump978.
    #[test]
    #[ignore = "necesita los mensajes"]
    fn sample_messages() {
        let text = std::fs::read_to_string(std::env::var("UAT_TXT").unwrap()).unwrap();
        for line in text.lines().filter_map(|l| l.strip_prefix('-')) {
            let t = plane(line.split(';').next().unwrap());
            println!("{:?} {:?}", t.position, t.info);
        }
    }
}
