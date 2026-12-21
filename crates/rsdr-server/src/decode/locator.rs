//! Locator Maidenhead (`GF05`, `GF05te`) → latitud y longitud del centro del cuadro.

/// Locator de 6 caracteres de una posición.
pub fn from_lat_lon(lat: f64, lon: f64) -> String {
    let lon = (lon + 180.0).clamp(0.0, 359.9999);
    let lat = (lat + 90.0).clamp(0.0, 179.9999);
    let c = |base: u8, v: f64| (base + v as u8) as char;
    [
        c(b'A', lon / 20.0),
        c(b'A', lat / 10.0),
        c(b'0', (lon % 20.0) / 2.0),
        c(b'0', lat % 10.0),
        c(b'a', (lon % 2.0) * 12.0),
        c(b'a', (lat % 1.0) * 24.0),
    ]
    .iter()
    .collect()
}

/// Devuelve (lat, lon) del centro, o `None` si no es un locator válido.
pub fn to_lat_lon(loc: &str) -> Option<(f64, f64)> {
    let loc = loc.trim();
    // "RR73" es una despedida en FT8, no un cuadro (aunque tenga la forma).
    if loc.eq_ignore_ascii_case("RR73") {
        return None;
    }
    let b = loc.as_bytes();
    if !matches!(b.len(), 4 | 6) {
        return None;
    }
    let up = |c: u8| c.to_ascii_uppercase();
    let (f0, f1) = (up(b[0]), up(b[1]));
    if !(b'A'..=b'R').contains(&f0) || !(b'A'..=b'R').contains(&f1) {
        return None;
    }
    if !b[2].is_ascii_digit() || !b[3].is_ascii_digit() {
        return None;
    }
    let mut lon = (f0 - b'A') as f64 * 20.0 - 180.0 + (b[2] - b'0') as f64 * 2.0;
    let mut lat = (f1 - b'A') as f64 * 10.0 - 90.0 + (b[3] - b'0') as f64;
    if b.len() == 6 {
        let (s0, s1) = (b[4].to_ascii_lowercase(), b[5].to_ascii_lowercase());
        if !(b'a'..=b'x').contains(&s0) || !(b'a'..=b'x').contains(&s1) {
            return None;
        }
        lon += (s0 - b'a') as f64 * (2.0 / 24.0) + 1.0 / 24.0;
        lat += (s1 - b'a') as f64 * (1.0 / 24.0) + 0.5 / 24.0;
    } else {
        lon += 1.0;
        lat += 0.5;
    }
    Some((lat, lon))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buenos_aires() {
        // GF05 cubre Buenos Aires: lat -35..-34, lon -60..-58.
        let (lat, lon) = to_lat_lon("GF05").unwrap();
        assert!((lat + 34.5).abs() < 1e-9 && (lon + 59.0).abs() < 1e-9);
        let (lat6, lon6) = to_lat_lon("GF05te").unwrap();
        assert!((-35.0..-34.0).contains(&lat6) && (-60.0..-58.0).contains(&lon6));
        assert!(to_lat_lon("ZZ00").is_none());
        assert_eq!(from_lat_lon(-34.6037, -58.3816), "GF05tj");
        assert!(to_lat_lon("RR73").is_none());
    }
}
