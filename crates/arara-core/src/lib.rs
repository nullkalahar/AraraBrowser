//! Modelo do navegador, independente do motor de renderização.
//!
//! Este crate não conhece o Servo: ele guarda o estado que o usuário vê
//! (abas, ordem, abas fixadas, abas fechadas recentemente, sessão) e as
//! regras sobre esse estado. O `arara-app` traduz eventos do motor em
//! chamadas aqui e reflete o resultado na interface.

pub mod command;
pub mod compat;
pub mod crash;
pub mod profile;
pub mod session;
pub mod settings;
pub mod tabs;

pub use command::{Command, Shortcut};
pub use compat::{CompatProblem, CompatReport};
pub use crash::{CrashKind, CrashReport, CrashStore};
pub use profile::{Profile, ProfileError};
pub use session::{Session, SessionError, TabSnapshot, WindowSnapshot};
pub use settings::Settings;
pub use tabs::{Tab, TabId, TabStrip};
