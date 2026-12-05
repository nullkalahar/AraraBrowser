//! Importação de favoritos e histórico de outros navegadores.
//!
//! - Chrome, Chromium, Brave e Edge: o arquivo `Bookmarks` (JSON) e o banco
//!   `History` do perfil `Default`.
//! - Firefox: `places.sqlite` do perfil usado por último.
//! - Qualquer navegador (Safari incluído): o HTML de favoritos exportado, no
//!   formato Netscape.
//!
//! Os bancos SQLite dos outros navegadores nunca são abertos no lugar: são
//! copiados (com o `-wal`, se houver) para uma pasta temporária e abertos
//! somente leitura. O outro navegador pode estar aberto e com o arquivo em uso.

use std::path::{Path, PathBuf};

use rusqlite::{Connection, OpenFlags, params};
use url::Url;

use crate::{Result, StorageError, Store, is_recordable, now_secs};

/// Itens de histórico lidos no máximo (os mais recentes).
pub const MAX_HISTORY: usize = 20_000;
/// Profundidade máxima de pastas (arquivos malformados não estouram a pilha).
const MAX_DEPTH: usize = 32;
/// Microssegundos entre 1601-01-01 (época do Chrome/WebKit) e 1970-01-01.
const WEBKIT_EPOCH_OFFSET_SECS: i64 = 11_644_473_600;

#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    Folder { title: String, children: Vec<Node> },
    Link { title: String, url: Url },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Visit {
    pub url: Url,
    pub title: String,
    pub visit_count: u32,
    /// Segundos Unix.
    pub last_visit: i64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Imported {
    pub bookmarks: Vec<Node>,
    pub history: Vec<Visit>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceKind {
    Chrome,
    Chromium,
    Brave,
    Edge,
    Firefox,
    /// HTML de favoritos (formato Netscape), exportado por qualquer navegador.
    Html,
    /// Arquivo `Bookmarks` (JSON) avulso, no formato do Chrome.
    ChromeJson,
}

impl SourceKind {
    pub fn name(self) -> &'static str {
        match self {
            SourceKind::Chrome => "Google Chrome",
            SourceKind::Chromium => "Chromium",
            SourceKind::Brave => "Brave",
            SourceKind::Edge => "Microsoft Edge",
            SourceKind::Firefox => "Firefox",
            SourceKind::Html => "HTML",
            SourceKind::ChromeJson => "Bookmarks (JSON)",
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            SourceKind::Chrome => "chrome",
            SourceKind::Chromium => "chromium",
            SourceKind::Brave => "brave",
            SourceKind::Edge => "edge",
            SourceKind::Firefox => "firefox",
            SourceKind::Html => "html",
            SourceKind::ChromeJson => "chrome-json",
        }
    }
}

/// Um lugar de onde importar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    pub kind: SourceKind,
    /// `Bookmarks` (família Chrome), `places.sqlite` (Firefox) ou o arquivo avulso.
    pub path: PathBuf,
}

impl Source {
    /// Fonte para um arquivo escolhido pelo usuário: JSON do Chrome,
    /// `places.sqlite` ou HTML, reconhecido pelo conteúdo.
    pub fn from_file(path: &Path) -> Option<Source> {
        let head = std::fs::read(path).ok().map(|d| d[..d.len().min(512)].to_vec())?;
        let kind = if head.starts_with(b"SQLite format 3\0") {
            SourceKind::Firefox
        } else {
            let text = String::from_utf8_lossy(&head)
                .trim_start_matches('\u{feff}')
                .trim_start()
                .to_owned();
            if text.starts_with('{') {
                SourceKind::ChromeJson
            } else if text
                .to_ascii_lowercase()
                .contains("<!doctype netscape-bookmark-file")
                || text.to_ascii_lowercase().contains("<dl")
            {
                SourceKind::Html
            } else {
                return None;
            }
        };
        Some(Source {
            kind,
            path: path.to_owned(),
        })
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ImportError {
    #[error("não foi possível ler {0}: {1}")]
    Io(PathBuf, std::io::Error),
    #[error("arquivo de favoritos inválido: {0}")]
    Format(String),
    #[error(transparent)]
    Storage(#[from] StorageError),
}

impl From<rusqlite::Error> for ImportError {
    fn from(e: rusqlite::Error) -> Self {
        ImportError::Storage(e.into())
    }
}

/// Pastas do sistema onde procurar outros navegadores.
#[derive(Clone, Debug, Default)]
pub struct Dirs {
    pub home: Option<PathBuf>,
    /// `%LOCALAPPDATA%` (Windows).
    pub local_app_data: Option<PathBuf>,
    /// `%APPDATA%` (Windows).
    pub app_data: Option<PathBuf>,
}

impl Dirs {
    pub fn from_env() -> Dirs {
        let var = |k: &str| std::env::var_os(k).map(PathBuf::from);
        Dirs {
            home: var("HOME").or_else(|| var("USERPROFILE")),
            local_app_data: var("LOCALAPPDATA"),
            app_data: var("APPDATA"),
        }
    }
}

/// Caminhos candidatos em `os` (`macos`, `windows`, `linux`…), existentes ou não.
pub fn candidates(os: &str, dirs: &Dirs) -> Vec<Source> {
    let mut out = Vec::new();
    let mut chrome_like = |kind: SourceKind, base: Option<PathBuf>| {
        if let Some(base) = base {
            out.push(Source {
                kind,
                path: base.join("Default").join("Bookmarks"),
            });
        }
    };
    let home = dirs.home.clone();
    let firefox_root;
    match os {
        "macos" => {
            let support = home.as_ref().map(|h| h.join("Library/Application Support"));
            let at = |p: &str| support.as_ref().map(|s| s.join(p));
            chrome_like(SourceKind::Chrome, at("Google/Chrome"));
            chrome_like(SourceKind::Chromium, at("Chromium"));
            chrome_like(SourceKind::Brave, at("BraveSoftware/Brave-Browser"));
            chrome_like(SourceKind::Edge, at("Microsoft Edge"));
            firefox_root = at("Firefox/Profiles");
        },
        "windows" => {
            let local = dirs.local_app_data.clone();
            let at = |p: &str| local.as_ref().map(|s| s.join(p));
            chrome_like(SourceKind::Chrome, at("Google/Chrome/User Data"));
            chrome_like(SourceKind::Chromium, at("Chromium/User Data"));
            chrome_like(SourceKind::Brave, at("BraveSoftware/Brave-Browser/User Data"));
            chrome_like(SourceKind::Edge, at("Microsoft/Edge/User Data"));
            firefox_root = dirs.app_data.as_ref().map(|a| a.join("Mozilla/Firefox/Profiles"));
        },
        _ => {
            let config = home.as_ref().map(|h| h.join(".config"));
            let at = |p: &str| config.as_ref().map(|s| s.join(p));
            chrome_like(SourceKind::Chrome, at("google-chrome"));
            chrome_like(SourceKind::Chromium, at("chromium"));
            chrome_like(SourceKind::Brave, at("BraveSoftware/Brave-Browser"));
            chrome_like(SourceKind::Edge, at("microsoft-edge"));
            firefox_root = home.as_ref().map(|h| h.join(".mozilla/firefox"));
        },
    }
    if let Some(places) = firefox_root.as_deref().and_then(latest_firefox_places) {
        out.push(Source {
            kind: SourceKind::Firefox,
            path: places,
        });
    }
    out
}

/// Navegadores instalados neste computador, com favoritos para importar.
pub fn detect() -> Vec<Source> {
    candidates(std::env::consts::OS, &Dirs::from_env())
        .into_iter()
        .filter(|s| s.path.is_file())
        .collect()
}

/// O `places.sqlite` modificado por último entre os perfis do Firefox.
fn latest_firefox_places(root: &Path) -> Option<PathBuf> {
    std::fs::read_dir(root)
        .ok()?
        .flatten()
        .map(|e| e.path().join("places.sqlite"))
        .filter_map(|p| Some((p.metadata().ok()?.modified().ok()?, p)))
        .max_by_key(|(t, _)| *t)
        .map(|(_, p)| p)
}

/// Lê favoritos e (quando houver) histórico da fonte.
pub fn read(source: &Source) -> std::result::Result<Imported, ImportError> {
    let text = |p: &Path| std::fs::read(p).map_err(|e| ImportError::Io(p.to_owned(), e));
    match source.kind {
        SourceKind::Firefox => read_firefox(&source.path),
        SourceKind::Html => Ok(Imported {
            bookmarks: parse_netscape(&String::from_utf8_lossy(&text(&source.path)?)),
            history: Vec::new(),
        }),
        SourceKind::ChromeJson => Ok(Imported {
            bookmarks: parse_chrome_bookmarks(&String::from_utf8_lossy(&text(&source.path)?))?,
            history: Vec::new(),
        }),
        SourceKind::Chrome | SourceKind::Chromium | SourceKind::Brave | SourceKind::Edge => {
            let bookmarks = parse_chrome_bookmarks(&String::from_utf8_lossy(&text(&source.path)?))?;
            let history_db = source.path.with_file_name("History");
            let history = if history_db.is_file() {
                read_chrome_history(&history_db).unwrap_or_else(|e| {
                    eprintln!("histórico de {} ignorado: {e}", source.kind.name());
                    Vec::new()
                })
            } else {
                Vec::new()
            };
            Ok(Imported { bookmarks, history })
        },
    }
}

fn bookmark_url(s: &str) -> Option<Url> {
    Url::parse(s.trim())
        .ok()
        .filter(|u| matches!(u.scheme(), "http" | "https" | "file"))
}

// ---------------------------------------------------------------- Chrome

/// `Bookmarks` do Chrome: a barra de favoritos vai para o topo; "Outros" e
/// "Celular" viram pastas com o nome que o próprio Chrome gravou.
pub fn parse_chrome_bookmarks(json: &str) -> std::result::Result<Vec<Node>, ImportError> {
    let value: serde_json::Value = serde_json::from_str(json.trim_start_matches('\u{feff}'))
        .map_err(|e| ImportError::Format(e.to_string()))?;
    let roots = value
        .get("roots")
        .and_then(|r| r.as_object())
        .ok_or_else(|| ImportError::Format("sem \"roots\"".into()))?;
    let mut out = Vec::new();
    if let Some(bar) = roots.get("bookmark_bar") {
        out.extend(chrome_children(bar, 0));
    }
    for key in ["other", "synced"] {
        if let Some(folder) = roots.get(key) {
            let children = chrome_children(folder, 0);
            if !children.is_empty() {
                out.push(Node::Folder {
                    title: folder["name"].as_str().unwrap_or(key).to_owned(),
                    children,
                });
            }
        }
    }
    Ok(out)
}

fn chrome_children(folder: &serde_json::Value, depth: usize) -> Vec<Node> {
    if depth > MAX_DEPTH {
        return Vec::new();
    }
    let Some(children) = folder.get("children").and_then(|c| c.as_array()) else {
        return Vec::new();
    };
    children
        .iter()
        .filter_map(|c| {
            let title = c["name"].as_str().unwrap_or("").to_owned();
            match c["type"].as_str() {
                Some("url") => Some(Node::Link {
                    title,
                    url: bookmark_url(c["url"].as_str()?)?,
                }),
                Some("folder") => Some(Node::Folder {
                    title,
                    children: chrome_children(c, depth + 1),
                }),
                _ => None,
            }
        })
        .collect()
}

fn read_chrome_history(path: &Path) -> std::result::Result<Vec<Visit>, ImportError> {
    let (_tmp, conn) = open_copy(path)?;
    let mut stmt = conn.prepare(
        "SELECT url, title, visit_count, last_visit_time FROM urls
         WHERE hidden = 0 AND visit_count > 0 ORDER BY last_visit_time DESC LIMIT ?1",
    )?;
    let rows = stmt.query_map([MAX_HISTORY as i64], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, Option<String>>(1)?,
            r.get::<_, i64>(2)?,
            r.get::<_, i64>(3)?,
        ))
    })?;
    Ok(rows
        .flatten()
        .filter_map(|(url, title, count, at)| {
            Some(Visit {
                url: Url::parse(&url).ok().filter(is_recordable)?,
                title: title.unwrap_or_default(),
                visit_count: count.clamp(1, u32::MAX as i64) as u32,
                last_visit: at / 1_000_000 - WEBKIT_EPOCH_OFFSET_SECS,
            })
        })
        .collect())
}

// ---------------------------------------------------------------- Firefox

fn read_firefox(places: &Path) -> std::result::Result<Imported, ImportError> {
    let (_tmp, conn) = open_copy(places)?;
    // (id, pai, tipo, título, url)
    let mut stmt = conn.prepare(
        "SELECT b.id, b.parent, b.type, COALESCE(b.title, ''), p.url, b.guid
         FROM moz_bookmarks b LEFT JOIN moz_places p ON p.id = b.fk
         ORDER BY b.parent, b.position",
    )?;
    type Row = (i64, i64, i64, String, Option<String>, Option<String>);
    let rows: Vec<Row> = stmt
        .query_map([], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?))
        })?
        .collect::<std::result::Result<_, _>>()?;
    let root = rows
        .iter()
        .find(|r| r.5.as_deref() == Some("root________"))
        .map_or(1, |r| r.0);
    let mut by_parent: std::collections::HashMap<i64, Vec<&Row>> = std::collections::HashMap::new();
    for row in &rows {
        by_parent.entry(row.1).or_default().push(row);
    }
    fn build(id: i64, by_parent: &std::collections::HashMap<i64, Vec<&Row>>, depth: usize) -> Vec<Node> {
        if depth > MAX_DEPTH {
            return Vec::new();
        }
        let Some(children) = by_parent.get(&id) else {
            return Vec::new();
        };
        children
            .iter()
            .filter_map(|(cid, _, kind, title, url, _)| match kind {
                1 => Some(Node::Link {
                    title: title.clone(),
                    url: bookmark_url(url.as_deref()?)?,
                }),
                2 => Some(Node::Folder {
                    title: title.clone(),
                    children: build(*cid, by_parent, depth + 1),
                }),
                _ => None,
            })
            .collect()
    }
    // Menu, barra, "outros" e celular vão juntos para o topo; as etiquetas
    // (`tags________`) não são favoritos.
    let mut bookmarks = Vec::new();
    for top in by_parent.get(&root).into_iter().flatten() {
        if top.5.as_deref() == Some("tags________") || top.0 == root {
            continue;
        }
        bookmarks.extend(build(top.0, &by_parent, 0));
    }

    let mut stmt = conn.prepare(
        "SELECT url, COALESCE(title, ''), visit_count, last_visit_date FROM moz_places
         WHERE visit_count > 0 AND hidden = 0 AND last_visit_date IS NOT NULL
         ORDER BY last_visit_date DESC LIMIT ?1",
    )?;
    let history = stmt
        .query_map([MAX_HISTORY as i64], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, i64>(3)?,
            ))
        })?
        .flatten()
        .filter_map(|(url, title, count, at)| {
            Some(Visit {
                url: Url::parse(&url).ok().filter(is_recordable)?,
                title,
                visit_count: count.clamp(1, u32::MAX as i64) as u32,
                last_visit: at / 1_000_000,
            })
        })
        .collect();
    Ok(Imported { bookmarks, history })
}

/// Copia o banco (e o `-wal`) para uma pasta temporária e abre a cópia
/// somente leitura. A pasta é apagada quando o primeiro valor sai de escopo.
fn open_copy(path: &Path) -> std::result::Result<(tempfile::TempDir, Connection), ImportError> {
    let tmp = tempfile::tempdir().map_err(|e| ImportError::Io(path.to_owned(), e))?;
    let copy = tmp.path().join("copia.sqlite");
    std::fs::copy(path, &copy).map_err(|e| ImportError::Io(path.to_owned(), e))?;
    let mut wal = path.as_os_str().to_owned();
    wal.push("-wal");
    let wal = PathBuf::from(wal);
    if wal.is_file() {
        let _ = std::fs::copy(&wal, tmp.path().join("copia.sqlite-wal"));
    }
    let conn = Connection::open_with_flags(
        &copy,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    Ok((tmp, conn))
}

// ---------------------------------------------------------------- HTML

/// HTML de favoritos no formato Netscape (exportado pelo Chrome, Firefox,
/// Safari e Edge). Leitor tolerante: só olha `<H3>`, `<A>` e `<DL>`.
pub fn parse_netscape(html: &str) -> Vec<Node> {
    // Pilha de pastas abertas: (título, filhos). A base é a raiz do arquivo.
    let mut stack: Vec<(Option<String>, Vec<Node>)> = vec![(None, Vec::new())];
    let mut pending_title: Option<String> = None;
    let mut rest = html;
    while let Some(start) = rest.find('<') {
        rest = &rest[start..];
        let Some(end) = rest.find('>') else { break };
        let tag = &rest[1..end];
        let after = &rest[end + 1..];
        let name: String = tag
            .trim_start_matches('/')
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric())
            .collect::<String>()
            .to_ascii_lowercase();
        let closing = tag.starts_with('/');
        match (closing, name.as_str()) {
            (false, "h3") | (false, "h1") => {
                let close = if name == "h3" { "</h3" } else { "</h1" };
                let (text, next) = text_until(after, close);
                if name == "h3" {
                    pending_title = Some(text);
                }
                rest = next;
                continue;
            },
            (false, "a") => {
                let href = attribute(tag, "href");
                let (text, next) = text_until(after, "</a");
                if let Some(url) = href.as_deref().and_then(bookmark_url)
                    && let Some((_, children)) = stack.last_mut()
                {
                    children.push(Node::Link { title: text, url });
                }
                rest = next;
                continue;
            },
            (false, "dl") => {
                if stack.len() <= MAX_DEPTH {
                    stack.push((pending_title.take(), Vec::new()));
                }
            },
            (true, "dl") if stack.len() > 1 => {
                let (title, children) = stack.pop().unwrap_or_default();
                if let Some(parent) = stack.last_mut() {
                    match title {
                        Some(title) => parent.1.push(Node::Folder { title, children }),
                        // `<DL>` sem título (a lista da raiz): sobe os itens.
                        None => parent.1.extend(children),
                    }
                }
            },
            _ => {},
        }
        rest = after;
    }
    // Arquivo truncado: fecha o que ficou aberto.
    while stack.len() > 1 {
        let (title, children) = stack.pop().unwrap_or_default();
        if let Some(parent) = stack.last_mut() {
            match title {
                Some(title) => parent.1.push(Node::Folder { title, children }),
                None => parent.1.extend(children),
            }
        }
    }
    stack.pop().map(|(_, c)| c).unwrap_or_default()
}

/// Texto até a tag de fechamento `close` (sem `>`, minúsculas); devolve o
/// texto sem tags e com entidades decodificadas, e o resto depois da tag.
fn text_until<'a>(s: &'a str, close: &str) -> (String, &'a str) {
    let lower = s.to_ascii_lowercase();
    let (inner, next) = match lower.find(close) {
        Some(i) => {
            let after = s[i..].find('>').map_or(s.len(), |j| i + j + 1);
            (&s[..i], &s[after..])
        },
        None => (s, ""),
    };
    let mut text = String::new();
    let mut in_tag = false;
    for c in inner.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            c if !in_tag => text.push(c),
            _ => {},
        }
    }
    (decode_entities(text.trim()), next)
}

/// Valor do atributo `name` dentro de uma tag (sem `<`/`>`).
fn attribute(tag: &str, name: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let mut from = 0;
    while let Some(i) = lower[from..].find(name) {
        let at = from + i;
        from = at + name.len();
        let before_ok = at == 0 || lower.as_bytes()[at - 1].is_ascii_whitespace();
        let rest = lower[from..].trim_start();
        if !before_ok || !rest.starts_with('=') {
            continue;
        }
        let value_start = tag.len() - rest.len() + 1;
        let value = tag[value_start..].trim_start();
        let raw = match value.chars().next() {
            Some(q @ ('"' | '\'')) => value[1..].split(q).next().unwrap_or(""),
            _ => value.split(|c: char| c.is_whitespace()).next().unwrap_or(""),
        };
        return Some(decode_entities(raw));
    }
    None
}

fn decode_entities(s: &str) -> String {
    if !s.contains('&') {
        return s.to_owned();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let Some(end) = rest[..rest.len().min(12)].find(';') else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let entity = &rest[1..end];
        let decoded = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some('\u{a0}'),
            e if e.starts_with("#x") || e.starts_with("#X") => {
                u32::from_str_radix(&e[2..], 16).ok().and_then(char::from_u32)
            },
            e if e.starts_with('#') => e[1..].parse().ok().and_then(char::from_u32),
            _ => None,
        };
        match decoded {
            Some(c) => {
                out.push(c);
                rest = &rest[end + 1..];
            },
            None => {
                out.push('&');
                rest = &rest[1..];
            },
        }
    }
    out.push_str(rest);
    out
}

// ---------------------------------------------------------------- Gravação

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ImportStats {
    pub bookmarks: usize,
    pub folders: usize,
    /// Favoritos que já existiam (mesma URL) e foram pulados.
    pub duplicates: usize,
    pub history: usize,
}

impl Store {
    /// Grava os favoritos numa pasta nova `folder_title` (na raiz) e junta o
    /// histórico ao existente, tudo numa transação.
    pub fn import(&self, folder_title: &str, data: &Imported) -> Result<ImportStats> {
        let tx = self.conn.unchecked_transaction()?;
        let mut stats = ImportStats::default();
        if !data.bookmarks.is_empty() {
            let position: i64 = tx.query_row(
                "SELECT COALESCE(MAX(position) + 1, 0) FROM bookmarks WHERE parent_id IS NULL",
                [],
                |r| r.get(0),
            )?;
            tx.execute(
                "INSERT INTO bookmarks (parent_id, position, title, url, created_at) VALUES (NULL, ?1, ?2, NULL, ?3)",
                params![position, folder_title, now_secs()],
            )?;
            let folder = tx.last_insert_rowid();
            stats.folders += 1;
            insert_nodes(&tx, folder, &data.bookmarks, &mut stats)?;
        }
        let now = now_secs();
        for v in &data.history {
            if !is_recordable(&v.url) {
                continue;
            }
            let last = v.last_visit.clamp(0, now);
            tx.execute(
                "INSERT INTO places (url, title, visit_count, last_visit) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(url) DO UPDATE SET
                    title = CASE WHEN places.title = '' THEN excluded.title ELSE places.title END,
                    visit_count = MAX(places.visit_count, excluded.visit_count),
                    last_visit = MAX(places.last_visit, excluded.last_visit)",
                params![v.url.as_str(), v.title, v.visit_count, last],
            )?;
            let place_id: i64 =
                tx.query_row("SELECT id FROM places WHERE url = ?1", [v.url.as_str()], |r| {
                    r.get(0)
                })?;
            tx.execute(
                "INSERT INTO visits (place_id, visited_at, typed) VALUES (?1, ?2, 0)",
                params![place_id, last],
            )?;
            Self::update_frecency(&tx, place_id, now)?;
            stats.history += 1;
        }
        tx.commit()?;
        Ok(stats)
    }
}

fn insert_nodes(conn: &Connection, parent: i64, nodes: &[Node], stats: &mut ImportStats) -> Result<()> {
    let now = now_secs();
    for (position, node) in nodes.iter().enumerate() {
        match node {
            Node::Folder { title, children } => {
                conn.execute(
                    "INSERT INTO bookmarks (parent_id, position, title, url, created_at) VALUES (?1, ?2, ?3, NULL, ?4)",
                    params![parent, position as i64, title, now],
                )?;
                stats.folders += 1;
                insert_nodes(conn, conn.last_insert_rowid(), children, stats)?;
            },
            Node::Link { title, url } => {
                let exists: bool = conn.query_row(
                    "SELECT EXISTS(SELECT 1 FROM bookmarks WHERE url = ?1)",
                    [url.as_str()],
                    |r| r.get(0),
                )?;
                if exists {
                    stats.duplicates += 1;
                    continue;
                }
                conn.execute(
                    "INSERT INTO bookmarks (parent_id, position, title, url, created_at) VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![parent, position as i64, title, url.as_str(), now],
                )?;
                stats.bookmarks += 1;
            },
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const CHROME: &str = r#"{
      "checksum": "x", "version": 1,
      "roots": {
        "bookmark_bar": {"children": [
          {"type": "url", "name": "Servo", "url": "https://servo.org/"},
          {"type": "folder", "name": "Rust", "children": [
            {"type": "url", "name": "Docs", "url": "https://doc.rust-lang.org/"},
            {"type": "url", "name": "Bookmarklet", "url": "javascript:alert(1)"}
          ]}
        ], "name": "Barra de favoritos", "type": "folder"},
        "other": {"children": [{"type": "url", "name": "Wiki", "url": "https://pt.wikipedia.org/"}], "name": "Outros favoritos", "type": "folder"},
        "synced": {"children": [], "name": "Favoritos do celular", "type": "folder"}
      }
    }"#;

    fn titles(nodes: &[Node]) -> Vec<String> {
        nodes
            .iter()
            .map(|n| match n {
                Node::Folder { title, children } => format!("{title}/{}", titles(children).join(",")),
                Node::Link { title, .. } => title.clone(),
            })
            .collect()
    }

    #[test]
    fn parses_chrome_json() {
        let nodes = parse_chrome_bookmarks(CHROME).unwrap();
        assert_eq!(titles(&nodes), ["Servo", "Rust/Docs", "Outros favoritos/Wiki"]);
        assert!(parse_chrome_bookmarks("{}").is_err());
        assert!(parse_chrome_bookmarks("não é json").is_err());
    }

    #[test]
    fn parses_netscape_html() {
        let html = r#"<!DOCTYPE NETSCAPE-Bookmark-file-1>
<META HTTP-EQUIV="Content-Type" CONTENT="text/html; charset=UTF-8">
<TITLE>Bookmarks</TITLE>
<H1>Bookmarks</H1>
<DL><p>
    <DT><H3 ADD_DATE="1" PERSONAL_TOOLBAR_FOLDER="true">Barra &amp; cia</H3>
    <DL><p>
        <DT><A HREF="https://servo.org/" ADD_DATE="1">Servo <b>web</b></A>
        <DT><A href='https://exemplo.com/?a=1&amp;b=2'>Exemplo</A>
        <DT><A HREF="javascript:void(0)">JS</A>
    </DL><p>
    <DT><A HREF=https://sem-aspas.com/ ICON="data:x">Sem aspas &#233;</A>
</DL><p>"#;
        let nodes = parse_netscape(html);
        assert_eq!(titles(&nodes), ["Barra & cia/Servo web,Exemplo", "Sem aspas é"]);
        let Node::Folder { children, .. } = &nodes[0] else {
            panic!()
        };
        let Node::Link { url, .. } = &children[1] else {
            panic!()
        };
        assert_eq!(url.as_str(), "https://exemplo.com/?a=1&b=2");
        // Truncado ou lixo: não trava nem entra em pânico.
        assert_eq!(
            titles(&parse_netscape(
                "<DL><DT><H3>A</H3><DL><DT><A HREF=\"https://a.com/\">a"
            ))
            .len(),
            1
        );
        assert!(parse_netscape("<<<>>>&&&;").is_empty());
    }

    #[test]
    fn imports_into_a_folder_skipping_duplicates() {
        let store = Store::in_memory().unwrap();
        store
            .add_bookmark(None, "Já tinha", Some(&Url::parse("https://servo.org/").unwrap()))
            .unwrap();
        let data = Imported {
            bookmarks: parse_chrome_bookmarks(CHROME).unwrap(),
            history: vec![Visit {
                url: Url::parse("https://github.com/").unwrap(),
                title: "GitHub".into(),
                visit_count: 40,
                last_visit: now_secs() - 3600,
            }],
        };
        let stats = store.import("Importados do Chrome", &data).unwrap();
        assert_eq!(
            stats,
            ImportStats {
                bookmarks: 2,
                folders: 3,
                duplicates: 1,
                history: 1
            }
        );
        let root = store.bookmarks_in(None).unwrap();
        assert_eq!(root.len(), 2);
        assert_eq!(root[1].title, "Importados do Chrome");
        let inside = store.bookmarks_in(Some(root[1].id)).unwrap();
        assert_eq!(
            inside.iter().map(|b| b.title.as_str()).collect::<Vec<_>>(),
            ["Rust", "Outros favoritos"]
        );
        let h = store.history(None, 10).unwrap();
        assert_eq!((h[0].title.as_str(), h[0].visit_count), ("GitHub", 40));
        assert_eq!(
            store.suggest("git", 5).unwrap()[0].url.as_str(),
            "https://github.com/"
        );
    }

    #[test]
    fn reads_firefox_places_from_a_copy() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("places.sqlite");
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(
            "CREATE TABLE moz_places (id INTEGER PRIMARY KEY, url TEXT, title TEXT, visit_count INTEGER,
                 hidden INTEGER DEFAULT 0, last_visit_date INTEGER);
             CREATE TABLE moz_bookmarks (id INTEGER PRIMARY KEY, type INTEGER, fk INTEGER, parent INTEGER,
                 position INTEGER, title TEXT, guid TEXT);
             INSERT INTO moz_places VALUES (1, 'https://mozilla.org/', 'Mozilla', 3, 0, 1700000000000000);
             INSERT INTO moz_places VALUES (2, 'https://servo.org/', 'Servo', 0, 0, NULL);
             INSERT INTO moz_places VALUES (3, 'place:tag=x', NULL, 1, 0, 1700000000000000);
             INSERT INTO moz_bookmarks VALUES (1, 2, NULL, 0, 0, '', 'root________');
             INSERT INTO moz_bookmarks VALUES (2, 2, NULL, 1, 0, 'menu', 'menu________');
             INSERT INTO moz_bookmarks VALUES (3, 2, NULL, 1, 1, 'toolbar', 'toolbar_____');
             INSERT INTO moz_bookmarks VALUES (4, 2, NULL, 1, 2, 'tags', 'tags________');
             INSERT INTO moz_bookmarks VALUES (5, 1, 2, 3, 0, 'Servo', 'a');
             INSERT INTO moz_bookmarks VALUES (6, 2, NULL, 2, 0, 'Pasta', 'b');
             INSERT INTO moz_bookmarks VALUES (7, 1, 1, 6, 0, 'Mozilla', 'c');
             INSERT INTO moz_bookmarks VALUES (8, 3, NULL, 6, 1, '', 'd');
             INSERT INTO moz_bookmarks VALUES (9, 2, NULL, 4, 0, 'etiqueta', 'e');",
        )
        .unwrap();
        // O Firefox aberto mantém o banco em uso: a leitura não pode depender disso.
        let source = Source::from_file(&path).unwrap();
        assert_eq!(source.kind, SourceKind::Firefox);
        let data = read(&source).unwrap();
        assert_eq!(titles(&data.bookmarks), ["Pasta/Mozilla", "Servo"]);
        assert_eq!(data.history.len(), 1);
        assert_eq!(data.history[0].last_visit, 1_700_000_000);
        drop(conn);
    }

    #[test]
    fn recognizes_files_by_content() {
        let dir = tempfile::tempdir().unwrap();
        let json = dir.path().join("Bookmarks");
        std::fs::write(&json, CHROME).unwrap();
        assert_eq!(Source::from_file(&json).unwrap().kind, SourceKind::ChromeJson);
        let html = dir.path().join("favoritos.html");
        std::fs::write(&html, "<!DOCTYPE NETSCAPE-Bookmark-file-1><DL></DL>").unwrap();
        assert_eq!(Source::from_file(&html).unwrap().kind, SourceKind::Html);
        let other = dir.path().join("x.txt");
        std::fs::write(&other, "olá").unwrap();
        assert!(Source::from_file(&other).is_none());
        assert!(Source::from_file(&dir.path().join("nao-existe")).is_none());
    }

    #[test]
    fn lists_candidate_paths_per_os() {
        let dirs = Dirs {
            home: Some("/home/eu".into()),
            local_app_data: Some("C:/Users/eu/AppData/Local".into()),
            app_data: None,
        };
        let mac = candidates("macos", &dirs);
        assert_eq!(
            mac[0].path,
            Path::new("/home/eu/Library/Application Support/Google/Chrome/Default/Bookmarks")
        );
        let win = candidates("windows", &dirs);
        assert_eq!(
            win[0].path,
            Path::new("C:/Users/eu/AppData/Local/Google/Chrome/User Data/Default/Bookmarks")
        );
        let linux = candidates("linux", &dirs);
        assert_eq!(
            linux[0].path,
            Path::new("/home/eu/.config/google-chrome/Default/Bookmarks")
        );
        assert_eq!(linux.len(), 4);
    }
}
