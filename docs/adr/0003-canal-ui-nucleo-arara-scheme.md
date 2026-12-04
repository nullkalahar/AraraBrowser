# 0003 — Canal UI → núcleo pelo esquema `arara://` com token

**Data:** 04/12/2026 · **Estado:** aceito

## Contexto
A UI em HTML precisa mandar comandos ao núcleo (navegar, fechar aba…). A web
não pode, em hipótese alguma, conseguir disparar esses comandos.

## Decisão
- Registramos o esquema `arara` no `ProtocolRegistry` do Servo.
- A UI chama `fetch("arara://ui/cmd?t=TOKEN&c=JSON")`; o handler valida o
  token (128 bits aleatórios por execução, comparação em tempo constante),
  desserializa para um enum fechado (`UiMessage`) e envia por canal para a
  thread principal, acordando o loop de eventos.
- O token só existe na página `toolbar.html`, servida apenas como documento
  (nunca a um `fetch`), e a origem de `arara://` é opaca: outra página não lê.
- Núcleo → UI: `evaluate_javascript("arara.render(<json>)")` na webview da UI.
- A webview da UI recusa qualquer navegação para fora de `arara://ui/`.
- Respostas internas levam CSP restritiva e `Cache-Control: no-store`.

## Consequências
- Mensagens desconhecidas são rejeitadas pelo desserializador (enum fechado).
- Testes cobrem o formato das mensagens (`ui.rs`) e o token (`protocol.rs`).
