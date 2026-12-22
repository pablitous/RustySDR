//! VDL modo 2: lo que hay adentro de las tramas que trae [`rsdr_dsp::vdl2`].
//!
//! Se muestran los mensajes ACARS y los avisos con que un avión y una estación de tierra se
//! conectan, que suelen decir dónde está cada uno. Los demás datos son de la red (ATN) y no tienen
//! texto.

use super::DigitalMode;
use super::acars::{Block, crc};
use super::iq::{IqMode, Tuning};
use crate::dsp::DspOutput;
use num_complex::Complex32;
use rsdr_core::Text;
use rsdr_core::protocol::Decoded;
use rsdr_dsp::vdl2::{Vdl2 as Demod, Vdl2Frame};

pub struct Vdl2 {
    demod: Demod,
    freq: u64,
    frames: Vec<Vdl2Frame>,
}

impl Vdl2 {
    pub fn new(t: Tuning) -> Result<Self, Text> {
        // El canal tiene que entrar entero en la banda.
        if t.offset.abs() + 12_500.0 > t.rate as f64 / 2.0 || t.rate < 210_000 {
            return Err(rsdr_core::text!(
                "El canal queda fuera de lo que recibe este perfil.",
                "The channel is outside of what this profile receives."
            ));
        }
        Ok(Self {
            demod: Demod::new(t.rate as f64, t.offset),
            freq: t.center.saturating_add_signed(t.offset.round() as i64),
            frames: Vec::new(),
        })
    }
}

impl IqMode for Vdl2 {
    fn process(&mut self, iq: &[Complex32], now: i64, out: &mut Vec<DspOutput>) {
        self.demod.process(iq, &mut self.frames);
        out.extend(
            self.frames
                .drain(..)
                .filter_map(|f| read(&f, self.freq, now))
                .map(|d| DspOutput::Decoded(Box::new(d))),
        );
    }
}

/// Una punta de la conexión: dirección de 24 bits, y si es un avión.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Address {
    id: u32,
    kind: u8,
}

impl Address {
    /// Cuatro bytes de 7 bits, con el primero que se transmite como el más importante.
    fn parse(b: &[u8]) -> Self {
        let v = b[..4]
            .iter()
            .fold(0u32, |v, &b| v << 7 | u32::from(b.reverse_bits() & 0x7F));
        Self {
            id: v & 0xFF_FFFF,
            kind: (v >> 24 & 7) as u8,
        }
    }

    fn aircraft(self) -> bool {
        self.kind == 1
    }

    fn hex(self) -> String {
        format!("{:06X}", self.id)
    }
}

fn read(f: &Vdl2Frame, freq: u64, now: i64) -> Option<Decoded> {
    let b = &f.bytes;
    if b.len() < 9 {
        return None;
    }
    let (to, from) = (Address::parse(&b[..4]), Address::parse(&b[4..8]));
    let (control, info) = (b[8], &b[9..]);
    let mut d = if control & 1 == 0 && info.starts_with(&[0xFF, 0xFF, 0x01]) {
        acars(&info[3..], DigitalMode::Vdl2, freq, now)?
    } else if control & 0xEF == 0xAF {
        connection(info, freq, now)?
    } else if control & 1 == 0 && readable(info) {
        // Texto suelto, sin nada alrededor.
        Decoded {
            mode: DigitalMode::Vdl2.name().into(),
            time: now,
            freq,
            msg: String::from_utf8_lossy(info).trim().into(),
            acars: Some(serde_json::json!({ "label": "TXT" })),
            ..Default::default()
        }
    } else {
        return None;
    };
    if let Some(a) = d.acars.as_mut().and_then(|a| a.as_object_mut()) {
        let plane = if from.aircraft() { from } else { to };
        a.insert("downlink".into(), from.aircraft().into());
        if plane.aircraft() {
            a.insert("icao".into(), plane.hex().into());
            d.callsign.get_or_insert(plane.hex());
        }
        let ground = if from.aircraft() { to } else { from };
        a.insert("ground".into(), ground.hex().into());
    }
    d.db = Some((f.level * 10.0).round() / 10.0);
    Some(d)
}

fn readable(info: &[u8]) -> bool {
    let text = |c: &u8| matches!(c, b' '..=b'~' | b'\r' | b'\n');
    info.len() > 8 && info.iter().all(text)
}

/// Un bloque de ACARS, igual que en AM pero sin los caracteres del comienzo.
pub fn acars(b: &[u8], mode: DigitalMode, freq: u64, now: i64) -> Option<Decoded> {
    let b = b.strip_suffix(&[0x7F]).unwrap_or(b);
    if b.len() < 3 || crc(b.iter().copied()) != 0 {
        return None;
    }
    let body: Vec<u8> = b[..b.len() - 2].iter().map(|c| c & 0x7F).collect();
    Some(Block::parse(&body)?.decoded(mode, freq, now))
}

/// Un aviso de conexión (XID): cada dato viene con un número y su largo.
fn connection(info: &[u8], freq: u64, now: i64) -> Option<Decoded> {
    let mut rest = info.strip_prefix(&[0x82])?;
    let mut d = Decoded {
        mode: DigitalMode::Vdl2.name().into(),
        time: now,
        freq,
        acars: Some(serde_json::json!({ "label": "XID" })),
        ..Default::default()
    };
    let mut parts = Vec::new();
    while let [group, a, b, after @ ..] = rest {
        let len = usize::from(u16::from_be_bytes([*a, *b]));
        let mut params = after.get(..len)?;
        rest = &after[len..];
        while let [id, len, after @ ..] = params {
            let value = after.get(..usize::from(*len))?;
            params = &after[value.len()..];
            if *group != 0xF0 {
                continue;
            }
            let text = || -> String {
                let ok = |c: &&u8| c.is_ascii_alphanumeric();
                value.iter().filter(ok).map(|&c| c as char).collect()
            };
            match id {
                0x83 => parts.push(format!("→ {}", text())),
                0xC1 | 0xC3 => parts.push(text()),
                // Lugar del avión (y su altura en miles de pies) o de la estación.
                0x84 | 0xC8 if value.len() >= 3 => {
                    let v = u32::from_be_bytes([0, value[0], value[1], value[2]]);
                    let part = |v: u32| f64::from((v << 20) as i32 >> 20) / 10.0;
                    let (lat, lon) = (part(v >> 12), part(v & 0xFFF));
                    if (lat, lon) != (0.0, 0.0) && lat.abs() <= 90.0 && lon.abs() <= 180.0 {
                        (d.lat, d.lon) = (Some(lat), Some(lon));
                    }
                    if let (0x84, Some(&alt)) = (id, value.get(3)) {
                        parts.push(format!("{} ft", u32::from(alt) * 1000));
                    }
                }
                _ => {}
            }
        }
    }
    if parts.is_empty() && d.lat.is_none() {
        return None;
    }
    d.msg = parts.join(" · ");
    Some(d)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn address(id: u32, kind: u32) -> [u8; 4] {
        let v = kind << 24 | id;
        [21, 14, 7, 0].map(|s| ((v >> s & 0x7F) as u8).reverse_bits())
    }

    fn frame(control: u8, info: &[u8]) -> Vdl2Frame {
        let mut bytes = address(0x10_9A12, 4).to_vec();
        bytes.extend(address(0xE0_6545, 1));
        bytes.push(control);
        bytes.extend(info);
        Vdl2Frame {
            bytes,
            level: -20.0,
            drift: 0.0,
        }
    }

    #[test]
    fn acars_inside() {
        let odd = |c: &u8| c | u8::from(c.count_ones().is_multiple_of(2)) << 7;
        let mut b: Vec<u8> = b"2.LV-FQB\x15H11\x02M01AAR1303HOLA\x03"
            .iter()
            .map(odd)
            .collect();
        b.extend(crc(b.iter().copied()).to_le_bytes());
        b.push(0x7F);
        let mut info = vec![0xFF, 0xFF, 0x01];
        info.extend(&b);
        let d = read(&frame(0x10, &info), 136_975_000, 5).unwrap();
        assert_eq!(
            (d.msg.as_str(), d.callsign.as_deref()),
            ("HOLA", Some("LV-FQB"))
        );
        let a = d.acars.unwrap();
        assert_eq!(
            (&a["icao"], &a["flight"]),
            (&"E06545".into(), &"AR1303".into())
        );
        assert_eq!(
            (&a["downlink"], &a["ground"]),
            (&true.into(), &"109A12".into())
        );
        // Con un bit cambiado no se muestra.
        info[9] ^= 2;
        assert_eq!(read(&frame(0x10, &info), 0, 5), None);
    }

    #[test]
    fn where_the_plane_is() {
        // 34,8 S 58,5 O, a 12.000 pies, con destino SAEZ.
        let v = ((-348i32 as u32) & 0xFFF) << 12 | ((-585i32 as u32) & 0xFFF);
        let mut private = vec![0x83, 4, b'S', b'A', b'E', b'Z', 0x84, 4];
        private.extend(&v.to_be_bytes()[1..]);
        private.push(12);
        let mut info = vec![0x82, 0x80, 0, 3, 1, 1, 9, 0xF0, 0, private.len() as u8];
        info.extend(&private);
        for control in [0xAF, 0xBF] {
            let d = read(&frame(control, &info), 0, 5).unwrap();
            assert_eq!(d.msg, "→ SAEZ · 12000 ft");
            assert_eq!((d.lat, d.lon), (Some(-34.8), Some(-58.5)));
            assert_eq!(d.callsign.as_deref(), Some("E06545"));
        }
        // Con el largo mal, o sin nada para contar.
        info[9] += 9;
        assert_eq!(read(&frame(0xAF, &info), 0, 5), None);
        assert_eq!(read(&frame(0xAF, &[0x82, 0xF0, 0, 0]), 0, 5), None);
        assert_eq!(read(&frame(0x01, &[]), 0, 5), None);
        // Texto suelto, y datos de la red.
        let d = read(&frame(0x22, b"METAR SAEZ 211200Z\n"), 0, 5).unwrap();
        assert_eq!(d.msg, "METAR SAEZ 211200Z");
        assert_eq!(read(&frame(0x22, b"\x10METAR SAEZ"), 0, 5), None);
    }

    /// Desde la señal hasta el mensaje, con el oyente corrido del centro.
    #[test]
    fn through_the_receiver() {
        let odd = |c: &u8| c | u8::from(c.count_ones().is_multiple_of(2)) << 7;
        let mut b: Vec<u8> = b"2.LV-FQB\x15H11\x02M01AAR1303HOLA\x03"
            .iter()
            .map(odd)
            .collect();
        b.extend(crc(b.iter().copied()).to_le_bytes());
        let mut info = vec![0xFF, 0xFF, 0x01];
        info.extend(&b);
        let rate = 250_000.0;
        let mut iq = rsdr_dsp::vdl2::testing::send(&[frame(0x10, &info).bytes], rate);
        iq.extend(vec![Complex32::default(); 20_000]);
        rsdr_dsp::nco::Shifter::new(rate, 50_000.0).process_in_place(&mut iq);
        let tuning = |offset| Tuning {
            center: 136_925_000,
            rate: 250_000,
            offset,
        };
        let mut v = Vdl2::new(tuning(50_000.0)).ok().unwrap();
        let mut out = Vec::new();
        v.process(&iq, 7, &mut out);
        assert_eq!(out.len(), 1);
        let DspOutput::Decoded(d) = &out[0] else {
            panic!("otra cosa");
        };
        assert_eq!((d.freq, d.msg.as_str()), (136_975_000, "HOLA"));
        assert!(Vdl2::new(tuning(120_000.0)).is_err());
    }
}
