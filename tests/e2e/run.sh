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

# Isolamento por site: um iframe de outro site (127.0.0.1 dentro de localhost)
# precisa rodar num processo de conteúdo próprio. Esperado: UI, pop-up,
# página e iframe = 4 processos.
echo "==> isolamento por site"
(cd tests/pages/site-isolation && exec python3 -m http.server 8765 --bind 127.0.0.1 >/dev/null 2>&1) &
SERVER=$!
trap 'kill $SERVER 2>/dev/null || true' EXIT
sleep 1
"$BIN" --no-restore --screenshot target/e2e/site-isolation.png --screenshot-delay 8 \
  http://localhost:8765/outer.html &
APP=$!
sleep 6
PROCS=$(pgrep -f -- "--content-process" | wc -l | tr -d ' ')
wait $APP
test "$PROCS" -ge 4 || { echo "esperava >= 4 processos de conteúdo, vi $PROCS"; exit 1; }
test -s target/e2e/site-isolation.png || { echo "captura ausente: site-isolation"; exit 1; }
echo "e2e ok"
