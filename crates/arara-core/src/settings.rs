//! Configurações do usuário, gravadas em `settings.json` no perfil.
//!
//! Campos desconhecidos são ignorados e campos ausentes usam o padrão, então
//! versões novas e antigas do navegador leem o mesmo arquivo sem erro.

use std::fs;
use std::io::Write;
use std::path::Path;

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Palavra-chave do buscador padrão (`ddg`, `g`, `b`).
    pub search_engine: String,
    /// Bloqueio de rastreadores e anúncios.
    pub shield_enabled: bool,
    /// Sites onde o usuário desligou a proteção (eTLD+1).
    pub shield_disabled_sites: Vec<String>,
    /// Promover navegações `http://` para `https://`.
    pub https_only: bool,
    /// Reabrir as abas da sessão anterior ao iniciar.
    pub restore_session: bool,
    /// Remover parâmetros de rastreamento (utm_*, fbclid…) das URLs.
    pub strip_tracking_params: bool,
    /// AraraShield: categorias bloqueadas por domínio.
    pub shield_ads: bool,
    pub shield_tracking: bool,
    pub shield_gambling: bool,
    /// Proteção familiar: conteúdo adulto e SafeSearch.
    pub shield_family: bool,
    /// AraraShield: domínios sempre permitidos / sempre bloqueados.
    pub shield_allow: Vec<String>,
    pub shield_deny: Vec<String>,
    /// Servidor de ferramentas de desenvolvedor (vale ao reiniciar).
    pub devtools_enabled: bool,
    /// Pasta de downloads; `None` = a pasta padrão do sistema.
    pub download_dir: Option<String>,
    /// Enviar relatórios de travamento (consentimento explícito; padrão: não).
    pub crash_upload: bool,
    /// Instalar atualizações verificadas ao fechar o navegador.
    pub auto_install_updates: bool,
    /// A página de primeira execução (`arara://welcome`) já foi mostrada.
    pub welcome_shown: bool,
    /// Idioma da interface (`pt-BR`, `en`); `None` = o idioma do sistema.
    pub language: Option<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            search_engine: "ddg".into(),
            shield_enabled: true,
            shield_disabled_sites: Vec::new(),
            https_only: false,
            restore_session: true,
            strip_tracking_params: true,
            shield_ads: true,
            shield_tracking: true,
            shield_gambling: true,
            shield_family: false,
            shield_allow: Vec::new(),
            shield_deny: Vec::new(),
            devtools_enabled: false,
            download_dir: None,
            crash_upload: false,
            auto_install_updates: true,
            welcome_shown: false,
            language: None,
        }
    }
}

impl Settings {
    /// Lê as configurações; arquivo ausente ou corrompido resulta no padrão
    /// (um arquivo ruim nunca impede o navegador de abrir).
    pub fn load(path: &Path) -> Settings {
        match fs::read(path) {
            Ok(data) => serde_json::from_slice(&data).unwrap_or_else(|e| {
                eprintln!(
                    "configurações inválidas em {}: {e}; usando padrão",
                    path.display()
                );
                Settings::default()
            }),
            Err(_) => Settings::default(),
        }
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("tmp");
        {
            let mut file = fs::File::create(&tmp)?;
            file.write_all(&serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?)?;
            file.sync_all()?;
        }
        fs::rename(tmp, path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_and_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        assert_eq!(Settings::load(&path), Settings::default());
        let s = Settings {
            search_engine: "g".into(),
            https_only: true,
            ..Default::default()
        };
        s.save(&path).unwrap();
        assert_eq!(Settings::load(&path), s);
    }

    #[test]
    fn tolerates_partial_and_corrupt_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        fs::write(&path, r#"{"https_only": true, "campo_do_futuro": 1}"#).unwrap();
        let s = Settings::load(&path);
        assert!(s.https_only);
        assert!(s.shield_enabled);
        fs::write(&path, "{ não é json").unwrap();
        assert_eq!(Settings::load(&path), Settings::default());
    }
}
