//! Armazenamento persistente do perfil: histórico e favoritos.
//!
//! Um único arquivo SQLite por perfil, em modo WAL, com migrações
//! versionadas por `PRAGMA user_version`. As sugestões da omnibox usam
//! *frecência* (frequência × recência), o mesmo princípio do Firefox.

pub mod import;

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OptionalExtension, params};
use url::Url;

#[derive(Debug, thiserror::Error)]
pub enum StorageError {
    #[error("erro no banco de dados: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("URL inválida armazenada: {0}")]
    BadUrl(String),
}

pub type Result<T> = std::result::Result<T, StorageError>;

/// Migrações em ordem. Nunca altere uma migração publicada: acrescente outra.
const MIGRATIONS: &[&str] = &[
    // v1
    "CREATE TABLE places (
        id INTEGER PRIMARY KEY,
        url TEXT NOT NULL UNIQUE,
        title TEXT NOT NULL DEFAULT '',
        visit_count INTEGER NOT NULL DEFAULT 0,
        typed_count INTEGER NOT NULL DEFAULT 0,
        last_visit INTEGER NOT NULL DEFAULT 0,
        frecency REAL NOT NULL DEFAULT 0
     );
     CREATE TABLE visits (
        id INTEGER PRIMARY KEY,
        place_id INTEGER NOT NULL REFERENCES places(id) ON DELETE CASCADE,
        visited_at INTEGER NOT NULL,
        typed INTEGER NOT NULL DEFAULT 0
     );
     CREATE INDEX visits_time ON visits(visited_at);
     CREATE INDEX places_frecency ON places(frecency DESC);
     CREATE TABLE bookmarks (
        id INTEGER PRIMARY KEY,
        parent_id INTEGER REFERENCES bookmarks(id) ON DELETE CASCADE,
        position INTEGER NOT NULL DEFAULT 0,
        title TEXT NOT NULL,
        url TEXT,
        created_at INTEGER NOT NULL
     );
     CREATE INDEX bookmarks_parent ON bookmarks(parent_id, position);
     CREATE INDEX bookmarks_url ON bookmarks(url);",
];

#[derive(Clone, Debug, PartialEq)]
pub struct HistoryEntry {
    pub url: Url,
    pub title: String,
    pub visit_count: u32,
    pub last_visit: i64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Suggestion {
    pub url: Url,
    pub title: String,
    pub bookmarked: bool,
    pub score: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Bookmark {
    pub id: i64,
    pub parent_id: Option<i64>,
    pub title: String,
    /// `None` para pastas.
    pub url: Option<Url>,
}

pub struct Store {
    conn: Connection,
}

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Peso de uma visita conforme a idade (em dias), como o "frecency" do Firefox.
fn recency_weight(age_secs: i64) -> f64 {
    let days = age_secs.max(0) as f64 / 86_400.0;
    match days {
        d if d <= 4.0 => 100.0,
        d if d <= 14.0 => 70.0,
        d if d <= 31.0 => 50.0,
        d if d <= 90.0 => 30.0,
        _ => 10.0,
    }
}

fn parse_url(s: String) -> Result<Url> {
    Url::parse(&s).map_err(|_| StorageError::BadUrl(s))
}

/// Só guardamos no histórico o que faz sentido revisitar.
fn is_recordable(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https" | "file")
}

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        Self::init(Connection::open(path)?)
    }

    /// Banco em memória (janelas privativas e testes).
    pub fn in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> Result<Self> {
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA foreign_keys = ON;",
        )?;
        let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        for (i, migration) in MIGRATIONS.iter().enumerate().skip(version.max(0) as usize) {
            let tx = conn.unchecked_transaction()?;
            tx.execute_batch(migration)?;
            tx.pragma_update(None, "user_version", (i + 1) as i64)?;
            tx.commit()?;
        }
        Ok(Store { conn })
    }

    pub fn schema_version(&self) -> Result<usize> {
        let v: i64 = self.conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        Ok(v.max(0) as usize)
    }

    // ---------- Histórico ----------

    /// Registra uma visita. `typed` = o usuário digitou o endereço.
    pub fn record_visit(&self, url: &Url, title: Option<&str>, typed: bool) -> Result<()> {
        self.record_visit_at(url, title, typed, now_secs())
    }

    pub fn record_visit_at(&self, url: &Url, title: Option<&str>, typed: bool, at: i64) -> Result<()> {
        if !is_recordable(url) {
            return Ok(());
        }
        let tx = self.conn.unchecked_transaction()?;
        tx.execute(
            "INSERT INTO places (url, title) VALUES (?1, COALESCE(?2, ''))
             ON CONFLICT(url) DO UPDATE SET title = COALESCE(?2, places.title)",
            params![url.as_str(), title],
        )?;
        let place_id: i64 = tx.query_row("SELECT id FROM places WHERE url = ?1", [url.as_str()], |r| {
            r.get(0)
        })?;
        tx.execute(
            "INSERT INTO visits (place_id, visited_at, typed) VALUES (?1, ?2, ?3)",
            params![place_id, at, typed],
        )?;
        tx.execute(
            "UPDATE places SET visit_count = visit_count + 1,
                               typed_count = typed_count + ?2,
                               last_visit = MAX(last_visit, ?3)
             WHERE id = ?1",
            params![place_id, typed as i64, at],
        )?;
        Self::update_frecency(&tx, place_id, at)?;
        tx.commit()?;
        Ok(())
    }

    fn update_frecency(conn: &Connection, place_id: i64, now: i64) -> Result<()> {
        // Amostra das 10 visitas mais recentes, ponderadas pela idade;
        // visitas digitadas valem o dobro.
        let mut stmt = conn.prepare_cached(
            "SELECT visited_at, typed FROM visits WHERE place_id = ?1
             ORDER BY visited_at DESC LIMIT 10",
        )?;
        let samples = stmt
            .query_map([place_id], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, bool>(1)?)))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let total: i64 = conn.query_row("SELECT visit_count FROM places WHERE id = ?1", [place_id], |r| {
            r.get(0)
        })?;
        if samples.is_empty() {
            return Ok(());
        }
        let points: f64 = samples
            .iter()
            .map(|(at, typed)| recency_weight(now - at) * if *typed { 2.0 } else { 1.0 })
            .sum();
        let frecency = total as f64 * points / samples.len() as f64;
        conn.execute(
            "UPDATE places SET frecency = ?2 WHERE id = ?1",
            params![place_id, frecency],
        )?;
        Ok(())
    }

    pub fn set_title(&self, url: &Url, title: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE places SET title = ?2 WHERE url = ?1",
            params![url.as_str(), title],
        )?;
        Ok(())
    }

    /// Histórico mais recente primeiro, com busca opcional por texto.
    pub fn history(&self, query: Option<&str>, limit: usize) -> Result<Vec<HistoryEntry>> {
        let pattern = format!("%{}%", escape_like(query.unwrap_or("")));
        let mut stmt = self.conn.prepare_cached(
            "SELECT url, title, visit_count, last_visit FROM places
             WHERE visit_count > 0 AND (url LIKE ?1 ESCAPE '\\' OR title LIKE ?1 ESCAPE '\\')
             ORDER BY last_visit DESC LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![pattern, limit as i64], |r| {
            Ok((r.get::<_, String>(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })?;
        rows.map(|row| {
            let (url, title, visit_count, last_visit) = row?;
            Ok(HistoryEntry {
                url: parse_url(url)?,
                title,
                visit_count,
                last_visit,
            })
        })
        .collect()
    }

    /// Apaga o histórico a partir de `since` (segundos Unix). `0` apaga tudo.
    pub fn clear_history_since(&self, since: i64) -> Result<usize> {
        let tx = self.conn.unchecked_transaction()?;
        let removed = tx.execute("DELETE FROM visits WHERE visited_at >= ?1", [since])?;
        tx.execute_batch(
            "UPDATE places SET
                visit_count = (SELECT COUNT(*) FROM visits v WHERE v.place_id = places.id),
                last_visit = COALESCE((SELECT MAX(visited_at) FROM visits v WHERE v.place_id = places.id), 0);
             DELETE FROM places WHERE visit_count = 0
                AND url NOT IN (SELECT url FROM bookmarks WHERE url IS NOT NULL);
             UPDATE places SET frecency = 0 WHERE visit_count = 0;",
        )?;
        tx.commit()?;
        Ok(removed)
    }

    pub fn delete_url(&self, url: &Url) -> Result<()> {
        self.conn
            .execute("DELETE FROM places WHERE url = ?1", [url.as_str()])?;
        Ok(())
    }

    // ---------- Omnibox ----------

    /// Sugestões para o texto digitado: prefixo de host primeiro, depois
    /// correspondência em qualquer parte da URL ou título; ordenado por frecência.
    pub fn suggest(&self, input: &str, limit: usize) -> Result<Vec<Suggestion>> {
        let input = input.trim().to_lowercase();
        if input.is_empty() {
            return Ok(Vec::new());
        }
        let escaped = escape_like(&input);
        let anywhere = format!("%{escaped}%");
        let host_prefix_https = format!("https://{escaped}%");
        let host_prefix_www = format!("https://www.{escaped}%");
        let host_prefix_http = format!("http://{escaped}%");
        let mut stmt = self.conn.prepare_cached(
            "SELECT p.url, p.title,
                    EXISTS(SELECT 1 FROM bookmarks b WHERE b.url = p.url) AS bm,
                    p.frecency
                      * (CASE WHEN p.url LIKE ?2 ESCAPE '\\' OR p.url LIKE ?3 ESCAPE '\\'
                                OR p.url LIKE ?4 ESCAPE '\\' THEN 4.0 ELSE 1.0 END)
                      + (CASE WHEN EXISTS(SELECT 1 FROM bookmarks b WHERE b.url = p.url)
                              THEN 500.0 ELSE 0.0 END) AS score
             FROM places p
             WHERE lower(p.url) LIKE ?1 ESCAPE '\\' OR lower(p.title) LIKE ?1 ESCAPE '\\'
             ORDER BY score DESC LIMIT ?5",
        )?;
        let rows = stmt.query_map(
            params![
                anywhere,
                host_prefix_https,
                host_prefix_www,
                host_prefix_http,
                limit as i64
            ],
            |r| Ok((r.get::<_, String>(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )?;
        rows.map(|row| {
            let (url, title, bookmarked, score) = row?;
            Ok(Suggestion {
                url: parse_url(url)?,
                title,
                bookmarked,
                score,
            })
        })
        .collect()
    }

    /// Sites mais visitados (página de nova aba).
    pub fn top_sites(&self, limit: usize) -> Result<Vec<HistoryEntry>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT url, title, visit_count, last_visit FROM places
             WHERE visit_count > 0 ORDER BY frecency DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map([limit as i64], |r| {
            Ok((r.get::<_, String>(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })?;
        rows.map(|row| {
            let (url, title, visit_count, last_visit) = row?;
            Ok(HistoryEntry {
                url: parse_url(url)?,
                title,
                visit_count,
                last_visit,
            })
        })
        .collect()
    }

    // ---------- Favoritos ----------

    pub fn add_bookmark(&self, parent_id: Option<i64>, title: &str, url: Option<&Url>) -> Result<i64> {
        let position: i64 = self.conn.query_row(
            "SELECT COALESCE(MAX(position) + 1, 0) FROM bookmarks WHERE parent_id IS ?1",
            [parent_id],
            |r| r.get(0),
        )?;
        self.conn.execute(
            "INSERT INTO bookmarks (parent_id, position, title, url, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![parent_id, position, title, url.map(Url::as_str), now_secs()],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn bookmark_for(&self, url: &Url) -> Result<Option<i64>> {
        Ok(self
            .conn
            .query_row(
                "SELECT id FROM bookmarks WHERE url = ?1 LIMIT 1",
                [url.as_str()],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// Alterna o favorito da URL (botão de estrela). Retorna se ficou favoritada.
    pub fn toggle_bookmark(&self, url: &Url, title: &str) -> Result<bool> {
        match self.bookmark_for(url)? {
            Some(id) => {
                self.remove_bookmark(id)?;
                Ok(false)
            },
            None => {
                self.add_bookmark(None, title, Some(url))?;
                Ok(true)
            },
        }
    }

    pub fn remove_bookmark(&self, id: i64) -> Result<()> {
        self.conn.execute("DELETE FROM bookmarks WHERE id = ?1", [id])?;
        Ok(())
    }

    pub fn bookmarks_in(&self, parent_id: Option<i64>) -> Result<Vec<Bookmark>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT id, parent_id, title, url FROM bookmarks WHERE parent_id IS ?1 ORDER BY position",
        )?;
        let rows = stmt.query_map([parent_id], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get::<_, Option<String>>(3)?,
            ))
        })?;
        rows.map(|row| {
            let (id, parent_id, title, url) = row?;
            Ok(Bookmark {
                id,
                parent_id,
                title,
                url: url.map(parse_url).transpose()?,
            })
        })
        .collect()
    }
}

fn escape_like(s: &str) -> String {
    s.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u(s: &str) -> Url {
        Url::parse(s).unwrap()
    }

    #[test]
    fn migrations_apply_once() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("h.sqlite");
        assert_eq!(
            Store::open(&path).unwrap().schema_version().unwrap(),
            MIGRATIONS.len()
        );
        assert_eq!(
            Store::open(&path).unwrap().schema_version().unwrap(),
            MIGRATIONS.len()
        );
    }

    #[test]
    fn visits_accumulate() {
        let s = Store::in_memory().unwrap();
        let url = u("https://exemplo.com/");
        s.record_visit(&url, Some("Exemplo"), true).unwrap();
        s.record_visit(&url, None, false).unwrap();
        let h = s.history(None, 10).unwrap();
        assert_eq!(h.len(), 1);
        assert_eq!(h[0].visit_count, 2);
        assert_eq!(h[0].title, "Exemplo");
    }

    #[test]
    fn internal_pages_are_not_recorded() {
        let s = Store::in_memory().unwrap();
        s.record_visit(&u("arara://newtab"), None, false).unwrap();
        s.record_visit(&u("about:blank"), None, false).unwrap();
        assert!(s.history(None, 10).unwrap().is_empty());
    }

    #[test]
    fn suggestions_rank_frequent_and_recent_first() {
        let s = Store::in_memory().unwrap();
        let now = now_secs();
        let old = now - 200 * 86_400;
        s.record_visit_at(&u("https://github.com/"), Some("GitHub"), true, now)
            .unwrap();
        s.record_visit_at(&u("https://github.com/"), None, false, now)
            .unwrap();
        s.record_visit_at(&u("https://gitlab.com/"), Some("GitLab"), false, old)
            .unwrap();
        s.record_visit_at(&u("https://exemplo.com/git"), Some("x"), false, now)
            .unwrap();
        let sugg = s.suggest("git", 10).unwrap();
        assert_eq!(sugg[0].url.as_str(), "https://github.com/");
        assert_eq!(sugg.len(), 3);
        // LIKE com caracteres especiais não vira curinga.
        assert!(s.suggest("%", 10).unwrap().is_empty());
    }

    #[test]
    fn bookmarks_boost_suggestions_and_toggle() {
        let s = Store::in_memory().unwrap();
        let a = u("https://a-site.com/");
        let b = u("https://b-site.com/");
        for _ in 0..5 {
            s.record_visit(&a, Some("A site"), false).unwrap();
        }
        s.record_visit(&b, Some("B site"), false).unwrap();
        assert!(s.toggle_bookmark(&b, "B site").unwrap());
        let sugg = s.suggest("site", 10).unwrap();
        assert_eq!(sugg[0].url, b);
        assert!(sugg[0].bookmarked);
        assert!(!s.toggle_bookmark(&b, "B site").unwrap());
        assert!(s.bookmark_for(&b).unwrap().is_none());
    }

    #[test]
    fn bookmark_folders() {
        let s = Store::in_memory().unwrap();
        let folder = s.add_bookmark(None, "Rust", None).unwrap();
        s.add_bookmark(Some(folder), "Servo", Some(&u("https://servo.org/")))
            .unwrap();
        s.add_bookmark(Some(folder), "Docs", Some(&u("https://doc.rust-lang.org/")))
            .unwrap();
        let children = s.bookmarks_in(Some(folder)).unwrap();
        assert_eq!(
            children.iter().map(|b| b.title.as_str()).collect::<Vec<_>>(),
            ["Servo", "Docs"]
        );
        s.remove_bookmark(folder).unwrap();
        assert!(s.bookmarks_in(Some(folder)).unwrap().is_empty());
    }

    #[test]
    fn clear_history_keeps_older_visits() {
        let s = Store::in_memory().unwrap();
        let now = now_secs();
        s.record_visit_at(&u("https://velho.com/"), None, false, now - 10_000)
            .unwrap();
        s.record_visit_at(&u("https://novo.com/"), None, false, now)
            .unwrap();
        s.clear_history_since(now - 60).unwrap();
        let h = s.history(None, 10).unwrap();
        assert_eq!(h.len(), 1);
        assert_eq!(h[0].url.as_str(), "https://velho.com/");
        s.clear_history_since(0).unwrap();
        assert!(s.history(None, 10).unwrap().is_empty());
    }
}
