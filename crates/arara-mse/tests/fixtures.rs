//! Arquivos reais gerados pelo GStreamer (tests/fixtures/README.md): 3 s de
//! vídeo a 30 quadros/s com quadro-chave a cada segundo, ou ~3 s de áudio.

use arara_mse::{ContentType, SourceBufferState, TrackKind};

fn fixture(name: &str) -> Vec<u8> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name);
    std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// Envia em pedaços de tamanhos variados, como um player faz com o que baixa.
fn append_in_pieces(sb: &mut SourceBufferState, data: &[u8]) -> usize {
    let mut frames = 0;
    let mut pos = 0;
    let mut step = 1;
    while pos < data.len() {
        let end = (pos + step).min(data.len());
        frames += sb.append(&data[pos..end]).expect("formato válido");
        pos = end;
        step = step * 7 % 4093 + 1;
    }
    frames
}

struct Expect {
    kind: TrackKind,
    codec: &'static str,
    /// Configuração do codec obrigatória (avcC, AudioSpecificConfig, OpusHead).
    private: bool,
    min_frames: usize,
}

fn check(mime: &str, file: &str, expect: Expect) {
    let data = fixture(file);
    let mut sb = SourceBufferState::new(ContentType::parse(mime).unwrap());
    let frames = append_in_pieces(&mut sb, &data);
    assert_eq!(sb.tracks().len(), 1, "{file}");
    let track = &sb.tracks()[0];
    assert_eq!(track.kind, expect.kind, "{file}");
    assert_eq!(track.codec, expect.codec, "{file}");
    assert_eq!(track.config.private.is_some(), expect.private, "{file}");
    if expect.kind == TrackKind::Video {
        assert_eq!((track.config.width, track.config.height), (160, 90), "{file}");
    } else {
        assert_eq!(track.config.channels, 2, "{file}");
        assert_eq!(track.config.sample_rate, 48_000, "{file}");
    }
    assert!(frames >= expect.min_frames, "{file}: {frames} quadros");
    let buffered = sb.buffered();
    assert_eq!(buffered.len(), 1, "{file}: {:?}", buffered.as_slice());
    let (start, end) = buffered.as_slice()[0];
    assert!(start.abs() < 0.1, "{file}: começa em {start}");
    assert!((2.9..3.5).contains(&end), "{file}: termina em {end}");
    // Entrega em ordem de decodificação, sem quadro vazio.
    let id = track.id;
    let mut count = 0;
    let mut last_dts = f64::NEG_INFINITY;
    while let Some(s) = sb.next_sample(id) {
        assert!(!s.data().is_empty(), "{file}");
        assert!(s.frame.dts > last_dts, "{file}");
        last_dts = s.frame.dts;
        count += 1;
    }
    assert_eq!(count, frames, "{file}");
    // Seek para 2.5 s: começa num quadro-chave em ou antes de 2.5 s.
    sb.seek(2.5);
    let first = sb.next_sample(id).unwrap();
    assert!(first.frame.keyframe && first.frame.pts <= 2.5, "{file}");
    if expect.kind == TrackKind::Video {
        assert!(
            first.frame.pts > 1.5,
            "{file}: voltou demais ({})",
            first.frame.pts
        );
    }
}

#[test]
fn h264_fmp4() {
    check(
        r#"video/mp4; codecs="avc1.42c00d""#,
        "video-h264.mp4",
        Expect {
            kind: TrackKind::Video,
            codec: "avc1",
            private: true,
            min_frames: 90,
        },
    );
}

#[test]
fn aac_fmp4() {
    check(
        r#"audio/mp4; codecs="mp4a.40.2""#,
        "audio-aac.mp4",
        Expect {
            kind: TrackKind::Audio,
            codec: "mp4a",
            private: true,
            min_frames: 130,
        },
    );
}

#[test]
fn vp9_webm() {
    check(
        r#"video/webm; codecs="vp9""#,
        "video-vp9.webm",
        Expect {
            kind: TrackKind::Video,
            codec: "V_VP9",
            private: false,
            min_frames: 90,
        },
    );
}

#[test]
fn vp9_webm_live_unknown_sizes() {
    check(
        r#"video/webm; codecs="vp9""#,
        "video-vp9-live.webm",
        Expect {
            kind: TrackKind::Video,
            codec: "V_VP9",
            private: false,
            min_frames: 90,
        },
    );
}

#[test]
fn opus_webm() {
    check(
        r#"audio/webm; codecs="opus""#,
        "audio-opus.webm",
        Expect {
            kind: TrackKind::Audio,
            codec: "A_OPUS",
            private: true,
            min_frames: 140,
        },
    );
}
