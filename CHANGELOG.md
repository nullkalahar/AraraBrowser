# Mudanças

Formato: uma seção `## X.Y.Z` por lançamento; o `release.yml` usa a seção da
versão como notas do GitHub Release.

## 0.9.0

Primeira beta pública (em preparação).

### Novidades
- **Vídeo em sites com Media Source Extensions** (YouTube, Twitch, Vimeo,
  Reels): `MediaSource`, `SourceBuffer` e `URL.createObjectURL(mediaSource)`,
  com fMP4 (H.264, AAC) e WebM (VP8, VP9, Opus, Vorbis). Ver ADR 0024.

### Correções
- A barra de endereço não cresce mais com endereços longos: antes ela
  empurrava os botões da direita para fora da janela.
- Windows: abrir o Arara não abre mais uma janela de console junto.
- Novo ícone, no estilo do ecossistema Arara (`packaging/icons/arara.svg`):
  no `.exe`, na janela e na barra de tarefas, no MSIX, no `.app` e nos pacotes
  do Linux.
- Uma página da web conseguia ler o texto da recusa ("proibido") ao pedir
  uma página interna `arara://` por `fetch()`. Agora a recusa é um erro de
  rede, sem corpo nem status (ADR 0018).
- O áudio e o vídeo tocam sem gravar o arquivo temporário de download
  progressivo, que a sandbox do processo de conteúdo proíbe no Linux.
- O pacote do Windows voltou a ser gerado: o `tools/gst_bundle.py` lia na
  ordem errada os campos das seções dos executáveis.

### Limitações conhecidas
- **Spotify, Netflix, Deezer, Globoplay e outros serviços com DRM não
  tocam.** Eles exigem o Widevine, um módulo do Google licenciado só por
  contrato (ADR 0024).
- No MSE ainda faltam `SourceBuffer.changeType()` e o modo `"sequence"`
  completo, e o vídeo AV1 depende de haver o decodificador `dav1d`.
