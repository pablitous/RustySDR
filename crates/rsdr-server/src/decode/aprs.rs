//! Tramas AX.25 y paquetes APRS: posiciones (normal, comprimida y Mic-E), objetos, ítems,
//! estado, mensajes y clima.

use super::afsk::AfskDemod;
use super::wsjt;
use crate::dsp::DspOutput;
use serde::Serialize;
use tokio::sync::mpsc;

/// Una trama AX.25 de tipo UI.
#[derive(Clone, Debug, PartialEq)]
pub struct Ax25 {
    pub source: String,
    pub dest: String,
    /// Digipeaters; los que ya repitieron llevan `*`.
    pub path: Vec<String>,
    pub info: Vec<u8>,
}

impl Ax25 {
    pub fn parse(frame: &[u8]) -> Option<Self> {
        let mut addrs = Vec::new();
        let mut i = 0;
        loop {
            let a = frame.get(i..i + 7)?;
            let call: String = a[..6]
                .iter()
                .map(|b| (b >> 1) as char)
                .collect::<String>()
                .trim_end()
                .to_string();
            if call.is_empty() || !call.bytes().all(|b| b.is_ascii_alphanumeric()) {
                return None;
            }
            let ssid = (a[6] >> 1) & 0x0F;
            let repeated = a[6] & 0x80 != 0;
            let mut s = if ssid > 0 {
                format!("{call}-{ssid}")
            } else {
                call
            };
            if addrs.len() >= 2 && repeated {
                s.push('*');
            }
            addrs.push(s);
            i += 7;
            if a[6] & 1 != 0 {
                break;
            }
            if addrs.len() > 10 {
                return None;
            }
        }
        if addrs.len() < 2 {
            return None;
        }
        // Control 0x03 (UI) y protocolo 0xF0 (sin capa 3).
        if frame.get(i) != Some(&0x03) || frame.get(i + 1) != Some(&0xF0) {
            return None;
        }
        let dest = addrs.remove(0);
        let source = addrs.remove(0);
        Some(Self {
            source,
            dest,
            path: addrs,
            info: frame[i + 2..].to_vec(),
        })
    }

    /// De un paquete en formato TNC2, como lo mandan los que usan LoRa.
    pub fn from_tnc2(line: &[u8]) -> Option<Self> {
        let end = line
            .iter()
            .position(|b| b"\r\n\0".contains(b))
            .unwrap_or(line.len());
        let line = &line[..end];
        let colon = line.iter().position(|b| *b == b':')?;
        let (source, rest) = std::str::from_utf8(&line[..colon]).ok()?.split_once('>')?;
        let mut path = rest.split(',').map(String::from);
        let call = |s: &str| {
            (1..=10).contains(&s.trim_end_matches('*').len())
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'*')
        };
        let dest = path.next()?;
        let path: Vec<String> = path.collect();
        if !call(source) || !call(&dest) || !path.iter().all(|p| call(p)) {
            return None;
        }
        Some(Self {
            source: source.into(),
            dest,
            path,
            info: line[colon + 1..].to_vec(),
        })
    }

    /// Quién, a quién y por dónde pasó, hasta los dos puntos.
    fn header(&self) -> String {
        let mut s = format!("{}>{}", self.source, self.dest);
        for p in &self.path {
            s.push(',');
            s.push_str(p);
        }
        s.push(':');
        s
    }

    /// Formato TNC2 sin tocar el contenido, que puede no ser texto.
    pub fn raw(&self) -> Vec<u8> {
        let mut s = self.header().into_bytes();
        s.extend(&self.info);
        s
    }

    /// Formato TNC2: `LU1ABC-9>APRS,WIDE1-1*:!3436.00S/...`
    pub fn tnc2(&self) -> String {
        let mut s = self.header();
        s.push_str(&String::from_utf8_lossy(&self.info).replace(['\r', '\n'], " "));
        s.trim_end().to_string()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Aprs {
    /// `position`, `object`, `item`, `status`, `message`, `weather`, `telemetry`, `other`.
    pub kind: &'static str,
    /// Estación (u objeto/ítem) que se ubica en el mapa.
    pub name: String,
    pub lat: Option<f64>,
    pub lon: Option<f64>,
    /// Tabla y código del símbolo APRS (`/>` = auto).
    pub symbol: Option<String>,
    pub comment: String,
    /// Velocidad en km/h y rumbo en grados, si los trae.
    pub speed_kmh: Option<f64>,
    pub course: Option<u16>,
    pub altitude_m: Option<f64>,
    /// Destinatario de un mensaje.
    pub to: Option<String>,
    pub weather: Option<Weather>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Weather {
    pub temp_c: Option<f64>,
    pub humidity: Option<u8>,
    pub wind_kmh: Option<f64>,
    pub wind_dir: Option<u16>,
    pub gust_kmh: Option<f64>,
    pub pressure_hpa: Option<f64>,
    pub rain_1h_mm: Option<f64>,
}

impl Aprs {
    pub fn parse(p: &Ax25) -> Self {
        let info = String::from_utf8_lossy(&p.info).to_string();
        let mut a = Aprs {
            kind: "other",
            name: p.source.clone(),
            ..Default::default()
        };
        let Some(t) = info.chars().next() else {
            return a;
        };
        let body = &info[t.len_utf8()..];
        match t {
            '!' | '=' => a.position(body),
            '/' | '@' => {
                if let Some(rest) = body.get(7..) {
                    a.position(rest);
                }
            }
            ';' if body.is_char_boundary(9) && body.is_char_boundary(17) => {
                a.kind = "object";
                a.name = body[..9].trim().to_string();
                a.position(&body[17..]);
                a.kind = "object";
            }
            ')' => {
                if let Some(end) = body.find(['!', '_']).filter(|i| *i < 10) {
                    a.name = body[..end].trim().to_string();
                    a.position(&body[end + 1..]);
                }
                a.kind = "item";
            }
            '`' | '\'' | '\u{1c}' | '\u{1d}' => a.mic_e(&p.dest, &p.info[1..]),
            '>' => {
                a.kind = "status";
                a.comment = body.trim().to_string();
            }
            ':' if body.len() >= 10 && body.as_bytes()[9] == b':' => {
                a.kind = if body.starts_with("BLN") {
                    "bulletin"
                } else {
                    "message"
                };
                a.to = Some(body[..9].trim().to_string());
                // `{NN` al final es el número de mensaje (para el acuse de recibo).
                let text = &body[10..];
                a.comment = text
                    .rsplit_once('{')
                    .map_or(text, |(t, _)| t)
                    .trim()
                    .to_string();
            }
            '_' => {
                a.kind = "weather";
                a.weather = parse_weather(body.get(8..).unwrap_or(""), &mut a.comment);
            }
            'T' => {
                a.kind = "telemetry";
                a.comment = body.trim().to_string();
            }
            _ => {
                // Algunas estaciones ponen la posición más adelante en el texto.
                if let Some(i) = info.find('!').filter(|&i| i > 0 && i < 40) {
                    a.position(&info[i + 1..]);
                } else {
                    a.comment = info.trim().to_string();
                }
            }
        }
        a
    }

    /// Lo que la interfaz muestra del paquete.
    pub fn details(&self, p: &Ax25) -> serde_json::Value {
        serde_json::json!({
            "source": p.source,
            "kind": self.kind,
            "comment": self.comment,
            "speed_kmh": self.speed_kmh,
            "course": self.course,
            "altitude_m": self.altitude_m,
            "weather": self.weather,
            "path": p.path,
        })
    }

    fn position(&mut self, s: &str) {
        self.kind = "position";
        let b = s.as_bytes();
        if b.len() >= 19 && b[0].is_ascii_digit() {
            // Sin comprimir: DDMM.mmN/DDDMM.mmW>
            let (Some(lat), Some(lon)) = (
                s.get(..8).and_then(parse_lat),
                s.get(9..18).and_then(parse_lon),
            ) else {
                return;
            };
            self.lat = Some(lat);
            self.lon = Some(lon);
            self.symbol = Some(format!("{}{}", b[8] as char, b[18] as char));
            self.extension(s.get(19..).unwrap_or(""));
        } else if b.len() >= 13 {
            // Comprimida: tabla, 4 bytes de latitud y 4 de longitud en base 91, símbolo, cs, tipo.
            let (Some(y), Some(x)) = (base91(&b[1..5]), base91(&b[5..9])) else {
                return;
            };
            self.lat = Some(90.0 - y as f64 / 380_926.0);
            self.lon = Some(-180.0 + x as f64 / 190_463.0);
            self.symbol = Some(format!("{}{}", b[0] as char, b[9] as char));
            let (c, sp) = (b[10], b[11]);
            if c != b' '
                && (b'!'..=b'z').contains(&c)
                && (b'!'..=b'z').contains(&sp)
                && b.len() > 12
            {
                let t = b[12].wrapping_sub(33);
                if (t >> 3) & 3 == 2 {
                    let cs = (c - 33) as i32 * 91 + (sp - 33) as i32;
                    self.altitude_m = Some(1.002f64.powi(cs) * 0.3048);
                } else if c - 33 <= 89 {
                    self.course = Some((c - 33) as u16 * 4);
                    self.speed_kmh = Some((1.08f64.powi((sp - 33) as i32) - 1.0) * 1.852);
                }
            }
            self.comment = s.get(13..).unwrap_or("").trim().to_string();
            self.comment_extras();
        }
        if self.symbol.as_deref().is_some_and(|s| s.ends_with('_')) {
            let mut c = std::mem::take(&mut self.comment);
            self.weather = parse_weather_ext(&mut c);
            self.comment = c;
            self.kind = if self.kind == "position" {
                "weather"
            } else {
                self.kind
            };
        }
    }

    /// Lo que sigue a la posición: rumbo/velocidad `CCC/SSS`, y el comentario.
    fn extension(&mut self, rest: &str) {
        let r = rest.as_bytes();
        let mut c = rest;
        if r.len() >= 7
            && r[3] == b'/'
            && r[..3].iter().all(u8::is_ascii_digit)
            && r[4..7].iter().all(u8::is_ascii_digit)
        {
            let course: u16 = rest[..3].parse().unwrap_or(0);
            let speed: f64 = rest[4..7].parse().unwrap_or(0.0);
            if !self.symbol.as_deref().is_some_and(|s| s.ends_with('_')) {
                self.course = (course > 0).then_some(course % 360);
                self.speed_kmh = Some(speed * 1.852);
                c = &rest[7..];
            }
        }
        self.comment = c.trim().to_string();
        self.comment_extras();
    }

    /// Altura `/A=001234` (pies) dentro del comentario.
    fn comment_extras(&mut self) {
        if let Some(i) = self.comment.find("/A=")
            && let Some(ft) = self
                .comment
                .get(i + 3..i + 9)
                .and_then(|s| s.parse::<f64>().ok())
        {
            self.altitude_m = Some(ft * 0.3048);
            self.comment.replace_range(i..i + 9, "");
            self.comment = self.comment.trim().to_string();
        }
    }

    /// Mic-E: la latitud va en el destino y la longitud, velocidad y rumbo en la información.
    fn mic_e(&mut self, dest: &str, b: &[u8]) {
        self.kind = "position";
        let d: Vec<u8> = dest.split('-').next().unwrap_or("").bytes().collect();
        if d.len() < 6 || b.len() < 8 {
            return;
        }
        let digit = |c: u8| -> Option<u8> {
            match c {
                b'0'..=b'9' => Some(c - b'0'),
                b'A'..=b'J' => Some(c - b'A'),
                b'P'..=b'Y' => Some(c - b'P'),
                b'K' | b'L' | b'Z' => Some(0),
                _ => None,
            }
        };
        let Some(ds) = d[..6]
            .iter()
            .map(|&c| digit(c))
            .collect::<Option<Vec<u8>>>()
        else {
            return;
        };
        let lat = (ds[0] * 10 + ds[1]) as f64
            + ((ds[2] * 10 + ds[3]) as f64 + (ds[4] * 10 + ds[5]) as f64 / 100.0) / 60.0;
        let north = d[3] >= b'P' || d[3] == b'Z';
        let lon_offset = d[4] >= b'P' || d[4] == b'Z';
        let west = d[5] >= b'P' || d[5] == b'Z';

        let mut deg = b[0] as i32 - 28;
        if lon_offset {
            deg += 100;
        }
        if (180..=189).contains(&deg) {
            deg -= 80;
        } else if (190..=199).contains(&deg) {
            deg -= 190;
        }
        let mut min = b[1] as i32 - 28;
        if min >= 60 {
            min -= 60;
        }
        let hund = b[2] as i32 - 28;
        let lon = deg as f64 + (min as f64 + hund as f64 / 100.0) / 60.0;
        if !(0.0..=90.0).contains(&lat) || !(0.0..=180.0).contains(&lon) {
            return;
        }
        self.lat = Some(if north { lat } else { -lat });
        self.lon = Some(if west { -lon } else { lon });

        let sp = b[3] as i32 - 28;
        let dc = b[4] as i32 - 28;
        let se = b[5] as i32 - 28;
        let mut speed = sp * 10 + dc / 10;
        if speed >= 800 {
            speed -= 800;
        }
        let mut course = (dc % 10) * 100 + se;
        if course >= 400 {
            course -= 400;
        }
        self.speed_kmh = Some(speed as f64 * 1.852);
        self.course = (course > 0).then_some(course as u16 % 360);
        self.symbol = Some(format!("{}{}", b[7] as char, b[6] as char));
        let mut comment = String::from_utf8_lossy(&b[8..]).to_string();
        // Altura en base 91 terminada en `}`.
        if let Some(i) = comment.find('}')
            && i >= 3
            && let Some(v) = base91(&comment.as_bytes()[i - 3..i])
        {
            self.altitude_m = Some(v as f64 - 10_000.0);
            comment.replace_range(i - 3..=i, "");
        }
        // Prefijos de radio (Kenwood `>` `]`, Yaesu `` ` `` …) que no son texto.
        self.comment = comment
            .trim_start_matches(['>', ']', '`', '\''])
            .trim()
            .to_string();
        self.comment_extras();
    }
}

fn parse_lat(s: &str) -> Option<f64> {
    let s = s.replace(' ', "0");
    let deg: f64 = s.get(0..2)?.parse().ok()?;
    let min: f64 = s.get(2..7)?.parse().ok()?;
    let v = deg + min / 60.0;
    match s.as_bytes().get(7)? {
        b'N' | b'n' => Some(v),
        b'S' | b's' => Some(-v),
        _ => None,
    }
    .filter(|v| v.abs() <= 90.0)
}

fn parse_lon(s: &str) -> Option<f64> {
    let s = s.replace(' ', "0");
    let deg: f64 = s.get(0..3)?.parse().ok()?;
    let min: f64 = s.get(3..8)?.parse().ok()?;
    let v = deg + min / 60.0;
    match s.as_bytes().get(8)? {
        b'E' | b'e' => Some(v),
        b'W' | b'w' => Some(-v),
        _ => None,
    }
    .filter(|v| v.abs() <= 180.0)
}

fn base91(b: &[u8]) -> Option<u32> {
    b.iter().try_fold(0u32, |acc, &c| {
        (b'!'..=b'{')
            .contains(&c)
            .then(|| acc * 91 + (c - 33) as u32)
    })
}

/// Clima después de una posición con símbolo `_`: `DDD/SSSgGGGtTTT…`.
fn parse_weather_ext(comment: &mut String) -> Option<Weather> {
    let b = comment.as_bytes();
    let mut w = Weather::default();
    let mut rest = comment.as_str();
    if b.len() >= 7 && b[3] == b'/' {
        w.wind_dir = rest[..3].parse().ok();
        w.wind_kmh = rest
            .get(4..7)
            .and_then(|s| s.parse::<f64>().ok())
            .map(|mph| mph * 1.609);
        rest = rest.get(7..).unwrap_or("");
    }
    let mut out = String::new();
    let w = parse_weather_fields(rest, w, &mut out);
    *comment = out;
    w
}

/// Clima sin posición (`_MMDDHHMM` ya quitado).
fn parse_weather(s: &str, comment: &mut String) -> Option<Weather> {
    let mut w = Weather::default();
    let mut rest = s;
    if s.len() >= 8 && s.starts_with('c') && s.as_bytes()[4] == b's' {
        w.wind_dir = s[1..4].parse().ok();
        w.wind_kmh = s
            .get(5..8)
            .and_then(|s| s.parse::<f64>().ok())
            .map(|mph| mph * 1.609);
        rest = s.get(8..).unwrap_or("");
    }
    parse_weather_fields(rest, w, comment)
}

fn parse_weather_fields(mut s: &str, mut w: Weather, comment: &mut String) -> Option<Weather> {
    let num = |s: &str, n: usize| -> Option<f64> { s.get(1..1 + n)?.trim().parse::<f64>().ok() };
    while let Some(c) = s.chars().next() {
        let n = match c {
            'g' | 't' | 'r' | 'p' | 'P' => 3,
            'h' => 2,
            'b' => 5,
            _ => break,
        };
        let v = num(s, n);
        match c {
            'g' => w.gust_kmh = v.map(|mph| mph * 1.609),
            't' => w.temp_c = v.map(|f| ((f - 32.0) * 5.0 / 9.0 * 10.0).round() / 10.0),
            'r' => w.rain_1h_mm = v.map(|h| h * 0.254),
            'h' => w.humidity = v.map(|h| if h == 0.0 { 100 } else { h as u8 }),
            'b' => w.pressure_hpa = v.map(|p| p / 10.0),
            _ => {}
        }
        s = s.get(1 + n..).unwrap_or("");
    }
    *comment = s.trim().to_string();
    (w != Weather::default()).then_some(w)
}

/// APRS a partir del audio de FM.
pub struct AprsDecoder {
    afsk: AfskDemod,
    tx: mpsc::Sender<DspOutput>,
}

impl AprsDecoder {
    pub fn new(ctx: &super::Context) -> Self {
        Self {
            afsk: AfskDemod::new(wsjt::RATE),
            tx: ctx.tx.clone(),
        }
    }
}

impl super::Decoder for AprsDecoder {
    fn audio(&mut self, pcm: &[i16], dial: u64) {
        let audio: Vec<f32> = pcm.iter().map(|&s| s as f32 / 32768.0).collect();
        for f in self.afsk.process(&audio) {
            if let Some(d) = to_decoded(&f, wsjt::now_ms(), dial) {
                let _ = self.tx.try_send(DspOutput::Decoded(Box::new(d)));
            }
        }
    }

    fn retune(&mut self) {
        self.afsk = AfskDemod::new(wsjt::RATE);
    }
}

/// Trama recibida → mensaje para la interfaz y el mapa.
pub fn to_decoded(frame: &[u8], time: i64, freq: u64) -> Option<rsdr_core::protocol::Decoded> {
    let p = Ax25::parse(frame)?;
    let a = Aprs::parse(&p);
    Some(rsdr_core::protocol::Decoded {
        mode: "packet".into(),
        time,
        freq,
        msg: p.tnc2(),
        raw: Some(p.raw()),
        callsign: Some(a.name.clone()).filter(|n| !n.is_empty()),
        callee: a.to.clone(),
        lat: a.lat,
        lon: a.lon,
        symbol: a.symbol.clone(),
        aprs: Some(a.details(&p)),
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pkt(dest: &str, info: &str) -> Ax25 {
        Ax25 {
            source: "LU1ABC-9".into(),
            dest: dest.into(),
            path: vec!["WIDE1-1*".into()],
            info: info.as_bytes().to_vec(),
        }
    }

    fn near(a: Option<f64>, b: f64) -> bool {
        a.is_some_and(|a| (a - b).abs() < 0.001)
    }

    /// Lo que llega del aire puede traer cualquier cosa: nunca tiene que cortar el programa.
    #[test]
    fn odd_text_is_harmless() {
        for t in ['!', '/', '@', ';', ')', ':', '_', '>', '`', 'T', 'x'] {
            for n in 0..24 {
                for tail in [
                    "ñandú 12/34 c123s456",
                    "3436.00S/05822.50W_123/45é",
                    "9é99.99N/01620.00E_",
                ] {
                    let _ = Aprs::parse(&pkt("APRS", &format!("{t}{}{tail}", "1".repeat(n))));
                    let _ = Aprs::parse(&pkt("APRS", &format!("{t}{}é{tail}", "1".repeat(n))));
                }
            }
        }
    }

    #[test]
    fn reads_tnc2() {
        let p = Ax25::from_tnc2(b"LU1ABC-7>APLT00,WIDE1-1*:>hola\0\0").unwrap();
        assert_eq!(
            (p.source.as_str(), p.dest.as_str(), p.info.as_slice()),
            ("LU1ABC-7", "APLT00", &b">hola"[..])
        );
        assert_eq!(p.tnc2(), "LU1ABC-7>APLT00,WIDE1-1*:>hola");
        for bad in ["hola", "a b>c:d", ">b:c", "A>B,una ruta:x"] {
            assert!(Ax25::from_tnc2(bad.as_bytes()).is_none(), "{bad}");
        }
    }

    #[test]
    fn uncompressed_position() {
        let a = Aprs::parse(&pkt("APRS", "!3436.00S/05822.50W>090/036Hola /A=000100"));
        assert_eq!(a.kind, "position");
        assert!(near(a.lat, -34.6) && near(a.lon, -58.375));
        assert_eq!(a.symbol.as_deref(), Some("/>"));
        assert_eq!(a.course, Some(90));
        assert!(near(a.speed_kmh, 36.0 * 1.852));
        assert!(near(a.altitude_m, 30.48));
        assert_eq!(a.comment, "Hola");
    }

    #[test]
    fn compressed_position() {
        // Ejemplo de la especificación APRS 1.0.1: 49°30' N 72°45' W.
        let a = Aprs::parse(&pkt("APRS", "=/5L!!<*e7> sTComentario"));
        assert!(near(a.lat, 49.5) && near(a.lon, -72.75), "{a:?}");
        assert_eq!(a.symbol.as_deref(), Some("/>"));
    }

    #[test]
    fn mic_e_position() {
        // Ejemplo de la especificación: 33°25.64' N 112°07.74' W ("S32UVT" en el destino: la V suma 100° a la longitud).
        let mut p = pkt("S32UVT", "");
        p.info = b"`(_fn\"Oj/]Texto".to_vec();
        let a = Aprs::parse(&p);
        assert!(near(a.lat, 33.0 + 25.64 / 60.0), "{a:?}");
        assert!(near(a.lon, -(112.0 + 7.74 / 60.0)), "{a:?}");
        assert_eq!(a.symbol.as_deref(), Some("/j"));
        assert_eq!(a.comment, "Texto");
    }

    #[test]
    fn object_message_status_weather() {
        let o = Aprs::parse(&pkt(
            "APRS",
            ";REPETIDOR*111111z3436.00S/05822.00Wr146.940MHz",
        ));
        assert_eq!((o.kind, o.name.as_str()), ("object", "REPETIDOR"));
        assert!(near(o.lat, -34.6));
        let m = Aprs::parse(&pkt("APRS", ":LU2XYZ   :Hola che{01"));
        assert_eq!(
            (m.kind, m.to.as_deref(), m.comment.as_str()),
            ("message", Some("LU2XYZ"), "Hola che")
        );
        let s = Aprs::parse(&pkt("APRS", ">En el aire"));
        assert_eq!((s.kind, s.comment.as_str()), ("status", "En el aire"));
        let w = Aprs::parse(&pkt(
            "APRS",
            "!3436.00S/05822.00W_220/004g005t077r000p000P000h50b10150",
        ));
        assert_eq!(w.kind, "weather");
        let wx = w.weather.unwrap();
        assert_eq!(
            (wx.wind_dir, wx.temp_c, wx.humidity, wx.pressure_hpa),
            (Some(220), Some(25.0), Some(50), Some(1015.0))
        );
    }

    #[test]
    fn ax25_roundtrip() {
        let mut f = Vec::new();
        for (call, ssid, flags) in [("APRS", 0u8, 0u8), ("LU1ABC", 9, 0), ("WIDE1", 1, 0x81)] {
            let mut c = format!("{call:<6}").into_bytes();
            c.iter_mut().for_each(|b| *b <<= 1);
            f.extend(c);
            f.push(0x60 | (ssid << 1) | flags);
        }
        f.extend([0x03, 0xF0]);
        f.extend(b">Hola");
        let p = Ax25::parse(&f).unwrap();
        assert_eq!(p.tnc2(), "LU1ABC-9>APRS,WIDE1-1*:>Hola");
    }
}
