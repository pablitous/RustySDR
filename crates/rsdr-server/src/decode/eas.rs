//! EAS y SAME: los avisos de emergencia de Estados Unidos y Canadá, en las FM comerciales y en la
//! radio del servicio meteorológico (162,400 a 162,550 MHz).
//!
//! El encabezado va en dos tonos (2083,3 y 1562,5 Hz) a 520,83 baudios y se manda tres veces: se
//! muestra cuando dos coinciden, o el resultado de votar bit por bit entre las tres.

use super::report::{Notice, NoticeDecoder};
use super::tone::FskBits;
use rsdr_core::{Text, text};
use std::collections::VecDeque;

const BAUD: f32 = 520.833;
const MARK: f32 = 2083.333;
const SPACE: f32 = 1562.5;
/// Lo que va antes de cada encabezado, y las dos formas de empezar.
const PREAMBLE: u8 = 0xAB;
const START: &[u8] = b"ZCZC";
const END: &[u8] = b"NNNN";
/// Lo más largo que puede ser un encabezado, en letras.
const MAX: usize = 268;
/// Cuánto se esperan las otras copias (s).
const WAIT: f32 = 4.0;

pub struct Eas {
    bits: FskBits,
    /// Últimos 48 bits, para encontrar el comienzo.
    recent: VecDeque<f32>,
    /// El encabezado en curso, desde después de `ZCZC`.
    current: Option<Vec<f32>>,
    /// Las copias que ya llegaron, y cuántos bits pasaron desde la última.
    copies: Vec<Vec<f32>>,
    quiet: u32,
    /// Ya se mostró este aviso, o el final.
    shown: bool,
    ended: u32,
}

/// Las letras de esos bits, el menos importante primero.
fn letters(bits: &[f32]) -> Vec<u8> {
    bits.as_chunks::<8>()
        .0
        .iter()
        .map(|b| (0..8).fold(0, |c, i| c | u8::from(b[i] > 0.0) << i))
        .collect()
}

/// El encabezado termina en el tercer guión después del signo más.
fn complete(text: &[u8]) -> bool {
    text.iter()
        .position(|&c| c == b'+')
        .is_some_and(|p| text[p..].iter().filter(|&&c| c == b'-').count() >= 3)
}

impl Eas {
    pub fn new(rate: f32) -> Self {
        Self {
            bits: FskBits::new(rate, MARK, SPACE, BAUD),
            recent: VecDeque::new(),
            current: None,
            copies: Vec::new(),
            quiet: 0,
            shown: false,
            ended: u32::MAX,
        }
    }

    fn push(&mut self, bit: f32, out: &mut Vec<Notice>) {
        self.quiet = self.quiet.saturating_add(1);
        self.ended = self.ended.saturating_add(1);
        if let Some(mut bits) = self.current.take() {
            bits.push(bit);
            let whole = bits.len().is_multiple_of(8);
            let text = if whole { letters(&bits) } else { Vec::new() };
            if whole && complete(&text) {
                self.copies.push(bits);
                self.quiet = 0;
                self.decide(false, out);
            } else if bits.len() < 8 * MAX
                // Con una letra rota más adelante, igual sirve para votar.
                && (text.len() > 20 || text.last().is_none_or(|c| (0x20..0x7F).contains(c)))
            {
                self.current = Some(bits);
            }
            return;
        }
        if self.quiet > (WAIT * BAUD) as u32 && !self.copies.is_empty() {
            self.decide(true, out);
            self.copies.clear();
            self.shown = false;
        }
        if self.recent.len() == 48 {
            self.recent.pop_front();
        }
        self.recent.push_back(bit);
        if self.recent.len() < 48 {
            return;
        }
        let seen: Vec<f32> = self.recent.iter().copied().collect();
        let differs = |word: &[u8]| {
            let expected = [&[PREAMBLE, PREAMBLE], word].concat();
            (0..48)
                .filter(|&i| (seen[i] > 0.0) != (expected[i / 8] >> (i % 8) & 1 == 1))
                .count()
        };
        if differs(START) <= 3 {
            self.current = Some(Vec::new());
            self.recent.clear();
        } else if differs(END) <= 3 {
            self.recent.clear();
            // También va tres veces.
            if self.ended > (WAIT * BAUD) as u32 {
                out.push(Notice::new(
                    text!("Fin del aviso", "End of message"),
                    "NNNN",
                ));
            }
            self.ended = 0;
        }
    }

    /// Muestra el aviso si ya se puede confiar; `last`: no van a llegar más copias.
    fn decide(&mut self, last: bool, out: &mut Vec<Notice>) {
        if self.shown {
            return;
        }
        let texts: Vec<Vec<u8>> = self.copies.iter().map(|b| letters(b)).collect();
        let same = (1..texts.len()).find(|&i| texts[..i].contains(&texts[i]));
        let (chosen, sure) = match same {
            Some(i) => (texts[i].clone(), true),
            None if texts.len() >= 3 => {
                // Se suman los bits de las que tienen el mismo largo.
                let len = self.copies[0].len();
                let mut sum = vec![0.0; len];
                for c in self.copies.iter().filter(|c| c.len() == len) {
                    sum.iter_mut().zip(c).for_each(|(a, b)| *a += b);
                }
                (letters(&sum), true)
            }
            None if last => (texts[0].clone(), false),
            None => return,
        };
        if let Some(n) = parse(&String::from_utf8_lossy(&chosen), sure) {
            out.push(n);
            self.shown = true;
        }
    }
}

impl NoticeDecoder for Eas {
    fn process(&mut self, audio: &[f32], out: &mut Vec<Notice>) {
        for &x in audio {
            if let Some(b) = self.bits.push(x) {
                self.push(b, out);
            }
        }
    }

    fn reset(&mut self) {
        self.recent.clear();
        self.current = None;
        self.copies.clear();
        self.shown = false;
    }
}

/// Lee `-ORG-EVE-PSSCCC-PSSCCC+TTTT-JJJHHMM-LLLLLLLL-`.
fn parse(s: &str, sure: bool) -> Option<Notice> {
    let (head, tail) = s.strip_prefix('-')?.split_once('+')?;
    let mut head = head.split('-');
    let (origin, event) = (head.next()?, head.next()?);
    let places: Vec<&str> = head.collect();
    let mut tail = tail.split('-');
    let (length, when, station) = (tail.next()?, tail.next()?, tail.next()?);
    let digits = |s: &str, n: usize| s.len() == n && s.bytes().all(|c| c.is_ascii_digit());
    let good = event.len() == 3
        && !places.is_empty()
        && places.iter().all(|p| digits(p, 6))
        && digits(length, 4)
        && digits(when, 7);
    if !good {
        return None;
    }
    let (what, alert) = event_name(event);
    let mut n = Notice::new(what, format!("ZCZC{s}"));
    n.report.alert = alert;
    n.callsign = Some(station.trim().replace('/', "-"));
    let who = match origin {
        "PEP" => text!("Presidencia", "Primary Entry Point"),
        "CIV" => text!("autoridades civiles", "civil authorities"),
        "WXR" => text!("servicio meteorológico", "weather service"),
        "EAS" => text!("una emisora", "a broadcaster"),
        _ => Text::same(origin),
    };
    n.field(text!("De", "From"), who);
    n.field(text!("Emisora", "Station"), Text::same(station.trim()));
    let mut states: Vec<&str> = Vec::new();
    for p in &places {
        let name = state(&p[1..3]);
        if !states.contains(&name) {
            states.push(name);
        }
    }
    let (count, codes) = (places.len(), places.join(", "));
    let states = states.join(", ");
    n.field(
        text!("Zonas ({count})", "Areas ({count})"),
        Text::same(format!("{states}: {codes}")),
    );
    n.field(
        text!("Dura", "Lasts"),
        Text::same(format!("{}:{} h", &length[..2], &length[2..])),
    );
    let (day, hour, minute) = (&when[..3], &when[3..5], &when[5..]);
    n.field(
        text!("Emitido", "Issued"),
        text!(
            "día {day} del año, {hour}:{minute} UTC",
            "day {day} of the year, {hour}:{minute} UTC"
        ),
    );
    if !sure {
        n.field(
            text!("Ojo", "Note"),
            text!(
                "llegó una sola copia: puede tener errores",
                "only one copy arrived: it may have errors"
            ),
        );
    }
    Some(n)
}

/// Nombre del aviso, y si es una emergencia (y no una prueba o un anuncio).
#[rustfmt::skip]
fn event_name(code: &str) -> (Text, bool) {
    let t = match code {
        "EAN" => text!("Emergencia nacional", "National emergency message"),
        "NPT" => return (text!("Prueba nacional", "National test"), false),
        "RMT" => return (text!("Prueba mensual", "Required monthly test"), false),
        "RWT" => return (text!("Prueba semanal", "Required weekly test"), false),
        "DMO" => return (text!("Demostración", "Practice or demo"), false),
        "NIC" => return (text!("Centro nacional de información", "National information center"), false),
        "ADR" => return (text!("Mensaje administrativo", "Administrative message"), false),
        "NMN" => return (text!("Aviso de red", "Network message notification"), false),
        "SVS" => return (text!("Parte de tiempo severo", "Severe weather statement"), false),
        "SPS" => return (text!("Parte meteorológico especial", "Special weather statement"), false),
        "FFS" => return (text!("Parte de inundación repentina", "Flash flood statement"), false),
        "FLS" => return (text!("Parte de inundación", "Flood statement"), false),
        "HLS" => return (text!("Parte de huracán", "Hurricane statement"), false),
        "TOR" => text!("Alerta de tornado", "Tornado warning"),
        "TOA" => text!("Vigilancia de tornado", "Tornado watch"),
        "TOE" => text!("Falla del teléfono de emergencias", "911 telephone outage"),
        "SVR" => text!("Alerta de tormenta severa", "Severe thunderstorm warning"),
        "SVA" => text!("Vigilancia de tormenta severa", "Severe thunderstorm watch"),
        "SMW" => text!("Alerta marítima especial", "Special marine warning"),
        "SQW" => text!("Alerta de ráfaga de nieve", "Snow squall warning"),
        "EWW" => text!("Alerta de viento extremo", "Extreme wind warning"),
        "FFW" => text!("Alerta de inundación repentina", "Flash flood warning"),
        "FFA" => text!("Vigilancia de inundación repentina", "Flash flood watch"),
        "FLW" => text!("Alerta de inundación", "Flood warning"),
        "FLA" => text!("Vigilancia de inundación", "Flood watch"),
        "CFW" => text!("Alerta de inundación costera", "Coastal flood warning"),
        "CFA" => text!("Vigilancia de inundación costera", "Coastal flood watch"),
        "HUW" => text!("Alerta de huracán", "Hurricane warning"),
        "HUA" => text!("Vigilancia de huracán", "Hurricane watch"),
        "TRW" => text!("Alerta de tormenta tropical", "Tropical storm warning"),
        "TRA" => text!("Vigilancia de tormenta tropical", "Tropical storm watch"),
        "SSW" => text!("Alerta de marejada", "Storm surge warning"),
        "SSA" => text!("Vigilancia de marejada", "Storm surge watch"),
        "TSW" => text!("Alerta de tsunami", "Tsunami warning"),
        "TSA" => text!("Vigilancia de tsunami", "Tsunami watch"),
        "HWW" => text!("Alerta de viento fuerte", "High wind warning"),
        "HWA" => text!("Vigilancia de viento fuerte", "High wind watch"),
        "WSW" => text!("Alerta de tormenta invernal", "Winter storm warning"),
        "WSA" => text!("Vigilancia de tormenta invernal", "Winter storm watch"),
        "BZW" => text!("Alerta de ventisca", "Blizzard warning"),
        "DSW" => text!("Alerta de tormenta de polvo", "Dust storm warning"),
        "AVW" => text!("Alerta de avalancha", "Avalanche warning"),
        "AVA" => text!("Vigilancia de avalancha", "Avalanche watch"),
        "EQW" => text!("Alerta de terremoto", "Earthquake warning"),
        "VOW" => text!("Alerta de volcán", "Volcano warning"),
        "FRW" => text!("Alerta de incendio", "Fire warning"),
        "HMW" => text!("Alerta de materiales peligrosos", "Hazardous materials warning"),
        "NUW" => text!("Alerta nuclear", "Nuclear power plant warning"),
        "RHW" => text!("Alerta radiológica", "Radiological hazard warning"),
        "CDW" => text!("Alerta de peligro civil", "Civil danger warning"),
        "CEM" => text!("Emergencia civil", "Civil emergency message"),
        "LAE" => text!("Emergencia local", "Local area emergency"),
        "LEW" => text!("Alerta policial", "Law enforcement warning"),
        "EVI" => text!("Evacuación inmediata", "Immediate evacuation"),
        "SPW" => text!("Refugiarse en el lugar", "Shelter in place warning"),
        "CAE" => text!("Menor desaparecido", "Child abduction emergency"),
        "BLU" => text!("Alerta azul", "Blue alert"),
        "MEP" => text!("Persona desaparecida en peligro", "Missing endangered persons"),
        _ => {
            // La última letra dice de qué clase es.
            return match code.as_bytes()[2] {
                b'W' => (text!("Alerta {code}", "Warning {code}"), true),
                b'A' => (text!("Vigilancia {code}", "Watch {code}"), true),
                b'E' => (text!("Emergencia {code}", "Emergency {code}"), true),
                b'S' => (text!("Parte {code}", "Statement {code}"), false),
                _ => (text!("Aviso {code}", "Message {code}"), false),
            };
        }
    };
    (t, true)
}

/// Estado, por su código FIPS.
#[rustfmt::skip]
fn state(code: &str) -> &str {
    const STATES: [(&str, &str); 57] = [
        ("01", "AL"), ("02", "AK"), ("04", "AZ"), ("05", "AR"), ("06", "CA"), ("08", "CO"), ("09", "CT"),
        ("10", "DE"), ("11", "DC"), ("12", "FL"), ("13", "GA"), ("15", "HI"), ("16", "ID"), ("17", "IL"),
        ("18", "IN"), ("19", "IA"), ("20", "KS"), ("21", "KY"), ("22", "LA"), ("23", "ME"), ("24", "MD"),
        ("25", "MA"), ("26", "MI"), ("27", "MN"), ("28", "MS"), ("29", "MO"), ("30", "MT"), ("31", "NE"),
        ("32", "NV"), ("33", "NH"), ("34", "NJ"), ("35", "NM"), ("36", "NY"), ("37", "NC"), ("38", "ND"),
        ("39", "OH"), ("40", "OK"), ("41", "OR"), ("42", "PA"), ("44", "RI"), ("45", "SC"), ("46", "SD"),
        ("47", "TN"), ("48", "TX"), ("49", "UT"), ("50", "VT"), ("51", "VA"), ("53", "WA"), ("54", "WV"),
        ("55", "WI"), ("56", "WY"), ("60", "AS"), ("66", "GU"), ("69", "MP"), ("72", "PR"), ("78", "VI"),
        ("00", "US"),
    ];
    STATES.iter().find(|s| s.0 == code).map_or(code, |s| s.1)
}

#[cfg(test)]
mod tests {
    use super::super::report::testing::{RATE, run};
    use super::super::text::testing::noise;
    use super::*;

    /// `damage`: letras del encabezado que llegan mal en cada copia.
    fn send(text: &str, damage: &[&[usize]]) -> Vec<f32> {
        let mut out = vec![0.0; 6_000];
        let mut phase = 0.0f32;
        for bad in damage {
            let mut bytes = vec![PREAMBLE; 16];
            let first = bytes.len();
            bytes.extend(text.bytes());
            bad.iter().for_each(|&i| bytes[first + i] ^= 0x05);
            let start = out.len() as f32;
            for i in 0..bytes.len() * 8 {
                let mark = bytes[i / 8] >> (i % 8) & 1 == 1;
                while (out.len() as f32) < start + (i + 1) as f32 * RATE / BAUD {
                    phase += std::f32::consts::TAU * if mark { MARK } else { SPACE } / RATE;
                    out.push(0.3 * phase.sin());
                }
            }
            out.extend([0.0; 12_000]);
        }
        out.extend([0.0; 60_000]);
        out
    }

    const TORNADO: &str = "ZCZC-WXR-TOR-039173-039051+0030-1591829-KCLE/NWS-";

    #[test]
    fn reads_alerts() {
        for (damage, sigma) in [
            (&[&[][..], &[], &[]][..], 0.0),
            (&[&[], &[], &[]], 0.15),
            // Cada copia con un error distinto: sale votando.
            (&[&[20], &[30], &[12]], 0.0),
        ] {
            let mut x = send(TORNADO, damage);
            let mut n = noise(sigma);
            x.iter_mut().for_each(|v| *v += n());
            let got = run(&mut Eas::new(RATE), &x);
            assert_eq!(got.len(), 1, "{damage:?}");
            let n = &got[0];
            assert_eq!(n.msg, TORNADO);
            assert!(n.report.alert);
            assert_eq!(n.report.title.es, "Alerta de tornado");
            assert_eq!(n.report.fields[2].1.es, "OH: 039173, 039051");
            assert_eq!(n.report.fields.len(), 5);
        }
        // Una sola copia: se avisa que no es segura.
        let got = run(&mut Eas::new(RATE), &send(TORNADO, &[&[]]));
        assert_eq!(got[0].report.fields.len(), 6);
    }

    #[test]
    fn reads_the_end_once() {
        let got = run(&mut Eas::new(RATE), &send("NNNN", &[&[], &[], &[]]));
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].report.title.en, "End of message");
    }

    #[test]
    fn noise_invents_nothing() {
        let mut n = noise(0.3);
        let x: Vec<f32> = (0..12_000 * 120).map(|_| n()).collect();
        assert_eq!(run(&mut Eas::new(RATE), &x), []);
    }
}
