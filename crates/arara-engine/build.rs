//! (Igual ao de `arara-app`: o rpath vale só para os alvos do próprio pacote.)
//! macOS com a feature `media` (ADR 0017): o GStreamer extraído por
//! `tools/gstreamer.sh` usa nomes de instalação `@rpath/...`, então o binário
//! de desenvolvimento e os testes ganham um rpath para a pasta dele. O pacote
//! troca esse rpath absoluto pelo de `Contents/MacOS/lib` (`tools/gst_bundle.py`).
fn main() {
    println!("cargo:rerun-if-env-changed=ARARA_GSTREAMER_FRAMEWORK");
    if std::env::var_os("CARGO_FEATURE_MEDIA").is_some()
        && std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos")
        && let Some(fw) = std::env::var_os("ARARA_GSTREAMER_FRAMEWORK")
    {
        println!("cargo:rustc-link-arg=-Wl,-rpath,{}/lib", fw.to_string_lossy());
    }
}
