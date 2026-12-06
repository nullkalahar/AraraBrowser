# 0018 — Isolamento das páginas internas (`arara://`)

**Data:** 05/12/2026 · **Estado:** aceito

## Contexto
As páginas `arara://` mostram dados pessoais (histórico, favoritos) e algumas
carregam o token que autoriza comandos (`arara://ui/toolbar.html`,
configurações, downloads). Os comandos já exigiam o token, mas o handler do
esquema não olhava quem pedia a página: um site podia embutir
`arara://settings` num iframe e induzir um clique (clickjacking), navegar até
páginas internas e tentar lê-las por `fetch`.

O Servo dá origem opaca às cargas do próprio navegador e também a `arara:`,
`file:`, `data:` e iframes com `sandbox`. Só sites `http(s)` têm origem com
esquema, host e porta. Por isso a origem sozinha não separa uma página
interna de um contexto opaco criado por um site.

## Decisão
No `ProtocolHandler` (`crates/arara-app/src/protocol.rs`,
`internal_load_allowed`):
- **Frames:** nenhuma página `arara://` carrega dentro de frame, venha de onde
  vier. Nenhuma página interna usa iframe.
- **Sites (`http(s)`):** não leem páginas internas por `fetch` e não navegam
  até elas, exceto `arara://blocked`, para onde o AraraShield redireciona a
  partir da origem do site.
- **Dados pessoais só como documento:** histórico, favoritos, sobre, nova aba
  e devtools, como já eram configurações, downloads, falhas e inspetor. Assim
  nenhum contexto, nem opaco, os lê por `fetch`.
- O que continua acessível por `fetch` a contextos opacos: rotas que exigem o
  token (`ui/cmd`, `ui/suggest`, ações) e `newtab/resolve`, que só classifica
  texto.
- **Uma carga recusada é um erro de rede**, não uma resposta 403. Assim o
  `fetch()` do site rejeita sem ver corpo, status nem cabeçalhos. Com o 403,
  o site lia o corpo "proibido": a falha apareceu no CI de 06/12/2026 e foi
  corrigida no mesmo dia.

## Verificação
- Teste de unidade da regra.
- `tools/webdriver_smoke.py` (CI Linux): um site em `http://127.0.0.1` tenta
  ler `arara://ui/toolbar.html`, `arara://history/` e `arara://ui/cmd` por
  `fetch` e embutir `arara://settings/`; uma página `data:` tenta ler o
  histórico. O navegador ainda precisa abrir `arara://history/` normalmente.

## Consequências
- Links de sites para `arara://…` não abrem (como `chrome://` no Chrome).
- Se uma página interna precisar de iframe no futuro, a regra precisa de uma
  exceção explícita, com a origem da página que embute.
