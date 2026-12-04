//! A sandbox é irreversível e vale para o processo todo, por isso este teste
//! fica sozinho num binário de integração próprio.

#[cfg(any(
    target_os = "macos",
    all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64"))
))]
#[test]
fn content_sandbox_blocks_network_writes_and_exec() {
    use std::net::{TcpListener, TcpStream};

    // Preparado antes de entrar na sandbox: um servidor local e um arquivo para ler.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    // A sandbox libera leitura na pasta do executável.
    let exe_dir = std::env::current_exe().unwrap().parent().unwrap().to_path_buf();
    let dir = exe_dir.join(format!("arara-sandbox-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let readable = dir.join("pode-ler.txt");
    std::fs::write(&readable, "ok").unwrap();
    // Fora das pastas liberadas (só vale no estágio 2 do macOS).
    let outside = std::env::temp_dir().join(format!("arara-sandbox-fora-{}.txt", std::process::id()));
    std::fs::write(&outside, "segredo").unwrap();

    arara_sandbox::enter_content_sandbox().expect("o SO deve aceitar a sandbox");

    assert!(TcpStream::connect(addr).is_err(), "rede deveria estar bloqueada");
    assert!(
        std::fs::write(dir.join("nao-pode.txt"), "x").is_err(),
        "escrita deveria estar bloqueada"
    );
    assert!(
        std::process::Command::new("/bin/echo").output().is_err(),
        "exec deveria estar bloqueado"
    );
    // Threads continuam funcionando (o motor depende delas).
    assert_eq!(
        std::thread::spawn(|| 21 * 2).join().unwrap(),
        42,
        "threads devem funcionar"
    );
    // IPC local (Unix sockets) continua permitido.
    #[cfg(unix)]
    {
        let (mut a, mut b) = std::os::unix::net::UnixStream::pair().expect("socketpair permitido");
        use std::io::{Read, Write};
        a.write_all(b"ipc").unwrap();
        let mut buf = [0u8; 3];
        b.read_exact(&mut buf).unwrap();
        assert_eq!(&buf, b"ipc");
    }
    #[cfg(target_os = "macos")]
    assert!(
        std::fs::read_to_string(&outside).is_err(),
        "leitura fora das pastas liberadas deveria estar bloqueada"
    );
    let _ = &outside;
    assert_eq!(
        std::fs::read_to_string(&readable).unwrap(),
        "ok",
        "leitura continua permitida"
    );
}

/// Windows, estágio 1: sem processos filhos; threads continuam.
#[cfg(windows)]
#[test]
fn content_sandbox_blocks_child_processes() {
    arara_sandbox::enter_content_sandbox().expect("o SO deve aceitar a sandbox");
    assert!(
        std::process::Command::new("cmd")
            .args(["/C", "exit"])
            .output()
            .is_err(),
        "criar processo deveria estar bloqueado"
    );
    assert_eq!(
        std::thread::spawn(|| 21 * 2).join().unwrap(),
        42,
        "threads devem funcionar"
    );
}
