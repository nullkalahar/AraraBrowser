#!/usr/bin/env bash
# Executa os roteiros de ponta a ponta e falha se alguma captura não for gerada.
set -euo pipefail
BIN="${1:-./target/release/arara}"
mkdir -p target/e2e
for script in tests/e2e/*.arara; do
  echo "==> $script"
  "$BIN" --no-restore --single-process --script "$script"
done
for shot in $(grep -ho 'screenshot .*' tests/e2e/*.arara | awk '{print $2}'); do
  test -s "$shot" || { echo "captura ausente: $shot"; exit 1; }
done
echo "e2e ok"
