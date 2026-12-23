//! Volver atrás: los últimos minutos de toda la banda, en memoria, para oírlos de nuevo aunque sea
//! en otra frecuencia.
//!
//! Se guarda lo que entrega el receptor (dos bytes por muestra). Quien vuelve atrás recibe su propia
//! copia de la señal, a la velocidad normal, y para el resto de RustySDR es como si fuera en vivo.

use crate::receiver::{IqBlock, ReceiverHandle, Row, Rows};
use num_complex::Complex32;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::broadcast;

/// Después de un corte más largo que este se empieza de nuevo (ms).
const GAP: i64 = 60_000;

/// Cuánta memoria puede usar cada receptor. Nunca más de la mitad de la del equipo entre todos.
pub fn limit(config: &rsdr_core::Config) -> usize {
    let asked = config.server.rewind_mb as usize * 1_000_000;
    if asked == 0 {
        return 0;
    }
    let mut system = sysinfo::System::new();
    system.refresh_memory();
    let most = system.total_memory() as usize / 2 / config.enabled_receivers().count().max(1);
    if most > 0 && asked > most {
        tracing::warn!(
            "volver atrás: {} MB es más de lo que conviene en este equipo; se usan {} MB por receptor",
            config.server.rewind_mb,
            most / 1_000_000
        );
        return most;
    }
    asked
}

/// Un bloque guardado con ocho bits por componente.
struct Block {
    /// Cuándo terminó de llegar (ms desde 1970).
    time: i64,
    rate: u64,
    scale: f32,
    data: Box<[u8]>,
}

impl Block {
    /// Lo que da un RTL-SDR, que ya es de ocho bits, se guarda sin pérdida. De los demás se guarda
    /// respecto de la muestra más fuerte del bloque.
    fn pack(samples: &[Complex32], rate: u64, time: i64) -> Self {
        let parts = || samples.iter().flat_map(|c| [c.re, c.im]);
        let exact = |x: f32| {
            let v = x * 128.0 + 127.4;
            (v - v.round()).abs() < 0.01 && (-0.5..255.5).contains(&v)
        };
        let scale = if parts().take(128).all(exact) {
            1.0
        } else {
            parts().fold(1e-9f32, |m, x| m.max(x.abs()))
        };
        let k = 128.0 / scale;
        Self {
            time,
            rate,
            scale,
            // Al convertir, lo que se pasa queda en el borde.
            data: parts().map(|x| (x * k + 127.9) as u8).collect(),
        }
    }

    fn unpack(&self) -> Vec<Complex32> {
        let k = self.scale / 128.0;
        let one = |b: u8| (f32::from(b) - 127.4) * k;
        let pairs = self.data.as_chunks::<2>().0.iter();
        pairs
            .map(|p| Complex32::new(one(p[0]), one(p[1])))
            .collect()
    }

    fn len(&self) -> u64 {
        self.data.len() as u64 / 2
    }
}

#[derive(Default)]
struct Inner {
    blocks: VecDeque<Arc<Block>>,
    /// Número del primero que queda.
    first: u64,
    bytes: usize,
    /// Cambia cada vez que se empieza de nuevo.
    epoch: u64,
}

/// Lo último que recibió un receptor.
pub struct History {
    /// En bytes; 0 = no se guarda nada.
    limit: usize,
    inner: Mutex<Inner>,
}

enum Next {
    Block(u64, Arc<Block>),
    /// Todavía no llegó.
    Wait,
    /// Se empezó de nuevo: eso ya no está.
    Gone,
}

impl History {
    pub fn new(limit: usize) -> Self {
        Self {
            limit,
            inner: Mutex::default(),
        }
    }

    pub fn enabled(&self) -> bool {
        self.limit > 0
    }

    pub fn push(&self, samples: &[Complex32], rate: u64, time: i64) {
        if !self.enabled() || samples.is_empty() {
            return;
        }
        let block = Arc::new(Block::pack(samples, rate, time));
        let mut i = self.inner.lock().unwrap();
        if let Some(last) = i.blocks.back()
            && (last.rate != rate || !(0..GAP).contains(&(time - last.time)))
        {
            i.restart();
        }
        i.bytes += block.data.len();
        i.blocks.push_back(block);
        while i.bytes > self.limit
            && let Some(old) = i.blocks.pop_front()
        {
            i.bytes -= old.data.len();
            i.first += 1;
        }
    }

    /// Al cambiar de perfil lo guardado es de otra banda.
    pub fn clear(&self) {
        self.inner.lock().unwrap().restart();
    }

    /// Libera la memoria si hace rato que no llega nada.
    pub fn expire(&self, now: i64) {
        let mut i = self.inner.lock().unwrap();
        if i.blocks.back().is_some_and(|b| now - b.time >= GAP) {
            i.restart();
        }
    }

    /// Hasta cuántos milisegundos se puede volver.
    pub fn available(&self, now: i64) -> i64 {
        let i = self.inner.lock().unwrap();
        i.blocks.front().map_or(0, |b| (now - b.time).max(0))
    }

    /// El primer bloque de esa hora en adelante, o el más viejo que haya.
    fn find(&self, time: i64) -> Option<(u64, u64)> {
        let i = self.inner.lock().unwrap();
        let n = i.blocks.partition_point(|b| b.time < time);
        (n < i.blocks.len()).then_some((i.epoch, i.first + n as u64))
    }

    fn next(&self, epoch: u64, n: u64) -> Next {
        let i = self.inner.lock().unwrap();
        if i.epoch != epoch {
            return Next::Gone;
        }
        // Si se quedó sin lugar, sigue desde lo más viejo que queda.
        let n = n.max(i.first);
        match i.blocks.get((n - i.first) as usize) {
            Some(b) => Next::Block(n, b.clone()),
            None => Next::Wait,
        }
    }
}

impl Inner {
    fn restart(&mut self) {
        self.first += self.blocks.len() as u64;
        self.blocks.clear();
        self.bytes = 0;
        self.epoch += 1;
    }
}

/// Alguien oyendo lo que ya pasó. Al soltarlo, termina.
pub struct Replay {
    /// El mismo receptor, atrasado.
    pub rx: Arc<ReceiverHandle>,
    stop: Arc<AtomicBool>,
    delay: Arc<AtomicI64>,
    /// Sigue contando como oyente del receptor, para que no se apague ni cambie de perfil.
    _live: broadcast::Receiver<Arc<Row>>,
}

impl Replay {
    /// Empieza `ago` milisegundos atrás. `None` si no hay nada guardado.
    pub fn start(live: &ReceiverHandle, ago: i64) -> Option<Self> {
        let history = live.history.clone();
        let now = crate::decode::wsjt::now_ms();
        let (epoch, mut n) = history.find(now - ago)?;
        let (rows, _) = broadcast::channel::<Arc<Row>>(8);
        let (iq, _) = broadcast::channel::<Arc<IqBlock>>(16);
        let delay = Arc::new(AtomicI64::new(ago));
        let stop = Arc::new(AtomicBool::new(false));
        let rx = Arc::new(live.delayed(rows.clone(), iq.clone(), delay.clone()));
        let mut maker = Rows::new(live.fft_size, live.fft_fps);
        let (stopped, late) = (stop.clone(), delay.clone());
        std::thread::Builder::new()
            .name(format!("replay-{}", live.id))
            .spawn(move || {
                // Cuándo tiene que salir el próximo bloque.
                let mut due = Instant::now();
                while !stopped.load(Ordering::Acquire) {
                    let (at, block) = match history.next(epoch, n) {
                        Next::Block(at, b) => (at, b),
                        Next::Wait => {
                            std::thread::sleep(Duration::from_millis(20));
                            due = Instant::now();
                            continue;
                        }
                        Next::Gone => break,
                    };
                    n = at + 1;
                    late.store(
                        (crate::decode::wsjt::now_ms() - block.time).max(0),
                        Ordering::Relaxed,
                    );
                    let samples = block.unpack();
                    maker.push(&samples, block.rate, |row| {
                        let _ = rows.send(Arc::new(row));
                    });
                    if iq.receiver_count() > 0 {
                        let _ = iq.send(Arc::new(IqBlock {
                            sample_rate: block.rate,
                            samples,
                        }));
                    }
                    due += Duration::from_secs_f64(block.len() as f64 / block.rate as f64);
                    let now = Instant::now();
                    match due.checked_duration_since(now) {
                        Some(wait) => std::thread::sleep(wait),
                        // Muy atrasado (el equipo estuvo suspendido): no se apura para alcanzarlo.
                        None if now - due > Duration::from_secs(1) => due = now,
                        None => {}
                    }
                }
                stopped.store(true, Ordering::Release);
            })
            .ok()?;
        Some(Self {
            rx,
            stop,
            delay,
            _live: live.subscribe_rows(),
        })
    }

    /// Cuánto hace que pasó lo que se está oyendo (ms).
    pub fn delay(&self) -> i64 {
        self.delay.load(Ordering::Relaxed)
    }

    /// Lo guardado se borró: hay que volver al vivo.
    pub fn ended(&self) -> bool {
        self.stop.load(Ordering::Acquire)
    }
}

impl Drop for Replay {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: &[Complex32], b: &[Complex32], most: f32) {
        assert_eq!(a.len(), b.len());
        for (x, y) in a.iter().zip(b) {
            assert!((x - y).norm() <= most, "{x} {y}");
        }
    }

    #[test]
    fn keeps_what_the_radio_gave() {
        // Un RTL-SDR: todos los valores posibles vuelven iguales.
        let one = |b: u32| (b as f32 - 127.4) / 128.0;
        let rtl: Vec<_> = (0..256)
            .map(|b| Complex32::new(one(b), one(255 - b)))
            .collect();
        let b = Block::pack(&rtl, 1_000_000, 0);
        assert_eq!(b.scale, 1.0);
        close(&b.unpack(), &rtl, 1e-6);
        // Uno de más bits con una señal muy débil: el error es chico respecto de ella.
        let weak: Vec<_> = (0..1000)
            .map(|i| Complex32::from_polar(1e-4, i as f32 * 0.1))
            .collect();
        close(&Block::pack(&weak, 1, 0).unpack(), &weak, 1e-6);
        let silence = [Complex32::default(); 4];
        close(&Block::pack(&silence, 1, 0).unpack(), &silence, 1e-9);
    }

    fn filled(limit: usize, blocks: i64) -> History {
        let h = History::new(limit);
        for t in 0..blocks {
            h.push(&[Complex32::new(0.5, 0.0); 100], 5_000, t * 20);
        }
        h
    }

    #[test]
    fn forgets_the_oldest_when_full() {
        let h = filled(2_000, 50);
        assert_eq!(h.inner.lock().unwrap().blocks.len(), 10);
        assert_eq!(h.available(49 * 20), 9 * 20);
        let (epoch, n) = h.find(45 * 20).unwrap();
        assert_eq!(n, 45);
        assert!(matches!(h.next(epoch, 45), Next::Block(45, _)));
        assert!(matches!(h.next(epoch, 50), Next::Wait));
        // Lo que se pide ya no está: sigue desde lo más viejo.
        assert!(matches!(h.next(epoch, 3), Next::Block(40, _)));
        assert_eq!(h.find(0).unwrap().1, 40);
        assert!(h.find(5_000).is_none());
        assert_eq!(filled(0, 5).available(1_000), 0);
    }

    #[test]
    fn another_band_or_a_long_gap_start_over() {
        let h = filled(1_000_000, 5);
        let (epoch, n) = h.find(0).unwrap();
        h.clear();
        assert!(matches!(h.next(epoch, n), Next::Gone));
        for (rate, time) in [(5_000, 100), (6_000, 120), (6_000, 120 + GAP)] {
            h.push(&[Complex32::default(); 10], rate, time);
            assert_eq!(h.inner.lock().unwrap().blocks.len(), 1);
        }
        h.expire(120 + GAP + 1_000);
        assert_eq!(h.available(120 + GAP + 1_000), 1_000);
        h.expire(120 + 2 * GAP);
        assert!(h.inner.lock().unwrap().blocks.is_empty());
    }
}
