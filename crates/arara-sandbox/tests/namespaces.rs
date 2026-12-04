//! Linux, estágio 2: depois da sandbox o processo não vê as interfaces de
//! rede do sistema nem os arquivos fora das pastas de sistema permitidas. Onde o kernel proíbe user namespaces sem privilégio
//! (ex.: Ubuntu 24.04 com AppArmor), o teste só confirma o seccomp.

#[cfg(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64")))]
fn main() {
    fn interfaces() -> Vec<String> {
        std::fs::read_to_string("/proc/self/net/dev")
            .unwrap_or_default()
            .lines()
            .skip(2)
            .filter_map(|l| l.split(':').next().map(|n| n.trim().to_owned()))
            .collect()
    }
    fn read_flag(path: &str) -> Option<String> {
        std::fs::read_to_string(path).ok().map(|s| s.trim().to_owned())
    }
    let userns_allowed = read_flag("/proc/sys/kernel/unprivileged_userns_clone").as_deref() != Some("0")
        && read_flag("/proc/sys/kernel/apparmor_restrict_unprivileged_userns").as_deref() != Some("1");

    let manifest = concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml");
    assert!(
        std::fs::metadata(manifest).is_ok(),
        "antes da sandbox o projeto é visível"
    );
    let before = interfaces();
    arara_sandbox::enter_content_sandbox().expect("o SO deve aceitar a sandbox");
    let after = interfaces();
    println!("interfaces antes: {before:?}; depois: {after:?}; userns permitido: {userns_allowed}");

    assert!(
        std::net::TcpStream::connect("1.1.1.1:443").is_err(),
        "rede deveria estar bloqueada"
    );
    if userns_allowed {
        assert!(
            after.iter().all(|i| i == "lo"),
            "num namespace de rede novo só existe a loopback: {after:?}"
        );
        // Namespace de montagem: só o sistema em somente leitura.
        assert!(
            std::fs::metadata(manifest).is_err(),
            "o projeto não deveria estar visível"
        );
        assert!(
            std::fs::metadata("/etc/passwd").is_err(),
            "/etc/passwd não deveria estar visível"
        );
        assert!(
            std::fs::read_dir("/usr/lib").is_ok(),
            "/usr/lib precisa continuar legível"
        );
        let mut buf = [0u8; 8];
        use std::io::Read;
        std::fs::File::open("/dev/urandom")
            .and_then(|mut f| f.read_exact(&mut buf))
            .expect("/dev/urandom precisa funcionar");
        println!("arquivos: ok");
    }
    println!("namespaces: ok");
}

#[cfg(not(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64"))))]
fn main() {}
