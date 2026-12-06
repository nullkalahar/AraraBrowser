//! Duas tarefas de build independentes:
//!
//! - Embute a lista de licenças de terceiros (`THIRD_PARTY_NOTICES`, gerada
//!   por `tools/third-party-notices.sh` no CI) para `arara://about/licencas`.
//!   Sem o arquivo, a página explica que este build não a traz.
//! - macOS com a feature `media` (ADR 0023): o GStreamer extraído por
//!   `tools/gstreamer.sh` usa nomes de instalação `@rpath/...`, então o binário
//!   de desenvolvimento e os testes ganham um rpath para a pasta dele. O pacote
//!   troca esse rpath absoluto pelo de `Contents/MacOS/lib` (`tools/gst_bundle.py`).

use std::path::PathBuf;

fn main() {
    third_party_notices();
    gstreamer_rpath();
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
