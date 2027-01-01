//! Quién está conectado, direcciones bloqueadas y chat.
//!
//! La lista de bloqueados se guarda en `bans.json`, junto a `config.toml`. El chat y los conectados
//! solo están en memoria.

use rsdr_core::config::{AccessConfig, ProfileChange};
use rsdr_core::protocol::{ChatLine, Tuned};
use rsdr_core::{Text, text};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, VecDeque};
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::{broadcast, watch};

/// Mensajes del chat que ve quien entra.
const CHAT_HISTORY: usize = 50;
const CHAT_MAX_CHARS: usize = 400;
const NAME_MAX_CHARS: usize = 24;
/// Cuántos mensajes seguidos se aceptan de una dirección, y cada cuánto se recupera uno.
const CHAT_BURST: f64 = 5.0;
const CHAT_EVERY: f64 = 2.0;

/// Una dirección o una red (`192.168.1.0/24`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Net {
    ip: IpAddr,
    prefix: u8,
}

impl Net {
    pub fn contains(&self, ip: IpAddr) -> bool {
        let same = |a: &[u8], b: &[u8]| {
            let whole = usize::from(self.prefix / 8);
            let rest = self.prefix % 8;
            a[..whole] == b[..whole] && (rest == 0 || (a[whole] ^ b[whole]) >> (8 - rest) == 0)
        };
        match (self.ip, ip.to_canonical()) {
            (IpAddr::V4(a), IpAddr::V4(b)) => same(&a.octets(), &b.octets()),
            (IpAddr::V6(a), IpAddr::V6(b)) => same(&a.octets(), &b.octets()),
            _ => false,
        }
    }
}

impl FromStr for Net {
    type Err = ();
    fn from_str(s: &str) -> Result<Self, ()> {
        let (ip, prefix) = match s.trim().split_once('/') {
            Some((ip, p)) => (ip, Some(p.parse::<u8>().map_err(|_| ())?)),
            None => (s.trim(), None),
        };
        let ip = ip.parse::<IpAddr>().map_err(|_| ())?.to_canonical();
        let max = if ip.is_ipv4() { 32 } else { 128 };
        let prefix = prefix.unwrap_or(max);
        // Con menos de 8 bits se bloquearía medio mundo por un error de tipeo.
        (8..=max)
            .contains(&prefix)
            .then_some(Self { ip, prefix })
            .ok_or(())
    }
}

impl std::fmt::Display for Net {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let max = if self.ip.is_ipv4() { 32 } else { 128 };
        if self.prefix == max {
            write!(f, "{}", self.ip)
        } else {
            write!(f, "{}/{}", self.ip, self.prefix)
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Ban {
    /// Dirección o red.
    pub net: String,
    #[serde(default)]
    pub note: String,
    /// Cuándo se bloqueó y hasta cuándo (ms desde 1970; sin final, para siempre).
    pub since: i64,
    #[serde(default)]
    pub until: Option<i64>,
}

/// Por qué el servidor cierra una conexión. El navegador no vuelve a conectarse solo.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bye {
    Kicked,
    Banned,
    Full,
    TooMany,
    TimeUp,
    Idle,
    /// Fuera del horario de visitas.
    Closed,
}

/// Lo que le pasa a una conexión.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Notice {
    /// Hay que cerrarla.
    Bye(Bye),
    /// Se va a cerrar por inactividad en estos segundos.
    Idle(u32),
    /// Termina el horario de visitas en estos segundos.
    Closing(u32),
}

impl Bye {
    pub fn text(self) -> Text {
        match self {
            Bye::Kicked => text!(
                "El administrador cerró tu conexión.",
                "The administrator closed your connection."
            ),
            Bye::Banned => text!(
                "Tu dirección está bloqueada en este receptor.",
                "Your address is blocked on this receiver."
            ),
            Bye::Full => text!(
                "El receptor está completo. Probá de nuevo en un rato.",
                "The receiver is full. Try again in a while."
            ),
            Bye::TooMany => text!(
                "Ya hay demasiadas conexiones desde tu dirección. Cerrá alguna y volvé a entrar.",
                "There are too many connections from your address. Close one and come back."
            ),
            Bye::TimeUp => text!(
                "Se terminó el tiempo de esta sesión.",
                "The time for this session is over."
            ),
            Bye::Idle => text!(
                "La sesión se cerró por inactividad.",
                "The session was closed due to inactivity."
            ),
            Bye::Closed => text!(
                "Este receptor recibe visitas en otro horario.",
                "This receiver is open to visitors at other times."
            ),
        }
    }
}

/// Lo que ve el administrador de cada conexión.
#[derive(Clone, Debug, Serialize)]
pub struct ClientInfo {
    pub id: u64,
    pub ip: IpAddr,
    /// Cuándo entró (ms desde 1970).
    pub since: i64,
    /// Usuario con sesión iniciada.
    pub user: Option<String>,
    /// Nombre que usó en el chat.
    pub name: Option<String>,
    pub receiver: String,
    /// Identificador de ese receptor (`receiver` es el nombre).
    #[serde(skip)]
    pub receiver_id: String,
    pub freq: u64,
    pub mode: String,
    pub audio: bool,
    /// Está oyendo o decodificando, y no solo con la página abierta.
    #[serde(skip)]
    pub listening: bool,
}

struct Entry {
    info: ClientInfo,
    bye: watch::Sender<Option<Bye>>,
}

/// Mensajes que le quedan a una dirección, y cuándo se contó.
type Allowance = (f64, Instant);

pub struct Clients {
    path: Option<PathBuf>,
    next: AtomicU64,
    entries: Mutex<BTreeMap<u64, Entry>>,
    bans: Mutex<Vec<Ban>>,
    chat: Mutex<VecDeque<ChatLine>>,
    chat_events: broadcast::Sender<ChatLine>,
    /// Avisa que alguien sintonizó otra cosa, entró o se fue.
    moves: watch::Sender<()>,
    allowance: Mutex<BTreeMap<IpAddr, Allowance>>,
    /// Intentos de la contraseña para escuchar.
    attempts: Mutex<BTreeMap<IpAddr, Allowance>>,
}

/// Una conexión registrada: al soltarla, sale de la lista.
pub struct Seat {
    clients: Arc<Clients>,
    pub id: u64,
    pub ip: IpAddr,
    pub user: Option<String>,
    bye: watch::Receiver<Option<Bye>>,
    deadline: Option<tokio::time::Instant>,
    idle: Option<Idle>,
    /// Cuándo termina el horario de visitas, y si ya se avisó.
    closing: Option<(tokio::time::Instant, bool)>,
}

/// Con cuánto se avisa que termina el horario de visitas.
const CLOSING_NOTICE: Duration = Duration::from_secs(5 * 60);

/// Cuánto hace que no toca nada.
struct Idle {
    limit: Duration,
    since: tokio::time::Instant,
    warned: bool,
}

impl Idle {
    /// Con cuánto se avisa antes de cerrar.
    fn margin(&self) -> Duration {
        Duration::from_secs(60).min(self.limit / 2)
    }
}

impl Clients {
    pub fn path_for(config_path: &Path) -> PathBuf {
        config_path.with_file_name("bans.json")
    }

    pub fn open(path: Option<PathBuf>) -> Self {
        let bans = path
            .as_ref()
            .and_then(|p| std::fs::read_to_string(p).ok().map(|s| (p, s)))
            .and_then(|(p, s)| {
                serde_json::from_str(&s)
                    .map_err(|e| tracing::error!("no se pudo leer {}: {e}", p.display()))
                    .ok()
            })
            .unwrap_or_default();
        Self {
            path,
            next: AtomicU64::new(1),
            entries: Default::default(),
            bans: Mutex::new(bans),
            chat: Default::default(),
            chat_events: broadcast::channel(64).0,
            moves: watch::channel(()).0,
            allowance: Default::default(),
            attempts: Default::default(),
        }
    }

    /// Anota una conexión nueva, o dice por qué no puede entrar. Quien inició sesión no tiene
    /// límites, para que siempre pueda administrar.
    pub fn enter(
        self: &Arc<Self>,
        ip: IpAddr,
        user: Option<String>,
        limits: &AccessConfig,
    ) -> Result<Seat, Bye> {
        if self.banned(ip) {
            return Err(Bye::Banned);
        }
        let now = crate::decode::wsjt::now_ms();
        if user.is_none() && !limits.open_at(now) {
            return Err(Bye::Closed);
        }
        let mut entries = self.entries.lock().unwrap();
        if user.is_none() {
            let guests = || entries.values().filter(|e| e.info.user.is_none());
            if limits.max_clients > 0 && guests().count() >= limits.max_clients as usize {
                return Err(Bye::Full);
            }
            let same = guests().filter(|e| e.info.ip == ip).count();
            if limits.max_per_ip > 0 && same >= limits.max_per_ip as usize {
                return Err(Bye::TooMany);
            }
        }
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (tx, bye) = watch::channel(None);
        entries.insert(
            id,
            Entry {
                info: ClientInfo {
                    id,
                    ip,
                    since: crate::decode::wsjt::now_ms(),
                    user: user.clone(),
                    name: None,
                    receiver: String::new(),
                    receiver_id: String::new(),
                    freq: 0,
                    mode: String::new(),
                    audio: false,
                    listening: false,
                },
                bye: tx,
            },
        );
        let minutes = u64::from(limits.session_minutes);
        Ok(Seat {
            clients: self.clone(),
            id,
            ip,
            bye,
            deadline: (minutes > 0 && user.is_none())
                .then(|| tokio::time::Instant::now() + Duration::from_secs(minutes * 60)),
            idle: (limits.idle_minutes > 0 && user.is_none() && !ip.is_loopback()).then(|| Idle {
                limit: Duration::from_secs(u64::from(limits.idle_minutes) * 60),
                since: tokio::time::Instant::now(),
                warned: false,
            }),
            closing: limits.closes_in(now).filter(|_| user.is_none()).map(|ms| {
                (
                    tokio::time::Instant::now() + Duration::from_millis(ms as u64),
                    false,
                )
            }),
            user,
        })
    }

    pub fn list(&self) -> Vec<ClientInfo> {
        let entries = self.entries.lock().unwrap();
        entries.values().map(|e| e.info.clone()).collect()
    }

    /// Cambia cada vez que alguien sintoniza otra cosa, entra o se va.
    pub fn moves(&self) -> watch::Receiver<()> {
        self.moves.subscribe()
    }

    /// Cierra una conexión. `false` si ya no estaba.
    pub fn kick(&self, id: u64) -> bool {
        let entries = self.entries.lock().unwrap();
        entries
            .get(&id)
            .map(|e| e.bye.send_replace(Some(Bye::Kicked)))
            .is_some()
    }

    // --- Bloqueados ---

    pub fn banned(&self, ip: IpAddr) -> bool {
        // Desde la misma máquina siempre se puede entrar a corregir un error.
        if ip.is_loopback() {
            return false;
        }
        let now = crate::decode::wsjt::now_ms();
        self.bans.lock().unwrap().iter().any(|b| {
            b.until.is_none_or(|u| u > now) && b.net.parse::<Net>().is_ok_and(|n| n.contains(ip))
        })
    }

    pub fn bans(&self) -> Vec<Ban> {
        let now = crate::decode::wsjt::now_ms();
        let mut bans = self.bans.lock().unwrap();
        bans.retain(|b| b.until.is_none_or(|u| u > now));
        bans.clone()
    }

    pub fn ban(&self, net: Net, note: &str, hours: Option<u32>) -> std::io::Result<()> {
        let now = crate::decode::wsjt::now_ms();
        let name = net.to_string();
        {
            let mut bans = self.bans.lock().unwrap();
            bans.retain(|b| b.net != name);
            bans.push(Ban {
                net: name,
                note: note.trim().chars().take(200).collect(),
                since: now,
                until: hours.map(|h| now + i64::from(h) * 3_600_000),
            });
        }
        for e in self.entries.lock().unwrap().values() {
            if net.contains(e.info.ip) && !e.info.ip.is_loopback() {
                e.bye.send_replace(Some(Bye::Banned));
            }
        }
        self.save()
    }

    /// Reemplaza la lista, al restaurar una copia de seguridad.
    pub fn replace_bans(&self, bans: Vec<Ban>) -> std::io::Result<()> {
        *self.bans.lock().unwrap() = bans;
        self.save()
    }

    pub fn unban(&self, net: &str) -> std::io::Result<()> {
        self.bans.lock().unwrap().retain(|b| b.net != net);
        self.save()
    }

    fn save(&self) -> std::io::Result<()> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        let json = serde_json::to_string_pretty(&self.bans()).expect("serializable");
        crate::auth::write_private(path, json.as_bytes())
    }

    // --- Chat ---

    pub fn chat_history(&self) -> Vec<ChatLine> {
        self.chat.lock().unwrap().iter().cloned().collect()
    }

    pub fn chat_events(&self) -> broadcast::Receiver<ChatLine> {
        self.chat_events.subscribe()
    }

    pub fn clear_chat(&self) {
        self.chat.lock().unwrap().clear();
    }

    fn post(&self, line: ChatLine) {
        let mut chat = self.chat.lock().unwrap();
        if chat.len() >= CHAT_HISTORY {
            chat.pop_front();
        }
        chat.push_back(line.clone());
        let _ = self.chat_events.send(line);
    }

    /// Un aviso de la administración para todos.
    pub fn announce(&self, user: &str, text: &str) -> bool {
        let Some(text) = clean(text, CHAT_MAX_CHARS) else {
            return false;
        };
        self.post(ChatLine {
            time: crate::decode::wsjt::now_ms(),
            name: user.into(),
            text,
            verified: true,
            notice: true,
        });
        true
    }

    /// Si esa dirección puede mandar otro mensaje ahora.
    fn may_write(&self, ip: IpAddr) -> bool {
        take(&self.allowance, ip)
    }

    /// Si desde esa dirección se puede probar otra contraseña ahora.
    pub fn may_try(&self, ip: IpAddr) -> bool {
        take(&self.attempts, ip)
    }
}

/// Cinco seguidos, y después uno cada dos segundos.
fn take(allowance: &Mutex<BTreeMap<IpAddr, Allowance>>, ip: IpAddr) -> bool {
    let mut all = allowance.lock().unwrap();
    let now = Instant::now();
    all.retain(|_, (_, at)| now.duration_since(*at) < Duration::from_secs(60));
    let (left, at) = all.entry(ip).or_insert((CHAT_BURST, now));
    *left = (*left + now.duration_since(*at).as_secs_f64() / CHAT_EVERY).min(CHAT_BURST);
    *at = now;
    let ok = *left >= 1.0;
    if ok {
        *left -= 1.0;
    }
    ok
}

/// Texto en un solo renglón, sin caracteres de control ni los que cambian el sentido de la
/// escritura. `None` si no queda nada.
fn clean(s: &str, max: usize) -> Option<String> {
    let hidden = |c: char| {
        c.is_control()
            || matches!(c, '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{FEFF}')
    };
    let s: String = s
        .chars()
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        .filter(|c| !hidden(*c))
        .collect();
    let s: String = s.trim().chars().take(max).collect();
    (!s.is_empty()).then_some(s)
}

impl Seat {
    pub fn update(&self, f: impl FnOnce(&mut ClientInfo)) {
        if let Some(e) = self.clients.entries.lock().unwrap().get_mut(&self.id) {
            f(&mut e.info);
        }
        self.clients.moves.send_replace(());
    }

    /// Si puede poner ese perfil, o por qué no. Pasarse a un receptor que ya está en ese perfil no
    /// le cambia nada a nadie.
    pub fn may_select(
        &self,
        who: ProfileChange,
        rx: &crate::ReceiverHandle,
        profile: usize,
    ) -> Result<(), Text> {
        let (same, reserved) = {
            let s = rx.state();
            let s = s.borrow();
            (s.profile == profile && !s.background, s.reserved)
        };
        if same {
            return Ok(());
        }
        if reserved {
            return Err(text!(
                "El receptor está ocupado con una tarea programada: cuando termine se va a poder cambiar de perfil.",
                "The receiver is busy with a scheduled task: you will be able to change the profile when it ends."
            ));
        }
        if self.user.is_some() {
            return Ok(());
        }
        match who {
            ProfileChange::Everyone => Ok(()),
            ProfileChange::Users => Err(text!(
                "En este receptor solo cambia de perfil quien inició sesión.",
                "On this receiver only signed-in users can change the profile."
            )),
            ProfileChange::Alone => match self.others(&rx.id) {
                0 => Ok(()),
                1 => Err(text!(
                    "Hay otra persona escuchando: podés cambiar de perfil cuando se vaya.",
                    "Someone else is listening: you can change the profile once they leave."
                )),
                n => Err(text!(
                    "Hay otras {n} personas escuchando: podés cambiar de perfil cuando se vayan.",
                    "{n} other people are listening: you can change the profile once they leave."
                )),
            },
        }
    }

    /// Cuántos más hay en ese receptor. Quien está entrando todavía no tiene uno.
    fn others(&self, receiver: &str) -> usize {
        let entries = self.clients.entries.lock().unwrap();
        entries
            .values()
            .filter(|e| e.info.id != self.id)
            .filter(|e| e.info.receiver_id == receiver || e.info.receiver_id.is_empty())
            .count()
    }

    /// Qué escuchan los demás en el mismo receptor, por frecuencia. No dice quiénes son.
    pub fn tuned_others(&self) -> Vec<Tuned> {
        let entries = self.clients.entries.lock().unwrap();
        let Some(me) = entries.get(&self.id) else {
            return Vec::new();
        };
        let mut tuned = BTreeMap::<(u64, &str), usize>::new();
        for e in entries.values().map(|e| &e.info) {
            if e.id != self.id && e.listening && e.receiver_id == me.info.receiver_id {
                *tuned.entry((e.freq, &e.mode)).or_default() += 1;
            }
        }
        tuned
            .into_iter()
            .map(|((freq, mode), count)| Tuned {
                freq,
                mode: mode.into(),
                count,
            })
            .collect()
    }

    /// Tocó algo: vuelve a contar desde cero.
    pub fn active(&mut self) {
        if let Some(i) = &mut self.idle {
            i.since = tokio::time::Instant::now();
            i.warned = false;
        }
    }

    /// Espera hasta que haya que cerrar la conexión, o avisar que se va a cerrar.
    pub async fn notice(&mut self) -> Notice {
        let idle = self.idle.as_ref().map(|i| {
            let end = i.since + i.limit;
            if i.warned { end } else { end - i.margin() }
        });
        let closing = self.closing.map(|(at, warned)| {
            if warned {
                at
            } else {
                at - CLOSING_NOTICE.min(at - tokio::time::Instant::now())
            }
        });
        let idle = wait(idle);
        let closing = wait(closing);
        let time_up = wait(self.deadline);
        tokio::select! {
            _ = time_up => Notice::Bye(Bye::TimeUp),
            b = self.bye.wait_for(|b| b.is_some()) => {
                Notice::Bye(b.ok().and_then(|b| *b).unwrap_or(Bye::Kicked))
            }
            _ = idle => match &mut self.idle {
                Some(i) if !i.warned => {
                    i.warned = true;
                    Notice::Idle(i.margin().as_secs() as u32)
                }
                _ => Notice::Bye(Bye::Idle),
            },
            _ = closing => match &mut self.closing {
                Some((at, warned)) if !*warned => {
                    *warned = true;
                    Notice::Closing(at.duration_since(tokio::time::Instant::now()).as_secs() as u32)
                }
                _ => Notice::Bye(Bye::Closed),
            }
        }
    }

    /// Manda un mensaje al chat, o dice por qué no.
    pub fn say(&self, name: &str, text: &str) -> Result<(), Text> {
        let Some(text) = clean(text, CHAT_MAX_CHARS) else {
            return Ok(());
        };
        let name = match &self.user {
            // Con sesión iniciada va el usuario: nadie más puede llevar la marca de verificado.
            Some(u) => u.clone(),
            None => clean(name, NAME_MAX_CHARS).unwrap_or_else(|| format!("#{}", self.id)),
        };
        if !self.clients.may_write(self.ip) {
            return Err(text!(
                "Estás escribiendo muy rápido. Esperá unos segundos.",
                "You are writing too fast. Wait a few seconds."
            ));
        }
        self.update(|i| i.name = Some(name.clone()));
        self.clients.post(ChatLine {
            time: crate::decode::wsjt::now_ms(),
            name,
            text,
            verified: self.user.is_some(),
            notice: false,
        });
        Ok(())
    }
}

async fn wait(until: Option<tokio::time::Instant>) {
    match until {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending().await,
    }
}

/// Quién abre una conexión.
pub struct Visitor {
    pub ip: IpAddr,
    /// Usuario, si inició sesión.
    pub user: Option<String>,
    /// Tiene sesión, puso la contraseña para escuchar, o no hace falta.
    pub allowed: bool,
}

impl Visitor {
    pub fn new(app: &crate::AppState, peer: SocketAddr, headers: &axum::http::HeaderMap) -> Self {
        Self {
            ip: client_ip(peer, headers, app.live().config.access.trust_proxy),
            user: crate::admin::session_token(headers).and_then(|t| app.sessions.user(&t)),
            allowed: crate::admin::may_listen(app, headers),
        }
    }
}

impl Drop for Seat {
    fn drop(&mut self) {
        self.clients.entries.lock().unwrap().remove(&self.id);
        self.clients.moves.send_replace(());
    }
}

/// Dirección real de quien se conecta. Detrás de un proxy inverso es la última de
/// `X-Forwarded-For`, que es la que agrega el proxy; las anteriores las puede inventar el visitante.
pub fn client_ip(peer: SocketAddr, headers: &axum::http::HeaderMap, trust_proxy: bool) -> IpAddr {
    let forwarded = || {
        let all = headers.get_all("x-forwarded-for");
        let last = all.iter().next_back()?.to_str().ok()?;
        let last = last.rsplit(',').next()?.trim();
        last.parse::<IpAddr>()
            .or_else(|_| last.parse::<SocketAddr>().map(|a| a.ip()))
            .ok()
    };
    trust_proxy
        .then(forwarded)
        .flatten()
        .unwrap_or(peer.ip())
        .to_canonical()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    fn clients() -> Arc<Clients> {
        Arc::new(Clients::open(None))
    }

    #[test]
    fn networks() {
        let has = |net: &str, a: &str| net.parse::<Net>().unwrap().contains(ip(a));
        assert!(has("10.1.2.3", "10.1.2.3") && !has("10.1.2.3", "10.1.2.4"));
        assert!(has("192.168.4.0/22", "192.168.7.255") && !has("192.168.4.0/22", "192.168.8.0"));
        assert!(has("2001:db8::/32", "2001:db8:1::5") && !has("2001:db8::/32", "2001:db9::"));
        // Una IPv4 que llega por un socket IPv6 es la misma.
        assert!(has("10.1.2.3", "::ffff:10.1.2.3"));
        for bad in ["", "hola", "10.0.0.0/33", "0.0.0.0/0", "10.0.0.1/x"] {
            assert!(bad.parse::<Net>().is_err(), "{bad}");
        }
        assert_eq!(
            "10.0.0.0/8".parse::<Net>().unwrap().to_string(),
            "10.0.0.0/8"
        );
    }

    #[tokio::test]
    async fn limits_do_not_apply_to_admins() {
        let c = clients();
        let limits = AccessConfig {
            max_clients: 2,
            max_per_ip: 1,
            ..Default::default()
        };
        let a = c.enter(ip("10.0.0.1"), None, &limits).ok().unwrap();
        assert_eq!(
            c.enter(ip("10.0.0.1"), None, &limits).err(),
            Some(Bye::TooMany)
        );
        let _b = c.enter(ip("10.0.0.2"), None, &limits).ok().unwrap();
        assert_eq!(
            c.enter(ip("10.0.0.3"), None, &limits).err(),
            Some(Bye::Full)
        );
        assert!(c.enter(ip("10.0.0.3"), Some("yo".into()), &limits).is_ok());
        drop(a);
        assert!(c.enter(ip("10.0.0.3"), None, &limits).is_ok());
    }

    #[tokio::test(start_paused = true)]
    async fn kick_ban_and_time() {
        let c = clients();
        let free = AccessConfig::default();
        let mut a = c.enter(ip("10.0.0.1"), None, &free).ok().unwrap();
        assert!(c.kick(a.id) && !c.kick(999));
        assert_eq!(a.notice().await, Notice::Bye(Bye::Kicked));

        let mut b = c.enter(ip("10.0.0.2"), None, &free).ok().unwrap();
        c.ban("10.0.0.0/24".parse().unwrap(), "", None).unwrap();
        assert_eq!(b.notice().await, Notice::Bye(Bye::Banned));
        assert_eq!(
            c.enter(ip("10.0.0.9"), None, &free).err(),
            Some(Bye::Banned)
        );
        c.unban("10.0.0.0/24").unwrap();
        assert!(!c.banned(ip("10.0.0.9")));
        c.ban("127.0.0.0/8".parse().unwrap(), "", None).unwrap();
        assert!(
            !c.banned(ip("127.0.0.1")),
            "desde la misma máquina siempre se entra"
        );

        let short = AccessConfig {
            session_minutes: 5,
            ..Default::default()
        };
        let mut t = c.enter(ip("10.9.0.1"), None, &short).ok().unwrap();
        assert_eq!(t.notice().await, Notice::Bye(Bye::TimeUp));
    }

    #[tokio::test(start_paused = true)]
    async fn idle_visits_are_closed_after_a_warning() {
        let c = clients();
        let limits = AccessConfig {
            idle_minutes: 15,
            ..Default::default()
        };
        let start = tokio::time::Instant::now();
        let mut a = c.enter(ip("10.0.0.1"), None, &limits).ok().unwrap();
        assert_eq!(a.notice().await, Notice::Idle(60));
        assert_eq!(start.elapsed().as_secs(), 14 * 60);
        // Contestó: empieza de nuevo.
        a.active();
        assert_eq!(a.notice().await, Notice::Idle(60));
        assert_eq!(start.elapsed().as_secs(), 28 * 60);
        assert_eq!(a.notice().await, Notice::Bye(Bye::Idle));
        assert_eq!(start.elapsed().as_secs(), 29 * 60);

        // No alcanza a quien inició sesión, a la misma computadora, ni si está apagado.
        let off = AccessConfig {
            idle_minutes: 0,
            ..Default::default()
        };
        for (from, user, limits) in [
            ("10.0.0.1", Some("yo".to_string()), &limits),
            ("127.0.0.1", None, &limits),
            ("10.0.0.1", None, &off),
        ] {
            let mut s = c.enter(ip(from), user, limits).ok().unwrap();
            let day = Duration::from_secs(86_400);
            assert!(tokio::time::timeout(day, s.notice()).await.is_err());
        }
    }

    #[tokio::test(start_paused = true)]
    async fn visiting_hours() {
        let c = clients();
        let now = crate::decode::wsjt::now_ms();
        // Un horario que termina dentro de una a dos horas, y otro que empieza ahí.
        let time = |ms: i64| {
            let m = (ms / 60_000).rem_euclid(24 * 60);
            format!("{:02}:{:02}", m / 60, m % 60)
        };
        let (before, after) = (time(now - 3_600_000), time(now + 2 * 3_600_000));
        let open = AccessConfig {
            hours: true,
            hours_from: before.clone(),
            hours_to: after.clone(),
            idle_minutes: 0,
            ..Default::default()
        };
        let start = tokio::time::Instant::now();
        let mut a = c.enter(ip("10.0.0.1"), None, &open).ok().unwrap();
        let Notice::Closing(left) = a.notice().await else {
            panic!("tenía que avisar")
        };
        assert!((299..=300).contains(&left), "{left}");
        assert_eq!(a.notice().await, Notice::Bye(Bye::Closed));
        assert!((6_900..=7_200).contains(&start.elapsed().as_secs()));

        let closed = AccessConfig {
            hours_from: after,
            hours_to: before,
            ..open
        };
        assert_eq!(
            c.enter(ip("10.0.0.1"), None, &closed).err(),
            Some(Bye::Closed)
        );
        assert!(c.enter(ip("10.0.0.1"), Some("yo".into()), &closed).is_ok());
    }

    #[test]
    fn passwords_cannot_be_guessed_fast() {
        let c = clients();
        let tries = (0..50).filter(|_| c.may_try(ip("10.0.0.1"))).count();
        assert_eq!(tries, 5);
        assert!(c.may_try(ip("10.0.0.2")), "a los demás no los frena");
    }

    #[test]
    fn others_on_the_same_receiver() {
        let c = clients();
        let free = AccessConfig::default();
        let a = c.enter(ip("10.0.0.1"), None, &free).ok().unwrap();
        a.update(|i| i.receiver_id = "uno".into());
        assert_eq!(a.others("uno"), 0);
        let b = c
            .enter(ip("10.0.0.2"), Some("yo".into()), &free)
            .ok()
            .unwrap();
        assert_eq!(a.others("uno"), 1, "recién entra: todavía no se sabe dónde");
        b.update(|i| i.receiver_id = "dos".into());
        assert_eq!((a.others("uno"), a.others("dos")), (0, 1));
    }

    #[test]
    fn what_the_others_listen_to() {
        let c = clients();
        let free = AccessConfig::default();
        let enter = || c.enter(ip("10.0.0.1"), None, &free).ok().unwrap();
        let tune = |s: &Seat, receiver: &str, freq, listening| {
            s.update(|i| {
                i.receiver_id = receiver.into();
                i.freq = freq;
                i.mode = "usb".into();
                i.listening = listening;
            })
        };
        let seats: Vec<_> = (0..6).map(|_| enter()).collect();
        tune(&seats[0], "uno", 7_100_000, true);
        tune(&seats[1], "uno", 7_200_000, true);
        tune(&seats[2], "uno", 7_074_000, true);
        tune(&seats[3], "uno", 7_200_000, true);
        tune(&seats[4], "dos", 7_150_000, true);
        tune(&seats[5], "uno", 7_050_000, false);
        let seen = |s: &Seat| -> Vec<_> {
            let tuned = s.tuned_others().into_iter();
            tuned.map(|t| (t.freq, t.count)).collect()
        };
        // Ni uno mismo, ni otro receptor, ni quien solo tiene la página abierta.
        assert_eq!(seen(&seats[0]), [(7_074_000, 1), (7_200_000, 2)]);
        assert_eq!(seen(&seats[4]), []);

        let mut moves = c.moves();
        assert!(!moves.has_changed().unwrap());
        drop(seats.into_iter().nth(1));
        assert!(moves.has_changed().unwrap(), "también avisa al irse");
        moves.mark_unchanged();
        assert!(!moves.has_changed().unwrap());
    }

    #[test]
    fn bans_are_saved() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bans.json");
        let c = Clients::open(Some(path.clone()));
        c.ban("10.0.0.1".parse().unwrap(), " molesto ", Some(1))
            .unwrap();
        let again = Clients::open(Some(path.clone()));
        assert!(again.banned(ip("10.0.0.1")));
        assert_eq!(again.bans()[0].note, "molesto");
        let saved = again.bans();
        again.replace_bans(Vec::new()).unwrap();
        assert!(Clients::open(Some(path.clone())).bans().is_empty());
        again.replace_bans(saved).unwrap();
        assert_eq!(Clients::open(Some(path.clone())).bans().len(), 1);
    }

    #[test]
    fn chat_rules() {
        let c = clients();
        let free = AccessConfig::default();
        let guest = c.enter(ip("10.0.0.1"), None, &free).ok().unwrap();
        let admin = c
            .enter(ip("10.0.0.2"), Some("pablo".into()), &free)
            .ok()
            .unwrap();
        guest.say(" ana\n", "ho\u{202E}la\tque tal ").unwrap();
        admin.say("otro nombre", "buenas").unwrap();
        guest.say("ana", "   ").unwrap();
        let h = c.chat_history();
        assert_eq!(h.len(), 2);
        assert_eq!(
            (h[0].name.as_str(), h[0].text.as_str()),
            ("ana", "hola que tal")
        );
        assert!(!h[0].verified);
        assert_eq!((h[1].name.as_str(), h[1].verified), ("pablo", true));
        let sent = (0..20).filter(|_| guest.say("ana", "x").is_ok()).count();
        assert_eq!(sent, 4, "cinco seguidos con el primero");
        for i in 0..100 {
            c.announce("pablo", &i.to_string());
        }
        assert_eq!(c.chat_history().len(), CHAT_HISTORY);
    }

    #[test]
    fn address_behind_a_proxy() {
        let peer: SocketAddr = "172.17.0.1:5000".parse().unwrap();
        let mut h = axum::http::HeaderMap::new();
        h.append("x-forwarded-for", "1.1.1.1, 9.9.9.9".parse().unwrap());
        assert_eq!(client_ip(peer, &h, false), ip("172.17.0.1"));
        assert_eq!(client_ip(peer, &h, true), ip("9.9.9.9"));
        assert_eq!(client_ip(peer, &Default::default(), true), ip("172.17.0.1"));
    }
}
