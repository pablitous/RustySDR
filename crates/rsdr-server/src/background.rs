//! Decodificación en segundo plano: cuando nadie usa un receptor, recorre los perfiles elegidos en la
//! configuración, cada uno en su horario, y manda las estaciones al mapa.
//!
//! Las personas tienen prioridad: apenas alguien se conecta, el receptor vuelve al perfil de los
//! oyentes (lo hace [`crate::receiver`]) y acá se suelta todo hasta que se vayan.

use crate::ReceiverHandle;
use crate::bandplan;
use crate::decode::images::ImageStore;
use crate::decode::spots::SpotStore;
use crate::decode::wsjt::{self, Tools};
use crate::decode::{Context, DigitalMode, ListenMode};
use crate::dsp::{ClientDsp, DspOutput};
use crate::listener::params_for;
use rsdr_core::config::{Background, BackgroundSlot, Profile, ServerConfig};
use serde::Serialize;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc, oneshot, watch};

/// Parte del ancho del perfil que se usa: los bordes llegan atenuados.
const USABLE: f64 = 0.95;
/// Cuánto se espera, al terminar un turno, a que acabe de decodificarse el último ciclo.
const DRAIN: Duration = Duration::from_secs(60);

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Working {
    pub profile: String,
    /// Modos que se decodifican a la vez.
    pub modes: Vec<&'static str>,
}

pub type Status = watch::Receiver<Option<Working>>;

#[derive(Clone)]
pub struct Shared {
    pub rx: Arc<ReceiverHandle>,
    pub tools: Arc<Tools>,
    pub images: Arc<ImageStore>,
    pub spots: Arc<SpotStore>,
}

/// Una frecuencia para decodificar dentro del perfil.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Job {
    mode: DigitalMode,
    offset_hz: f64,
}

/// `None` si no hay nada para hacer en ese receptor.
pub fn start(cfg: &Background, server: &ServerConfig, shared: Shared) -> Option<Status> {
    if !cfg.enabled || cfg.slots.is_empty() {
        return None;
    }
    let region = server
        .location
        .as_ref()
        .map_or(0, |l| bandplan::itu_region(l.lat, l.lon));
    let marks = bandplan::load(region).marks;
    let (tx, status) = watch::channel(None);
    tokio::spawn(run(cfg.clone(), marks, shared, tx));
    Some(status)
}

/// Lo que se puede decodificar en un perfil: su propio modo y, con `whole_band`, los que el plan de
/// bandas ubica ahí.
fn jobs(slot: &BackgroundSlot, p: &Profile, marks: &[bandplan::Mark]) -> Vec<Job> {
    let center = p.center.0 as f64;
    let mut jobs: Vec<Job> = Vec::new();
    let mut add = |mode: DigitalMode, offset_hz: f64| {
        // AIS y ADS-B leen toda la banda: con uno alcanza.
        let whole = matches!(
            mode,
            DigitalMode::Ais | DigitalMode::Adsb | DigitalMode::Uat
        );
        let same = |j: &Job| j.mode == mode && (whole || (j.offset_hz - offset_hz).abs() < 100.0);
        if !jobs.iter().any(same) {
            jobs.push(Job { mode, offset_hz });
        }
    };
    if let Ok(ListenMode {
        digital: Some(mode),
        ..
    }) = p.mode.parse()
        && mode.works_unattended()
    {
        add(mode, p.start_freq.map_or(0.0, |f| f.0 as f64 - center));
    }
    if slot.whole_band {
        for m in marks.iter().filter(|m| m.dial) {
            let Ok(mode) = m.mode.parse::<DigitalMode>() else {
                continue;
            };
            let offset = m.freq_hz as f64 - center;
            let (lo, hi) = mode.passband();
            let edge = (offset + f64::from(lo))
                .abs()
                .max((offset + f64::from(hi)).abs());
            if mode.maps() && edge <= p.sample_rate.0 as f64 / 2.0 * USABLE {
                add(mode, offset);
            }
        }
    }
    jobs
}

fn minute_of_day(ms: i64) -> u32 {
    (ms / 60_000).rem_euclid(24 * 60) as u32
}

async fn run(
    cfg: Background,
    marks: Vec<bandplan::Mark>,
    shared: Shared,
    status: watch::Sender<Option<Working>>,
) {
    let rx = shared.rx.clone();
    let mut state = rx.state();
    let mut asked: Option<&BackgroundSlot> = None;
    // Lo que se está decodificando: soltarlo lo detiene.
    let mut running: Option<(&BackgroundSlot, Vec<oneshot::Sender<()>>)> = None;
    loop {
        let now = wsjt::now_ms();
        let slot = cfg.at(minute_of_day(now));
        let index = slot.and_then(|s| rx.profiles.iter().position(|p| p.name == s.profile));
        if slot != asked {
            asked = slot;
            rx.set_background(index);
        }
        // Se decodifica cuando el receptor ya está en ese perfil.
        let ready = {
            let s = state.borrow_and_update();
            index.is_some() && s.background && Some(s.profile) == index
        };
        let target = slot.filter(|_| ready);
        if running.as_ref().map(|r| r.0) != target {
            drop(running.take());
            if let (Some(slot), Some(i)) = (target, index) {
                let jobs = jobs(slot, &rx.profiles[i], &marks);
                let modes = jobs.iter().map(|j| j.mode.label()).collect::<Vec<_>>();
                tracing::info!(
                    "receptor {}: segundo plano en {:?}: {}",
                    rx.id,
                    slot.profile,
                    if modes.is_empty() {
                        "no hay nada para decodificar ahí".into()
                    } else {
                        modes.join(", ")
                    }
                );
                let mut unique: Vec<&'static str> = Vec::new();
                for m in modes {
                    if !unique.contains(&m) {
                        unique.push(m);
                    }
                }
                status.send_replace(Some(Working {
                    profile: slot.profile.clone(),
                    modes: unique,
                }));
                let stops = jobs
                    .into_iter()
                    .map(|job| {
                        let (stop, stopped) = oneshot::channel();
                        tokio::spawn(decode(shared.clone(), job, stopped));
                        stop
                    })
                    .collect();
                running = Some((slot, stops));
            } else {
                status.send_replace(None);
            }
        }
        let next_minute = Duration::from_millis((60_000 - now.rem_euclid(60_000)) as u64 + 50);
        tokio::select! {
            changed = state.changed() => {
                // El receptor se cerró: hay una configuración nueva.
                if changed.is_err() {
                    status.send_replace(None);
                    return;
                }
            }
            _ = tokio::time::sleep(next_minute) => {}
        }
    }
}

/// Un modo en una frecuencia, hasta que se suelta el otro extremo de `stopped`.
async fn decode(shared: Shared, job: Job, mut stopped: oneshot::Receiver<()>) {
    let Shared {
        rx,
        tools,
        images,
        spots,
    } = shared;
    let (tx, mut out) = mpsc::channel(64);
    let ctx = Context {
        rx: rx.clone(),
        tools,
        images,
        codecserver: None,
        tx: tx.clone(),
    };
    let Some(mut decoder) = job.mode.start(&ctx) else {
        tracing::warn!(
            "segundo plano: falta el programa que decodifica {}",
            job.mode.label()
        );
        return;
    };
    drop(ctx);
    decoder.tuned(job.offset_hz);
    let dsp = decoder.needs_audio().then(|| {
        let mut p = params_for(ListenMode {
            demod: job.mode.underlying(),
            digital: Some(job.mode),
        });
        p.offset_hz = job.offset_hz;
        ClientDsp::spawn(&rx, p, tx.clone())
    });
    drop(tx);
    let dial = (rx.state().borrow().center_hz as f64 + job.offset_hz).max(0.0) as u64;
    let id = rx.id.clone();
    drop(rx);
    loop {
        tokio::select! {
            biased;
            _ = &mut stopped => break,
            o = out.recv() => match o {
                Some(DspOutput::Audio { rate, pcm }) if rate == wsjt::RATE => decoder.audio(&pcm, dial),
                Some(DspOutput::Decoded(d)) => {
                    spots.add(&d, &id);
                }
                Some(_) => {}
                None => return,
            },
        }
    }
    // El último ciclo puede estar decodificándose todavía.
    drop((decoder, dsp));
    let rest = async {
        while let Some(o) = out.recv().await {
            if let DspOutput::Decoded(d) = o {
                spots.add(&d, &id);
            }
        }
    };
    let _ = tokio::time::timeout(DRAIN, rest).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(name: &str, whole_band: bool) -> Vec<Job> {
        let slot = BackgroundSlot {
            profile: name.into(),
            from: "00:00".into(),
            to: "00:00".into(),
            whole_band,
        };
        let profiles = rsdr_core::config::default_profiles();
        let p = profiles.iter().find(|p| p.name == name).unwrap();
        jobs(&slot, p, &bandplan::load(2).marks)
    }

    #[test]
    fn whole_band_finds_the_other_modes() {
        let own = found("FT8 20 m", false);
        assert_eq!(own.len(), 1);
        assert_eq!(own[0].mode, DigitalMode::Ft8);
        let all = found("FT8 20 m", true);
        assert_eq!(all[0], own[0], "el del perfil no se repite");
        for m in [
            DigitalMode::Ft8,
            DigitalMode::Ft4,
            DigitalMode::Wspr,
            DigitalMode::Js8,
        ] {
            assert_eq!(all.iter().filter(|j| j.mode == m).count(), 1, "{m:?}");
        }
        // Un perfil analógico sirve por lo que hay en su banda.
        assert!(found("20 m", false).is_empty());
        assert!(
            found("20 m", true)
                .iter()
                .any(|j| j.mode == DigitalMode::Ft8)
        );
    }

    #[test]
    fn ships_and_planes_once() {
        for (name, mode) in [
            ("AIS (barcos)", DigitalMode::Ais),
            ("ADS-B (aviones)", DigitalMode::Adsb),
        ] {
            let all = found(name, true);
            assert_eq!(all.iter().filter(|j| j.mode == mode).count(), 1, "{name}");
        }
    }

    #[test]
    fn utc_minutes() {
        assert_eq!(minute_of_day(0), 0);
        assert_eq!(minute_of_day(86_400_000 * 20_000 + 61 * 60_000 + 5), 61);
    }
}
