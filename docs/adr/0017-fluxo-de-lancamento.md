# 0017 — Fluxo de lançamento da beta

**Data:** 05/12/2026 · **Estado:** aceito

## Contexto
A beta pública sai por download direto nos três sistemas, ainda sem
certificados de assinatura de código (Apple Developer e Authenticode virão
depois). O atualizador (ADR 0009, 0014) só aceita manifestos assinados pela
chave Ed25519 embutida no binário; o servidor é o `arara-collector`
(ADR 0013) no arara-brain, atrás do Caddy.

## Decisão
- **Versões só numéricas** (`0.9.0`, `0.9.1`…) com o canal `beta` no
  manifesto. Sufixos como `-beta.1` quebram o MSIX (4 números), o
  `CFBundleVersion` do macOS e a revisão do `.deb`. Até a 1.0 todo lançamento
  é beta. O comparador do atualizador segue o SemVer também nos sufixos
  (`beta.10` > `beta.2`), para quando houver.
- **Configuração no build, não no código:** `ARARA_RELEASE_UPDATE_URL`,
  `ARARA_RELEASE_CRASH_URL`, `ARARA_CHANNEL` e `ARARA_COMMIT` entram via
  `option_env!`. Builds locais saem sem URLs (nada sai da máquina) e com
  canal `beta`. `arara --version` mostra versão, canal e commit.
- **CI constrói, pessoa publica.** A tag `vX.Y.Z` dispara `release.yml`:
  - confere tag = versão do `Cargo.toml`, URLs https definidas e que
    `release-key.pub` não é a chave de desenvolvimento;
  - constrói nos 3 sistemas com as URLs de produção embutidas;
  - cria um rascunho de GitHub Release com os pacotes e `SHA256SUMS`.
- **A chave privada nunca vai ao CI.** `tools/publish-release.sh`, na máquina
  de quem guarda a chave: baixa o rascunho, confere os SHA-256, monta e
  assina o manifesto (válido por 45 dias), confere com as chaves embutidas,
  pede confirmação, envia os pacotes ao servidor e troca o manifesto, confere
  pela internet e publica o rascunho.
- **Layout no servidor** (`/srv/arara`; o Caddy serve `site/` na raiz e
  `updates/` em `/updates/`): `updates/<canal>/manifest.json(.sig)`,
  `updates/<canal>/<versão>/<pacote>.tar.gz`, `site/downloads/<versão>/*`
  (todos os pacotes e `SHA256SUMS`) e `site/index.html`. O repositório é
  privado, então os arquivos do GitHub Release não servem para o público.
- **Página de download** gerada a cada lançamento por `tools/build-site.py`
  a partir de `packaging/site/index.html` e do `SHA256SUMS`; falha se faltar
  pacote. Destaca o pacote do sistema de quem visita, sem enviar nada.
- macOS só Apple Silicon (o runner é arm64); Intel fica fora da beta.

## Antes do primeiro lançamento
1. Gerar a chave de produção num computador sem rede:
   `arara-update-tool keygen producao.key producao.pub`.
2. Pôr o conteúdo de `producao.pub` em `crates/arara-update/release-key.pub`
   e commitar. A privada fica fora de qualquer repositório, com cópia de
   segurança offline.
3. Definir as variáveis do repositório `ARARA_UPDATE_URL` e
   `ARARA_CRASH_URL`.

## Consequências
- Manifesto expira em 45 dias: sem lançamento novo, rodar o
  `publish-release.sh` de novo com a mesma tag só para reassinar.
- Os pacotes sem assinatura de código pedem um passo manual na primeira
  abertura (Gatekeeper/SmartScreen), documentado na página de download.
- Perder a chave privada obriga a um lançamento manual com uma chave nova
  embutida; vazá-la permite atualizações maliciosas até esse lançamento.
