//! Downloads de verdade contra um servidor HTTP local.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use arara_download::{Manager, Request, State};

/// Servidor mínimo: responde conforme o caminho e devolve os cabeçalhos
/// recebidos pelo canal.
fn server() -> (String, mpsc::Receiver<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let tx = tx.clone();
            std::thread::spawn(move || {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut head = String::new();
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                        break;
                    }
                    head.push_str(&line);
                }
                let path = head.split_whitespace().nth(1).unwrap_or("/").to_owned();
                let _ = tx.send(head);
                match path.as_str() {
                    "/arquivo" => {
                        let body = b"conteudo do arquivo";
                        let _ = write!(
                            stream,
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Disposition: attachment; filename=\"relatorio.csv\"\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        let _ = stream.write_all(body);
                    },
                    "/lento.bin" => {
                        let _ = write!(
                            stream,
                            "HTTP/1.1 200 OK\r\nContent-Length: 100000000\r\nConnection: close\r\n\r\n"
                        );
                        for _ in 0..200 {
                            if stream.write_all(&[0u8; 1024]).is_err() {
                                return;
                            }
                            std::thread::sleep(Duration::from_millis(50));
                        }
                    },
                    _ => {
                        let _ = write!(
                            stream,
                            "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                        );
                    },
                }
            });
        }
    });
    (base, rx)
}

fn wait_for(manager: &Manager, id: u64, pred: impl Fn(&State) -> bool) -> arara_download::Item {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let item = manager.list().into_iter().find(|i| i.id == id).unwrap();
        if pred(&item.state) {
            return item;
        }
        assert!(Instant::now() < deadline, "tempo esgotado: {item:?}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn downloads_with_name_cookies_and_errors() {
    let (base, headers) = server();
    let dir = tempfile::tempdir().unwrap();
    let manager = Manager::new(dir.path().to_path_buf(), || {});

    // Nome vem do Content-Disposition; cookies e referrer são enviados.
    let id = manager.start(Request {
        url: format!("{base}/arquivo"),
        referrer: Some("https://site.exemplo/".into()),
        cookies: Some("sessao=abc".into()),
        user_agent: Some("Arara-Teste".into()),
        suggested_name: None,
    });
    let item = wait_for(&manager, id, |s| *s != State::InProgress);
    assert_eq!(item.state, State::Done);
    assert_eq!(item.file_name, "relatorio.csv");
    assert_eq!(
        std::fs::read_to_string(dir.path().join("relatorio.csv")).unwrap(),
        "conteudo do arquivo"
    );
    let head = headers.recv().unwrap().to_ascii_lowercase();
    assert!(head.contains("cookie: sessao=abc"), "{head}");
    assert!(head.contains("referer: https://site.exemplo/"), "{head}");

    // Mesmo arquivo de novo: nome único.
    let id = manager.start(Request {
        url: format!("{base}/arquivo"),
        ..Default::default()
    });
    let item = wait_for(&manager, id, |s| *s != State::InProgress);
    assert_eq!(item.file_name, "relatorio (1).csv");

    // Erro HTTP: falha e não deixa arquivo.
    let id = manager.start(Request {
        url: format!("{base}/nao-existe.zip"),
        ..Default::default()
    });
    let item = wait_for(&manager, id, |s| *s != State::InProgress);
    assert!(
        matches!(item.state, State::Failed(ref m) if m.contains("404")),
        "{item:?}"
    );
    assert!(!dir.path().join("nao-existe.zip").exists());

    // Nome sugerido pela página + data: URL.
    let id = manager.start(Request {
        url: "data:text/plain;base64,b2zDoQ==".into(),
        suggested_name: Some("saudacao.txt".into()),
        ..Default::default()
    });
    wait_for(&manager, id, |s| *s == State::Done);
    assert_eq!(
        std::fs::read_to_string(dir.path().join("saudacao.txt")).unwrap(),
        "olá"
    );

    // Cancelamento: estado "cancelado" e nenhum .part sobrando.
    let id = manager.start(Request {
        url: format!("{base}/lento.bin"),
        ..Default::default()
    });
    wait_for(&manager, id, |_| {
        manager.list().iter().any(|i| i.id == id && i.received > 0)
    });
    manager.cancel(id);
    let item = wait_for(&manager, id, |s| *s != State::InProgress);
    assert_eq!(item.state, State::Cancelled);
    let leftovers: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().contains("lento"))
        .collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");

    manager.clear_finished();
    assert!(manager.list().is_empty());
}
