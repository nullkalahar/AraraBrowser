//! WebM (Matroska), formato "video/webm" do registro de formatos do MSE:
//! inicialização = cabeçalho EBML + início do `Segment` + `Info` + `Tracks`;
//! mídia = um `Cluster` (inteiro, ou em pedaços quando o tamanho é
//! desconhecido, como numa transmissão ao vivo).

use std::collections::HashMap;
use std::ops::Range;

use crate::{CodecConfig, Frame, InitSegment, MediaSegment, ParseError, Parsed, TrackInfo, TrackKind};

const EBML: u32 = 0x1A45_DFA3;
const SEGMENT: u32 = 0x1853_8067;
const INFO: u32 = 0x1549_A966;
const TIMECODE_SCALE: u32 = 0x2A_D7B1;
const TRACKS: u32 = 0x1654_AE6B;
const TRACK_ENTRY: u32 = 0xAE;
const TRACK_NUMBER: u32 = 0xD7;
const TRACK_TYPE: u32 = 0x83;
const CODEC_ID: u32 = 0x86;
const CODEC_PRIVATE: u32 = 0x63A2;
const DEFAULT_DURATION: u32 = 0x23_E383;
const CONTENT_ENCODINGS: u32 = 0x6D80;
const VIDEO: u32 = 0xE0;
const PIXEL_WIDTH: u32 = 0xB0;
const PIXEL_HEIGHT: u32 = 0xBA;
const AUDIO: u32 = 0xE1;
const SAMPLING_FREQUENCY: u32 = 0xB5;
const CHANNELS: u32 = 0x9F;
const CLUSTER: u32 = 0x1F43_B675;
const TIMECODE: u32 = 0xE7;
const SIMPLE_BLOCK: u32 = 0xA3;
const BLOCK_GROUP: u32 = 0xA0;
const BLOCK: u32 = 0xA1;
const BLOCK_DURATION: u32 = 0x9B;
const REFERENCE_BLOCK: u32 = 0xFB;

/// Elementos filhos do `Segment`: num `Cluster` de tamanho desconhecido, o
/// primeiro deles encerra o cluster.
const SEGMENT_CHILDREN: &[u32] = &[
    0x114D_9B74, // SeekHead
    INFO,
    TRACKS,
    CLUSTER,
    0x1C53_BB6B, // Cues
    0x1941_A469, // Attachments
    0x1043_A770, // Chapters
    0x1254_C367, // Tags
    EBML,
];

const MAX_ELEMENT: u64 = 256 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Default)]
struct TrackTiming {
    default_duration_ns: Option<u64>,
    audio: bool,
}

enum State {
    /// Esperando o cabeçalho EBML.
    Header,
    /// Esperando o início do `Segment`.
    SegmentStart,
    /// Entre os filhos do `Segment`.
    InSegment,
    /// Dentro de um `Cluster` de tamanho desconhecido.
    InCluster,
}

pub struct Parser {
    buf: Vec<u8>,
    state: State,
    timecode_scale: u64,
    tracks: HashMap<u64, TrackTiming>,
    initialized: bool,
    /// `Cluster` de tamanho desconhecido em andamento.
    cluster: Option<OpenCluster>,
    last_delta: HashMap<u32, f64>,
}

#[derive(Default)]
struct OpenCluster {
    timecode: Option<u64>,
    /// Bytes dos filhos completos ainda não entregues.
    bytes: Vec<u8>,
    blocks: Vec<Block>,
}

struct Block {
    track: u64,
    timecode: i64,
    keyframe: bool,
    duration: Option<u64>,
    /// Quadros do bloco (mais de um com "lacing"), em `OpenCluster::bytes`.
    frames: Vec<Range<usize>>,
}

impl Default for Parser {
    fn default() -> Self {
        Self {
            buf: Vec::new(),
            state: State::Header,
            timecode_scale: 1_000_000,
            tracks: HashMap::new(),
            initialized: false,
            cluster: None,
            last_delta: HashMap::new(),
        }
    }
}

impl Parser {
    pub fn reset(&mut self) {
        self.buf.clear();
        self.cluster = None;
        self.state = if self.initialized {
            State::InSegment
        } else {
            State::Header
        };
    }

    pub fn append(&mut self, data: &[u8]) -> Result<Vec<Parsed>, ParseError> {
        let mut buf = std::mem::take(&mut self.buf);
        buf.extend_from_slice(data);
        let mut out = Vec::new();
        let mut pos = 0;
        loop {
            let rest = &buf[pos..];
            let Some(header) = element_header(rest)? else {
                break;
            };
            let total = header.len + header.size.unwrap_or(0) as usize;
            match self.state {
                State::Header => {
                    if header.id != EBML {
                        return Err(ParseError(format!(
                            "esperava o cabeçalho EBML, veio {:#x}",
                            header.id
                        )));
                    }
                    known(&header)?;
                    if rest.len() < total {
                        break;
                    }
                    self.state = State::SegmentStart;
                    pos += total;
                },
                State::SegmentStart => {
                    if header.id != SEGMENT {
                        return Err(ParseError(format!("esperava o Segment, veio {:#x}", header.id)));
                    }
                    self.state = State::InSegment;
                    pos += header.len;
                },
                State::InSegment => match header.id {
                    EBML => {
                        // Nova inicialização (troca de qualidade).
                        self.state = State::Header;
                    },
                    CLUSTER => {
                        if !self.initialized {
                            return Err(ParseError("Cluster antes de Tracks".into()));
                        }
                        match header.size {
                            Some(_) => {
                                known(&header)?;
                                if rest.len() < total {
                                    break;
                                }
                                let mut cluster = OpenCluster {
                                    bytes: rest[..total].to_vec(),
                                    ..Default::default()
                                };
                                for (id, range) in children(&rest[..total], header.len)? {
                                    read_cluster_child(&mut cluster, id, range)?;
                                }
                                out.push(Parsed::Media(self.finish(cluster)?));
                                pos += total;
                            },
                            None => {
                                self.cluster = Some(OpenCluster::default());
                                self.state = State::InCluster;
                                pos += header.len;
                            },
                        }
                    },
                    _ => {
                        known(&header)?;
                        if rest.len() < total {
                            break;
                        }
                        let body = &rest[header.len..total];
                        match header.id {
                            INFO => {
                                for (id, r) in children(body, 0)? {
                                    if id == TIMECODE_SCALE {
                                        self.timecode_scale = uint(&body[r])?.max(1);
                                    }
                                }
                            },
                            TRACKS => {
                                let tracks = self.parse_tracks(body)?;
                                self.initialized = true;
                                out.push(Parsed::Init(InitSegment { tracks }));
                            },
                            // SeekHead, Cues, Tags, Void…: só índices.
                            _ => {},
                        }
                        pos += total;
                    },
                },
                State::InCluster => {
                    if SEGMENT_CHILDREN.contains(&header.id) {
                        let cluster = self.cluster.take().expect("cluster aberto");
                        if !cluster.blocks.is_empty() {
                            out.push(Parsed::Media(self.finish(cluster)?));
                        }
                        self.state = State::InSegment;
                        continue;
                    }
                    known(&header)?;
                    if rest.len() < total {
                        break;
                    }
                    let cluster = self.cluster.as_mut().expect("cluster aberto");
                    let base = cluster.bytes.len();
                    cluster.bytes.extend_from_slice(&rest[..total]);
                    let body = base + header.len..base + total;
                    read_cluster_child(cluster, header.id, body)?;
                    pos += total;
                },
            }
        }
        buf.drain(..pos);
        self.buf = buf;
        // Fim do append dentro de um Cluster aberto: entrega os quadros já
        // completos, como pede a especificação.
        if let Some(cluster) = &mut self.cluster
            && !cluster.blocks.is_empty()
        {
            let piece = OpenCluster {
                timecode: cluster.timecode,
                bytes: std::mem::take(&mut cluster.bytes),
                blocks: std::mem::take(&mut cluster.blocks),
            };
            out.push(Parsed::Media(self.finish(piece)?));
        }
        Ok(out)
    }

    fn parse_tracks(&mut self, body: &[u8]) -> Result<Vec<TrackInfo>, ParseError> {
        let mut infos = Vec::new();
        let mut timings = HashMap::new();
        for (id, entry) in children(body, 0)? {
            if id != TRACK_ENTRY {
                continue;
            }
            let entry = &body[entry];
            let mut number = None;
            let mut kind = TrackKind::Other;
            let mut codec = String::new();
            let mut default = None;
            let mut config = CodecConfig::default();
            for (id, r) in children(entry, 0)? {
                let value = &entry[r];
                match id {
                    TRACK_NUMBER => number = Some(uint(value)?),
                    TRACK_TYPE => {
                        kind = match uint(value)? {
                            1 => TrackKind::Video,
                            2 => TrackKind::Audio,
                            17 => TrackKind::Text,
                            _ => TrackKind::Other,
                        }
                    },
                    CODEC_ID => codec = String::from_utf8_lossy(value).trim_end_matches('\0').to_string(),
                    CODEC_PRIVATE => config.private = Some(value.to_vec()),
                    DEFAULT_DURATION => default = Some(uint(value)?),
                    CONTENT_ENCODINGS => {
                        return Err(ParseError(
                            "faixa codificada ou criptografada (DRM) não é suportada".into(),
                        ));
                    },
                    VIDEO => {
                        for (id, r) in children(value, 0)? {
                            match id {
                                PIXEL_WIDTH => config.width = uint(&value[r])? as u32,
                                PIXEL_HEIGHT => config.height = uint(&value[r])? as u32,
                                _ => {},
                            }
                        }
                    },
                    AUDIO => {
                        for (id, r) in children(value, 0)? {
                            match id {
                                SAMPLING_FREQUENCY => config.sample_rate = float(&value[r])?.round() as u32,
                                CHANNELS => config.channels = uint(&value[r])? as u32,
                                _ => {},
                            }
                        }
                    },
                    _ => {},
                }
            }
            let number = number.ok_or_else(|| ParseError("TrackEntry sem TrackNumber".into()))?;
            let id = u32::try_from(number).map_err(|_| ParseError("TrackNumber grande demais".into()))?;
            timings.insert(
                number,
                TrackTiming {
                    default_duration_ns: default,
                    audio: kind == TrackKind::Audio,
                },
            );
            infos.push(TrackInfo {
                id,
                kind,
                codec,
                config,
            });
        }
        if infos.is_empty() {
            return Err(ParseError("Tracks sem faixas".into()));
        }
        self.tracks = timings;
        Ok(infos)
    }

    fn finish(&mut self, cluster: OpenCluster) -> Result<MediaSegment, ParseError> {
        let base = cluster
            .timecode
            .ok_or_else(|| ParseError("Cluster sem Timecode".into()))?;
        let scale = self.timecode_scale as f64 / 1e9;
        let mut frames: Vec<Frame> = Vec::new();
        let mut data = Vec::new();
        let mut explicit: Vec<Option<f64>> = Vec::new();
        for b in &cluster.blocks {
            let timing = self
                .tracks
                .get(&b.track)
                .ok_or_else(|| ParseError(format!("bloco da faixa {} não declarada", b.track)))?;
            let t = (base as i64 + b.timecode) as f64 * scale;
            let n = b.frames.len() as f64;
            // Duração do bloco dividida entre os quadros do "lacing".
            let each = b
                .duration
                .map(|d| d as f64 * scale / n)
                .or(timing.default_duration_ns.map(|ns| ns as f64 / 1e9));
            for (i, range) in b.frames.iter().enumerate() {
                let pts = t + i as f64 * each.unwrap_or(0.0);
                explicit.push(each);
                frames.push(Frame {
                    track: b.track as u32,
                    pts,
                    dts: pts,
                    duration: 0.0,
                    keyframe: b.keyframe || timing.audio,
                });
                data.push(range.clone());
            }
        }
        // Sem duração declarada: até o próximo quadro da mesma faixa (em
        // ordem de apresentação); o último repete o intervalo anterior.
        let mut by_track: HashMap<u32, Vec<usize>> = HashMap::new();
        for (i, f) in frames.iter().enumerate() {
            by_track.entry(f.track).or_default().push(i);
        }
        for (track, mut idx) in by_track {
            idx.sort_by(|&a, &b| frames[a].pts.total_cmp(&frames[b].pts));
            for (k, &i) in idx.iter().enumerate() {
                let next = idx
                    .get(k + 1)
                    .map(|&j| frames[j].pts - frames[i].pts)
                    .filter(|d| *d > 0.0);
                let d = explicit[i]
                    .or(next)
                    .or_else(|| self.last_delta.get(&track).copied())
                    .unwrap_or(0.0);
                frames[i].duration = d;
                if let Some(n) = next {
                    self.last_delta.insert(track, n);
                }
            }
        }
        Ok(MediaSegment {
            bytes: cluster.bytes.into(),
            frames,
            data,
        })
    }
}

/// Lê um filho do `Cluster` que está em `cluster.bytes[body]`.
fn read_cluster_child(cluster: &mut OpenCluster, id: u32, body: Range<usize>) -> Result<(), ParseError> {
    match id {
        TIMECODE => cluster.timecode = Some(uint(&cluster.bytes[body])?),
        SIMPLE_BLOCK => {
            let (track, timecode, flags, frames) = block(&cluster.bytes, body)?;
            cluster.blocks.push(Block {
                track,
                timecode,
                keyframe: flags & 0x80 != 0,
                duration: None,
                frames,
            });
        },
        BLOCK_GROUP => {
            let mut found = None;
            let mut duration = None;
            let mut referenced = false;
            for (id, r) in children(&cluster.bytes[..body.end], body.start)? {
                match id {
                    BLOCK => found = Some(block(&cluster.bytes, r)?),
                    BLOCK_DURATION => duration = Some(uint(&cluster.bytes[r])?),
                    REFERENCE_BLOCK => referenced = true,
                    _ => {},
                }
            }
            if let Some((track, timecode, _, frames)) = found {
                cluster.blocks.push(Block {
                    track,
                    timecode,
                    keyframe: !referenced,
                    duration,
                    frames,
                });
            }
        },
        _ => {},
    }
    Ok(())
}

type BlockParts = (u64, i64, u8, Vec<Range<usize>>);

/// Faixa, tempo relativo, flags e quadros de um (Simple)Block que está em
/// `bytes[body]`.
fn block(bytes: &[u8], body: Range<usize>) -> Result<BlockParts, ParseError> {
    let data = &bytes[body.clone()];
    let truncated = || ParseError("bloco truncado".into());
    let (track, n) = vint(data)?.ok_or_else(truncated)?;
    let track = track.ok_or_else(|| ParseError("número de faixa inválido".into()))?;
    if data.len() < n + 3 {
        return Err(truncated());
    }
    let timecode = i64::from(i16::from_be_bytes([data[n], data[n + 1]]));
    let flags = data[n + 2];
    let mut pos = n + 3;
    let lacing = (flags >> 1) & 3;
    if lacing == 0 {
        let whole = std::iter::once(body.start + pos..body.end).collect();
        return Ok((track, timecode, flags, whole));
    }
    let count = usize::from(*data.get(pos).ok_or_else(truncated)?) + 1;
    pos += 1;
    let mut sizes = Vec::with_capacity(count);
    match lacing {
        // Xiph: cada tamanho é uma soma de bytes até um menor que 255.
        1 => {
            for _ in 0..count - 1 {
                let mut size = 0usize;
                loop {
                    let b = *data.get(pos).ok_or_else(truncated)?;
                    pos += 1;
                    size += usize::from(b);
                    if b != 255 {
                        break;
                    }
                }
                sizes.push(size);
            }
        },
        // EBML: o primeiro tamanho e depois diferenças com sinal.
        3 => {
            let (first, len) = vint(&data[pos..])?.ok_or_else(truncated)?;
            let mut size = first.ok_or_else(truncated)? as i64;
            pos += len;
            sizes.push(size as usize);
            for _ in 1..count - 1 {
                let (raw, len) = vint(&data[pos..])?.ok_or_else(truncated)?;
                let raw = raw.ok_or_else(truncated)? as i64;
                pos += len;
                size += raw - ((1i64 << (7 * len - 1)) - 1);
                sizes.push(usize::try_from(size).map_err(|_| truncated())?);
            }
        },
        // Fixo: partes iguais.
        _ => {
            let each = (data.len() - pos) / count;
            sizes.extend(std::iter::repeat_n(each, count - 1));
        },
    }
    let used: usize = sizes.iter().sum();
    let last = (data.len() - pos).checked_sub(used).ok_or_else(truncated)?;
    sizes.push(last);
    let mut frames = Vec::with_capacity(count);
    for size in sizes {
        frames.push(body.start + pos..body.start + pos + size);
        pos += size;
    }
    Ok((track, timecode, flags, frames))
}

struct Header {
    id: u32,
    /// `None` = tamanho desconhecido.
    size: Option<u64>,
    /// ID + tamanho.
    len: usize,
}

fn known(header: &Header) -> Result<u64, ParseError> {
    let size = header
        .size
        .ok_or_else(|| ParseError(format!("elemento {:#x} com tamanho desconhecido", header.id)))?;
    if size > MAX_ELEMENT {
        return Err(ParseError(format!("elemento {:#x} grande demais", header.id)));
    }
    Ok(size)
}

fn element_header(data: &[u8]) -> Result<Option<Header>, ParseError> {
    let Some(&first) = data.first() else {
        return Ok(None);
    };
    let id_len = first.leading_zeros() as usize + 1;
    if id_len > 4 {
        return Err(ParseError("ID EBML inválido".into()));
    }
    if data.len() < id_len {
        return Ok(None);
    }
    let id = data[..id_len]
        .iter()
        .fold(0u32, |acc, &b| acc << 8 | u32::from(b));
    let Some((size, size_len)) = vint(&data[id_len..])? else {
        return Ok(None);
    };
    Ok(Some(Header {
        id,
        size,
        len: id_len + size_len,
    }))
}

/// Inteiro de tamanho variável do EBML. `Ok(None)` se faltam bytes; o valor
/// é `None` quando todos os bits são 1 (tamanho desconhecido).
type Vint = Option<(Option<u64>, usize)>;

fn vint(data: &[u8]) -> Result<Vint, ParseError> {
    let Some(&first) = data.first() else {
        return Ok(None);
    };
    if first == 0 {
        return Err(ParseError("inteiro EBML inválido".into()));
    }
    let len = first.leading_zeros() as usize + 1;
    if data.len() < len {
        return Ok(None);
    }
    let mut value = u64::from(first) & ((1u64 << (8 - len)) - 1);
    for &b in &data[1..len] {
        value = value << 8 | u64::from(b);
    }
    let all_ones = (1u64 << (7 * len)) - 1;
    Ok(Some(((value != all_ones).then_some(value), len)))
}

fn uint(data: &[u8]) -> Result<u64, ParseError> {
    if data.len() > 8 {
        return Err(ParseError("inteiro grande demais".into()));
    }
    Ok(data.iter().fold(0u64, |acc, &b| acc << 8 | u64::from(b)))
}

fn float(data: &[u8]) -> Result<f64, ParseError> {
    match data.len() {
        4 => Ok(f64::from(f32::from_be_bytes([
            data[0], data[1], data[2], data[3],
        ]))),
        8 => {
            let mut b = [0; 8];
            b.copy_from_slice(data);
            Ok(f64::from_be_bytes(b))
        },
        0 => Ok(0.0),
        _ => Err(ParseError("número de ponto flutuante inválido".into())),
    }
}

/// Filhos de `data[start..]`, com as posições do corpo de cada um em `data`.
fn children(data: &[u8], start: usize) -> Result<Vec<(u32, Range<usize>)>, ParseError> {
    let mut out = Vec::new();
    let mut pos = start;
    while pos < data.len() {
        let h = element_header(&data[pos..])?.ok_or_else(|| ParseError("elemento truncado".into()))?;
        let size = known(&h)? as usize;
        let body = pos + h.len..pos + h.len + size;
        if body.end > data.len() {
            return Err(ParseError(format!("elemento {:#x} truncado", h.id)));
        }
        out.push((h.id, body.clone()));
        pos = body.end;
    }
    Ok(out)
}

/// Construtores de WebM sintético para os testes deste crate.
#[cfg(test)]
pub(crate) mod build {
    use super::*;

    pub fn element(id: u32, body: &[u8]) -> Vec<u8> {
        let id_bytes = id.to_be_bytes();
        let skip = id_bytes.iter().take_while(|&&b| b == 0).count();
        let mut out = id_bytes[skip..].to_vec();
        out.push(0x08); // tamanho em 5 bytes: 0x08 + 4 bytes
        out.extend_from_slice(&(body.len() as u32).to_be_bytes());
        out.extend_from_slice(body);
        out
    }

    fn uint_el(id: u32, v: u64) -> Vec<u8> {
        element(id, &v.to_be_bytes())
    }

    /// EBML + Segment (tamanho conhecido) + SeekHead + Info + Tracks.
    /// Faixas: `(número, vídeo?)`.
    pub fn init(tracks: &[(u64, bool)]) -> Vec<u8> {
        let mut out = element(EBML, &element(0x4282, b"webm"));
        let mut segment_body = element(0x114D_9B74, b"seekhead");
        segment_body.extend(element(INFO, &uint_el(TIMECODE_SCALE, 1_000_000)));
        let mut entries = Vec::new();
        for &(n, video) in tracks {
            let mut e = uint_el(TRACK_NUMBER, n);
            e.extend(uint_el(TRACK_TYPE, if video { 1 } else { 2 }));
            e.extend(element(CODEC_ID, if video { b"V_VP9" } else { b"A_OPUS" }));
            if video {
                let mut v = uint_el(PIXEL_WIDTH, 640);
                v.extend(uint_el(PIXEL_HEIGHT, 360));
                e.extend(element(VIDEO, &v));
            } else {
                e.extend(element(CODEC_PRIVATE, b"OpusHead\x01\x02"));
                let mut a = element(SAMPLING_FREQUENCY, &48_000f64.to_be_bytes());
                a.extend(uint_el(CHANNELS, 2));
                e.extend(element(AUDIO, &a));
            }
            entries.extend(element(TRACK_ENTRY, &e));
        }
        segment_body.extend(element(TRACKS, &entries));
        out.extend_from_slice(&SEGMENT.to_be_bytes());
        // Tamanho "conhecido" e enorme, como um arquivo inteiro.
        out.extend_from_slice(&[0x01, 0, 0, 0, 0, 0x10, 0, 0]);
        out.extend(segment_body);
        out
    }

    pub fn simple_block(track: u8, rel: i16, key: bool) -> Vec<u8> {
        let mut b = vec![0x80 | track];
        b.extend_from_slice(&rel.to_be_bytes());
        b.push(if key { 0x80 } else { 0 });
        b.extend_from_slice(&[track, rel as u8]);
        element(SIMPLE_BLOCK, &b)
    }

    /// Cluster com `count` blocos a cada `step` ms a partir de `timecode` ms.
    pub fn cluster_body(track: u8, timecode: u64, count: i16, step: i16) -> Vec<u8> {
        let mut body = uint_el(TIMECODE, timecode);
        for i in 0..count {
            body.extend(simple_block(track, i * step, i == 0));
        }
        body
    }

    pub fn cluster(track: u8, timecode: u64, count: i16, step: i16) -> Vec<u8> {
        element(CLUSTER, &cluster_body(track, timecode, count, step))
    }

    pub fn unknown_cluster(track: u8, timecode: u64, count: i16, step: i16) -> Vec<u8> {
        let mut out = CLUSTER.to_be_bytes().to_vec();
        out.extend_from_slice(&[0x01, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]);
        out.extend(cluster_body(track, timecode, count, step));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::build::*;
    use super::*;

    fn parse_all(chunks: &[&[u8]]) -> Vec<Parsed> {
        let mut p = Parser::default();
        chunks.iter().flat_map(|c| p.append(c).unwrap()).collect()
    }

    fn media(p: &Parsed) -> &MediaSegment {
        match p {
            Parsed::Media(m) => m,
            Parsed::Init(_) => panic!("esperava mídia"),
        }
    }

    #[test]
    fn init_and_clusters() {
        let mut all = init(&[(1, true), (2, false)]);
        all.extend(cluster(1, 1_000, 25, 40));
        all.extend(cluster(2, 1_000, 10, 20));
        let parsed = parse_all(&[&all]);
        assert_eq!(parsed.len(), 3);
        let Parsed::Init(i) = &parsed[0] else { panic!() };
        assert_eq!(i.tracks.len(), 2);
        assert_eq!(i.tracks[0].codec, "V_VP9");
        assert_eq!((i.tracks[0].config.width, i.tracks[0].config.height), (640, 360));
        let audio = &i.tracks[1].config;
        assert_eq!((audio.channels, audio.sample_rate), (2, 48_000));
        assert_eq!(audio.private.as_deref(), Some(&b"OpusHead\x01\x02"[..]));
        let v = media(&parsed[1]);
        assert_eq!(v.frames.len(), 25);
        assert_eq!(v.frames[0].pts, 1.0);
        assert!(v.frames[0].keyframe && !v.frames[1].keyframe);
        assert!((v.frames[1].duration - 0.04).abs() < 1e-9);
        // O último quadro repete o intervalo anterior.
        assert!((v.frames[24].end() - 2.0).abs() < 1e-9);
        assert_eq!(&v.bytes[v.data[3].clone()], &[1, 120]);
        let a = media(&parsed[2]);
        assert!(a.frames.iter().all(|f| f.keyframe));
    }

    #[test]
    fn byte_by_byte_gives_same_result() {
        let mut all = init(&[(1, true)]);
        all.extend(cluster(1, 0, 5, 40));
        all.extend(cluster(1, 200, 5, 40));
        let whole = parse_all(&[&all]);
        assert_eq!(whole.len(), 3);
        let pieces: Vec<&[u8]> = all.chunks(1).collect();
        let frames = |v: &[Parsed]| -> Vec<(Frame, Vec<u8>)> {
            v.iter()
                .filter_map(|p| match p {
                    Parsed::Media(m) => Some(m),
                    _ => None,
                })
                .flat_map(|m| {
                    m.frames
                        .iter()
                        .zip(&m.data)
                        .map(|(f, r)| (*f, m.bytes[r.clone()].to_vec()))
                        .collect::<Vec<_>>()
                })
                .collect()
        };
        assert_eq!(frames(&parse_all(&pieces)), frames(&whole));
    }

    #[test]
    fn unknown_size_clusters_arrive_in_pieces() {
        let mut p = Parser::default();
        p.append(&init(&[(1, true)])).unwrap();
        let c = unknown_cluster(1, 0, 10, 40);
        let half = c.len() / 2;
        let first = p.append(&c[..half]).unwrap();
        let first = media(&first[0]);
        let n1 = first.frames.len();
        assert!(n1 > 0 && n1 < 10);
        let mut rest = c[half..].to_vec();
        rest.extend(cluster(1, 400, 5, 40));
        let second = p.append(&rest).unwrap();
        let tail = media(&second[0]);
        assert_eq!(n1 + tail.frames.len(), 10);
        assert_eq!(&tail.bytes[tail.data[0].clone()], &[1, (n1 * 40) as u8]);
        assert_eq!(media(&second[1]).frames[0].pts, 0.4);
    }

    #[test]
    fn new_init_segment_mid_stream() {
        let mut all = init(&[(1, true)]);
        all.extend(cluster(1, 0, 2, 40));
        all.extend(init(&[(1, true)]));
        all.extend(cluster(1, 80, 2, 40));
        let parsed = parse_all(&[&all]);
        assert!(matches!(parsed[2], Parsed::Init(_)));
        assert_eq!(parsed.len(), 4);
    }

    #[test]
    fn lacing() {
        // Xiph: 3 quadros de 2, 300 e o resto (3) bytes.
        let mut body = vec![0x81, 0, 0, 0x80 | 0b10, 2, 2, 255, 45];
        body.extend_from_slice(&[0xAA; 2]);
        body.extend_from_slice(&[0xBB; 300]);
        body.extend_from_slice(&[0xCC; 3]);
        let (track, _, _, frames) = block(&body, 0..body.len()).unwrap();
        assert_eq!(track, 1);
        let sizes: Vec<usize> = frames.iter().map(|r| r.len()).collect();
        assert_eq!(sizes, vec![2, 300, 3]);
        assert_eq!(body[frames[2].start], 0xCC);
        // EBML: 3 quadros de 10, 12 (+2) e o resto (5).
        let mut body = vec![0x81, 0, 0, 0x80 | 0b110, 2, 0x8A, 0xC1];
        body.extend_from_slice(&[0; 27]);
        let (_, _, _, frames) = block(&body, 0..body.len()).unwrap();
        let sizes: Vec<usize> = frames.iter().map(|r| r.len()).collect();
        assert_eq!(sizes, vec![10, 12, 5]);
        // Fixo: 2 quadros iguais.
        let mut body = vec![0x81, 0, 0, 0x80 | 0b100, 1];
        body.extend_from_slice(&[0; 8]);
        let (_, _, _, frames) = block(&body, 0..body.len()).unwrap();
        let sizes: Vec<usize> = frames.iter().map(|r| r.len()).collect();
        assert_eq!(sizes, vec![4, 4]);
    }

    #[test]
    fn errors() {
        let mut p = Parser::default();
        assert!(p.append(&cluster(1, 0, 1, 1)).is_err());
        let mut p = Parser::default();
        p.append(&init(&[(1, true)])).unwrap();
        assert!(p.append(&cluster(9, 0, 1, 1)).is_err(), "faixa não declarada");
    }
}
