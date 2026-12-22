//! DSC (llamada selectiva digital, ITU-R M.493): las llamadas y alertas de socorro entre barcos y
//! estaciones costeras. En MF y HF es FSK de 170 Hz a 100 baudios; en VHF (canal 70, 156,525 MHz),
//! tonos de 1300 y 2100 Hz sobre FM a 1200 baudios.
//!
//! Cada símbolo lleva 7 bits (0 a 127) y 3 que cuentan los que están en cero. Se manda dos veces,
//! la segunda cinco lugares después, intercalada con las primeras: se suman las dos copias y se
//! elige el símbolo más parecido. Al final va un símbolo de control: si no da, no se muestra nada.

use super::report::{Notice, NoticeDecoder};
use super::tone::FskBits;
use rsdr_core::{Text, text};
use std::collections::VecDeque;

/// Bits de un símbolo.
const SYMBOL: usize = 10;
/// Lugares entre las dos copias.
const REPEAT: usize = 5;
/// El primer símbolo del mensaje va en este lugar; antes van los de sincronismo.
const FIRST: usize = 12;
/// Último lugar con símbolos de sincronismo.
const LAST_PHASING: usize = 15;
/// Lugares que se miran para sincronizar, y cuántos tienen que estar bien.
const LOOK: usize = 8;
const ENOUGH: usize = 3;
/// Lo más largo que puede ser un mensaje (con número de teléfono), en símbolos.
const MAX: usize = 48;
/// Un mensaje repetido dentro de estos segundos es el mismo (las alertas se mandan cinco veces).
const SAME: f32 = 30.0;

/// Fin del mensaje: pide respuesta, responde, o ninguna de las dos.
const EOS: [u8; 3] = [117, 122, 127];
const NONE: u8 = 126;

/// Los 10 bits de un símbolo, el primero en mandarse en el bit 0. En 1 los del tono más bajo.
const fn code(value: u8) -> u16 {
    let zeros = 7 - (value & 0x7F).count_ones() as u16;
    // La cuenta va con el bit más importante primero.
    let count = (zeros >> 2 & 1) | (zeros >> 1 & 1) << 1 | (zeros & 1) << 2;
    value as u16 | count << 7
}

/// El símbolo de sincronismo de cada lugar.
fn phasing(slot: usize) -> Option<u8> {
    match slot {
        0..FIRST if slot.is_multiple_of(2) => Some(125),
        0..=LAST_PHASING if !slot.is_multiple_of(2) => Some(111 - (slot as u8 - 1) / 2),
        _ => None,
    }
}

pub struct Dsc {
    bits: FskBits,
    /// Últimos bits, y cuántos pasaron en total.
    history: VecDeque<f32>,
    count: u64,
    /// Bit en que empieza el primer símbolo, el signo de los bits, y los símbolos ya leídos.
    message: Option<(u64, f32, Vec<u8>)>,
    /// Último mensaje, y en qué bit terminó.
    last: Option<(Vec<u8>, u64)>,
    baud: f32,
}

impl Dsc {
    /// MF y HF, con la señal centrada en `center` Hz.
    pub fn hf(rate: f32, center: f32) -> Self {
        Self::new(rate, center - 85.0, center + 85.0, 100.0)
    }

    pub fn vhf(rate: f32) -> Self {
        Self::new(rate, 1300.0, 2100.0, 1200.0)
    }

    fn new(rate: f32, low: f32, high: f32, baud: f32) -> Self {
        Self {
            bits: FskBits::new(rate, low, high, baud),
            history: VecDeque::new(),
            count: 0,
            message: None,
            last: None,
            baud,
        }
    }

    /// Los bits del símbolo que empieza en el bit `at` (contado desde el principio).
    fn soft(&self, at: u64) -> Option<[f32; SYMBOL]> {
        let first = self.count - self.history.len() as u64;
        let i = usize::try_from(at.checked_sub(first)?).ok()?;
        (i + SYMBOL <= self.history.len()).then(|| std::array::from_fn(|k| self.history[i + k]))
    }

    /// Si los últimos símbolos son los de sincronismo, dónde empieza el mensaje. Con los tonos dados
    /// vuelta (recibiendo en LSB) el signo es −1.
    fn find(&self, sign: f32) -> Option<(u64, f32, Vec<u8>)> {
        let end = self.count;
        let seen: [Option<u16>; LOOK] = std::array::from_fn(|ago| {
            let at = end.checked_sub(((ago + 1) * SYMBOL) as u64)?;
            let s = self.soft(at)?;
            Some((0..SYMBOL).fold(0, |c, i| c | u16::from(s[i] * sign > 0.0) << i))
        });
        (5..=LAST_PHASING).rev().find_map(|slot| {
            let expected = |ago: usize| phasing(slot.checked_sub(ago)?).map(code);
            let hits = |odd: bool| {
                (0..LOOK)
                    .filter(|&ago| (slot + LOOK - ago) % 2 == usize::from(odd))
                    .filter(|&ago| seen[ago].is_some() && seen[ago] == expected(ago))
                    .count()
            };
            // Solo los lugares impares dicen cuánto falta.
            let numbered = hits(true);
            if numbered == 0 || numbered + hits(false) < ENOUGH {
                return None;
            }
            let start =
                (end + (FIRST * SYMBOL) as u64).checked_sub(((slot + 1) * SYMBOL) as u64)?;
            Some((start, sign, Vec::new()))
        })
    }

    fn push(&mut self, bit: f32, out: &mut Vec<Notice>) {
        if self.history.len() == 2 * SYMBOL * MAX {
            self.history.pop_front();
        }
        self.history.push_back(bit);
        self.count += 1;
        if self.message.is_none() {
            self.message = self.find(1.0).or_else(|| self.find(-1.0));
        }
        let Some((start, sign, mut symbols)) = self.message.take() else {
            return;
        };
        let at = start + (2 * symbols.len() * SYMBOL) as u64;
        let again = at + (REPEAT * SYMBOL) as u64;
        if self.count < again + SYMBOL as u64 {
            self.message = Some((start, sign, symbols));
            return;
        }
        let (Some(a), Some(b)) = (self.soft(at), self.soft(again)) else {
            return;
        };
        symbols.push(nearest(std::array::from_fn(|i| sign * (a[i] + b[i]))));
        // El control es la suma (o exclusivo) de todo, con el primer símbolo una sola vez.
        if let [first, body @ .., end, check] = &symbols[..]
            && EOS.contains(end)
            && body.iter().fold(*end, |x, s| x ^ s) == *check
            && matches!(first, 102 | 112 | 114 | 116 | 120 | 123)
        {
            symbols.pop();
            if let Some(n) = parse(&symbols) {
                let window = (SAME * self.baud) as u64;
                let repeated = self
                    .last
                    .as_ref()
                    .is_some_and(|(m, at)| *m == symbols && self.count - at < window);
                if !repeated {
                    out.push(n);
                }
                self.last = Some((symbols, self.count));
                return;
            }
            symbols.push(0);
        }
        if symbols.len() < MAX {
            self.message = Some((start, sign, symbols));
        }
    }
}

impl NoticeDecoder for Dsc {
    fn process(&mut self, audio: &[f32], out: &mut Vec<Notice>) {
        for &x in audio {
            if let Some(b) = self.bits.push(x) {
                self.push(b, out);
            }
        }
    }

    fn reset(&mut self) {
        self.history.clear();
        self.message = None;
    }
}

/// El símbolo más parecido a esos bits.
fn nearest(bits: [f32; SYMBOL]) -> u8 {
    let score = |v: u8| -> f32 {
        let c = code(v);
        (0..SYMBOL)
            .map(|i| if c >> i & 1 == 1 { bits[i] } else { -bits[i] })
            .sum()
    };
    (0..128u8)
        .max_by(|&a, &b| score(a).total_cmp(&score(b)))
        .expect("hay 128")
}

/// Recorre los símbolos de un mensaje.
struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    fn one(&mut self) -> Option<u8> {
        let (&s, rest) = self.0.split_first()?;
        self.0 = rest;
        Some(s)
    }

    /// Los símbolos hasta 99 son dos cifras.
    fn digits(&mut self, symbols: usize) -> Option<String> {
        let (s, rest) = self.0.split_at_checked(symbols)?;
        self.0 = rest;
        s.iter()
            .map(|&v| (v < 100).then(|| format!("{v:02}")))
            .collect()
    }

    /// Un número de identificación (MMSI): 9 cifras y un cero.
    fn mmsi(&mut self) -> Option<String> {
        let d = self.digits(5)?;
        Some(match d.strip_suffix('0') {
            Some(id) => id.into(),
            None => format!("{}-{}", &d[..9], &d[9..]),
        })
    }

    /// Posición: cuadrante, latitud y longitud en grados y minutos. `Some(None)` si no la sabe.
    fn position(&mut self) -> Option<Option<(f64, f64)>> {
        let d = self.digits(5)?;
        let n = |r: std::ops::Range<usize>| d[r].parse::<f64>().ok();
        let (lat, lat_min) = (n(1..3)?, n(3..5)?);
        let (lon, lon_min) = (n(5..8)?, n(8..10)?);
        let quadrant = d.as_bytes()[0] - b'0';
        if quadrant > 3 || lat > 90.0 || lon > 180.0 || lat_min >= 60.0 || lon_min >= 60.0 {
            return Some(None);
        }
        let sign = |neg: bool| if neg { -1.0 } else { 1.0 };
        Some(Some((
            sign(quadrant & 2 != 0) * (lat + lat_min / 60.0),
            sign(quadrant & 1 != 0) * (lon + lon_min / 60.0),
        )))
    }

    /// Hora UTC. `Some(None)` si no la sabe.
    fn time(&mut self) -> Option<Option<String>> {
        let d = self.digits(2)?;
        Some((d != "8888").then(|| format!("{}:{} UTC", &d[..2], &d[2..])))
    }

    /// Frecuencia o canal propuesto. `Some(None)` si no propone.
    fn frequency(&mut self) -> Option<Option<String>> {
        if self.0.starts_with(&[NONE; 3]) {
            self.0 = &self.0[3..];
            return Some(None);
        }
        let mut d = self.digits(3)?;
        Some(Some(match d.as_bytes()[0] {
            b'0'..=b'2' => {
                let hundreds: u32 = d.parse().ok()?;
                format!("{}.{} kHz", hundreds / 10, hundreds % 10)
            }
            b'4' => {
                d.push_str(&self.digits(1)?);
                let tens: u32 = d[1..].parse().ok()?;
                format!("{}.{:02} kHz", tens / 100, tens % 100)
            }
            b'9' => format!("VHF {}", d[2..].trim_start_matches('0')),
            _ => d[1..].trim_start_matches('0').to_string(),
        }))
    }
}

fn unknown(code: u8) -> Text {
    text!("código {code}", "code {code}")
}

fn nature(code: u8) -> Text {
    match code {
        100 => text!("incendio o explosión", "fire or explosion"),
        101 => text!("inundación", "flooding"),
        102 => text!("colisión", "collision"),
        103 => text!("varadura", "grounding"),
        104 => text!(
            "escora, peligro de volcar",
            "listing, in danger of capsizing"
        ),
        105 => text!("se hunde", "sinking"),
        106 => text!("sin gobierno y a la deriva", "disabled and adrift"),
        107 => text!("sin especificar", "undesignated"),
        108 => text!("abandono del barco", "abandoning ship"),
        109 => text!("piratería o ataque armado", "piracy or armed attack"),
        110 => text!("hombre al agua", "man overboard"),
        112 => text!("radiobaliza activada", "EPIRB emission"),
        _ => unknown(code),
    }
}

fn first_command(code: u8) -> Text {
    match code {
        100 => text!("telefonía FM", "FM telephony"),
        101 => text!("telefonía FM dúplex", "FM duplex telephony"),
        103 => text!("sondeo", "polling"),
        104 => text!("no puede atender", "unable to comply"),
        105 => text!("fin de la comunicación", "end of call"),
        106 => text!("datos", "data"),
        109 => text!("telefonía BLU", "SSB telephony"),
        110 => text!("acuse de socorro", "distress acknowledgement"),
        112 => text!("retransmisión de socorro", "distress relay"),
        113 => text!("teletipo FEC", "FEC teletype"),
        115 => text!("teletipo ARQ", "ARQ teletype"),
        118 => text!("prueba", "test"),
        121 => text!("posición", "position"),
        _ => unknown(code),
    }
}

fn second_command(code: u8) -> Text {
    match code {
        100 => text!("sin motivo", "no reason given"),
        101 => text!("central congestionada", "congestion at switching centre"),
        102 => text!("ocupado", "busy"),
        103 => text!("en espera", "queued"),
        104 => text!("estación bloqueada", "station barred"),
        105 => text!("sin operador", "no operator available"),
        106 => text!("operador ausente", "operator temporarily unavailable"),
        107 => text!("equipo desactivado", "equipment disabled"),
        108 => text!("no puede usar ese canal", "unable to use that channel"),
        109 => text!("no puede usar ese modo", "unable to use that mode"),
        110 => text!(
            "de un Estado neutral",
            "from a State not party to the conflict"
        ),
        111 => text!("transporte sanitario", "medical transport"),
        112 => text!("teléfono público", "pay phone"),
        113 => text!("fax", "fax"),
        _ => unknown(code),
    }
}

fn coordinates((lat, lon): (f64, f64)) -> String {
    let part = |v: f64, pos: char, neg: char| {
        let minutes = (v.abs() * 60.0).round() as u32;
        let side = if v < 0.0 { neg } else { pos };
        format!("{}°{:02}′ {side}", minutes / 60, minutes % 60)
    };
    format!("{}, {}", part(lat, 'N', 'S'), part(lon, 'E', 'O'))
}

/// Las coordenadas en cada idioma (en castellano, el oeste es O).
fn coordinates_text(p: (f64, f64)) -> Text {
    let es = coordinates(p);
    Text {
        en: es.replace('O', "W"),
        es,
    }
}

/// Área geográfica: esquina noroeste, y cuántos grados abarca hacia el sur y el este.
fn area(d: &str) -> Option<Text> {
    let n = |r: std::ops::Range<usize>| d[r].parse::<f64>().ok();
    let quadrant = n(0..1)? as u8;
    let lat = if quadrant & 2 != 0 { -1.0 } else { 1.0 } * n(1..3)?;
    let lon = if quadrant & 1 != 0 { -1.0 } else { 1.0 } * n(3..6)?;
    let (from, to) = (
        coordinates_text((lat, lon)),
        coordinates_text((lat - n(6..8)?, lon + n(8..10)?)),
    );
    Some(Text {
        es: format!("de {} a {}", from.es, to.es),
        en: format!("from {} to {}", from.en, to.en),
    })
}

/// Interpreta un mensaje ya comprobado: del especificador de formato (dos veces) al fin.
fn parse(symbols: &[u8]) -> Option<Notice> {
    let raw: Vec<String> = symbols.iter().map(|s| format!("{s:03}")).collect();
    let raw = raw.join(" ");
    let format = symbols[0];
    let end = *symbols.last()?;
    let mut r = Reader(symbols.get(2..symbols.len() - 1)?);
    let mut n = Notice::new(Text::default(), String::new());
    let mut to = None;
    match format {
        112 | 116 => {}
        102 => to = Some(area(&r.digits(5)?)?),
        _ => {
            let id = r.mmsi()?;
            n.callee = Some(id.clone());
            to = Some(Text::same(id));
        }
    }
    let category = if format == 112 { 112 } else { r.one()? };
    let from = r.mmsi()?;
    let mut command = None;
    if format != 112 {
        command = Some(r.one()?);
    }
    let distress = category == 112;
    n.report.alert = distress || category == 110;
    n.report.title = match (format, category, command) {
        (112, ..) => text!("Alerta de socorro", "Distress alert"),
        (_, 112, Some(110)) => text!("Acuse de socorro", "Distress acknowledgement"),
        (_, 112, _) => text!("Retransmisión de socorro", "Distress relay"),
        (_, 110, _) => text!("Urgencia", "Urgency"),
        (_, 108, Some(118)) => text!("Prueba", "Test"),
        (_, 108, _) => text!("Seguridad", "Safety"),
        (_, 100 | 106, _) => text!("Llamada", "Call"),
        _ => return None,
    };
    n.field(text!("De", "From"), Text::same(&from));
    n.callsign = Some(from.clone());
    let everyone = || text!("todos los barcos", "all ships");
    if format != 112 {
        let to = to.unwrap_or_else(everyone);
        n.field(text!("A", "To"), to);
    }
    let mut position = None;
    let mut time = None;
    if distress {
        // En un acuse o una retransmisión, los datos son de otro barco.
        if format != 112 {
            let who = r.mmsi()?;
            n.field(
                text!("Barco en peligro", "Vessel in distress"),
                Text::same(&who),
            );
            n.callsign = Some(who);
        }
        n.field(text!("Motivo", "Nature"), nature(r.one()?));
        position = r.position()?;
        time = r.time()?;
        if let Some(c) = r.one().filter(|&c| c != NONE) {
            n.field(text!("Sigue en", "Follow-up"), first_command(c));
        }
    } else {
        let command = command?;
        let second = r.one()?;
        let mut what = vec![];
        if command != NONE {
            what.push(first_command(command));
        }
        if second != NONE {
            what.push(second_command(second));
        }
        if !what.is_empty() {
            let join = |f: fn(&Text) -> &str| what.iter().map(f).collect::<Vec<_>>().join(", ");
            let what = Text {
                es: join(|t| &t.es),
                en: join(|t| &t.en),
            };
            n.field(text!("Pide", "Command"), what);
        }
        if r.0.first() == Some(&55) {
            r.one();
            position = r.position()?;
        } else if let Some(rx) = r.frequency() {
            // Lo propone la estación que llama: su recepción y su transmisión.
            let tx = if format == 123 { None } else { r.frequency()? };
            let shown = match (rx, tx) {
                (Some(a), Some(b)) if a != b => Some(format!("{a} / {b}")),
                (a, b) => a.or(b),
            };
            if let Some(f) = shown {
                n.field(text!("Canal", "Channel"), Text::same(f));
            }
        }
        if format == 123 {
            // Teléfono: 105 o 106 dice si tiene cantidad impar o par de cifras.
            if let Some(parity) = r.one() {
                let number = r.digits(r.0.len()).unwrap_or_default();
                let number = if parity == 105 && !number.is_empty() {
                    &number[1..]
                } else {
                    &number
                };
                if !number.is_empty() {
                    n.field(text!("Teléfono", "Phone"), Text::same(number));
                }
            }
        } else if r.0.len() == 2 {
            time = r.time()?;
        }
    }
    if let Some(p) = position {
        n.field(text!("Posición", "Position"), coordinates_text(p));
        n.position = Some(p);
    }
    if let Some(t) = time {
        n.field(text!("Hora", "Time"), Text::same(t));
    }
    match end {
        117 => n.field(
            text!("Respuesta", "Reply"),
            text!("espera acuse", "acknowledgement requested"),
        ),
        122 => n.field(
            text!("Respuesta", "Reply"),
            text!("es un acuse", "acknowledgement"),
        ),
        _ => {}
    }
    n.msg = raw;
    Some(n)
}

#[cfg(test)]
mod tests {
    use super::super::report::testing::{RATE, run};
    use super::super::text::testing::noise;
    use super::*;

    /// Los bits de un mensaje completo, con sus símbolos de sincronismo y de control.
    fn bits(symbols: &[u8]) -> Vec<bool> {
        let mut dx = symbols.to_vec();
        let end = *dx.last().unwrap();
        dx.push(dx[1..].iter().fold(0, |x, s| x ^ s));
        dx.extend([end, end]);
        let mut slots = vec![end; FIRST + 2 * dx.len() + REPEAT - 1];
        for (s, v) in slots.iter_mut().enumerate() {
            if let Some(p) = phasing(s) {
                *v = p;
            }
        }
        for (k, &s) in dx.iter().enumerate() {
            slots[FIRST + 2 * k] = s;
            slots[FIRST + 2 * k + REPEAT] = s;
        }
        let mut out: Vec<bool> = (0..40).map(|i| i % 2 == 0).collect();
        for s in slots {
            out.extend((0..SYMBOL).map(|i| code(s) >> i & 1 == 1));
        }
        out
    }

    fn send(bits: &[bool], low: f32, high: f32, baud: f32) -> Vec<f32> {
        let mut phase = 0.0f32;
        let mut out = Vec::new();
        for (i, &b) in bits.iter().enumerate() {
            while (out.len() as f32) < (i + 1) as f32 * RATE / baud {
                phase += std::f32::consts::TAU * if b { low } else { high } / RATE;
                out.push(0.3 * phase.sin());
            }
        }
        out
    }

    /// Alerta de socorro de 701001041, a 34°36′ S 58°22′ O, 12:34.
    const ALERT: [u8; 17] = [
        112, 112, 70, 10, 1, 4, 10, 105, 33, 43, 60, 58, 22, 12, 34, 109, 127,
    ];
    /// Llamada de rutina a una costera, para hablar en el canal 27 de VHF.
    const CALL: [u8; 22] = [
        120, 120, 0, 70, 10, 0, 10, 100, 70, 10, 1, 4, 10, 100, 126, 90, 0, 27, 90, 0, 27, 117,
    ];

    #[test]
    fn symbols_match_the_standard() {
        // Tabla 1 de M.493, con Y = 1 y B = 0: el 125 es YBYYYYYBBY.
        let show = |v| -> String {
            (0..SYMBOL)
                .map(|i| if code(v) >> i & 1 == 1 { 'Y' } else { 'B' })
                .collect()
        };
        assert_eq!(show(125), "YBYYYYYBBY");
        assert_eq!(show(0), "BBBBBBBYYY");
        assert_eq!(show(127), "YYYYYYYBBB");
        assert_eq!(show(111), "YYYYBYYBBY");
    }

    #[test]
    fn decodes_a_distress_alert() {
        for (vhf, sigma) in [(false, 0.0), (false, 0.7), (true, 0.0), (true, 0.12)] {
            let (low, high, baud) = if vhf {
                (1300.0, 2100.0, 1200.0)
            } else {
                (615.0, 785.0, 100.0)
            };
            // En HF, también con los tonos al revés.
            let (low, high) = if sigma > 0.0 && !vhf {
                (high, low)
            } else {
                (low, high)
            };
            let mut n = noise(sigma);
            let mut audio: Vec<f32> = (0..7_777).map(|_| 0.0).collect();
            // Se repite, como en la práctica: se muestra una vez.
            for _ in 0..3 {
                audio.extend(send(&bits(&ALERT), low, high, baud));
            }
            audio.extend([0.0; 6_000]);
            audio.iter_mut().for_each(|x| *x += n());
            let mut d = if vhf {
                Dsc::vhf(RATE)
            } else {
                Dsc::hf(RATE, 700.0)
            };
            let got = run(&mut d, &audio);
            assert_eq!(got.len(), 1, "vhf {vhf}, ruido {sigma}");
            let n = &got[0];
            assert!(n.report.alert);
            assert_eq!(n.report.title.es, "Alerta de socorro");
            assert_eq!(n.callsign.as_deref(), Some("701001041"));
            let (lat, lon) = n.position.unwrap();
            assert!((lat + 34.6).abs() < 1e-6 && (lon + 58.0 + 22.0 / 60.0).abs() < 1e-6);
            let shown: Vec<_> = n.report.fields.iter().map(|f| f.1.en.as_str()).collect();
            assert_eq!(
                shown,
                [
                    "701001041",
                    "sinking",
                    "SSB telephony",
                    "34°36′ S, 58°22′ W",
                    "12:34 UTC"
                ]
            );
        }
    }

    /// Qué parte de los mensajes se recibe con cada nivel de ruido.
    #[test]
    #[ignore = "mide sensibilidad"]
    fn sensitivity() {
        for vhf in [false, true] {
            let (low, high, baud) = if vhf {
                (1300.0, 2100.0, 1200.0)
            } else {
                (615.0, 785.0, 100.0)
            };
            let clean = send(&bits(&ALERT), low, high, baud);
            for eb_n0 in [7.0f32, 8.0, 9.0] {
                let sigma = (0.045 * RATE / baud / 2.0 / 10f32.powf(eb_n0 / 10.0)).sqrt();
                let mut n = noise(sigma);
                let good = (0..40)
                    .filter(|i| {
                        let mut x: Vec<f32> = (0..3_000 + i * 7).map(|_| n()).collect();
                        x.extend(clean.iter().map(|v| v + n()));
                        x.extend((0..600).map(|_| n()));
                        let mut d = if vhf {
                            Dsc::vhf(RATE)
                        } else {
                            Dsc::hf(RATE, 700.0)
                        };
                        !run(&mut d, &x).is_empty()
                    })
                    .count();
                println!("vhf {vhf}, Eb/N0 {eb_n0} dB: {good}/40");
            }
        }
    }

    #[test]
    fn reads_calls_and_rejects_damaged_ones() {
        let n = parse(&CALL).unwrap();
        assert_eq!(n.report.title.es, "Llamada");
        assert_eq!(n.callee.as_deref(), Some("007010001"));
        let shown: Vec<_> = n.report.fields.iter().map(|f| f.1.es.as_str()).collect();
        assert_eq!(
            shown,
            [
                "701001041",
                "007010001",
                "telefonía FM",
                "VHF 27",
                "espera acuse"
            ]
        );
        // Las dos copias de un símbolo cambiadas por otro: el control no da.
        let mut b = bits(&CALL);
        let at = 40 + (FIRST + 2 * 9) * SYMBOL;
        for start in [at, at + REPEAT * SYMBOL] {
            (0..SYMBOL).for_each(|i| b[start + i] = code(33) >> i & 1 == 1);
        }
        let audio = send(&b, 615.0, 785.0, 100.0);
        assert_eq!(run(&mut Dsc::hf(RATE, 700.0), &audio), []);
    }

    #[test]
    fn noise_invents_nothing() {
        let mut n = noise(0.3);
        let audio: Vec<f32> = (0..12_000 * 120).map(|_| n()).collect();
        assert_eq!(run(&mut Dsc::vhf(RATE), &audio), []);
        assert_eq!(run(&mut Dsc::hf(RATE, 700.0), &audio), []);
    }
}
