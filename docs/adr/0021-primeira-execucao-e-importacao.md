# 0021 — Primeira execução e importação de favoritos

**Data:** 05/12/2026 · **Estado:** aceito

## Contexto
Quem troca de navegador espera escolher o buscador, trazer os favoritos e
decidir sobre relatórios logo na primeira abertura, como no Chrome e no
Firefox. O consentimento para relatórios de travamento precisa ser pedido de
forma explícita.

## Decisão
- `arara://welcome` abre uma vez por perfil (`Settings::welcome_shown`, gravado
  ao mostrar) com quatro escolhas: buscador, relatórios de travamento
  (desmarcado), importar (navegadores encontrados vêm marcados; também um
  arquivo), navegador padrão (ADR 0019). "Pular" não muda nada. Não aparece
  na janela privativa nem em execuções automatizadas, a menos que se passe
  `--first-run`.
- Importação no `arara-storage` (`import.rs`):
  - Chrome, Chromium, Brave e Edge: `Bookmarks` (JSON) e `History` do perfil
    `Default`; a barra de favoritos vai para o topo, "Outros"/"Celular" viram
    pastas com o nome gravado pelo próprio navegador.
  - Firefox: `places.sqlite` do perfil modificado por último.
  - Safari e qualquer outro: o HTML exportado (formato Netscape), com um
    leitor tolerante (só `<H3>`, `<A>`, `<DL>`, entidades).
  - Bancos de outros navegadores são copiados (com o `-wal`) para uma pasta
    temporária e abertos somente leitura: o original não é tocado e pode
    estar em uso.
  - Grava numa pasta nova "Importados do X", numa transação; favoritos com
    URL já existente são pulados; só `http`, `https` e `file` (bookmarklets
    `javascript:` ficam de fora). Histórico: até 20.000 páginas, somadas ao
    existente, com a frecência recalculada.
- O Safari guarda os favoritos em `~/Library/Safari`, protegido pelo TCC
  (Acesso Total ao Disco); em vez de pedir essa permissão, orientamos a
  exportar o HTML.
- `arara://import` repete o formulário (Configurações e Favoritos linkam).
  `--import ARQUIVO` importa ao abrir (testes e administradores).

## Verificação
Testes de unidade com JSON do Chrome, HTML Netscape (aspas simples, sem
aspas, entidades, truncado, lixo), um `places.sqlite` sintético, duplicados e
reconhecimento por conteúdo. E2E (`tests/e2e/welcome.arara`,
`tests/e2e/import.arara`, só no CI): a página aparece e marca o perfil; o
`Bookmarks` de exemplo é importado e conferido no SQLite pelo `run.sh`.
