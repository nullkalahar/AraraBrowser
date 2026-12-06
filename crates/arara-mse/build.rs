//! macOS com a feature `gstreamer` (ADR 0023): o GStreamer extraído por
//! `tools/gstreamer.sh` usa nomes de instalação `@rpath/...`; os testes deste
//! crate ganham um rpath para a pasta dele, como o `arara-app`.

fn main() {
    println!("cargo:rerun-if-env-changed=ARARA_GSTREAMER_FRAMEWORK");
    if std::env::var_os("CARGO_FEATURE_GSTREAMER").is_some()
        && std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos")
        && let Some(fw) = std::env::var_os("ARARA_GSTREAMER_FRAMEWORK")
    {
        println!("cargo:rustc-link-arg=-Wl,-rpath,{}/lib", fw.to_string_lossy());
    }
}
