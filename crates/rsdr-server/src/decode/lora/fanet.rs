//! FANET: parapentes, aladeltas y estaciones de viento.
//!
//! Formato: <https://github.com/3s1d/fanet-stm32/blob/master/Src/fanet/radio/protocol.md>.

use super::{Info, Place, clean, hex, le};

/// Un número con signo de `bits`, que se multiplica por `by` si el bit que sigue está en uno.
fn scaled(b: u8, bits: u32, by: f64) -> f64 {
    let v = i32::from(b) & ((1 << bits) - 1);
    let v = if v >> (bits - 1) & 1 == 1 {
        v - (1 << bits)
    } else {
        v
    };
    f64::from(v) * if b >> bits & 1 == 1 { by } else { 1.0 }
}

/// Velocidad: siete bits sin signo y el que dice si va por cinco.
fn speed(b: u8, unit: f64) -> f64 {
    f64::from(b & 0x7F) * unit * if b >> 7 == 1 { 5.0 } else { 1.0 }
}

fn place(b: &[u8]) -> Option<Place> {
    let v = |b: &[u8]| f64::from((le(b) << 8) as i32 >> 8);
    Place::new(v(b.get(..3)?) / 93_206.0, v(b.get(3..6)?) / 46_603.0)
}

fn heading(b: u8) -> f64 {
    (f64::from(b) * 360.0 / 256.0).round() % 360.0
}

fn address(b: &[u8]) -> String {
    format!("{:02X}:{:02X}{:02X}", b[0], b[2], b[1])
}

pub fn read(frame: &[u8]) -> Option<Info> {
    let (&[header, a, b, c], mut rest) = frame.split_first_chunk::<4>()?;
    let mut info = Info {
        net: "fanet",
        kind: "data",
        id: Some(address(&[a, b, c])),
        ..Default::default()
    };
    if header >> 7 == 1 {
        let (&more, r) = rest.split_first()?;
        rest = r;
        if more >> 5 & 1 == 1 {
            info.to = Some(address(rest.get(..3)?));
            rest = &rest[3..];
        }
        if more >> 4 & 1 == 1 {
            rest = rest.get(4..)?;
        }
    }
    // Los demás lo repiten con el aviso de reenviado.
    info.key = hex([&[header & 0x3F, a, b, c], rest].concat());
    match header & 0x3F {
        0 => info.kind = "ack",
        1 => {
            let d = rest.get(..11)?;
            let kind = u16::from_le_bytes([d[6], d[7]]);
            info.kind = "position";
            info.place = Some(place(d)?);
            info.role = Some(
                [
                    "other",
                    "paraglider",
                    "hangglider",
                    "balloon",
                    "glider",
                    "plane",
                    "helicopter",
                    "drone",
                ][usize::from(kind >> 12 & 7)],
            );
            info.altitude_m =
                Some(f64::from(kind & 0x7FF) * if kind >> 11 & 1 == 1 { 4.0 } else { 1.0 });
            info.speed_kmh = Some(speed(d[8], 0.5));
            info.climb_ms = Some(scaled(d[9], 7, 5.0) * 0.1);
            info.course = Some(heading(d[10]));
        }
        2 => {
            info.kind = "node";
            info.name = Some(clean(&String::from_utf8_lossy(rest))).filter(|s| !s.is_empty());
        }
        3 => {
            info.kind = "text";
            info.text = Some(clean(&String::from_utf8_lossy(rest.get(1..)?)));
        }
        4 => {
            let (&has, mut r) = rest.split_first()?;
            if has & 1 == 1 {
                r = r.get(1..)?;
            }
            info.kind = "weather";
            info.role = Some("station");
            info.place = place(r);
            let mut r = r.get(6..).unwrap_or_default();
            let mut next = |bit: u8, n: usize| {
                if has >> bit & 1 == 0 {
                    return None;
                }
                let (first, rest) = r.split_at_checked(n)?;
                r = rest;
                Some(first)
            };
            info.temperature_c = next(6, 1).map(|b| f64::from(b[0] as i8) / 2.0);
            if let Some(w) = next(5, 3) {
                info.wind_dir = Some(heading(w[0]));
                info.wind_kmh = Some(speed(w[1], 0.2));
                info.gust_kmh = Some(speed(w[2], 0.2));
            }
            info.humidity = next(4, 1).map(|b| f64::from(b[0]) * 0.4);
            info.pressure_hpa = next(3, 2).map(|b| f64::from(le(b)) / 10.0 + 430.0);
            info.battery = next(1, 1).map(|b| (f64::from(b[0] & 0xF) * 100.0 / 15.0).round());
        }
        7 => {
            info.kind = "position";
            info.place = Some(place(rest)?);
            info.role = Some(match rest.get(6)? >> 4 {
                1 => "walking",
                2 => "vehicle",
                3 => "bike",
                4 => "boat",
                8 => "ride",
                9 => "landed",
                12 => "technical",
                13 => "medical",
                14 | 15 => "distress",
                _ => "ground",
            });
        }
        5 => info.kind = "waypoint",
        8 | 10 => info.kind = "telemetry",
        9 => info.kind = "thermal",
        _ => return None,
    }
    Some(info)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(lat: f64, lon: f64) -> Vec<u8> {
        let b = |v: f64| (v.round() as i32).to_le_bytes()[..3].to_vec();
        [b(lat * 93_206.0), b(lon * 46_603.0)].concat()
    }

    #[test]
    fn reads_flights_and_wind() {
        let mut f = vec![0x41, 0x11, 0x34, 0x12];
        f.extend(at(-31.42, -64.51));
        // Parapente a 1800 m (450 × 4), 36 km/h, sube 2,5 m/s, hacia el este.
        f.extend((1u16 << 15 | 1 << 12 | 1 << 11 | 450).to_le_bytes());
        f.extend([72, 25, 64]);
        let i = read(&f).unwrap();
        assert_eq!(
            (i.kind, i.id.as_deref(), i.role),
            ("position", Some("11:1234"), Some("paraglider"))
        );
        assert!(
            (i.place.unwrap().lat + 31.42).abs() < 1e-4
                && (i.place.unwrap().lon + 64.51).abs() < 1e-4
        );
        assert_eq!(
            (i.altitude_m, i.speed_kmh, i.climb_ms, i.course),
            (Some(1800.0), Some(36.0), Some(2.5), Some(90.0))
        );

        let mut f = vec![0x04, 0x05, 1, 0, 0b0111_1010];
        f.extend(at(46.0, 7.0));
        f.extend([(-7i8) as u8, 128, 100, 0x80 | 30, 200, 0x7C, 0x15, 15]);
        let i = read(&f).unwrap();
        assert_eq!(
            (i.temperature_c, i.wind_dir, i.wind_kmh, i.gust_kmh),
            (Some(-3.5), Some(180.0), Some(20.0), Some(30.0))
        );
        assert_eq!(
            (i.humidity, i.pressure_hpa, i.battery),
            (Some(80.0), Some(980.0), Some(100.0))
        );

        let i = read(b"\x02\x07\x01\x00Juan").unwrap();
        assert_eq!((i.kind, i.name.as_deref()), ("node", Some("Juan")));
        assert!(read(&[1, 2, 3]).is_none() && read(&[1, 2, 3, 4, 5]).is_none());
    }
}
