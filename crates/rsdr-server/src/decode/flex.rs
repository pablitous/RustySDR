//! FLEX (mensajes de pagers, norma ARIB STD-43A): FSK de 2 o 4 tonos, a 1600, 3200 o 6400 bits
//! por segundo.
//!
//! Cada trama dura 1,875 s. Empieza siempre a 1600 baudios y 2 tonos, con un sincronismo que
//! además dice cómo viene el resto: 11 bloques de 8 palabras entrelazadas, en 1, 2 o 4 fases a la
//! vez. Las palabras son como las de POCSAG (21 bits de datos y 11 de corrección), con el bit
//! menos importante primero. En cada fase van las direcciones, un vector por cada una que dice
//! qué recibe, y después los mensajes.

use super::DigitalMode;
use super::fec::to_u32;
use super::fsk::{Finder, Signal, Sync, two_level};
use super::pocsag::{Kind, LOST, correct};
use super::voice::{Event, Protocol};
use rsdr_core::protocol::Decoded;

const MARKER: u64 = 0xA6C6_AAAA;
/// Código de cada velocidad, con sus símbolos por segundo y si es de 4 tonos.
const MODES: [(u16, u32, bool); 5] = [
    (0x870C, 1600, false),
    (0xB068, 1600, true),
    (0x7B18, 3200, false),
    (0xDEA0, 3200, true),
    (0x4C7C, 3200, true),
];
const SYNC_BITS: usize = 64;
/// Desde el sincronismo, en símbolos a 1600: dónde está la palabra que numera la trama, dónde
/// empiezan los datos y cuánto dura todo.
const INFO: i32 = 64 + 16;
const DATA: f64 = 64.0 + 48.0 + 40.0;
const FRAME: f64 = 3_000.0;
const WORDS: usize = 88;
/// Desviación normal de los tonos de afuera (Hz).
const DEVIATION: f32 = 4_800.0;
const MIN_MATCH: f32 = 0.85;
/// Direcciones provisorias con las que se manda un mensaje a varios pagers.
const GROUPS: std::ops::Range<u64> = 2_029_568..2_029_584;
/// La dirección más alta que existe.
const MAX_ADDRESS: u64 = 4_297_068_542;
/// Cuánto se espera la continuación de un mensaje partido (ms): un ciclo entero.
const PATIENCE: i64 = 4 * 60 * 1000;

/// Una palabra ya corregida: sus 21 bits de datos, y si llegó sin errores.
#[derive(Clone, Copy, Debug)]
struct Word {
    data: u32,
    clean: bool,
}

/// Palabra de 32 bits, en el orden en que llegaron.
fn read_word(bits: &[bool]) -> Option<Word> {
    let raw = to_u32(bits);
    correct(raw).map(|w| Word {
        data: (w >> 11).reverse_bits() >> 11,
        clean: w == raw,
    })
}

/// Control de las palabras que organizan la trama: la suma de sus grupos de 4 bits.
fn checks(data: u32) -> bool {
    (0..6).map(|i| data >> (4 * i) & 15).sum::<u32>() & 15 == 15
}

fn field(data: u32, from: u32, bits: u32) -> usize {
    (data >> from & ((1 << bits) - 1)) as usize
}

/// Un mensaje, o un pedazo de uno partido.
struct Page {
    address: u64,
    /// A quiénes va, si es para un grupo.
    group: Vec<u64>,
    kind: Kind,
    text: String,
    /// Número de mensaje, qué pedazo es (3 = el primero) y si siguen otros.
    part: Option<(usize, usize, bool)>,
    /// Bits por segundo.
    speed: u32,
}

/// Un mensaje partido, esperando lo que falta.
struct Pending {
    page: Page,
    number: usize,
    next: usize,
    since: i64,
}

/// Dirección de una o dos palabras, y cuántas ocupa.
fn address(w1: u32, w2: Option<u32>) -> (Option<u64>, usize) {
    // Los valores que hacen de segunda palabra de una dirección larga.
    let second = |w: u32| (0x1E_0001..=0x1F_0000).contains(&w);
    let low = |w: u32| (1..=0x8000).contains(&w);
    let top = |w: u32| (0x1F_7FFF..=0x1F_FFFE).contains(&w);
    if !low(w1) && !top(w1) {
        let valid = (0x8001..0x1F_7FFF).contains(&w1) && !second(w1);
        return (valid.then(|| u64::from(w1) - 0x8000), 1);
    }
    let value = w2.and_then(|w2| {
        let (a, b) = (u64::from(w1), u64::from(w2));
        if low(w1) && top(w2) {
            Some(a + (0x1F_FFFF - b) * 0x8000 + 2_068_480)
        } else if low(w1) && second(w2) {
            Some(a + (b - 1_933_312) * 0x8000 + 2_068_480)
        } else if top(w1) && second(w2) {
            Some(a - 0x1F_7FFF + (b - 1_867_776) * 0x8000 + 2_068_479)
        } else {
            None
        }
    });
    (value.filter(|&v| v <= MAX_ADDRESS), 2)
}

/// Números: grupos de 4 bits, con el primero que llega como el menos importante. Las primeras
/// `skip` posiciones son del encabezado.
fn digits(words: &[Option<Word>], skip: usize) -> String {
    let bits: Vec<Option<bool>> = words
        .iter()
        .flat_map(|w| (0..21).map(move |i| w.map(|w| w.data >> i & 1 == 1)))
        .skip(skip)
        .collect();
    let s: String = bits
        .as_chunks::<4>()
        .0
        .iter()
        .map(|c| {
            c.iter()
                .rev()
                .try_fold(0, |v, b| b.map(|b| v << 1 | usize::from(b)))
                .map_or(LOST, digit)
        })
        .collect();
    s.trim_end().to_string()
}

fn digit(v: usize) -> char {
    b"0123456789.U -]["[v] as char
}

/// Texto: tres letras por palabra. En la primera de un mensaje, el lugar de la primera letra lo
/// ocupa un control.
fn letters(words: &[Option<Word>], initial: bool) -> String {
    words
        .iter()
        .flat_map(|w| (0..3).map(move |i| w.map(|w| (w.data >> (7 * i) & 0x7F) as u8)))
        .skip(usize::from(initial))
        .filter_map(|c| match c {
            None => Some(LOST),
            Some(c @ (b'\n' | b' '..=b'~')) => Some(c as char),
            Some(_) => None,
        })
        .collect()
}

/// Suma de cada palabra en grupos de 8, 8 y 5 bits, sin los `skip` primeros, que son el control.
/// `None` si alguna no se pudo leer.
fn sum(words: &[Option<Word>], skip: u32) -> Option<u32> {
    let mut total = 0;
    for (i, w) in words.iter().enumerate() {
        let mut d = (*w)?.data;
        if i == 0 {
            d &= !((1 << skip) - 1);
        }
        total += (d & 0xFF) + (d >> 8 & 0xFF) + (d >> 16);
    }
    Some(total)
}

/// Si la suma no da, alguna corrección inventó datos: se dejan solo las palabras sin errores.
fn distrust(words: &mut [Option<Word>], ok: Option<bool>) {
    if ok == Some(false) {
        for w in words {
            *w = w.filter(|w| w.clean);
        }
    }
}

/// Que la mayor parte se haya podido leer.
fn readable(text: &str) -> bool {
    text.chars().filter(|&c| c == LOST).count() * 2 <= text.chars().count()
}

/// Un grupo de pagers que espera un mensaje en la trama `frame`.
#[derive(Default)]
struct Group {
    frame: usize,
    members: Vec<u64>,
}

/// Decodificador de un canal, a partir de la frecuencia instantánea en Hz.
pub struct Flex {
    /// La misma señal, filtrada para 1600 y para 3200 símbolos por segundo.
    slow: Signal,
    fast: Signal,
    finder: Finder,
    track: Option<Sync>,
    groups: [Group; 16],
    pending: Vec<Pending>,
    freq: u64,
    now: i64,
}

impl Flex {
    pub fn new(rate: f64, freq: u64) -> Self {
        let patterns = MODES
            .iter()
            .map(|&(code, ..)| {
                let word = u64::from(code) << 48 | MARKER << 16 | u64::from(!code);
                // Al revés que en los datos, acá un 1 es el tono más bajo.
                two_level(!word, SYNC_BITS)
            })
            .collect();
        Self {
            slow: Signal::two_level(rate, 1600.0),
            fast: Signal::two_level(rate, 3200.0),
            finder: Finder::new(patterns, DEVIATION, MIN_MATCH),
            track: None,
            groups: Default::default(),
            pending: Vec::new(),
            freq,
            now: 0,
        }
    }

    /// Número de la trama, si el sincronismo era de verdad.
    fn frame_number(&self, s: &Sync) -> Option<usize> {
        let info = read_word(&self.slow.binary(s, s.at, INFO, 32))?;
        checks(info.data).then(|| field(info.data, 8, 7))
    }

    /// Los datos de cada fase, en palabras.
    fn phases(&self, s: &Sync) -> Vec<Vec<Option<Word>>> {
        let (_, baud, four) = MODES[s.pattern];
        let signal = if baud == 1600 { &self.slow } else { &self.fast };
        // Del centro de un símbolo del sincronismo a su borde, y de ahí al centro de uno de datos.
        let from = s.at + (DATA - 0.5) * self.slow.sps + 0.5 * signal.sps + signal.delay()
            - self.slow.delay();
        let turns = (baud / 1600) as usize;
        let symbols = signal.track(s, from, WORDS * 32 * turns);
        let mut out = Vec::new();
        for turn in 0..turns {
            for inner in [false, true].into_iter().take(1 + usize::from(four)) {
                let bit = |k: usize| {
                    let v = symbols[k * turns + turn];
                    if inner { v.abs() < 2.0 / 3.0 } else { v > 0.0 }
                };
                let word = |w: usize| {
                    let bits: Vec<bool> =
                        (0..32).map(|b| bit(w / 8 * 256 + b * 8 + w % 8)).collect();
                    read_word(&bits)
                };
                out.push((0..WORDS).map(word).collect());
            }
        }
        out
    }

    /// Los mensajes de una fase.
    fn read(&mut self, words: &[Option<Word>], frame: usize) -> Vec<Page> {
        let mut out = Vec::new();
        let Some(info) = words[0].map(|w| w.data).filter(|&d| checks(d)) else {
            return out;
        };
        // Las direcciones van de `first` a `vectors`, y los vectores siguen en el mismo orden.
        let first = field(info, 8, 2) + 1;
        let vectors = field(info, 10, 6);
        let data = |i: usize| words.get(i).copied().flatten().map(|w| w.data);
        let mut i = first;
        while i < vectors {
            let at = vectors + i - first;
            let next = (i + 1 < vectors).then(|| data(i + 1)).flatten();
            // Si no se pudo leer, se supone que era corta, que es lo habitual.
            let (address, size) = data(i).map_or((None, 1), |w1| address(w1, next));
            i += size;
            if let (Some(address), Some(vector)) = (address, data(at).filter(|&v| checks(v))) {
                let extra = (size == 2).then(|| words.get(at + 1).copied().flatten());
                out.extend(self.page(words, frame, address, vector, extra));
            }
        }
        out
    }

    /// Lo que anuncia un vector. `extra`: en las direcciones largas el vector tiene una segunda
    /// palabra, que ya es del mensaje.
    fn page(
        &mut self,
        words: &[Option<Word>],
        frame: usize,
        address: u64,
        vector: u32,
        extra: Option<Option<Word>>,
    ) -> Option<Page> {
        let kind = field(vector, 4, 3);
        if kind == 1 {
            // No trae mensaje: le avisa al pager en qué trama escuchar una dirección de grupo.
            if field(vector, 7, 3) == 0 {
                let group = &mut self.groups[field(vector, 17, 4)];
                let target = field(vector, 10, 7);
                if group.frame != target {
                    group.members.clear();
                }
                group.frame = target;
                group.members.push(address);
            }
            return None;
        }
        let mut group = Vec::new();
        if GROUPS.contains(&address) {
            let g = &mut self.groups[(address - GROUPS.start) as usize];
            let members = std::mem::take(&mut g.members);
            if g.frame == frame {
                group = members;
            }
        }
        let mut page = Page {
            address,
            group,
            kind: Kind::Tone,
            text: String::new(),
            part: None,
            speed: 0,
        };
        if kind == 2 {
            // Mensaje corto: hasta 3 números en el vector, y 5 más en su segunda palabra.
            if field(vector, 7, 2) == 0 {
                let mut s: String = [9, 13, 17]
                    .map(|b| digit(field(vector, b, 4)))
                    .iter()
                    .collect();
                if let Some(extra) = extra {
                    s.extend(
                        (0..5).map(|n| extra.map_or(LOST, |w| digit(field(w.data, 4 * n, 4)))),
                    );
                }
                page.text = s.trim_end().to_string();
                if !page.text.is_empty() {
                    page.kind = Kind::Numeric;
                }
            }
            return Some(page);
        }
        // Cuántas palabras tiene; en los números son otros bits.
        let numeric = matches!(kind, 3 | 4 | 7);
        let count = if numeric {
            field(vector, 14, 3) + 1
        } else {
            field(vector, 14, 7)
        };
        let start = field(vector, 7, 7);
        let mut body: Vec<Option<Word>> = extra.into_iter().collect();
        let end = (start + count.saturating_sub(body.len())).min(WORDS);
        body.extend(words.get(start..end)?);
        let header = body.first().copied().flatten();
        if numeric {
            let ok = sum(&body, 2).map(|t| {
                let t = t & 0xFF;
                let want = !((t & 63) + (t >> 6)) & 63;
                header.is_some_and(|h| (h.data & 3) << 4 | vector >> 17 & 15 == want)
            });
            distrust(&mut body, ok);
            page.kind = Kind::Numeric;
            page.text = digits(&body, if kind == 7 { 10 } else { 2 });
            return Some(page).filter(|p| readable(&p.text));
        }
        if kind == 6 {
            // Datos para un programa, no para una persona.
            page.kind = Kind::Binary;
            return Some(page);
        }
        // Sin el encabezado no se sabe si es un mensaje entero.
        let header = header?.data;
        let ok = sum(&body, 10).map(|t| header & 0x3FF == !t & 0x3FF);
        distrust(&mut body, ok);
        let fragment = field(header, 11, 2);
        page.kind = Kind::Text;
        page.text = letters(&body[1..], fragment == 3);
        page.part = Some((field(header, 13, 6), fragment, header >> 10 & 1 == 1));
        Some(page).filter(|p| readable(&p.text))
    }

    /// Junta los mensajes partidos.
    fn assemble(&mut self, mut page: Page, out: &mut Vec<Event>) {
        let Some((number, fragment, more)) = page.part else {
            return self.deliver(page, out);
        };
        let place = self
            .pending
            .iter()
            .position(|p| p.number == number && p.page.address == page.address);
        let earlier = place.map(|i| self.pending.remove(i));
        let next = if fragment == 3 {
            if let Some(old) = earlier {
                // Empieza otro con el mismo número: el anterior quedó por la mitad.
                self.give_up(old, out);
            }
            0
        } else {
            let (mut text, group, whole) = match earlier {
                Some(p) => (p.page.text, p.page.group, p.next == fragment),
                None => (String::new(), Vec::new(), false),
            };
            if !whole {
                text.push(LOST);
            }
            page.text.insert_str(0, &text);
            if page.group.is_empty() {
                page.group = group;
            }
            (fragment + 1) % 3
        };
        if more {
            self.pending.push(Pending {
                page,
                number,
                next,
                since: self.now,
            });
        } else {
            self.deliver(page, out);
        }
    }

    /// Entrega lo que llegó de un mensaje incompleto.
    fn give_up(&self, mut p: Pending, out: &mut Vec<Event>) {
        p.page.text.push(LOST);
        self.deliver(p.page, out);
    }

    fn deliver(&self, page: Page, out: &mut Vec<Event>) {
        let msg = page.text.trim().to_string();
        let kind = if msg.is_empty() && page.kind == Kind::Text {
            Kind::Tone
        } else {
            page.kind
        };
        let mut info = serde_json::json!({ "kind": kind, "baud": page.speed });
        if !page.group.is_empty() {
            info["group"] = page.group.iter().map(|a| format!("{a:07}")).collect();
        }
        out.push(Event::Message(Box::new(Decoded {
            mode: DigitalMode::Flex.name().into(),
            time: self.now,
            freq: self.freq,
            msg,
            callee: Some(format!("{:07}", page.address)),
            pager: Some(info),
            ..Default::default()
        })));
    }
}

impl Protocol for Flex {
    fn push(&mut self, hz: &[f32], now: i64, out: &mut Vec<Event>) {
        self.now = now;
        self.slow.push(hz);
        self.fast.push(hz);
        self.finder.search(&self.slow);
        let length = FRAME * self.slow.sps;
        loop {
            let Some(s) = self.track else {
                match self.finder.found.pop_front() {
                    Some(s) => self.track = Some(s),
                    None => break,
                }
                continue;
            };
            if s.at + length + 4.0 * self.slow.sps > self.slow.end().min(self.fast.end()) {
                break;
            }
            self.track = None;
            let Some(frame) = self.frame_number(&s) else {
                continue;
            };
            let (_, baud, four) = MODES[s.pattern];
            for words in self.phases(&s) {
                for mut page in self.read(&words, frame) {
                    page.speed = baud * (1 + u32::from(four));
                    self.assemble(page, out);
                }
            }
            // Nada de lo que se parecía a un sincronismo dentro de la trama lo era.
            let end = s.at + length - 8.0 * self.slow.sps;
            self.finder.found.retain(|f| f.at > end);
        }
        while let Some(i) = self.pending.iter().position(|p| now - p.since > PATIENCE) {
            let old = self.pending.remove(i);
            self.give_up(old, out);
        }
        let keep = self.slow.end() - length - 100.0 * self.slow.sps;
        self.slow.drop_before(keep);
        self.fast.drop_before(keep);
    }

    fn finish(&mut self, out: &mut Vec<Event>) {
        for p in std::mem::take(&mut self.pending) {
            self.give_up(p, out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::fec::testing::to_bits;
    use super::super::fsk::testing::*;
    use super::super::pocsag::encode;
    use super::super::voice::testing::receive;
    use super::*;

    /// Los 32 bits de una palabra, en el orden en que se mandan.
    fn bits_of(data: u32) -> Vec<bool> {
        to_bits(encode(data.reverse_bits() >> 11), 32)
    }

    /// Completa el control de los 4 primeros bits.
    fn checked(data: u32) -> u32 {
        (0..16).map(|c| data | c).find(|&d| checks(d)).unwrap()
    }

    fn total(words: &[u32]) -> u32 {
        words
            .iter()
            .map(|d| (d & 255) + (d >> 8 & 255) + (d >> 16))
            .sum()
    }

    /// Palabras de un texto, con su encabezado.
    fn text(s: &str, number: u32, fragment: u32, more: bool) -> Vec<u32> {
        let mut chars: Vec<u32> = s.bytes().map(u32::from).collect();
        if fragment == 3 {
            chars.insert(0, 0x55);
        }
        while !chars.len().is_multiple_of(3) {
            chars.push(3);
        }
        let mut w = vec![u32::from(more) << 10 | fragment << 11 | number << 13];
        w.extend(chars.chunks(3).map(|c| c[0] | c[1] << 7 | c[2] << 14));
        w[0] |= !total(&w) & 0x3FF;
        w
    }

    /// Lo que se manda a una dirección: sus palabras, el tipo, y el mensaje.
    type Item = (Vec<u32>, u32, Vec<u32>);

    /// Una fase: información, direcciones, vectores y mensajes.
    fn phase(items: &[Item]) -> Vec<u32> {
        let size: usize = items.iter().map(|x| x.0.len()).sum();
        let mut out = vec![checked((1 + size as u32) << 10)];
        out.extend(items.iter().flat_map(|x| x.0.clone()));
        let mut body: Vec<u32> = Vec::new();
        for (address, kind, message) in items {
            let start = (1 + 2 * size + body.len()) as u32;
            let count = message.len() as u32;
            match kind {
                // El vector ya viene armado.
                1 | 2 => out.extend(message),
                3 => {
                    let t = total(message) & 255;
                    let k = !((t & 63) + (t >> 6)) & 63;
                    out.push(checked(
                        3 << 4 | start << 7 | (count - 1) << 14 | (k & 15) << 17,
                    ));
                    body.push(message[0] | k >> 4);
                    body.extend(&message[1..]);
                }
                _ => {
                    out.push(checked(kind << 4 | start << 7 | count << 14));
                    // Con una dirección larga, el encabezado va con el vector.
                    let (first, rest) = message.split_at(address.len() - 1);
                    out.extend(first);
                    body.extend(rest);
                }
            }
        }
        out.extend(body);
        assert!(out.len() <= WORDS);
        let mut idle = [0, 0x1F_FFFF].into_iter().cycle();
        out.resize_with(WORDS, || idle.next().unwrap());
        out
    }

    /// Símbolos (−1 a 1) de una trama, cada uno con cuántos hay por segundo.
    fn frame(mode: usize, number: u32, phases: &[Vec<u32>]) -> Vec<(f32, u32)> {
        let (code, baud, four) = MODES[mode];
        let sync = u64::from(code) << 48 | MARKER << 16 | u64::from(!code);
        let level = |b: bool| if b { 1.0 } else { -1.0 };
        let dots = |n: u32| (0..n).map(|i| i % 2 == 0);
        let mut out: Vec<(f32, u32)> = (0..64)
            .rev()
            .map(|i| sync >> i & 1 == 0)
            .chain(dots(16))
            .chain(bits_of(checked(number << 8)))
            .map(|b| (level(b), 1600))
            .collect();
        out.extend(dots(baud / 40).map(|b| (level(b), baud)));
        let coded: Vec<Vec<Vec<bool>>> = phases
            .iter()
            .map(|p| p.iter().map(|&w| bits_of(w)).collect())
            .collect();
        for k in 0..WORDS * 32 {
            let bit = |p: usize| coded[p][k / 256 * 8 + k % 8][k % 256 / 8];
            for turn in 0..baud as usize / 1600 {
                let v = if four {
                    let size = if bit(2 * turn + 1) { 1.0 / 3.0 } else { 1.0 };
                    level(bit(2 * turn)) * size
                } else {
                    level(bit(turn))
                };
                out.push((v, baud));
            }
        }
        out
    }

    /// `ppm`: error del reloj.
    fn hear(
        symbols: &[(f32, u32)],
        sign: f32,
        center: f32,
        noise_hz: f32,
        ppm: f64,
    ) -> Vec<Decoded> {
        let quiet = noise(20_000, 3_000.0);
        let mut hz = quiet.clone();
        let mut edge = 0.0;
        for &(v, baud) in symbols {
            let from = edge as usize;
            edge += RATE / f64::from(baud) * (1.0 + ppm * 1e-6);
            let f = center + sign * v * DEVIATION;
            hz.extend(std::iter::repeat_n(f, edge as usize - from));
        }
        let n = noise(hz.len(), noise_hz);
        for (a, n) in hz.iter_mut().zip(n).skip(quiet.len()) {
            *a += n;
        }
        hz.extend(quiet.iter().cycle().take(100_000));
        let mut flex = Flex::new(RATE, 0);
        let mut events = receive(&mut flex, &hz);
        flex.finish(&mut events);
        messages(events)
    }

    fn messages(events: Vec<Event>) -> Vec<Decoded> {
        events
            .into_iter()
            .map(|e| match e {
                Event::Message(d) => *d,
                e => panic!("{e:?}"),
            })
            .collect()
    }

    fn summary(list: &[Decoded]) -> Vec<(String, String, String)> {
        list.iter()
            .map(|d| {
                let kind = d.pager.as_ref().unwrap()["kind"].as_str().unwrap();
                (d.callee.clone().unwrap(), kind.into(), d.msg.clone())
            })
            .collect()
    }

    fn expected(list: &[(u32, &str, &str)]) -> Vec<(String, String, String)> {
        list.iter()
            .map(|&(a, k, m)| (format!("{a:07}"), k.into(), m.into()))
            .collect()
    }

    fn short(address: u32) -> Vec<u32> {
        vec![address + 0x8000]
    }

    #[test]
    fn addresses() {
        assert_eq!(address(1_120_103 + 0x8000, None), (Some(1_120_103), 1));
        assert_eq!(address(0, None), (None, 1));
        assert_eq!(address(0x1F_FFFF, None), (None, 1));
        // Una segunda palabra sola no es una dirección.
        assert_eq!(address(0x1E_0001, None), (None, 1));
        // La primera de cada juego de las largas.
        assert_eq!(address(1, Some(0x1F_FFFE)), (Some(2_101_249), 2));
        assert_eq!(address(1, Some(0x1E_0001)), (Some(1_075_843_073), 2));
        assert_eq!(
            address(0x1F_7FFF, Some(0x1E_0001)),
            (Some(3_223_326_719), 2)
        );
        assert_eq!(address(0x1F_FFFE, Some(0x1F_0000)), (None, 2));
        assert_eq!(address(1, None), (None, 2));
    }

    #[test]
    fn reads_every_speed() {
        // "29U45-7", con los dos primeros bits para el control.
        let mut number = vec![0; 2];
        for (i, d) in [2, 9, 11, 4, 5, 13, 7, 12, 12, 12].into_iter().enumerate() {
            for b in 0..4 {
                let at = 2 + 4 * i + b;
                number[at / 21] |= (d >> b & 1) << (at % 21);
            }
        }
        for (mode, count, bps, center, sign) in [
            (0, 1, 1600, 500.0, 1.0),
            (1, 2, 3200, -500.0, -1.0),
            (2, 2, 3200, 300.0, 1.0),
            (3, 4, 6400, 0.0, 1.0),
        ] {
            let mut phases = Vec::new();
            let mut want = Vec::new();
            for n in 0..count {
                let hello = format!("Fase {n}: hola");
                phases.push(phase(&[
                    (short(100 + n), 5, text(&hello, 1, 3, false)),
                    (short(200 + n), 3, number.clone()),
                    (vec![1, 0x1F_FFFE], 5, text("Direccion larga", 2, 3, false)),
                    (short(300 + n), 2, vec![checked(2 << 4 | 0xCCC << 9)]),
                ]));
                want.extend(expected(&[
                    (100 + n, "text", &hello),
                    (200 + n, "numeric", "29U45-7"),
                    (2_101_249, "text", "Direccion larga"),
                    (300 + n, "tone", ""),
                ]));
            }
            for ppm in [0.0, 60.0, -60.0] {
                let list = hear(&frame(mode, 5, &phases), sign, center, 900.0, ppm);
                assert_eq!(summary(&list), want, "modo {mode}, {ppm} ppm");
                assert!(
                    list.iter()
                        .all(|d| d.pager.as_ref().unwrap()["baud"] == bps)
                );
            }
        }
    }

    #[test]
    fn groups_and_long_messages() {
        let join = |slot: u32, frame: u32| vec![checked(1 << 4 | frame << 10 | slot << 17)];
        let frames = [
            phase(&[
                (short(1_420_033), 1, join(4, 8)),
                (short(1_420_999), 1, join(4, 8)),
                (short(50), 5, text("Esto sigue ", 9, 3, true)),
            ]),
            phase(&[
                (short(2_029_572), 5, text("Para los dos", 1, 3, false)),
                (short(50), 5, text("en otra ", 9, 0, true)),
            ]),
            phase(&[
                (short(50), 5, text("trama", 9, 1, false)),
                (short(2_029_572), 5, text("Otro", 1, 3, false)),
                (short(60), 5, text("sin comienzo", 3, 2, false)),
                (short(70), 5, text("sin final", 3, 3, true)),
            ]),
        ];
        let air: Vec<_> = (7..)
            .zip(frames)
            .flat_map(|(n, p)| frame(0, n, &[p]))
            .collect();
        let list = hear(&air, 1.0, 0.0, 900.0, 0.0);
        assert_eq!(
            summary(&list),
            expected(&[
                (2_029_572, "text", "Para los dos"),
                (50, "text", "Esto sigue en otra trama"),
                (2_029_572, "text", "Otro"),
                (60, "text", "\u{FFFD}sin comienzo"),
                (70, "text", "sin final\u{FFFD}"),
            ])
        );
        let group = |i: usize| list[i].pager.as_ref().unwrap()["group"].clone();
        assert_eq!(group(0), serde_json::json!(["1420033", "1420999"]));
        assert_eq!(group(2), serde_json::Value::Null);
    }

    #[test]
    fn a_wrong_sum_distrusts_corrected_words() {
        let w = |clean| Some(Word { data: 1, clean });
        let mut words = [w(true), w(false)];
        distrust(&mut words, Some(true));
        assert!(words[1].is_some());
        distrust(&mut words, Some(false));
        assert!(words[0].is_some() && words[1].is_none());
    }

    #[test]
    fn a_cut_signal_and_noise_invent_nothing() {
        let page = phase(&[(
            short(9),
            5,
            text("Mensaje que se corta por la mitad", 1, 3, false),
        )]);
        let whole = frame(3, 5, &vec![page; 4]);
        for part in [160, 400, 900, 3_000] {
            for d in hear(&whole[..part], 1.0, 0.0, 0.0, 0.0) {
                assert_eq!(d.callee.as_deref(), Some("0000009"), "{d:?}");
            }
        }
        let hz = noise(20 * RATE as usize, 5_000.0);
        assert_eq!(receive(&mut Flex::new(RATE, 0), &hz), vec![]);
    }

    /// `FLEX_FILE`: una grabación (ver `recording`); `FLEX_SCALE`: a cuántos Hz equivale cada unidad.
    #[test]
    #[ignore = "necesita una grabación"]
    fn real_recording() {
        let path = std::env::var("FLEX_FILE").unwrap();
        let scale = std::env::var("FLEX_SCALE").map_or(1.0, |s| s.parse().unwrap());
        let mut hz = recording(&path, scale);
        hz.extend([0.0; 60_000]);
        for d in messages(receive(&mut Flex::new(RATE, 0), &hz)) {
            println!("{} {} {:?}", d.callee.unwrap(), d.pager.unwrap(), d.msg);
        }
    }
}
