# 0024 — Media Source Extensions (e por que não há DRM)

**Data:** 06/12/2026 · **Estado:** aceito

## Contexto
Depois do ADR 0023, o Arara toca um `<video>` cujo `src` aponta para um
arquivo. Os players dos sites grandes não funcionam assim. YouTube, Twitch,
Vimeo e os Reels do Instagram e do Facebook usam a **Media Source Extensions**
(MSE): o JavaScript baixa pedaços em fMP4 ou WebM e os entrega ao `<video>`
por `MediaSource` e `SourceBuffer`. O Servo 0.8 não tem essas interfaces, e o
player do site, sem achar suporte, não toca nada.

Spotify, Netflix, Deezer e Globoplay também exigem **DRM** (EME com
Widevine). Isso é tratado em separado, no fim deste ADR.

## Decisão
O MSE segue o modelo do WebKit: o navegador analisa os segmentos e entrega
**quadros**, não bytes, ao GStreamer.

- **Crate `arara-mse`**, em Rust puro e testável sem motor:
  - analisa segmentos fMP4 (`moov` e `moof`/`tfdt`/`trun`) e WebM (`Tracks` e
    `Cluster`/`SimpleBlock`, inclusive clusters de tamanho desconhecido e
    *lacing*);
  - guarda o estado de cada `SourceBuffer`: quadros por faixa, `buffered`,
    `timestampOffset`, janela de append, `remove()` e liberação de quadros
    pela cota (150 MB para vídeo, 12 MB para áudio);
  - com a feature `gstreamer`, fornece a fonte `araramsesrc` (URI
    `servomse://`), com **um `appsrc` por faixa**. As *caps* saem do segmento
    de inicialização (`avcC`, `hvcC`, `av1C`, ASC do AAC, `OpusHead`,
    cabeçalhos Vorbis). `seek-data` reposiciona o cursor de cada faixa. O EOS
    só sai depois de `endOfStream()` e do último quadro.
- **Patches** (`patches/`, ver `patches/README.md`):
  - `servo-media-player`: `StreamType::MediaSource` e os métodos `mse_*` da
    trait `Player`;
  - `servo-media-gstreamer`: o `playbin3` usa `araramsesrc` nesse modo;
  - `servo-script-bindings`: `MediaSource.webidl`, `SourceBuffer.webidl`,
    `SourceBufferList.webidl` e `URL.createObjectURL(Blob or MediaSource)`;
  - `servo-script`: o DOM (`dom/mse/`) e o `HTMLMediaElement`. Um blob URL de
    `MediaSource` abre o elemento sem baixar nada e dispara `sourceopen`.
    Quando todos os `SourceBuffer` têm o segmento de inicialização, eles vão
    para o player (`mse_attach`), e cada `appendBuffer` avisa que há quadros
    novos (`mse_feed`). `duration`, `buffered` e `seekable` passam a vir do
    `MediaSource`.
- **`isTypeSupported`:** responde "sim" só se o `arara-mse` sabe analisar o
  contêiner e o GStreamer empacotado tem o decodificador. Hoje isso cobre
  H.264, VP8, VP9, AAC, Opus e Vorbis. O AV1 entra se houver `dav1d` (o
  pacote não traz), e o H.265 ainda não entra. Assim o YouTube escolhe VP9 ou
  H.264.
- **Blob URLs de `MediaSource`** ficam num registro da thread de script, com
  referência forte até `revokeObjectURL`, como manda a especificação.
- **Testes:**
  - unitários e com segmentos reais (`crates/arara-mse/tests/fixtures`);
  - um pipeline sem janela que toca fMP4 e WebM até o EOS e faz seek
    (`cargo test -p arara-mse --features gstreamer`, no CI do Linux);
  - E2E `tests/pages/media/mse.html` (`tests/e2e/media.sh`): dois
    `SourceBuffer` fMP4 e um WebM, com `buffered`, play, seek e `ended`. O
    WebM de teste é gerado sem `-dash 1`, porque o muxer do ffmpeg só aceita
    uma faixa nesse modo; os Clusters começam num quadro-chave a cada 1 s;
  - no noturno, `tools/video_sites.py` registra se YouTube, Twitch e Vimeo
    tocam. Só informa, sem derrubar o noturno.

## Resultado no CI
Em 06/12/2026 (execuções 47676698632 e 47680918108, Linux sob xvfb), passaram:
- os testes do `arara-mse` com GStreamer: fMP4 e WebM tocam até o EOS, com
  seek;
- o E2E `mse.html`: `isTypeSupported`, `buffered` até 4 s, play, seek para
  2,5 s e `ended`, nos dois formatos.

A execução 47680918108 (commit a3ad57a) ficou verde nos 7 jobs: Núcleo e
Navegador em Linux, macOS e Windows, e a cadeia de suprimentos.

No macOS e no Windows o navegador compila com o MSE, mas o E2E de mídia roda
só no Linux. O YouTube real ainda não foi testado: o noturno
(`tools/video_sites.py`) é que vai registrar se ele toca.

## O que falta (conhecido)
- `SourceBuffer.changeType()` (responde `NotSupportedError`) e o modo
  `"sequence"` completo (o `mode` é aceito, mas os tempos não são gerados).
- Acrescentar `SourceBuffer` depois que o player recebeu as faixas
  (`QuotaExceededError`).
- `ManagedMediaSource`, MSE em *workers*, `audioTracks`/`videoTracks` do
  `SourceBuffer`, `MediaCapabilities.decodingInfo`, `videoPlaybackQuality` e
  `requestVideoFrameCallback`.
- O `readyState` do elemento continua guiado pelo player (preroll do
  GStreamer), e não pelo `buffered` como na especificação. Com isso,
  `waiting`/`canplay` podem vir em momentos diferentes dos outros navegadores.
- Os registros de blob URL não são limpos quando o documento sai; um
  `MediaSource` nunca revogado fica vivo até a thread de script terminar.
- Conteúdo criptografado (`encv`/`enca`, `senc`, `ContentEncodings`) é
  recusado como erro de decodificação.

Esperamos arestas no YouTube real: seek, troca de qualidade e anúncios. Elas
serão corrigidas na ordem em que travarem. O caminho de longo prazo é mandar
o MSE para o Servo upstream, o que também reduz o custo de manter o
`servo-script` em `patches/` na troca para o Servo 0.9.

## DRM (EME + Widevine): não implementado
Spotify, Netflix, Deezer e Globoplay só tocam com o CDM Widevine. Ele é um
módulo fechado do Google:
- só é distribuído a quem assina contrato com o Google;
- os serviços pagos ainda exigem a assinatura VMP do navegador.

Baixar o módulo do Chrome e carregá-lo violaria essa licença, e **o Arara não
fará isso**. A API EME com o sistema aberto "Clear Key" não destrava nenhum
desses serviços, então fica fora por ora. O caminho é pedir o licenciamento
do Widevine ao Google (widevine.com). Se for concedido, um novo ADR trata da
ponte EME ↔ CDM. Até lá, esses serviços aparecem na lista de limitações
conhecidas.

## Consequências
- `servo-script` e `servo-script-bindings` passam a ser compilados a partir de
  `patches/`. O build no CI fica mais lento quando esses crates mudam, e a
  atualização do Servo exige reaplicar as mudanças marcadas com
  "Arara (ADR 0024)".
- A fonte MSE roda no mesmo processo e na mesma sandbox da mídia do ADR 0023
  e não abre arquivos nem rede.
