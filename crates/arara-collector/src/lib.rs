//! Servidor de lançamentos do Arara.
//!
//! - `POST /v1/crash`: recebe um relatório de travamento (JSON no formato de
//!   `arara_core::CrashReport`, até 256 KB) e grava em
//!   `<dados>/crashes/<AAAA-MM-DD>/<hora>-<n>.json`. O IP do remetente não é
//!   gravado: fica só na memória, para limitar a taxa (30 por hora).
//! - `POST /v1/compat`: recebe um relatório "Site não funciona" (JSON no
//!   formato de `arara_core::CompatReport`, até 64 KB), limpa de novo
//!   (`CompatReport::sanitize`) e grava em `<dados>/compat/<AAAA-MM-DD>/`.
//!   Mesmo limite de taxa, compartilhado com os relatórios de travamento.
//! - `GET /updates/<arquivo>`: serve manifestos e pacotes de atualização de
//!   uma pasta (gerados por `arara-update-tool`). O navegador verifica a
//!   assinatura Ed25519 e o SHA-256, então este servidor não precisa ser
//!   confiável, só disponível.
//! - `GET /healthz`.
//!
//! TLS fica com um proxy reverso (Caddy, nginx) na frente. Com
//! `behind_proxy`, o IP do limite de taxa vem do último `X-Forwarded-For`,
//! aceito só em conexões vindas da própria máquina (o proxy). Há também um
//! teto diário de relatórios para todos juntos, para o disco não encher.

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
pub const MAX_COMPAT_BYTES: usize = 64 * 1024;
pub const RATE_LIMIT: usize = 30;
pub const RATE_WINDOW: Duration = Duration::from_secs(3600);
/// Teto diário padrão de relatórios gravados (todos os remetentes).
pub const DEFAULT_MAX_PER_DAY: u64 = 5000;

#[derive(Clone, Debug)]
pub struct Config {
    pub data_dir: PathBuf,
    pub updates_dir: Option<PathBuf>,
    /// Atrás de um proxy reverso na mesma máquina.
    pub behind_proxy: bool,
    pub max_per_day: u64,
}

impl Config {
    pub fn new(data_dir: PathBuf, updates_dir: Option<PathBuf>) -> Self {
        Config {
            data_dir,
            updates_dir,
            behind_proxy: false,
            max_per_day: DEFAULT_MAX_PER_DAY,
        }
    }
}

pub struct Collector {
    config: Config,
    recent: Mutex<HashMap<IpAddr, Vec<Instant>>>,
    counter: AtomicU64,
    /// Dia (`AAAA-MM-DD`) e relatórios gravados nele.
    today: Mutex<(String, u64)>,
}

/// IP de quem enviou. Só confia no `X-Forwarded-For` se a conexão vem da
/// própria máquina (o proxy); usa a última entrada, que é a que o proxy pôs.
pub fn client_ip(peer: IpAddr, forwarded_for: Option<&str>, behind_proxy: bool) -> IpAddr {
    if !behind_proxy || !peer.is_loopback() {
        return peer;
    }
    forwarded_for
        .and_then(|h| h.rsplit(',').next())
        .and_then(|ip| ip.trim().parse().ok())
        .unwrap_or(peer)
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
            today: Mutex::new((String::new(), 0)),
        })
    }

    /// Conta um relatório no teto diário; `false` se o dia já encheu.
    fn within_daily_cap(&self, day: &str) -> bool {
        let Ok(mut today) = self.today.lock() else {
            return false;
        };
        if today.0 != day {
            *today = (day.to_owned(), 0);
        }
        if today.1 >= self.config.max_per_day {
            return false;
        }
        today.1 += 1;
        true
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
        let forwarded = req.headers().get("x-forwarded-for").and_then(|v| v.to_str().ok());
        let peer = client_ip(peer, forwarded, self.config.behind_proxy);
        let response = match (&method, path.as_str()) {
            (&Method::GET, "/healthz") => reply(StatusCode::OK, "ok"),
            (&Method::POST, "/v1/crash") => self.crash(req, peer).await,
            (&Method::POST, "/v1/compat") => self.compat(req, peer).await,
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
        // Regrava a partir do tipo: campos desconhecidos não chegam ao disco.
        self.store("crashes", serde_json::to_vec_pretty(&report)).await
    }

    async fn compat(&self, req: Request<Incoming>, peer: IpAddr) -> Reply {
        if !self.allow(peer) {
            return reply(StatusCode::TOO_MANY_REQUESTS, "limite de envios atingido");
        }
        let body = match Limited::new(req.into_body(), MAX_COMPAT_BYTES).collect().await {
            Ok(b) => b.to_bytes(),
            Err(_) => return reply(StatusCode::PAYLOAD_TOO_LARGE, "relatório grande demais"),
        };
        let mut report: arara_core::CompatReport = match serde_json::from_slice(&body) {
            Ok(r) => r,
            Err(e) => return reply(StatusCode::BAD_REQUEST, format!("relatório inválido: {e}")),
        };
        // O cliente já limpa; o servidor não confia nisso.
        if !report.sanitize() {
            return reply(StatusCode::BAD_REQUEST, "página inválida");
        }
        self.store("compat", serde_json::to_vec_pretty(&report)).await
    }

    /// Grava um relatório em `<dados>/<tipo>/<dia>/`.
    async fn store(&self, kind: &str, data: serde_json::Result<Vec<u8>>) -> Reply {
        let Ok(data) = data else {
            return reply(StatusCode::INTERNAL_SERVER_ERROR, "erro interno");
        };
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let today = day(now);
        // Teto diário único para travamentos e compatibilidade juntos.
        if !self.within_daily_cap(&today) {
            tracing::warn!("teto diário de relatórios atingido");
            return reply(StatusCode::SERVICE_UNAVAILABLE, "tente amanhã");
        }
        let dir = self.config.data_dir.join(kind).join(&today);
        let n = self.counter.fetch_add(1, Ordering::Relaxed);
        let file = dir.join(format!("{now}-{}-{n}.json", std::process::id()));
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
    fn forwarded_ip_only_from_local_proxy() {
        let local: IpAddr = "127.0.0.1".parse().unwrap();
        let remote: IpAddr = "203.0.113.9".parse().unwrap();
        let client: IpAddr = "198.51.100.7".parse().unwrap();
        // Atrás do proxy: a última entrada (posta pelo proxy) vale.
        assert_eq!(client_ip(local, Some("10.0.0.1, 198.51.100.7"), true), client);
        // Conexão de fora não escolhe o próprio IP.
        assert_eq!(client_ip(remote, Some("198.51.100.7"), true), remote);
        // Sem proxy configurado, o cabeçalho é ignorado.
        assert_eq!(client_ip(local, Some("198.51.100.7"), false), local);
        assert_eq!(client_ip(local, Some("lixo"), true), local);
    }

    #[test]
    fn daily_cap_resets_each_day() {
        let mut config = Config::new(PathBuf::from("/nao-usado"), None);
        config.max_per_day = 2;
        let c = Collector::new(config);
        assert!(c.within_daily_cap("2026-12-05"));
        assert!(c.within_daily_cap("2026-12-05"));
        assert!(!c.within_daily_cap("2026-12-05"));
        assert!(c.within_daily_cap("2026-12-06"));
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
