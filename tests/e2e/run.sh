#!/usr/bin/env bash
# Executa os roteiros de ponta a ponta e falha se alguma captura não for gerada.
set -euo pipefail
BIN="${1:-./target/release/arara}"
mkdir -p target/e2e
# Servidor da página de downloads; cada execução usa uma pasta nova.
(cd tests/pages/downloads && exec python3 -m http.server 8766 --bind 127.0.0.1 >/dev/null 2>&1) &
DL_SERVER=$!
DL_DIR="target/e2e/downloads-$$"
mkdir -p "$DL_DIR"
# Perfis só desta execução (a primeira execução e a importação precisam de perfil novo).
export ARARA_PROFILE_DIR="$PWD/target/e2e/perfis-$$"
for script in tests/e2e/*.arara; do
  echo "==> $script"
  # Opções extras do roteiro: linha "# args: ..." (@RUN@ = id desta execução).
  EXTRA=$(sed -n 's/^# args: //p' "$script" | sed "s/@RUN@/$$/g")
  # shellcheck disable=SC2086
  "$BIN" --no-restore --single-process --download-dir "$DL_DIR" $EXTRA --script "$script"
done
kill $DL_SERVER 2>/dev/null || true
for f in pacote.zip minhas-notas.txt data.txt gerado.csv; do
  test -s "$DL_DIR/$f" || { echo "download ausente: $f"; exit 1; }
done
if ls "$DL_DIR" | grep -q '\.part$'; then echo "download incompleto sobrando"; exit 1; fi
# Primeira execução: a página foi mostrada e marcada no perfil.
grep -q '"welcome_shown": true' "$ARARA_PROFILE_DIR/e2e-boasvindas-$$/settings.json" \
  || { echo "primeira execução não marcou welcome_shown"; exit 1; }
# Importação: favoritos gravados numa pasta nova, sem o bookmarklet.
python3 -I - "$ARARA_PROFILE_DIR/e2e-importar-$$/history.sqlite" <<'PY' || exit 1
import sqlite3, sys
db = sqlite3.connect(f"file:{sys.argv[1]}?mode=ro", uri=True)
urls = {u for (u,) in db.execute("SELECT url FROM bookmarks WHERE url IS NOT NULL")}
folders = {t for (t,) in db.execute("SELECT title FROM bookmarks WHERE url IS NULL")}
want = {"https://servo.org/", "https://doc.rust-lang.org/", "https://pt.wikipedia.org/"}
assert want <= urls, f"favoritos importados: {urls}"
assert not any(u.startswith("javascript:") for u in urls), urls
assert {"Rust", "Outros favoritos"} <= folders, folders
print("importação ok:", len(urls), "favoritos,", len(folders), "pastas")
PY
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
