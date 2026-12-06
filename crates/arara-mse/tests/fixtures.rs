//! Arquivos reais gerados pelo GStreamer (tests/fixtures/README.md): 3 s de
//! vídeo a 30 quadros/s com quadro-chave a cada segundo, ou ~3 s de áudio.

use arara_mse::{ContentType, PushSegment, SourceBufferState, TrackKind};

fn fixture(name: &str) -> Vec<u8> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name);
    std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// Envia em pedaços de tamanhos variados, como um player faz com o que baixa.
fn append_in_pieces(sb: &mut SourceBufferState, data: &[u8]) -> Vec<PushSegment> {
    let mut out = Vec::new();
    let mut pos = 0;
    let mut step = 1;
    while pos < data.len() {
        let end = (pos + step).min(data.len());
        out.extend(sb.append(&data[pos..end]).expect("formato válido"));
        pos = end;
        step = step * 7 % 4093 + 1;
    }
    out
}

fn check(mime: &str, file: &str, kind: TrackKind, min_end: f64, keyframes_per_second: bool) {
    let data = fixture(file);
    let mut sb = SourceBufferState::new(ContentType::parse(mime).unwrap());
    let pushed = append_in_pieces(&mut sb, &data);
    assert_eq!(sb.tracks().len(), 1, "{file}");
    assert_eq!(sb.tracks()[0].kind, kind, "{file}");
    assert!(matches!(pushed.first(), Some(PushSegment::Init(_))), "{file}");
    let media = pushed
        .iter()
        .filter(|p| matches!(p, PushSegment::Media { .. }))
        .count();
    assert!(media >= 2, "{file}: {media} segmentos");
    // O que entra no player é o que chegou, sem o que é só índice (mfra,
    // Cues, SeekHead), mais 19 bytes por pedaço de Cluster de tamanho
    // desconhecido (cabeçalho sintético) e o tamanho do Segment reescrito.
    let pushed_bytes: usize = pushed
        .iter()
        .map(|p| match p {
            PushSegment::Init(b) | PushSegment::Media { bytes: b, .. } => b.len(),
        })
        .sum();
    assert!(pushed_bytes <= data.len() + 8 + 19 * media, "{file}");
    let buffered = sb.buffered();
    assert_eq!(buffered.len(), 1, "{file}: {:?}", buffered.as_slice());
    let (start, end) = buffered.as_slice()[0];
    assert!(start.abs() < 0.1, "{file}: começa em {start}");
    assert!(end >= min_end && end < min_end + 0.5, "{file}: termina em {end}");
    if keyframes_per_second {
        // Seek para 2.5 s reenvia a partir do quadro-chave de 2 s.
        let replay = sb.replay_from(2.5);
        assert!(matches!(replay.first(), Some(PushSegment::Init(_))));
        assert!(replay.len() < pushed.len(), "{file}: reenviou tudo");
    }
}

#[test]
fn h264_fmp4() {
    check(
        r#"video/mp4; codecs="avc1.42c00d""#,
        "video-h264.mp4",
        TrackKind::Video,
        2.9,
        true,
    );
}

#[test]
fn aac_fmp4() {
    check(
        r#"audio/mp4; codecs="mp4a.40.2""#,
        "audio-aac.mp4",
        TrackKind::Audio,
        2.9,
        false,
    );
}

#[test]
fn vp9_webm() {
    check(
        r#"video/webm; codecs="vp9""#,
        "video-vp9.webm",
        TrackKind::Video,
        2.9,
        false,
    );
}

#[test]
fn vp9_webm_live_unknown_sizes() {
    check(
        r#"video/webm; codecs="vp9""#,
        "video-vp9-live.webm",
        TrackKind::Video,
        2.9,
        false,
    );
}

#[test]
fn opus_webm() {
    check(
        r#"audio/webm; codecs="opus""#,
        "audio-opus.webm",
        TrackKind::Audio,
        2.9,
        false,
    );
}
