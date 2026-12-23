//! MeshCom 4.0, la red de mensajes de los radioaficionados de Austria (ICSSW): lleva los paquetes de APRS con un
//! encabezado propio.
//!
//! Formato: <https://github.com/icssw-org/MeshCom-Firmware>.

use super::super::aprs::{Aprs, Ax25};
use super::{Info, Place, clean, le};

/// Empieza por el tipo (mensaje, posición o estado), número, repeticiones, `origen,…>destino`, otra vez el tipo, el
/// contenido hasta un cero, dos bytes del equipo y la suma de todo.
pub fn read(frame: &[u8]) -> Option<Info> {
    let (&kind, _) = frame.split_first()?;
    if !matches!(kind, b':' | b'!' | b'@') || frame.len() < 16 {
        return None;
    }
    let find = |from: usize, b: u8| Some(from + frame.get(from..)?.iter().position(|x| *x == b)?);
    let arrow = find(6, b'>')?;
    let colon = find(arrow, kind)?;
    let end = find(colon, 0)?;
    let sum = frame.get(end + 3..end + 5)?;
    let want = frame[..end + 3]
        .iter()
        .fold(0u16, |s, b| s.wrapping_add(u16::from(*b)));
    if u16::from_be_bytes([sum[0], sum[1]]) != want {
        return None;
    }
    let text = |r: &[u8]| std::str::from_utf8(r).ok().map(str::to_string);
    let path = text(&frame[6..arrow])?;
    let mut path = path.split(',');
    let source = path.next().filter(|c| !c.is_empty())?.to_string();
    let via: Vec<&str> = path.collect();
    let dest = text(&frame[arrow + 1..colon])?;
    let dest = dest.rsplit(',').next().unwrap_or_default().to_string();
    let body = &frame[colon + 1..end];
    let mut info = Info {
        net: "meshcom",
        kind: "data",
        id: Some(source.clone()),
        to: (dest != "*")
            .then(|| dest.clone())
            .filter(|d| !d.is_empty()),
        hops: Some(via.len() as u8),
        via: (!via.is_empty()).then(|| via.join(" › ")),
        key: format!("{:08x}", le(&frame[1..5])),
        ..Default::default()
    };
    match kind {
        b':' => {
            info.kind = "text";
            info.text = Some(clean(&String::from_utf8_lossy(body)));
        }
        b'!' => {
            info.kind = "position";
            let a = Aprs::parse(&Ax25 {
                source,
                dest,
                path: Vec::new(),
                info: [&[kind], body].concat(),
            });
            info.place = a.lat.zip(a.lon).and_then(|(lat, lon)| Place::new(lat, lon));
            info.symbol = a.symbol;
            info.altitude_m = a.altitude_m;
            info.speed_kmh = a.speed_kmh;
            info.course = a.course.map(f64::from);
            info.text = Some(clean(&a.comment)).filter(|s| !s.is_empty());
        }
        _ => {
            info.text = Some(clean(&String::from_utf8_lossy(body))).filter(|s| !s.is_empty());
        }
    }
    Some(info)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(kind: u8, text: &str) -> Vec<u8> {
        let mut f = vec![kind, 1, 2, 3, 4, 0x04];
        f.extend(text.as_bytes());
        f.extend([0, 43, 8]);
        let sum: u16 = f.iter().map(|b| u16::from(*b)).sum();
        f.extend(sum.to_be_bytes());
        f.extend([35, 43]);
        f
    }

    #[test]
    fn reads_messages_and_positions() {
        let i = read(&frame(b':', "OE1KBC-12,OE1XAR-62>*:Servus")).unwrap();
        assert_eq!(
            (i.kind, i.id.as_deref(), i.to.as_deref()),
            ("text", Some("OE1KBC-12"), None)
        );
        assert_eq!(
            (i.text.as_deref(), i.via.as_deref()),
            (Some("Servus"), Some("OE1XAR-62"))
        );
        let i = read(&frame(b'!', "OE1KBC-12>*!4814.00N/01620.00E#/A=000656")).unwrap();
        assert!((i.place.unwrap().lat - 48.2333).abs() < 1e-3);
        assert_eq!(
            (i.symbol.as_deref(), i.altitude_m.map(f64::round)),
            (Some("/#"), Some(200.0))
        );
        let mut bad = frame(b':', "OE1KBC-12>*:Servus");
        bad[20] ^= 1;
        assert!(read(&bad).is_none());
    }
}
