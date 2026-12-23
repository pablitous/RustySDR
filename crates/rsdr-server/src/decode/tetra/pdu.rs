//! Lo que dicen los mensajes de TETRA, bit por bit: en qué canal queda cada llamada, quién habla, los mensajes cortos
//! y los datos de la red y de las vecinas. Los números de tabla son de la norma ETSI EN 300 392-2.

use std::ops::Range;

/// Lee números de a tantos bits. `None` si se terminaron.
#[derive(Clone)]
pub struct Bits<'a>(pub &'a [bool]);

impl<'a> Bits<'a> {
    pub fn take(&mut self, count: usize) -> Option<&'a [bool]> {
        let (now, rest) = self.0.split_at_checked(count)?;
        self.0 = rest;
        Some(now)
    }

    pub fn u(&mut self, count: usize) -> Option<u32> {
        Some(
            self.take(count)?
                .iter()
                .fold(0, |v, b| v << 1 | u32::from(*b)),
        )
    }

    pub fn flag(&mut self) -> Option<bool> {
        self.u(1).map(|v| v == 1)
    }

    /// Un dato que puede faltar: antes va un bit que dice si está.
    fn maybe(&mut self, count: usize) -> Option<Option<u32>> {
        if self.flag()? {
            self.u(count).map(Some)
        } else {
            Some(None)
        }
    }
}

/// Frecuencia de bajada de un canal (21.4.4.1).
pub fn frequency(band: u32, carrier: u32, offset: u32) -> u64 {
    let offset = [0, 6_250, -6_250, 12_500][offset as usize & 3];
    (i64::from(band) * 100_000_000 + i64::from(carrier) * 25_000 + offset) as u64
}

/// Lo que dice el bloque de sincronismo.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SyncInfo {
    pub color: u8,
    /// Ranura (0 a 3) y trama (1 a 18).
    pub slot: u8,
    pub frame: u8,
    pub mcc: u16,
    pub mnc: u16,
}

pub fn sync_info(bits: &[bool]) -> Option<SyncInfo> {
    let mut b = Bits(bits);
    // Los códigos más altos son del modo directo, entre radios.
    if b.u(4)? > 7 {
        return None;
    }
    let (color, slot, frame) = (b.u(6)? as u8, b.u(2)? as u8, b.u(5)? as u8);
    b.u(14)?;
    Some(SyncInfo {
        color,
        slot,
        frame,
        mcc: b.u(10)? as u16,
        mnc: b.u(14)? as u16,
    })
}

/// Datos de la celda (21.4.4.1).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SysInfo {
    pub band: u32,
    pub offset: u32,
    pub freq: u64,
    pub area: u16,
}

pub fn sys_info(bits: &[bool]) -> Option<SysInfo> {
    let mut b = Bits(bits);
    if b.u(4)? != 0b1000 {
        return None;
    }
    let (carrier, band, offset) = (b.u(12)?, b.u(4)?, b.u(2)?);
    Some(SysInfo {
        band,
        offset,
        freq: frequency(band, carrier, offset),
        area: Bits(bits.get(82..)?).u(14)? as u16,
    })
}

/// El canal que se le dio a una llamada (21.5.2).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Channel {
    /// Primera de las ranuras (1 a 4).
    pub slot: Option<u8>,
    pub carrier: u16,
    /// Banda y corrimiento, si no son los de la celda.
    pub band: Option<(u32, u32)>,
}

fn channel(b: &mut Bits) -> Option<Channel> {
    b.u(2)?;
    let slots = b.u(4)?;
    let direction = b.u(2)?;
    b.u(2)?;
    let carrier = b.u(12)? as u16;
    let band = if b.flag()? {
        let band = (b.u(4)?, b.u(2)?);
        b.u(4)?;
        Some(band)
    } else {
        None
    };
    if b.u(2)? == 0 {
        b.u(2)?;
    }
    if direction == 0 {
        // Lo que agregan las modulaciones más nuevas.
        b.u(23)?;
        if b.u(2)? == 1 {
            b.u(11)?;
        }
        b.u(4)?;
        for _ in 0..2 {
            b.maybe(16)?;
        }
        b.u(1)?;
    }
    Some(Channel {
        slot: (0..4).find(|i| slots >> (3 - i) & 1 == 1).map(|i| i + 1),
        carrier,
        band,
    })
}

/// A quién va un mensaje, y la marca que distingue a su llamada en el canal.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Address {
    pub ssi: u32,
    pub usage: Option<u8>,
}

/// Cuánto ocupa un mensaje.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Length {
    Bits(usize),
    /// Todo el bloque.
    Rest,
    /// Todo el bloque, y sigue en los que vienen.
    Fragment,
}

impl Length {
    fn read(code: u32) -> Option<Self> {
        match code {
            1..=0x3A => Some(Self::Bits(code as usize * 8)),
            0x3E => Some(Self::Rest),
            0x3F => Some(Self::Fragment),
            _ => None,
        }
    }

    fn end(self, whole: usize) -> usize {
        match self {
            Self::Bits(n) => n.min(whole),
            _ => whole,
        }
    }
}

/// Un pedazo de un bloque: cada uno puede traer varios mensajes seguidos.
#[derive(Clone, Debug, PartialEq)]
pub enum Element {
    Message {
        to: Address,
        channel: Option<Channel>,
        encrypted: bool,
        /// Le sigue otro pedazo.
        more: bool,
        /// Dónde está lo que dice.
        body: Range<usize>,
    },
    /// Continúa el que quedó por la mitad en esa ranura.
    More {
        last: bool,
        channel: Option<Channel>,
        body: Range<usize>,
    },
    Info(SysInfo),
}

/// Lo que ocupan los datos sin el relleno, que es un uno y ceros.
fn trim(bits: &[bool], range: Range<usize>, filled: bool) -> Range<usize> {
    if !filled {
        return range;
    }
    let end = bits[range.clone()].iter().rposition(|b| *b).unwrap_or(0);
    range.start..range.start + end
}

/// Los mensajes de un bloque (21.4).
pub fn elements(bits: &[bool]) -> Vec<Element> {
    let mut list = Vec::new();
    let mut at = 0;
    while bits.len() - at >= 16 {
        let Some((element, used)) = element(&bits[at..]) else {
            break;
        };
        let moved = |r: Range<usize>| r.start + at..r.end + at;
        list.push(match element {
            Element::Message {
                to,
                channel,
                encrypted,
                more,
                body,
            } => Element::Message {
                to,
                channel,
                encrypted,
                more,
                body: moved(body),
            },
            Element::More {
                last,
                channel,
                body,
            } => Element::More {
                last,
                channel,
                body: moved(body),
            },
            info => info,
        });
        at += used;
    }
    list
}

fn element(bits: &[bool]) -> Option<(Element, usize)> {
    let mut b = Bits(bits);
    let whole = bits.len();
    let here = |b: &Bits| whole - b.0.len();
    match b.u(2)? {
        0 => {
            let filled = b.flag()?;
            b.flag()?;
            let encrypted = b.u(2)? != 0;
            b.flag()?;
            let length = b.u(6)?;
            let kind = b.u(3)?;
            if kind == 0 {
                return None;
            }
            let length = Length::read(length)?;
            let mut to = Address::default();
            if kind != 2 {
                to.ssi = b.u(24)?;
            }
            match kind {
                2 | 5 | 7 => {
                    b.u(10)?;
                }
                6 => to.usage = Some(b.u(6)? as u8),
                _ => {}
            }
            b.maybe(4)?;
            b.maybe(8)?;
            let end = length.end(whole);
            let assigned = b.flag()?;
            let channel = if assigned && !encrypted {
                Some(channel(&mut b)?)
            } else {
                None
            };
            let start = here(&b).min(end);
            Some((
                Element::Message {
                    to,
                    channel,
                    encrypted,
                    more: length == Length::Fragment,
                    body: trim(bits, start..end, filled),
                },
                end,
            ))
        }
        1 => {
            let last = b.flag()?;
            let filled = b.flag()?;
            let (mut end, mut given) = (whole, None);
            if last {
                b.flag()?;
                end = Length::read(b.u(6)?)?.end(whole);
                b.maybe(8)?;
                if b.flag()? {
                    given = Some(channel(&mut b)?);
                }
            }
            let start = here(&b).min(end);
            Some((
                Element::More {
                    last,
                    channel: given,
                    body: trim(bits, start..end, filled),
                },
                end,
            ))
        }
        2 => Some((Element::Info(sys_info(bits)?), whole)),
        _ => None,
    }
}

/// Lo que lleva adentro un mensaje de la capa de enlace (21.2), si el control está bien.
fn link(bits: &[bool]) -> Option<&[bool]> {
    let mut b = Bits(bits);
    let kind = b.u(4)?;
    b.u(match kind & 3 {
        0 => 2,
        1 | 3 => 1,
        _ => 0,
    })?;
    match kind {
        0..4 => Some(b.0),
        4..8 => {
            let (data, check) = b.0.split_at_checked(b.0.len().checked_sub(32)?)?;
            let start = if data.len() < 32 {
                u32::MAX.checked_shl(32 - data.len() as u32).unwrap_or(0)
            } else {
                u32::MAX
            };
            let crc = data.iter().fold(start, |c, b| {
                c << 1 ^ if (c >> 31 == 1) != *b { 0x04C1_1DB7 } else { 0 }
            });
            (Bits(check).u(32)? == !crc).then_some(data)
        }
        // Las conexiones largas son de datos: no traen llamadas.
        _ => None,
    }
}

/// Una celda vecina.
#[derive(Clone, Debug, PartialEq)]
pub struct Neighbor {
    pub carrier: u32,
    pub band: Option<(u32, u32)>,
    pub mcc: Option<u16>,
    pub mnc: Option<u16>,
    pub area: Option<u16>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Message {
    /// Empieza una llamada, o se avisa que sigue.
    Setup {
        call: u16,
        /// Entre dos radios.
        single: bool,
        /// Es una llamada de voz.
        speech: bool,
        encrypted: bool,
        emergency: bool,
        /// Quién llama.
        from: Option<u32>,
    },
    /// A quien llamó: ya está.
    Connect {
        call: u16,
    },
    /// Le tocó hablar a otro: a `from`, o a quien va dirigido el aviso.
    Granted {
        call: u16,
        from: Option<u32>,
        mine: bool,
    },
    /// Dejó de hablar.
    Ceased {
        call: u16,
    },
    Released {
        call: u16,
    },
    Status {
        from: Option<u32>,
        code: u16,
    },
    Text {
        from: Option<u32>,
        text: Short,
    },
    Neighbors(Vec<Neighbor>),
}

/// Lo que trae un mensaje corto.
#[derive(Clone, Debug, PartialEq)]
pub enum Short {
    Text(String),
    Position {
        lat: f64,
        lon: f64,
        speed: Option<f64>,
    },
    /// De otro tipo: el número de protocolo.
    Other(u8),
}

/// Lee un mensaje entero (capas 14, 18 y 29).
pub fn message(bits: &[bool]) -> Option<Message> {
    let mut b = Bits(link(bits)?);
    match b.u(3)? {
        2 => circuit(&mut b),
        5 => match b.u(3)? {
            2 => neighbors(&mut b),
            // Una llamada que sigue después de cambiar de celda.
            4 => circuit(&mut b),
            _ => None,
        },
        _ => None,
    }
}

fn circuit(b: &mut Bits) -> Option<Message> {
    let kind = b.u(5)?;
    match kind {
        0x08 => {
            let from = party(b)?;
            Some(Message::Status {
                from,
                code: b.u(16)? as u16,
            })
        }
        0x0F => {
            let from = party(b)?;
            let text = match b.u(2)? {
                3 => {
                    let length = b.u(11)? as usize;
                    short(b.take(length)?)?
                }
                _ => return None,
            };
            Some(Message::Text { from, text })
        }
        _ => {
            let call = b.u(14)? as u16;
            match kind {
                0x02 => Some(Message::Connect { call }),
                0x04 | 0x06 => Some(Message::Released { call }),
                0x07 => {
                    b.u(6)?;
                    let (speech, encrypted) = (b.u(3)? == 0, b.flag()?);
                    let single = b.u(2)? == 0;
                    b.u(5)?;
                    let emergency = b.u(4)? == 15;
                    let mut from = None;
                    if b.flag() == Some(true) {
                        b.maybe(6)?;
                        b.maybe(24)?;
                        from = optional_party(b);
                    }
                    Some(Message::Setup {
                        call,
                        single,
                        speech,
                        encrypted,
                        emergency,
                        from,
                    })
                }
                0x09 => Some(Message::Ceased { call }),
                0x0B => {
                    // 1 y 2: todavía no le toca.
                    let grant = b.u(2)?;
                    if grant == 1 || grant == 2 {
                        return None;
                    }
                    b.u(3)?;
                    let mut from = None;
                    if b.flag() == Some(true) {
                        b.maybe(6)?;
                        from = optional_party(b);
                    }
                    Some(Message::Granted {
                        call,
                        from,
                        mine: grant == 0,
                    })
                }
                _ => None,
            }
        }
    }
}

/// El número de una radio, con el de su red si es de otra.
fn party(b: &mut Bits) -> Option<Option<u32>> {
    Some(match b.u(2)? {
        0 => {
            b.u(8)?;
            None
        }
        1 => Some(b.u(24)?),
        2 => {
            let ssi = b.u(24)?;
            b.u(24)?;
            Some(ssi)
        }
        _ => return None,
    })
}

/// Lo mismo, donde puede faltar.
fn optional_party(b: &mut Bits) -> Option<u32> {
    if b.flag()? && matches!(b.u(2)?, 1 | 2) {
        b.u(24)
    } else {
        None
    }
}

fn neighbors(b: &mut Bits) -> Option<Message> {
    b.u(18)?;
    let mut list = Vec::new();
    if b.flag()? {
        b.maybe(24)?.is_some().then(|| b.u(24));
        for _ in 0..b.maybe(3)?.unwrap_or(0) {
            b.u(10)?;
            let carrier = b.u(12)?;
            let mut n = Neighbor {
                carrier,
                band: None,
                mcc: None,
                mnc: None,
                area: None,
            };
            if b.flag()? {
                let mut next = |count| b.maybe(count).unwrap_or(None);
                n.band = next(10).map(|v| (v >> 6, v >> 4 & 3));
                n.mcc = next(10).map(|v| v as u16);
                n.mnc = next(14).map(|v| v as u16);
                n.area = next(14).map(|v| v as u16);
                for count in [3, 4, 16, 12, 5, 6] {
                    next(count);
                }
            }
            list.push(n);
        }
        // Si sobra, no era lo que parecía.
        if b.0.len() >= 8 {
            return None;
        }
    }
    Some(Message::Neighbors(list))
}

/// Un mensaje corto (29): texto, posición u otra cosa.
fn short(bits: &[bool]) -> Option<Short> {
    let mut b = Bits(bits);
    let protocol = b.u(8)? as u8;
    if protocol >= 0x80 {
        // Con confirmación: solo interesa el que trae el mensaje, y no los que avisan que llegó.
        if b.u(4)? != 0 {
            return None;
        }
        b.u(3)?;
        let forward = b.flag()?;
        b.u(8)?;
        if forward {
            b.u(5)?;
            match b.u(3)? {
                0 => b.u(8)?,
                1 => b.u(24)?,
                2 => b.take(48).map(|_| 0)?,
                3 => {
                    let digits = b.u(8)? as usize;
                    b.take(digits.div_ceil(2) * 8).map(|_| 0)?
                }
                _ => 0,
            };
        }
    }
    match protocol {
        0x02 | 0x09 | 0x82 | 0x89 => {
            let dated = b.flag()?;
            let alphabet = b.u(7)?;
            if dated {
                b.u(24)?;
            }
            Some(Short::Text(text(b.0, alphabet)))
        }
        0x0A if b.u(2)? == 0 => {
            b.u(2)?;
            let lon = signed(b.u(25)?, 25) * 180.0;
            let lat = signed(b.u(24)?, 24) * 90.0;
            b.u(3)?;
            let speed = b.u(7)?;
            Some(Short::Position {
                lat,
                lon,
                speed: match speed {
                    127 => None,
                    // Hasta 28 km/h va de a uno, y después crece de a 3,8 %.
                    0..=28 => Some(f64::from(speed)),
                    _ => Some(16.0 * 1.038f64.powi(speed as i32 - 13)),
                },
            })
        }
        _ => Some(Short::Other(protocol)),
    }
}

/// Complemento a dos, de −1 a 1.
fn signed(value: u32, bits: u32) -> f64 {
    let half = f64::from(1u32 << (bits - 1));
    let v = f64::from(value);
    if v >= half { v / half - 2.0 } else { v / half }
}

fn text(bits: &[bool], alphabet: u32) -> String {
    let units = |size: usize| {
        bits.chunks_exact(size)
            .map(move |c| Bits(c).u(size).unwrap_or_default())
    };
    let raw: String = match alphabet {
        0 => units(7).map(gsm).collect(),
        26 => char::decode_utf16(units(16).map(|v| v as u16))
            .map(|c| c.unwrap_or('\u{FFFD}'))
            .collect(),
        // Los demás son latinos de 8 bits, casi siempre ISO 8859-1.
        _ => units(8).filter_map(char::from_u32).collect(),
    };
    raw.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .trim()
        .to_string()
}

/// El alfabeto de 7 bits de los teléfonos.
fn gsm(v: u32) -> char {
    const LOW: &str = "@£$¥èéùìòÇ\nØø\rÅåΔ_ΦΓΛΩΠΨΣΘΞ\u{FFFD}ÆæßÉ";
    match v {
        0..32 => LOW.chars().nth(v as usize).unwrap_or('\u{FFFD}'),
        0x24 => '¤',
        0x40 => '¡',
        0x5B => 'Ä',
        0x5C => 'Ö',
        0x5D => 'Ñ',
        0x5E => 'Ü',
        0x5F => '§',
        0x60 => '¿',
        0x7B => 'ä',
        0x7C => 'ö',
        0x7D => 'ñ',
        0x7E => 'ü',
        0x7F => 'à',
        _ => char::from_u32(v).unwrap_or('\u{FFFD}'),
    }
}
