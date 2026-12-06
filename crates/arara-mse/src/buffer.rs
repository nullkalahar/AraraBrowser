//! Estado de um `SourceBuffer`: segmentos guardados, `buffered`,
//! `timestampOffset`, `remove()`, cota e reenvio num seek.
//!
//! O demuxer do GStreamer recebe os bytes de cada segmento como chegaram. Por
//! isso o que se guarda aqui é o segmento inteiro (para reenviar depois de um
//! seek) e o tempo de cada quadro (para o que o JavaScript enxerga). Um
//! `remove()` que corta um segmento pela metade some do `buffered`, mas o
//! segmento continua guardado inteiro até não restar quadro nenhum dele.

use std::collections::HashSet;
use std::sync::Arc;

use crate::mime::{Container, ContentType};
use crate::ranges::TimeRanges;
use crate::{Frame, ParseError, Parsed, SegmentParser, TrackInfo, TrackKind};

/// Cotas por `SourceBuffer`, as mesmas do Chromium.
const VIDEO_QUOTA: usize = 150 * 1024 * 1024;
const AUDIO_QUOTA: usize = 12 * 1024 * 1024;
/// O que fica guardado atrás da posição atual na liberação pela cota.
const KEEP_BEHIND: f64 = 10.0;
const KEEP_AHEAD: f64 = 10.0;
/// Folga máxima entre quadros que ainda conta como contínuo.
const MAX_GAP_TOLERANCE: f64 = 0.5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppendMode {
    Segments,
    Sequence,
}

/// O que entregar ao player, na ordem.
#[derive(Clone, Debug, PartialEq)]
pub enum PushSegment {
    /// Segmento de inicialização (novo, ou repetido antes de um reenvio).
    Init(Arc<[u8]>),
    /// Segmento de mídia; `offset` (segundos) soma-se aos tempos do
    /// contêiner (`timestampOffset`).
    Media { bytes: Arc<[u8]>, offset: f64 },
}

#[derive(Debug, PartialEq)]
pub enum AppendError {
    /// Bytes fora do formato: o `MediaSource` termina com erro de decodificação.
    Parse(ParseError),
}

impl From<ParseError> for AppendError {
    fn from(e: ParseError) -> Self {
        Self::Parse(e)
    }
}

struct Stored {
    generation: usize,
    bytes: Arc<[u8]>,
    offset: f64,
    /// Já com `offset` aplicado.
    frames: Vec<Frame>,
    start: f64,
    end: f64,
}

impl Stored {
    fn bounds(&mut self) {
        self.start = self.frames.iter().map(|f| f.pts).fold(f64::INFINITY, f64::min);
        self.end = self
            .frames
            .iter()
            .map(Frame::end)
            .fold(f64::NEG_INFINITY, f64::max);
    }

    fn starts_with_keyframe(&self, video: &HashSet<u32>) -> bool {
        video.iter().all(|track| {
            self.frames
                .iter()
                .filter(|f| f.track == *track)
                .min_by(|a, b| a.dts.total_cmp(&b.dts))
                .is_none_or(|f| f.keyframe)
        })
    }
}

pub struct SourceBufferState {
    content: ContentType,
    parser: SegmentParser,
    mode: AppendMode,
    timestamp_offset: f64,
    /// Modo `sequence`: onde começa o próximo grupo de quadros.
    group_start: Option<f64>,
    group_end: Option<f64>,
    append_window: (f64, f64),
    inits: Vec<Arc<[u8]>>,
    tracks: Vec<TrackInfo>,
    segments: Vec<Stored>,
    bytes: usize,
    quota: usize,
}

impl SourceBufferState {
    pub fn new(content: ContentType) -> Self {
        let quota = if content.audio_only {
            AUDIO_QUOTA
        } else {
            VIDEO_QUOTA
        };
        Self {
            parser: SegmentParser::new(content.container),
            content,
            mode: AppendMode::Segments,
            timestamp_offset: 0.0,
            group_start: None,
            group_end: None,
            append_window: (0.0, f64::INFINITY),
            inits: Vec::new(),
            tracks: Vec::new(),
            segments: Vec::new(),
            bytes: 0,
            quota,
        }
    }

    pub fn content_type(&self) -> &ContentType {
        &self.content
    }

    pub fn container(&self) -> Container {
        self.content.container
    }

    /// Faixas do último segmento de inicialização.
    pub fn tracks(&self) -> &[TrackInfo] {
        &self.tracks
    }

    pub fn has_init(&self) -> bool {
        !self.inits.is_empty()
    }

    pub fn mode(&self) -> AppendMode {
        self.mode
    }

    pub fn set_mode(&mut self, mode: AppendMode) {
        if mode == AppendMode::Sequence {
            self.group_start = self.group_end;
        }
        self.mode = mode;
    }

    pub fn timestamp_offset(&self) -> f64 {
        self.timestamp_offset
    }

    pub fn set_timestamp_offset(&mut self, offset: f64) {
        self.timestamp_offset = offset;
        if self.mode == AppendMode::Sequence {
            self.group_start = Some(offset);
        }
    }

    pub fn append_window(&self) -> (f64, f64) {
        self.append_window
    }

    pub fn set_append_window(&mut self, start: f64, end: f64) {
        self.append_window = (start, end);
    }

    pub fn set_quota(&mut self, quota: usize) {
        self.quota = quota;
    }

    pub fn buffered_bytes(&self) -> usize {
        self.bytes
    }

    /// `abort()`: descarta o segmento pela metade e volta a janela ao padrão.
    pub fn abort(&mut self) {
        self.parser.reset();
        self.append_window = (0.0, f64::INFINITY);
    }

    /// Algoritmo de liberação de quadros ("coded frame eviction") antes de um
    /// `appendBuffer` de `incoming` bytes. `false` = não coube
    /// (`QuotaExceededError`).
    pub fn make_room(&mut self, incoming: usize, current_time: f64) -> bool {
        if self.bytes + incoming <= self.quota {
            return true;
        }
        // Primeiro o que ficou para trás, do mais antigo para o mais novo.
        let mut order: Vec<usize> = (0..self.segments.len()).collect();
        order.sort_by(|&a, &b| self.segments[a].start.total_cmp(&self.segments[b].start));
        let mut drop = HashSet::new();
        let mut bytes = self.bytes;
        for &i in &order {
            if bytes + incoming <= self.quota {
                break;
            }
            if self.segments[i].end <= current_time - KEEP_BEHIND {
                drop.insert(i);
                bytes -= self.segments[i].bytes.len();
            }
        }
        // Depois o que está longe à frente, do mais distante para o mais perto.
        for &i in order.iter().rev() {
            if bytes + incoming <= self.quota {
                break;
            }
            if !drop.contains(&i) && self.segments[i].start >= current_time + KEEP_AHEAD {
                drop.insert(i);
                bytes -= self.segments[i].bytes.len();
            }
        }
        let mut index = 0;
        self.segments.retain(|_| {
            let keep = !drop.contains(&index);
            index += 1;
            keep
        });
        self.bytes = bytes;
        bytes + incoming <= self.quota
    }

    /// Analisa os bytes de `appendBuffer` e devolve o que entregar ao player.
    pub fn append(&mut self, data: &[u8]) -> Result<Vec<PushSegment>, AppendError> {
        let mut out = Vec::new();
        for parsed in self.parser.append(data)? {
            match parsed {
                Parsed::Init(init) => {
                    if !self.tracks.is_empty() && !same_track_layout(&self.tracks, &init.tracks) {
                        return Err(
                            ParseError("novo segmento de inicialização com outras faixas".into()).into(),
                        );
                    }
                    self.tracks = init.tracks;
                    let bytes: Arc<[u8]> = init.bytes.into();
                    self.inits.push(bytes.clone());
                    out.push(PushSegment::Init(bytes));
                },
                Parsed::Media(segment) => {
                    if self.inits.is_empty() {
                        return Err(ParseError("segmento de mídia antes da inicialização".into()).into());
                    }
                    if segment.frames.is_empty() {
                        continue;
                    }
                    if self.mode == AppendMode::Sequence {
                        let first = segment.frames.iter().map(|f| f.pts).fold(f64::INFINITY, f64::min);
                        let target = self.group_start.take().or(self.group_end).unwrap_or(first);
                        self.timestamp_offset = target - first;
                    }
                    let offset = self.timestamp_offset;
                    let (win_start, win_end) = self.append_window;
                    let frames: Vec<Frame> = segment
                        .frames
                        .into_iter()
                        .map(|f| Frame {
                            pts: f.pts + offset,
                            dts: f.dts + offset,
                            ..f
                        })
                        .filter(|f| f.pts >= win_start && f.end() <= win_end)
                        .collect();
                    if frames.is_empty() {
                        continue;
                    }
                    // Quadros novos substituem os antigos no mesmo intervalo
                    // (troca de qualidade reenviando o mesmo trecho).
                    let mut tracks: Vec<u32> = frames.iter().map(|f| f.track).collect();
                    tracks.sort_unstable();
                    tracks.dedup();
                    for &track in &tracks {
                        let (s, e) = frames
                            .iter()
                            .filter(|f| f.track == track)
                            .fold((f64::INFINITY, f64::NEG_INFINITY), |(s, e), f| {
                                (s.min(f.pts), e.max(f.end()))
                            });
                        self.remove_frames(s, e, Some(track));
                    }
                    let bytes: Arc<[u8]> = segment.bytes.into();
                    let mut stored = Stored {
                        generation: self.inits.len() - 1,
                        bytes: bytes.clone(),
                        offset,
                        frames,
                        start: 0.0,
                        end: 0.0,
                    };
                    stored.bounds();
                    self.group_end = Some(self.group_end.unwrap_or(f64::NEG_INFINITY).max(stored.end));
                    self.bytes += bytes.len();
                    let at = self.segments.partition_point(|s| s.start <= stored.start);
                    self.segments.insert(at, stored);
                    out.push(PushSegment::Media { bytes, offset });
                },
            }
        }
        Ok(out)
    }

    /// `buffered`: interseção dos intervalos de cada faixa.
    pub fn buffered(&self) -> TimeRanges {
        let mut result: Option<TimeRanges> = None;
        for track in &self.tracks {
            if !matches!(track.kind, TrackKind::Video | TrackKind::Audio) {
                continue;
            }
            let ranges = self.track_ranges(track.id);
            result = Some(match result {
                None => ranges,
                Some(r) => r.intersect(&ranges),
            });
        }
        result.unwrap_or_default()
    }

    fn track_ranges(&self, track: u32) -> TimeRanges {
        let mut ranges = Vec::new();
        let mut max_duration: f64 = 0.0;
        for f in self
            .segments
            .iter()
            .flat_map(|s| &s.frames)
            .filter(|f| f.track == track)
        {
            ranges.push((f.pts, f.end()));
            max_duration = max_duration.max(f.duration);
        }
        TimeRanges::from_unsorted(ranges, (2.0 * max_duration).min(MAX_GAP_TOLERANCE))
    }

    /// Fim mais alto entre as faixas (para `duration` e `endOfStream()`).
    pub fn highest_end(&self) -> Option<f64> {
        self.segments.iter().map(|s| s.end).reduce(f64::max)
    }

    /// `remove(start, end)`.
    pub fn remove(&mut self, start: f64, end: f64) {
        self.remove_frames(start, end, None);
    }

    fn remove_frames(&mut self, start: f64, end: f64, only: Option<u32>) {
        let tracks: Vec<u32> = match only {
            Some(t) => vec![t],
            None => self.tracks.iter().map(|t| t.id).collect(),
        };
        let mut kill: HashSet<(usize, usize)> = HashSet::new();
        for track in tracks {
            let mut refs: Vec<(usize, usize)> = Vec::new();
            for (s, seg) in self.segments.iter().enumerate() {
                for (i, f) in seg.frames.iter().enumerate() {
                    if f.track == track {
                        refs.push((s, i));
                    }
                }
            }
            refs.sort_by(|a, b| {
                self.segments[a.0].frames[a.1]
                    .dts
                    .total_cmp(&self.segments[b.0].frames[b.1].dts)
            });
            // Quadros que dependem de um removido também saem, até o próximo
            // quadro-chave.
            let mut cascading = false;
            for r in refs {
                let f = &self.segments[r.0].frames[r.1];
                if f.pts >= start && f.pts < end {
                    kill.insert(r);
                    cascading = true;
                } else if cascading {
                    if f.keyframe {
                        cascading = false;
                    } else {
                        kill.insert(r);
                    }
                }
            }
        }
        if kill.is_empty() {
            return;
        }
        for (s, seg) in self.segments.iter_mut().enumerate() {
            let mut i = 0;
            seg.frames.retain(|_| {
                let keep = !kill.contains(&(s, i));
                i += 1;
                keep
            });
            if !seg.frames.is_empty() {
                seg.bounds();
            }
        }
        let mut freed = 0;
        self.segments.retain(|s| {
            if s.frames.is_empty() {
                freed += s.bytes.len();
            }
            !s.frames.is_empty()
        });
        self.bytes -= freed;
    }

    /// O que reenviar ao player depois de um seek para `time`: do segmento
    /// com quadro-chave mais próximo antes de `time` em diante, cada grupo
    /// precedido do seu segmento de inicialização.
    pub fn replay_from(&self, time: f64) -> Vec<PushSegment> {
        if self.segments.is_empty() {
            return Vec::new();
        }
        let video: HashSet<u32> = self
            .tracks
            .iter()
            .filter(|t| t.kind == TrackKind::Video)
            .map(|t| t.id)
            .collect();
        let mut first = self
            .segments
            .partition_point(|s| s.start <= time)
            .saturating_sub(1);
        while first > 0 && !self.segments[first].starts_with_keyframe(&video) {
            first -= 1;
        }
        let mut out = Vec::new();
        let mut generation = None;
        for seg in &self.segments[first..] {
            if generation != Some(seg.generation) {
                out.push(PushSegment::Init(self.inits[seg.generation].clone()));
                generation = Some(seg.generation);
            }
            out.push(PushSegment::Media {
                bytes: seg.bytes.clone(),
                offset: seg.offset,
            });
        }
        out
    }
}

/// Mesmo número de faixas de cada tipo (exigência da especificação para um
/// segmento de inicialização que não é o primeiro).
fn same_track_layout(a: &[TrackInfo], b: &[TrackInfo]) -> bool {
    let count = |v: &[TrackInfo], k| v.iter().filter(|t| t.kind == k).count();
    [TrackKind::Video, TrackKind::Audio, TrackKind::Text]
        .into_iter()
        .all(|k| count(a, k) == count(b, k))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mp4::build::{fragment, init};

    fn video_buffer() -> SourceBufferState {
        SourceBufferState::new(ContentType::parse(r#"video/mp4; codecs="avc1.4d401f""#).unwrap())
    }

    /// Segmento de 2 s (50 quadros de 40 ms) começando em `start` segundos.
    fn two_seconds(start: u64) -> Vec<u8> {
        fragment(1, start * 1_000, 50, 40)
    }

    fn ranges(sb: &SourceBufferState) -> Vec<(f64, f64)> {
        sb.buffered()
            .as_slice()
            .iter()
            .map(|&(s, e)| ((s * 1000.0).round() / 1000.0, (e * 1000.0).round() / 1000.0))
            .collect()
    }

    #[test]
    fn appends_and_buffered() {
        let mut sb = video_buffer();
        let pushed = sb.append(&init(&[(1, true, 1_000)])).unwrap();
        assert!(matches!(pushed[..], [PushSegment::Init(_)]));
        assert!(sb.buffered().is_empty());
        sb.append(&two_seconds(0)).unwrap();
        sb.append(&two_seconds(2)).unwrap();
        sb.append(&two_seconds(6)).unwrap();
        assert_eq!(ranges(&sb), vec![(0.0, 4.0), (6.0, 8.0)]);
        assert_eq!(sb.highest_end(), Some(8.0));
    }

    #[test]
    fn timestamp_offset_and_append_window() {
        let mut sb = video_buffer();
        sb.append(&init(&[(1, true, 1_000)])).unwrap();
        sb.set_timestamp_offset(10.0);
        let pushed = sb.append(&two_seconds(0)).unwrap();
        assert!(matches!(pushed[..], [PushSegment::Media { offset, .. }] if offset == 10.0));
        assert_eq!(ranges(&sb), vec![(10.0, 12.0)]);
        sb.set_timestamp_offset(0.0);
        sb.set_append_window(0.0, 1.0);
        sb.append(&two_seconds(0)).unwrap();
        assert_eq!(ranges(&sb), vec![(0.0, 1.0), (10.0, 12.0)]);
    }

    #[test]
    fn sequence_mode_is_contiguous() {
        let mut sb = video_buffer();
        sb.append(&init(&[(1, true, 1_000)])).unwrap();
        sb.set_mode(AppendMode::Sequence);
        sb.append(&two_seconds(50)).unwrap();
        sb.append(&two_seconds(7)).unwrap();
        assert_eq!(ranges(&sb), vec![(50.0, 54.0)]);
    }

    #[test]
    fn remove_cascades_to_next_keyframe() {
        let mut sb = video_buffer();
        sb.append(&init(&[(1, true, 1_000)])).unwrap();
        for s in [0, 2, 4] {
            sb.append(&two_seconds(s)).unwrap();
        }
        // Tirar 2.5–3 s leva até o próximo quadro-chave (4 s); o quadro que
        // começa em 2.48 s fica e vai até 2.52 s.
        sb.remove(2.5, 3.0);
        assert_eq!(ranges(&sb), vec![(0.0, 2.52), (4.0, 6.0)]);
        let before = sb.buffered_bytes();
        sb.remove(0.0, 2.5);
        assert!(sb.buffered_bytes() < before, "segmentos vazios liberam memória");
        assert_eq!(ranges(&sb), vec![(4.0, 6.0)]);
    }

    #[test]
    fn overlapping_append_replaces() {
        let mut sb = video_buffer();
        sb.append(&init(&[(1, true, 1_000)])).unwrap();
        sb.append(&two_seconds(0)).unwrap();
        sb.append(&two_seconds(2)).unwrap();
        let size = sb.buffered_bytes();
        sb.append(&two_seconds(2)).unwrap();
        assert_eq!(sb.buffered_bytes(), size, "o segmento antigo saiu");
        assert_eq!(ranges(&sb), vec![(0.0, 4.0)]);
    }

    #[test]
    fn quota_evicts_played_segments() {
        let mut sb = video_buffer();
        sb.append(&init(&[(1, true, 1_000)])).unwrap();
        for s in (0..40).step_by(2) {
            sb.append(&two_seconds(s)).unwrap();
        }
        let segment = sb.buffered_bytes() / 20;
        sb.set_quota(sb.buffered_bytes());
        // Na posição 30 s: sai o que acabou antes de 20 s.
        assert!(sb.make_room(segment * 3, 30.0));
        assert_eq!(ranges(&sb)[0].0, 6.0);
        // Nada mais pode sair perto da posição atual.
        sb.set_quota(0);
        assert!(!sb.make_room(1, 30.0));
    }

    #[test]
    fn replay_after_seek() {
        let mut sb = video_buffer();
        sb.append(&init(&[(1, true, 1_000)])).unwrap();
        for s in [0, 2, 4] {
            sb.append(&two_seconds(s)).unwrap();
        }
        let replay = sb.replay_from(3.0);
        assert_eq!(replay.len(), 3, "init + segmentos de 2 s e 4 s");
        assert!(matches!(replay[0], PushSegment::Init(_)));
        // Nova inicialização no meio: cada grupo leva a sua.
        sb.append(&init(&[(1, true, 1_000)])).unwrap();
        sb.append(&two_seconds(6)).unwrap();
        let replay = sb.replay_from(5.0);
        let inits = replay
            .iter()
            .filter(|p| matches!(p, PushSegment::Init(_)))
            .count();
        assert_eq!(inits, 2);
    }

    #[test]
    fn init_with_other_tracks_is_an_error() {
        let mut sb = video_buffer();
        sb.append(&init(&[(1, true, 1_000)])).unwrap();
        assert!(sb.append(&init(&[(1, true, 1_000), (2, false, 48_000)])).is_err());
    }
}
