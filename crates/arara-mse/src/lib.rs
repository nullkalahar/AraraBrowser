//! Media Source Extensions (ADR 0024).
//!
//! O Servo 0.8 não tem `MediaSource` nem `SourceBuffer`. Este crate faz a parte
//! que não depende do motor:
//!
//! - [`ContentType`]: lê o tipo passado a `addSourceBuffer`/`isTypeSupported`;
//! - [`SegmentParser`]: separa os bytes de `appendBuffer` em segmentos de
//!   inicialização e de mídia (fMP4 e WebM) e extrai o tempo de cada quadro,
//!   mesmo quando um segmento chega dividido em vários `appendBuffer`;
//! - [`SourceBufferState`]: guarda os segmentos de um `SourceBuffer`, calcula
//!   `buffered`, aplica `timestampOffset` e o modo `sequence`, faz `remove()`,
//!   libera memória pela cota e devolve o que reenviar ao player num seek.
//!
//! Os bytes vão ao GStreamer como estão (o demuxer do GStreamer decodifica);
//! a análise aqui só serve para o tempo e para o que a especificação expõe ao
//! JavaScript.

mod buffer;
mod mime;
mod mp4;
mod ranges;
mod webm;

pub use buffer::{AppendError, AppendMode, PushSegment, SourceBufferState};
pub use mime::{CodecFamily, Container, ContentType};
pub use ranges::TimeRanges;

/// Uma faixa (pista) declarada no segmento de inicialização.
#[derive(Clone, Debug, PartialEq)]
pub struct TrackInfo {
    pub id: u32,
    pub kind: TrackKind,
    /// Código do formato no contêiner: `avc1`, `mp4a`, `vp09` (MP4) ou
    /// `V_VP9`, `A_OPUS` (WebM).
    pub codec: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrackKind {
    Video,
    Audio,
    Text,
    Other,
}

/// Segmento de inicialização: os bytes exatos a entregar ao demuxer antes
/// dos segmentos de mídia, e as faixas que ele declara.
#[derive(Clone, Debug, PartialEq)]
pub struct InitSegment {
    pub bytes: Vec<u8>,
    pub tracks: Vec<TrackInfo>,
}

/// Um quadro codificado, com tempos em segundos.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frame {
    pub track: u32,
    /// Tempo de apresentação.
    pub pts: f64,
    /// Tempo de decodificação.
    pub dts: f64,
    pub duration: f64,
    pub keyframe: bool,
}

impl Frame {
    pub fn end(&self) -> f64 {
        self.pts + self.duration
    }
}

/// Segmento de mídia completo: bytes que o demuxer entende sozinhos depois
/// do segmento de inicialização (`moof`+`mdat`, ou um `Cluster`).
#[derive(Clone, Debug, PartialEq)]
pub struct MediaSegment {
    pub bytes: Vec<u8>,
    pub frames: Vec<Frame>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Parsed {
    Init(InitSegment),
    Media(MediaSegment),
}

/// Bytes que não seguem o formato: a especificação manda encerrar o
/// `MediaSource` com erro de decodificação.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParseError(pub String);

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ParseError {}

/// Analisador incremental: guarda os bytes de um segmento incompleto até o
/// próximo `append`.
pub struct SegmentParser {
    inner: Inner,
}

enum Inner {
    Mp4(mp4::Parser),
    WebM(webm::Parser),
}

impl SegmentParser {
    pub fn new(container: Container) -> Self {
        let inner = match container {
            Container::Mp4 => Inner::Mp4(mp4::Parser::default()),
            Container::WebM => Inner::WebM(webm::Parser::default()),
        };
        Self { inner }
    }

    pub fn append(&mut self, data: &[u8]) -> Result<Vec<Parsed>, ParseError> {
        match &mut self.inner {
            Inner::Mp4(p) => p.append(data),
            Inner::WebM(p) => p.append(data),
        }
    }

    /// `abort()` e "reset parser state": descarta o que estava pela metade.
    /// O último segmento de inicialização continua valendo.
    pub fn reset(&mut self) {
        match &mut self.inner {
            Inner::Mp4(p) => p.reset(),
            Inner::WebM(p) => p.reset(),
        }
    }
}
