# Patches no Servo

Cópias de crates publicados do Servo com correções que ainda não estão
upstream (ADR 0001). Ao atualizar o Servo, refaça cada patch sobre a versão
nova ou remova-o se a correção já tiver entrado.

| Crate | Versão | Arquivo | Correção |
|---|---|---|---|
| `servo-net` | 0.8.0 | `subresource_integrity.rs` | Verificar a integridade (SRI) de uma resposta com corpo incompleto caía num `unreachable!` e derrubava o processo do navegador (bild.de, welt.de, people.com no painel Tranco). Agora o recurso é recusado, como pede a especificação. |
| `servo-webdriver-server` | 0.8.0 | `lib.rs` | O servidor WebDriver escutava em `0.0.0.0`: qualquer máquina da rede poderia abrir uma sessão e controlar o navegador. Agora escuta só em `127.0.0.1`. |
| `servo-webgl` | 0.8.0 | `webgl_thread.rs` | Ao fechar o navegador, contextos WebGL ainda ocupados pelo WebRender (ou a saída da thread por canal fechado) eram descartados sem `destroy_context`, e o surfman entrava em pânico no macOS: 76 dos 679 sites do painel Tranco geravam um relatório de falha a cada fechamento. Agora os livres são destruídos e os ocupados, abandonados ao SO na saída. |
