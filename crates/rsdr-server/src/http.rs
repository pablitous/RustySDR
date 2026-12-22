//! Lo justo de un cliente HTTP, para los sitios que se consultan sin cifrar.

use std::io::{Error, ErrorKind, Result};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

/// Nombre y versión del programa, como lo ven los otros sitios.
pub const SOFTWARE: &str = concat!("RustySDR ", env!("CARGO_PKG_VERSION"));
const CONNECT: Duration = Duration::from_secs(20);

/// Abre una conexión TCP con `equipo:puerto`.
pub async fn connect(server: &str) -> Result<TcpStream> {
    let s = tokio::time::timeout(CONNECT, TcpStream::connect(server))
        .await
        .map_err(|_| Error::from(ErrorKind::TimedOut))??;
    s.set_nodelay(true)?;
    Ok(s)
}

pub async fn get(server: &str, path: &str, limit: u64) -> Result<(u16, Vec<u8>)> {
    request(server, &format!("GET {path}"), "", limit).await
}

/// Manda un formulario ya codificado.
pub async fn post(server: &str, path: &str, form: &str) -> Result<(u16, Vec<u8>)> {
    request(server, &format!("POST {path}"), form, 64 * 1024).await
}

/// Devuelve el código y el contenido de la respuesta, de hasta `limit` bytes.
async fn request(server: &str, what: &str, form: &str, limit: u64) -> Result<(u16, Vec<u8>)> {
    let mut s = connect(server).await?;
    let host = server.strip_suffix(":80").unwrap_or(server);
    let content = if form.is_empty() {
        String::new()
    } else {
        format!(
            "Content-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\n",
            form.len()
        )
    };
    // Con HTTP/1.0 la respuesta viene entera, sin partir en trozos.
    let request = format!(
        "{what} HTTP/1.0\r\nHost: {host}\r\nUser-Agent: {SOFTWARE}\r\n{content}Connection: close\r\n\r\n{form}"
    );
    s.write_all(request.as_bytes()).await?;
    let mut answer = Vec::new();
    s.take(limit + 16 * 1024).read_to_end(&mut answer).await?;
    let end = answer
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or(ErrorKind::InvalidData)?;
    let head = String::from_utf8_lossy(&answer[..end]).to_string();
    let code = head
        .split(' ')
        .nth(1)
        .and_then(|c| c.parse().ok())
        .ok_or(ErrorKind::InvalidData)?;
    let body = answer.split_off(end + 4);
    let expected = head.lines().find_map(|l| {
        let (name, value) = l.split_once(':')?;
        name.eq_ignore_ascii_case("content-length")
            .then(|| value.trim().parse::<usize>().ok())?
    });
    if body.len() as u64 > limit || expected.is_some_and(|n| n != body.len()) {
        return Err(ErrorKind::UnexpectedEof.into());
    }
    Ok((code, body))
}

/// Días desde 1970 → año, mes y día (algoritmo de Howard Hinnant).
pub fn civil(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month as u32, day as u32)
}
