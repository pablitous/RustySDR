//! Decodificación en segundo plano: cuando nadie usa un receptor, recorre los perfiles elegidos en la
//! configuración, cada uno en su horario, y manda las estaciones al mapa. También atiende las tareas con
//! horario, que son las grabaciones: esas van antes que los perfiles, y graban aunque haya gente mientras el
//! perfil elegido llegue a su frecuencia.
//!
//! Las personas tienen prioridad: apenas alguien se conecta, el receptor vuelve al perfil de los
//! oyentes (lo hace [`crate::receiver`]) y acá se suelta todo hasta que se vayan.

use crate::ReceiverHandle;
use crate::aircraft::AircraftList;
use crate::bandplan;
use crate::decode::images::ImageStore;
use crate::decode::spots::SpotStore;
use crate::decode::wsjt::{self, Tools};
use crate::decode::{Context, DigitalMode, ListenMode};
use crate::dsp::{ClientDsp, DspOutput};
use crate::listener::params_for;
use crate::recordings::recorder::{FOLLOW, Recorder};
use crate::recordings::{Label, Store};
use crate::satellites::{Satellites, Track};
use rsdr_core::Hz;
use rsdr_core::config::{
    BackgroundSlot, Profile, ReceiverConfig, RecordingTask, Satellite, ServerConfig, USABLE,
};
use serde::Serialize;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{mpsc, oneshot, watch};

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
    pub aircraft: Arc<AircraftList>,
    pub spots: Arc<SpotStore>,
    pub recordings: Arc<Store>,
    pub satellites: Arc<Satellites>,
}

/// Los satélites que le tocan a este receptor.
#[derive(Clone, Default)]
pub struct Passes {
    pub list: Vec<Satellite>,
    pub force: bool,
}

/// Cuáles recibe cada uno: el primero que tenga un perfil para sus frecuencias.
pub fn share_out(satellites: &[Satellite], receivers: &[&ReceiverConfig]) -> Vec<Vec<Satellite>> {
    let mut all = vec![Vec::new(); receivers.len()];
    for s in satellites.iter().filter(|s| s.receive) {
        let best = |r: &ReceiverConfig| {
            let reached = |p: &Profile| s.downlinks.iter().filter(|d| p.reaches(d.freq)).count();
            r.profiles.iter().map(reached).max().unwrap_or(0)
        };
        let most = receivers.iter().map(|r| best(r)).max().unwrap_or(0);
        if most > 0
            && let Some(i) = receivers.iter().position(|r| best(r) == most)
        {
            all[i].push(s.clone());
        }
    }
    all
}

/// En qué anda cada tarea, en el orden de la configuración.
#[derive(Clone, Default)]
pub struct Tasks(Arc<Mutex<Vec<Task>>>);

#[derive(Clone)]
enum Task {
    /// No es la hora.
    Idle,
    /// El receptor está en un perfil que no llega.
    Waiting,
    /// Con lo que dice si está escribiendo.
    Running(Arc<AtomicBool>),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Now {
    Idle,
    Waiting,
    /// Espera que haya señal.
    Listening,
    Recording,
}

impl Tasks {
    pub fn now(&self) -> Vec<Now> {
        let list = self.0.lock().unwrap();
        list.iter()
            .map(|t| match t {
                Task::Idle => Now::Idle,
                Task::Waiting => Now::Waiting,
                Task::Running(w) if w.load(Ordering::Relaxed) => Now::Recording,
                Task::Running(_) => Now::Listening,
            })
            .collect()
    }
}

/// Una frecuencia para decodificar dentro del perfil.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Job {
    mode: DigitalMode,
    offset_hz: f64,
}

/// `None` si no hay nada para hacer en ese receptor.
pub fn start(
    cfg: &ReceiverConfig,
    server: &ServerConfig,
    passes: Passes,
    shared: Shared,
) -> Option<(Status, Tasks)> {
    let decodes = cfg.background.enabled && !cfg.background.slots.is_empty();
    if !decodes && passes.list.is_empty() && !cfg.recordings.iter().any(|t| t.enabled) {
        return None;
    }
    let region = server
        .location
        .as_ref()
        .map_or(0, |l| bandplan::itu_region(l.lat, l.lon));
    let marks = bandplan::load(region).marks;
    let (tx, status) = watch::channel(None);
    let tasks = Tasks::default();
    tokio::spawn(run(cfg.clone(), passes, marks, shared, tx, tasks.clone()));
    Some((status, tasks))
}

/// A qué perfil ir cuando no hay nadie, y si hay que ir igual aunque haya gente.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Plan {
    profile: Option<usize>,
    reserve: bool,
}

/// Una frecuencia que alguna tarea necesita.
#[derive(Clone, Copy, Debug)]
struct Want {
    freq: Hz,
    weight: u64,
}

/// Desde acá, no espera a que se vayan.
const FORCED: u64 = 1_000_000_000;

impl Want {
    fn new(freq: Hz, weight: u64, force: bool) -> Self {
        let weight = weight + if force { FORCED } else { 0 };
        Self { freq, weight }
    }

    fn recording(t: &RecordingTask) -> Self {
        Self::new(t.freq, if t.always() { 1 } else { 100 }, t.force)
    }

    /// Los pases duran poco y no se repiten: van antes que las grabaciones. Entre dos, el más alto.
    fn pass(freq: Hz, elevation: f64, force: bool) -> Self {
        Self::new(freq, 1_000_000 + (elevation * 1000.0) as u64, force)
    }
}

/// El perfil que más tareas atiende. Las que no esperan van antes, y después las que tienen horario,
/// porque las otras graban el resto del día. A igual cantidad, el del segundo plano (así se hacen las dos
/// cosas) o el que ya estaba.
fn plan(profiles: &[Profile], wants: &[Want], slot: Option<usize>, before: Option<usize>) -> Plan {
    let score = |p: &Profile| -> u64 {
        let here = wants.iter().filter(|w| p.reaches(w.freq));
        here.map(|w| w.weight).sum()
    };
    let best = profiles.iter().map(&score).max().unwrap_or(0);
    if best == 0 {
        return Plan {
            profile: slot,
            reserve: false,
        };
    }
    let good = |i: &usize| profiles.get(*i).is_some_and(|p| score(p) == best);
    Plan {
        profile: slot
            .filter(good)
            .or(before.filter(good))
            .or((0..profiles.len()).find(good)),
        reserve: best >= FORCED,
    }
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
    cfg: ReceiverConfig,
    passes: Passes,
    marks: Vec<bandplan::Mark>,
    shared: Shared,
    status: watch::Sender<Option<Working>>,
    tasks: Tasks,
) {
    let rx = shared.rx.clone();
    let mut state = rx.state();
    let mut asked = Plan::default();
    // Lo que se está decodificando: soltarlo lo detiene.
    let mut running: Option<(&BackgroundSlot, Vec<oneshot::Sender<()>>)> = None;
    // Cada grabación, con la frecuencia central con la que empezó.
    let mut recorders: BTreeMap<usize, (u64, Recorder)> = BTreeMap::new();
    // Lo que se recibe de cada satélite, por su número y el de la frecuencia.
    let mut received: BTreeMap<(u32, usize), (u64, Reception)> = BTreeMap::new();
    loop {
        let now = wsjt::now_ms();
        let slot = cfg.background.at(minute_of_day(now));
        let index = slot.and_then(|s| rx.profiles.iter().position(|p| p.name == s.profile));
        let active = cfg.recordings.iter().filter(|t| t.active(now));
        let mut wants: Vec<Want> = active.map(Want::recording).collect();
        let overhead: Vec<(&Satellite, f64)> = if passes.list.is_empty() {
            Vec::new()
        } else {
            let up = shared.satellites.overhead(now);
            let mine = |(n, e): (u32, f64)| Some((passes.list.iter().find(|s| s.norad == n)?, e));
            up.into_iter().filter_map(mine).collect()
        };
        for (s, elevation) in &overhead {
            let want = |freq| Want::pass(freq, *elevation, passes.force);
            wants.extend(s.downlinks.iter().map(|d| want(d.freq)));
        }
        let next = plan(&rx.profiles, &wants, index, asked.profile);
        if next != asked {
            asked = next;
            rx.set_background(next.profile);
            rx.reserve(next.profile.filter(|_| next.reserve));
        }
        // Se decodifica cuando el receptor ya está en ese perfil.
        let ready = {
            let s = state.borrow_and_update();
            let here = (s.center_hz, &rx.profiles[s.profile]);
            record(&cfg.recordings, now, here, &shared, &mut recorders, &tasks);
            receive(&passes.list, &overhead, here, &shared, &mut received);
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
                        tokio::spawn(decode(shared.clone(), job, None, stopped));
                        stop
                    })
                    .collect();
                running = Some((slot, stops));
            } else {
                status.send_replace(None);
            }
        }
        let mut wait = 60_000 - now.rem_euclid(60_000);
        if !passes.list.is_empty()
            && let Some(t) = shared.satellites.next_change(now)
        {
            wait = wait.min(t - now);
        }
        let next = Duration::from_millis(wait.max(0) as u64 + 50);
        tokio::select! {
            changed = state.changed() => {
                // El receptor se cerró: hay una configuración nueva.
                if changed.is_err() {
                    status.send_replace(None);
                    return;
                }
            }
            _ = tokio::time::sleep(next) => {}
        }
    }
}

/// Empieza y termina las grabaciones según la hora y el perfil en el que está el receptor.
fn record(
    all: &[RecordingTask],
    now: i64,
    (center, profile): (u64, &Profile),
    shared: &Shared,
    recorders: &mut BTreeMap<usize, (u64, Recorder)>,
    tasks: &Tasks,
) {
    let mut states = Vec::with_capacity(all.len());
    for (i, t) in all.iter().enumerate() {
        let active = t.active(now);
        let reaches = profile.reaches(t.freq);
        recorders.retain(|j, (c, _)| *j != i || (active && reaches && *c == center));
        states.push(if !active {
            Task::Idle
        } else if !reaches {
            Task::Waiting
        } else {
            let (_, r) = recorders.entry(i).or_insert_with(|| {
                let mode = t
                    .mode
                    .parse()
                    .unwrap_or(ListenMode::analog(rsdr_dsp::Mode::Nfm));
                let label = Label {
                    freq: t.freq.0,
                    mode: mode.name(),
                    name: t.name.clone(),
                };
                tracing::info!(
                    "receptor {}: grabando {:?} en {}",
                    shared.rx.id,
                    t.name,
                    t.freq
                );
                let r = Recorder::start(
                    &shared.rx,
                    &shared.recordings,
                    label,
                    mode,
                    t.on_signal,
                    None,
                );
                (center, r)
            });
            Task::Running(r.writing())
        });
    }
    *tasks.0.lock().unwrap() = states;
}

/// Lo que se hace con una frecuencia de un satélite. Al soltarlo, termina.
enum Reception {
    Decode {
        _stop: oneshot::Sender<()>,
    },
    /// Los modos que se escuchan se graban.
    Record {
        _recorder: Recorder,
    },
}

fn receive(
    mine: &[Satellite],
    overhead: &[(&Satellite, f64)],
    (center, profile): (u64, &Profile),
    shared: &Shared,
    received: &mut BTreeMap<(u32, usize), (u64, Reception)>,
) {
    for s in mine {
        let up = overhead.iter().any(|(o, _)| o.norad == s.norad);
        for (i, d) in s.downlinks.iter().enumerate() {
            let key = (s.norad, i);
            if !up || !profile.reaches(d.freq) {
                received.remove(&key);
                continue;
            }
            if received.get(&key).is_some_and(|(c, _)| *c == center) {
                continue;
            }
            let Ok(mode) = d.mode.parse::<ListenMode>() else {
                continue;
            };
            tracing::info!(
                "receptor {}: pasa {}, {} en {}",
                shared.rx.id,
                s.name,
                d.mode,
                d.freq
            );
            let track = shared.satellites.track(s.norad, d.freq);
            let reception = match mode.digital {
                Some(digital) => {
                    let (stop, stopped) = oneshot::channel();
                    let job = Job {
                        mode: digital,
                        offset_hz: d.freq.0 as f64 - center as f64,
                    };
                    tokio::spawn(decode(shared.clone(), job, track, stopped));
                    Reception::Decode { _stop: stop }
                }
                None => {
                    let label = Label {
                        freq: d.freq.0,
                        mode: mode.name(),
                        name: s.name.clone(),
                    };
                    let (rx, store) = (&shared.rx, &shared.recordings);
                    let recorder = Recorder::start(rx, store, label, mode, true, track);
                    Reception::Record {
                        _recorder: recorder,
                    }
                }
            };
            received.insert(key, (center, reception));
        }
        let on = received.keys().any(|(n, _)| *n == s.norad);
        shared.satellites.set_receiving(s.norad, on);
    }
}

/// Un modo en una frecuencia, hasta que se suelta el otro extremo de `stopped`.
async fn decode(
    shared: Shared,
    job: Job,
    track: Option<Track>,
    mut stopped: oneshot::Receiver<()>,
) {
    let Shared {
        rx,
        tools,
        images,
        aircraft,
        spots,
        ..
    } = shared;
    let (tx, mut out) = mpsc::channel(64);
    let ctx = Context {
        rx: rx.clone(),
        tools,
        images,
        aircraft,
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
    let mut params = params_for(ListenMode {
        demod: job.mode.underlying(),
        digital: Some(job.mode),
    });
    // Los que leen el IQ siguen a la señal ellos mismos.
    let track = track.filter(|_| decoder.needs_audio());
    let shift = || track.as_ref().map_or(0.0, Track::shift);
    params.offset_hz = job.offset_hz + shift();
    let dsp = decoder
        .needs_audio()
        .then(|| ClientDsp::spawn(&rx, params.clone(), tx.clone()));
    let mut follow = tokio::time::interval(FOLLOW);
    drop(tx);
    let dial = (rx.state().borrow().center_hz as f64 + job.offset_hz).max(0.0) as u64;
    let id = rx.id.clone();
    drop(rx);
    loop {
        tokio::select! {
            biased;
            _ = &mut stopped => break,
            _ = follow.tick(), if track.is_some() => {
                params.offset_hz = job.offset_hz + shift();
                if let Some(d) = &dsp {
                    d.update(params.clone());
                }
            }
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
    fn recordings_choose_the_profile() {
        let profiles = rsdr_core::config::default_profiles();
        let at = |name: &str| profiles.iter().position(|p| p.name == name);
        let task = |freq: u64, from: &str, force: bool| RecordingTask {
            name: "x".into(),
            enabled: true,
            freq: rsdr_core::Hz(freq),
            mode: "nfm".into(),
            from: from.into(),
            to: "00:00".into(),
            days: Vec::new(),
            date: None,
            on_signal: true,
            force,
        };
        let go = |tasks: &[RecordingTask], slot, before| {
            let wants: Vec<Want> = tasks.iter().map(Want::recording).collect();
            plan(&profiles, &wants, slot, before)
        };
        let ais = at("AIS (barcos)");
        // Sin tareas, lo de siempre.
        assert_eq!(go(&[], ais, None).profile, ais);
        let marine = task(161_800_000, "00:00", false);
        let fm = task(98_500_000, "20:00", false);
        // El canal marino entra en el perfil de AIS: se hacen las dos cosas.
        assert_eq!(go(std::slice::from_ref(&marine), ais, None).profile, ais);
        // La que tiene horario le gana a la que está siempre.
        let p = go(&[marine.clone(), fm.clone()], ais, None);
        assert_eq!((p.profile, p.reserve), (at("FM comercial"), false));
        // La que no espera le gana a las dos.
        let p = go(
            &[fm.clone(), task(161_800_000, "00:00", true), fm],
            None,
            ais,
        );
        assert_eq!((p.profile, p.reserve), (ais, true));
        // Con un perfil que no existe, no se mueve.
        assert_eq!(
            go(&[task(5_000_000_000, "20:00", false)], None, ais).profile,
            None
        );
    }

    #[test]
    fn a_pass_goes_before_everything() {
        let profiles = rsdr_core::config::default_profiles();
        let at = |name: &str| profiles.iter().position(|p| p.name == name);
        let meteor = Want::pass(Hz(137_900_000), 40.0, false);
        let iss = Want::pass(Hz(145_800_000), 60.0, false);
        let recording = Want::new(Hz(98_500_000), 100, false);
        let go = |wants: &[Want]| plan(&profiles, wants, None, None).profile;
        assert_eq!(go(&[recording, meteor]), at("Satélites Meteor"));
        // Dos a la vez: el que pasa más alto.
        let p = go(&[meteor, iss]).unwrap();
        assert!(profiles[p].reaches(iss.freq), "{:?}", profiles[p].name);
        // Una grabación que no espera le gana a un pase que sí.
        let forced = Want::new(Hz(98_500_000), 100, true);
        assert_eq!(go(&[meteor, forced]), at("FM comercial"));
    }

    #[test]
    fn each_satellite_goes_to_a_receiver_that_reaches_it() {
        let config = rsdr_core::Config::from_toml_str(
            "[[receiver]]\nid = \"hf\"\n[[receiver.profile]]\nname = \"40 m\"\ncenter = \"7.1 MHz\"\n\
             [[receiver]]\nid = \"vhf\"\n",
        )
        .unwrap();
        let receivers: Vec<_> = config.receivers.iter().collect();
        let all = share_out(&config.satellites.list, &receivers);
        assert!(all[0].is_empty());
        assert_eq!(all[1].len(), 3);
    }

    #[test]
    fn utc_minutes() {
        assert_eq!(minute_of_day(0), 0);
        assert_eq!(minute_of_day(86_400_000 * 20_000 + 61 * 60_000 + 5), 61);
    }
}
