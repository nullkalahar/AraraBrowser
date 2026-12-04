//! Atualização das listas de filtros completas (EasyList, EasyPrivacy).
//!
//! As listas são baixadas para `<perfil>/filter-lists/` em segundo plano e
//! somadas à lista embutida na próxima reconstrução do bloqueador. Cada lista
//! é validada antes de substituir a anterior (gravação atômica), então uma
//! resposta ruim do servidor nunca deixa o usuário sem proteção.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// Listas padrão. Licenças: GPLv3 / CC BY-SA 3.0, baixadas pelo usuário (não
/// redistribuídas no binário).
pub const DEFAULT_LISTS: &[FilterList] = &[
    FilterList {
        name: "easylist",
        url: "https://easylist.to/easylist/easylist.txt",
    },
    FilterList {
        name: "easyprivacy",
        url: "https://easylist.to/easylist/easyprivacy.txt",
    },
];

/// Listas de domínios do AraraShield (as mesmas fontes do app Android, mais
/// as listas de apostas e adulto do StevenBlack). O prefixo do nome define a
/// categoria (ver `arara_shield::ListKind`). Baixadas para `<perfil>/shield-lists/`.
pub const SHIELD_LISTS: &[FilterList] = &[
    FilterList {
        name: "ads-stevenblack",
        url: "https://raw.githubusercontent.com/StevenBlack/hosts/master/hosts",
    },
    FilterList {
        name: "ads-peterlowe",
        url: "https://adguardteam.github.io/HostlistsRegistry/assets/filter_3.txt",
    },
    FilterList {
        name: "ads-turtlecute",
        url: "https://raw.githubusercontent.com/Turtlecute33/adblocktest/master/src/d3host.txt",
    },
    FilterList {
        name: "gambling-stevenblack",
        url: "https://raw.githubusercontent.com/StevenBlack/hosts/master/alternates/gambling-only/hosts",
    },
    FilterList {
        name: "adult-stevenblack",
        url: "https://raw.githubusercontent.com/StevenBlack/hosts/master/alternates/porn-only/hosts",
    },
];

/// Intervalo entre atualizações.
pub const MAX_AGE: Duration = Duration::from_secs(4 * 24 * 3600);
/// Nenhuma lista legítima chega perto disso; protege contra respostas gigantes.
const MAX_BYTES: u64 = 16 * 1024 * 1024;
const MIN_RULES: usize = 100;

#[derive(Clone, Copy, Debug)]
pub struct FilterList {
    pub name: &'static str,
    pub url: &'static str,
}

impl FilterList {
    pub fn path_in(&self, dir: &Path) -> PathBuf {
        dir.join(format!("{}.txt", self.name))
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum UpdateOutcome {
    /// A lista ainda é recente; nada foi baixado.
    Fresh,
    Updated {
        rules: usize,
    },
    Failed(String),
}

/// `true` se o arquivo não existe ou é mais velho que `max_age`.
pub fn is_stale(path: &Path, max_age: Duration, now: SystemTime) -> bool {
    match fs::metadata(path).and_then(|m| m.modified()) {
        Ok(modified) => now
            .duration_since(modified)
            .map(|age| age > max_age)
            .unwrap_or(false),
        Err(_) => true,
    }
}

/// Valida o texto de uma lista e conta as regras.
pub fn validate(text: &str) -> Result<usize, String> {
    let head = text.trim_start();
    if head.starts_with('<') {
        return Err("resposta parece HTML, não uma lista de filtros".into());
    }
    let rules = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('!') && !l.starts_with('['))
        .count();
    if rules < MIN_RULES {
        return Err(format!("lista com poucas regras ({rules})"));
    }
    Ok(rules)
}

/// Atualiza uma lista usando `fetch` para baixar (injetável nos testes).
pub fn update_with(
    list: &FilterList,
    dir: &Path,
    now: SystemTime,
    fetch: impl FnOnce(&str) -> Result<String, String>,
) -> UpdateOutcome {
    let path = list.path_in(dir);
    if !is_stale(&path, MAX_AGE, now) {
        return UpdateOutcome::Fresh;
    }
    let text = match fetch(list.url) {
        Ok(text) => text,
        Err(e) => return UpdateOutcome::Failed(e),
    };
    let rules = match validate(&text) {
        Ok(n) => n,
        Err(e) => return UpdateOutcome::Failed(e),
    };
    let result = fs::create_dir_all(dir)
        .and_then(|()| fs::write(path.with_extension("tmp"), text.as_bytes()))
        .and_then(|()| fs::rename(path.with_extension("tmp"), &path));
    match result {
        Ok(()) => UpdateOutcome::Updated { rules },
        Err(e) => UpdateOutcome::Failed(e.to_string()),
    }
}

/// Baixa via HTTPS, verificando o certificado no repositório do sistema.
/// Requer que o provedor criptográfico padrão do rustls já esteja instalado.
pub fn fetch_https(url: &str) -> Result<String, String> {
    if !url.starts_with("https://") {
        return Err("somente HTTPS".into());
    }
    let config = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(60)))
        .tls_config(
            ureq::tls::TlsConfig::builder()
                .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                .build(),
        )
        .build();
    let agent = ureq::Agent::new_with_config(config);
    let response = agent.get(url).call().map_err(|e| e.to_string())?;
    let mut body = String::new();
    response
        .into_body()
        .into_reader()
        .take(MAX_BYTES)
        .read_to_string(&mut body)
        .map_err(|e| e.to_string())?;
    Ok(body)
}

/// Atualiza as listas de filtros padrão; devolve `true` se alguma mudou.
pub fn update_all(dir: &Path) -> bool {
    update_lists(DEFAULT_LISTS, dir)
}

/// Atualiza as listas de domínios do AraraShield; `true` se alguma mudou.
pub fn update_shield_lists(dir: &Path) -> bool {
    update_lists(SHIELD_LISTS, dir)
}

fn update_lists(lists: &[FilterList], dir: &Path) -> bool {
    let mut changed = false;
    for list in lists {
        match update_with(list, dir, SystemTime::now(), fetch_https) {
            UpdateOutcome::Updated { rules } => {
                tracing::info!("lista {} atualizada: {rules} regras", list.name);
                changed = true;
            },
            UpdateOutcome::Fresh => {},
            UpdateOutcome::Failed(e) => tracing::warn!("falha ao atualizar {}: {e}", list.name),
        }
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn big_list() -> String {
        let mut s = String::from("[Adblock Plus 2.0]\n! Title: teste\n");
        for i in 0..200 {
            s.push_str(&format!("||rastreador{i}.test^\n"));
        }
        s
    }

    #[test]
    fn validation() {
        assert_eq!(validate(&big_list()), Ok(200));
        assert!(validate("<!DOCTYPE html><html>").is_err());
        assert!(validate("! só comentários\n||a.test^\n").is_err());
    }

    #[test]
    fn downloads_when_missing_and_skips_when_fresh() {
        let dir = tempfile::tempdir().unwrap();
        let list = FilterList {
            name: "teste",
            url: "https://exemplo.test/lista.txt",
        };
        let now = SystemTime::now();
        let out = update_with(&list, dir.path(), now, |_| Ok(big_list()));
        assert_eq!(out, UpdateOutcome::Updated { rules: 200 });
        assert!(list.path_in(dir.path()).is_file());
        let out = update_with(&list, dir.path(), now, |_| panic!("não deveria baixar"));
        assert_eq!(out, UpdateOutcome::Fresh);
    }

    #[test]
    fn bad_download_keeps_previous_list() {
        let dir = tempfile::tempdir().unwrap();
        let list = FilterList {
            name: "teste",
            url: "https://exemplo.test/lista.txt",
        };
        update_with(&list, dir.path(), SystemTime::now(), |_| Ok(big_list()));
        let later = SystemTime::now() + MAX_AGE + Duration::from_secs(60);
        let out = update_with(&list, dir.path(), later, |_| Ok("<html>erro</html>".into()));
        assert!(matches!(out, UpdateOutcome::Failed(_)));
        assert_eq!(fs::read_to_string(list.path_in(dir.path())).unwrap(), big_list());
    }

    #[test]
    fn only_https() {
        assert!(fetch_https("http://exemplo.test/").is_err());
    }
}
