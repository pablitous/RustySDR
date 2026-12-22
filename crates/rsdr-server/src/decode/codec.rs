//! Cliente de [codecserver](https://github.com/jketterl/codecserver), el mismo programa que usa
//! OpenWebRX para la voz digital: recibe la voz comprimida (AMBE) y devuelve audio. RustySDR no
//! trae ese códec, porque es propietario; codecserver usa un chip AMBE o una biblioteca aparte.
//!
//! El protocolo son mensajes de Protocol Buffers dentro de un `Any`, cada uno precedido por su
//! largo. Son tan pocos que se arman a mano.

use crate::dsp::DspOutput;
use rsdr_core::{Text, text};
use rsdr_dsp::fir::lowpass;
use std::io::{self, BufReader, Read, Write};
use std::net::{Shutdown, TcpStream, ToSocketAddrs};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;

pub const DEFAULT_PORT: u16 = 1073;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
/// Cada cuánto se reintenta si no se puede usar.
const RETRY: Duration = Duration::from_secs(10);
/// Ningún mensaje del protocolo es más largo.
const MAX_MESSAGE: u64 = 1 << 16;

/// Modo del códec: el argumento que lo elige y lo que ocupa cada trama de 20 ms.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rate {
    pub name: &'static str,
    pub value: &'static str,
    pub bytes: usize,
}

/// AMBE+2 de 2450 bits por segundo más 1150 de corrección de errores: DMR y NXDN.
pub const AMBE2_3600: Rate = Rate {
    name: "index",
    value: "33",
    bytes: 9,
};
/// Lo mismo sin la corrección de errores: YSF, que usa la suya.
pub const AMBE2_2450: Rate = Rate {
    name: "index",
    value: "34",
    bytes: 7,
};
/// AMBE de 2400 bits por segundo más 1200 de corrección de errores: D-Star.
pub const AMBE_3600: Rate = Rate {
    name: "ratep",
    value: "0130:0763:4000:0000:0000:0048",
    bytes: 9,
};
/// IMBE de 7200 bits por segundo: YSF en el modo de voz ancho.
pub const IMBE_7200: Rate = Rate {
    name: "ratep",
    value: "0558:086b:1030:0000:0000:0190",
    bytes: 18,
};

/// Codec 2 de 3200 y 1600 bits por segundo: M17. Es libre, y se decodifica acá mismo.
pub const CODEC2_3200: Rate = Rate {
    name: "codec2",
    value: "3200",
    bytes: 8,
};
pub const CODEC2_1600: Rate = Rate {
    name: "codec2",
    value: "1600",
    bytes: 8,
};

/// Un decodificador de voz, en su propio hilo mientras exista.
pub struct Codec {
    frames: Sender<Vec<u8>>,
}

impl Codec {
    /// El audio sale como [`DspOutput::Voice`].
    pub fn spawn(address: String, rate: Rate, out: mpsc::Sender<DspOutput>) -> Self {
        let (frames, input) = channel();
        let _ = std::thread::Builder::new()
            .name("codecserver".into())
            .spawn(move || run(&address, rate, &input, &out));
        Self { frames }
    }

    /// Lo mismo con Codec 2, sin codecserver.
    pub fn local(rate: Rate, out: mpsc::Sender<DspOutput>) -> Self {
        let (frames, input) = channel::<Vec<u8>>();
        let _ = std::thread::Builder::new()
            .name("codec2".into())
            .spawn(move || {
                let mode = if rate == CODEC2_1600 {
                    codec2::Codec2Mode::MODE_1600
                } else {
                    codec2::Codec2Mode::MODE_3200
                };
                let mut codec = codec2::Codec2::new(mode);
                let mut resampler = Resampler::new();
                let mut pcm = vec![0; codec.samples_per_frame()];
                while let Ok(frame) = input.recv() {
                    codec.decode(&mut pcm, &frame);
                    let _ = out.try_send(DspOutput::Voice(resampler.process(&pcm)));
                }
            });
        Self { frames }
    }

    /// Manda una trama de voz comprimida.
    pub fn decode(&self, frame: &[u8]) {
        let _ = self.frames.send(frame.to_vec());
    }
}

fn run(address: &str, rate: Rate, input: &Receiver<Vec<u8>>, out: &mpsc::Sender<DspOutput>) {
    loop {
        let reason = match connect(address, rate) {
            Ok((stream, reader)) => {
                let _ = out.blocking_send(DspOutput::VoiceProblem(None));
                match forward(stream, reader, input, out) {
                    Some(reason) => reason,
                    None => return,
                }
            }
            Err(e) => e,
        };
        tracing::warn!("codecserver ({address}): {}", reason.es);
        if out
            .blocking_send(DspOutput::VoiceProblem(Some(reason)))
            .is_err()
        {
            return;
        }
        // La voz que llega mientras tanto se pierde.
        let until = Instant::now() + RETRY;
        while let Some(left) = until.checked_duration_since(Instant::now()) {
            if let Err(RecvTimeoutError::Disconnected) = input.recv_timeout(left) {
                return;
            }
        }
    }
}

/// Pasa las tramas hasta que se corta la conexión (devuelve el motivo) o ya no hace falta (`None`).
fn forward(
    mut stream: TcpStream,
    mut reader: BufReader<TcpStream>,
    input: &Receiver<Vec<u8>>,
    out: &mpsc::Sender<DspOutput>,
) -> Option<Text> {
    let speech = out.clone();
    let listening = std::thread::Builder::new()
        .name("codecserver-rx".into())
        .spawn(move || {
            let mut resampler = Resampler::new();
            while let Ok(m) = receive(&mut reader) {
                if m.name != "SpeechData" {
                    continue;
                }
                let pcm: Vec<i16> = field(&m.body, 1)
                    .unwrap_or_default()
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|b| i16::from_le_bytes([b[0], b[1]]))
                    .collect();
                // Si la conexión del oyente no da abasto, se pierde.
                if speech
                    .try_send(DspOutput::Voice(resampler.process(&pcm)))
                    .is_err()
                    && speech.is_closed()
                {
                    return;
                }
            }
        })
        .ok()?;
    let lost = loop {
        match input.recv_timeout(Duration::from_secs(1)) {
            Ok(frame) => {
                if send(&mut stream, "ChannelData", &bytes_field(1, &frame)).is_err() {
                    break true;
                }
            }
            Err(RecvTimeoutError::Timeout) if listening.is_finished() => break true,
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break false,
        }
    };
    let _ = stream.shutdown(Shutdown::Both);
    lost.then(|| {
        text!(
            "Se cortó la conexión con codecserver.",
            "The connection to codecserver was lost."
        )
    })
}

/// Agrega el puerto si falta.
fn with_port(address: &str) -> String {
    let has_port = match address.rsplit_once(':') {
        // Una IPv6 sin corchetes también tiene dos puntos, pero no puerto.
        Some((host, port)) => {
            port.parse::<u16>().is_ok() && (!host.contains(':') || host.ends_with(']'))
        }
        None => false,
    };
    if has_port {
        address.to_string()
    } else if address.contains(':') && !address.starts_with('[') {
        format!("[{address}]:{DEFAULT_PORT}")
    } else {
        format!("{address}:{DEFAULT_PORT}")
    }
}

fn connect(address: &str, rate: Rate) -> Result<(TcpStream, BufReader<TcpStream>), Text> {
    let address = with_port(address);
    let unreachable = |e: io::Error| {
        text!(
            "No hay voz: no se pudo conectar con codecserver en {address} ({e}).",
            "No voice: could not connect to codecserver at {address} ({e})."
        )
    };
    let mut result = Err(io::ErrorKind::NotFound.into());
    for a in address.to_socket_addrs().map_err(unreachable)? {
        result = TcpStream::connect_timeout(&a, CONNECT_TIMEOUT);
        if result.is_ok() {
            break;
        }
    }
    let mut stream = result.map_err(unreachable)?;
    let reader = (|| {
        stream.set_nodelay(true)?;
        stream.set_write_timeout(Some(CONNECT_TIMEOUT))?;
        stream.set_read_timeout(Some(CONNECT_TIMEOUT))?;
        let mut reader = BufReader::new(stream.try_clone()?);
        let hello = receive(&mut reader)?;
        // Las versiones 0 y 1 son iguales.
        if hello.name != "Handshake" || number(&hello.body, 3) > 1 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        send(&mut stream, "Request", &request(rate))?;
        Ok(reader)
    })();
    let mut reader = reader.map_err(unreachable)?;
    let answer = receive(&mut reader).map_err(unreachable)?;
    if answer.name != "Response" || number(&answer.body, 1) != 0 {
        let why = field(&answer.body, 2).unwrap_or_default();
        let why = String::from_utf8_lossy(&why).into_owned();
        return Err(text!(
            "No hay voz: codecserver no tiene un decodificador AMBE disponible ({why}).",
            "No voice: codecserver has no AMBE decoder available ({why})."
        ));
    }
    // Entre llamada y llamada no llega nada. En Windows el límite es de cada copia, así que hay
    // que sacarlo de la que lee.
    reader
        .get_ref()
        .set_read_timeout(None)
        .map_err(unreachable)?;
    Ok((stream, reader))
}

/// Pide decodificar AMBE en ese modo.
fn request(rate: Rate) -> Vec<u8> {
    let arg = [
        bytes_field(1, rate.name.as_bytes()),
        bytes_field(2, rate.value.as_bytes()),
    ]
    .concat();
    // Campo 2: las direcciones; 1 = decodificar.
    let settings = [bytes_field(1, &arg), bytes_field(2, &[1])].concat();
    [bytes_field(1, b"ambe"), bytes_field(3, &settings)].concat()
}

// --- Protocol Buffers ---

struct Message {
    name: String,
    body: Vec<u8>,
}

fn varint(mut v: u64) -> Vec<u8> {
    let mut out = Vec::new();
    while v >= 0x80 {
        out.push(v as u8 | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
    out
}

fn bytes_field(number: u64, value: &[u8]) -> Vec<u8> {
    [&varint(number << 3 | 2), &varint(value.len() as u64), value].concat()
}

fn read_varint(r: &mut impl Read) -> io::Result<u64> {
    let mut v = 0;
    for shift in (0..64).step_by(7) {
        let mut b = [0];
        r.read_exact(&mut b)?;
        v |= u64::from(b[0] & 0x7F) << shift;
        if b[0] < 0x80 {
            return Ok(v);
        }
    }
    Err(io::ErrorKind::InvalidData.into())
}

enum Value {
    Number(u64),
    Bytes(Vec<u8>),
}

/// Campos de un mensaje; lo que no se entiende corta la lista.
fn fields(mut b: &[u8]) -> Vec<(u64, Value)> {
    let mut out = Vec::new();
    while !b.is_empty() {
        let Ok(key) = read_varint(&mut b) else { break };
        let value = match key & 7 {
            0 => read_varint(&mut b).ok().map(Value::Number),
            2 => read_varint(&mut b).ok().and_then(|n| {
                let (v, rest) = b.split_at_checked(usize::try_from(n).ok()?)?;
                b = rest;
                Some(Value::Bytes(v.to_vec()))
            }),
            _ => None,
        };
        let Some(value) = value else { break };
        out.push((key >> 3, value));
    }
    out
}

fn field(body: &[u8], number: u64) -> Option<Vec<u8>> {
    fields(body).into_iter().find_map(|(n, v)| match v {
        Value::Bytes(b) if n == number => Some(b),
        _ => None,
    })
}

/// Campo numérico; cero si falta, como dice el formato.
fn number(body: &[u8], number: u64) -> u64 {
    fields(body)
        .into_iter()
        .find_map(|(n, v)| match v {
            Value::Number(v) if n == number => Some(v),
            _ => None,
        })
        .unwrap_or(0)
}

fn send(w: &mut impl Write, name: &str, body: &[u8]) -> io::Result<()> {
    let url = format!("type.googleapis.com/CodecServer.proto.{name}");
    let any = [bytes_field(1, url.as_bytes()), bytes_field(2, body)].concat();
    w.write_all(&[varint(any.len() as u64), any].concat())
}

fn receive(r: &mut impl Read) -> io::Result<Message> {
    let len = read_varint(r)?;
    if len > MAX_MESSAGE {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut any = vec![0; len as usize];
    r.read_exact(&mut any)?;
    let url = String::from_utf8(field(&any, 1).unwrap_or_default()).unwrap_or_default();
    Ok(Message {
        name: url.rsplit('.').next().unwrap_or_default().to_string(),
        body: field(&any, 2).unwrap_or_default(),
    })
}

/// De los 8 kHz del códec a los 12 kHz del resto del audio.
struct Resampler {
    taps: Vec<f32>,
    /// Entrada pendiente, con lo anterior que todavía necesita el filtro.
    input: Vec<f32>,
    /// Posición de la próxima salida, en muestras de 24 kHz desde `input[0]`.
    at: usize,
}

impl Resampler {
    fn new() -> Self {
        let taps = lowpass(73, 3_700.0 / 24_000.0);
        Self {
            input: vec![0.0; taps.len() / 3 + 1],
            at: taps.len(),
            taps,
        }
    }

    fn process(&mut self, pcm: &[i16]) -> Vec<i16> {
        self.input.extend(pcm.iter().map(|&x| x as f32));
        let mut out = Vec::with_capacity(pcm.len() * 3 / 2 + 1);
        while self.at < self.input.len() * 3 {
            // En 24 kHz solo una de cada tres muestras no es cero.
            let first = self.at % 3;
            let y: f32 = (first..self.taps.len())
                .step_by(3)
                .map(|k| self.taps[k] * self.input[(self.at - k) / 3])
                .sum();
            out.push((3.0 * y).clamp(-32_768.0, 32_767.0) as i16);
            self.at += 2;
        }
        let done = (self.at - self.taps.len()) / 3;
        self.input.drain(..done);
        self.at -= done * 3;
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn codec2_gives_audio_at_the_right_rate() {
        for (rate, mode, length) in [
            (CODEC2_3200, codec2::Codec2Mode::MODE_3200, 160),
            (CODEC2_1600, codec2::Codec2Mode::MODE_1600, 320),
        ] {
            // Un tono grave con armónicos, como una vocal.
            let speech: Vec<i16> = (0..length * 30)
                .map(|i| if i % 64 < 8 { 9_000 } else { -1_200 })
                .collect();
            let mut encoder = codec2::Codec2::new(mode);
            let (tx, mut rx) = mpsc::channel(100);
            let codec = Codec::local(rate, tx);
            for c in speech.chunks(length) {
                let mut frame = [0; 8];
                encoder.encode(&mut frame, c);
                codec.decode(&frame);
            }
            drop(codec);
            let mut out = Vec::new();
            while let Some(DspOutput::Voice(pcm)) = rx.blocking_recv() {
                out.extend(pcm);
            }
            assert!(out.len().abs_diff(length * 45) < 60, "{}", out.len());
            assert!(out.iter().any(|v| v.abs() > 1_000));
        }
    }

    #[test]
    fn default_port() {
        assert_eq!(with_port("localhost"), "localhost:1073");
        assert_eq!(with_port("10.0.0.2:99"), "10.0.0.2:99");
        assert_eq!(with_port("::1"), "[::1]:1073");
        assert_eq!(with_port("[::1]:99"), "[::1]:99");
        assert_eq!(with_port("[::1]"), "[::1]:1073");
    }

    #[test]
    fn request_follows_the_protocol() {
        // Armado a mano según los .proto de codecserver.
        let want = b"\x0a\x04ambe\x1a\x10\x0a\x0b\x0a\x05index\x12\x0233\x12\x01\x01";
        assert_eq!(request(AMBE2_3600), want);
    }

    #[test]
    fn damaged_messages_do_not_panic() {
        for b in [
            &b"\x0a\xff\xff\xff\xff\xff\xff\xff\xff\xff\x01"[..],
            b"\x0a\x05ab",
            b"\xff",
        ] {
            assert!(field(b, 1).is_none());
            assert_eq!(number(b, 1), 0);
        }
        assert!(receive(&mut &b"\xff\xff\xff\xff\x0f"[..]).is_err());
    }

    #[test]
    fn resamples_a_tone() {
        let tone = |rate: f32, n: usize| -> Vec<i16> {
            (0..n)
                .map(|i| {
                    ((i as f32 * 1000.0 / rate).fract() * std::f32::consts::TAU).sin() * 10_000.0
                })
                .map(|x| x as i16)
                .collect()
        };
        let mut r = Resampler::new();
        let out: Vec<i16> = tone(8_000.0, 8_000)
            .chunks(160)
            .flat_map(|c| r.process(c))
            .collect();
        assert!((11_990..=12_010).contains(&out.len()), "{}", out.len());
        // Un período exacto cada 12 muestras, con la misma fuerza.
        let mid = &out[1_000..11_000];
        assert!(mid.windows(13).all(|w| (w[0] - w[12]).abs() < 40));
        let peak = mid.iter().max().unwrap();
        assert!((9_700..10_300).contains(peak), "{peak}");
    }

    /// codecserver de mentira: `result` es la respuesta al pedido; devuelve las tramas invertidas.
    fn fake_server(result: &'static [u8]) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            send(&mut s, "Handshake", b"\x18\x01").unwrap();
            let mut r = BufReader::new(s.try_clone().unwrap());
            assert_eq!(receive(&mut r).unwrap().name, "Request");
            send(&mut s, "Response", result).unwrap();
            while let Ok(m) = receive(&mut r) {
                assert_eq!(m.name, "ChannelData");
                assert_eq!(field(&m.body, 1).unwrap().len(), 9);
                send(&mut s, "SpeechData", &bytes_field(1, &[0; 320])).unwrap();
            }
        });
        address
    }

    #[test]
    fn decodes_through_a_server() {
        let (tx, mut rx) = mpsc::channel(16);
        let codec = Codec::spawn(fake_server(b""), AMBE2_3600, tx);
        assert!(matches!(
            rx.blocking_recv(),
            Some(DspOutput::VoiceProblem(None))
        ));
        codec.decode(&[7; 9]);
        let Some(DspOutput::Voice(pcm)) = rx.blocking_recv() else {
            panic!("tenía que llegar audio");
        };
        assert!((230..=242).contains(&pcm.len()), "{}", pcm.len());
        // Un rato sin que nadie hable no corta la conexión.
        std::thread::sleep(CONNECT_TIMEOUT + Duration::from_millis(1_500));
        codec.decode(&[7; 9]);
        assert!(matches!(rx.blocking_recv(), Some(DspOutput::Voice(_))));
        // Al soltarlo se cierra todo.
        drop(codec);
        assert!(rx.blocking_recv().is_none());
    }

    #[test]
    fn explains_what_is_missing() {
        let (tx, mut rx) = mpsc::channel(16);
        let _codec = Codec::spawn(
            fake_server(b"\x08\x01\x12\x13no device available"),
            AMBE2_3600,
            tx,
        );
        let Some(DspOutput::VoiceProblem(Some(t))) = rx.blocking_recv() else {
            panic!("tenía que avisar");
        };
        assert!(t.es.contains("no device available"), "{}", t.es);
    }
}
