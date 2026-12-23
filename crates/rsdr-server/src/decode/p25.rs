//! P25 fase 1 (APCO-25): la radio digital de policías, bomberos y servicios de América y Oceanía, en canales de
//! 12,5 kHz a 4800 símbolos por segundo.
//!
//! Cada trama empieza con un sincronismo y un aviso (NID) con el código de la red (NAC) y qué trae: voz de a nueve
//! tramas de 20 ms con quién habla o con qué se cifró, un final, o los mensajes del canal de control, que dicen a
//! qué frecuencia va cada llamada. La fase 2, que reparte el canal en dos tiempos, no está: de ella solo se ven las
//! llamadas que anuncia el canal de control.

use super::DigitalMode;
use super::codec::IMBE_7200;
use super::fec::{golay_24_12, nearest, to_bytes, to_u32};
use super::fsk::{Finder, Signal, Sync, symbols};
use super::voice::{Event, Protocol, end_call, new_call};
use rsdr_core::protocol::CallInfo;
use std::sync::LazyLock;

const SYNC_WORD: u64 = 0x5575_F5FF_77FF;
/// Símbolos del sincronismo y del aviso.
const SYNC: usize = 24;
const NID: usize = 32;
/// La trama más larga, con sus símbolos de estado.
const LONGEST: usize = 864;
/// Uno de cada tantos símbolos dice si el canal está ocupado, y no es parte del mensaje.
const STATUS: usize = 36;
/// Parecido mínimo del sincronismo.
const MIN_MATCH: f32 = 0.85;
/// Una asignación que deja de repetirse durante este tiempo (ms) terminó.
const ASSIGNED: i64 = 4_000;
/// Sin tramas durante este tiempo (ms), la señal se fue.
const SILENCE: i64 = 1_000;
/// Algoritmo de cifrado que quiere decir que no hay.
const CLEAR: u8 = 0x80;

/// Bits donde empieza cada trama de voz y cada grupo de cuatro palabras de señalización, después del aviso.
const VOICE: [usize; 9] = [0, 144, 328, 512, 696, 880, 1064, 1248, 1424];
const WORDS: [usize; 6] = [288, 472, 656, 840, 1024, 1208];

/// El campo de 64 elementos (x⁶ + x + 1): potencias y logaritmos.
static FIELD: LazyLock<([u8; 126], [u8; 64])> = LazyLock::new(|| {
    let (mut exp, mut log) = ([0; 126], [0; 64]);
    let mut x = 1u8;
    for i in 0..63 {
        (exp[i], exp[i + 63], log[usize::from(x)]) = (x, x, i as u8);
        x = x << 1 ^ if x & 0x20 != 0 { 0x43 } else { 0 };
    }
    (exp, log)
});

fn mul(a: u8, b: u8) -> u8 {
    if a == 0 || b == 0 {
        return 0;
    }
    let (exp, log) = &*FIELD;
    exp[usize::from(log[usize::from(a)]) + usize::from(log[usize::from(b)])]
}

/// α elevado a `n`.
fn power(n: usize) -> u8 {
    FIELD.0[n % 63]
}

fn inverse(a: u8) -> u8 {
    power(63 - usize::from(FIELD.1[usize::from(a)]))
}

/// Reed-Solomon de palabras de 6 bits con `roots` de control, las últimas. Sirve también para el código del aviso,
/// que es de bits. Dice cuántas corrigió, o nada si no se puede.
fn correct(block: &mut [u8], roots: usize) -> Option<usize> {
    let n = block.len();
    let check = |block: &[u8]| -> Vec<u8> {
        (1..=roots)
            .map(|r| block.iter().fold(0, |v, &c| mul(v, power(r)) ^ c))
            .collect()
    };
    let s = check(block);
    if s.iter().all(|v| *v == 0) {
        return Some(0);
    }
    // Berlekamp-Massey: el polinomio que marca los lugares con error.
    let (mut locator, mut before) = (vec![1u8], vec![1u8]);
    let (mut errors, mut last, mut shift) = (0, 1u8, 1);
    for i in 0..roots {
        let gap = (0..locator.len().min(i + 1)).fold(0, |v, k| v ^ mul(locator[k], s[i - k]));
        if gap == 0 {
            shift += 1;
            continue;
        }
        let factor = mul(gap, inverse(last));
        let old = locator.clone();
        locator.resize(locator.len().max(before.len() + shift), 0);
        for (k, &b) in before.iter().enumerate() {
            locator[k + shift] ^= mul(factor, b);
        }
        if 2 * errors <= i {
            (errors, before, last, shift) = (i + 1 - errors, old, gap, 1);
        } else {
            shift += 1;
        }
    }
    if errors > roots / 2 {
        return None;
    }
    // Los valores (Forney).
    let values: Vec<u8> = (0..roots)
        .map(|i| (0..locator.len().min(i + 1)).fold(0, |v, k| v ^ mul(locator[k], s[i - k])))
        .collect();
    let mut found = 0;
    for place in 0..63 {
        let x = (63 - place) % 63;
        let at = |p: &[u8]| {
            p.iter()
                .enumerate()
                .fold(0, |v, (k, &c)| v ^ mul(c, power(x * k)))
        };
        if at(&locator) != 0 {
            continue;
        }
        let slope = locator
            .iter()
            .enumerate()
            .skip(1)
            .step_by(2)
            .fold(0, |v, (k, &c)| v ^ mul(c, power(x * (k - 1))));
        if place >= n || slope == 0 {
            return None;
        }
        block[n - 1 - place] ^= mul(at(&values), inverse(slope));
        found += 1;
    }
    (found == errors && check(block).iter().all(|v| *v == 0)).then_some(found)
}

/// Código de Hamming de 6 bits en 10.
fn hamming_10_6(v: u32) -> u32 {
    [0x20E, 0x10D, 0x08B, 0x047, 0x023, 0x01C]
        .iter()
        .enumerate()
        .filter(|(i, _)| v >> (5 - i) & 1 == 1)
        .fold(0, |c, (_, g)| c ^ g)
}

/// El código de Golay de 6 bits en 18: el de 24, sin los seis primeros.
fn golay_18_6(v: u32) -> u32 {
    golay_24_12(v)
}

/// Palabras de 6 bits a bytes.
fn pack(words: &[u8]) -> Vec<u8> {
    let bits: Vec<bool> = words
        .iter()
        .flat_map(|w| (0..6).rev().map(move |i| w >> i & 1 == 1))
        .collect();
    to_bytes(&bits[..bits.len() / 8 * 8])
}

/// El aviso: código de la red y tipo de trama.
fn read_nid(bits: &[bool]) -> Option<(u16, u8)> {
    let mut word: Vec<u8> = bits[..63].iter().map(|b| u8::from(*b)).collect();
    correct(&mut word, 22)?;
    if word.iter().any(|v| *v > 1) {
        return None;
    }
    let v = word[..16].iter().fold(0u16, |v, &b| v << 1 | u16::from(b));
    Some((v >> 4, v as u8 & 0xF))
}

/// El código en rejilla (tasa 1/2) de los mensajes de control: 98 símbolos a 12 bytes, con cuánto se parecen.
fn trellis(soft: &[f32]) -> Vec<u8> {
    /// Los dos símbolos que se mandan al pasar de un estado a otro.
    const PAIRS: [[[f32; 2]; 4]; 4] = {
        const A: f32 = 1.0; // 00
        const B: f32 = 3.0; // 01
        const C: f32 = -1.0; // 10
        const D: f32 = -3.0; // 11
        [
            [[A, C], [D, A], [A, B], [D, D]],
            [[D, C], [A, A], [D, B], [A, D]],
            [[C, B], [B, D], [C, C], [B, A]],
            [[B, B], [C, D], [B, C], [C, A]],
        ]
    };
    let place = |i: usize| {
        // De a pares, por columnas: 13 en la primera y 12 en las otras.
        let (pair, half) = (i / 2, i % 2);
        let (column, row) = (pair % 4, pair / 4);
        2 * (row + [0, 13, 25, 37][column]) + half
    };
    let mut cost = [0.0, f32::MAX, f32::MAX, f32::MAX];
    let mut from = Vec::with_capacity(49);
    for stage in 0..49 {
        let (a, b) = (soft[place(2 * stage)], soft[place(2 * stage + 1)]);
        let mut next = [f32::MAX; 4];
        let mut back = [0u8; 4];
        for (state, pairs) in PAIRS.iter().enumerate() {
            for (to, [x, y]) in pairs.iter().enumerate() {
                let c = cost[state] + (a - x).powi(2) + (b - y).powi(2);
                if c < next[to] {
                    (next[to], back[to]) = (c, state as u8);
                }
            }
        }
        cost = next;
        from.push(back);
    }
    // El último par solo cierra el código.
    let mut state = usize::from(from[48][0]);
    let mut dibits = [0u8; 48];
    for i in (0..48).rev() {
        dibits[i] = state as u8;
        state = usize::from(from[i][state]);
    }
    dibits
        .chunks(4)
        .map(|c| c.iter().fold(0, |v, d| v << 2 | d))
        .collect()
}

/// Control de un mensaje de 12 bytes: los dos últimos.
fn crc_ok(b: &[u8]) -> bool {
    let crc = b[..10].iter().fold(0u16, |c, &b| {
        (0..8).fold(c ^ u16::from(b) << 8, |c, _| {
            if c >> 15 == 1 {
                c << 1 ^ 0x1021
            } else {
                c << 1
            }
        })
    });
    !crc == u16::from_be_bytes([b[10], b[11]])
}

/// Qué se sabe de quién habla.
#[derive(Clone, Debug, Default, PartialEq)]
struct Link {
    from: u32,
    to: u32,
    group: bool,
    /// Prioridad, cifrado y emergencia.
    options: u8,
}

impl Link {
    /// De los 9 bytes que se repiten durante la voz.
    fn read(b: &[u8]) -> Option<Self> {
        // El primer bit dice que está cifrado, y el fabricante tiene que ser el estándar (o Motorola, que lo sigue).
        if b[0] >> 7 == 1 || !matches!(b[1], 0 | 1 | 0x90) {
            return None;
        }
        let from = be(&b[6..9]);
        match b[0] & 0x3F {
            0 => Some(Self {
                from,
                to: be(&b[4..6]),
                group: true,
                options: b[2],
            }),
            3 if b[1] < 2 => Some(Self {
                from,
                to: be(&b[3..6]),
                group: false,
                options: b[2],
            }),
            _ => None,
        }
    }
}

fn be(b: &[u8]) -> u32 {
    b.iter().fold(0, |v, &x| v << 8 | u32::from(x))
}

/// Un grupo de canales: frecuencia del primero, separación y en cuántos tiempos se reparte cada uno.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Plan {
    base: u64,
    spacing: u64,
    slots: u16,
}

pub struct P25 {
    signal: Signal,
    finder: Finder,
    /// Hasta dónde llega la última trama leída.
    done: f64,
    nac: Option<u16>,
    on: bool,
    call: Option<CallInfo>,
    /// Cifrado: lo dice el comienzo, y se repite cada dos tramas de voz.
    encrypted: Option<bool>,
    plans: [Option<Plan>; 16],
    /// Red a la que pertenece.
    system: Option<String>,
    /// Llamadas asignadas en el canal de control, y cuándo se avisaron por última vez.
    assigned: Vec<(CallInfo, i64)>,
    freq: u64,
    now: i64,
    heard: i64,
}

impl P25 {
    pub fn new(rate: f64, freq: u64) -> Self {
        Self {
            signal: Signal::integrated(rate, 4_800.0),
            finder: Finder::new(vec![symbols(SYNC_WORD, SYNC)], 600.0, MIN_MATCH),
            done: 0.0,
            nac: None,
            on: false,
            call: None,
            encrypted: None,
            plans: [None; 16],
            system: None,
            assigned: Vec::new(),
            freq,
            now: 0,
            heard: 0,
        }
    }

    fn on_frame(&mut self, s: Sync, out: &mut Vec<Event>) {
        let sps = self.signal.sps;
        // Los símbolos sin los de estado.
        let read = |count: usize| -> Vec<f32> {
            self.signal
                .track(&s, s.at, count)
                .into_iter()
                .enumerate()
                .filter(|(i, _)| i % STATUS != STATUS - 1)
                .map(|(_, v)| v)
                .collect()
        };
        let bits = |soft: &[f32]| -> Vec<bool> {
            soft.iter()
                .flat_map(|v| [*v < 0.0, v.abs() > 2.0])
                .collect()
        };
        let head = read(SYNC + NID + 1);
        let Some((nac, kind)) = read_nid(&bits(&head[SYNC..])) else {
            return;
        };
        let length = match kind {
            0x0 => 396,
            0x3 => 72,
            0x5 | 0xA => LONGEST,
            0x7 => 360,
            0xC => 180,
            0xF => 216,
            _ => return,
        };
        let soft = read(length).split_off(SYNC + NID);
        let bits = bits(&soft);
        let mut blocks = 1;
        self.heard = self.now;
        if !self.on || self.nac != Some(nac) {
            (self.on, self.nac) = (true, Some(nac));
            out.push(Event::Signal {
                on: true,
                color: Some(nac),
            });
        }
        match kind {
            0x0 => self.on_header(&bits, out),
            0x5 | 0xA => self.on_voice(kind == 0x5, &bits, out),
            0x7 => {
                for block in soft.as_chunks::<98>().0 {
                    let m = trellis(block);
                    if !crc_ok(&m) {
                        break;
                    }
                    self.on_control(&m, out);
                    if m[0] >> 7 == 1 {
                        break;
                    }
                    blocks += 1;
                }
            }
            0x3 | 0xF => {
                if kind == 0xF
                    && self.call.is_some()
                    && let Some(link) = read_words(&bits).and_then(|b| Link::read(&b))
                {
                    self.update(&link, out);
                }
                end_call(&mut self.call, self.now, out);
                self.encrypted = None;
            }
            _ => {}
        }
        let length = if kind == 0x7 {
            [180, 252, 360][blocks.min(3) - 1]
        } else {
            length
        };
        self.done = s.at + (length as f64 - 2.0) * sps;
    }

    /// El comienzo de una llamada: con qué se cifra y el grupo.
    fn on_header(&mut self, bits: &[bool], out: &mut Vec<Event>) {
        end_call(&mut self.call, self.now, out);
        let mut words: Vec<u8> = bits[..648]
            .chunks(18)
            .map(|c| nearest(to_u32(c), 6, golay_18_6).0 as u8)
            .collect();
        if correct(&mut words, 16).is_none() {
            return;
        }
        let b = pack(&words[..20]);
        self.encrypted = Some(b[10] != CLEAR);
        let mut call = new_call(DigitalMode::P25, "voice", self.freq, self.now);
        let group = be(&b[13..15]);
        call.to = (group != 0).then(|| group.to_string());
        call.group = Some(true);
        call.color = self.nac;
        call.encrypted = b[10] != CLEAR;
        out.push(Event::Call(call.clone()));
        self.call = Some(call);
    }

    fn on_voice(&mut self, first: bool, bits: &[bool], out: &mut Vec<Event>) {
        if self.call.is_none() {
            // Se agarró empezada.
            let mut call = new_call(DigitalMode::P25, "voice", self.freq, self.now);
            call.color = self.nac;
            out.push(Event::Call(call.clone()));
            self.call = Some(call);
        }
        let mut words: Vec<u8> = WORDS
            .iter()
            .flat_map(|&at| bits[at..at + 40].chunks(10))
            .map(|c| nearest(to_u32(c), 6, hamming_10_6).0 as u8)
            .collect();
        if first {
            if correct(&mut words, 12).is_some()
                && let Some(link) = Link::read(&pack(&words[..12]))
            {
                self.update(&link, out);
            }
        } else if correct(&mut words, 8).is_some() {
            let encrypted = pack(&words[..16])[9] != CLEAR;
            self.encrypted = Some(encrypted);
            if let Some(c) = &mut self.call
                && c.encrypted != encrypted
            {
                c.encrypted = encrypted;
                out.push(Event::Call(c.clone()));
            }
        }
        // Cifrada, no hay nada que oír.
        if let Some(c) = &self.call
            && !c.encrypted
        {
            out.push(Event::Voice {
                call: c.id,
                slot: None,
                rate: IMBE_7200,
                frames: VOICE
                    .iter()
                    .flat_map(|&at| to_bytes(&bits[at..at + 144]))
                    .collect(),
            });
        }
    }

    /// Lo que se supo de la llamada en curso.
    fn update(&mut self, link: &Link, out: &mut Vec<Event>) {
        let Some(old) = &self.call else { return };
        let mut new = old.clone();
        let id = |v: u32| (v != 0).then(|| v.to_string());
        new.to = id(link.to).or(new.to);
        new.from = id(link.from).or(new.from);
        new.group = Some(link.group);
        new.emergency = link.options & 0x80 != 0;
        new.encrypted = self.encrypted.unwrap_or(link.options & 0x40 != 0);
        if new == *old {
            return;
        }
        // Cambió quien habla sin que se oyera el final.
        if old.from.is_some() && old.from != new.from {
            end_call(&mut self.call, self.now, out);
            new.id = new_call(DigitalMode::P25, "voice", self.freq, self.now).id;
            new.start = self.now;
        }
        out.push(Event::Call(new.clone()));
        self.call = Some(new);
    }

    /// Un mensaje del canal de control.
    fn on_control(&mut self, m: &[u8], out: &mut Vec<Event>) {
        // Los propios de cada fabricante quieren decir otra cosa.
        if m[1] > 1 {
            return;
        }
        let (kind, p) = (m[0] & 0x3F, &m[2..10]);
        let two = |i: usize| u16::from_be_bytes([p[i], p[i + 1]]);
        match kind {
            // A un grupo, y las que siguen en curso.
            0x00 => self.assign(two(1), &be(&p[3..5]), be(&p[5..8]), Some(p[0]), true, out),
            0x02 => {
                self.assign(two(0), &be(&p[2..4]), 0, None, true, out);
                self.assign(two(4), &be(&p[6..8]), 0, None, true, out);
            }
            0x03 => self.assign(two(2), &be(&p[6..8]), 0, Some(p[0]), true, out),
            // Entre dos radios.
            0x04 | 0x06 => self.assign(two(0), &be(&p[2..5]), be(&p[5..8]), None, false, out),
            0x33 | 0x34 | 0x3D => {
                let slots = match (kind, p[0] & 0xF) {
                    (0x33, 3 | 5) => 2,
                    (0x33, 4) => 4,
                    _ => 1,
                };
                let plan = Plan {
                    base: u64::from(be(&p[4..8])) * 5,
                    spacing: u64::from(two(2) & 0x3FF) * 125,
                    slots,
                };
                self.plans[usize::from(p[0] >> 4)] = Some(plan);
                self.locate_assigned(out);
            }
            0x3B => {
                let (network, system) = (be(&p[1..4]) >> 4, two(3) & 0xFFF);
                self.system = Some(format!("{network:05X}-{system:03X}"));
                self.locate_assigned(out);
            }
            _ => {}
        }
    }

    /// La red le dio un canal a una llamada.
    fn assign(
        &mut self,
        channel: u16,
        to: &u32,
        from: u32,
        options: Option<u8>,
        group: bool,
        out: &mut Vec<Event>,
    ) {
        if *to == 0 {
            return;
        }
        let same =
            |c: &CallInfo| c.channel == Some(channel) && c.to.as_deref() == Some(&to.to_string());
        if let Some((call, seen)) = self.assigned.iter_mut().find(|(c, _)| same(c)) {
            *seen = self.now;
            // El aviso que se repite no dice quién habla ni si va cifrada: se completa cuando llega el que sí.
            let old = call.clone();
            if from != 0 {
                call.from = Some(from.to_string());
            }
            if let Some(o) = options {
                (call.emergency, call.encrypted) = (o & 0x80 != 0, o & 0x40 != 0);
            }
            if *call != old {
                out.push(Event::Call(call.clone()));
            }
            return;
        }
        let mut call = new_call(DigitalMode::P25, "voice", self.freq, self.now);
        call.channel = Some(channel);
        call.color = self.nac;
        locate(&mut call, &self.plans, &self.system);
        (call.to, call.group) = (Some(to.to_string()), Some(group));
        call.from = (from != 0).then(|| from.to_string());
        call.emergency = options.is_some_and(|o| o & 0x80 != 0);
        call.encrypted = options.is_some_and(|o| o & 0x40 != 0);
        out.push(Event::Call(call.clone()));
        self.assigned.push((call, self.now));
    }

    /// Las frecuencias y el nombre de la red se repiten cada tanto: pueden llegar después que la llamada.
    fn locate_assigned(&mut self, out: &mut Vec<Event>) {
        for (call, _) in &mut self.assigned {
            let old = call.clone();
            locate(call, &self.plans, &self.system);
            if *call != old {
                out.push(Event::Call(call.clone()));
            }
        }
    }

    fn close_assigned(&mut self, before: i64, out: &mut Vec<Event>) {
        self.assigned.retain_mut(|(c, seen)| {
            let keep = *seen >= before;
            if !keep {
                c.end = Some(*seen);
                out.push(Event::Call(c.clone()));
            }
            keep
        });
    }

    fn lose(&mut self, out: &mut Vec<Event>) {
        end_call(&mut self.call, self.heard, out);
        self.encrypted = None;
        self.nac = None;
        if std::mem::take(&mut self.on) {
            out.push(Event::Signal {
                on: false,
                color: None,
            });
        }
    }
}

/// Completa en qué frecuencia quedó una llamada asignada, y de qué red es.
fn locate(call: &mut CallInfo, plans: &[Option<Plan>; 16], system: &Option<String>) {
    let channel = call.channel.unwrap_or_default();
    if let Some(p) = plans[usize::from(channel >> 12)] {
        let number = channel & 0xFFF;
        call.channel_freq = Some(p.base + u64::from(number / p.slots) * p.spacing);
        call.slot = (p.slots > 1).then_some((number % p.slots) as u8 + 1);
    }
    call.via = system.clone();
}

/// Las 24 palabras de un final con señalización, de a dos en cada código de Golay; devuelve los 9 bytes.
fn read_words(bits: &[bool]) -> Option<Vec<u8>> {
    let mut words: Vec<u8> = bits[..288]
        .chunks(24)
        .map(|c| nearest(to_u32(c), 12, golay_24_12).0)
        .flat_map(|v| [(v >> 6) as u8, v as u8 & 0x3F])
        .collect();
    correct(&mut words, 12)?;
    Some(pack(&words[..12]))
}

impl Protocol for P25 {
    fn push(&mut self, hz: &[f32], now: i64, out: &mut Vec<Event>) {
        self.now = now;
        self.signal.push(hz);
        self.finder.search(&self.signal);
        let sps = self.signal.sps;
        let ready = self.signal.end() - (LONGEST as f64 + 2.0) * sps;
        while let Some(&s) = self.finder.found.front() {
            if s.at > ready {
                break;
            }
            self.finder.found.pop_front();
            if s.at >= self.done {
                self.on_frame(s, out);
            }
        }
        if self.on && now - self.heard > SILENCE {
            self.lose(out);
        }
        self.close_assigned(now - ASSIGNED, out);
        self.signal.drop_before(ready - 4.0 * sps);
    }

    fn finish(&mut self, out: &mut Vec<Event>) {
        self.lose(out);
        self.close_assigned(i64::MAX, out);
    }
}

#[cfg(test)]
mod tests {
    use super::super::fec::testing::to_bits;
    use super::super::fsk::testing::{RATE, modulate, noise, to_symbols};
    use super::super::voice::testing::{calls, receive, voice};
    use super::*;
    use rsdr_dsp::Complex32;

    const NAC: u16 = 0x293;

    fn number(v: u64, count: usize) -> Vec<bool> {
        (0..count).rev().map(|i| v >> i & 1 == 1).collect()
    }

    /// Palabras de datos y de control: el resto de dividir por el polinomio de las raíces.
    fn protect(data: &[u8], roots: usize) -> Vec<u8> {
        let mut generator = vec![1u8];
        for r in 1..=roots {
            let mut next = vec![0; generator.len() + 1];
            for (i, &g) in generator.iter().enumerate() {
                next[i] ^= g;
                next[i + 1] ^= mul(g, power(r));
            }
            generator = next;
        }
        let mut rest = data.to_vec();
        rest.resize(data.len() + roots, 0);
        for i in 0..data.len() {
            let f = rest[i];
            for (k, &g) in generator.iter().enumerate() {
                rest[i + k] ^= mul(f, g);
            }
        }
        [data, &rest[data.len()..]].concat()
    }

    /// Bytes a palabras de 6 bits, completando con ceros.
    fn words(bytes: &[u8], count: usize) -> Vec<u8> {
        let mut bits: Vec<bool> = bytes.iter().flat_map(|&b| to_bits(b.into(), 8)).collect();
        bits.resize(count * 6, false);
        bits.chunks(6).map(|c| to_u32(c) as u8).collect()
    }

    /// Trama entera, con sus símbolos de estado, en bits.
    fn frame(kind: u8, payload: &[bool]) -> Vec<bool> {
        let data = u64::from(NAC) << 4 | u64::from(kind);
        let mut nid = data << 47;
        for i in (47..63).rev() {
            if nid >> i & 1 == 1 {
                nid ^= 0xCD93_0BDD_3B2B << (i - 47);
            }
        }
        let mut bits = number(SYNC_WORD, 48);
        bits.extend(number((data << 47 | nid) << 1, 64));
        bits.extend(payload);
        let mut out = Vec::new();
        for (i, c) in bits.chunks(70).enumerate() {
            out.extend(c);
            // La última se completa con ceros.
            out.resize((i + 1) * 72 - 2, false);
            out.extend([true, false]);
        }
        out
    }

    /// Media supertrama de voz: 9 tramas y 24 palabras de señalización.
    fn ldu(kind: u8, signalling: &[u8], voice: &[u8]) -> Vec<bool> {
        let mut p = vec![false; 1568];
        for (at, v) in VOICE.iter().zip(voice.chunks(18)) {
            for (i, &b) in v.iter().enumerate() {
                p[at + i * 8..at + i * 8 + 8].copy_from_slice(&to_bits(b.into(), 8));
            }
        }
        for (at, group) in WORDS.iter().zip(signalling.chunks(4)) {
            for (i, &w) in group.iter().enumerate() {
                p[at + i * 10..at + i * 10 + 10]
                    .copy_from_slice(&to_bits(hamming_10_6(w.into()), 10));
            }
        }
        frame(kind, &p)
    }

    fn header(algorithm: u8, group: u16) -> Vec<bool> {
        let mut b = vec![0; 15];
        b[10] = algorithm;
        b[13..].copy_from_slice(&group.to_be_bytes());
        let p: Vec<bool> = protect(&words(&b, 20), 16)
            .iter()
            .flat_map(|&w| to_bits(golay_18_6(w.into()), 18))
            .collect();
        frame(0, &p)
    }

    const LINK: [u8; 9] = [0, 0, 0x80, 0, 0x04, 0xD2, 0x01, 0x02, 0x03];

    fn voice_call(algorithm: u8, voice: &[u8]) -> Vec<bool> {
        let mut key = [0u8; 12];
        key[9] = algorithm;
        [
            header(algorithm, 1234),
            ldu(5, &protect(&words(&LINK, 12), 12), &voice[..162]),
            ldu(10, &protect(&words(&key, 16), 8), &voice[162..]),
            frame(3, &[]),
        ]
        .concat()
    }

    /// Un mensaje de control: 12 bytes en 98 símbolos, según el código en rejilla.
    fn coded(kind: u8, data: [u8; 8]) -> Vec<f32> {
        const POINTS: [[f32; 2]; 16] = [
            [1., -1.],
            [-1., -1.],
            [3., -3.],
            [-3., -3.],
            [-3., -1.],
            [3., -1.],
            [-1., -3.],
            [1., -3.],
            [-3., 3.],
            [3., 3.],
            [-1., 1.],
            [1., 1.],
            [1., 3.],
            [-1., 3.],
            [3., 1.],
            [-3., 1.],
        ];
        const STATES: [[usize; 4]; 4] =
            [[0, 15, 12, 3], [4, 11, 8, 7], [13, 2, 1, 14], [9, 6, 5, 10]];
        let mut m = [vec![kind, 0], data.to_vec()].concat();
        let crc = (0..=u16::MAX)
            .find(|c| crc_ok(&[&m[..], &c.to_be_bytes()].concat()))
            .unwrap();
        m.extend(crc.to_be_bytes());
        let mut state = 0;
        let mut pairs = Vec::new();
        for d in m
            .iter()
            .flat_map(|b| [b >> 6, b >> 4 & 3, b >> 2 & 3, b & 3])
            .chain([0])
        {
            pairs.push(POINTS[STATES[state][usize::from(d)]]);
            state = d.into();
        }
        (0..4)
            .flat_map(|c| pairs.iter().skip(c).step_by(4))
            .flatten()
            .copied()
            .collect()
    }

    fn slice(soft: &[f32]) -> Vec<bool> {
        soft.iter()
            .flat_map(|v| [*v < 0.0, v.abs() > 2.0])
            .collect()
    }

    fn air(bits: &[bool], center: f32, noise_hz: f32) -> Vec<f32> {
        let mut hz = modulate(&to_symbols(bits), 600.0, center, noise_hz);
        hz.extend(noise(24_000, 3_000.0));
        [noise(9_600, 3_000.0), hz].concat()
    }

    #[test]
    fn errors_are_corrected_up_to_the_limit() {
        // Avisos de cifrado reales, de otro decodificador.
        for (last, algorithm) in [
            (
                [
                    0x20, 0, 0, 0, 0x2B, 0x0B, 0x22, 0x24, 0x26, 0x3D, 0x31, 0x35,
                ],
                0x80,
            ),
            (
                [
                    0x21, 1, 8, 0x34, 0x21, 0x37, 0x13, 0x34, 0x0D, 0x1F, 0x24, 0x10,
                ],
                0x84,
            ),
        ] {
            let good = [vec![0; 12], last.to_vec()].concat();
            for errors in 0..=4 {
                let mut bad = good.clone();
                for i in 0..errors {
                    bad[(i * 7 + 3) % 24] ^= (i * 11 + 5) as u8;
                }
                assert_eq!(correct(&mut bad, 8), Some(errors));
                assert_eq!(bad, good);
                assert_eq!(pack(&bad[..16])[9], algorithm);
            }
        }
        let good = frame(7, &[])[48..].to_vec();
        for errors in 0..=11 {
            let mut nid = good.clone();
            nid.drain(22..24);
            for i in 0..errors {
                nid[(i * 13 + 2) % 63] ^= true;
            }
            assert_eq!(read_nid(&nid), Some((NAC, 7)), "{errors}");
        }
    }

    #[test]
    fn real_terminators_are_read() {
        for (text, wanted) in [
            (
                "111113113311333313133333301001330003012313213002301220130120300303321002\
                 013010031210200011320101000133113302110303113300013002003033003200202022\
                 233322232320100320321113321220032312003110233013002030022300200000000002",
                [0x63, 0, 0x1C, 0x48, 1, 1, 0x14, 0xC0, 0x70],
            ),
            (
                "111113113311333313133333301001330002012313213002301220130103300313102002\
                 000000000000000000000000000000000031333333333333333333333332120213103122\
                 031233110030322212032120222110210312332031323303233120200332000000000002",
                [0x4F, 0, 0, 0, 0, 0, 0xFF, 0xFF, 0xFF],
            ),
        ] {
            let bits: Vec<bool> = text
                .chars()
                .enumerate()
                .filter(|(i, _)| i % STATUS != STATUS - 1)
                .flat_map(|(_, c)| to_bits(c.to_digit(4).unwrap(), 2))
                .collect();
            assert_eq!(read_nid(&bits[48..]), Some((0xC41, 0xF)));
            assert_eq!(read_words(&bits[112..]).unwrap(), wanted);
        }
    }

    #[test]
    fn a_call_shows_who_talks_and_its_voice() {
        let sound: Vec<u8> = (0..324u32).map(|i| (i * 73 + 11) as u8).collect();
        for (center, noise_hz) in [(0.0, 0.0), (1_500.0, 500.0), (-1_500.0, 500.0)] {
            let hz = air(&voice_call(CLEAR, &sound), center, noise_hz);
            let events = receive(&mut P25::new(RATE, 453_000_000), &hz);
            let list = calls(&events);
            assert_eq!(list.len(), 1, "{center}: {list:?}");
            let c = &list[0];
            assert_eq!(
                (c.from.as_deref(), c.to.as_deref()),
                (Some("66051"), Some("1234"))
            );
            assert_eq!((c.color, c.group), (Some(NAC), Some(true)));
            assert!(c.emergency && !c.encrypted && c.end.is_some());
            if noise_hz == 0.0 {
                assert_eq!(voice(&events), sound);
            }
            assert_eq!(voice(&events).len(), sound.len());
        }
    }

    #[test]
    fn encrypted_calls_give_no_voice() {
        let hz = air(&voice_call(0x84, &[0x55; 324]), 300.0, 300.0);
        let events = receive(&mut P25::new(RATE, 453_000_000), &hz);
        let list = calls(&events);
        assert_eq!(list.len(), 1);
        assert!(list[0].encrypted);
        assert!(voice(&events).is_empty());
    }

    #[test]
    fn the_control_channel_tells_where_each_call_goes() {
        // La llamada llega antes que las frecuencias, y quién habla, al final.
        let blocks = [
            coded(0x02, [0x10, 0x08, 0x00, 0x65, 0x10, 0x08, 0x00, 0x65]),
            coded(0x3D, [0x10, 0x00, 0x00, 0x64, 0x0A, 0x21, 0xFE, 0x80]),
            coded(0x80 | 0x3B, [0, 0xBE, 0xE0, 0x01, 0xF3, 0x10, 0x05, 0]),
        ];
        let who = coded(0x80, [0x40, 0x10, 0x08, 0x00, 0x65, 0x01, 0x02, 0x03]);
        let bits = [frame(7, &slice(&blocks.concat())), frame(7, &slice(&who))].concat();
        for noise_hz in [0.0, 600.0] {
            let hz = air(&[bits.clone(), bits.clone()].concat(), -800.0, noise_hz);
            let mut p = P25::new(RATE, 851_000_000);
            let mut events = receive(&mut p, &hz);
            p.finish(&mut events);
            let list = calls(&events);
            assert_eq!(list.len(), 1, "{list:?}");
            let c = &list[0];
            assert_eq!(c.channel_freq, Some(0x0A21_FE80 * 5 + 8 * 12_500));
            assert_eq!(
                (c.channel, c.via.as_deref()),
                (Some(0x1008), Some("BEE00-1F3"))
            );
            assert_eq!(
                (c.from.as_deref(), c.to.as_deref()),
                (Some("66051"), Some("101"))
            );
            assert!(c.encrypted && c.end.is_some());
        }
    }

    #[test]
    fn noise_is_not_a_signal() {
        let events = receive(&mut P25::new(RATE, 0), &noise(48_000 * 20, 3_000.0));
        assert!(events.is_empty(), "{events:?}");
    }

    /// Grabaciones: `P25="archivo;formato;muestras por segundo;bytes que saltear;corrimiento"`.
    #[test]
    #[ignore]
    fn recordings() {
        let what = std::env::var("P25").unwrap();
        let f: Vec<&str> = what.split(';').collect();
        let (rate, skip, shift): (f64, usize, f64) = (
            f[2].parse().unwrap(),
            f[3].parse().unwrap(),
            f[4].parse().unwrap(),
        );
        let raw = std::fs::read(f[0]).unwrap().split_off(skip);
        let short = |b: &[u8; 2]| f32::from(i16::from_le_bytes([b[0], b[1]])) / 32_768.0;
        let two = |v: Vec<f32>| -> Vec<Complex32> {
            v.as_chunks::<2>()
                .0
                .iter()
                .map(|c| Complex32::new(c[0], c[1]))
                .collect()
        };
        let mut iq = match f[1] {
            "cu8" => two(raw
                .iter()
                .map(|b| (f32::from(*b) - 127.5) / 127.5)
                .collect()),
            "cs16" => two(raw.as_chunks::<2>().0.iter().map(short).collect()),
            "cf32" => two(raw
                .as_chunks::<4>()
                .0
                .iter()
                .map(|b| f32::from_le_bytes(*b))
                .collect()),
            _ => Vec::new(),
        };
        let (mut hz, mut low) = (Vec::new(), rate);
        if f[1] == "fm" {
            let scale: f32 = f[5].parse().unwrap();
            hz = raw
                .as_chunks::<2>()
                .0
                .iter()
                .map(|b| short(b) * scale)
                .collect();
        } else {
            let total = (rate / 48_000.0).floor().max(1.0) as usize;
            rsdr_dsp::nco::Shifter::new(rate, -shift).process_in_place(&mut iq);
            let mut out = Vec::new();
            if total > 1 {
                rsdr_dsp::fir::Decimator::new(rate, total, 9_000.0).process(&iq, &mut out);
            } else {
                out = iq;
            }
            low = rate / total as f64;
            super::super::fsk::Discriminator::new(low, 6_000.0).process(&mut out, &mut hz);
        }
        let mut p = P25::new(low, 0);
        let mut events = Vec::new();
        for (i, c) in hz.chunks(1000).enumerate() {
            p.push(c, (i as f64 * 1e6 / low) as i64, &mut events);
        }
        p.finish(&mut events);
        for c in calls(&events) {
            println!("{c:?}");
        }
        println!(
            "{} s, voz: {} tramas, red {:?}, planes {:?}",
            hz.len() as f64 / low,
            voice(&events).len() / 18,
            p.system,
            p.plans
                .iter()
                .enumerate()
                .filter_map(|(i, p)| p.map(|p| (i, p)))
                .collect::<Vec<_>>()
        );
        for e in &events {
            if let Event::Signal { .. } = e {
                println!("{e:?}");
            }
        }
    }
}
