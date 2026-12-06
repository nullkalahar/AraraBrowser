# Mudanças

Formato: uma seção `## X.Y.Z` por lançamento; o `release.yml` usa a seção da
versão como notas do GitHub Release.

## 0.9.0

Primeira beta pública (em preparação).

### Novidades
- **Vídeo em sites com Media Source Extensions** (YouTube, Twitch, Vimeo,
  Reels): `MediaSource`, `SourceBuffer` e `URL.createObjectURL(mediaSource)`,
  com fMP4 (H.264, AAC) e WebM (VP8, VP9, Opus, Vorbis). Ver ADR 0024.

### Limitações conhecidas
- **Spotify, Netflix, Deezer, Globoplay e outros serviços com DRM não
  tocam.** Eles exigem o Widevine, um módulo do Google licenciado só por
  contrato (ADR 0024).
- No MSE ainda faltam `SourceBuffer.changeType()` e o modo `"sequence"`
  completo, e o vídeo AV1 depende de haver o decodificador `dav1d`.
