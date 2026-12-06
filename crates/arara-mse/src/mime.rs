//! Tipo MIME de `addSourceBuffer`/`isTypeSupported`, como
//! `video/mp4; codecs="avc1.4d401f, mp4a.40.2"`.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Container {
    Mp4,
    WebM,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContentType {
    pub container: Container,
    pub audio_only: bool,
    /// Códigos de `codecs=`, sem espaços, na ordem dada.
    pub codecs: Vec<String>,
}

/// Família de um código de `codecs=`, para saber se há decodificador.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CodecFamily {
    H264,
    H265,
    Vp8,
    Vp9,
    Av1,
    Aac,
    Mp3,
    Opus,
    Vorbis,
    Flac,
    Ac3,
    Eac3,
}

impl ContentType {
    /// `None` para tipos que não são de mídia segmentada (o `isTypeSupported`
    /// responde `false`).
    pub fn parse(mime: &str) -> Option<Self> {
        let mut parts = mime.split(';');
        let essence = parts.next()?.trim().to_ascii_lowercase();
        let (container, audio_only) = match essence.as_str() {
            "video/mp4" => (Container::Mp4, false),
            "audio/mp4" => (Container::Mp4, true),
            "video/webm" => (Container::WebM, false),
            "audio/webm" => (Container::WebM, true),
            _ => return None,
        };
        let mut codecs = Vec::new();
        for param in parts {
            let Some((name, value)) = param.split_once('=') else {
                continue;
            };
            if !name.trim().eq_ignore_ascii_case("codecs") {
                continue;
            }
            let value = value.trim().trim_matches('"');
            codecs.extend(
                value
                    .split(',')
                    .map(|c| c.trim().to_string())
                    .filter(|c| !c.is_empty()),
            );
        }
        Some(Self {
            container,
            audio_only,
            codecs,
        })
    }

    /// Famílias dos codecs declarados; `None` se algum for desconhecido ou
    /// não couber no contêiner.
    pub fn codec_families(&self) -> Option<Vec<CodecFamily>> {
        self.codecs
            .iter()
            .map(|c| {
                let family = codec_family(c)?;
                let fits = match self.container {
                    Container::Mp4 => !matches!(family, CodecFamily::Vp8 | CodecFamily::Vorbis),
                    Container::WebM => matches!(
                        family,
                        CodecFamily::Vp8
                            | CodecFamily::Vp9
                            | CodecFamily::Av1
                            | CodecFamily::Opus
                            | CodecFamily::Vorbis
                    ),
                };
                let video = matches!(
                    family,
                    CodecFamily::H264
                        | CodecFamily::H265
                        | CodecFamily::Vp8
                        | CodecFamily::Vp9
                        | CodecFamily::Av1
                );
                (fits && !(self.audio_only && video)).then_some(family)
            })
            .collect()
    }
}

fn codec_family(codec: &str) -> Option<CodecFamily> {
    let lower = codec.to_ascii_lowercase();
    let prefix = lower.split('.').next().unwrap_or("");
    Some(match prefix {
        "avc1" | "avc3" => CodecFamily::H264,
        "hvc1" | "hev1" => CodecFamily::H265,
        "vp8" => CodecFamily::Vp8,
        "vp9" | "vp09" => CodecFamily::Vp9,
        "av01" => CodecFamily::Av1,
        // mp4a.40.x é AAC; mp4a.69/6B é MP3 em MP4.
        "mp4a" => match lower.as_str() {
            "mp4a.69" | "mp4a.6b" => CodecFamily::Mp3,
            _ => CodecFamily::Aac,
        },
        "mp3" => CodecFamily::Mp3,
        "opus" => CodecFamily::Opus,
        "vorbis" => CodecFamily::Vorbis,
        "flac" | "fla" => CodecFamily::Flac,
        "ac-3" => CodecFamily::Ac3,
        "ec-3" => CodecFamily::Eac3,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_youtube_types() {
        let t = ContentType::parse(r#"video/mp4; codecs="avc1.4d401f""#).unwrap();
        assert_eq!(t.container, Container::Mp4);
        assert_eq!(t.codecs, vec!["avc1.4d401f"]);
        assert_eq!(t.codec_families(), Some(vec![CodecFamily::H264]));

        let t = ContentType::parse(r#"audio/webm; codecs="opus""#).unwrap();
        assert!(t.audio_only);
        assert_eq!(t.codec_families(), Some(vec![CodecFamily::Opus]));

        let t = ContentType::parse(r#"video/webm;codecs="vp09.00.51.08.01.01.01.01.00""#).unwrap();
        assert_eq!(t.codec_families(), Some(vec![CodecFamily::Vp9]));

        let t = ContentType::parse(r#"video/mp4; codecs="avc1.64001F, mp4a.40.2""#).unwrap();
        assert_eq!(
            t.codec_families(),
            Some(vec![CodecFamily::H264, CodecFamily::Aac])
        );
    }

    #[test]
    fn rejects_mismatches() {
        assert!(ContentType::parse("video/x-flv").is_none());
        assert!(ContentType::parse("text/html").is_none());
        // Vídeo num tipo de áudio, VP8 em MP4, codec inventado.
        let t = ContentType::parse(r#"audio/mp4; codecs="avc1.4d401f""#).unwrap();
        assert_eq!(t.codec_families(), None);
        let t = ContentType::parse(r#"video/mp4; codecs="vp8""#).unwrap();
        assert_eq!(t.codec_families(), None);
        let t = ContentType::parse(r#"video/webm; codecs="xyz""#).unwrap();
        assert_eq!(t.codec_families(), None);
    }
}
