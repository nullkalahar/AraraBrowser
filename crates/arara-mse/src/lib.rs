//! Media Source Extensions (ADR 0024).
//!
//! O Servo 0.8 não tem `MediaSource` nem `SourceBuffer`. Este crate faz a parte
//! que não depende do motor:
//!
//! - [`ContentType`]: lê o tipo passado a `addSourceBuffer`/`isTypeSupported`;
//! - [`SegmentParser`]: separa os bytes de `appendBuffer` em segmentos de
//!   inicialização e de mídia (fMP4 e WebM) e extrai o tempo de cada quadro,
//!   mesmo quando um segmento chega dividido em vários `appendBuffer`;
//! - [`SourceBufferState`]: guarda os quadros de cada faixa de um
//!   `SourceBuffer`, calcula `buffered`, aplica `timestampOffset` e o modo
//!   `sequence`, faz `remove()`, libera memória pela cota e entrega ao player,
//!   em ordem de decodificação, os quadros a partir de um seek.
//!
//! O demultiplexador é este crate, como no MSE do WebKit: o GStreamer recebe
//! quadros prontos (com tempo, flag de quadro-chave e a configuração do codec
//! nas caps) por um `appsrc` por faixa (módulo `gst`, feature `gstreamer`).
//! Assim seek, `remove()` e `timestampOffset` ficam sob controle do MSE, e não
//! de um demuxer que espera um arquivo contínuo.

use std::ops::Range;
use std::sync::Arc;

mod buffer;
#[cfg(feature = "gstreamer")]
pub mod gst;
mod mime;
mod mp4;
mod ranges;
mod webm;

pub use buffer::{AppendError, AppendMode, Sample, SourceBufferState};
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
    pub config: CodecConfig,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrackKind {
    Video,
    Audio,
    Text,
    Other,
}

/// O que o decodificador precisa saber antes do primeiro quadro.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CodecConfig {
    /// Configuração do codec: `avcC`, `hvcC`, `av1C`, o AudioSpecificConfig
    /// do AAC, o `OpusHead` (convertido do `dOps` no MP4) ou os cabeçalhos
    /// do Vorbis (laços Xiph, como no `CodecPrivate` do WebM).
    pub private: Option<Vec<u8>>,
    pub width: u32,
    pub height: u32,
    pub channels: u32,
    pub sample_rate: u32,
}

/// Segmento de inicialização: as faixas que ele declara.
#[derive(Clone, Debug, PartialEq)]
pub struct InitSegment {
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

/// Segmento de mídia completo (`moof`+`mdat`, ou um `Cluster` ou parte
/// dele): os quadros e onde estão os bytes de cada um em `bytes`.
#[derive(Clone, Debug, PartialEq)]
pub struct MediaSegment {
    pub bytes: Arc<[u8]>,
    pub frames: Vec<Frame>,
    pub data: Vec<Range<usize>>,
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
