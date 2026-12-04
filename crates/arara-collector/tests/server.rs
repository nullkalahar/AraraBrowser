//! O coletor de verdade, numa porta local.

use std::time::Duration;

use arara_collector::{Collector, Config, MAX_REPORT_BYTES, RATE_LIMIT, serve};

fn start(data: &std::path::Path, updates: &std::path::Path) -> String {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let listener = rt.block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
    let addr = listener.local_addr().unwrap();
    let collector = Collector::new(Config {
        data_dir: data.into(),
        updates_dir: Some(updates.into()),
    });
    std::thread::spawn(move || {
        rt.block_on(async move {
            let _ = serve(listener, collector).await;
        })
    });
    format!("http://{addr}")
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(10)))
        .build()
        .into()
}

#[test]
fn receives_reports_and_serves_updates() {
    let data = tempfile::tempdir().unwrap();
    let updates = tempfile::tempdir().unwrap();
    std::fs::write(updates.path().join("stable.json"), r#"{"versao":"1"}"#).unwrap();
    let base = start(data.path(), updates.path());
    let a = agent();

    assert_eq!(a.get(format!("{base}/healthz")).call().unwrap().status(), 200);

    // Relatório válido: gravado, sem campos estranhos.
    let mut report = serde_json::to_value(arara_core::CrashReport::new(
        arara_core::CrashKind::Content,
        "falha de teste",
        Some("bt".into()),
        None,
    ))
    .unwrap();
    report["ip_do_cliente"] = "1.2.3.4".into();
    let r = a
        .post(format!("{base}/v1/crash"))
        .send(report.to_string())
        .unwrap();
    assert_eq!(r.status(), 202);
    let files: Vec<_> = walk(&data.path().join("crashes"));
    assert_eq!(files.len(), 1);
    let saved = std::fs::read_to_string(&files[0]).unwrap();
    assert!(
        saved.contains("falha de teste") && !saved.contains("ip_do_cliente"),
        "{saved}"
    );

    // Inválido e grande demais.
    assert_eq!(
        a.post(format!("{base}/v1/crash")).send("{}").unwrap().status(),
        400
    );
    let big = "x".repeat(MAX_REPORT_BYTES + 1);
    assert_eq!(
        a.post(format!("{base}/v1/crash")).send(big).unwrap().status(),
        413
    );

    // Atualizações e travessia de caminho.
    let r = a.get(format!("{base}/updates/stable.json")).call().unwrap();
    assert_eq!(r.status(), 200);
    assert_eq!(r.headers().get("cache-control").unwrap(), "no-cache");
    assert_eq!(
        a.get(format!("{base}/updates/nada.json"))
            .call()
            .unwrap()
            .status(),
        404
    );
    let r = a
        .get(format!("{base}/updates/..%2F..%2Fetc%2Fpasswd"))
        .call()
        .unwrap();
    assert_ne!(r.status(), 200);

    // Limite de taxa por IP (3 envios já contaram).
    let mut last = 0;
    for _ in 0..RATE_LIMIT {
        last = a
            .post(format!("{base}/v1/crash"))
            .send(report.to_string())
            .unwrap()
            .status()
            .as_u16();
    }
    assert_eq!(last, 429);
}

fn walk(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        if e.path().is_dir() {
            out.extend(walk(&e.path()));
        } else {
            out.push(e.path());
        }
    }
    out
}
