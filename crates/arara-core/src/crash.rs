//! Relatórios de travamento locais.
//!
//! Cada travamento vira um arquivo JSON em `<perfil>/crashes/`. Pode ser um
//! panic do processo do navegador ou de um processo de conteúdo; o segundo é
//! relatado pelo motor, porque o processo de conteúdo não pode gravar em disco.
//! Nada é enviado: o envio (com consentimento explícito) é uma etapa futura,
//! e o formato já é o que um servidor receberia.
//!
//! Privacidade: da página só ficam a origem e o caminho, sem consulta nem
//! fragmento, onde costumam estar tokens e dados pessoais.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use url::Url;

/// Quantos relatórios guardar; os mais antigos são apagados.
pub const MAX_REPORTS: usize = 50;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CrashKind {
    /// O processo do navegador (interface, rede, disco).
    Browser,
    /// Um processo de conteúdo (uma página).
    Content,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CrashReport {
    /// Segundos desde a época Unix.
    pub time: i64,
    pub kind: CrashKind,
    pub reason: String,
    pub backtrace: Option<String>,
    /// Origem e caminho da página, sem consulta nem fragmento.
    pub page: Option<String>,
    pub version: String,
    pub os: String,
    pub arch: String,
    /// O travamento aconteceu enquanto o navegador já estava fechando
    /// (a página não foi afetada; ex.: thread de WebGL do Servo 0.8 ao sair).
    #[serde(default)]
    pub during_shutdown: bool,
}

static SHUTTING_DOWN: AtomicBool = AtomicBool::new(false);

/// Marca o início do fechamento do navegador: travamentos daqui em diante
/// são registrados com `during_shutdown`.
pub fn mark_shutdown() {
    SHUTTING_DOWN.store(true, Ordering::SeqCst);
}

impl CrashReport {
    pub fn new(
        kind: CrashKind,
        reason: impl Into<String>,
        backtrace: Option<String>,
        page: Option<&Url>,
    ) -> Self {
        CrashReport {
            time: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_secs() as i64),
            kind,
            reason: reason.into(),
            backtrace,
            page: page.map(redact_url),
            version: env!("CARGO_PKG_VERSION").into(),
            os: std::env::consts::OS.into(),
            arch: std::env::consts::ARCH.into(),
            during_shutdown: SHUTTING_DOWN.load(Ordering::SeqCst),
        }
    }
}

/// Só esquema, host, porta e caminho.
pub fn redact_url(url: &Url) -> String {
    let mut clean = url.clone();
    clean.set_query(None);
    clean.set_fragment(None);
    let _ = clean.set_username("");
    let _ = clean.set_password(None);
    clean.to_string()
}

#[derive(Clone, Debug)]
pub struct CrashStore {
    dir: PathBuf,
}

impl CrashStore {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        CrashStore { dir: dir.into() }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Grava o relatório e apaga os excedentes. Devolve o caminho.
    pub fn write(&self, report: &CrashReport) -> std::io::Result<PathBuf> {
        fs::create_dir_all(&self.dir)?;
        // Nome ordenável por data; o contador evita colisão no mesmo segundo.
        let mut n = 0;
        let path = loop {
            let p = self.dir.join(format!("{:012}-{n}.json", report.time.max(0)));
            if !p.exists() {
                break p;
            }
            n += 1;
        };
        let mut file = fs::File::create(&path)?;
        file.write_all(&serde_json::to_vec_pretty(report).map_err(std::io::Error::other)?)?;
        file.sync_all()?;
        self.prune(MAX_REPORTS);
        Ok(path)
    }

    fn files(&self) -> Vec<PathBuf> {
        let mut files: Vec<_> = fs::read_dir(&self.dir)
            .map(|entries| {
                entries
                    .flatten()
                    .map(|e| e.path())
                    .filter(|p| p.extension().is_some_and(|e| e == "json"))
                    .collect()
            })
            .unwrap_or_default();
        files.sort();
        files
    }

    fn prune(&self, keep: usize) {
        let files = self.files();
        if files.len() > keep {
            for old in &files[..files.len() - keep] {
                let _ = fs::remove_file(old);
            }
        }
    }

    /// Relatórios, do mais recente para o mais antigo. Arquivos ilegíveis são ignorados.
    pub fn list(&self) -> Vec<CrashReport> {
        self.files()
            .iter()
            .rev()
            .filter_map(|p| fs::read(p).ok())
            .filter_map(|data| serde_json::from_slice(&data).ok())
            .collect()
    }

    pub fn clear(&self) {
        self.prune(0);
    }
}

/// Instala um gancho de panic que grava um relatório do processo do
/// navegador antes de seguir com o gancho anterior (que imprime a mensagem).
pub fn install_panic_hook(store: CrashStore) {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let thread = std::thread::current().name().unwrap_or("sem nome").to_owned();
        let backtrace = std::backtrace::Backtrace::force_capture().to_string();
        let report = CrashReport::new(
            CrashKind::Browser,
            format!("thread '{thread}': {info}"),
            Some(backtrace),
            None,
        );
        if let Ok(path) = store.write(&report) {
            eprintln!("Arara: relatório de travamento salvo em {}", path.display());
        }
        previous(info);
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_query_fragment_and_credentials() {
        let u = Url::parse("https://user:pw@site.test:8443/conta/extrato?token=abc#x").unwrap();
        assert_eq!(redact_url(&u), "https://site.test:8443/conta/extrato");
    }

    #[test]
    fn write_list_prune_clear() {
        let dir = tempfile::tempdir().unwrap();
        let store = CrashStore::new(dir.path().join("crashes"));
        assert!(store.list().is_empty());
        let page = Url::parse("https://a.test/p?q=1").unwrap();
        for i in 0..(MAX_REPORTS + 5) {
            let mut r = CrashReport::new(CrashKind::Content, format!("falha {i}"), None, Some(&page));
            r.time = 1_000 + i as i64;
            store.write(&r).unwrap();
        }
        let list = store.list();
        assert_eq!(list.len(), MAX_REPORTS);
        assert_eq!(
            list[0].reason,
            format!("falha {}", MAX_REPORTS + 4),
            "mais recente primeiro"
        );
        assert_eq!(list[0].page.as_deref(), Some("https://a.test/p"));
        store.clear();
        assert!(store.list().is_empty());
    }

    #[test]
    fn same_second_does_not_overwrite() {
        let dir = tempfile::tempdir().unwrap();
        let store = CrashStore::new(dir.path());
        let r = CrashReport::new(CrashKind::Browser, "x", None, None);
        let a = store.write(&r).unwrap();
        let b = store.write(&r).unwrap();
        assert_ne!(a, b);
        assert_eq!(store.list().len(), 2);
    }
}
