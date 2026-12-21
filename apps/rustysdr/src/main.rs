//! `rustysdr`: servidor del receptor SDR web.

use clap::{Parser, Subcommand};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::time::Duration;

#[derive(Parser)]
#[command(version, about = "Receptor SDR web en Rust")]
struct Args {
    #[command(subcommand)]
    command: Option<Command>,
    /// Archivo de configuración. Si no existe, arranca con valores por defecto y un receptor simulado.
    #[arg(short, long, env = "RSDR_CONFIG", default_value = "config.toml")]
    config: PathBuf,
    /// Logs en JSON (recomendado en Docker).
    #[arg(long, env = "RSDR_LOG_JSON")]
    log_json: bool,
}

#[derive(Subcommand)]
enum Command {
    /// Comprueba que el servidor local responde (lo usa el HEALTHCHECK de Docker).
    Healthcheck,
    /// Administra los usuarios de la pantalla de configuración (`users.json`).
    #[command(subcommand)]
    User(UserCommand),
}

#[derive(Subcommand)]
enum UserCommand {
    /// Crea un usuario (pide la contraseña).
    Add { name: String },
    /// Cambia la contraseña de un usuario.
    Passwd { name: String },
    /// Borra un usuario.
    Remove { name: String },
    /// Lista los usuarios.
    List,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args = Args::parse();
    match args.command {
        Some(Command::Healthcheck) => {
            let path = args.config.exists().then_some(args.config.as_path());
            let port = rsdr_core::Config::load(path)?.server.port;
            return healthcheck(port);
        }
        Some(Command::User(cmd)) => return user_command(&args.config, cmd),
        None => {}
    }
    let filter =
        tracing_subscriber::EnvFilter::try_from_env("RSDR_LOG").unwrap_or_else(|_| "info".into());
    if args.log_json {
        tracing_subscriber::fmt()
            .json()
            .with_env_filter(filter)
            .init();
    } else {
        tracing_subscriber::fmt().with_env_filter(filter).init();
    }

    let path = args.config.exists().then_some(args.config.as_path());
    if path.is_none() {
        tracing::warn!(
            "no existe {}; uso la configuración por defecto",
            args.config.display()
        );
    }
    let config = rsdr_core::Config::load(path)?;
    let listener = rsdr_server::bind(&config).await?;
    rsdr_server::serve(config, args.config, listener).await
}

fn user_command(config: &std::path::Path, cmd: UserCommand) -> anyhow::Result<()> {
    use rsdr_server::auth::UserStore;
    let store = UserStore::open(UserStore::path_for(config))?;
    let ask = || -> anyhow::Result<String> {
        let a = rpassword::prompt_password("Contraseña: ")?;
        let b = rpassword::prompt_password("Repetila: ")?;
        anyhow::ensure!(a == b, "las contraseñas no coinciden");
        Ok(a)
    };
    match cmd {
        UserCommand::Add { name } => {
            store.add(&name, &ask()?)?;
            println!("Usuario {name} creado en {}", store.path().display());
        }
        UserCommand::Passwd { name } => {
            store.set_password(&name, &ask()?)?;
            println!("Contraseña de {name} cambiada. Reiniciá RustySDR si estaba en marcha.");
        }
        UserCommand::Remove { name } => {
            store.remove(&name)?;
            println!("Usuario {name} borrado. Reiniciá RustySDR si estaba en marcha.");
        }
        UserCommand::List => {
            for u in store.list() {
                println!(
                    "{}{}",
                    u.user,
                    if u.enabled { "" } else { " (deshabilitado)" }
                );
            }
        }
    }
    Ok(())
}

fn healthcheck(port: u16) -> anyhow::Result<()> {
    let mut s = std::net::TcpStream::connect(("127.0.0.1", port))?;
    s.set_read_timeout(Some(Duration::from_secs(3)))?;
    s.write_all(b"GET /api/v2/health HTTP/1.0\r\nHost: localhost\r\n\r\n")?;
    let mut resp = String::new();
    s.read_to_string(&mut resp)?;
    anyhow::ensure!(
        resp.starts_with("HTTP/1.1 200") || resp.starts_with("HTTP/1.0 200"),
        "respuesta inesperada"
    );
    Ok(())
}
