# Patches no Servo

Cópias de crates publicados do Servo com correções que ainda não estão
upstream (ADR 0001). Ao atualizar o Servo, refaça cada patch sobre a versão
nova ou remova-o se a correção já tiver entrado.

Toda cópia leva `publish = false` no `Cargo.toml`: ela nunca vai para o
crates.io. Sem isso, o `cargo deny` recusa as que dependem de crates do Arara
por caminho (`arara-mse`).

| Crate | Versão | Arquivo | Correção |
|---|---|---|---|
| `servo-media-gstreamer` | 0.8.0 | `player.rs`, `Cargo.toml` | Media Source Extensions (ADR 0024): com `StreamType::MediaSource`, o `playbin3` usa a fonte `araramsesrc` do `arara-mse` (URI `servomse://`, um `appsrc` por faixa), e os comandos `mse_*` da trait `Player` chegam a ela. Seek e taxa de reprodução valem também para esse tipo. Sem download progressivo (`flags` `download` do `playbin3`): ele grava um arquivo temporário em `~/.cache`, que a sandbox do processo de conteúdo proíbe (ADR 0023). |
| `servo-media-player` | 0.8.0 | `lib.rs`, `Cargo.toml` | Media Source Extensions (ADR 0024): `StreamType::MediaSource` e os métodos `mse_attach`/`mse_feed`/`mse_set_ended`/`mse_set_duration` na trait `Player` (com implementação padrão que recusa, para os outros backends). |
| `servo-net` | 0.8.0 | `subresource_integrity.rs` | Verificar a integridade (SRI) de uma resposta com corpo incompleto caía num `unreachable!` e derrubava o processo do navegador (bild.de, welt.de, people.com no painel Tranco). Agora o recurso é recusado, como pede a especificação. |
| `servo-script-bindings` | 0.8.0 | `webidls/MediaSource.webidl`, `webidls/SourceBuffer.webidl`, `webidls/SourceBufferList.webidl` (novos), `webidls/URL.webidl`, `codegen/Bindings.conf` | Media Source Extensions (ADR 0024): as três interfaces e `createObjectURL((Blob or MediaSource) obj)`. |
| `servo-script` | 0.8.0 | `dom/mse/` (novo), `dom/mod.rs`, `dom/url/url.rs`, `dom/html/embedded_content/htmlmediaelement.rs`, `Cargo.toml` | Media Source Extensions (ADR 0024): `MediaSource`, `SourceBuffer` e `SourceBufferList` sobre o `arara-mse`; blob URLs de `MediaSource` em `createObjectURL`/`revokeObjectURL`; o `HTMLMediaElement` abre esse blob URL sem baixar nada (`StreamType::MediaSource`), entrega os `SourceBuffer` ao player e tira `duration`, `buffered` e `seekable` do `MediaSource`. Trechos marcados com "Arara (ADR 0024)". |
| `servo-webdriver-server` | 0.8.0 | `lib.rs` | O servidor WebDriver escutava em `0.0.0.0`: qualquer máquina da rede poderia abrir uma sessão e controlar o navegador. Agora escuta só em `127.0.0.1`. |
| `servo-webgl` | 0.8.0 | `webgl_thread.rs` | Ao fechar o navegador, contextos WebGL ainda ocupados pelo WebRender (ou a saída da thread por canal fechado) eram descartados sem `destroy_context`, e o surfman entrava em pânico no macOS: 76 dos 679 sites do painel Tranco geravam um relatório de falha a cada fechamento. Agora os livres são destruídos e os ocupados, abandonados ao SO na saída. |
