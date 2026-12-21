//! POCSAG (mensajes de pagers): FSK de dos tonos a 512, 1200 o 2400 bits por segundo; se
//! prueban las tres velocidades a la vez.
//!
//! Tras cada sincronismo vienen 16 palabras de 32 bits: 21 de datos y 11 que corrigen hasta dos
//! errores. Una palabra de dirección dice para quién es, y las de datos que siguen traen el
//! mensaje, en números (4 bits) o en letras (7 bits).

use super::DigitalMode;
use super::fec::{cyclic, to_u32};
use super::fsk::{Finder, Signal, Sync, two_level};
use super::voice::{Event, Protocol};
use rsdr_core::protocol::Decoded;
use serde::Serialize;

const BAUDS: [u32; 3] = [512, 1200, 2400];
const SYNC_WORD: u32 = 0x7CD2_15D8;
/// Relleno, cuando no hay mensaje.
const IDLE: u32 = 0x7A89_C197;
const WORD: usize = 32;
/// Palabras de cada tanda, después del sincronismo.
const WORDS: usize = 16;
/// Desviación normal (Hz). Los bits en 1 van en la frecuencia más baja.
const DEVIATION: f32 = 4_500.0;
const MIN_MATCH: f32 = 0.85;
/// Palabras seguidas ilegibles antes de dar el mensaje por terminado.
const MAX_BAD: u32 = 2;
/// Letra que no se pudo leer.
pub const LOST: char = '\u{FFFD}';

/// Los 21 bits de datos con su corrección de errores y la paridad.
pub fn encode(data: u32) -> u32 {
    cyclic(data, 0x769, 10)
}

/// Corrige hasta dos errores. `None` si tiene más.
pub fn correct(word: u32) -> Option<u32> {
    let syndrome = |w: u32| encode(w >> 11) ^ w;
    let s = syndrome(word);
    if s == 0 {
        return Some(word);
    }
    // Es lineal: la suma de dos errores da la suma de lo que daría cada uno.
    let one: Vec<u32> = (0..32).map(|i| syndrome(1 << i)).collect();
    (0..32).find_map(|i| {
        let rest = s ^ one[i];
        if rest == 0 {
            return Some(word ^ 1 << i);
        }
        let j = (i + 1..32).find(|&j| one[j] == rest)?;
        Some(word ^ 1 << i ^ 1 << j)
    })
}

/// Un mensaje que se está recibiendo.
struct Page {
    address: u32,
    function: u8,
    /// 20 bits por palabra; `None` si no se pudo leer.
    words: Vec<Option<u32>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// Solo el aviso, sin mensaje.
    Tone,
    Numeric,
    Text,
    /// Datos para un programa (FLEX).
    Binary,
}

impl Page {
    /// Grupos de `size` bits, con el primero que llega como el menos importante.
    fn groups(&self, size: usize) -> Vec<Option<u8>> {
        let bits: Vec<Option<bool>> = self
            .words
            .iter()
            .flat_map(|w| (0..20).rev().map(move |i| w.map(|w| w >> i & 1 == 1)))
            .collect();
        bits.chunks_exact(size)
            .map(|c| {
                c.iter()
                    .rev()
                    .try_fold(0, |v, b| b.map(|b| v << 1 | u8::from(b)))
            })
            .collect()
    }

    fn numeric(&self) -> String {
        let s: String = self
            .groups(4)
            .into_iter()
            .map(|v| v.map_or(LOST, |v| b"0123456789*U -)("[usize::from(v)] as char))
            .collect();
        s.trim_end().to_string()
    }

    fn text(&self) -> String {
        let mut chars = self.groups(7);
        // Al final hay relleno, y marcas de fin de mensaje.
        while matches!(chars.last(), Some(Some(0 | 3 | 4 | 10 | 13 | 0x17 | 0x20))) {
            chars.pop();
        }
        chars
            .into_iter()
            .map(|c| c.map_or(LOST, char::from))
            .collect()
    }

    /// El mensaje, y si es de números o de letras. La función lo sugiere, pero cada red la usa a
    /// su manera: si así no tiene sentido y de la otra forma sí, es de la otra.
    fn read(&self) -> (Kind, String) {
        if self.words.is_empty() {
            return (Kind::Tone, String::new());
        }
        let (numeric, text) = (self.numeric(), self.text());
        let good_numeric = !numeric.contains(['*', 'U', ')', '(']);
        let good_text =
            !text.is_empty() && !text.contains(|c: char| c.is_control() && !"\r\n\t".contains(c));
        let is_text = if self.function == 0 {
            good_text && !good_numeric
        } else {
            good_text || !good_numeric
        };
        if is_text {
            let clean = text.chars().filter(|c| !c.is_control() || *c == '\n');
            (Kind::Text, clean.collect::<String>().trim().to_string())
        } else {
            (Kind::Numeric, numeric)
        }
    }
}

/// Receptor de una de las velocidades.
struct Receiver {
    baud: u32,
    signal: Signal,
    finder: Finder,
    /// Sincronismo de la tanda en curso.
    track: Option<Sync>,
    page: Option<Page>,
    bad: u32,
}

impl Receiver {
    fn new(rate: f64, baud: u32) -> Self {
        let signal = Signal::two_level(rate, f64::from(baud));
        let pattern = two_level(u64::from(!SYNC_WORD), WORD);
        Self {
            baud,
            finder: Finder::new(vec![pattern], DEVIATION, MIN_MATCH),
            signal,
            track: None,
            page: None,
            bad: 0,
        }
    }

    fn has(&self, at: f64, bits: usize) -> bool {
        at + (bits as f64 + 2.0) * self.signal.sps < self.signal.end()
    }

    /// Palabra número `n` desde el sincronismo.
    fn word(&self, s: &Sync, n: usize) -> u32 {
        !to_u32(&self.signal.binary(s, s.at, (n * WORD) as i32, WORD))
    }

    fn push(&mut self, hz: &[f32], out: &mut Vec<(u32, Page)>) {
        self.signal.push(hz);
        self.finder.search(&self.signal);
        let sps = self.signal.sps;
        let near = 2.0 * sps;
        loop {
            let Some(s) = self.track else {
                match self.finder.found.pop_front() {
                    Some(s) => self.track = Some(s),
                    None => break,
                }
                continue;
            };
            // La tanda entera y el sincronismo que sigue.
            if !self.has(s.at, (WORDS + 2) * WORD + 4) {
                break;
            }
            for n in 0..WORDS {
                let word = self.word(&s, n + 1);
                self.on_word(n, word, out);
            }
            let next = s.at + ((WORDS + 1) * WORD) as f64 * sps;
            while self
                .finder
                .found
                .front()
                .is_some_and(|f| f.at < next - near)
            {
                self.finder.found.pop_front();
            }
            self.track = match self.finder.found.front() {
                Some(f) if f.at < next + near => self.finder.found.pop_front(),
                _ => {
                    let s = Sync { at: next, ..s };
                    ((self.word(&s, 0) ^ SYNC_WORD).count_ones() <= 4).then_some(s)
                }
            };
            if self.track.is_none() {
                self.finish(out);
            }
        }
        let keep = ((WORDS + 4) * WORD) as f64 * sps;
        self.signal.drop_before(self.signal.end() - keep);
    }

    fn on_word(&mut self, n: usize, word: u32, out: &mut Vec<(u32, Page)>) {
        // Uno de cada cuatro grupos de bits al azar parece corregible: después de una palabra
        // ilegible solo se cree en las que llegan sin errores, hasta que aparezca una.
        let Some(word) = correct(word).filter(|&w| self.bad == 0 || w == word) else {
            self.bad += 1;
            match &mut self.page {
                Some(p) if self.bad <= MAX_BAD => p.words.push(None),
                _ => self.finish(out),
            }
            return;
        };
        self.bad = 0;
        if word == IDLE {
            self.finish(out);
        } else if word >> 31 == 0 {
            self.finish(out);
            self.page = Some(Page {
                // Los tres últimos bits son el lugar en la tanda.
                address: ((word >> 13) << 3) | (n as u32 / 2),
                function: (word >> 11 & 3) as u8,
                words: Vec::new(),
            });
        } else if let Some(p) = &mut self.page {
            p.words.push(Some(word >> 11 & 0xF_FFFF));
        }
    }

    fn finish(&mut self, out: &mut Vec<(u32, Page)>) {
        if let Some(mut p) = self.page.take() {
            let whole = p.words.len();
            // Lo ilegible del final no era del mensaje.
            while p.words.last() == Some(&None) {
                p.words.pop();
            }
            // Casi todo ilegible: era ruido después de una señal que se cortó.
            let lost = p.words.iter().filter(|w| w.is_none()).count();
            if p.words.len() < whole && p.words.len() < 2 || lost * 2 > p.words.len() {
                return;
            }
            out.push((self.baud, p));
        }
    }
}

/// Decodificador de un canal, a partir de la frecuencia instantánea en Hz.
pub struct Pocsag {
    receivers: Vec<Receiver>,
    freq: u64,
    now: i64,
}

impl Pocsag {
    pub fn new(rate: f64, freq: u64) -> Self {
        Self {
            receivers: BAUDS.iter().map(|&b| Receiver::new(rate, b)).collect(),
            freq,
            now: 0,
        }
    }

    fn deliver(&self, pages: Vec<(u32, Page)>, out: &mut Vec<Event>) {
        out.extend(pages.into_iter().map(|(baud, page)| {
            let (kind, msg) = page.read();
            Event::Message(Box::new(Decoded {
                mode: DigitalMode::Pocsag.name().into(),
                time: self.now,
                freq: self.freq,
                msg,
                callee: Some(format!("{:07}", page.address)),
                pager: Some(serde_json::json!({
                    "kind": kind,
                    "function": page.function,
                    "baud": baud,
                })),
                ..Default::default()
            }))
        }));
    }
}

impl Protocol for Pocsag {
    fn push(&mut self, hz: &[f32], now: i64, out: &mut Vec<Event>) {
        self.now = now;
        let mut pages = Vec::new();
        for r in &mut self.receivers {
            r.push(hz, &mut pages);
        }
        self.deliver(pages, out);
    }

    fn finish(&mut self, out: &mut Vec<Event>) {
        let mut pages = Vec::new();
        for r in &mut self.receivers {
            r.finish(&mut pages);
        }
        self.deliver(pages, out);
    }
}

#[cfg(test)]
mod tests {
    use super::super::fec::testing::to_bits;
    use super::super::fsk::testing::*;
    use super::super::voice::testing::receive;
    use super::*;

    /// Palabras de datos con grupos de `size` bits, el menos importante primero.
    fn data(values: &[u8], size: usize, fill: u8) -> Vec<u32> {
        let mut bits: Vec<bool> = values
            .iter()
            .flat_map(|v| (0..size).map(move |i| v >> i & 1 == 1))
            .collect();
        let mut pad = (0..size).map(|i| fill >> i & 1 == 1).cycle();
        while !bits.len().is_multiple_of(20) {
            bits.push(pad.next().unwrap());
        }
        bits.chunks(20)
            .map(|c| encode(1 << 20 | to_u32(c)))
            .collect()
    }

    /// Transmisión entera: comienzo, y las tandas con cada mensaje en su lugar.
    fn transmission(pages: &[(u32, u8, Vec<u32>)]) -> Vec<bool> {
        let mut words = Vec::new();
        for (address, function, message) in pages {
            while words.len() % 16 / 2 != (address & 7) as usize {
                words.push(IDLE);
            }
            words.push(encode((address >> 3) << 2 | u32::from(*function)));
            words.extend(message);
            words.push(IDLE);
        }
        while !words.len().is_multiple_of(16) {
            words.push(IDLE);
        }
        let mut bits: Vec<bool> = (0..576).map(|i| i % 2 == 0).collect();
        for batch in words.chunks(16) {
            bits.extend(to_bits(SYNC_WORD, 32));
            bits.extend(batch.iter().flat_map(|&w| to_bits(w, 32)));
        }
        bits
    }

    fn hear(bits: &[bool], baud: f64, sign: f32, center: f32, noise_hz: f32) -> Vec<Decoded> {
        let quiet = noise(20_000, 3_000.0);
        let mut hz = quiet.clone();
        let sps = RATE / baud;
        let n = noise((bits.len() as f64 * sps) as usize, noise_hz);
        hz.extend(n.iter().enumerate().map(|(i, n)| {
            let one = bits[((i as f64 / sps) as usize).min(bits.len() - 1)];
            n + center + sign * if one { -DEVIATION } else { DEVIATION }
        }));
        hz.extend(quiet.iter().cycle().take(100_000));
        messages(receive(&mut Pocsag::new(RATE, 0), &hz))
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

    #[test]
    fn known_words() {
        assert_eq!(encode(IDLE >> 11), IDLE);
        assert_eq!(encode(SYNC_WORD >> 11), SYNC_WORD);
    }

    #[test]
    fn corrects_two_errors_and_rejects_three() {
        for i in 0..32 {
            for j in 0..32 {
                assert_eq!(correct(IDLE ^ (1 << i | 1 << j)), Some(IDLE));
                for k in (0..32).filter(|&k| i < j && j < k) {
                    assert_eq!(correct(IDLE ^ (1 << i | 1 << j | 1 << k)), None);
                }
            }
        }
    }

    #[test]
    fn reads_every_kind_at_every_speed() {
        let long = "Prueba larga, con mas de una tanda: ".repeat(4) + "fin";
        let pages = [
            (1_234_567, 3, data(b"Hola, pager\x04", 7, 0)),
            (89, 0, data(&[2, 9, 11, 4, 5, 6, 13, 7], 4, 12)),
            (2_097_151, 1, vec![]),
            (4_000, 3, data(long.as_bytes(), 7, 0)),
        ];
        let want = [
            ("1234567", "text", "Hola, pager"),
            ("0000089", "numeric", "29U456-7"),
            ("2097151", "tone", ""),
            ("0004000", "text", long.as_str()),
        ]
        .map(|(a, k, m)| (a.to_string(), k.to_string(), m.to_string()));
        let bits = transmission(&pages);
        for (baud, sign, center) in [
            (512.0, 1.0, 0.0),
            (1200.0, -1.0, 1_000.0),
            (2400.0, 1.0, -1_000.0),
        ] {
            let list = hear(&bits, baud, sign, center, 1_500.0);
            assert_eq!(summary(&list), want, "{baud}");
            assert!(
                list.iter()
                    .all(|d| d.pager.as_ref().unwrap()["baud"] == baud as u32)
            );
        }
    }

    #[test]
    fn unreadable_words_leave_a_gap() {
        let mut page = data(b"uno dos tres cuatro", 7, 0);
        page[2] ^= 0b10101 << 14;
        let list = hear(&transmission(&[(8, 3, page)]), 1200.0, 1.0, 0.0, 0.0);
        assert_eq!(list.len(), 1);
        assert!(list[0].msg.starts_with("uno d"), "{:?}", list[0].msg);
        assert!(list[0].msg.ends_with(" cuatro"));
        assert!(list[0].msg.contains(LOST));
    }

    #[test]
    fn the_content_decides_when_the_function_misleads() {
        let page = |function, words: Vec<u32>| Page {
            address: 0,
            function,
            words: words
                .into_iter()
                .map(|w| Some(w >> 11 & 0xF_FFFF))
                .collect(),
        };
        let text = data(b"Alarma en planta 2", 7, 0);
        assert_eq!(
            page(0, text).read(),
            (Kind::Text, "Alarma en planta 2".into())
        );
        let number = data(&[4, 5, 1, 0, 2, 2, 3, 3, 0, 1], 4, 12);
        assert_eq!(page(2, number).read(), (Kind::Numeric, "4510223301".into()));
    }

    #[test]
    fn a_cut_signal_does_not_invent_messages() {
        let bits = transmission(&[(8, 3, data(b"Corte", 7, 0))]);
        // Comienzo, sincronismo y las primeras cinco palabras: lo demás es ruido.
        let cut = &bits[..576 + 6 * 32];
        let mut invented = 0;
        for k in 0..12 {
            // Con distinto largo cambia el ruido que sigue.
            let mut bits = cut.to_vec();
            let rest = noise(1_000 + 37 * k, 1.0);
            bits.extend(rest[37 * k..].iter().map(|&x| x > 0.0));
            let list = hear(&bits, 1200.0, 1.0, 0.0, 0.0);
            assert_eq!(list[0].msg, "Corte");
            invented += list.len() - 1;
        }
        assert_eq!(invented, 0);
    }

    #[test]
    fn noise_gives_nothing() {
        let hz = noise(20 * RATE as usize, 5_000.0);
        assert_eq!(receive(&mut Pocsag::new(RATE, 0), &hz), vec![]);
    }

    /// `POCSAG_FILE`: una grabación (ver `recording`); `POCSAG_SCALE`: a cuántos Hz equivale cada unidad.
    #[test]
    #[ignore = "necesita una grabación"]
    fn real_recording() {
        let path = std::env::var("POCSAG_FILE").unwrap();
        let scale = std::env::var("POCSAG_SCALE").map_or(1.0, |s| s.parse().unwrap());
        let mut hz = recording(&path, scale);
        hz.extend([0.0; 60_000]);
        for d in messages(receive(&mut Pocsag::new(RATE, 0), &hz)) {
            println!("{} {} {:?}", d.callee.unwrap(), d.pager.unwrap(), d.msg);
        }
    }
}
