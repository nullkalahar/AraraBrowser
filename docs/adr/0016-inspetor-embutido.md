# 0016 — Inspetor embutido

**Data:** 04/12/2026 · **Estado:** aceito

## Contexto
O DevTools do Arara era só o servidor remoto do Servo, usado pelo
`about:debugging` do Firefox. Quem usa o Chrome espera que o F12 abra
ferramentas na hora, sem outro navegador. O Servo 0.8 não traz um inspetor
de interface.

## Decisão
- F12 (ou Cmd/Ctrl+Alt+I) abre `arara://inspect/` numa aba nova, inspecionando
  a aba que estava ativa. Continua liberando por 2 minutos a conexão do
  depurador remoto, linkado no inspetor.
- Três painéis:
  - **Elementos:** um script (`DOM_SNAPSHOT_JS`) lê a árvore do DOM com
    limites (14 níveis, 300 filhos por nó, 6.000 nós, 200 caracteres por
    texto ou atributo) e o layout calculado de cada elemento (`display`,
    largura × altura, visibilidade) e devolve JSON. Elementos com
    `display:none`, invisíveis ou sem tamanho aparecem em vermelho, o que
    ajuda a achar a causa de páginas em branco. O navegador transforma em HTML
    recolhível, com tudo escapado. "Atualizar" relê a árvore (ação com o
    token da interface);
  - **Console:** mensagens da página por nível (erro, aviso, info, log);
  - **Rede:** cada requisição que passa pelo interceptador, com tipo e se o
    AraraShield bloqueou.
- Os registros ficam só na memória: 500 por aba, 32 abas. Uma navegação de
  topo limpa os da aba, como "preservar log" desligado.

## Verificação
- Testes de unidade: renderização da árvore (escape de tags, atributos e
  texto, comentários, nós cortados), níveis do console, página sem aba alvo.
- Compila sem avisos novos.
- `tests/e2e/devtools.arara` abre uma página com `console.error`, aperta F12
  e captura o inspetor. Roda no E2E do CI. Rodado uma vez no Mac em
  04/12/2026, com autorização do usuário: a captura mostra a árvore com
  layout, `erro-de-teste` no console e a requisição do documento na rede.
  A primeira tentativa revelou um defeito na barra: URLs `data:` com espaço
  viravam busca. Corrigido em `arara-net/src/omnibox.rs`, com teste.

## Falta
- Todos os estilos computados de um elemento e edição de atributos.
- Depurador de JS (pontos de parada, passo a passo): continua pelo protocolo
  remoto.
- Atualização automática dos painéis enquanto a página muda.
