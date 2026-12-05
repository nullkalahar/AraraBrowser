# 0023 — Áudio e vídeo pelo GStreamer

**Data:** 05/12/2026 · **Estado:** aceito (licenças: revisão jurídica pendente antes da beta pública)

## Contexto
Até aqui o Arara compilava o Servo sem mídia: `<video>` e `<audio>` não
tocavam, e sites como YouTube, Twitch e Dailymotion ficavam sem o principal.
O Servo 0.8 toca mídia pelo GStreamer (feature `media-gstreamer`): o
`servo-media-gstreamer` monta o pipeline (`playbin`) e entrega os quadros ao
WebRender. Sem a feature, usa um backend vazio.

## Decisão
- **Feature `media`** em `arara-engine` (liga `servo/media-gstreamer`) e em
  `arara-app`. Fica opcional para o build de desenvolvimento continuar sem
  GStreamer; o CI, o noturno e os scripts de pacote a ligam sempre.
- **Versão:** GStreamer 1.26.11 nos pacotes de macOS e Windows (o Servo pede
  ≥ 1.18; o `gstreamer-play` pede ≥ 1.20).
- **macOS:** `tools/gstreamer.sh` baixa os pacotes oficiais (runtime + devel)
  de gstreamer.freedesktop.org, confere o SHA-256 fixado e os **extrai** com
  `pkgutil --expand-full` para `.toolchain/gstreamer/<versão>` — nada em
  `/Library/Frameworks`, `~` ou Homebrew. `tools/package-macos.sh` chama
  `tools/gst_bundle.py`, que copia para `Arara.app/Contents/MacOS/lib` só os
  plugins que o Servo carrega (`servo/gstreamer_plugin_lists`) e o fecho das
  bibliotecas de que eles e o binário dependem (via `otool -L`); os rpaths
  absolutos da máquina de build saem e entram `@executable_path/lib` (binário)
  e `@loader_path` (bibliotecas). Bibliotecas universais são
  afinadas (`lipo -thin`) para a arquitetura do binário. Cada `.dylib` é
  assinada antes do `.app`. O framework não traz `pkg-config`; sem um no PATH,
  `tools/gstreamer.sh --env` aponta `PKG_CONFIG` para `tools/pkg-config.py`
  (só `--libs`/`--cflags`/`--modversion`/`--variable` e `Requires`). O
  `build.rs` do `arara-app` põe um rpath para o framework extraído no binário
  de desenvolvimento e nos testes. Fora do `.app`, os processos de conteúdo
  não leem o framework (a sandbox só libera a pasta do executável): para
  testar mídia sem empacotar, use `--single-process`.
- **Windows:** `tools/gstreamer.ps1` baixa os MSI oficiais (MSVC x86_64), confere
  o SHA-256 e os extrai com `msiexec /a` (instalação administrativa: copia os
  arquivos, não registra nada). O mesmo `gst_bundle.py` lê a tabela de imports
  dos PE e põe plugins e DLLs ao lado do `arara.exe`, no zip e no MSIX (onde
  são assinadas junto com o executável).
- **Linux:** GStreamer do sistema. O `.deb` declara as bibliotecas e os plugins
  `base`/`good` em `Depends` e `libav`, `bad` e o sink do PulseAudio/PipeWire
  em `Recommends` (algumas distribuições separam o libav por causa das
  patentes). O `.tar.gz` portátil também depende do GStreamer do sistema.
  O Flatpak usa o do runtime do Freedesktop 24.08 e declara a extensão
  `org.freedesktop.Platform.ffmpeg-full` para H.264/AAC.
- **Formatos da beta:** MP4 (H.264 + AAC), WebM (VP8/VP9 + Opus/Vorbis), Ogg,
  MP3 e WAV. Decodificação em software (libav, libvpx, opus); sem
  aceleração por hardware nesta fase.

### Sandbox do processo de conteúdo
O Servo roda o player no processo de conteúdo, que está na sandbox (ADR 0007
e 0010). O vídeo não precisa de nada novo (plugins na pasta do executável,
já legível). Para o som foram abertas duas exceções, as menores possíveis:
- **macOS:** `mach-lookup` de `com.apple.audio.audiohald` e
  `com.apple.audio.AudioComponentRegistrar`, e leitura das preferências
  `com.apple.coreaudio`. O microfone continua atrás da permissão do sistema
  (TCC). O VideoToolbox precisaria de IOKit, que continua negado: o
  `Info.plist` tira a vez do `vtdec` (`GST_PLUGIN_FEATURE_RANK`) e os
  decodificadores de software assumem.
- **Linux:** a pasta do socket do PulseAudio/PipeWire (`$XDG_RUNTIME_DIR/pulse`
  ou a de `PULSE_SERVER=unix:...`) fica visível, só leitura (conectar a um
  socket Unix não exige escrita), na raiz isolada do processo.

**Risco aceito:** pelo socket do PulseAudio um processo de conteúdo
comprometido poderia gravar do microfone no Linux, onde não há permissão do
sistema no meio. A correção é tirar o áudio do processo de conteúdo
(remotar a saída para o processo do navegador, como Firefox e Chrome fazem);
exige mudança no `servo-media` e fica como próximo passo.

O registro de plugins do GStreamer não consegue gravar o cache nem criar o
`gst-plugin-scanner` dentro da sandbox (`fork`/`exec` dão EPERM); o
GStreamer cai na leitura dentro do próprio processo, sem erro. No macOS o
`Info.plist` define `GST_REGISTRY_FORK=no` para nem tentar.

## Licenças e patentes
- **LGPL:** GStreamer (core, base, good, bad) e FFmpeg (via gst-libav) são
  LGPL-2.1+. O Arara (MPL-2.0) só **liga dinamicamente** às bibliotecas, sem
  modificá-las, o que a LGPL permite. Obrigações ao distribuir os pacotes de
  macOS e Windows: incluir o texto da LGPL e os avisos de copyright, indicar
  onde obter o código-fonte exato da versão distribuída (1.26.11, em
  gstreamer.freedesktop.org/src) e permitir trocar as bibliotecas (elas ficam
  como arquivos separados em `MacOS/lib` e ao lado do `.exe`). **Pendente:**
  gerar o arquivo de licenças de terceiros do pacote (Fase F).
- Nenhum plugin GPL entra: os plugins "ugly" (x264, etc.) não estão na lista
  do Servo, e os binários oficiais do GStreamer compilam o FFmpeg sem as
  partes GPL. O `gst_bundle.py` copia só a lista do Servo.
- **Patentes de H.264 e AAC:** decodificar H.264 e AAC é coberto por patentes
  administradas por pools (Via LA e outros). Há faixas sem royalty para
  distribuição gratuita e baixo volume, mas isso **não foi verificado
  juridicamente** e não pode ser presumido. Opções, da mais segura à mais
  simples:
  1. usar os decodificadores do sistema, já licenciados pelo fabricante —
     Media Foundation no Windows (plugin `mediafoundation`) e VideoToolbox/
     AudioToolbox no macOS (exige liberar IOKit na sandbox ou decodificar fora
     do processo de conteúdo);
  2. no Linux, não distribuir o decodificador: o usuário instala o
     `gstreamer1.0-libav` da distribuição (já é `Recommends`), e o Flatpak usa
     a extensão do Flathub;
  3. distribuir o libav como está (estado atual dos pacotes de macOS e
     Windows).
  Recomendação: (1) no Windows e no macOS antes da beta pública, (2) no Linux.
  Até a revisão jurídica, os pacotes com libav são só para a beta fechada.

## Tamanho do pacote
Medido no Mac (arm64, build de lançamento): ver a seção "Medição" abaixo,
preenchida a cada mudança da lista de plugins. O CI imprime o acréscimo no
passo "Pacote (macOS)" (`GStreamer: +N MB no .app`) e o tamanho do zip do
Windows.

## Verificação
- `tests/e2e/media.sh` (CI do Linux, sob xvfb, com servidor PulseAudio sem
  placa): gera com o ffmpeg um MP4 (H.264 + AAC) e um WebM (VP9 + Opus), abre
  a página pelo WebDriver, confere `canPlayType`, dá `play()` e exige, para os
  dois, sem erro, dimensões do vídeo e `currentTime` > 1 s. Guarda captura e
  log. Roda no processo de conteúdo com a sandbox completa.
- Testes de unidade: pasta do socket de som (`sound_socket_dir`) e o perfil do
  macOS com o áudio e ainda `deny default`.
- O teste de integração da sandbox (`content_sandbox`) continua passando com as
  exceções novas.

## Medição
Mac arm64, build de lançamento, 05/12/2026 (sem mídia: pacote de 04/12/2026).

| Artefato | Sem mídia | Com mídia | Acréscimo |
|---|---|---|---|
| `Arara.app` (em disco) | 137 MB | 204 MB | +67 MB (62 MB de GStreamer em 88 arquivos) |
| `Arara.dmg` | 53,4 MB | 79,5 MB | +26 MB |
| `.app.tar.gz` (atualização) | 47,4 MB | 71,7 MB | +24 MB |
| Windows (zip) | — | — | a medir no CI |
| Linux (.deb) | — | — | só dependências (GStreamer do sistema) |

Maiores peças: `libavcodec` (12,7 MB), `libMoltenVK` (7,3 MB, puxada pelo
`gstvulkan` via `applemedia`/`opengl`), `libcrypto` (6 MB, do `gstdtls`, só
para WebRTC), `libgio`, `libvpx`. Cortes possíveis: tirar WebRTC
(`gstwebrtc`, `gstdtls`, `gstnice`, `gstrtp*`) enquanto o Servo não o expõe
(`dom_webrtc_enabled` desligado) e o Vulkan. Conferido no pacote: todas as
dependências `@rpath` resolvem dentro de `MacOS/lib`, nenhum rpath absoluto,
só arm64, assinatura válida.
