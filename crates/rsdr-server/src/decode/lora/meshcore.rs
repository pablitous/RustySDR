//! MeshCore: los anuncios de los nodos, los mensajes de los canales públicos, y quién le habla a quién.
//!
//! Formato: <https://docs.meshcore.io/packet_format/> y <https://docs.meshcore.io/payloads/>.

use super::{Info, Place, clean, hex, le};
use aes::Aes128;
use aes::cipher::{BlockCipherDecrypt, KeyInit};
use pbkdf2::hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};

/// La clave del canal público, que viene en el programa.
const PUBLIC: [u8; 16] = [
    0x8B, 0x33, 0x87, 0xE9, 0xC5, 0xCD, 0xEA, 0x6A, 0xC9, 0xE5, 0xED, 0xBA, 0xA1, 0x15, 0xCD, 0x72,
];
/// Canales abiertos: la clave sale del nombre.
const HASHTAGS: [&str; 4] = ["#test", "#bot", "#general", "#emergency"];

fn channels() -> impl Iterator<Item = (&'static str, [u8; 16])> {
    let open = HASHTAGS.into_iter().map(|n| {
        let mut key = [0; 16];
        key.copy_from_slice(&Sha256::digest(n.as_bytes())[..16]);
        (n, key)
    });
    std::iter::once(("Public", PUBLIC)).chain(open)
}

/// Un mensaje de un canal: a quién le toca, dos bytes de control y el texto cifrado.
fn group_text(payload: &[u8]) -> Option<(&'static str, String)> {
    let (&[hash, m0, m1], body) = payload.split_first_chunk::<3>()?;
    let (blocks, rest) = body.as_chunks::<16>();
    if blocks.is_empty() || !rest.is_empty() {
        return None;
    }
    let (name, key) = channels().find(|(_, key)| {
        if Sha256::digest(key)[0] != hash {
            return false;
        }
        let mut mac =
            <Hmac<Sha256> as KeyInit>::new_from_slice(key).expect("cualquier largo sirve");
        mac.update(body);
        mac.finalize().into_bytes()[..2] == [m0, m1]
    })?;
    let aes = Aes128::new(&key.into());
    let plain: Vec<u8> = blocks
        .iter()
        .flat_map(|b| {
            let mut b = (*b).into();
            aes.decrypt_block(&mut b);
            <[u8; 16]>::from(b)
        })
        .collect();
    // Hora, tipo (cero: texto) y el texto hasta el primer cero.
    if plain[4] >> 2 != 0 {
        return None;
    }
    let text = plain[5..].split(|b| *b == 0).next()?;
    Some((name, clean(&String::from_utf8_lossy(text))))
}

/// El anuncio de un nodo: clave pública, hora, firma, y después lo que quiera contar.
fn advert(payload: &[u8], info: &mut Info) -> Option<()> {
    let (head, mut rest) = payload.split_at_checked(100)?;
    info.kind = "node";
    info.id = Some(hex(&head[..4]));
    let Some((&flags, b)) = rest.split_first() else {
        return Some(());
    };
    rest = b;
    info.role = match flags & 0xF {
        1 => Some("chat"),
        2 => Some("repeater"),
        3 => Some("room"),
        4 => Some("sensor"),
        _ => None,
    };
    if flags & 0x10 != 0 {
        let (at, b) = rest.split_at_checked(8)?;
        let degrees = |b| f64::from(le(b) as i32) / 1e6;
        info.place = Place::new(degrees(&at[..4]), degrees(&at[4..]));
        rest = b;
    }
    for bit in [0x20, 0x40] {
        if flags & bit != 0 {
            rest = rest.get(2..)?;
        }
    }
    if flags & 0x80 != 0 {
        info.name = Some(clean(&String::from_utf8_lossy(rest))).filter(|s| !s.is_empty());
    }
    Some(())
}

pub fn read(frame: &[u8]) -> Option<Info> {
    let (&header, mut rest) = frame.split_first()?;
    let (route, kind) = (header & 3, header >> 2 & 0xF);
    // Hay una sola versión, y tres tipos reservados.
    if header >> 6 != 0 || (0xC..=0xE).contains(&kind) {
        return None;
    }
    if route == 0 || route == 3 {
        rest = rest.get(4..)?;
    }
    let (&path, b) = rest.split_first()?;
    let (size, hops) = (usize::from(path >> 6) + 1, usize::from(path & 0x3F));
    if size > 3 || size * hops > 64 {
        return None;
    }
    let (via, payload) = b.split_at_checked(size * hops)?;
    if payload.is_empty() {
        return None;
    }
    let mut info = Info {
        net: "meshcore",
        kind: "data",
        // Por inundación, el camino son los que ya lo repitieron; si no, los que faltan.
        hops: (route < 2).then_some(hops as u8),
        via: (hops > 0).then(|| via.chunks(size).map(hex).collect::<Vec<_>>().join(" › ")),
        key: hex(&Sha256::digest([&[kind], payload].concat())[..8]),
        ..Default::default()
    };
    match kind {
        // Pedido, respuesta, mensaje y camino: cifrados entre dos.
        0 | 1 | 2 | 8 => {
            let (&[to, from], _) = payload.split_first_chunk::<2>()?;
            info.kind = if kind == 2 { "private" } else { "encrypted" };
            info.id = Some(hex([from]));
            info.to = Some(hex([to]));
        }
        3 => info.kind = "ack",
        4 => advert(payload, &mut info)?,
        5 | 6 => {
            info.kind = "encrypted";
            info.channel = Some(format!("0x{:02x}", payload[0]));
            if let Some((channel, text)) = group_text(payload).filter(|_| kind == 5) {
                info.kind = "text";
                info.channel = Some(channel.into());
                match text.split_once(": ") {
                    Some((who, text)) => {
                        (info.name, info.text) = (Some(who.into()), Some(text.into()))
                    }
                    None => info.text = Some(text),
                }
            }
        }
        7 => {
            info.kind = "encrypted";
            info.to = Some(hex(&payload[..1]));
            info.id = payload.get(1..5).map(hex);
        }
        9 => info.kind = "route",
        _ => {}
    }
    Some(info)
}

#[cfg(test)]
mod tests {
    use super::super::testing::bytes;
    use super::*;

    /// Tramas recibidas del aire en Jundiaí (Brasil), del proyecto MeshSDR.
    #[test]
    fn reads_real_frames() {
        let i = read(&bytes("1504e28a786a11750d989040c39a2a9f71557121e0b65c57e6bbbcd9bc2eff6732c9a5d8549da65a537de730ff213d4f7949d00662e4569dbf")).unwrap();
        assert_eq!(
            (i.kind, i.channel.as_deref(), i.hops),
            ("text", Some("Public"), Some(4))
        );
        assert_eq!(
            (i.name.as_deref(), i.text.as_deref()),
            (Some("Arthur"), Some("teste do MeshSDR ✓"))
        );
        assert_eq!(i.via.as_deref(), Some("e2 › 8a › 78 › 6a"));

        let i = read(&bytes("0640b678c4df75c2098027c5d84cc9de9ff03127198fd268bb848fde560de2f8b9a98bc8045c3255f9f0f929eff740340f392a6e21e2470fa99efa6809881436be0535c9df8f")).unwrap();
        assert_eq!(
            (i.kind, i.id.as_deref(), i.to.as_deref(), i.hops),
            ("encrypted", Some("78"), Some("b6"), None)
        );
    }

    #[test]
    fn reads_adverts() {
        let mut f = vec![0x11, 0x00];
        f.extend(1..=32);
        f.extend([0; 68]);
        f.push(0x92);
        f.extend((-23_186_000i32).to_le_bytes());
        f.extend((-46_884_000i32).to_le_bytes());
        f.extend(b"Rpt Jundiai");
        let i = read(&f).unwrap();
        assert_eq!(
            (i.kind, i.role, i.id.as_deref()),
            ("node", Some("repeater"), Some("01020304"))
        );
        assert_eq!(
            (i.name.as_deref(), i.place.unwrap().lat),
            (Some("Rpt Jundiai"), -23.186)
        );
        for bad in ["06", "460001", "06c001", "05050102"] {
            assert!(read(&bytes(bad)).is_none(), "{bad}");
        }
    }
}
