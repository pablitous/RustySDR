//! APRS-IS: pasa a internet los paquetes APRS que se reciben (un «iGate» de solo recepción).
//!
//! <https://www.aprs-is.net/IGateDetails.aspx>. No transmite nada por radio.

use super::{Backoff, Log, connect, discard, next, no_connection};
use crate::decode::spots::Heard;
use rsdr_core::config::{AprsConfig, Location};
use rsdr_core::i18n::Text;
use rsdr_core::text;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::broadcast::Receiver;

const BEACON_EVERY: Duration = Duration::from_secs(3600);
/// El servidor manda algo cada 20 segundos: si se calla, la conexión se cortó.
const SILENCE: Duration = Duration::from_secs(120);
/// Lo que no hay que pasar a internet, según el camino del paquete.
const KEEP_ON_AIR: [&str; 4] = ["TCPIP", "TCPXX", "NOGATE", "RFONLY"];

/// El paquete como lo espera APRS-IS; `None` si no corresponde pasarlo.
fn gate(h: &Heard, igate: &str) -> Option<Vec<u8>> {
    if !matches!(h.decoded.mode.as_str(), "packet" | "lora") {
        return None;
    }
    let raw = h.decoded.raw.as_deref()?;
    let end = raw.iter().position(|b| b"\r\n\0".contains(b));
    let mut packet = &raw[..end.unwrap_or(raw.len())];
    loop {
        let colon = packet.iter().position(|&b| b == b':')?;
        let (header, info) = (&packet[..colon], &packet[colon + 1..]);
        let header = std::str::from_utf8(header).ok()?;
        if !header.contains('>')
            || header
                .split(['>', ','])
                .any(|p| KEEP_ON_AIR.contains(&p.trim_end_matches('*')))
        {
            return None;
        }
        match info.first()? {
            // Una consulta para los que están cerca.
            b'?' => return None,
            // Un paquete que otra estación repite: va el de adentro, sin lo que se agregó en el aire.
            b'}' => packet = &info[1..],
            _ => {
                let mut line = format!("{header},qAO,{igate}:").into_bytes();
                line.extend(info);
                return Some(line);
            }
        }
    }
}

/// Dónde está este receptor, para el mapa de APRS: `R&` es un iGate de solo recepción.
fn beacon(igate: &str, at: &Location) -> String {
    let angle = |v: f64, width: usize, signs: [char; 2]| {
        // Centésimos de minuto.
        let total = (v.abs() * 6_000.0).round() as u32;
        let (deg, min) = (total / 6_000, total % 6_000);
        let sign = signs[usize::from(v < 0.0)];
        format!("{deg:0width$}{:02}.{:02}{sign}", min / 100, min % 100)
    };
    format!(
        "{igate}>APZRSD,TCPIP*:!{}R{}&RustySDR",
        angle(at.lat, 2, ['N', 'S']),
        angle(at.lon, 3, ['E', 'W'])
    )
}

pub async fn run(
    c: AprsConfig,
    location: Option<Location>,
    mut heard: Receiver<Arc<Heard>>,
    log: Log,
) {
    let mut wait = Backoff::new();
    loop {
        match session(&c, location.as_ref(), &mut heard, &log, &mut wait).await {
            Ok(()) => return,
            Err(e) => log.failed(e),
        }
        discard(&mut heard, wait.next()).await;
    }
}

/// Una conexión. Termina bien solo cuando se cierra el servidor.
async fn session(
    c: &AprsConfig,
    location: Option<&Location>,
    heard: &mut Receiver<Arc<Heard>>,
    log: &Log,
    wait: &mut Backoff,
) -> Result<(), Text> {
    let lost = |e: std::io::Error| no_connection(&c.server, e);
    let closed = || lost(std::io::ErrorKind::ConnectionAborted.into());
    let call = c.callsign.to_uppercase();
    let (read, mut write) = connect(&c.server).await.map_err(lost)?.into_split();
    let mut lines = BufReader::new(read).split(b'\n');
    let login = format!(
        "user {call} pass {} vers RustySDR {}\r\n",
        c.passcode,
        env!("CARGO_PKG_VERSION")
    );
    write.write_all(login.as_bytes()).await.map_err(lost)?;
    // `# logresp LU1ABC-10 verified, server T2X`
    let answer = async {
        while let Some(line) = lines.next_segment().await? {
            let line = String::from_utf8_lossy(&line).to_string();
            if line.starts_with("# logresp") {
                return Ok(line);
            }
        }
        Err(std::io::ErrorKind::ConnectionAborted.into())
    };
    let answer = tokio::time::timeout(super::CONNECT, answer)
        .await
        .map_err(|_| closed())?
        .map_err(lost)?;
    if !answer
        .split([' ', ','])
        .any(|w| w.eq_ignore_ascii_case("verified"))
    {
        // Insistir seguido no lo va a arreglar.
        *wait = Backoff(Backoff::LAST);
        return Err(text!(
            "APRS-IS no aceptó el código de {call}",
            "APRS-IS did not accept the passcode for {call}"
        ));
    }
    log.ok();
    *wait = Backoff::new();
    let place = location.filter(|_| c.beacon);
    let mut beacons = tokio::time::interval(BEACON_EVERY);
    let silence = tokio::time::sleep(SILENCE);
    tokio::pin!(silence);
    loop {
        let mut line = tokio::select! {
            h = next(heard) => match h {
                Some(h) => match gate(&h, &call) {
                    Some(line) => line,
                    None => continue,
                },
                None => return Ok(()),
            },
            _ = beacons.tick(), if place.is_some() => {
                beacon(&call, place.expect("hay posición")).into_bytes()
            }
            l = lines.next_segment() => match l.map_err(lost)? {
                Some(_) => {
                    silence.as_mut().reset(tokio::time::Instant::now() + SILENCE);
                    continue;
                }
                None => return Err(closed()),
            },
            _ = &mut silence => return Err(closed()),
        };
        line.extend(b"\r\n");
        write.write_all(&line).await.map_err(lost)?;
        log.sent(1);
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{heard, log, status, store};
    use super::*;
    use rsdr_core::protocol::Decoded;

    fn packet(raw: &[u8], time: i64) -> Decoded {
        let mut d = heard("packet", "LU1ABC-9", &String::from_utf8_lossy(raw), time);
        d.raw = Some(raw.to_vec());
        d
    }

    #[test]
    fn follows_the_igate_rules() {
        let gated = |raw: &[u8]| {
            let h = Heard {
                decoded: packet(raw, 1),
                receiver: "rtl".into(),
            };
            gate(&h, "N0CALL-10")
        };
        // El contenido pasa tal cual, aunque no sea texto (Mic-E).
        assert_eq!(
            gated(b"LU1ABC-9>APRS,WIDE1-1*:`\x1c\xff l>/ \r").unwrap(),
            b"LU1ABC-9>APRS,WIDE1-1*,qAO,N0CALL-10:`\x1c\xff l>/ "
        );
        for no in [
            &b"LU1ABC>APRS:?APRS?"[..],
            b"LU1ABC>APRS,NOGATE:!x",
            b"LU1ABC>APRS,TCPIP*:!x",
            b"LU1ABC>APRS:}LU2ABC>APRS,TCPIP,LU1ABC*:!x",
            b"LU1ABC>APRS:",
        ] {
            assert_eq!(gated(no), None, "{}", String::from_utf8_lossy(no));
        }
        assert_eq!(
            gated(b"LU1ABC>APRS:}LU2ABC>APRS,LU3ABC*:!x").unwrap(),
            b"LU2ABC>APRS,LU3ABC*,qAO,N0CALL-10:!x"
        );
    }

    #[test]
    fn beacon_position() {
        let at = |lat, lon| {
            beacon(
                "N0CALL-10",
                &Location {
                    lat,
                    lon,
                    ..Default::default()
                },
            )
        };
        assert_eq!(
            at(-34.6037, -58.3816),
            "N0CALL-10>APZRSD,TCPIP*:!3436.22SR05822.90W&RustySDR"
        );
        // 59.999 minutos redondean al grado siguiente.
        assert!(at(9.99999, 0.0).contains("!1000.00NR00000.00E&"));
    }

    #[tokio::test]
    async fn logs_in_and_gates() {
        let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let c = AprsConfig {
            enabled: true,
            callsign: "n0call-10".into(),
            passcode: "13023".into(),
            server: server.local_addr().unwrap().to_string(),
            beacon: true,
        };
        let here = Location {
            lat: -34.6,
            lon: -58.4,
            ..Default::default()
        };
        let spots = store();
        let log = log("aprs");
        let task = tokio::spawn(run(c, Some(here), spots.heard(), log.clone()));
        let (s, _) = server.accept().await.unwrap();
        let (read, mut write) = s.into_split();
        let mut lines = BufReader::new(read).lines();
        write.write_all(b"# aprsc 2.1\r\n").await.unwrap();
        let login = lines.next_line().await.unwrap().unwrap();
        assert!(login.starts_with("user N0CALL-10 pass 13023 vers RustySDR "));
        write
            .write_all(b"# logresp N0CALL-10 verified, server T2TEST\r\n")
            .await
            .unwrap();
        let line = lines.next_line().await.unwrap().unwrap();
        assert_eq!(line, "N0CALL-10>APZRSD,TCPIP*:!3436.00SR05824.00W&RustySDR");
        spots.add(&packet(b"LU1ABC-9>APRS:>hola", 1), "rtl");
        let line = lines.next_line().await.unwrap().unwrap();
        assert_eq!(line, "LU1ABC-9>APRS,qAO,N0CALL-10:>hola");
        assert!(status(&log).error.is_none());
        task.abort();
    }

    #[tokio::test]
    async fn tells_when_the_passcode_is_wrong() {
        let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let c = AprsConfig {
            enabled: true,
            callsign: "N0CALL".into(),
            passcode: "1".into(),
            server: server.local_addr().unwrap().to_string(),
            beacon: false,
        };
        let (spots, log) = (store(), log("aprs"));
        let task = tokio::spawn(run(c, None, spots.heard(), log.clone()));
        let (mut s, _) = server.accept().await.unwrap();
        s.write_all(b"# logresp N0CALL unverified, server T2TEST\r\n")
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(status(&log).error.unwrap().en.contains("passcode"));
        task.abort();
    }
}
