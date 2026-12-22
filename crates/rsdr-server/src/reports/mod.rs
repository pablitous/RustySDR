//! Reportes a otros sitios de lo que se decodifica: PSKReporter, WSPRnet, APRS-IS y MQTT.
//!
//! Todo viene apagado: se prende en `[reports]`, con el indicativo de quien opera el receptor.
//! Cada servicio es una tarea que oye lo que pasa por [`SpotStore`], así que reporta tanto lo que
//! escuchan los visitantes como lo que se decodifica en segundo plano.

mod aprs_is;
mod mqtt;
mod psk;
mod wsprnet;

use crate::decode::locator;
use crate::decode::spots::{Heard, SpotStore};
use rsdr_core::Config;
use rsdr_core::config::{Location, ReportsConfig};
use rsdr_core::i18n::Text;
use rsdr_core::text;
use serde::Serialize;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::broadcast::Receiver;
use tokio::sync::broadcast::error::RecvError;
use tokio::task::JoinHandle;

/// Nombre y versión del programa, como lo ven los servicios.
const SOFTWARE: &str = concat!("RustySDR ", env!("CARGO_PKG_VERSION"));

/// Cómo le va a un servicio, para la pantalla de configuración.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Status {
    /// Reportes mandados desde que arrancó.
    pub sent: u64,
    /// Último envío, en ms desde 1970.
    pub last: Option<i64>,
    /// Lo que está fallando ahora.
    pub error: Option<Text>,
}

type Board = Arc<Mutex<BTreeMap<&'static str, Status>>>;

/// Donde un servicio anota cómo le va.
#[derive(Clone)]
struct Log {
    board: Board,
    name: &'static str,
}

impl Log {
    fn new(board: &Board, name: &'static str) -> Self {
        board.lock().unwrap().insert(name, Status::default());
        Self {
            board: board.clone(),
            name,
        }
    }

    fn update(&self, f: impl FnOnce(&mut Status)) {
        if let Some(s) = self.board.lock().unwrap().get_mut(self.name) {
            f(s);
        }
    }

    fn sent(&self, n: usize) {
        self.update(|s| {
            s.sent += n as u64;
            s.last = Some(crate::decode::wsjt::now_ms());
            s.error = None;
        });
    }

    fn ok(&self) {
        self.update(|s| s.error = None);
    }

    fn failed(&self, error: Text) {
        tracing::warn!("{}: {}", self.name, error.es);
        self.update(|s| s.error = Some(error));
    }
}

/// Quién reporta.
#[derive(Clone, Debug)]
struct Station {
    callsign: String,
    locator: String,
    antenna: String,
}

#[derive(Default)]
pub struct Reports {
    running: Mutex<Running>,
}

#[derive(Default)]
struct Running {
    config: Option<(ReportsConfig, Option<Location>)>,
    tasks: Vec<JoinHandle<()>>,
    board: Board,
}

impl Reports {
    /// Aplica la configuración. Si no cambió, lo que está andando sigue como estaba.
    pub fn configure(&self, config: &Config, spots: &SpotStore) {
        let mut r = self.running.lock().unwrap();
        let new = (config.reports.clone(), config.server.location.clone());
        if r.config.as_ref() == Some(&new) {
            return;
        }
        r.tasks.drain(..).for_each(|t| t.abort());
        r.board = Board::default();
        let (c, location) = &new;
        let me = Station {
            callsign: c.callsign.clone(),
            locator: match (c.locator.as_str(), location) {
                ("", Some(l)) => locator::from_lat_lon(l.lat, l.lon),
                (l, _) => l.to_string(),
            },
            antenna: c.antenna.clone(),
        };
        let board = r.board.clone();
        if c.pskreporter {
            let log = Log::new(&board, "pskreporter");
            r.tasks.push(tokio::spawn(psk::run(
                me.clone(),
                psk::SERVER.into(),
                psk::EVERY,
                spots.heard(),
                log,
            )));
        }
        if c.wsprnet {
            let log = Log::new(&board, "wsprnet");
            r.tasks.push(tokio::spawn(wsprnet::run(
                me.clone(),
                wsprnet::SERVER.into(),
                spots.heard(),
                log,
            )));
        }
        if c.aprs.enabled {
            let log = Log::new(&board, "aprs");
            let mut aprs = c.aprs.clone();
            if aprs.callsign.is_empty() {
                aprs.callsign = me.callsign.clone();
            }
            r.tasks.push(tokio::spawn(aprs_is::run(
                aprs,
                location.clone(),
                spots.heard(),
                log,
            )));
        }
        if c.mqtt.enabled {
            let log = Log::new(&board, "mqtt");
            r.tasks
                .push(tokio::spawn(mqtt::run(c.mqtt.clone(), spots.heard(), log)));
        }
        r.config = Some(new);
    }

    pub fn status(&self) -> BTreeMap<&'static str, Status> {
        self.running.lock().unwrap().board.lock().unwrap().clone()
    }
}

/// El próximo mensaje decodificado; `None` cuando se cierra el servidor.
async fn next(heard: &mut Receiver<Arc<Heard>>) -> Option<Arc<Heard>> {
    loop {
        match heard.recv().await {
            Ok(h) => return Some(h),
            Err(RecvError::Lagged(n)) => tracing::debug!("reportes: {n} mensajes perdidos"),
            Err(RecvError::Closed) => return None,
        }
    }
}

/// Descarta lo que llega durante `time` (mientras no hay conexión).
async fn discard(heard: &mut Receiver<Arc<Heard>>, time: Duration) {
    let _ = tokio::time::timeout(time, async { while next(heard).await.is_some() {} }).await;
}

/// Espera antes de volver a conectarse: el doble cada vez, hasta cinco minutos.
struct Backoff(Duration);

impl Backoff {
    const FIRST: Duration = Duration::from_secs(5);
    const LAST: Duration = Duration::from_secs(300);

    fn new() -> Self {
        Self(Self::FIRST)
    }

    fn next(&mut self) -> Duration {
        let now = self.0;
        self.0 = (now * 2).min(Self::LAST);
        now
    }
}

const CONNECT: Duration = Duration::from_secs(20);

/// Abre una conexión TCP con `equipo:puerto`.
async fn connect(server: &str) -> std::io::Result<tokio::net::TcpStream> {
    let s = tokio::time::timeout(CONNECT, tokio::net::TcpStream::connect(server))
        .await
        .map_err(|_| std::io::Error::from(std::io::ErrorKind::TimedOut))??;
    s.set_nodelay(true)?;
    Ok(s)
}

fn no_connection(server: &str, e: impl std::fmt::Display) -> Text {
    text!(
        "no hay conexión con {server}: {e}",
        "no connection to {server}: {e}"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use rsdr_core::protocol::Decoded;

    pub(super) fn store() -> SpotStore {
        SpotStore::open(None, 24)
    }

    pub(super) fn station() -> Station {
        Station {
            callsign: "N0CALL".into(),
            locator: "GF05te".into(),
            antenna: String::new(),
        }
    }

    pub(super) fn log(name: &'static str) -> Log {
        Log::new(&Board::default(), name)
    }

    pub(super) fn status(log: &Log) -> Status {
        log.board.lock().unwrap()[log.name].clone()
    }

    pub(super) fn heard(mode: &str, call: &str, msg: &str, time: i64) -> Decoded {
        Decoded {
            mode: mode.into(),
            time,
            db: Some(-12.0),
            dt: Some(0.3),
            freq: 14_075_234,
            msg: msg.into(),
            callsign: Some(call.into()),
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn nothing_runs_until_it_is_turned_on() {
        let spots = store();
        let reports = Reports::default();
        let mut c = Config::from_toml_str("").unwrap();
        reports.configure(&c, &spots);
        assert!(reports.status().is_empty());
        assert_eq!(spots.listening(), 0);

        // MQTT contra un puerto cerrado: queda anotado, sin tocar internet.
        c.reports.mqtt.enabled = true;
        c.reports.mqtt.server = "127.0.0.1:1".into();
        reports.configure(&c, &spots);
        assert_eq!(reports.status().keys().collect::<Vec<_>>(), [&"mqtt"]);
        assert_eq!(spots.listening(), 1);

        c.reports.mqtt.enabled = false;
        reports.configure(&c, &spots);
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(reports.status().is_empty());
        assert_eq!(spots.listening(), 0);
    }
}
