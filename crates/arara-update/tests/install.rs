use std::fs;
use std::path::Path;

use arara_update::install::{apply, exe_in_root, extract, install_root, is_installable};

/// Monta um tar.gz com `entries` (caminho, conteúdo) usando cabeçalhos crus,
/// para poder testar caminhos maliciosos que o `tar::Builder` recusaria.
fn targz(path: &Path, entries: &[(&str, &[u8])]) {
    let file = fs::File::create(path).unwrap();
    let gz = flate2::write::GzEncoder::new(file, flate2::Compression::fast());
    let mut b = tar::Builder::new(gz);
    for (name, data) in entries {
        let mut h = tar::Header::new_gnu();
        let raw = &mut h.as_old_mut().name;
        raw[..name.len()].copy_from_slice(name.as_bytes());
        if name.ends_with('/') {
            h.set_entry_type(tar::EntryType::Directory);
            h.set_mode(0o755);
            h.set_size(0);
        } else {
            h.set_entry_type(tar::EntryType::Regular);
            h.set_mode(0o755);
            h.set_size(data.len() as u64);
        }
        h.set_cksum();
        b.append(&h, *data).unwrap();
    }
    b.into_inner().unwrap().finish().unwrap();
}

fn exe_entry(top: &str) -> String {
    format!("{top}/{}", exe_in_root().to_str().unwrap().replace('\\', "/"))
}

#[test]
fn extracts_single_top_folder() {
    let dir = tempfile::tempdir().unwrap();
    let pkg = dir.path().join("p.tar.gz");
    let exe = exe_entry("Novo");
    targz(
        &pkg,
        &[("Novo/", b""), (&exe, b"binario"), ("Novo/LEIA.txt", b"oi")],
    );
    let dest = dir.path().join("dest");
    fs::create_dir(&dest).unwrap();
    let root = extract(&pkg, &dest).unwrap();
    assert_eq!(root, dest.join("Novo"));
    assert_eq!(fs::read(root.join(exe_in_root())).unwrap(), b"binario");
}

#[test]
fn rejects_escaping_paths_and_two_tops() {
    let dir = tempfile::tempdir().unwrap();
    for (i, entries) in [
        vec![("Novo/../../fora.txt", b"x" as &[u8])],
        vec![("/abs.txt", b"x" as &[u8])],
        vec![("A/x.txt", b"x" as &[u8]), ("B/y.txt", b"y" as &[u8])],
    ]
    .into_iter()
    .enumerate()
    {
        let pkg = dir.path().join(format!("p{i}.tar.gz"));
        targz(&pkg, &entries);
        let dest = dir.path().join(format!("d{i}"));
        fs::create_dir(&dest).unwrap();
        assert!(extract(&pkg, &dest).is_err(), "{entries:?}");
    }
    assert!(!dir.path().join("fora.txt").exists());
}

#[test]
fn swaps_install_and_rolls_back_on_failed_check() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("Instalado");
    fs::create_dir_all(root.join("velho")).unwrap();
    fs::write(root.join("versao.txt"), "1").unwrap();
    let pkg = dir.path().join("p.tar.gz");
    let exe = exe_entry("Pacote");
    targz(&pkg, &[(&exe, b"novo"), ("Pacote/versao.txt", b"2")]);

    // Verificação falha: nada muda.
    let e = apply(&pkg, &root, |_| Err(std::io::Error::other("não abre"))).unwrap_err();
    assert!(e.to_string().contains("não abre"));
    assert_eq!(fs::read_to_string(root.join("versao.txt")).unwrap(), "1");

    // Verificação passa: a pasta nova toma o lugar, sem restos ao lado.
    apply(&pkg, &root, |new| {
        assert!(new.join(exe_in_root()).is_file());
        Ok(())
    })
    .unwrap();
    assert_eq!(fs::read_to_string(root.join("versao.txt")).unwrap(), "2");
    assert!(!root.join("velho").exists());
    let names: Vec<_> = fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(names.len(), 2, "{names:?}");
}

#[test]
fn finds_install_root_only_for_packaged_layout() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path();
    let packaged = if cfg!(target_os = "macos") {
        base.join("Arara.app")
    } else {
        base.join("arara-1.0.0")
    };
    let exe = packaged.join(exe_in_root());
    fs::create_dir_all(exe.parent().unwrap()).unwrap();
    fs::write(&exe, b"").unwrap();
    if !cfg!(target_os = "macos") {
        // Sem a marca (ex.: .deb em /usr), nunca se atualiza sozinho.
        assert_eq!(install_root(&exe), None);
        fs::write(packaged.join(arara_update::install::PORTABLE_MARKER), b"").unwrap();
    }
    assert_eq!(install_root(&exe), Some(packaged));
    assert_eq!(install_root(Path::new("/usr/bin/arara")), None);
    assert_eq!(install_root(Path::new("/src/target/release/arara")), None);
    assert!(is_installable(Path::new(
        "/u/Arara-1.0.0-macos-aarch64.app.tar.gz"
    )));
    assert!(!is_installable(Path::new("/u/Arara.dmg")));
}
