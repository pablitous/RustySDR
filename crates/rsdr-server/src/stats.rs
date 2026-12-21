//! Uso de CPU del equipo, para el panel de estado. Se mide solo cuando alguien lo pide.

use std::sync::Mutex;
use std::time::{Duration, Instant};
use sysinfo::{MINIMUM_CPU_UPDATE_INTERVAL, System};

/// Con varios paneles abiertos se comparte la medición en vez de repetirla.
const REUSE: Duration = Duration::from_secs(1);
/// Una referencia más vieja daría un promedio de mucho tiempo, no el uso actual.
const STALE: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, Debug)]
pub struct Cpu {
    /// Uso de todo el equipo, 0 a 100.
    pub percent: f32,
    /// Temperatura en °C, si el sistema la informa (en Windows, no sin permisos de administrador).
    pub temp_c: Option<f32>,
}

pub struct CpuSampler(Mutex<Inner>);

struct Inner {
    system: System,
    last: Option<(Instant, Cpu)>,
}

impl CpuSampler {
    pub fn new() -> Self {
        Self(Mutex::new(Inner {
            system: System::new(),
            last: None,
        }))
    }

    /// Uso actual. Puede bloquear unos 200 ms: llamar desde `spawn_blocking`.
    pub fn sample(&self) -> Cpu {
        let mut s = self.0.lock().unwrap();
        let age = s.last.map(|(at, _)| at.elapsed());
        if let Some((_, cpu)) = s.last
            && age.is_some_and(|a| a < REUSE)
        {
            return cpu;
        }
        // El uso se calcula entre dos lecturas: sin una reciente, se toman las dos ahora.
        if age.is_none_or(|a| a > STALE) {
            s.system.refresh_cpu_usage();
            std::thread::sleep(MINIMUM_CPU_UPDATE_INTERVAL);
        }
        s.system.refresh_cpu_usage();
        let cpu = Cpu {
            percent: s.system.global_cpu_usage().clamp(0.0, 100.0),
            temp_c: temperature(),
        };
        s.last = Some((Instant::now(), cpu));
        cpu
    }
}

/// La zona térmica más caliente del equipo.
#[cfg(target_os = "linux")]
fn temperature() -> Option<f32> {
    std::fs::read_dir("/sys/class/thermal")
        .ok()?
        .filter_map(|e| std::fs::read_to_string(e.ok()?.path().join("temp")).ok())
        .filter_map(|t| t.trim().parse::<f32>().ok())
        .map(|milli| milli / 1000.0)
        .filter(|c| (1.0..150.0).contains(c))
        .reduce(f32::max)
}

#[cfg(not(target_os = "linux"))]
fn temperature() -> Option<f32> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measures_and_reuses() {
        let s = CpuSampler::new();
        let first = s.sample();
        assert!((0.0..=100.0).contains(&first.percent));
        let start = Instant::now();
        assert_eq!(s.sample().percent, first.percent);
        assert!(start.elapsed() < Duration::from_millis(100));
    }
}
