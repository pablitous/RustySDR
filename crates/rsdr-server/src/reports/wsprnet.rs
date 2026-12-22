//! WSPRnet: cada baliza WSPR oída, con un formulario por HTTP (como `wsprd` y OpenWebRX).

use super::{Log, SOFTWARE, Station, connect, next};
use crate::decode::spots::Heard;
use rsdr_core::text;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::broadcast::Receiver;

/// Recibe por HTTP sin cifrar: no lleva claves, y lo que se manda es público.
pub const SERVER: &str = "wsprnet.org:80";
const TIMEOUT: Duration = Duration::from_secs(60);

/// El formulario de una baliza; `None` si no es WSPR o no trae todos los datos.
fn form(me: &Station, h: &Heard) -> Option<String> {
    let d = &h.decoded;
    if d.mode != "wspr" {
        return None;
    }
    // `LU1ABC GF05 37`: la potencia es lo último.
    let dbm: i32 = d.msg.split_whitespace().last()?.parse().ok()?;
    let (date, time) = utc(d.time);
    let mhz = |hz: u64| format!("{:.6}", hz as f64 / 1e6);
    let fields = [
        ("function", "wspr".to_string()),
        ("date", date),
        ("time", time),
        ("sig", format!("{:.0}", d.db?)),
        ("dt", format!("{:.1}", d.dt?)),
        ("drift", format!("{:.0}", d.drift.unwrap_or(0.0))),
        ("tqrg", mhz(d.freq)),
        ("tcall", d.callsign.clone()?),
        ("tgrid", d.locator.clone()?),
        ("dbm", dbm.to_string()),
        ("version", SOFTWARE.to_string()),
        ("rcall", me.callsign.clone()),
        ("rgrid", me.locator.clone()),
        ("rqrg", mhz(d.freq)),
        ("mode", "2".to_string()), // ciclos de dos minutos
    ];
    let pairs: Vec<String> = fields
        .iter()
        .map(|(k, v)| format!("{k}={}", escape(v)))
        .collect();
    Some(pairs.join("&"))
}

fn escape(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Fecha (`AAMMDD`) y hora (`HHMM`) UTC.
fn utc(ms: i64) -> (String, String) {
    let min = ms.div_euclid(60_000);
    let (days, min) = (min.div_euclid(1440), min.rem_euclid(1440));
    // Días desde 1970 → fecha (algoritmo de Howard Hinnant).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    (
        format!("{:02}{month:02}{day:02}", year % 100),
        format!("{:02}{:02}", min / 60, min % 60),
    )
}

pub async fn run(me: Station, server: String, mut heard: Receiver<Arc<Heard>>, log: Log) {
    // Los envíos van de a uno y en otra tarea, para no perder mensajes mientras el sitio contesta.
    let (tx, mut rx) = tokio::sync::mpsc::channel::<String>(200);
    let upload = async {
        while let Some(body) = rx.recv().await {
            match tokio::time::timeout(TIMEOUT, post(&server, &body)).await {
                Ok(Ok(200..=299)) => log.sent(1),
                Ok(Ok(code)) => log.failed(text!(
                    "{server} contestó {code}",
                    "{server} answered {code}"
                )),
                Ok(Err(e)) => log.failed(super::no_connection(&server, e)),
                Err(_) => log.failed(text!("{server} no contesta", "{server} does not answer")),
            }
        }
    };
    let collect = async {
        while let Some(h) = next(&mut heard).await {
            if let Some(body) = form(&me, &h) {
                let _ = tx.try_send(body);
            }
        }
    };
    tokio::select! { _ = upload => {}, _ = collect => {} }
}

/// Manda el formulario y devuelve el código de la respuesta.
async fn post(server: &str, body: &str) -> std::io::Result<u16> {
    let mut s = connect(server).await?;
    let host = server.strip_suffix(":80").unwrap_or(server);
    let request = format!(
        "POST /post/ HTTP/1.1\r\nHost: {host}\r\nUser-Agent: {SOFTWARE}\r\n\
         Content-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\n\
         Connection: close\r\n\r\n{body}",
        body.len()
    );
    s.write_all(request.as_bytes()).await?;
    let mut answer = Vec::new();
    s.take(64 * 1024).read_to_end(&mut answer).await?;
    String::from_utf8_lossy(&answer)
        .split_whitespace()
        .nth(1)
        .and_then(|c| c.parse().ok())
        .ok_or_else(|| std::io::ErrorKind::InvalidData.into())
}

#[cfg(test)]
mod tests {
    use super::super::tests::{heard, log, station, status, store};
    use super::*;
    use rsdr_core::protocol::Decoded;

    fn beacon() -> Decoded {
        // 2021-01-14 17:32 UTC.
        let mut d = heard("wspr", "DF2UU", "DF2UU JN48 37", 1_610_645_520_000);
        d.locator = Some("JN48".into());
        d.freq = 7_040_019;
        d.drift = Some(-1.0);
        d
    }

    fn of(d: Decoded) -> Heard {
        Heard {
            decoded: d,
            receiver: "rtl".into(),
        }
    }

    #[test]
    fn builds_the_form() {
        let f = form(&station(), &of(beacon())).unwrap();
        assert_eq!(
            f,
            format!(
                "function=wspr&date=210114&time=1732&sig=-12&dt=0.3&drift=-1&tqrg=7.040019\
                 &tcall=DF2UU&tgrid=JN48&dbm=37&version=RustySDR%20{}&rcall=N0CALL&rgrid=GF05te\
                 &rqrg=7.040019&mode=2",
                env!("CARGO_PKG_VERSION")
            )
        );
        // Sin locator (indicativos compuestos) no se puede reportar.
        let mut d = beacon();
        d.locator = None;
        assert!(form(&station(), &of(d)).is_none());
        let mut d = beacon();
        d.mode = "ft8".into();
        assert!(form(&station(), &of(d)).is_none());
        assert_eq!(utc(1_709_164_800_000).0, "240229");
    }

    #[tokio::test]
    async fn posts_each_beacon() {
        let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let spots = store();
        let log = log("wsprnet");
        let address = server.local_addr().unwrap().to_string();
        let task = tokio::spawn(run(station(), address, spots.heard(), log.clone()));
        spots.add(&beacon(), "rtl");
        // Otro oyente en la misma frecuencia: es la misma baliza.
        spots.add(&beacon(), "rtl");
        for code in ["200 OK", "503 Service Unavailable"] {
            let (mut s, _) = server.accept().await.unwrap();
            let mut got = String::new();
            while !got.ends_with("mode=2") {
                let mut buf = [0; 1000];
                let n = s.read(&mut buf).await.unwrap();
                got.push_str(&String::from_utf8_lossy(&buf[..n]));
            }
            assert!(got.starts_with("POST /post/ HTTP/1.1\r\n"));
            let answer = format!("HTTP/1.1 {code}\r\nContent-Length: 0\r\n\r\n");
            s.write_all(answer.as_bytes()).await.unwrap();
            drop(s);
            tokio::time::sleep(Duration::from_millis(100)).await;
            assert_eq!(status(&log).sent, 1);
            assert_eq!(status(&log).error.is_some(), code.starts_with("503"));
            let mut other = beacon();
            other.time += 120_000;
            spots.add(&other, "rtl");
        }
        task.abort();
    }
}
