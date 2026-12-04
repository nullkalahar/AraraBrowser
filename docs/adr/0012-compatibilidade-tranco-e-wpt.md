# 0012 — Compatibilidade: Tranco top 1.000 e WPT

**Data:** 04/12/2026 · **Estado:** aceito

## Contexto
O painel de 30 sites escolhidos não mede o que o plano promete (≥ 98% do top
1.000 sem quebra visível, WPT no CI). Precisávamos de números para a web real e
para as especificações, rodando toda noite, sem executar código baixado.

## Decisão
- **Tranco top 1.000** (lista 94LV2, `tests/compat/tranco-top1000.txt`) em
  `tools/compat.py`:
  - uma verificação HTTP antes de abrir o navegador separa os domínios sem
    site (CDNs, DNS, telemetria), que ficam fora da porcentagem;
  - várias instâncias em paralelo (`--jobs`), cada uma com cópia do perfil
    base;
  - o log `arara::console` traz os erros de JS da página (os 5 primeiros vão
    ao painel), para separar "página em branco" legítima de app quebrado;
  - `--compare` aponta regressões em relação a uma rodada anterior.
- **WPT** com executor próprio (`tools/wpt/run.py`), não com `./wpt serve`:
  - o checkout do WPT é tratado só como **dados**: servimos os arquivos
    estáticos com um `ThreadingHTTPServer` nosso, rodado com `python3 -I`;
  - os embrulhos `.any.html` e `.window.html` são gerados pelo executor; um
    `testharnessreport.js` próprio envia o resultado por POST para um endereço
    absoluto (alguns testes trocam o `<base href>`);
  - os testes que precisam do servidor do WPT ficam de fora: `.sub.`,
    `.https.`, `.h2.`, `.www.`, workers, manuais e `testdriver.js`;
  - o fim da rodada é decidido pelo servidor: fila vazia e cada teste com
    resultado ou além do prazo. Um teste que trava não prende a rodada;
  - os diretórios estão em `tests/wpt/dirs.txt`; o resumo por diretório é
    comparado com `tests/wpt/baseline.json`, e a rodada noturna falha se algum
    diretório regredir.
- **Correção no Servo** encontrada pelo painel: `servo-net` 0.8 tinha um
  `unreachable!` na verificação de SRI com corpo incompleto, que derrubava o
  processo de conteúdo (bild.de, welt.de, people.com). O patch em
  `patches/servo-net` (via `[patch.crates-io]`) trata o caso como falha de
  integridade.

## Resultados (04/12/2026, macOS, build de lançamento)
- Tranco: 679 domínios com site; 549 ok (81%), 118 em branco, 9 esgotaram o
  tempo, 3 travaram (os 3 do SRI, corrigidos e verificados depois).
- WPT: 16 diretórios, 1.217 arquivos. Sem as tabelas de codificação legada,
  ~89% dos subtestes passam. O executor perdia alguns testes nessa rodada
  (corrigido depois), então a linha de base é um piso.

## Consequências
- A meta de 98% ainda está longe. O grupo "em branco" mistura apps JS que
  falham no Servo (YouTube sem feed, anthropic.com, stanford.edu) com páginas
  realmente mínimas. A triagem usa a coluna de erros de JS.
- A comparação com capturas do Chrome continua fora: exigiria rodar o Chrome
  no CI e um critério de diferença visual.
