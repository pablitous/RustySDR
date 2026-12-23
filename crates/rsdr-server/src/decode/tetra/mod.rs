//! TETRA: la radio de policías, transportes y empresas en buena parte del mundo. Escucha lo que manda una antena de la red:
//! qué red y zona es, sus celdas vecinas, quién habla y a qué grupo, y los mensajes cortos. La voz no: su códec
//! no se puede distribuir.

mod pdu;
mod phy;

use super::DigitalMode;
use super::voice::{Event, Protocol, end_call, new_call};
use pdu::{Address, Channel, Element, Message, Short, SysInfo};
use phy::{Demod, Kind, Slot};
use rsdr_core::protocol::{CallInfo, CellInfo};
use rsdr_dsp::Complex32;
use rsdr_dsp::resample::Resampler;
use std::collections::VecDeque;

/// Ancho del canal, hacia cada lado.
pub const CUTOFF: f64 = 12_800.0;
/// Hasta cuándo sigue una llamada que ya no se ve en su ranura, y una que está en otra frecuencia y no se volvió a
/// avisar.
const SILENCE: i64 = 1_500;
const ASSIGNED: i64 = 10_000;
/// La voz que todavía sale después del aviso de que se dejó de hablar.
const TAIL: i64 = 600;
/// Cuánto se recuerda un mensaje corto para no repetirlo: la red los manda más de una vez.
const REPEAT: i64 = 15_000;

/// Una llamada de la red, mientras la mantiene: adentro hablan varios, de a uno.
struct Talk {
    /// Número de la llamada. No se sabe si se agarró empezada.
    id: Option<u16>,
    /// Ranura (0 a 3), si está en esta frecuencia.
    slot: Option<usize>,
    /// Lo que se muestra, y si alguien habla ahora.
    model: CallInfo,
    now: Option<CallInfo>,
    seen: i64,
    ceased: i64,
}

impl Talk {
    /// Aplica un cambio a lo que se muestra, y lo avisa si hay alguien hablando.
    fn change(&mut self, out: &mut Vec<Event>, f: impl Fn(&mut CallInfo)) {
        f(&mut self.model);
        if let Some(c) = &mut self.now {
            let old = c.clone();
            f(c);
            if *c != old {
                out.push(Event::Call(c.clone()));
            }
        }
    }

    /// Habla `from`: si hablaba otro, terminó.
    fn speak(&mut self, from: Option<u32>, now: i64, out: &mut Vec<Event>) {
        let from = from.map(|f| f.to_string());
        if let Some(c) = &mut self.now {
            if from.is_none() || c.from == from {
                return;
            }
            if c.from.is_none() {
                c.from = from;
                out.push(Event::Call(c.clone()));
                return;
            }
            end_call(&mut self.now, now, out);
        }
        let new = new_call(DigitalMode::Tetra, "voice", self.model.freq, now);
        let c = CallInfo {
            id: new.id,
            start: now,
            from,
            ..self.model.clone()
        };
        out.push(Event::Call(c.clone()));
        self.now = Some(c);
    }
}

/// Un mensaje que llega en partes.
struct Partial {
    to: Address,
    channel: Option<Channel>,
    encrypted: bool,
    bits: Vec<bool>,
}

pub struct Tetra {
    freq: u64,
    now: i64,
    parts: [(Resampler, Vec<f32>, Vec<f32>); 2],
    demod: Demod,
    usage_words: Vec<u32>,
    /// Con qué se ordenan los datos de la red. Se sabe con el primer bloque de sincronismo.
    code: Option<u32>,
    cell: CellInfo,
    info: Option<SysInfo>,
    color: u8,
    /// Ranura (0 a 3) y trama (1 a 18) de la que viene.
    slot: usize,
    frame: u8,
    /// En cada ranura: qué llamada la ocupa (0 a 3 no son llamadas) y el mensaje que quedó por la mitad.
    usage: [u8; 4],
    partial: [Option<Partial>; 4],
    talks: Vec<Talk>,
    /// Mensajes cortos recién mostrados.
    recent: VecDeque<(i64, CallInfo)>,
    on: bool,
}

impl Tetra {
    pub fn new(rate: f64, freq: u64) -> Self {
        let part = || {
            (
                Resampler::new(rate, phy::RATE, CUTOFF),
                Vec::new(),
                Vec::new(),
            )
        };
        Self {
            freq,
            now: 0,
            parts: [part(), part()],
            demod: Demod::new(),
            usage_words: (0..1 << 14).map(phy::usage_word).collect(),
            code: None,
            cell: CellInfo::default(),
            info: None,
            color: 0,
            slot: 0,
            frame: 1,
            usage: [0; 4],
            partial: Default::default(),
            talks: Vec::new(),
            recent: VecDeque::new(),
            on: false,
        }
    }

    fn on_slot(&mut self, slot: Option<Slot>, out: &mut Vec<Event>) {
        self.slot = (self.slot + 1) % 4;
        if self.slot == 0 {
            self.frame = self.frame % 18 + 1;
        }
        let Some(slot) = slot else {
            // Se perdió un pedazo.
            self.partial[self.slot] = None;
            return;
        };
        if slot.kind == Kind::Sync
            && let Some(s) = phy::sync_block(&slot).and_then(|b| pdu::sync_info(&b))
        {
            self.on_sync(s, out);
        }
        let Some(code) = self.code else {
            return;
        };
        let (usage, blocks): (Vec<f32>, Vec<Vec<f32>>) = {
            let b = &slot.bits;
            let half = |at: usize| b[at..at + 216].to_vec();
            match slot.kind {
                Kind::Sync => (b[252..282].to_vec(), vec![half(282)]),
                kind => (
                    [&b[230..244], &b[266..282]].concat(),
                    if kind == Kind::Full {
                        vec![[half(14), half(282)].concat()]
                    } else {
                        vec![half(14), half(282)]
                    },
                ),
            }
        };
        // La última trama es siempre de control, también en las llamadas.
        if self.frame != 18
            && let Some(u) = phy::usage(&usage, code, &self.usage_words)
        {
            // El encabezado 0 es del canal de control.
            self.usage[self.slot] = if u >> 12 == 0 {
                2
            } else {
                (u >> 6 & 0x3F) as u8
            };
        }
        let talking = self.usage[self.slot] > 3 && self.frame != 18;
        if talking {
            self.on_traffic(slot.kind == Kind::Full, out);
            if slot.kind == Kind::Full {
                return;
            }
        }
        for b in blocks {
            if let Some(bits) = phy::block(&b, code) {
                self.on_block(&bits, out);
            }
        }
    }

    fn on_sync(&mut self, s: pdu::SyncInfo, out: &mut Vec<Event>) {
        (self.slot, self.frame) = (usize::from(s.slot), s.frame);
        let code = phy::cell_code(s.mcc, s.mnc, s.color);
        if self.code == Some(code) && self.on {
            return;
        }
        if self.code != Some(code) {
            self.forget(out);
            self.info = None;
            self.cell = CellInfo {
                mcc: s.mcc,
                mnc: s.mnc,
                ..Default::default()
            };
            (self.code, self.color) = (Some(code), s.color);
        }
        self.on = true;
        self.tell(out);
    }

    fn tell(&self, out: &mut Vec<Event>) {
        out.push(Event::Cell {
            color: self.color.into(),
            cell: Box::new(self.cell.clone()),
        });
    }

    /// Hay una llamada en la ranura de ahora.
    fn on_traffic(&mut self, voice: bool, out: &mut Vec<Event>) {
        let (slot, now) = (self.slot, self.now);
        let i = match self.talks.iter().position(|t| t.slot == Some(slot)) {
            Some(i) => i,
            None if voice => {
                let mut model = self.model();
                model.slot = Some(slot as u8 + 1);
                self.talks.push(Talk {
                    id: None,
                    slot: Some(slot),
                    model,
                    now: None,
                    seen: now,
                    ceased: i64::MIN / 2,
                });
                self.talks.len() - 1
            }
            None => return,
        };
        let t = &mut self.talks[i];
        t.seen = now;
        if voice && t.now.is_none() && now - t.ceased > TAIL {
            t.speak(None, now, out);
        }
    }

    fn model(&self) -> CallInfo {
        CallInfo {
            mode: DigitalMode::Tetra.name().into(),
            kind: "voice".into(),
            freq: self.freq,
            color: Some(self.color.into()),
            via: Some(self.cell.network()),
            ..Default::default()
        }
    }

    fn on_block(&mut self, bits: &[bool], out: &mut Vec<Event>) {
        for e in pdu::elements(bits) {
            match e {
                Element::Info(i) => self.on_info(i, out),
                Element::Message {
                    to,
                    channel,
                    encrypted,
                    more,
                    body,
                } => {
                    let body = &bits[body];
                    self.partial[self.slot] = None;
                    if more {
                        self.partial[self.slot] = Some(Partial {
                            to,
                            channel,
                            encrypted,
                            bits: body.to_vec(),
                        });
                    } else {
                        self.on_message(to, channel, encrypted, body, out);
                    }
                }
                Element::More {
                    last,
                    channel,
                    body,
                } => {
                    let Some(mut p) = self.partial[self.slot].take() else {
                        continue;
                    };
                    p.bits.extend(&bits[body]);
                    if last {
                        let channel = channel.or(p.channel);
                        self.on_message(p.to, channel, p.encrypted, &p.bits, out);
                    } else if p.bits.len() < 4096 {
                        self.partial[self.slot] = Some(p);
                    }
                }
            }
        }
    }

    fn on_info(&mut self, i: SysInfo, out: &mut Vec<Event>) {
        self.info = Some(i);
        let old = (self.cell.area, self.cell.freq);
        (self.cell.area, self.cell.freq) = (Some(i.area), Some(i.freq));
        if old != (self.cell.area, self.cell.freq) {
            self.tell(out);
        }
    }

    fn on_message(
        &mut self,
        to: Address,
        channel: Option<Channel>,
        encrypted: bool,
        body: &[bool],
        out: &mut Vec<Event>,
    ) {
        let slot = self.slot;
        if encrypted {
            // No se puede leer, pero si es de una llamada en curso, también ella va cifrada.
            if let Some(t) = self.talks.iter_mut().find(|t| t.slot == Some(slot)) {
                t.change(out, |c| c.encrypted = true);
            }
            return;
        }
        let Some(message) = pdu::message(body) else {
            return;
        };
        let now = self.now;
        match message {
            Message::Setup {
                call,
                single,
                speech,
                encrypted,
                emergency,
                from,
            } => {
                let (place, carrier) = self.place(channel);
                let i = self.talk(call, place);
                let t = &mut self.talks[i];
                t.seen = now;
                if place.is_some() || carrier.is_some() {
                    t.slot = place;
                }
                let place = channel.and_then(|c| c.slot).or(t.slot.map(|s| s as u8 + 1));
                t.change(out, |c| {
                    c.kind = if speech { "voice" } else { "data" }.into();
                    (c.to, c.group) = (Some(to.ssi.to_string()), Some(!single));
                    (c.encrypted, c.emergency) = (c.encrypted || encrypted, emergency);
                    c.slot = place;
                    if let Some((number, freq)) = carrier {
                        (c.channel, c.channel_freq) = (Some(number), freq);
                    }
                });
                // El aviso se repite para los que llegan tarde: puede ser que ya no hable nadie.
                if t.ceased == i64::MIN / 2 || from.is_some() {
                    t.speak(from, now, out);
                }
            }
            Message::Connect { call } => {
                if let Some(t) = self.talks.iter_mut().find(|t| t.id == Some(call)) {
                    t.seen = now;
                    if t.now.as_ref().is_some_and(|c| c.from.is_none()) {
                        t.speak(Some(to.ssi), now, out);
                    }
                }
            }
            Message::Granted { call, from, mine } => {
                let i = self.talk(call, Some(slot));
                let t = &mut self.talks[i];
                t.seen = now;
                if !mine {
                    t.change(out, |c| {
                        if c.to.is_none() {
                            (c.to, c.group) = (Some(to.ssi.to_string()), Some(true));
                        }
                    });
                }
                t.speak(if mine { Some(to.ssi) } else { from }, now, out);
            }
            Message::Ceased { call } => {
                if let Some(t) = self.talks.iter_mut().find(|t| t.id == Some(call)) {
                    (t.seen, t.ceased) = (now, now);
                    end_call(&mut t.now, now, out);
                }
            }
            Message::Released { call } => self.talks.retain_mut(|t| {
                let gone = t.id == Some(call);
                if gone {
                    end_call(&mut t.now, now, out);
                }
                !gone
            }),
            Message::Status { from, code } => {
                self.on_short(to, from, |c| c.status = Some(code), out);
            }
            Message::Text { from, text } => {
                let text = match text {
                    Short::Text(t) if !t.is_empty() => t,
                    Short::Position { lat, lon, speed } => {
                        let speed = speed.map_or(String::new(), |s| format!(" · {s:.0} km/h"));
                        format!("{lat:.5}, {lon:.5}{speed}")
                    }
                    // De otro tipo: se ve quién le mandó algo a quién.
                    _ => String::new(),
                };
                let text = Some(text).filter(|t| !t.is_empty());
                self.on_short(to, from, |c| c.message = text.clone(), out);
            }
            Message::Neighbors(list) => {
                let info = self.info;
                let mut freqs: Vec<u64> = list
                    .iter()
                    .filter_map(|n| {
                        let (band, offset) = n.band.or(info.map(|i| (i.band, i.offset)))?;
                        Some(pdu::frequency(band, n.carrier, offset))
                    })
                    .collect();
                freqs.sort_unstable();
                freqs.dedup();
                if !freqs.is_empty() && self.cell.neighbors != freqs {
                    self.cell.neighbors = freqs;
                    self.tell(out);
                }
            }
        }
    }

    /// Dónde quedó una llamada: la ranura, si es en esta frecuencia, o el canal y su frecuencia, si es en otra.
    fn place(&self, channel: Option<Channel>) -> (Option<usize>, Option<(u16, Option<u64>)>) {
        let Some(c) = channel else {
            return (Some(self.slot), None);
        };
        let slot = c.slot.map(|s| usize::from(s) - 1);
        let freq = c
            .band
            .or(self.info.map(|i| (i.band, i.offset)))
            .map(|(band, offset)| pdu::frequency(band, c.carrier.into(), offset));
        // La antena puede estar algo corrida en el receptor.
        if freq.is_some_and(|f| f.abs_diff(self.freq) < 12_500) {
            (slot, None)
        } else {
            (None, Some((c.carrier, freq)))
        }
    }

    /// La llamada con ese número, la que ya se veía en la ranura sin saber cuál era, o una nueva.
    fn talk(&mut self, call: u16, slot: Option<usize>) -> usize {
        let mut found = self.talks.iter().position(|t| t.id == Some(call));
        if found.is_none() && slot.is_some() {
            found = self
                .talks
                .iter()
                .position(|t| t.id.is_none() && t.slot == slot);
        }
        if let Some(i) = found {
            self.talks[i].id = Some(call);
            return i;
        }
        let mut model = self.model();
        model.slot = slot.map(|s| s as u8 + 1);
        self.talks.push(Talk {
            id: Some(call),
            slot,
            model,
            now: None,
            seen: self.now,
            ceased: i64::MIN / 2,
        });
        self.talks.len() - 1
    }

    /// Un mensaje corto: llega entero, así que empieza y termina a la vez.
    fn on_short(
        &mut self,
        to: Address,
        from: Option<u32>,
        fill: impl Fn(&mut CallInfo),
        out: &mut Vec<Event>,
    ) {
        let mut c = CallInfo {
            kind: "data".into(),
            from: from.map(|f| f.to_string()),
            to: Some(to.ssi.to_string()),
            ..self.model()
        };
        fill(&mut c);
        let now = self.now;
        self.recent.retain(|(at, _)| now - at < REPEAT);
        if self.recent.iter().any(|(_, r)| *r == c) {
            return;
        }
        self.recent.push_back((now, c.clone()));
        c.id = new_call(DigitalMode::Tetra, "data", self.freq, now).id;
        (c.start, c.end) = (now, Some(now));
        out.push(Event::Call(c));
    }

    fn close(&mut self, out: &mut Vec<Event>) {
        let now = self.now;
        self.talks.retain_mut(|t| {
            let wait = if t.slot.is_some() { SILENCE } else { ASSIGNED };
            let keep = now - t.seen <= wait;
            if !keep {
                end_call(&mut t.now, t.seen, out);
            }
            keep
        });
    }

    fn forget(&mut self, out: &mut Vec<Event>) {
        for mut t in self.talks.drain(..) {
            end_call(&mut t.now, t.seen, out);
        }
        self.partial = Default::default();
        self.usage = [0; 4];
    }

    fn lose(&mut self, out: &mut Vec<Event>) {
        self.forget(out);
        if std::mem::take(&mut self.on) {
            out.push(Event::Signal {
                on: false,
                color: None,
            });
        }
    }
}

impl Protocol for Tetra {
    /// Las fases de esta señal se leen del IQ, no de la frecuencia.
    fn push(&mut self, _hz: &[f32], _now: i64, _out: &mut Vec<Event>) {}

    fn push_iq(&mut self, iq: &[Complex32], now: i64, out: &mut Vec<Event>) {
        self.now = now;
        for (k, (resampler, input, output)) in self.parts.iter_mut().enumerate() {
            input.clear();
            input.extend(iq.iter().map(|z| if k == 0 { z.re } else { z.im }));
            output.clear();
            resampler.process(input, output);
        }
        let [re, im] = &self.parts;
        let iq: Vec<Complex32> =
            re.2.iter()
                .zip(&im.2)
                .map(|(&re, &im)| Complex32::new(re, im))
                .collect();
        let mut slots = Vec::new();
        self.demod.push(&iq, |s| slots.push(s));
        for s in slots {
            self.on_slot(s, out);
        }
        if self.on && !self.demod.locked() {
            self.lose(out);
        }
        self.close(out);
    }

    fn finish(&mut self, out: &mut Vec<Event>) {
        self.lose(out);
    }
}

#[cfg(test)]
mod tests {
    use super::super::voice::testing::calls;
    use super::*;
    use phy::testing::{encode, modulate, slot};

    const FREQ: u64 = 391_025_000;
    const OTHER: u64 = 391_500_000;

    fn number(v: u64, count: usize) -> Vec<bool> {
        (0..count).rev().map(|i| v >> i & 1 == 1).collect()
    }

    /// Bits a partir de pares (valor, cantidad).
    fn bits(fields: &[(u64, usize)]) -> Vec<bool> {
        fields.iter().flat_map(|&(v, n)| number(v, n)).collect()
    }

    /// Un mensaje con su relleno, para `ssi`, y a qué canal lo manda.
    fn resource(ssi: u64, channel: Option<(u64, u64)>, body: &[bool]) -> Vec<bool> {
        let mut m = bits(&[(ssi, 24), (0, 2)]);
        match channel {
            Some((slot, carrier)) => {
                m.push(true);
                m.extend(bits(&[(0, 2), (8 >> (slot - 1), 4), (3, 2), (0, 2)]));
                m.extend(bits(&[(carrier, 12), (0, 1), (1, 2)]));
            }
            None => m.push(false),
        }
        m.extend(body);
        // Encabezado de 16 bits, y todo completo hasta un número entero de bytes.
        let size = (16 + m.len()).div_ceil(8);
        let filled = !(16 + m.len()).is_multiple_of(8);
        let mut out = bits(&[(0, 2), (filled.into(), 1), (0, 1), (0, 2), (0, 1)]);
        out.extend(bits(&[(size as u64, 6), (1, 3)]));
        out.extend(m);
        if filled {
            out.push(true);
            out.resize(size * 8, false);
        }
        out
    }

    /// Lo que va adentro: enlace sin respuesta (con su control, si `check`) y mensaje de llamadas.
    fn circuit(fields: &[(u64, usize)], check: bool) -> Vec<bool> {
        let mut m = bits(&[(2, 3)]);
        m.extend(bits(fields));
        let mut out = number(if check { 6 } else { 2 }, 4);
        out.extend(&m);
        if check {
            let start = if m.len() < 32 {
                u32::MAX << (32 - m.len())
            } else {
                u32::MAX
            };
            let crc = m.iter().fold(start, |c, b| {
                c << 1 ^ if (c >> 31 == 1) != *b { 0x04C1_1DB7 } else { 0 }
            });
            out.extend(number(u64::from(!crc), 32));
        }
        out
    }

    fn setup(call: u64, from: u64) -> Vec<bool> {
        let fields = [
            (7, 5),
            (call, 14),
            (0, 4),
            (0, 2),
            // Voz sin cifrar, a un grupo.
            (0, 3),
            (0, 1),
            (1, 2),
            (0, 2),
            (0, 3),
            (0, 4),
            (1, 1),
            (0, 1),
            (0, 1),
            (1, 1),
            (1, 2),
            (from, 24),
            (0, 1),
        ];
        circuit(&fields, false)
    }

    fn text_message(from: u64, text: &str) -> Vec<bool> {
        let mut fields = vec![(0xF, 5), (1, 2), (from, 24), (3, 2)];
        fields.push((16 + 8 * text.len() as u64, 11));
        fields.extend([(2, 8), (0, 1), (1, 7)]);
        fields.extend(text.bytes().map(|b| (u64::from(b), 8)));
        fields.push((0, 1));
        circuit(&fields, true)
    }

    /// Una celda que transmite: en cada ranura, lo que se le puso, o nada.
    struct Cell {
        air: Vec<bool>,
        count: usize,
        code: u32,
    }

    impl Cell {
        fn new() -> Self {
            Self {
                air: Vec::new(),
                count: 0,
                code: phy::cell_code(722, 41, 9),
            }
        }

        /// `(ranura, uso, tipo, bloques)` de una trama; las demás van con el sincronismo.
        fn frame(&mut self, what: &[(usize, u32, Kind, Vec<Vec<bool>>)]) {
            for tn in 0..4 {
                let usage = |mark: u32| {
                    let head = if mark == 2 { 0 } else { 2 };
                    let word = phy::usage_word(head << 12 | mark << 6);
                    number(word.into(), 30)
                        .into_iter()
                        .zip(phy::scramble(self.code))
                        .map(|(a, b)| a ^ b)
                        .collect::<Vec<_>>()
                };
                let fit = |mut b: Vec<bool>, size: usize| {
                    // Lo que sobra va con un mensaje vacío.
                    if b.len() < size {
                        b.extend(bits(&[(0, 13), (0, 3)]));
                    }
                    b.resize(size, false);
                    encode(&b, self.code)
                };
                self.air.extend(match what.iter().find(|w| w.0 == tn) {
                    Some((_, mark, kind, blocks)) => {
                        let size = if *kind == Kind::Full { 268 } else { 124 };
                        let blocks: Vec<_> = blocks.iter().map(|b| fit(b.clone(), size)).collect();
                        slot(*kind, &usage(*mark), &blocks)
                    }
                    None => {
                        let frame = self.count % 18 + 1;
                        let mut sync = bits(&[(1, 4), (9, 6), (tn as u64, 2), (frame as u64, 5)]);
                        sync.extend(bits(&[(0, 14), (722, 10), (41, 14), (0, 5)]));
                        // Datos de la celda: canal 3641 de la banda de 300 MHz.
                        let mut info = bits(&[(0b1000, 4), (3641, 12), (3, 4), (0, 2)]);
                        info.resize(82, false);
                        info.extend(number(1234, 14));
                        let blocks = [encode(&sync, phy::NO_CELL), fit(info, 124)];
                        slot(Kind::Sync, &usage(2), &blocks)
                    }
                });
            }
            self.count += 1;
        }

        fn idle(&mut self, frames: usize) {
            for _ in 0..frames {
                self.frame(&[]);
            }
        }
    }

    fn receive(rate: f64, freq: u64, iq: &[Complex32]) -> (Tetra, Vec<Event>) {
        let mut t = Tetra::new(rate, freq);
        let mut out = Vec::new();
        for (i, c) in iq.chunks(1000).enumerate() {
            t.push_iq(c, (i as f64 * 1e6 / rate) as i64, &mut out);
        }
        (t, out)
    }

    fn hear(air: &[bool]) -> (Tetra, Vec<Event>) {
        receive(phy::RATE, FREQ, &modulate(air, 700.0, 0.12))
    }

    /// Voz: bits cualquiera.
    fn speech(seed: u32) -> Vec<bool> {
        phy::scramble(seed | 1).take(268).collect()
    }

    #[test]
    fn the_cell_is_described() {
        let mut c = Cell::new();
        c.idle(10);
        // Una vecina en otra banda y otra en la misma.
        let mut m = number(2, 4);
        m.extend(bits(&[(5, 3), (2, 3), (0, 16), (0, 2), (1, 1), (0, 1)]));
        m.extend(bits(&[(1, 1), (2, 3)]));
        m.extend(bits(&[(1, 5), (0, 5), (3660, 12), (0, 1)]));
        m.extend(bits(&[(2, 5), (0, 5), (800, 12), (1, 1)]));
        m.extend(bits(&[(1, 1), (4 << 6, 10), (0, 9)]));
        let block = resource(0xFF_FFFF, None, &m);
        c.frame(&[(0, 2, Kind::Full, vec![block])]);
        c.idle(3);
        let (t, events) = hear(&c.air);
        assert_eq!(
            t.cell,
            CellInfo {
                mcc: 722,
                mnc: 41,
                area: Some(1234),
                freq: Some(FREQ),
                neighbors: vec![391_500_000, 420_000_000],
            }
        );
        assert_eq!(t.cell.network(), "722-41");
        assert!(matches!(&events[0], Event::Cell { color: 9, .. }));
        assert_eq!(calls(&events), []);
    }

    #[test]
    fn a_call_on_this_carrier_changes_speaker() {
        let mut c = Cell::new();
        c.idle(3);
        let start = resource(5001, Some((3, 3641)), &setup(77, 100_123));
        c.frame(&[(0, 2, Kind::Full, vec![start])]);
        let talk = |c: &mut Cell, frames: u32| {
            for i in 0..frames {
                // La última de cada 18 no lleva voz.
                if c.count % 18 == 17 {
                    c.idle(1);
                } else {
                    c.frame(&[(2, 20, Kind::Full, vec![speech(i * 7 + 5)])]);
                }
            }
        };
        talk(&mut c, 40);
        let stolen = |fields: &[(u64, usize)]| {
            let one = resource(5001, None, &circuit(fields, false));
            (2, 20, Kind::Halves, vec![one, Vec::new()])
        };
        c.frame(&[stolen(&[(9, 5), (77, 14), (0, 1), (0, 1)])]);
        talk(&mut c, 12);
        let mut granted = vec![(0xB, 5), (77, 14), (3, 2), (0, 3), (1, 1)];
        granted.extend([(0, 1), (1, 1), (1, 2), (100_456, 24), (0, 1)]);
        c.frame(&[stolen(&granted)]);
        talk(&mut c, 30);
        c.frame(&[stolen(&[(6, 5), (77, 14), (0, 5), (0, 1)])]);
        c.idle(3);
        let (t, events) = hear(&c.air);
        let calls = calls(&events);
        println!("{calls:#?}");
        assert_eq!(calls.len(), 2);
        for (c, from) in calls.iter().zip(["100123", "100456"]) {
            assert_eq!(c.from.as_deref(), Some(from));
            assert_eq!(c.to.as_deref(), Some("5001"));
            assert_eq!((c.group, c.slot, c.channel), (Some(true), Some(3), None));
            assert_eq!((c.color, c.via.as_deref()), (Some(9), Some("722-41")));
            assert!(c.end.unwrap() - c.start > 1_000);
        }
        assert!(t.talks.is_empty());
    }

    #[test]
    fn a_call_already_started_is_seen_without_names() {
        let mut c = Cell::new();
        c.idle(2);
        for i in 0..14 {
            c.frame(&[(1, 9, Kind::Full, vec![speech(i)])]);
        }
        // Se corta la señal con la llamada en curso.
        let mut iq = modulate(&c.air, 0.0, 0.05);
        let mut n = super::super::text::testing::noise(0.1);
        iq.extend((0..200_000).map(|_| Complex32::new(n(), n())));
        let (_, events) = receive(phy::RATE, FREQ, &iq);
        let calls = calls(&events);
        assert_eq!(calls.len(), 1);
        assert_eq!((&calls[0].from, &calls[0].to), (&None, &None));
        assert_eq!(calls[0].slot, Some(2));
        assert!(calls[0].end.is_some());
        let lost = |e: &Event| matches!(e, Event::Signal { on: false, .. });
        assert_eq!(events.iter().filter(|e| lost(e)).count(), 1);
    }

    #[test]
    fn a_call_on_another_carrier_is_located() {
        let mut c = Cell::new();
        c.idle(3);
        for _ in 0..2 {
            let start = resource(5002, Some((2, 3660)), &setup(78, 100_777));
            c.frame(&[(0, 2, Kind::Full, vec![start])]);
            c.idle(12);
        }
        let (mut t, mut events) = hear(&c.air);
        t.finish(&mut events);
        let calls = calls(&events);
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].from.as_deref(), Some("100777"));
        assert_eq!((calls[0].slot, calls[0].channel), (Some(2), Some(3660)));
        assert_eq!(calls[0].channel_freq, Some(OTHER));
        assert!(calls[0].end.is_some());
    }

    #[test]
    fn short_messages_are_read_once() {
        let mut c = Cell::new();
        c.idle(3);
        let long = "Se corto la luz en la estacion, avisar a la guardia de turno";
        let m = text_message(100_001, long);
        // Largo: el principio en una ranura, y el final en la misma de la trama que sigue.
        let mut first = bits(&[(0, 2), (0, 1), (0, 1), (0, 2), (0, 1), (0x3F, 6), (1, 3)]);
        first.extend(bits(&[(100_002, 24), (0, 3)]));
        let fits = 268 - first.len();
        first.extend(&m[..fits]);
        // Una del medio, con algo menos que el bloque, y la última.
        let (middle, last) = m[fits..].split_at(200);
        let mut second = bits(&[(1, 2), (0, 1), (1, 1)]);
        second.extend(middle);
        second.push(true);
        let size = (13 + last.len() + 1).div_ceil(8) as u64;
        let mut third = bits(&[(1, 2), (1, 1), (1, 1), (0, 1), (size, 6), (0, 2)]);
        third.extend(last);
        third.push(true);
        third.resize(size as usize * 8, false);
        second.resize(268, false);
        for _ in 0..2 {
            for b in [&first, &second, &third] {
                c.frame(&[(0, 2, Kind::Full, vec![b.clone()])]);
            }
            c.idle(2);
        }
        let status = circuit(
            &[(8, 5), (1, 2), (100_003, 24), (32_770, 16), (0, 1)],
            false,
        );
        let status = resource(100_004, None, &status);
        c.frame(&[(1, 2, Kind::Full, vec![status])]);
        c.idle(2);
        let (_, events) = hear(&c.air);
        let calls = calls(&events);
        assert_eq!(calls.len(), 2, "{calls:#?}");
        assert_eq!(calls[0].kind, "data");
        assert_eq!(calls[0].from.as_deref(), Some("100001"));
        assert_eq!(calls[0].to.as_deref(), Some("100002"));
        assert_eq!(calls[0].message.as_deref(), Some(long));
        assert_eq!(calls[1].status, Some(32_770));
    }

    #[test]
    fn noise_is_not_a_signal() {
        let mut n = super::super::text::testing::noise(0.3);
        let iq: Vec<_> = (0..1_500_000).map(|_| Complex32::new(n(), n())).collect();
        assert_eq!(receive(phy::RATE, FREQ, &iq).1, []);
    }

    /// Con una grabación: `TETRA="archivo;formato;muestras por segundo;bytes a saltear;corrimiento en Hz;frecuencia"`, y
    /// `;inv` si tiene el espectro al revés.
    #[test]
    #[ignore = "necesita una grabación"]
    fn recordings() {
        let what = std::env::var("TETRA").unwrap();
        let f: Vec<&str> = what.split(';').collect();
        let rate: f64 = f[2].parse().unwrap();
        let raw = std::fs::read(f[0])
            .unwrap()
            .split_off(f[3].parse().unwrap());
        let mut iq: Vec<Complex32> = match f[1] {
            "cu8" => {
                let v = |b: u8| (f32::from(b) - 127.5) / 127.5;
                raw.as_chunks::<2>()
                    .0
                    .iter()
                    .map(|c| Complex32::new(v(c[0]), v(c[1])))
                    .collect()
            }
            _ => {
                let v = |a: u8, b: u8| f32::from(i16::from_le_bytes([a, b])) / 32_768.0;
                let c = raw.as_chunks::<4>().0.iter();
                c.map(|c| Complex32::new(v(c[0], c[1]), v(c[2], c[3])))
                    .collect()
            }
        };
        rsdr_dsp::nco::Shifter::new(rate, -f[4].parse::<f64>().unwrap()).process_in_place(&mut iq);
        if f.get(6) == Some(&"inv") {
            iq.iter_mut().for_each(|z| *z = z.conj());
        }
        let (mut t, mut events) = receive(rate, f[5].parse().unwrap(), &iq);
        t.finish(&mut events);
        for c in calls(&events) {
            println!("{c:?}");
        }
        println!(
            "{} s, {:?}, zona {:?}",
            iq.len() as f64 / rate,
            t.cell,
            t.info
        );
    }
}
