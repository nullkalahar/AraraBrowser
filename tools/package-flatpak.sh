#!/usr/bin/env bash
# Gera target/package/arara-<versão>.flatpak a partir de target/release/arara.
# Requer flatpak e flatpak-builder (Linux). Assinatura: defina
# ARARA_FLATPAK_GPG_KEY (id da chave GPG) para assinar o repositório e o pacote.
# Uso: tools/package-flatpak.sh [--skip-build]
set -euo pipefail
cd "$(dirname "$0")/.."

VERSION=$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)
if [[ "${1:-}" != "--skip-build" ]]; then
  cargo build --release -p arara-app
fi
mkdir -p target/flatpak target/package
if [[ ! -s THIRD_PARTY_NOTICES ]]; then
  python3 -I tools/third_party_notices.py
fi
python3 tools/make_icon.py target/flatpak/arara-256.png 256
python3 tools/make_icon.py target/flatpak/arara-512.png 512

flatpak remote-add --user --if-not-exists flathub https://dl.flathub.org/repo/flathub.flatpakrepo
SIGN=()
if [[ -n "${ARARA_FLATPAK_GPG_KEY:-}" ]]; then
  SIGN=(--gpg-sign="$ARARA_FLATPAK_GPG_KEY")
fi
flatpak-builder --user --force-clean --install-deps-from=flathub --repo=target/flatpak/repo \
  "${SIGN[@]}" target/flatpak/build packaging/flatpak/br.arara.Browser.yml
flatpak build-bundle "${SIGN[@]}" target/flatpak/repo "target/package/arara-${VERSION}.flatpak" br.arara.Browser
echo "Pacote: target/package/arara-${VERSION}.flatpak"
