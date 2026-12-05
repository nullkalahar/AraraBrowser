#!/usr/bin/env bash
# Publica um lançamento já construído pelo CI (release.yml). Roda na máquina
# de quem guarda a chave de lançamento, nunca no CI (ADR 0017).
#
#   tools/publish-release.sh <tag> <chave-privada> <destino-ssh> <url-base>
#
#   tag           v0.9.0  (o rascunho do GitHub Release com esse nome)
#   chave-privada arquivo gerado por `arara-update-tool keygen`
#   destino-ssh   arara-brain:/srv/arara
#   url-base      https://navegador.exemplo
#
# No servidor (o Caddy serve site/ na raiz e updates/ em /updates/):
#   updates/<canal>/manifest.json(.sig)      manifesto assinado
#   updates/<canal>/<versão>/*.tar.gz        pacotes da atualização automática
#   site/downloads/<versão>/*                todos os pacotes e SHA256SUMS
#   site/index.html                          página de download
#
# Passos:
#   1. baixa o rascunho e confere os SHA-256;
#   2. monta e assina o manifesto (canal beta, válido por 45 dias) e gera a
#      página de download;
#   3. confere a assinatura com a chave embutida no próprio Arara;
#   4. pede confirmação, envia os pacotes, troca o manifesto e a página;
#   5. publica o rascunho no GitHub.
# O manifesto expira: rode de novo com a mesma tag antes de 45 dias se não
# houver lançamento novo (o passo 4 só troca o manifesto).
set -euo pipefail

[ $# -eq 4 ] || { sed -n '2,20p' "$0"; exit 2; }
TAG=$1 KEY=$2 DEST=$3 BASE=${4%/}
VERSION=${TAG#v}
CHANNEL=beta
DAYS=45

cd "$(dirname "$0")/.."
# shellcheck disable=SC1091
source ./env.sh >/dev/null

[[ $VERSION =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || { echo "tag inválida: $TAG" >&2; exit 1; }
[[ $BASE == https://* ]] || { echo "a url-base precisa ser https" >&2; exit 1; }
[ -f "$KEY" ] || { echo "chave não encontrada: $KEY" >&2; exit 1; }
if git ls-files --error-unmatch "$KEY" >/dev/null 2>&1; then
  echo "a chave está no repositório git: recuse-se a usá-la e gere outra" >&2; exit 1
fi

WORK=target/publish/$TAG
if [ -e "$WORK" ]; then
  echo "$WORK já existe; apague-o para recomeçar" >&2; exit 1
fi
mkdir -p "$WORK"

echo "== baixando o rascunho $TAG"
gh release download "$TAG" -D "$WORK"
(cd "$WORK" && shasum -a 256 -c SHA256SUMS)

MAC="Arara-$VERSION-macos-aarch64.app.tar.gz"
LINUX="arara-$VERSION-linux-x86_64.tar.gz"
WIN="arara-$VERSION-windows-x64.tar.gz"
for f in "$MAC" "$LINUX" "$WIN"; do
  [ -f "$WORK/$f" ] || { echo "pacote ausente no lançamento: $f" >&2; exit 1; }
done

echo "== manifesto"
cargo build -q --release -p arara-update --bin arara-update-tool
TOOL=target/release/arara-update-tool
URL="$BASE/updates/$CHANNEL/$VERSION"
"$TOOL" manifest "$VERSION" "$CHANNEL" "$DAYS" \
  "macos-aarch64=$URL/$MAC@$WORK/$MAC" \
  "linux-x86_64=$URL/$LINUX@$WORK/$LINUX" \
  "windows-x86_64=$URL/$WIN@$WORK/$WIN" >"$WORK/manifest.json"
"$TOOL" sign "$KEY" "$WORK/manifest.json"
# Mesma verificação que o navegador faz, com as chaves embutidas nele.
"$TOOL" verify "$WORK/manifest.json"
cat "$WORK/manifest.json"
python3 -I tools/build-site.py "$WORK" "$VERSION" "$BASE/downloads/$VERSION" "$WORK/index.html"

HOST=${DEST%%:*} DIR=${DEST#*:}
echo
echo "Publicar $TAG no canal $CHANNEL em $DEST (atualização, downloads e página) e no GitHub? [s/N]"
read -r answer
[ "$answer" = "s" ] || { echo "nada foi publicado"; exit 1; }

echo "== enviando pacotes"
UPD="$DIR/updates/$CHANNEL"
ssh "$HOST" "mkdir -p '$UPD/$VERSION' '$DIR/site/downloads/$VERSION'"
rsync -a --checksum "$WORK/$MAC" "$WORK/$LINUX" "$WORK/$WIN" "$HOST:$UPD/$VERSION/"
(cd "$WORK" && rsync -a --checksum $(awk '{print $2}' SHA256SUMS | sed 's/^\*//') SHA256SUMS \
  "$HOST:$DIR/site/downloads/$VERSION/")
# Manifesto e assinatura sobem com nome provisório e são trocados em seguida
# (`mv`, atômico cada um). Um cliente que ler bem no meio só vê a assinatura
# não bater, não instala nada e tenta de novo na próxima verificação.
rsync -a "$WORK/manifest.json" "$HOST:$UPD/manifest.json.novo"
rsync -a "$WORK/manifest.json.sig" "$HOST:$UPD/manifest.json.sig.novo"
rsync -a "$WORK/index.html" "$HOST:$DIR/site/index.html.novo"
ssh "$HOST" "cd '$UPD' && mv -f manifest.json.sig.novo manifest.json.sig && mv -f manifest.json.novo manifest.json && mv -f '$DIR/site/index.html.novo' '$DIR/site/index.html'"

echo "== conferindo pela internet"
curl -fsS "$BASE/updates/$CHANNEL/manifest.json" -o "$WORK/publicado.json"
curl -fsS "$BASE/updates/$CHANNEL/manifest.json.sig" -o "$WORK/publicado.json.sig"
cmp "$WORK/publicado.json" "$WORK/manifest.json"
"$TOOL" verify "$WORK/publicado.json"
curl -fsSI "$URL/$MAC" >/dev/null
curl -fsSI "$BASE/downloads/$VERSION/SHA256SUMS" >/dev/null
curl -fsS "$BASE/" | grep -q "$VERSION"

if gh release view "$TAG" --json isDraft --jq .isDraft | grep -q true; then
  gh release edit "$TAG" --draft=false
fi
echo "Publicado: $TAG ($CHANNEL)"
