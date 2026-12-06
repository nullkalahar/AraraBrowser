//! Estado de um `SourceBuffer`: os quadros de cada faixa, `buffered`,
//! `timestampOffset`, `remove()`, cota e a entrega ao player.
//!
//! Cada faixa guarda seus quadros em ordem de decodificação. O player puxa o
//! próximo quadro com [`SourceBufferState::next_sample`] a partir de um cursor;
//! um seek ([`SourceBufferState::seek`]) põe o cursor no quadro-chave
//! anterior à posição pedida. Quando falta o trecho seguinte (o site ainda não
//! o enviou), `next_sample` devolve `None` e o player espera.

use std::collections::{BTreeMap, HashMap};
use std::ops::Range;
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
/// Depois de um seek sem quadro-chave antes da posição, aceita-se começar
/// num quadro-chave até este tanto depois dela.
const SEEK_FORWARD_TOLERANCE: f64 = 1.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppendMode {
    Segments,
    Sequence,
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

/// Um quadro pronto para o decodificador.
#[derive(Clone, Debug)]
pub struct Sample {
    /// Tempos já com `timestampOffset`.
    pub frame: Frame,
    /// Índice do segmento de inicialização a que o quadro pertence (a
    /// configuração do codec pode mudar numa troca de qualidade).
    pub generation: usize,
    bytes: Arc<[u8]>,
    range: Range<usize>,
}

impl Sample {
    pub fn data(&self) -> &[u8] {
        &self.bytes[self.range.clone()]
    }
}

fn ns(seconds: f64) -> i64 {
    (seconds * 1e9).round() as i64
}

#[derive(Clone, Copy, Debug)]
enum Cursor {
    /// Começar no quadro-chave certo para esta posição (segundos).
    Seek(f64),
    /// Próximo quadro: o primeiro com dts ≥ `dts` (ns); `end` é onde terminou
    /// o anterior (segundos), para notar um buraco.
    At { dts: i64, end: f64 },
}

struct TrackBuffer {
    kind: TrackKind,
    /// Por dts em nanossegundos.
    samples: BTreeMap<i64, Sample>,
    cursor: Cursor,
    max_duration: f64,
}

impl TrackBuffer {
    fn new(kind: TrackKind) -> Self {
        Self {
            kind,
            samples: BTreeMap::new(),
            cursor: Cursor::Seek(0.0),
            max_duration: 0.0,
        }
    }

    fn gap_tolerance(&self) -> f64 {
        (2.0 * self.max_duration).clamp(0.001, MAX_GAP_TOLERANCE)
    }

    fn ranges(&self) -> TimeRanges {
        let ranges = self
            .samples
            .values()
            .map(|s| (s.frame.pts, s.frame.end()))
            .collect();
        TimeRanges::from_unsorted(ranges, self.gap_tolerance())
    }

    /// Tira os quadros com pts em `[start, end)` e os que dependem deles, até o
    /// próximo quadro-chave. Devolve os bytes liberados.
    fn remove(&mut self, start: f64, end: f64) -> usize {
        let mut kill = Vec::new();
        let mut cascading = false;
        for (&dts, s) in &self.samples {
            if s.frame.pts >= start && s.frame.pts < end {
                kill.push(dts);
                cascading = true;
            } else if cascading {
                if s.frame.keyframe {
                    cascading = false;
                } else {
                    kill.push(dts);
                }
            }
        }
        kill.iter()
            .filter_map(|dts| self.samples.remove(dts))
            .map(|s| s.range.len())
            .sum()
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
    /// Faixas de cada segmento de inicialização recebido.
    generations: Vec<Vec<TrackInfo>>,
    tracks: HashMap<u32, TrackBuffer>,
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
            generations: Vec::new(),
            tracks: HashMap::new(),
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
        self.generations.last().map(Vec::as_slice).unwrap_or_default()
    }

    /// Faixa `track` como declarada no segmento de inicialização `generation`.
    pub fn track_info(&self, generation: usize, track: u32) -> Option<&TrackInfo> {
        self.generations.get(generation)?.iter().find(|t| t.id == track)
    }

    pub fn has_init(&self) -> bool {
        !self.generations.is_empty()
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
        // Primeiro o que ficou para trás, de 5 em 5 segundos a partir do início.
        while self.bytes + incoming > self.quota {
            let Some(start) = self.earliest_pts() else {
                break;
            };
            let limit = current_time - KEEP_BEHIND;
            if start >= limit {
                break;
            }
            self.remove(start, (start + 5.0).min(limit));
        }
        // Depois o que está longe à frente, do fim para perto.
        while self.bytes + incoming > self.quota {
            let Some(end) = self.highest_end() else {
                break;
            };
            let limit = current_time + KEEP_AHEAD;
            if end <= limit {
                break;
            }
            self.remove((end - 5.0).max(limit), f64::INFINITY);
        }
        self.bytes + incoming <= self.quota
    }

    fn earliest_pts(&self) -> Option<f64> {
        self.tracks
            .values()
            .flat_map(|t| t.samples.values().next())
            .map(|s| s.frame.pts)
            .reduce(f64::min)
    }

    /// Analisa os bytes de `appendBuffer`. Devolve quantos quadros entraram.
    pub fn append(&mut self, data: &[u8]) -> Result<usize, AppendError> {
        let mut added = 0;
        for parsed in self.parser.append(data)? {
            match parsed {
                Parsed::Init(init) => {
                    if let Some(previous) = self.generations.last()
                        && !same_track_layout(previous, &init.tracks)
                    {
                        return Err(
                            ParseError("novo segmento de inicialização com outras faixas".into()).into(),
                        );
                    }
                    for t in &init.tracks {
                        self.tracks
                            .entry(t.id)
                            .or_insert_with(|| TrackBuffer::new(t.kind));
                    }
                    self.generations.push(init.tracks);
                },
                Parsed::Media(segment) => {
                    if self.generations.is_empty() {
                        return Err(ParseError("segmento de mídia antes da inicialização".into()).into());
                    }
                    added += self.add_segment(segment);
                },
            }
        }
        Ok(added)
    }

    fn add_segment(&mut self, segment: crate::MediaSegment) -> usize {
        if segment.frames.is_empty() {
            return 0;
        }
        if self.mode == AppendMode::Sequence {
            let first = segment.frames.iter().map(|f| f.pts).fold(f64::INFINITY, f64::min);
            let target = self.group_start.take().or(self.group_end).unwrap_or(first);
            self.timestamp_offset = target - first;
        }
        let offset = self.timestamp_offset;
        let (win_start, win_end) = self.append_window;
        let generation = self.generations.len() - 1;
        let mut by_track: HashMap<u32, Vec<Sample>> = HashMap::new();
        for (f, range) in segment.frames.into_iter().zip(segment.data) {
            let frame = Frame {
                pts: f.pts + offset,
                dts: f.dts + offset,
                ..f
            };
            if frame.pts < win_start || frame.end() > win_end {
                continue;
            }
            by_track.entry(f.track).or_default().push(Sample {
                frame,
                generation,
                bytes: segment.bytes.clone(),
                range,
            });
        }
        let mut added = 0;
        for (track, samples) in by_track {
            let Some(buffer) = self.tracks.get_mut(&track) else {
                continue;
            };
            // Quadros novos substituem os antigos no mesmo intervalo (troca de
            // qualidade reenviando o mesmo trecho).
            let (s, e) = samples
                .iter()
                .fold((f64::INFINITY, f64::NEG_INFINITY), |(s, e), x| {
                    (s.min(x.frame.pts), e.max(x.frame.end()))
                });
            self.bytes -= buffer.remove(s, e);
            for sample in samples {
                buffer.max_duration = buffer.max_duration.max(sample.frame.duration);
                self.bytes += sample.range.len();
                self.group_end = Some(
                    self.group_end
                        .unwrap_or(f64::NEG_INFINITY)
                        .max(sample.frame.end()),
                );
                if let Some(old) = buffer.samples.insert(ns(sample.frame.dts), sample) {
                    self.bytes -= old.range.len();
                }
                added += 1;
            }
        }
        added
    }

    /// `buffered`: interseção dos intervalos das faixas de áudio e vídeo.
    pub fn buffered(&self) -> TimeRanges {
        let mut result: Option<TimeRanges> = None;
        for track in self.tracks.values() {
            if !matches!(track.kind, TrackKind::Video | TrackKind::Audio) {
                continue;
            }
            let ranges = track.ranges();
            result = Some(match result {
                None => ranges,
                Some(r) => r.intersect(&ranges),
            });
        }
        result.unwrap_or_default()
    }

    /// Fim mais alto entre as faixas (para `duration` e `endOfStream()`).
    pub fn highest_end(&self) -> Option<f64> {
        self.tracks
            .values()
            .flat_map(|t| t.samples.values())
            .map(|s| s.frame.end())
            .reduce(f64::max)
    }

    /// `remove(start, end)`.
    pub fn remove(&mut self, start: f64, end: f64) {
        for track in self.tracks.values_mut() {
            self.bytes -= track.remove(start, end);
        }
    }

    /// Ids das faixas de áudio e vídeo.
    pub fn track_ids(&self) -> Vec<u32> {
        let mut ids: Vec<u32> = self
            .tracks
            .iter()
            .filter(|(_, t)| matches!(t.kind, TrackKind::Video | TrackKind::Audio))
            .map(|(&id, _)| id)
            .collect();
        ids.sort_unstable();
        ids
    }

    /// Seek: a próxima entrega de cada faixa começa no quadro-chave certo para
    /// `time`.
    pub fn seek(&mut self, time: f64) {
        for track in self.tracks.values_mut() {
            track.cursor = Cursor::Seek(time);
        }
    }

    /// Seek de uma faixa só (cada `appsrc` do player pede o seu).
    pub fn seek_track(&mut self, track: u32, time: f64) {
        if let Some(t) = self.tracks.get_mut(&track) {
            t.cursor = Cursor::Seek(time);
        }
    }

    /// Tipo da faixa `track`.
    pub fn track_kind(&self, track: u32) -> Option<TrackKind> {
        self.tracks.get(&track).map(|t| t.kind)
    }

    /// Próximo quadro da faixa para o decodificador, ou `None` se ainda não
    /// chegou (o player espera um novo `appendBuffer`).
    pub fn next_sample(&mut self, track: u32) -> Option<Sample> {
        let buffer = self.tracks.get_mut(&track)?;
        let tolerance = buffer.gap_tolerance();
        let sample = match buffer.cursor {
            Cursor::Seek(time) => {
                let ranges = buffer.ranges();
                // Último quadro-chave com pts ≤ time, se o trecho dele chega até
                // `time`; senão, o primeiro quadro-chave logo depois.
                let before = buffer
                    .samples
                    .values()
                    .filter(|s| s.frame.keyframe && s.frame.pts <= time + 1e-6)
                    .max_by(|a, b| a.frame.pts.total_cmp(&b.frame.pts))
                    .filter(|key| {
                        ranges
                            .as_slice()
                            .iter()
                            .any(|&(s, e)| key.frame.pts >= s && time < e + tolerance)
                    });
                let chosen = before.or_else(|| {
                    buffer
                        .samples
                        .values()
                        .filter(|s| {
                            s.frame.keyframe
                                && s.frame.pts > time
                                && s.frame.pts <= time + SEEK_FORWARD_TOLERANCE
                        })
                        .min_by(|a, b| a.frame.pts.total_cmp(&b.frame.pts))
                });
                chosen?.clone()
            },
            Cursor::At { dts, end } => {
                let (_, next) = buffer.samples.range(dts..).next()?;
                if next.frame.dts - end > tolerance {
                    return None;
                }
                next.clone()
            },
        };
        buffer.cursor = Cursor::At {
            dts: ns(sample.frame.dts) + 1,
            end: sample.frame.dts + sample.frame.duration,
        };
        Some(sample)
    }

    /// Se ainda há quadros depois do cursor da faixa (no fim do fluxo, a falta
    /// deles quer dizer EOS).
    pub fn has_more(&self, track: u32) -> bool {
        let Some(buffer) = self.tracks.get(&track) else {
            return false;
        };
        match buffer.cursor {
            Cursor::Seek(_) => !buffer.samples.is_empty(),
            Cursor::At { dts, .. } => buffer.samples.range(dts..).next().is_some(),
        }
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

    /// Segmento de 2 s (50 quadros de 40 ms) começando em `start` segundos;
    /// só o primeiro é quadro-chave.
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

    fn with(starts: &[u64]) -> SourceBufferState {
        let mut sb = video_buffer();
        sb.append(&init(&[(1, true, 1_000)])).unwrap();
        for &s in starts {
            sb.append(&two_seconds(s)).unwrap();
        }
        sb
    }

    #[test]
    fn appends_and_buffered() {
        let mut sb = video_buffer();
        assert_eq!(sb.append(&init(&[(1, true, 1_000)])).unwrap(), 0);
        assert!(sb.buffered().is_empty());
        assert_eq!(sb.append(&two_seconds(0)).unwrap(), 50);
        sb.append(&two_seconds(2)).unwrap();
        sb.append(&two_seconds(6)).unwrap();
        assert_eq!(ranges(&sb), vec![(0.0, 4.0), (6.0, 8.0)]);
        assert_eq!(sb.highest_end(), Some(8.0));
        assert_eq!(sb.buffered_bytes(), 150 * 2);
    }

    #[test]
    fn timestamp_offset_and_append_window() {
        let mut sb = with(&[]);
        sb.set_timestamp_offset(10.0);
        sb.append(&two_seconds(0)).unwrap();
        assert_eq!(ranges(&sb), vec![(10.0, 12.0)]);
        sb.set_timestamp_offset(0.0);
        sb.set_append_window(0.0, 1.0);
        sb.append(&two_seconds(0)).unwrap();
        assert_eq!(ranges(&sb), vec![(0.0, 1.0), (10.0, 12.0)]);
    }

    #[test]
    fn sequence_mode_is_contiguous() {
        let mut sb = with(&[]);
        sb.set_mode(AppendMode::Sequence);
        sb.append(&two_seconds(50)).unwrap();
        sb.append(&two_seconds(7)).unwrap();
        assert_eq!(ranges(&sb), vec![(50.0, 54.0)]);
        assert!((sb.timestamp_offset() - 45.0).abs() < 1e-9);
    }

    #[test]
    fn remove_cascades_to_next_keyframe() {
        let mut sb = with(&[0, 2, 4]);
        // Tirar 2.5–3 s leva até o próximo quadro-chave (4 s); o quadro que
        // começa em 2.48 s fica e vai até 2.52 s.
        sb.remove(2.5, 3.0);
        assert_eq!(ranges(&sb), vec![(0.0, 2.52), (4.0, 6.0)]);
        sb.remove(0.0, 2.5);
        assert_eq!(ranges(&sb), vec![(4.0, 6.0)]);
        assert_eq!(sb.buffered_bytes(), 50 * 2);
    }

    #[test]
    fn overlapping_append_replaces() {
        let mut sb = with(&[0, 2]);
        let size = sb.buffered_bytes();
        sb.append(&two_seconds(2)).unwrap();
        assert_eq!(sb.buffered_bytes(), size, "o trecho antigo saiu");
        assert_eq!(ranges(&sb), vec![(0.0, 4.0)]);
    }

    #[test]
    fn quota_evicts_played_ranges() {
        let starts: Vec<u64> = (0..40).step_by(2).collect();
        let mut sb = with(&starts);
        let per_segment = sb.buffered_bytes() / 20;
        sb.set_quota(sb.buffered_bytes());
        // Na posição 30 s: sai o que começou antes de 20 s, aos poucos.
        assert!(sb.make_room(per_segment * 3, 30.0));
        assert!(ranges(&sb)[0].0 > 0.0);
        // Nada mais pode sair perto da posição atual.
        sb.set_quota(0);
        assert!(!sb.make_room(1, 30.0));
    }

    #[test]
    fn feeding_follows_seeks_and_waits_for_gaps() {
        let mut sb = with(&[0, 2, 6]);
        // Do começo: o primeiro quadro é o de 0 s, em ordem.
        let first = sb.next_sample(1).unwrap();
        assert_eq!(first.frame.pts, 0.0);
        assert_eq!(first.data(), &[1, 0]);
        assert_eq!(sb.next_sample(1).unwrap().frame.pts, 0.04);
        // Seek para 3 s: volta ao quadro-chave de 2 s.
        sb.seek(3.0);
        let key = sb.next_sample(1).unwrap();
        assert_eq!(key.frame.pts, 2.0);
        assert!(key.frame.keyframe);
        let mut last = key.frame.pts;
        while let Some(s) = sb.next_sample(1) {
            last = s.frame.pts;
        }
        // Parou no buraco de 4 s a 6 s.
        assert!((last - 3.96).abs() < 1e-9);
        assert!(sb.has_more(1));
        // O buraco é preenchido: a entrega continua.
        sb.append(&two_seconds(4)).unwrap();
        assert_eq!(sb.next_sample(1).unwrap().frame.pts, 4.0);
        // Seek para um trecho que não existe: espera.
        sb.seek(20.0);
        assert!(sb.next_sample(1).is_none());
        sb.append(&two_seconds(20)).unwrap();
        assert_eq!(sb.next_sample(1).unwrap().frame.pts, 20.0);
    }

    #[test]
    fn init_with_other_tracks_is_an_error() {
        let mut sb = with(&[]);
        assert!(sb.append(&init(&[(1, true, 1_000), (2, false, 48_000)])).is_err());
    }
}
