#!/usr/bin/env bash
# Empacota o Arara para Linux em target/package/:
#   arara-<versão>-linux-<arquitetura>.tar.gz   (descompactar e rodar)
#   arara_<versão>_<arquitetura-deb>.deb       (Debian/Ubuntu; requer dpkg-deb)
# Uso: tools/package-linux.sh [--skip-build]
#
# Mídia (ADR 0023): no Linux o Arara usa o GStreamer do sistema. O build leva
# `--features media` (precisa dos -dev de `tools/gstreamer.sh --deps-apt`); o
# .deb declara as bibliotecas e os plugins como dependências. O .tar.gz
# portátil também depende do GStreamer do sistema.
# ARARA_NO_MEDIA=1 compila sem mídia.
set -euo pipefail
cd "$(dirname "$0")/.."

VERSION=$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)
ARCH=$(uname -m)
case "$ARCH" in
  x86_64) DEB_ARCH=amd64 ;;
  aarch64) DEB_ARCH=arm64 ;;
  *) DEB_ARCH=$ARCH ;;
esac
OUT=target/package
NAME="arara-${VERSION}-linux-${ARCH}"

# Avisos de licença (embutidos em arara://about/licencas e copiados no pacote).
if [[ ! -s THIRD_PARTY_NOTICES ]]; then
  python3 -I tools/third_party_notices.py
fi
if [[ "${1:-}" != "--skip-build" ]]; then
  if [[ "${ARARA_NO_MEDIA:-}" != 1 ]]; then
    cargo build --release -p arara-app --features media
  else
    cargo build --release -p arara-app
  fi
fi

# Dependências de mídia do .deb, se o binário foi compilado com GStreamer.
# Bibliotecas que o binário liga (Depends) e plugins que tocam os formatos da
# web (base: Ogg/Vorbis/Opus/Theora; good: MP4, WebM, VP8/VP9; libav: H.264,
# AAC; bad: libgstplay/webrtc). O libav fica em Recommends: algumas
# distribuições o separam por causa das patentes de H.264/AAC.
MEDIA_DEPENDS=""
MEDIA_RECOMMENDS=""
if objdump -p target/release/arara 2>/dev/null | grep -q 'NEEDED.*libgstreamer-1.0'; then
  MEDIA_DEPENDS=", libgstreamer1.0-0 (>= 1.20), libgstreamer-plugins-base1.0-0, libgstreamer-plugins-bad1.0-0, libgstreamer-gl1.0-0, gstreamer1.0-plugins-base, gstreamer1.0-plugins-good"
  MEDIA_RECOMMENDS="Recommends: gstreamer1.0-libav, gstreamer1.0-plugins-bad, gstreamer1.0-pulseaudio | gstreamer1.0-pipewire
"
fi

# Árvore comum (layout FHS sob um prefixo).
stage() {
  local root="$1"
  mkdir -p "$root/bin" "$root/share/applications" "$root/share/icons/hicolor/256x256/apps" \
    "$root/share/icons/hicolor/512x512/apps" "$root/share/doc/arara"
  install -m 755 target/release/arara "$root/bin/arara"
  python3 tools/make_icon.py "$root/share/icons/hicolor/256x256/apps/arara.png" 256
  python3 tools/make_icon.py "$root/share/icons/hicolor/512x512/apps/arara.png" 512
  cat > "$root/share/applications/arara.desktop" <<DESKTOP
[Desktop Entry]
Type=Application
Name=Arara
GenericName=Navegador
Comment=Navegador rápido, seguro e privado
Exec=arara %U
Icon=arara
Terminal=false
Categories=Network;WebBrowser;
MimeType=text/html;x-scheme-handler/http;x-scheme-handler/https;
StartupWMClass=arara
DESKTOP
  install -m 644 README.md "$root/share/doc/arara/README.md"
  install -m 644 LICENSE "$root/share/doc/arara/LICENSE"
  install -m 644 THIRD_PARTY_NOTICES "$root/share/doc/arara/THIRD_PARTY_NOTICES"
}

rm -rf "$OUT/$NAME" "$OUT/deb"
mkdir -p "$OUT"
stage "$OUT/$NAME"
# Marca de instalação portátil: só esta se atualiza sozinha (o .deb não).
touch "$OUT/$NAME/.arara-portatil"
tar -C "$OUT" -czf "$OUT/$NAME.tar.gz" "$NAME"
echo "Pacote: $OUT/$NAME.tar.gz ($(du -h "$OUT/$NAME.tar.gz" | cut -f1))"

if command -v dpkg-deb >/dev/null; then
  DEB_ROOT="$OUT/deb/arara"
  stage "$DEB_ROOT/usr"
  mkdir -p "$DEB_ROOT/DEBIAN"
  SIZE_KB=$(du -sk "$DEB_ROOT/usr" | cut -f1)
  cat > "$DEB_ROOT/DEBIAN/control" <<CONTROL
Package: arara
Version: ${VERSION}
Section: web
Priority: optional
Architecture: ${DEB_ARCH}
Installed-Size: ${SIZE_KB}
Depends: libc6, libfontconfig1, libfreetype6, libxkbcommon0, libegl1, libgl1, libx11-6, libxcursor1, libxrandr2, libxi6${MEDIA_DEPENDS}
${MEDIA_RECOMMENDS}Provides: www-browser
Maintainer: Arara <dev@arara.invalid>
Homepage: https://arara.invalid
Description: Navegador web rápido, seguro e privado
 Baseado no motor Servo (Rust), com bloqueio de rastreadores e
 isolamento de processos por site.
CONTROL
  dpkg-deb --build --root-owner-group "$DEB_ROOT" "$OUT/arara_${VERSION}_${DEB_ARCH}.deb" >/dev/null
  echo "Pacote: $OUT/arara_${VERSION}_${DEB_ARCH}.deb"
fi
