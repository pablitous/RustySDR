//! Meshtastic: quién le habla a quién, y lo que dicen los canales que usan la clave pública de fábrica.
//!
//! Formato: <https://meshtastic.org/docs/overview/mesh-algo/> y los `.proto` de
//! <https://github.com/meshtastic/protobufs>.

use super::{Info, Place, clean, le};
use aes::Aes128;
use aes::cipher::{BlockCipherEncrypt, KeyInit};

/// La clave de fábrica («AQ==»), que está publicada.
const KEY: [u8; 16] = [
    0xD4, 0xF1, 0xBB, 0x3A, 0x20, 0x29, 0x07, 0x59, 0xF0, 0xBC, 0xFF, 0xAB, 0xCF, 0x4E, 0x69, 0x01,
];
const EVERYONE: u32 = 0xFFFF_FFFF;

/// Canales de fábrica, por el número que los identifica: un XOR del nombre y de la clave.
const PRESETS: [&str; 10] = [
    "LongFast",
    "LongSlow",
    "LongMod",
    "LongTurbo",
    "MediumSlow",
    "MediumFast",
    "ShortSlow",
    "ShortFast",
    "ShortTurbo",
    "VLongSlow",
];

fn channel_hash(name: &str) -> u8 {
    name.bytes().chain(KEY).fold(0, |a, b| a ^ b)
}

fn name_of(id: u32) -> String {
    format!("!{id:08x}")
}

/// Cifra o descifra (es lo mismo): AES en modo contador.
fn crypt(data: &[u8], from: u32, packet: u32) -> Vec<u8> {
    let aes = Aes128::new(&KEY.into());
    let mut out = data.to_vec();
    for (i, part) in out.chunks_mut(16).enumerate() {
        let mut block = [0u8; 16];
        block[..4].copy_from_slice(&packet.to_le_bytes());
        block[8..12].copy_from_slice(&from.to_le_bytes());
        block[12..].copy_from_slice(&(i as u32).to_be_bytes());
        let mut block = block.into();
        aes.encrypt_block(&mut block);
        part.iter_mut().zip(block.iter()).for_each(|(b, k)| *b ^= k);
    }
    out
}

/// Un campo de protobuf.
enum Value<'a> {
    Number(u64),
    Fixed(u32),
    Bytes(&'a [u8]),
}

impl Value<'_> {
    fn number(&self) -> Option<u64> {
        match self {
            Value::Number(v) => Some(*v),
            Value::Fixed(v) => Some(u64::from(*v)),
            Value::Bytes(_) => None,
        }
    }

    fn float(&self) -> Option<f64> {
        match self {
            Value::Fixed(v) => Some(f64::from(f32::from_bits(*v))).filter(|v| v.is_finite()),
            _ => None,
        }
    }

    fn degrees(&self) -> Option<f64> {
        self.number().map(|v| f64::from(v as u32 as i32) / 1e7)
    }

    fn text(&self) -> Option<String> {
        match self {
            Value::Bytes(b) => std::str::from_utf8(b)
                .ok()
                .map(clean)
                .filter(|s| !s.is_empty()),
            _ => None,
        }
    }
}

fn varint(b: &mut &[u8]) -> Option<u64> {
    let mut v = 0;
    for i in 0..10 {
        let (&x, rest) = b.split_first()?;
        *b = rest;
        v |= u64::from(x & 0x7F) << (7 * i);
        if x < 0x80 {
            return Some(v);
        }
    }
    None
}

fn take<'a>(b: &mut &'a [u8], n: usize) -> Option<&'a [u8]> {
    let (first, rest) = b.split_at_checked(n)?;
    *b = rest;
    Some(first)
}

/// Los campos de un mensaje, o nada si no se entiende hasta el final.
fn fields(mut b: &[u8]) -> Option<Vec<(u64, Value<'_>)>> {
    let mut out = Vec::new();
    while !b.is_empty() {
        let tag = varint(&mut b)?;
        let value = match tag & 7 {
            0 => Value::Number(varint(&mut b)?),
            1 => {
                take(&mut b, 8)?;
                continue;
            }
            2 => {
                let n = usize::try_from(varint(&mut b)?).ok()?;
                Value::Bytes(take(&mut b, n)?)
            }
            5 => Value::Fixed(le(take(&mut b, 4)?)),
            _ => return None,
        };
        if tag >> 3 == 0 {
            return None;
        }
        out.push((tag >> 3, value));
    }
    Some(out)
}

fn get<'a, 'b>(f: &'a [(u64, Value<'b>)], n: u64) -> Option<&'a Value<'b>> {
    f.iter().find(|(k, _)| *k == n).map(|(_, v)| v)
}

/// El contenido: para qué es y los datos.
fn content(b: &[u8]) -> Option<(u64, &[u8])> {
    // Siempre empieza por el tipo.
    if b.first() != Some(&0x08) {
        return None;
    }
    let f = fields(b)?;
    let port = get(&f, 1)?.number().filter(|p| (1..512).contains(p))?;
    let data = match get(&f, 2) {
        Some(Value::Bytes(d)) => d,
        Some(_) => return None,
        None => &[][..],
    };
    Some((port, data))
}

pub fn read(frame: &[u8]) -> Option<Info> {
    let (head, body) = frame.split_at_checked(16)?;
    if body.is_empty() {
        return None;
    }
    let (to, from, packet) = (le(&head[..4]), le(&head[4..8]), le(&head[8..12]));
    if from == 0 || from == EVERYONE {
        return None;
    }
    let (flags, channel) = (head[12], head[13]);
    // Cuántas veces se repitió: con cuántas salió menos las que le quedan.
    let (left, start) = (flags & 7, flags >> 5);
    let mut info = Info {
        net: "meshtastic",
        kind: "encrypted",
        id: Some(name_of(from)),
        to: (to != EVERYONE).then(|| name_of(to)),
        channel: PRESETS
            .iter()
            .find(|n| channel_hash(n) == channel)
            .map_or_else(|| Some(format!("0x{channel:02x}")), |n| Some((*n).into())),
        hops: (start >= left && start > 0).then(|| start - left),
        // El mismo mensaje lo repiten los demás.
        key: format!("{from:08x}{packet:08x}"),
        ..Default::default()
    };
    // Los que tienen licencia de radioaficionado van sin cifrar.
    let plain = crypt(body, from, packet);
    let Some((port, data)) = content(&plain).or_else(|| content(body)) else {
        return Some(info);
    };
    info.kind = "data";
    let f = if port == 1 {
        Vec::new()
    } else {
        fields(data).unwrap_or_default()
    };
    let number = |n| get(&f, n).and_then(Value::number);
    match port {
        1 => {
            info.kind = "text";
            info.text = Some(clean(&String::from_utf8_lossy(data)));
        }
        3 => {
            info.kind = "position";
            let place = get(&f, 1)
                .and_then(Value::degrees)
                .zip(get(&f, 2).and_then(Value::degrees));
            info.place = place.and_then(|(lat, lon)| Place::new(lat, lon));
            info.altitude_m = number(3).map(|v| f64::from(v as i32));
            // Metros por segundo, y centésimas de grado.
            info.speed_kmh = number(15)
                .filter(|v| *v > 0 && *v < 1000)
                .map(|v| v as f64 * 3.6);
            info.course = number(16)
                .filter(|_| info.speed_kmh.is_some())
                .map(|v| (v as f64 / 100.0).round() % 360.0);
            info.satellites = number(19).filter(|v| *v < 100).map(|v| v as u32);
        }
        4 => {
            info.kind = "node";
            let text = |n| get(&f, n).and_then(Value::text);
            info.name = text(2).or_else(|| text(3));
            info.short = text(3);
        }
        5 => info.kind = "ack",
        8 => {
            info.kind = "waypoint";
            let place = get(&f, 2)
                .and_then(Value::degrees)
                .zip(get(&f, 3).and_then(Value::degrees));
            let text = |n| get(&f, n).and_then(Value::text);
            let parts: Vec<String> = [
                text(6),
                text(7),
                place.map(|(a, b)| format!("{a:.5}, {b:.5}")),
            ]
            .into_iter()
            .flatten()
            .collect();
            info.text = Some(parts.join(" · ")).filter(|s| !s.is_empty());
        }
        67 => {
            info.kind = "telemetry";
            if let Some(Value::Bytes(b)) = get(&f, 2) {
                let f = fields(b).unwrap_or_default();
                // Más de 100 quiere decir que está enchufado.
                info.battery = get(&f, 1)
                    .and_then(Value::number)
                    .map(|v| v.min(100) as f64);
                info.voltage = get(&f, 2).and_then(Value::float).filter(|v| *v > 0.0);
            }
            if let Some(Value::Bytes(b)) = get(&f, 3) {
                let f = fields(b).unwrap_or_default();
                let float = |n| get(&f, n).and_then(Value::float);
                info.temperature_c = float(1);
                info.humidity = float(2).filter(|v| *v > 0.0);
                info.pressure_hpa = float(3).filter(|v| *v > 0.0);
            }
        }
        70 => info.kind = "route",
        71 => info.kind = "neighbors",
        _ => {}
    }
    Some(info)
}

#[cfg(test)]
pub mod testing {
    use super::*;

    /// Una trama como las arma el programa.
    pub fn frame(from: u32, packet: u32, port: u8, data: &[u8]) -> Vec<u8> {
        let mut body = vec![0x08, port, 0x12, data.len() as u8];
        body.extend(data);
        let mut f = EVERYONE.to_le_bytes().to_vec();
        f.extend(from.to_le_bytes());
        f.extend(packet.to_le_bytes());
        f.extend([0x62, channel_hash("LongFast"), 0, 0x44]);
        f.extend(crypt(&body, from, packet));
        f
    }
}

#[cfg(test)]
mod tests {
    use super::testing::frame;
    use super::*;

    #[test]
    fn reads_the_public_channel() {
        // El canal de fábrica es el 8.
        assert_eq!(channel_hash("LongFast"), 0x08);
        let i = read(&frame(0xA1B2_C3D4, 77, 1, "Hola che 👋".as_bytes())).unwrap();
        assert_eq!(
            (i.kind, i.id.as_deref(), i.to),
            ("text", Some("!a1b2c3d4"), None)
        );
        assert_eq!(
            (i.text.as_deref(), i.channel.as_deref(), i.hops),
            (Some("Hola che 👋"), Some("LongFast"), Some(1))
        );

        // −34,6 y −58,4; 25 m; 10 m/s a 90°.
        let mut p = vec![0x0D];
        p.extend((-346_000_000i32).to_le_bytes());
        p.push(0x15);
        p.extend((-584_000_000i32).to_le_bytes());
        p.extend([0x18, 25, 0x78, 10, 0x80, 0x01, 0xA8, 0x46, 0x98, 0x01, 9]);
        let i = read(&frame(1, 2, 3, &p)).unwrap();
        let at = i.place.unwrap();
        assert_eq!((i.kind, at.lat, at.lon), ("position", -34.6, -58.4));
        assert_eq!(
            (i.altitude_m, i.speed_kmh, i.course, i.satellites),
            (Some(25.0), Some(36.0), Some(90.0), Some(9))
        );

        let mut n = vec![0x0A, 9];
        n.extend(b"!00000001");
        n.extend([0x12, 5]);
        n.extend(b"Cerro");
        n.extend([0x1A, 2]);
        n.extend(b"CR");
        let i = read(&frame(1, 3, 4, &n)).unwrap();
        assert_eq!(
            (i.kind, i.name.as_deref(), i.short.as_deref()),
            ("node", Some("Cerro"), Some("CR"))
        );
    }

    #[test]
    fn other_keys_stay_closed() {
        let mut f = frame(5, 6, 1, b"secreto");
        f[17] ^= 0x40;
        f[18] ^= 0x11;
        assert_eq!(read(&f).unwrap().kind, "encrypted");
        assert!(read(&f[..16]).is_none());
    }
}
