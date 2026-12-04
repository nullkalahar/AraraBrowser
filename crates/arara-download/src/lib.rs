//! Downloads.
//!
//! O Servo 0.8 não baixa arquivos: toda navegação vira documento. O navegador
//! decide quando uma navegação é um download (extensão do arquivo ou link com
//! `download`), cancela a navegação e entrega o pedido a este gerenciador, que
//! baixa em segundo plano com os cookies do site.
//!
//! O arquivo é gravado como `<nome>.part` e só ganha o nome final quando termina;
//! um download cancelado ou com erro não deixa arquivo pela metade. Arquivos
//! baixados recebem a marca de origem do SO (quarentena no macOS, Mark of the
//! Web no Windows), para que o sistema avise antes de abrir executáveis.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use url::Url;

/// Extensões tratadas como download quando a navegação é do quadro principal.
/// PDF entra porque o motor não tem visualizador de PDF.
const DOWNLOAD_EXTENSIONS: &[&str] = &[
    "7z", "aab", "apk", "appimage", "bin", "bz2", "cab", "crx", "csv", "deb", "dmg", "doc", "docx", "epub",
    "exe", "flatpak", "gz", "img", "ipa", "iso", "jar", "msi", "msix", "odp", "ods", "odt", "pdf", "pkg",
    "ppt", "pptx", "rar", "rpm", "tar", "tgz", "torrent", "xls", "xlsx", "xz", "zip", "zst",
];

/// Pasta de downloads padrão do sistema (`~/Downloads`, `XDG_DOWNLOAD_DIR`
/// no Linux, `%USERPROFILE%\\Downloads` no Windows).
pub fn default_dir() -> PathBuf {
    if cfg!(target_os = "linux")
        && let Some(dir) = std::env::var_os("XDG_DOWNLOAD_DIR").filter(|d| !d.is_empty())
    {
        return PathBuf::from(dir);
    }
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    home.join("Downloads")
}

/// A navegação para `url` deve virar download?
pub fn looks_like_download(url: &Url) -> bool {
    if !matches!(url.scheme(), "http" | "https") {
        return false;
    }
    let Some(last) = url.path_segments().and_then(|mut s| s.next_back()) else {
        return false;
    };
    let last = percent_encoding::percent_decode_str(last).decode_utf8_lossy();
    match last.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => {
            DOWNLOAD_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str())
        },
        _ => false,
    }
}

/// Nome sugerido pelo cabeçalho `Content-Disposition` (`filename*` tem
/// prioridade sobre `filename`, como manda a RFC 6266).
pub fn filename_from_disposition(header: &str) -> Option<String> {
    let mut plain = None;
    for part in header.split(';').map(str::trim) {
        let Some((key, value)) = part.split_once('=') else {
            continue;
        };
        let key = key.trim().to_ascii_lowercase();
        let value = value.trim();
        if key == "filename*" {
            // charset'idioma'valor-codificado
            let mut it = value.splitn(3, '\'');
            if let (Some(_charset), Some(_lang), Some(encoded)) = (it.next(), it.next(), it.next()) {
                let decoded = percent_encoding::percent_decode_str(encoded).decode_utf8_lossy();
                if !decoded.is_empty() {
                    return Some(decoded.into_owned());
                }
            }
        } else if key == "filename" {
            let v = value.trim_matches('"');
            if !v.is_empty() {
                plain = Some(v.to_owned());
            }
        }
    }
    plain
}

/// Último segmento do caminho, decodificado.
pub fn filename_from_url(url: &Url) -> Option<String> {
    let last = url.path_segments()?.next_back()?;
    let name = percent_encoding::percent_decode_str(last).decode_utf8_lossy();
    (!name.is_empty()).then(|| name.into_owned())
}

/// Nome de arquivo seguro: sem separadores de caminho, controles, nomes
/// reservados do Windows ou ponto inicial (arquivo oculto); até 200 bytes.
pub fn sanitize(name: &str) -> String {
    let mut out: String = name
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    out = out
        .trim()
        .trim_start_matches('.')
        .trim_end_matches(['.', ' '])
        .to_owned();
    let stem = out.split('.').next().unwrap_or("").to_ascii_uppercase();
    let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ((stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.len() == 4
            && stem.as_bytes()[3].is_ascii_digit());
    if reserved {
        out.insert(0, '_');
    }
    if out.len() > 200 {
        // Corta preservando a extensão.
        let (stem, ext) = match out.rsplit_once('.') {
            Some((s, e)) if e.len() <= 16 => (s.to_owned(), format!(".{e}")),
            _ => (out.clone(), String::new()),
        };
        let mut cut = 200 - ext.len();
        while !stem.is_char_boundary(cut) {
            cut -= 1;
        }
        out = format!("{}{ext}", &stem[..cut]);
    }
    if out.is_empty() { "download".into() } else { out }
}

/// Caminho livre em `dir`: `nome.ext`, `nome (1).ext`, `nome (2).ext`…
/// Considera também os `.part` de downloads em andamento.
pub fn unique_path(dir: &Path, name: &str) -> PathBuf {
    let taken = |p: &Path| p.exists() || part_path(p).exists();
    let first = dir.join(name);
    if !taken(&first) {
        return first;
    }
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s, format!(".{e}")),
        _ => (name, String::new()),
    };
    (1..)
        .map(|n| dir.join(format!("{stem} ({n}){ext}")))
        .find(|p| !taken(p))
        .expect("sequência infinita")
}

fn part_path(path: &Path) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(".part");
    PathBuf::from(s)
}

/// Pedido de download vindo do navegador.
#[derive(Debug, Clone, Default)]
pub struct Request {
    pub url: String,
    pub referrer: Option<String>,
    /// Cabeçalho `Cookie` já montado com os cookies do site.
    pub cookies: Option<String>,
    pub user_agent: Option<String>,
    /// Nome dado pela página (`<a download="...">`).
    pub suggested_name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(tag = "state", content = "detail", rename_all = "kebab-case")]
pub enum State {
    InProgress,
    Done,
    Failed(String),
    Cancelled,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct Item {
    pub id: u64,
    pub url: String,
    pub file_name: String,
    pub path: Option<PathBuf>,
    pub received: u64,
    pub total: Option<u64>,
    pub state: State,
    /// Segundos desde 1970.
    pub started: u64,
}

type Notify = Arc<dyn Fn() + Send + Sync>;
/// Sinal de cancelamento de cada download em andamento.
type Cancels = Arc<Mutex<Vec<(u64, Arc<AtomicBool>)>>>;

/// Gerenciador de downloads. Clonar compartilha o mesmo estado.
#[derive(Clone)]
pub struct Manager {
    dir: Arc<Mutex<PathBuf>>,
    items: Arc<Mutex<Vec<Item>>>,
    cancels: Cancels,
    next_id: Arc<AtomicU64>,
    notify: Notify,
}

impl Manager {
    /// `notify` é chamado (de outra thread) quando o estado muda, no máximo
    /// quatro vezes por segundo por download.
    pub fn new(dir: PathBuf, notify: impl Fn() + Send + Sync + 'static) -> Self {
        Manager {
            dir: Arc::new(Mutex::new(dir)),
            items: Arc::default(),
            cancels: Arc::default(),
            next_id: Arc::new(AtomicU64::new(1)),
            notify: Arc::new(notify),
        }
    }

    pub fn dir(&self) -> PathBuf {
        self.dir.lock().map(|d| d.clone()).unwrap_or_default()
    }

    pub fn set_dir(&self, dir: PathBuf) {
        if let Ok(mut d) = self.dir.lock() {
            *d = dir;
        }
    }

    pub fn list(&self) -> Vec<Item> {
        self.items.lock().map(|i| i.clone()).unwrap_or_default()
    }

    pub fn active_count(&self) -> usize {
        self.list()
            .iter()
            .filter(|i| i.state == State::InProgress)
            .count()
    }

    pub fn cancel(&self, id: u64) {
        if let Ok(c) = self.cancels.lock()
            && let Some((_, flag)) = c.iter().find(|(i, _)| *i == id)
        {
            flag.store(true, Ordering::Relaxed);
        }
    }

    /// Tira da lista os downloads que já terminaram (os arquivos ficam).
    pub fn clear_finished(&self) {
        if let Ok(mut items) = self.items.lock() {
            items.retain(|i| i.state == State::InProgress);
        }
        (self.notify)();
    }

    /// Começa um download em segundo plano e devolve o id.
    pub fn start(&self, request: Request) -> u64 {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let cancel = Arc::new(AtomicBool::new(false));
        if let Ok(mut c) = self.cancels.lock() {
            c.push((id, cancel.clone()));
        }
        let provisional = request
            .suggested_name
            .clone()
            .or_else(|| Url::parse(&request.url).ok().and_then(|u| filename_from_url(&u)))
            .map(|n| sanitize(&n))
            .unwrap_or_else(|| "download".into());
        let item = Item {
            id,
            url: request.url.clone(),
            file_name: provisional,
            path: None,
            received: 0,
            total: None,
            state: State::InProgress,
            started: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_secs()),
        };
        if let Ok(mut items) = self.items.lock() {
            items.insert(0, item);
        }
        (self.notify)();
        let this = self.clone();
        let spawned = std::thread::Builder::new()
            .name(format!("download-{id}"))
            .spawn(move || {
                let result = this.run(id, &request, &cancel);
                let state = match result {
                    Ok(()) => State::Done,
                    Err(_) if cancel.load(Ordering::Relaxed) => State::Cancelled,
                    Err(e) => State::Failed(e),
                };
                tracing::info!("download {id}: {state:?}");
                this.update(id, |i| i.state = state);
                if let Ok(mut c) = this.cancels.lock() {
                    c.retain(|(i, _)| *i != id);
                }
                (this.notify)();
            });
        if spawned.is_err() {
            self.update(id, |i| {
                i.state = State::Failed("sem recursos para iniciar".into())
            });
        }
        id
    }

    fn update(&self, id: u64, f: impl FnOnce(&mut Item)) {
        if let Ok(mut items) = self.items.lock()
            && let Some(item) = items.iter_mut().find(|i| i.id == id)
        {
            f(item);
        }
    }

    fn run(&self, id: u64, request: &Request, cancel: &AtomicBool) -> Result<(), String> {
        let url = Url::parse(&request.url).map_err(|e| e.to_string())?;
        let (reader, disposition, total): (Box<dyn Read>, Option<String>, Option<u64>) = match url.scheme() {
            "data" => {
                let data = decode_data_url(&request.url).ok_or("endereço data: inválido")?;
                let len = data.len() as u64;
                (Box::new(std::io::Cursor::new(data)), None, Some(len))
            },
            "http" | "https" => {
                let agent: ureq::Agent = ureq::Agent::config_builder()
                    .timeout_connect(Some(Duration::from_secs(30)))
                    .timeout_recv_response(Some(Duration::from_secs(60)))
                    .http_status_as_error(false)
                    .build()
                    .into();
                let mut req = agent.get(request.url.as_str());
                if let Some(ua) = &request.user_agent {
                    req = req.header("User-Agent", ua);
                }
                if let Some(r) = &request.referrer {
                    req = req.header("Referer", r);
                }
                if let Some(c) = &request.cookies {
                    req = req.header("Cookie", c);
                }
                let response = req.call().map_err(|e| e.to_string())?;
                let status = response.status();
                if !status.is_success() {
                    return Err(format!("o servidor respondeu {status}"));
                }
                let header = |name: &str| {
                    response
                        .headers()
                        .get(name)
                        .and_then(|v| v.to_str().ok())
                        .map(str::to_owned)
                };
                let disposition = header("content-disposition");
                let total = header("content-length").and_then(|v| v.parse().ok());
                (Box::new(response.into_body().into_reader()), disposition, total)
            },
            other => return Err(format!("esquema não suportado: {other}")),
        };

        // Nome final: página > servidor > endereço.
        let name = request
            .suggested_name
            .clone()
            .filter(|n| !n.trim().is_empty())
            .or_else(|| disposition.as_deref().and_then(filename_from_disposition))
            .or_else(|| filename_from_url(&url))
            .map(|n| sanitize(&n))
            .unwrap_or_else(|| "download".into());
        let dir = self.dir();
        std::fs::create_dir_all(&dir).map_err(|e| format!("pasta de downloads: {e}"))?;
        // Reserva o nome criando o .part antes de outro download escolher o mesmo.
        let (path, part, mut file) = {
            let _guard = self.items.lock();
            let path = unique_path(&dir, &name);
            let part = part_path(&path);
            let file = std::fs::File::create(&part).map_err(|e| e.to_string())?;
            (path, part, file)
        };
        let file_name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or(name);
        self.update(id, |i| {
            i.file_name = file_name;
            i.path = Some(path.clone());
            i.total = total;
        });
        (self.notify)();

        let result = copy(reader, &mut file, cancel, |received| {
            self.update(id, |i| i.received = received);
            (self.notify)();
        });
        drop(file);
        match result {
            Ok(received) => {
                self.update(id, |i| i.received = received);
                std::fs::rename(&part, &path).map_err(|e| e.to_string())?;
                mark_origin(&path, &request.url, request.referrer.as_deref());
                Ok(())
            },
            Err(e) => {
                let _ = std::fs::remove_file(&part);
                Err(e)
            },
        }
    }
}

/// Copia em blocos, verificando o cancelamento e avisando o progresso.
fn copy(
    mut reader: Box<dyn Read>,
    file: &mut std::fs::File,
    cancel: &AtomicBool,
    progress: impl Fn(u64),
) -> Result<u64, String> {
    let mut buf = vec![0u8; 64 * 1024];
    let mut received = 0u64;
    let mut last = Instant::now();
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err("cancelado".into());
        }
        let n = reader.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        file.write_all(&buf[..n]).map_err(|e| e.to_string())?;
        received += n as u64;
        if last.elapsed() >= Duration::from_millis(250) {
            last = Instant::now();
            progress(received);
        }
    }
    file.flush().map_err(|e| e.to_string())?;
    Ok(received)
}

/// Decodifica `data:[<mime>][;base64],<dados>`.
pub fn decode_data_url(url: &str) -> Option<Vec<u8>> {
    let rest = url.strip_prefix("data:")?;
    let (meta, data) = rest.split_once(',')?;
    if meta.ends_with(";base64") {
        use base64::Engine;
        let cleaned: String = percent_encoding::percent_decode_str(data)
            .decode_utf8_lossy()
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect();
        base64::engine::general_purpose::STANDARD.decode(cleaned).ok()
    } else {
        Some(percent_encoding::percent_decode_str(data).collect())
    }
}

/// Marca de origem: o SO avisa antes de abrir um executável baixado.
fn mark_origin(path: &Path, url: &str, referrer: Option<&str>) {
    #[cfg(target_os = "macos")]
    {
        let _ = referrer;
        let _ = url;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        // 0081 = baixado da internet; o Gatekeeper verifica ao abrir.
        let value = format!("0081;{now:x};Arara;");
        let ok = std::process::Command::new("/usr/bin/xattr")
            .args(["-w", "com.apple.quarantine", &value])
            .arg(path)
            .status()
            .is_ok_and(|s| s.success());
        if !ok {
            tracing::warn!("não foi possível marcar a quarentena de {}", path.display());
        }
    }
    #[cfg(windows)]
    {
        // Mark of the Web (fluxo alternativo NTFS). Zona 3 = internet.
        let mut ads = path.as_os_str().to_owned();
        ads.push(":Zone.Identifier");
        let mut text = String::from("[ZoneTransfer]\r\nZoneId=3\r\n");
        if let Some(r) = referrer {
            text.push_str(&format!("ReferrerUrl={r}\r\n"));
        }
        if url.starts_with("http") {
            text.push_str(&format!("HostUrl={url}\r\n"));
        }
        if std::fs::write(PathBuf::from(ads), text).is_err() {
            tracing::warn!("não foi possível gravar a Mark of the Web de {}", path.display());
        }
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = (path, url, referrer);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_downloads_by_extension() {
        let yes = [
            "https://exemplo.com/app.dmg",
            "https://exemplo.com/a/b/relatorio%20final.PDF",
            "http://exemplo.com/x.tar.gz?token=1",
        ];
        let no = [
            "https://exemplo.com/",
            "https://exemplo.com/pagina.html",
            "https://exemplo.com/zip",
            "https://exemplo.com/.zip",
            "arara://downloads/x.zip",
        ];
        for u in yes {
            assert!(looks_like_download(&Url::parse(u).unwrap()), "{u}");
        }
        for u in no {
            assert!(!looks_like_download(&Url::parse(u).unwrap()), "{u}");
        }
    }

    #[test]
    fn content_disposition() {
        assert_eq!(
            filename_from_disposition(r#"attachment; filename="relatorio.pdf""#).as_deref(),
            Some("relatorio.pdf")
        );
        assert_eq!(
            filename_from_disposition("attachment; filename=a.zip; filename*=UTF-8''ma%C3%A7%C3%A3.zip")
                .as_deref(),
            Some("maçã.zip")
        );
        assert_eq!(filename_from_disposition("inline"), None);
    }

    #[test]
    fn sanitizes_names() {
        assert_eq!(sanitize("../../etc/passwd"), "_.._etc_passwd");
        assert_eq!(sanitize(".bashrc"), "bashrc");
        assert_eq!(sanitize("CON.txt"), "_CON.txt");
        assert_eq!(sanitize("a:b*c?.zip"), "a_b_c_.zip");
        assert_eq!(sanitize("   "), "download");
        assert_eq!(sanitize("arquivo. "), "arquivo");
        let long = format!("{}.zip", "x".repeat(300));
        let s = sanitize(&long);
        assert!(s.len() <= 200 && s.ends_with(".zip"));
    }

    #[test]
    fn unique_paths() {
        let dir = tempfile::tempdir().unwrap();
        let a = unique_path(dir.path(), "a.zip");
        assert_eq!(a.file_name().unwrap(), "a.zip");
        std::fs::write(&a, "").unwrap();
        assert_eq!(unique_path(dir.path(), "a.zip").file_name().unwrap(), "a (1).zip");
        std::fs::write(dir.path().join("a (1).zip.part"), "").unwrap();
        assert_eq!(unique_path(dir.path(), "a.zip").file_name().unwrap(), "a (2).zip");
        std::fs::write(dir.path().join("LEIAME"), "").unwrap();
        assert_eq!(
            unique_path(dir.path(), "LEIAME").file_name().unwrap(),
            "LEIAME (1)"
        );
    }

    #[test]
    fn data_urls() {
        assert_eq!(
            decode_data_url("data:text/plain;base64,b2zDoQ==").unwrap(),
            "olá".as_bytes()
        );
        assert_eq!(
            decode_data_url("data:text/csv,a%2Cb%0A1%2C2").unwrap(),
            b"a,b\n1,2"
        );
        assert!(decode_data_url("data:sem-virgula").is_none());
    }
}
