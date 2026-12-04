# 0015 — WebDriver para automação

**Data:** 04/12/2026 · **Estado:** aceito

## Contexto
Testes automatizados de sites (Selenium, WebdriverIO, ferramentas de QA)
precisam do WebDriver W3C. O Servo 0.8 publica o servidor dele
(`servo-webdriver-server`), mas deixa para quem embute o motor a parte de
janelas, abas, navegação, entrada e captura. Ele também escuta em `0.0.0.0`.

## Decisão
- `--webdriver [PORTA]` (padrão 4444) liga o servidor nesta execução. Não há
  opção nas configurações: é ferramenta de automação, não recurso do usuário.
- Patch em `patches/servo-webdriver-server`: escuta só em `127.0.0.1`. Em
  `0.0.0.0` qualquer máquina da rede abriria uma sessão e controlaria o
  navegador (scripts, cookies, capturas).
- O servidor entra pelo `arara-engine` (regra do ADR 0001). Os comandos
  chegam por um canal e são tratados no laço principal
  (`Browser::webdriver_command`):
  - script, foco e contexto vão ao motor;
  - janela (posição, tamanho, maximizar), abas (nova, fechar, listar,
    selecionar), navegação (abrir, recarregar, voltar, avançar, esperando o
    fim da carga), entrada (com espera do tratamento), captura e limpeza de
    cookies ficam com o navegador.
- Diálogos (`alert`/`confirm`/`prompt`) ainda não são expostos: o WebDriver
  vê "nenhum diálogo aberto".

## Verificação
- `tools/webdriver_smoke.py` (só biblioteca padrão): sessão, navegação,
  título, URL, script, clique num elemento, captura PNG, lista de abas.
  Roda no CI do Linux sob xvfb.
- Não foi rodado no Mac de desenvolvimento: abriria janelas na máquina do
  usuário. Aqui só compilamos e testamos a leitura da opção.

## Falta
- Diálogos no WebDriver.
- WebDriver BiDi: o Servo 0.8 não implementa. Fica para quando o motor tiver.
- Inspetor embutido: o DevTools continua pelo protocolo remoto (ADR da
  seção 11, `about:debugging` do Firefox).
