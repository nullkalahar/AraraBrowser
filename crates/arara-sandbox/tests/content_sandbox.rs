//! A sandbox é irreversível e vale para o processo todo, por isso este teste
//! fica sozinho num binário de integração próprio.

#[cfg(target_os = "macos")]
#[test]
fn content_sandbox_blocks_network_writes_and_exec() {
    use std::net::{TcpListener, TcpStream};

    // Preparado antes de entrar na sandbox: um servidor local e um arquivo para ler.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let dir = std::env::temp_dir().join(format!("arara-sandbox-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let readable = dir.join("pode-ler.txt");
    std::fs::write(&readable, "ok").unwrap();

    arara_sandbox::enter_content_sandbox().expect("o macOS deve aceitar o perfil");

    assert!(TcpStream::connect(addr).is_err(), "rede deveria estar bloqueada");
    assert!(
        std::fs::write(dir.join("nao-pode.txt"), "x").is_err(),
        "escrita deveria estar bloqueada"
    );
    assert!(
        std::process::Command::new("/bin/echo").output().is_err(),
        "exec deveria estar bloqueado"
    );
    assert_eq!(
        std::fs::read_to_string(&readable).unwrap(),
        "ok",
        "leitura continua permitida"
    );
}
