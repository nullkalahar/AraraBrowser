//! Sessão: o que precisa ser salvo para restaurar as janelas após reiniciar
//! ou após um crash.
//!
//! A gravação é atômica (arquivo temporário + `rename`), então um crash no
//! meio da escrita nunca corrompe a última sessão válida.

use std::fs;
use std::io::Write;
use std::path::Path;

use serde::{Deserialize, Serialize};
use url::Url;

use crate::tabs::{Tab, TabStrip};

pub const SESSION_FORMAT_VERSION: u32 = 1;

#[derive(Debug, thiserror::Error)]
pub enum SessionError {
    #[error("erro de E/S na sessão: {0}")]
    Io(#[from] std::io::Error),
    #[error("arquivo de sessão inválido: {0}")]
    Format(#[from] serde_json::Error),
    #[error("versão de sessão não suportada: {0}")]
    UnsupportedVersion(u32),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TabSnapshot {
    pub url: Option<Url>,
    pub title: String,
    pub pinned: bool,
    pub muted: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct WindowSnapshot {
    pub tabs: Vec<TabSnapshot>,
    pub active_index: Option<usize>,
    /// Tamanho da janela em pixels lógicos.
    pub size: Option<(u32, u32)>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Session {
    pub version: u32,
    pub windows: Vec<WindowSnapshot>,
    /// `false` enquanto o navegador está aberto; `true` só após um
    /// encerramento normal. Se ao iniciar for `false`, houve crash.
    pub clean_exit: bool,
}

impl Default for Session {
    fn default() -> Self {
        Session {
            version: SESSION_FORMAT_VERSION,
            windows: Vec::new(),
            clean_exit: true,
        }
    }
}

impl WindowSnapshot {
    pub fn capture(strip: &TabStrip, size: Option<(u32, u32)>) -> Self {
        let tabs = strip
            .tabs()
            .iter()
            // Páginas privadas/internas transitórias não são salvas.
            .filter(|t| t.url.as_ref().is_none_or(|u| u.scheme() != "data"))
            .map(|t| TabSnapshot {
                url: t.url.clone(),
                title: t.title.clone(),
                pinned: t.pinned,
                muted: t.muted,
            })
            .collect::<Vec<_>>();
        let active_index = strip
            .active_id()
            .and_then(|id| strip.index_of(id))
            .map(|i| i.min(tabs.len().saturating_sub(1)));
        WindowSnapshot {
            tabs,
            active_index,
            size,
        }
    }

    /// Recria a faixa de abas. As abas não são carregadas aqui: quem chama
    /// decide carregar só a ativa e adiar as outras (economia de memória).
    pub fn restore(&self) -> TabStrip {
        let mut strip = TabStrip::new();
        let mut ids = Vec::with_capacity(self.tabs.len());
        for snap in &self.tabs {
            let mut tab = Tab::new(snap.url.clone());
            tab.title = snap.title.clone();
            tab.pinned = snap.pinned;
            tab.muted = snap.muted;
            ids.push(strip.open(tab, false));
        }
        if let Some(id) = self.active_index.and_then(|i| ids.get(i)) {
            strip.activate(*id);
        }
        strip
    }
}

impl Session {
    pub fn load(path: &Path) -> Result<Option<Session>, SessionError> {
        let data = match fs::read(path) {
            Ok(data) => data,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let session: Session = serde_json::from_slice(&data)?;
        if session.version > SESSION_FORMAT_VERSION {
            return Err(SessionError::UnsupportedVersion(session.version));
        }
        Ok(Some(session))
    }

    pub fn save(&self, path: &Path) -> Result<(), SessionError> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("tmp");
        {
            let mut file = fs::File::create(&tmp)?;
            file.write_all(&serde_json::to_vec_pretty(self)?)?;
            file.sync_all()?;
        }
        fs::rename(&tmp, path)?;
        Ok(())
    }

    /// `true` se a sessão anterior terminou em crash.
    pub fn crashed(&self) -> bool {
        !self.clean_exit
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_preserves_tabs_and_active() {
        let mut strip = TabStrip::new();
        let a = strip.open(Tab::new(Some(Url::parse("https://a.test/").unwrap())), false);
        let b = strip.open(Tab::new(Some(Url::parse("https://b.test/").unwrap())), true);
        strip.set_pinned(b, true);
        let _ = a;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sessao.json");
        let session = Session {
            windows: vec![WindowSnapshot::capture(&strip, Some((1280, 800)))],
            clean_exit: false,
            ..Default::default()
        };
        session.save(&path).unwrap();

        let loaded = Session::load(&path).unwrap().unwrap();
        assert!(loaded.crashed());
        let restored = loaded.windows[0].restore();
        assert_eq!(restored.len(), 2);
        let active = restored.active().unwrap();
        assert_eq!(active.url.as_ref().unwrap().as_str(), "https://b.test/");
        assert!(active.pinned);
        assert_eq!(restored.index_of(active.id), Some(0));
    }

    #[test]
    fn missing_file_is_none() {
        let dir = tempfile::tempdir().unwrap();
        assert!(Session::load(&dir.path().join("nada.json")).unwrap().is_none());
    }

    #[test]
    fn future_versions_are_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.json");
        fs::write(&path, r#"{"version":999,"windows":[],"clean_exit":true}"#).unwrap();
        assert!(matches!(
            Session::load(&path),
            Err(SessionError::UnsupportedVersion(999))
        ));
    }
}
