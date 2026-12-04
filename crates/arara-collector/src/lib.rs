//! Servidor de lançamentos do Arara.
//!
//! - `POST /v1/crash`: recebe um relatório de travamento (JSON no formato de
//!   `arara_core::CrashReport`, até 256 KB) e grava em
//!   `<dados>/crashes/<AAAA-MM-DD>/<hora>-<n>.json`. O IP do remetente não é
//!   gravado: fica só na memória, para limitar a taxa (30 por hora).
//! - `GET /updates/<arquivo>`: serve manifestos e pacotes de atualização de
//!   uma pasta (gerados por `arara-update-tool`). O navegador verifica a
//!   assinatura Ed25519 e o SHA-256, então este servidor não precisa ser
//!   confiável, só disponível.
//! - `GET /healthz`.
//!
//! TLS fica com um proxy reverso (Caddy, nginx) na frente.

use std::collections::HashMap;
use std::convert::Infallible;
use std::net::{IpAddr, SocketAddr};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use http_body_util::{BodyExt, Full, Limited};
use hyper::body::{Bytes, Incoming};
use hyper::{Method, Request, Response, StatusCode};

pub const MAX_REPORT_BYTES: usize = 256 * 1024;
pub const RATE_LIMIT: usize = 30;
pub const RATE_WINDOW: Duration = Duration::from_secs(3600);

#[derive(Clone, Debug)]
pub struct Config {
    pub data_dir: PathBuf,
    pub updates_dir: Option<PathBuf>,
}

pub struct Collector {
    config: Config,
    recent: Mutex<HashMap<IpAddr, Vec<Instant>>>,
    counter: AtomicU64,
}

type Reply = Response<Full<Bytes>>;

fn reply(status: StatusCode, body: impl Into<Bytes>) -> Reply {
    let mut r = Response::new(Full::new(body.into()));
    *r.status_mut() = status;
    r.headers_mut().insert(
        "content-type",
        "text/plain; charset=utf-8".parse().expect("cabeçalho válido"),
    );
    r
}

impl Collector {
    pub fn new(config: Config) -> Arc<Self> {
        Arc::new(Collector {
            config,
            recent: Mutex::new(HashMap::new()),
            counter: AtomicU64::new(0),
        })
    }

    /// Registra um envio de `ip`; `false` se passou do limite.
    fn allow(&self, ip: IpAddr) -> bool {
        let Ok(mut recent) = self.recent.lock() else {
            return false;
        };
        let now = Instant::now();
        // Esquece quem não envia há mais de uma janela (o mapa não cresce sem fim).
        recent.retain(|_, times| times.last().is_some_and(|t| now.duration_since(*t) < RATE_WINDOW));
        let times = recent.entry(ip).or_default();
        times.retain(|t| now.duration_since(*t) < RATE_WINDOW);
        if times.len() >= RATE_LIMIT {
            return false;
        }
        times.push(now);
        true
    }

    pub async fn handle(self: Arc<Self>, req: Request<Incoming>, peer: IpAddr) -> Result<Reply, Infallible> {
        let path = req.uri().path().to_owned();
        let method = req.method().clone();
        let response = match (&method, path.as_str()) {
            (&Method::GET, "/healthz") => reply(StatusCode::OK, "ok"),
            (&Method::POST, "/v1/crash") => self.crash(req, peer).await,
            (&Method::GET | &Method::HEAD, p) if p.starts_with("/updates/") => self.update_file(p).await,
            _ => reply(StatusCode::NOT_FOUND, "não encontrado"),
        };
        tracing::info!("{method} {path} -> {}", response.status().as_u16());
        Ok(response)
    }

    async fn crash(&self, req: Request<Incoming>, peer: IpAddr) -> Reply {
        if !self.allow(peer) {
            return reply(StatusCode::TOO_MANY_REQUESTS, "limite de envios atingido");
        }
        let body = match Limited::new(req.into_body(), MAX_REPORT_BYTES).collect().await {
            Ok(b) => b.to_bytes(),
            Err(_) => return reply(StatusCode::PAYLOAD_TOO_LARGE, "relatório grande demais"),
        };
        let report: arara_core::CrashReport = match serde_json::from_slice(&body) {
            Ok(r) => r,
            Err(e) => return reply(StatusCode::BAD_REQUEST, format!("relatório inválido: {e}")),
        };
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let dir = self.config.data_dir.join("crashes").join(day(now));
        let n = self.counter.fetch_add(1, Ordering::Relaxed);
        let file = dir.join(format!("{now}-{}-{n}.json", std::process::id()));
        // Regrava a partir do tipo: campos desconhecidos não chegam ao disco.
        let data = match serde_json::to_vec_pretty(&report) {
            Ok(d) => d,
            Err(_) => return reply(StatusCode::INTERNAL_SERVER_ERROR, "erro interno"),
        };
        let write = async {
            tokio::fs::create_dir_all(&dir).await?;
            tokio::fs::write(&file, data).await
        };
        match write.await {
            Ok(()) => reply(StatusCode::ACCEPTED, "recebido"),
            Err(e) => {
                tracing::error!("não foi possível gravar {}: {e}", file.display());
                reply(StatusCode::INTERNAL_SERVER_ERROR, "erro interno")
            },
        }
    }

    async fn update_file(&self, path: &str) -> Reply {
        let Some(root) = &self.config.updates_dir else {
            return reply(StatusCode::NOT_FOUND, "não encontrado");
        };
        let Some(file) = safe_join(root, &path["/updates/".len()..]) else {
            return reply(StatusCode::BAD_REQUEST, "caminho inválido");
        };
        match tokio::fs::read(&file).await {
            Ok(data) => {
                let ctype = if file.extension().is_some_and(|e| e == "json") {
                    "application/json"
                } else {
                    "application/octet-stream"
                };
                let mut r = reply(StatusCode::OK, data);
                r.headers_mut()
                    .insert("content-type", ctype.parse().expect("cabeçalho válido"));
                // O manifesto muda; os pacotes têm nome por versão e não mudam.
                let cache = if ctype == "application/json" {
                    "no-cache"
                } else {
                    "public, max-age=31536000, immutable"
                };
                r.headers_mut()
                    .insert("cache-control", cache.parse().expect("cabeçalho válido"));
                r
            },
            Err(_) => reply(StatusCode::NOT_FOUND, "não encontrado"),
        }
    }
}

/// `root/rel` sem sair de `root` (sem `..`, absolutos ou prefixos).
pub fn safe_join(root: &Path, rel: &str) -> Option<PathBuf> {
    let rel = Path::new(rel);
    if rel.as_os_str().is_empty() || !rel.components().all(|c| matches!(c, Component::Normal(_))) {
        return None;
    }
    Some(root.join(rel))
}

/// Data UTC `AAAA-MM-DD` de um instante em segundos (algoritmo de dias civis).
pub fn day(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

/// Atende em `listener` até o processo terminar.
pub async fn serve(listener: tokio::net::TcpListener, collector: Arc<Collector>) -> std::io::Result<()> {
    loop {
        let (stream, peer): (_, SocketAddr) = listener.accept().await?;
        let collector = collector.clone();
        tokio::spawn(async move {
            let io = hyper_util::rt::TokioIo::new(stream);
            let service = hyper::service::service_fn(move |req| collector.clone().handle(req, peer.ip()));
            let conn = hyper::server::conn::http1::Builder::new()
                .timer(hyper_util::rt::TokioTimer::new())
                .header_read_timeout(Duration::from_secs(10))
                .serve_connection(io, service);
            if let Err(e) = conn.await {
                tracing::debug!("conexão de {peer}: {e}");
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days() {
        assert_eq!(day(0), "1970-01-01");
        assert_eq!(day(951_782_400), "2000-02-29");
        assert_eq!(day(1_796_342_400), "2026-12-04");
    }

    #[test]
    fn joins_safely() {
        let root = Path::new("/srv/updates");
        assert_eq!(safe_join(root, "stable.json"), Some(root.join("stable.json")));
        assert_eq!(
            safe_join(root, "pkg/arara-1.dmg"),
            Some(root.join("pkg/arara-1.dmg"))
        );
        for bad in ["", "../segredo", "a/../../b", "/etc/passwd", "./x"] {
            assert_eq!(safe_join(root, bad), None, "{bad}");
        }
    }
}
