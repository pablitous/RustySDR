//! Cliente de `rtl_tcp`: usa un RTL-SDR conectado a otra máquina (o a la misma, fuera de Docker).
//!
//! Protocolo: el servidor envía 12 bytes de cabecera (`RTL0`, tipo de sintonizador, cantidad de
//! ganancias) y luego IQ de 8 bits; los comandos son 5 bytes: código + valor u32 big-endian.

use crate::{Complex32, DeviceError, DeviceOptions, SdrDevice, u8_to_iq};
use rsdr_core::{Hz, Text};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;

const SET_FREQUENCY: u8 = 0x01;
const SET_SAMPLE_RATE: u8 = 0x02;
const SET_GAIN_MODE: u8 = 0x03;
const SET_GAIN: u8 = 0x04;
const SET_FREQ_CORRECTION: u8 = 0x05;
const SET_AGC_MODE: u8 = 0x08;
const SET_BIAS_TEE: u8 = 0x0e;

pub struct RtlTcpDevice {
    addr: String,
    opts: DeviceOptions,
    stream: Option<TcpStream>,
    bytes: Vec<u8>,
}

fn err(e: impl std::fmt::Display) -> DeviceError {
    DeviceError::Device(Text::same(format!("rtl_tcp: {e}")))
}

fn err_text(t: Text) -> DeviceError {
    DeviceError::Device(Text {
        es: format!("rtl_tcp: {}", t.es),
        en: format!("rtl_tcp: {}", t.en),
    })
}

impl RtlTcpDevice {
    pub fn new(addr: &str, opts: DeviceOptions) -> Self {
        let addr = if addr.is_empty() {
            "127.0.0.1:1234".to_string()
        } else {
            addr.to_string()
        };
        Self {
            addr,
            opts,
            stream: None,
            bytes: Vec::new(),
        }
    }

    fn command(stream: &mut TcpStream, cmd: u8, value: u32) -> Result<(), DeviceError> {
        let mut msg = [0u8; 5];
        msg[0] = cmd;
        msg[1..].copy_from_slice(&value.to_be_bytes());
        stream.write_all(&msg).map_err(err)
    }

    fn send_gain(s: &mut TcpStream, gain_db: Option<f32>) -> Result<(), DeviceError> {
        match gain_db {
            Some(db) => {
                Self::command(s, SET_GAIN_MODE, 1)?;
                Self::command(s, SET_GAIN, (db * 10.0).round() as u32)
            }
            None => {
                Self::command(s, SET_GAIN_MODE, 0)?;
                Self::command(s, SET_AGC_MODE, 1)
            }
        }
    }

    fn connect(&mut self) -> Result<TcpStream, DeviceError> {
        let mut s =
            TcpStream::connect(&self.addr).map_err(|e| err(format!("{}: {e}", self.addr)))?;
        s.set_read_timeout(Some(Duration::from_secs(5)))
            .map_err(err)?;
        s.set_nodelay(true).map_err(err)?;
        let mut header = [0u8; 12];
        s.read_exact(&mut header).map_err(err)?;
        if &header[..4] != b"RTL0" {
            return Err(err_text(rsdr_core::text!(
                "la respuesta no es de un servidor rtl_tcp",
                "the reply is not from an rtl_tcp server"
            )));
        }
        Self::send_gain(&mut s, self.opts.gain_db)?;
        if self.opts.ppm != 0 {
            Self::command(&mut s, SET_FREQ_CORRECTION, self.opts.ppm as u32)?;
        }
        if self.opts.bias_tee {
            Self::command(&mut s, SET_BIAS_TEE, 1)?;
        }
        tracing::info!("conectado a rtl_tcp en {}", self.addr);
        Ok(s)
    }
}

impl SdrDevice for RtlTcpDevice {
    fn name(&self) -> String {
        format!("rtl_tcp {}", self.addr)
    }

    fn configure(&mut self, center: Hz, sample_rate: Hz) -> Result<(), DeviceError> {
        if self.stream.is_none() {
            self.stream = Some(self.connect()?);
        }
        let s = self.stream.as_mut().expect("conectado");
        Self::command(s, SET_SAMPLE_RATE, sample_rate.0 as u32)?;
        Self::command(s, SET_FREQUENCY, center.0 as u32)?;
        Ok(())
    }

    fn set_gain(&mut self, gain_db: Option<f32>) -> Result<(), DeviceError> {
        if gain_db == self.opts.gain_db {
            return Ok(());
        }
        self.opts.gain_db = gain_db;
        match self.stream.as_mut() {
            Some(s) => Self::send_gain(s, gain_db),
            None => Ok(()),
        }
    }

    fn read(&mut self, buf: &mut [Complex32]) -> Result<usize, DeviceError> {
        let s = self
            .stream
            .as_mut()
            .ok_or_else(|| err_text(rsdr_core::text!("no está conectado", "not connected")))?;
        self.bytes.resize(buf.len() * 2, 0);
        if let Err(e) = s.read_exact(&mut self.bytes) {
            self.stream = None;
            return Err(err(e));
        }
        u8_to_iq(&self.bytes, buf);
        Ok(buf.len())
    }

    fn stop(&mut self) {
        self.stream = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    /// Servidor rtl_tcp de mentira: manda la cabecera, registra comandos y emite un patrón fijo.
    #[test]
    fn talks_rtl_tcp() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let server = std::thread::spawn(move || {
            let (mut c, _) = listener.accept().unwrap();
            c.write_all(b"RTL0\0\0\0\x05\0\0\0\x1d").unwrap();
            let mut cmds = Vec::new();
            let mut cmd = [0u8; 5];
            // auto: modo de ganancia + AGC, luego sample rate y frecuencia.
            for _ in 0..4 {
                c.read_exact(&mut cmd).unwrap();
                cmds.push((cmd[0], u32::from_be_bytes([cmd[1], cmd[2], cmd[3], cmd[4]])));
            }
            c.write_all(&[255, 0, 128, 128]).unwrap();
            cmds
        });
        let mut d = RtlTcpDevice::new(&addr, DeviceOptions::default());
        d.configure(Hz(145_000_000), Hz(2_048_000)).unwrap();
        let mut buf = [Complex32::default(); 2];
        assert_eq!(d.read(&mut buf).unwrap(), 2);
        assert!(buf[0].re > 0.99 && buf[0].im < -0.99);
        assert!(buf[1].norm() < 0.01);
        let cmds = server.join().unwrap();
        assert_eq!(
            cmds,
            vec![
                (SET_GAIN_MODE, 0),
                (SET_AGC_MODE, 1),
                (SET_SAMPLE_RATE, 2_048_000),
                (SET_FREQUENCY, 145_000_000)
            ]
        );
    }
}
