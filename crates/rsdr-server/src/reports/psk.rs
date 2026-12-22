//! PSKReporter: qué estaciones se oyen, en paquetes UDP con formato IPFIX.
//!
//! <https://pskreporter.info/pskdev.html>. El sitio pide mandar como mucho un paquete cada cinco
//! minutos, sin coincidir con el reloj, y cada estación lo ideal es una vez por hora si no cambió.

use super::{Log, Station, next};
use crate::decode::band;
use crate::decode::spots::Heard;
use crate::http::SOFTWARE;
use rsdr_core::text;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;
use tokio::net::UdpSocket;
use tokio::sync::broadcast::Receiver;

pub const SERVER: &str = "report.pskreporter.info:4739";
pub const EVERY: Duration = Duration::from_secs(300);

/// Los modos de los que el indicativo sale entero o no sale. CW y RTTY quedan afuera: una letra
/// mal copiada da otro indicativo.
const MODES: [&str; 10] = [
    "ft8", "ft4", "jt65", "jt9", "fst4", "fst4w", "q65", "msk144", "js8", "wspr",
];

/// Cada cuánto se repite una estación que sigue igual (ms).
const REPEAT: i64 = 3_600_000;
/// Largo máximo de un paquete, para que entre en uno de red.
const MAX_LEN: usize = 1_300;
/// Los descriptores van en los primeros paquetes y después una vez por hora.
const FIRST_PACKETS: u32 = 3;
const DESCRIPTORS_EVERY: i64 = 3_600;

/// Número del dueño de estos campos (PSKReporter).
const OWNER: [u8; 4] = 30_351u32.to_be_bytes();
const RECEIVER_ID: u16 = 0x9992;
const SENDER_ID: u16 = 0x9993;
const TEXT: u16 = 0xFFFF;

#[derive(Clone, Debug, PartialEq)]
struct Reception {
    callsign: String,
    freq: u32,
    snr: i8,
    mode: String,
    locator: String,
    time: u32,
}

/// Junta las estaciones oídas y arma los paquetes.
struct Collector {
    me: Station,
    /// Cuándo se reportó cada estación (por banda y modo) y si se sabía su locator.
    reported: HashMap<(String, Option<&'static str>, String), (i64, bool)>,
    pending: Vec<Reception>,
    /// Identifica a este receptor mientras dure el programa.
    id: u32,
    /// Reportes ya mandados.
    sequence: u32,
    packets: u32,
    descriptors: i64,
}

impl Collector {
    fn new(me: Station, id: u32) -> Self {
        Self {
            me,
            reported: HashMap::new(),
            pending: Vec::new(),
            id,
            sequence: 0,
            packets: 0,
            descriptors: 0,
        }
    }

    fn add(&mut self, h: &Heard) {
        let d = &h.decoded;
        let Some(callsign) = &d.callsign else { return };
        let Ok(freq) = u32::try_from(d.freq) else {
            return;
        };
        // Sin grupos (`@ALLCALL`, en JS8) ni pedazos.
        let valid = (3..=12).contains(&callsign.len())
            && callsign
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'/')
            && callsign.bytes().any(|b| b.is_ascii_digit());
        if !valid
            || !MODES.contains(&d.mode.as_str())
            || callsign.eq_ignore_ascii_case(&self.me.callsign)
        {
            return;
        }
        let key = (callsign.clone(), band::name(d.freq), d.mode.clone());
        let located = d.locator.is_some();
        if let Some(&(time, was)) = self.reported.get(&key)
            && d.time - time < REPEAT
            && (was || !located)
        {
            return;
        }
        self.reported.insert(key, (d.time, located));
        // Si apareció el locator antes de mandar, reemplaza a lo que había.
        let mode = d.mode.to_uppercase();
        self.pending.retain(|p| {
            p.callsign != *callsign || p.mode != mode || p.freq.abs_diff(freq) > 1_000_000
        });
        self.pending.push(Reception {
            callsign: callsign.clone(),
            freq,
            snr: d.db.unwrap_or(0.0).round() as i8,
            mode,
            locator: d.locator.clone().unwrap_or_default(),
            time: (d.time / 1000) as u32,
        });
    }

    /// Los paquetes con todo lo pendiente, y cuántos reportes lleva cada uno.
    fn packets(&mut self, now: i64) -> Vec<(Vec<u8>, usize)> {
        self.reported.retain(|_, (t, _)| now * 1000 - *t < REPEAT);
        let mut out = Vec::new();
        let mut pending = std::mem::take(&mut self.pending).into_iter().peekable();
        while pending.peek().is_some() {
            let mut p = vec![0x00, 0x0A, 0, 0];
            p.extend((now as u32).to_be_bytes());
            p.extend(self.sequence.to_be_bytes());
            p.extend(self.id.to_be_bytes());
            if self.packets < FIRST_PACKETS || now - self.descriptors >= DESCRIPTORS_EVERY {
                self.descriptors = now;
                p.extend(descriptors());
            }
            let mut me = Vec::new();
            for s in [
                &self.me.callsign,
                &self.me.locator,
                SOFTWARE,
                &self.me.antenna,
            ] {
                string(&mut me, s);
            }
            block(&mut p, RECEIVER_ID, &me);
            let mut senders = Vec::new();
            let mut n = 0;
            while p.len() + senders.len() < MAX_LEN
                && let Some(r) = pending.next()
            {
                string(&mut senders, &r.callsign);
                senders.extend(r.freq.to_be_bytes());
                senders.push(r.snr as u8);
                string(&mut senders, &r.mode);
                string(&mut senders, &r.locator);
                senders.push(1); // tomado automáticamente
                senders.extend(r.time.to_be_bytes());
                n += 1;
            }
            block(&mut p, SENDER_ID, &senders);
            let len = p.len() as u16;
            p[2..4].copy_from_slice(&len.to_be_bytes());
            self.sequence = self.sequence.wrapping_add(n as u32);
            self.packets += 1;
            out.push((p, n));
        }
        out
    }
}

/// Un texto con su largo adelante.
fn string(out: &mut Vec<u8>, s: &str) {
    let mut end = s.len().min(254);
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    out.push(end as u8);
    out.extend(&s.as_bytes()[..end]);
}

/// Un bloque con su número y su largo, rellenado hasta un múltiplo de cuatro.
fn block(out: &mut Vec<u8>, id: u16, data: &[u8]) {
    let len = (data.len() + 4).next_multiple_of(4);
    out.extend(id.to_be_bytes());
    out.extend((len as u16).to_be_bytes());
    out.extend(data);
    out.resize(out.len() + len - 4 - data.len(), 0);
}

/// Qué campos trae cada bloque, en orden.
fn descriptors() -> Vec<u8> {
    let field = |out: &mut Vec<u8>, id: u16, len: u16| {
        out.extend((0x8000 | id).to_be_bytes());
        out.extend(len.to_be_bytes());
        out.extend(OWNER);
    };
    // El receptor: indicativo, locator, programa y antena.
    let mut me = Vec::new();
    for n in [RECEIVER_ID, 4, 1] {
        me.extend(n.to_be_bytes());
    }
    for id in [2, 4, 8, 9] {
        field(&mut me, id, TEXT);
    }
    // Cada estación: indicativo, frecuencia, señal, modo, locator, origen del dato y hora.
    let mut sender = Vec::new();
    for n in [SENDER_ID, 7] {
        sender.extend(n.to_be_bytes());
    }
    for (id, len) in [(1, TEXT), (5, 4), (6, 1), (10, TEXT), (3, TEXT), (11, 1)] {
        field(&mut sender, id, len);
    }
    sender.extend([0x00, 0x96, 0x00, 0x04]);
    let mut out = Vec::new();
    block(&mut out, 3, &me);
    block(&mut out, 2, &sender);
    out
}

pub async fn run(
    me: Station,
    server: String,
    every: Duration,
    mut heard: Receiver<Arc<Heard>>,
    log: Log,
) {
    let mut rnd = [0; 5];
    let _ = getrandom::fill(&mut rnd);
    let id = u32::from_be_bytes([rnd[0], rnd[1], rnd[2], rnd[3]]);
    // Hasta un 10 % más de espera, para no mandar todos los receptores a la vez.
    let every = every.mul_f64(1.0 + rnd[4] as f64 / 2550.0);
    let mut c = Collector::new(me, id);
    // Siempre el mismo puerto de origen.
    let socket = match UdpSocket::bind("0.0.0.0:0").await {
        Ok(s) => s,
        Err(e) => {
            return log.failed(text!(
                "no se pudo abrir UDP: {e}",
                "could not open UDP: {e}"
            ));
        }
    };
    let mut timer = tokio::time::interval_at(tokio::time::Instant::now() + every, every);
    loop {
        tokio::select! {
            h = next(&mut heard) => match h {
                Some(h) => c.add(&h),
                None => return,
            },
            _ = timer.tick() => {
                let now = crate::decode::wsjt::now_ms() / 1000;
                for (packet, n) in c.packets(now) {
                    match send(&socket, &server, &packet).await {
                        Ok(()) => log.sent(n),
                        Err(e) => log.failed(super::no_connection(&server, e)),
                    }
                }
            }
        }
    }
}

async fn send(socket: &UdpSocket, server: &str, packet: &[u8]) -> std::io::Result<()> {
    let to = tokio::net::lookup_host(server)
        .await?
        .find(|a| a.is_ipv4())
        .ok_or(std::io::ErrorKind::NotFound)?;
    socket.send_to(packet, to).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::tests::{heard, log, station, status, store};
    use super::*;

    fn h(mode: &str, call: &str, loc: Option<&str>, time: i64) -> Heard {
        let mut d = heard(mode, call, "CQ", time);
        d.locator = loc.map(String::from);
        Heard {
            decoded: d,
            receiver: "rtl".into(),
        }
    }

    #[test]
    fn blocks_match_the_documentation() {
        // El ejemplo de la página: N1DQ, FN42hn, Homebrew v5.6.
        let mut me = Vec::new();
        for s in ["N1DQ", "FN42hn", "Homebrew v5.6"] {
            string(&mut me, s);
        }
        let mut out = Vec::new();
        block(&mut out, RECEIVER_ID, &me);
        assert_eq!(
            hex::encode_upper(&out),
            "99920020044E31445106464E3432686E0D486F6D65627265772076352E360000"
        );
        // Y la descripción del receptor con antena.
        assert_eq!(
            hex::encode_upper(&descriptors()[..44]),
            "0003002C999200040001\
             8002FFFF0000768F8004FFFF0000768F8008FFFF0000768F8009FFFF0000768F0000"
        );
        assert_eq!(
            hex::encode_upper(&descriptors()[44..]),
            "0002003C99930007\
             8001FFFF0000768F800500040000768F800600010000768F800AFFFF0000768F\
             8003FFFF0000768F800B00010000768F00960004"
        );
    }

    #[test]
    fn reports_each_station_once() {
        let mut c = Collector::new(station(), 7);
        let t = 1_700_000_000_000;
        c.add(&h("ft8", "LU1ABC", None, t));
        c.add(&h("ft8", "LU1ABC", None, t + 15_000));
        // Ahora se sabe dónde está: es un cambio.
        c.add(&h("ft8", "LU1ABC", Some("GF05"), t + 30_000));
        c.add(&h("ft8", "LU1ABC", None, t + 45_000));
        // Ni la propia estación, ni modos que se copian de a letras.
        c.add(&h("ft8", "N0CALL", Some("GF05"), t));
        c.add(&h("cwskimmer", "LU2ABC", None, t));
        c.add(&h("js8", "@ALLCALL", None, t));
        assert_eq!(c.pending.len(), 1);
        assert_eq!(c.pending[0].locator, "GF05");
        assert_eq!(c.packets(t / 1000 + 300).len(), 1);
        assert!(c.packets(t / 1000 + 600).is_empty());
        c.add(&h("ft8", "LU1ABC", Some("GF05"), t + REPEAT / 2));
        assert!(c.pending.is_empty());
        c.add(&h("ft8", "LU1ABC", Some("GF05"), t + 2 * REPEAT));
        assert_eq!(c.pending.len(), 1);
    }

    #[test]
    fn splits_what_does_not_fit() {
        let mut c = Collector::new(station(), 7);
        for i in 0..200 {
            c.add(&h("ft8", &format!("LU{i}ABC"), Some("GF05"), 1));
        }
        let packets = c.packets(1_000);
        assert!(packets.len() > 3);
        assert_eq!(packets.iter().map(|p| p.1).sum::<usize>(), 200);
        let mut sequence = 0;
        for (p, n) in &packets {
            assert!(p.len() < 1_400 && p.len() % 4 == 0);
            assert_eq!(u16::from_be_bytes([p[2], p[3]]) as usize, p.len());
            assert_eq!(u32::from_be_bytes(p[8..12].try_into().unwrap()), sequence);
            sequence += *n as u32;
        }
        // Los descriptores, solo en los tres primeros.
        let has = |p: &[u8]| p[16..18] == [0, 3];
        assert!(packets[..3].iter().all(|p| has(&p.0)));
        assert!(!has(&packets[3].0));
    }

    #[tokio::test]
    async fn sends_over_udp() {
        let server = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let spots = store();
        let log = log("pskreporter");
        let task = tokio::spawn(run(
            station(),
            server.local_addr().unwrap().to_string(),
            Duration::from_millis(100),
            spots.heard(),
            log.clone(),
        ));
        spots.add(
            &heard("ft8", "LU1ABC", "CQ LU1ABC", 1_700_000_000_000),
            "rtl",
        );
        let mut buf = [0; 2000];
        let n = tokio::time::timeout(Duration::from_secs(5), server.recv(&mut buf))
            .await
            .unwrap()
            .unwrap();
        let text = String::from_utf8_lossy(&buf[..n]).to_string();
        for s in ["N0CALL", "GF05te", "RustySDR", "LU1ABC", "FT8"] {
            assert!(text.contains(s), "falta {s}");
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(status(&log).sent, 1);
        task.abort();
    }
}
