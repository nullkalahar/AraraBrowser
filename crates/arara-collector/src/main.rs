//! `arara-collector --listen 127.0.0.1:8787 --data /srv/arara [--updates /srv/arara/updates]
//!  [--behind-proxy] [--max-per-day 5000]`

use std::path::PathBuf;

use arara_collector::{Collector, Config, serve};

fn usage() -> ! {
    eprintln!(
        "uso: arara-collector --listen ENDEREÇO:PORTA --data PASTA [--updates PASTA] [--behind-proxy] [--max-per-day N]"
    );
    std::process::exit(2);
}

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::new(
            std::env::var("ARARA_LOG").unwrap_or_else(|_| "info".into()),
        ))
        .init();
    let mut args = std::env::args().skip(1);
    let (mut listen, mut data, mut updates) = (None, None, None);
    let (mut behind_proxy, mut max_per_day) = (false, arara_collector::DEFAULT_MAX_PER_DAY);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--listen" => listen = args.next(),
            "--data" => data = args.next().map(PathBuf::from),
            "--updates" => updates = args.next().map(PathBuf::from),
            "--behind-proxy" => behind_proxy = true,
            "--max-per-day" => match args.next().and_then(|n| n.parse().ok()) {
                Some(n) => max_per_day = n,
                None => usage(),
            },
            _ => usage(),
        }
    }
    let (Some(listen), Some(data_dir)) = (listen, data) else {
        usage()
    };
    let listener = match tokio::net::TcpListener::bind(&listen).await {
        Ok(l) => l,
        Err(e) => {
            eprintln!("arara-collector: não foi possível escutar em {listen}: {e}");
            std::process::exit(1);
        },
    };
    tracing::info!("escutando em {listen}");
    let mut config = Config::new(data_dir, updates);
    config.behind_proxy = behind_proxy;
    config.max_per_day = max_per_day;
    let collector = Collector::new(config);
    if let Err(e) = serve(listener, collector).await {
        eprintln!("arara-collector: {e}");
        std::process::exit(1);
    }
}
