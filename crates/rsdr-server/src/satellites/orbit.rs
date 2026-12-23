//! Dónde está un satélite y cuándo pasa, a partir de sus elementos orbitales (TLE).

use serde::Serialize;

const C_KM_S: f64 = 299_792.458;
/// Rotación de la Tierra (rad/s).
const SPIN: f64 = 7.292_115_146_7e-5;
/// Elipsoide WGS84 (km).
const RADIUS: f64 = 6378.137;
const E2: f64 = 6.694_379_990_141e-3;
const MINUTE_MS: i64 = 60_000;

type Vec3 = [f64; 3];

fn dot(a: Vec3, b: Vec3) -> f64 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

pub struct Orbit {
    constants: sgp4::Constants,
    /// Época de los elementos: ms desde 1970, y años julianos desde 2000.
    epoch_ms: i64,
    epoch_years: f64,
}

/// El lugar desde donde se mira.
#[derive(Clone, Copy, Debug)]
pub struct Observer {
    lat: f64,
    lon: f64,
    at: Vec3,
}

/// Cómo se lo ve.
#[derive(Clone, Copy, Debug)]
pub struct Look {
    /// Grados desde el norte hacia el este, y sobre el horizonte.
    pub azimuth: f64,
    pub elevation: f64,
    pub range_km: f64,
    /// Velocidad con la que se aleja (km/s).
    pub rate: f64,
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct Place {
    pub lat: f64,
    pub lon: f64,
    pub alt_km: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Span {
    pub start: i64,
    pub peak: i64,
    pub end: i64,
    pub max_elevation: f64,
}

impl Observer {
    pub fn new(lat: f64, lon: f64, altitude_m: f64) -> Self {
        let (lat, lon) = (lat.to_radians(), lon.to_radians());
        let n = RADIUS / (1.0 - E2 * lat.sin().powi(2)).sqrt();
        let h = altitude_m / 1000.0;
        Self {
            lat,
            lon,
            at: [
                (n + h) * lat.cos() * lon.cos(),
                (n + h) * lat.cos() * lon.sin(),
                (n * (1.0 - E2) + h) * lat.sin(),
            ],
        }
    }
}

impl Look {
    /// Corrimiento de una frecuencia por la velocidad (Hz).
    pub fn doppler(&self, freq: f64) -> f64 {
        -self.rate / C_KM_S * freq
    }
}

impl Orbit {
    pub fn parse(line1: &str, line2: &str) -> Option<Self> {
        let e = sgp4::Elements::from_tle(None, line1.as_bytes(), line2.as_bytes()).ok()?;
        Some(Self {
            constants: sgp4::Constants::from_elements(&e).ok()?,
            epoch_ms: e.datetime.and_utc().timestamp_millis(),
            epoch_years: e.epoch(),
        })
    }

    pub fn epoch_ms(&self) -> i64 {
        self.epoch_ms
    }

    /// Posición (km) y velocidad (km/s) respecto de la superficie, que gira.
    fn fixed(&self, time: i64) -> Option<(Vec3, Vec3)> {
        let minutes = (time - self.epoch_ms) as f64 / MINUTE_MS as f64;
        let p = self
            .constants
            .propagate(sgp4::MinutesSinceEpoch(minutes))
            .ok()?;
        let years = self.epoch_years + minutes / (365.25 * 24.0 * 60.0);
        let (sin, cos) = sgp4::iau_epoch_to_sidereal_time(years).sin_cos();
        let turn = |v: Vec3| [cos * v[0] + sin * v[1], -sin * v[0] + cos * v[1], v[2]];
        let (r, v) = (turn(p.position), turn(p.velocity));
        Some((r, [v[0] + SPIN * r[1], v[1] - SPIN * r[0], v[2]]))
    }

    pub fn look(&self, from: &Observer, time: i64) -> Option<Look> {
        let (r, v) = self.fixed(time)?;
        let d = [r[0] - from.at[0], r[1] - from.at[1], r[2] - from.at[2]];
        let range = dot(d, d).sqrt();
        let (slat, clat) = from.lat.sin_cos();
        let (slon, clon) = from.lon.sin_cos();
        let east = dot(d, [-slon, clon, 0.0]);
        let north = dot(d, [-slat * clon, -slat * slon, clat]);
        let up = dot(d, [clat * clon, clat * slon, slat]);
        Some(Look {
            azimuth: east.atan2(north).to_degrees().rem_euclid(360.0),
            elevation: (up / range).asin().to_degrees(),
            range_km: range,
            rate: dot(d, v) / range,
        })
    }

    /// Sobre qué punto de la Tierra está.
    pub fn place(&self, time: i64) -> Option<Place> {
        let (r, _) = self.fixed(time)?;
        let flat = r[0].hypot(r[1]);
        let mut lat = r[2].atan2(flat);
        let mut n = RADIUS;
        for _ in 0..5 {
            n = RADIUS / (1.0 - E2 * lat.sin().powi(2)).sqrt();
            lat = (r[2] + n * E2 * lat.sin()).atan2(flat);
        }
        // Cerca de los polos el coseno no sirve para dividir.
        let alt_km = if lat.abs() < 1.4 {
            flat / lat.cos() - n
        } else {
            r[2] / lat.sin() - n * (1.0 - E2)
        };
        Some(Place {
            lat: lat.to_degrees(),
            lon: r[1].atan2(r[0]).to_degrees(),
            alt_km,
        })
    }

    /// Los pases que terminan después de `from` y empiezan antes de `to`.
    pub fn passes(&self, observer: &Observer, from: i64, to: i64) -> Vec<Span> {
        const STEP: i64 = MINUTE_MS / 2;
        /// Más que esto no es un pase: el satélite está quieto en el cielo.
        const LONGEST: i64 = 30 * MINUTE_MS;
        let height = |t: i64| self.look(observer, t).map(|l| l.elevation);
        // El segundo en que cruza el horizonte, entre `a` y `b`.
        let cross = |mut a: i64, mut b: i64| {
            let rising = height(b).is_some_and(|e| e > 0.0);
            while b - a > 1000 {
                let mid = (a + b) / 2;
                if height(mid).is_some_and(|e| e > 0.0) == rising {
                    b = mid;
                } else {
                    a = mid;
                }
            }
            b
        };
        let mut found = Vec::new();
        let mut start = None;
        let mut before = None;
        let mut t = from - LONGEST;
        while t < to || start.is_some() {
            let up = height(t).is_some_and(|e| e > 0.0);
            match (before, up, start) {
                (Some(false), true, _) => start = Some(cross(t - STEP, t)),
                (Some(true), false, Some(s)) => {
                    start = None;
                    let end = cross(t - STEP, t);
                    if end > from {
                        let top = (s..=end)
                            .step_by(1000)
                            .filter_map(|t| Some((t, height(t)?)))
                            .max_by(|a, b| a.1.total_cmp(&b.1));
                        found.extend(top.map(|(peak, max_elevation)| Span {
                            start: s,
                            peak,
                            end,
                            max_elevation,
                        }));
                    }
                }
                (_, true, Some(s)) if t - s > LONGEST => break,
                _ => {}
            }
            before = Some(up);
            t += STEP;
        }
        found
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub const ISS: [&str; 2] = [
        "1 25544U 98067A   26356.67228132  .00006196  00000+0  11660-3 0  9991",
        "2 25544  51.6323  87.1955 0006754 156.1230 204.0073 15.49958205600973",
    ];
    pub const METEOR: [&str; 2] = [
        "1 57166U 23091A   26356.61136359 -.00000022  00000+0  91140-5 0  9990",
        "2 57166  98.5843  47.4805 0003693 359.1168   1.0004 14.24058851181335",
    ];
    /// 23 de diciembre de 2026, 00:00.
    pub const T0: i64 = 1_797_984_000_000;
    // Calculado con Skyfield 1.x (Python): horas, azimut, elevación, distancia, velocidad, y punto sobre
    // la Tierra. En los pases: segundos desde T0 y elevación máxima.
    const ISS_LOOKS: [[f64; 8]; 5] = [
        [
            0.0000, 61.3070, -42.8071, 9248.2326, 4.9523, 23.0704, 13.6111, 420.2188,
        ],
        [
            3.5000, 67.5642, -72.2194, 12563.1805, 1.5948, 40.5672, 78.2776, 416.5503,
        ],
        [
            7.2500, 205.1328, -41.1617, 9041.3297, -2.2006, -51.2940, 164.2184, 436.5799,
        ],
        [
            12.1000, 203.8107, -55.9359, 11089.2281, 1.7090, -26.9009, 145.9814, 429.0659,
        ],
        [
            20.0000, 99.5063, -52.1142, 10593.4618, 3.9896, 2.2203, 50.8163, 421.5208,
        ],
    ];
    const ISS_PASSES: [(i64, i64, f64); 7] = [
        (4051, 4714, 81.92),
        (9919, 10395, 7.49),
        (58313, 58880, 14.85),
        (64060, 64710, 42.23),
        (69979, 70487, 8.60),
        (75942, 76323, 3.76),
        (81775, 82288, 8.73),
    ];
    const METEOR_LOOKS: [[f64; 8]; 5] = [
        [
            0.0000, 197.2816, -64.5990, 12428.1161, -2.5246, -11.4177, 134.5705, 819.3524,
        ],
        [
            3.5000, 146.3305, -44.9760, 10136.9605, -4.3680, -38.3042, 76.9954, 828.2196,
        ],
        [
            7.2500, 216.8113, -20.9612, 6349.3867, 3.0627, -59.9506, -137.4003, 833.3503,
        ],
        [
            12.1000, 187.2783, -9.3915, 4571.2304, 6.4478, -72.4862, -73.6105, 838.9237,
        ],
        [
            20.0000, 299.5971, -56.1693, 11535.4322, -0.6565, 38.4161, -156.8603, 819.1878,
        ],
    ];
    const METEOR_PASSES: [(i64, i64, f64); 5] = [
        (1842, 2721, 32.68),
        (7844, 8690, 26.66),
        (36876, 37170, 1.43),
        (42489, 43374, 37.32),
        (48509, 49350, 23.10),
    ];

    #[test]
    fn matches_skyfield() {
        let here = Observer::new(-34.6, -58.4, 25.0);
        for ([a, b], looks, passes) in [
            (ISS, ISS_LOOKS, &ISS_PASSES[..]),
            (METEOR, METEOR_LOOKS, &METEOR_PASSES[..]),
        ] {
            let o = Orbit::parse(a, b).unwrap();
            for [hours, az, el, km, rate, lat, lon, alt] in looks {
                let t = T0 + (hours * 3_600_000.0) as i64;
                let l = o.look(&here, t).unwrap();
                let turn = (l.azimuth - az + 180.0).rem_euclid(360.0) - 180.0;
                assert!(turn.abs() * el.to_radians().cos() < 0.05, "{l:?} {az}");
                assert!((l.elevation - el).abs() < 0.05, "{l:?} {el}");
                assert!((l.range_km - km).abs() < 3.0, "{l:?} {km}");
                assert!((l.rate - rate).abs() < 0.01, "{l:?} {rate}");
                let p = o.place(t).unwrap();
                assert!(
                    (p.lat - lat).abs() < 0.05 && (p.lon - lon).abs() < 0.05,
                    "{p:?}"
                );
                assert!((p.alt_km - alt).abs() < 1.0, "{p:?} {alt}");
            }
            let found = o.passes(&here, T0, T0 + 24 * 3_600_000);
            assert_eq!(found.len(), passes.len(), "{found:?}");
            for (f, (start, end, top)) in found.iter().zip(passes) {
                assert!((f.start - T0 - start * 1000).abs() < 3000, "{f:?} {start}");
                assert!((f.end - T0 - end * 1000).abs() < 3000, "{f:?} {end}");
                assert!((f.max_elevation - top).abs() < 0.1, "{f:?} {top}");
            }
        }
    }

    #[test]
    fn a_pass_in_progress_counts() {
        let here = Observer::new(-34.6, -58.4, 25.0);
        let o = Orbit::parse(ISS[0], ISS[1]).unwrap();
        let first = o.passes(&here, T0, T0 + 24 * 3_600_000)[0];
        let middle = (first.start + first.end) / 2;
        let now = o.passes(&here, middle, middle + 1000);
        assert_eq!(now.len(), 1);
        assert!((now[0].start - first.start).abs() < 2000);
        assert!(
            o.passes(&here, first.end + 2000, first.end + 60_000)
                .is_empty()
        );
    }

    #[test]
    fn broken_elements_are_refused() {
        assert!(Orbit::parse("hola", "chau").is_none());
        assert!(Orbit::parse(&ISS[0].replace("26356", "26357"), ISS[1]).is_none());
    }
}
