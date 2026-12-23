//! LoRaWAN: los sensores que hablan con las redes públicas (The Things Network, Helium…). Lo que dicen va cifrado
//! con la clave de cada uno; se ve quién transmite, y cuánto.

use super::{Info, hex, le};

/// De los que van del aparato a la red: los que vuelven tienen el silbido al revés.
pub fn read(frame: &[u8]) -> Option<Info> {
    let (&header, rest) = frame.split_first()?;
    if header & 0x1F != 0 {
        return None;
    }
    let id = |b: &[u8]| hex(b.iter().rev().copied().collect::<Vec<_>>());
    let mut info = Info {
        net: "lorawan",
        key: hex(frame),
        ..Default::default()
    };
    match header >> 5 {
        // Pide entrar a la red: a qué red, qué aparato es y un número al azar; al final, la firma.
        0 if rest.len() == 22 => {
            info.kind = "join";
            info.to = Some(id(&rest[..8]));
            info.id = Some(id(&rest[8..16]));
        }
        kind @ (2 | 4) if rest.len() >= 11 => {
            let (address, control) = (le(&rest[..4]), rest[4]);
            let options = usize::from(control & 0xF);
            let body = rest.get(7 + options..rest.len() - 4)?;
            info.kind = if kind == 4 { "confirmed" } else { "encrypted" };
            info.id = Some(format!("{address:08x}"));
            info.counter = Some(u32::from(u16::from_le_bytes([rest[5], rest[6]])));
            info.port = body.first().copied();
            info.size = Some(body.len().saturating_sub(1) as u32);
            info.channel = operator(address).map(Into::into);
        }
        _ => return None,
    }
    Some(info)
}

/// De quién es la red, por el comienzo de la dirección.
fn operator(address: u32) -> Option<&'static str> {
    match address >> 25 {
        0x00 | 0x01 => Some("private"),
        0x13 => Some("The Things Network"),
        0x24 => Some("Helium"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::bytes;
    use super::*;

    #[test]
    fn reads_uplinks() {
        // El ejemplo de la documentación de The Things Network.
        let i = read(&bytes("40F17DBE4900020001954378762B11FF0D")).unwrap();
        assert_eq!((i.kind, i.id.as_deref()), ("encrypted", Some("49be7df1")));
        assert_eq!((i.counter, i.port, i.size), (Some(2), Some(1), Some(4)));
        let i = read(&bytes("00DC0000D07ED5B3701E6FEDF57CEEAF0085CC587FE913")).unwrap();
        assert_eq!(
            (i.kind, i.id.as_deref()),
            ("join", Some("00afee7cf5ed6f1e"))
        );
        assert_eq!(operator(0x2601_1234), Some("The Things Network"));
        assert!(read(&bytes("6011")).is_none());
    }
}
