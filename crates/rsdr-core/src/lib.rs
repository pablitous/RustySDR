//! Tipos comunes de rsdr: configuración, frecuencias y protocolo cliente-servidor.

pub mod config;
pub mod freq;
pub mod i18n;
pub mod protocol;

pub use config::Config;
pub use freq::Hz;
pub use i18n::{Lang, Text};

/// Versión del binario, compartida por servidor y escritorio.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
