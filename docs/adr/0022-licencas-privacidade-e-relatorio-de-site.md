# 0022 — Licenças, privacidade e relatório "Site não funciona"

**Data:** 05/12/2026 · **Estado:** aceito

## Contexto
Distribuir o binário exige levar as licenças dos ~880 crates que vão nele, e a
beta precisa dizer com clareza o que sai do computador. Também queremos
saber, pelos usuários reais, quais sites quebram no motor.

## Decisão
- `LICENSE` com o texto da MPL-2.0 (já declarada no `Cargo.toml`).
- `THIRD_PARTY_NOTICES` gerado por `tools/third_party_notices.py`, não pelo
  cargo-about: lê `cargo metadata`, segue só as dependências normais do
  `arara-app` (o que vai no executável, todas as plataformas) e junta os
  arquivos de licença de cada crate, com textos iguais uma vez só. Sem
  ferramenta nova para instalar no CI; o `cargo-deny` continua vetando
  licenças fora da lista. `--check` falha se um crate não declarar licença.
  Gerado no CI antes do build; o `build.rs` do `arara-app` o embute em
  `arara://about/licencas` e os scripts de pacote copiam `LICENSE` e
  `THIRD_PARTY_NOTICES` (macOS `Contents/Resources`, Linux `share/doc/arara`,
  zip/MSIX na raiz, Flatpak `share/licenses`). Crates sem arquivo de licença
  (alguns `mozjs_*`, `objc2`…) aparecem listados com a expressão SPDX.
- `docs/PRIVACIDADE.md` (referência) e `docs/PRIVACY.md`, embutidos em
  `arara://about/privacidade` e linkados em `arara://about`, nas
  Configurações e na primeira execução. Decisão sobre sugestões de busca: o
  Arara não consulta o buscador enquanto você digita; se um dia consultar,
  virá desligado.
- "Site não funciona…" no menu (`Command::ReportSite`): o navegador guarda o
  endereço da aba e os erros do console (do inspetor) e abre `arara://report`,
  que mostra exatamente o que vai — endereço sem consulta/fragmento/usuário,
  tipo de problema, comentário opcional (até 1.000 caracteres), até 10 erros
  de 300 caracteres, versão e sistema — e só envia no clique (com o token da
  interface; um envio por rascunho).
- `POST /v1/compat` no `arara-collector`: até 64 KB, mesmo limite de taxa dos
  travamentos, relê no tipo `CompatReport` (campos extras somem), chama
  `sanitize()` de novo (não confia no cliente), recusa páginas que não sejam
  http(s) e grava em `<dados>/compat/<dia>/`. O endereço do cliente vem de
  `ARARA_COMPAT_URL` ou `RELEASE_COMPAT_URL` (vazio até o servidor existir).

## Verificação
Testes: limpeza e limites do relatório, rota do coletor com cliente
malicioso (consulta na URL, campo `cookies`, 50 erros, página interna, corpo
grande), markdown dos documentos, página de licenças nos dois idiomas. O
gerador foi rodado localmente (884 crates, ~1,1 MB). E2E `report.arara`
captura a prévia no CI.
