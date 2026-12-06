//! Três tarefas de build independentes:
//!
//! - Embute a lista de licenças de terceiros (`THIRD_PARTY_NOTICES`, gerada
//!   por `tools/third-party-notices.sh` no CI) para `arara://about/licencas`.
//!   Sem o arquivo, a página explica que este build não a traz.
//! - macOS com a feature `media` (ADR 0023): o GStreamer extraído por
//!   `tools/gstreamer.sh` usa nomes de instalação `@rpath/...`, então o binário
//!   de desenvolvimento e os testes ganham um rpath para a pasta dele. O pacote
//!   troca esse rpath absoluto pelo de `Contents/MacOS/lib` (`tools/gst_bundle.py`).
//! - Windows (MSVC): o ícone `packaging/icons/arara.ico` vira um recurso do
//!   `arara.exe` (Explorer, atalhos, barra de tarefas). O `.res` é escrito
//!   aqui mesmo, sem `rc.exe` nem crate extra, e vai direto para o linker.

use std::path::PathBuf;

fn main() {
    third_party_notices();
    gstreamer_rpath();
    windows_icon();
}

fn third_party_notices() {
    let manifest = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let source = std::env::var_os("ARARA_THIRD_PARTY_NOTICES")
        .map(PathBuf::from)
        .unwrap_or_else(|| manifest.join("../../THIRD_PARTY_NOTICES"));
    println!("cargo:rerun-if-env-changed=ARARA_THIRD_PARTY_NOTICES");
    // Vigiar um arquivo inexistente faria o script rodar a cada build.
    if source.exists() {
        println!("cargo:rerun-if-changed={}", source.display());
    } else {
        println!("cargo:rerun-if-changed=build.rs");
    }
    let text = std::fs::read_to_string(&source).unwrap_or_default();
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR")).join("third_party_notices.txt");
    std::fs::write(out, text).expect("não foi possível gravar third_party_notices.txt");
}

fn gstreamer_rpath() {
    println!("cargo:rerun-if-env-changed=ARARA_GSTREAMER_FRAMEWORK");
    if std::env::var_os("CARGO_FEATURE_MEDIA").is_some()
        && std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos")
        && let Some(fw) = std::env::var_os("ARARA_GSTREAMER_FRAMEWORK")
    {
        println!("cargo:rustc-link-arg=-Wl,-rpath,{}/lib", fw.to_string_lossy());
    }
}

/// Converte o `.ico` (entradas PNG) num `.res` com RT_ICON + RT_GROUP_ICON,
/// o formato que o `link.exe` aceita como entrada.
fn windows_icon() {
    let manifest = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let ico_path = manifest.join("../../packaging/icons/arara.ico");
    println!("cargo:rerun-if-changed={}", ico_path.display());
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows")
        || std::env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc")
    {
        return;
    }
    let ico = std::fs::read(&ico_path).expect("packaging/icons/arara.ico");
    let u16_at = |i: usize| u16::from_le_bytes([ico[i], ico[i + 1]]);
    let u32_at = |i: usize| u32::from_le_bytes([ico[i], ico[i + 1], ico[i + 2], ico[i + 3]]);
    let count = u16_at(4) as usize;

    fn resource(out: &mut Vec<u8>, kind: u16, id: u16, flags: u16, data: &[u8]) {
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&32u32.to_le_bytes()); // tamanho do cabeçalho
        out.extend_from_slice(&[0xFF, 0xFF]);
        out.extend_from_slice(&kind.to_le_bytes());
        out.extend_from_slice(&[0xFF, 0xFF]);
        out.extend_from_slice(&id.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes()); // DataVersion
        out.extend_from_slice(&flags.to_le_bytes());
        out.extend_from_slice(&0x0409u16.to_le_bytes()); // idioma
        out.extend_from_slice(&0u32.to_le_bytes()); // Version
        out.extend_from_slice(&0u32.to_le_bytes()); // Characteristics
        out.extend_from_slice(data);
        while !out.len().is_multiple_of(4) {
            out.push(0);
        }
    }

    // Primeira entrada vazia, que marca o arquivo como .res de 32 bits.
    let mut res = Vec::new();
    resource(&mut res, 0, 0, 0, &[]);
    let mut group = Vec::new();
    group.extend_from_slice(&[0, 0, 1, 0]);
    group.extend_from_slice(&(count as u16).to_le_bytes());
    for i in 0..count {
        let e = 6 + 16 * i;
        let (size, offset) = (u32_at(e + 8) as usize, u32_at(e + 12) as usize);
        let id = (i + 1) as u16;
        resource(&mut res, 3, id, 0x1010, &ico[offset..offset + size]); // RT_ICON
        group.extend_from_slice(&ico[e..e + 8]); // largura, altura, cores, reservado, planos, bits
        group.extend_from_slice(&(size as u32).to_le_bytes());
        group.extend_from_slice(&id.to_le_bytes());
    }
    resource(&mut res, 14, 1, 0x1030, &group); // RT_GROUP_ICON
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR")).join("arara-icon.res");
    std::fs::write(&out, res).expect("não foi possível gravar arara-icon.res");
    println!("cargo:rustc-link-arg-bins={}", out.display());
}
