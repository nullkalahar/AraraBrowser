#!/bin/sh
# Gera os PNGs e o .ico do Arara a partir de packaging/icons/arara.svg.
# Só no macOS (Quick Look renderiza o SVG; sips redimensiona). Os arquivos
# gerados ficam no repositório, então o CI e os scripts de pacote não precisam
# de renderizador de SVG. Rode de novo sempre que o SVG mudar.
set -eu
cd "$(dirname "$0")/.."
dir=packaging/icons
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
sed 's/width="64" height="64"/width="1024" height="1024"/' "$dir/arara.svg" > "$tmp/arara.svg"
qlmanage -t -s 1024 -o "$tmp" "$tmp/arara.svg" >/dev/null 2>&1
for s in 16 24 32 44 48 50 64 128 150 256 512 1024; do
  sips -z $s $s "$tmp/arara.svg.png" --out "$dir/arara-$s.png" >/dev/null
done
python3 tools/make_ico.py "$dir/arara.ico" "$dir"/arara-16.png "$dir"/arara-24.png \
  "$dir"/arara-32.png "$dir"/arara-48.png "$dir"/arara-64.png "$dir"/arara-256.png
echo "ícones atualizados em $dir"
