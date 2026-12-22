//! MQTT: publica cada mensaje decodificado, en JSON, para usarlo desde otros programas
//! (Home Assistant, Node-RED…). Es lo justo de MQTT 3.1.1: conectarse, publicar y avisar que
//! sigue ahí. Los mensajes van una vez, sin confirmación.

use super::{Backoff, Log, connect, discard, next, no_connection};
use crate::decode::band;
use crate::decode::spots::Heard;
use rsdr_core::config::MqttConfig;
use rsdr_core::i18n::Text;
use rsdr_core::text;
use serde_json::json;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::broadcast::Receiver;

const KEEP_ALIVE: u16 = 60;

/// Un paquete MQTT: tipo, largo (de a siete bits) y contenido.
fn packet(kind: u8, body: &[u8]) -> Vec<u8> {
    let mut out = vec![kind];
    let mut len = body.len();
    loop {
        let more = len >= 128;
        out.push((len % 128) as u8 | if more { 0x80 } else { 0 });
        len /= 128;
        if !more {
            break;
        }
    }
    out.extend(body);
    out
}

fn string(out: &mut Vec<u8>, s: &str) {
    out.extend((s.len() as u16).to_be_bytes());
    out.extend(s.as_bytes());
}

fn hello(c: &MqttConfig, id: &str) -> Vec<u8> {
    let mut body = Vec::new();
    string(&mut body, "MQTT");
    body.push(4); // versión 3.1.1
    let mut flags = 0x02; // sesión limpia
    if !c.user.is_empty() {
        flags |= 0x80;
        if !c.password.is_empty() {
            flags |= 0x40;
        }
    }
    body.push(flags);
    body.extend(KEEP_ALIVE.to_be_bytes());
    string(&mut body, id);
    if flags & 0x80 != 0 {
        string(&mut body, &c.user);
    }
    if flags & 0x40 != 0 {
        string(&mut body, &c.password);
    }
    packet(0x10, &body)
}

/// `rustysdr/ft8` con el mensaje, más el receptor y la banda.
fn publish(c: &MqttConfig, h: &Heard) -> Vec<u8> {
    let d = &h.decoded;
    let mut value = json!(d);
    value["receiver"] = json!(h.receiver);
    if let Some(band) = band::name(d.freq) {
        value["band"] = json!(band);
    }
    let mut body = Vec::new();
    string(
        &mut body,
        &format!("{}/{}", c.topic.trim_matches('/'), d.mode),
    );
    body.extend(value.to_string().as_bytes());
    packet(0x30, &body)
}

pub async fn run(c: MqttConfig, mut heard: Receiver<Arc<Heard>>, log: Log) {
    let mut rnd = [0; 4];
    let _ = getrandom::fill(&mut rnd);
    let id = format!("rustysdr-{}", hex::encode(rnd));
    let mut wait = Backoff::new();
    loop {
        match session(&c, &id, &mut heard, &log, &mut wait).await {
            Ok(()) => return,
            Err(e) => log.failed(e),
        }
        discard(&mut heard, wait.next()).await;
    }
}

/// Una conexión. Termina bien solo cuando se cierra el servidor.
async fn session(
    c: &MqttConfig,
    id: &str,
    heard: &mut Receiver<Arc<Heard>>,
    log: &Log,
    wait: &mut Backoff,
) -> Result<(), Text> {
    let lost = |e: std::io::Error| no_connection(&c.server, e);
    let (mut read, mut write) = connect(&c.server).await.map_err(lost)?.into_split();
    write.write_all(&hello(c, id)).await.map_err(lost)?;
    let mut answer = [0; 4];
    tokio::time::timeout(super::CONNECT, read.read_exact(&mut answer))
        .await
        .map_err(|_| lost(std::io::ErrorKind::TimedOut.into()))?
        .map_err(lost)?;
    match answer {
        [0x20, 2, _, 0] => {}
        [0x20, 2, _, 4 | 5] => {
            let server = &c.server;
            return Err(text!(
                "{server} no aceptó el usuario o la contraseña",
                "{server} did not accept the user or password"
            ));
        }
        _ => return Err(lost(std::io::ErrorKind::ConnectionRefused.into())),
    }
    log.ok();
    *wait = Backoff::new();
    let half = Duration::from_secs(KEEP_ALIVE as u64 / 2);
    let mut ping = tokio::time::interval_at(tokio::time::Instant::now() + half, half);
    let silence = Duration::from_secs(KEEP_ALIVE as u64 * 2);
    let mut last = tokio::time::Instant::now();
    let mut buf = [0; 256];
    loop {
        tokio::select! {
            h = next(heard) => match h {
                Some(h) => {
                    write.write_all(&publish(c, &h)).await.map_err(lost)?;
                    log.sent(1);
                }
                None => return Ok(()),
            },
            _ = ping.tick() => {
                if last.elapsed() > silence {
                    return Err(lost(std::io::ErrorKind::TimedOut.into()));
                }
                write.write_all(&packet(0xC0, &[])).await.map_err(lost)?;
            }
            // Lo único que manda el servidor son respuestas a esos avisos.
            n = read.read(&mut buf) => match n.map_err(lost)? {
                0 => return Err(lost(std::io::ErrorKind::ConnectionAborted.into())),
                _ => last = tokio::time::Instant::now(),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{heard, log, status, store};
    use super::*;

    #[test]
    fn long_packets_carry_their_length() {
        assert_eq!(packet(0xC0, &[]), [0xC0, 0]);
        assert_eq!(packet(0x30, &[7; 321])[..3], [0x30, 0xC1, 0x02]);
    }

    #[tokio::test]
    async fn connects_and_publishes() {
        let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let c = MqttConfig {
            enabled: true,
            server: server.local_addr().unwrap().to_string(),
            user: "yo".into(),
            password: "clave".into(),
            topic: "radio/".into(),
        };
        let (spots, log) = (store(), log("mqtt"));
        let task = tokio::spawn(run(c, spots.heard(), log.clone()));
        let (mut s, _) = server.accept().await.unwrap();
        let mut buf = vec![0; 2000];
        let n = s.read(&mut buf).await.unwrap();
        assert_eq!(buf[..12], *b"\x10\x28\0\x04MQTT\x04\xc2\0\x3c");
        assert!(buf[..n].ends_with(b"\0\x02yo\0\x05clave"));
        s.write_all(&[0x20, 2, 0, 0]).await.unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        spots.add(&heard("ft8", "LU1ABC", "CQ LU1ABC", 1_000), "rtl");
        let n = s.read(&mut buf).await.unwrap();
        let topic = b"\0\x09radio/ft8";
        let at = buf[..n]
            .windows(topic.len())
            .position(|w| w == topic)
            .unwrap();
        let v: serde_json::Value = serde_json::from_slice(&buf[at + topic.len()..n]).unwrap();
        assert_eq!(v["callsign"], "LU1ABC");
        assert_eq!(v["receiver"], "rtl");
        assert_eq!(v["band"], "20 m");
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(status(&log).sent, 1);
        task.abort();
    }
}
