//! Uma instância por perfil.
//!
//! A primeira janela de um perfil escuta em `127.0.0.1` numa porta qualquer
//! e grava `instance.json` (porta e um token aleatório) na pasta do perfil.
//! Um `arara https://…` aberto depois (pelo sistema, ao clicar num link em
//! outro aplicativo) lê o arquivo, entrega as URLs a essa instância e sai.
//!
//! O token impede que outro processo local que não leia a pasta do perfil
//! mande URLs. O pior que um remetente com o token consegue é abrir abas.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

const FILE: &str = "instance.json";
const MAGIC: &str = "ARARA-ABRIR/1";
/// URLs por mensagem e tamanho de cada uma.
pub const MAX_URLS: usize = 32;
pub const MAX_URL_LEN: usize = 8192;
const TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Debug, Serialize, Deserialize)]
struct Endpoint {
    port: u16,
    token: String,
    pid: u32,
}

/// A instância que escuta. Ao sair de escopo, apaga `instance.json` (se ainda
/// for o dela).
#[derive(Debug)]
pub struct Listener {
    file: PathBuf,
    token: String,
}

impl Drop for Listener {
    fn drop(&mut self) {
        if read_endpoint(&self.file).is_some_and(|e| e.token == self.token) {
            let _ = std::fs::remove_file(&self.file);
        }
    }
}

fn read_endpoint(file: &Path) -> Option<Endpoint> {
    serde_json::from_slice(&std::fs::read(file).ok()?).ok()
}

fn random_token() -> std::io::Result<String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|e| std::io::Error::other(e.to_string()))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Há uma instância viva deste perfil?
pub fn running(profile_dir: &Path) -> bool {
    read_endpoint(&profile_dir.join(FILE)).is_some_and(|e| {
        TcpStream::connect_timeout(&SocketAddr::from(([127, 0, 0, 1], e.port)), TIMEOUT).is_ok()
    })
}

/// Entrega `urls` à instância aberta do perfil. `Ok(true)` se ela recebeu;
/// `Ok(false)` se não há instância viva (o chamador abre a janela).
pub fn forward(profile_dir: &Path, urls: &[String]) -> std::io::Result<bool> {
    let Some(endpoint) = read_endpoint(&profile_dir.join(FILE)) else {
        return Ok(false);
    };
    let Ok(mut stream) =
        TcpStream::connect_timeout(&SocketAddr::from(([127, 0, 0, 1], endpoint.port)), TIMEOUT)
    else {
        return Ok(false);
    };
    stream.set_read_timeout(Some(TIMEOUT))?;
    stream.set_write_timeout(Some(TIMEOUT))?;
    let mut msg = format!("{MAGIC} {}\n", endpoint.token);
    for url in urls.iter().take(MAX_URLS) {
        // Uma URL por linha: quebras de linha nunca fazem parte de uma URL válida.
        msg.push_str(&url.replace(['\r', '\n'], ""));
        msg.push('\n');
    }
    msg.push('\n');
    stream.write_all(msg.as_bytes())?;
    let mut reply = String::new();
    BufReader::new(stream).take(16).read_line(&mut reply)?;
    Ok(reply.trim() == "ok")
}

/// Passa a escutar pelo perfil. `on_urls` roda numa thread própria a cada
/// mensagem válida.
pub fn listen(
    profile_dir: &Path,
    on_urls: impl Fn(Vec<String>) + Send + 'static,
) -> std::io::Result<Listener> {
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    let token = random_token()?;
    let endpoint = Endpoint {
        port: listener.local_addr()?.port(),
        token: token.clone(),
        pid: std::process::id(),
    };
    let file = profile_dir.join(FILE);
    write_private(
        &file,
        &serde_json::to_vec(&endpoint).map_err(std::io::Error::other)?,
    )?;
    let expected = token.clone();
    std::thread::Builder::new()
        .name("instancia-unica".into())
        .spawn(move || {
            for stream in listener.incoming().flatten() {
                if let Some(urls) = receive(stream, &expected) {
                    on_urls(urls);
                }
            }
        })?;
    Ok(Listener { file, token })
}

fn receive(stream: TcpStream, token: &str) -> Option<Vec<String>> {
    stream.set_read_timeout(Some(TIMEOUT)).ok()?;
    let mut writer = stream.try_clone().ok()?;
    let max = (MAX_URLS * (MAX_URL_LEN + 1) + 256) as u64;
    let mut lines = BufReader::new(stream).take(max).lines();
    let header = lines.next()?.ok()?;
    let (magic, got) = header.split_once(' ')?;
    if magic != MAGIC || !constant_time_eq(got.as_bytes(), token.as_bytes()) {
        return None;
    }
    let mut urls = Vec::new();
    for line in lines {
        let line = line.ok()?;
        if line.is_empty() {
            break;
        }
        if urls.len() < MAX_URLS && line.len() <= MAX_URL_LEN {
            urls.push(line);
        }
    }
    writer.write_all(b"ok\n").ok()?;
    Some(urls)
}

/// Grava legível só pelo usuário (Unix), via arquivo temporário + rename.
fn write_private(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension("tmp");
    {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut file = options.open(&tmp)?;
        file.write_all(data)?;
    }
    std::fs::rename(tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn forwards_urls_to_the_running_instance() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!running(dir.path()));
        assert!(!forward(dir.path(), &["https://a.com/".into()]).unwrap());

        let (tx, rx) = mpsc::channel();
        let listener = listen(dir.path(), move |urls| tx.send(urls).unwrap()).unwrap();
        assert!(running(dir.path()));
        let urls = vec!["https://a.com/".to_owned(), "https://b.com/x\ny".to_owned()];
        assert!(forward(dir.path(), &urls).unwrap());
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(5)).unwrap(),
            ["https://a.com/", "https://b.com/xy"]
        );

        // Token errado: nada chega.
        let endpoint = read_endpoint(&dir.path().join(FILE)).unwrap();
        let mut s = TcpStream::connect(("127.0.0.1", endpoint.port)).unwrap();
        s.write_all(format!("{MAGIC} {}\nhttps://mal.com/\n\n", "0".repeat(32)).as_bytes())
            .unwrap();
        let mut reply = String::new();
        let _ = s.read_to_string(&mut reply);
        assert_eq!(reply, "");
        assert!(rx.recv_timeout(Duration::from_millis(300)).is_err());

        drop(listener);
        assert!(!dir.path().join(FILE).exists());
    }

    #[test]
    fn stale_file_means_no_instance() {
        let dir = tempfile::tempdir().unwrap();
        // Porta de uma instância que já morreu.
        let port = TcpListener::bind(("127.0.0.1", 0))
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        std::fs::write(
            dir.path().join(FILE),
            format!(r#"{{"port":{port},"token":"x","pid":1}}"#),
        )
        .unwrap();
        assert!(!running(dir.path()));
        assert!(!forward(dir.path(), &["https://a.com/".into()]).unwrap());
    }
}
