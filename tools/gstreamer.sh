#!/usr/bin/env bash
# GStreamer para compilar e empacotar o Arara com áudio e vídeo (ADR 0017).
#
# macOS: baixa os pacotes oficiais (runtime + devel) de gstreamer.freedesktop.org,
# confere o SHA-256 fixado abaixo e EXTRAI (pkgutil --expand-full) para
# .toolchain/gstreamer/<versão>/GStreamer.framework — nada vai para
# /Library/Frameworks, ~ ou Homebrew. Os .pc são reescritos para o novo prefixo.
#
# Linux: não baixa nada; usa o GStreamer do sistema (veja --deps-apt).
#
# Uso:
#   source ./env.sh && tools/gstreamer.sh            # prepara (macOS) e mostra as variáveis
#   eval "$(tools/gstreamer.sh --env)"               # exporta PKG_CONFIG_PATH etc. no shell
#   tools/gstreamer.sh --deps-apt                    # lista os pacotes apt (CI do Linux)
#   tools/gstreamer.sh --prefix                      # imprime o prefixo do framework
#   tools/gstreamer.sh --github-env >> "$GITHUB_ENV" # CI
set -euo pipefail
cd "$(dirname "$0")/.."

GST_VERSION=1.26.11
SHA_RUNTIME=bd6f3ad26126a6db726608f15622efaec383d672daa0a309775785d42c326f9c
SHA_DEVEL=5135a7bc87a75a512f0017aa52e9774d47a5d3eca380210b815d5dc0648bb7bf
BASE="https://gstreamer.freedesktop.org/data/pkg/osx/${GST_VERSION}"

# Pacotes do Debian/Ubuntu: -dev para compilar; plugins para tocar
# H.264/AAC (libav), VP8/VP9/Opus/Vorbis (good/base) e o sink do PulseAudio.
APT_DEPS="libgstreamer1.0-dev libgstreamer-plugins-base1.0-dev libgstreamer-plugins-bad1.0-dev \
gstreamer1.0-plugins-base gstreamer1.0-plugins-good gstreamer1.0-plugins-bad gstreamer1.0-libav \
gstreamer1.0-gl gstreamer1.0-pulseaudio"

ROOT="${ARARA_ROOT:-$(cd "$(git rev-parse --git-common-dir)/.." && pwd)}"
DEST="${ARARA_GSTREAMER_DIR:-$ROOT/.toolchain/gstreamer/$GST_VERSION}"
FW="$DEST/GStreamer.framework/Versions/1.0"

env_lines() {
  echo "export ARARA_GSTREAMER_FRAMEWORK=\"$FW\""
  echo "export PKG_CONFIG_PATH=\"$FW/lib/pkgconfig\${PKG_CONFIG_PATH:+:\$PKG_CONFIG_PATH}\""
  # O framework traz o próprio pkg-config; sem Homebrew não haveria outro.
  if [[ -x "$FW/bin/pkg-config" ]]; then
    echo "export PKG_CONFIG=\"$FW/bin/pkg-config\""
  fi
  # Para rodar o binário de desenvolvimento (fora do .app) com o framework extraído.
  echo "export DYLD_FALLBACK_LIBRARY_PATH=\"$FW/lib\${DYLD_FALLBACK_LIBRARY_PATH:+:\$DYLD_FALLBACK_LIBRARY_PATH}\""
  echo "export GST_PLUGIN_SYSTEM_PATH=\"$FW/lib/gstreamer-1.0\""
}

case "${1:-}" in
  --deps-apt) echo "$APT_DEPS"; exit 0 ;;
  --prefix) echo "$FW"; exit 0 ;;
esac

if [[ "$(uname -s)" != "Darwin" ]]; then
  if [[ "${1:-}" == "--env" ]]; then exit 0; fi
  echo "Linux: use o GStreamer do sistema. Debian/Ubuntu:"
  echo "  sudo apt-get install -y $APT_DEPS"
  exit 0
fi

if [[ ! -f "$FW/lib/pkgconfig/gstreamer-1.0.pc" ]]; then
  DL="$ROOT/.toolchain/downloads/gstreamer-$GST_VERSION"
  mkdir -p "$DL"
  for kind in runtime devel; do
    if [[ $kind == runtime ]]; then
      file="gstreamer-1.0-${GST_VERSION}-universal.pkg"; sha=$SHA_RUNTIME
    else
      file="gstreamer-1.0-devel-${GST_VERSION}-universal.pkg"; sha=$SHA_DEVEL
    fi
    if [[ ! -f "$DL/$file" ]] || ! echo "$sha  $DL/$file" | shasum -a 256 -c --status; then
      echo "Baixando $file..." >&2
      curl -fL --retry 3 -# -o "$DL/$file.part" "$BASE/$file"
      mv "$DL/$file.part" "$DL/$file"
    fi
    echo "$sha  $DL/$file" | shasum -a 256 -c >&2
    # Extrai sem instalar: cada subpacote tem um Payload e um install-location
    # sob /Library/Frameworks (a raiz do framework ou Versions/1.0), que vira
    # o mesmo caminho dentro de $DEST.
    rm -rf "$DL/x-$kind"
    pkgutil --expand-full "$DL/$file" "$DL/x-$kind"
    for sub in "$DL/x-$kind"/*.pkg; do
      [[ -d "$sub/Payload" ]] || continue
      loc=$(sed -n 's/.*install-location="\([^"]*\)".*/\1/p' "$sub/PackageInfo" | head -1)
      case "$loc" in
        /Library/Frameworks/GStreamer.framework*) ;;
        *) echo "install-location inesperado em $sub: $loc" >&2; exit 1 ;;
      esac
      target="$DEST/${loc#/Library/Frameworks/}"
      mkdir -p "$target"
      rsync -a "$sub/Payload/" "$target/"
    done
    rm -rf "$DL/x-$kind"
  done
  # Prefixo novo nos .pc (o original aponta para /Library/Frameworks).
  find "$FW/lib/pkgconfig" -name '*.pc' -exec \
    sed -i '' "s#/Library/Frameworks/GStreamer.framework/Versions/1.0#$FW#g" {} +
  test -f "$FW/lib/pkgconfig/gstreamer-1.0.pc" || { echo "extração sem gstreamer-1.0.pc" >&2; exit 1; }
fi

if [[ "${1:-}" == "--env" ]]; then
  env_lines
elif [[ "${1:-}" == "--github-env" ]]; then
  # Valores já resolvidos, no formato do $GITHUB_ENV (NOME=valor).
  (
    eval "$(env_lines)"
    for v in ARARA_GSTREAMER_FRAMEWORK PKG_CONFIG_PATH PKG_CONFIG DYLD_FALLBACK_LIBRARY_PATH GST_PLUGIN_SYSTEM_PATH; do
      if [[ -n "${!v:-}" ]]; then echo "$v=${!v}"; fi
    done
  )
else
  echo "GStreamer $GST_VERSION em $FW ($(du -sh "$DEST" | cut -f1))"
  echo "Para compilar com mídia:"
  echo "  eval \"\$(tools/gstreamer.sh --env)\" && cargo build --release -p arara-app --features media"
fi
