//! fMP4 (ISO BMFF fragmentado), formato "video/mp4" do registro de formatos
//! do MSE: inicialização = `ftyp` + `moov`; mídia = `moof` + `mdat`.

use std::collections::HashMap;
use std::ops::Range;

use crate::{CodecConfig, Frame, InitSegment, MediaSegment, ParseError, Parsed, TrackInfo, TrackKind};

#[derive(Clone, Copy, Debug, Default)]
struct TrackTiming {
    timescale: u32,
    default_duration: u32,
    default_size: u32,
    default_flags: u32,
    kind_audio: bool,
}

#[derive(Default)]
pub struct Parser {
    buf: Vec<u8>,
    /// `moof` (com as caixas que vieram antes dele, como `styp`/`sidx`) à
    /// espera do `mdat`, e onde o `moof` começa nesses bytes.
    moof: Option<(Vec<u8>, usize)>,
    tracks: HashMap<u32, TrackTiming>,
    /// Caixas soltas desde o último segmento.
    prefix: Vec<u8>,
}

const MAX_BOX: u64 = 256 * 1024 * 1024;

impl Parser {
    pub fn reset(&mut self) {
        self.buf.clear();
        self.prefix.clear();
        self.moof = None;
    }

    pub fn append(&mut self, data: &[u8]) -> Result<Vec<Parsed>, ParseError> {
        let mut buf = std::mem::take(&mut self.buf);
        buf.extend_from_slice(data);
        let mut out = Vec::new();
        let mut pos = 0;
        while let Some((kind, header, size)) = box_header(&buf[pos..])? {
            if size > MAX_BOX {
                return Err(ParseError(format!(
                    "caixa {} grande demais ({size} bytes)",
                    fourcc(&kind)
                )));
            }
            let size = size as usize;
            if buf.len() - pos < size {
                break;
            }
            let whole = &buf[pos..pos + size];
            let body = &whole[header..];
            match &kind {
                b"moov" => {
                    self.prefix.clear();
                    let tracks = self.parse_moov(body)?;
                    out.push(Parsed::Init(InitSegment { tracks }));
                },
                b"moof" => {
                    if self.tracks.is_empty() {
                        return Err(ParseError("segmento de mídia antes da inicialização".into()));
                    }
                    let mut bytes = std::mem::take(&mut self.prefix);
                    let start = bytes.len();
                    bytes.extend_from_slice(whole);
                    self.moof = Some((bytes, start));
                },
                b"mdat" => {
                    let Some((mut bytes, moof_start)) = self.moof.take() else {
                        return Err(ParseError("mdat sem moof".into()));
                    };
                    let moof_end = bytes.len();
                    bytes.extend_from_slice(whole);
                    let (frames, data) = self.parse_moof(&bytes, moof_start, moof_end)?;
                    out.push(Parsed::Media(MediaSegment {
                        bytes: bytes.into(),
                        frames,
                        data,
                    }));
                },
                _ => {
                    if let Some((moof, _)) = &mut self.moof {
                        moof.extend_from_slice(whole);
                    } else {
                        self.prefix.extend_from_slice(whole);
                    }
                },
            }
            pos += size;
        }
        buf.drain(..pos);
        self.buf = buf;
        Ok(out)
    }

    fn parse_moov(&mut self, moov: &[u8]) -> Result<Vec<TrackInfo>, ParseError> {
        let mut infos = Vec::new();
        let mut timings = HashMap::new();
        let mut trex = HashMap::new();
        for (kind, body) in boxes(moov)? {
            match &kind {
                b"trak" => {
                    let (info, timing) = parse_trak(body)?;
                    timings.insert(info.id, timing);
                    infos.push(info);
                },
                b"mvex" => {
                    for (kind, body) in boxes(body)? {
                        if &kind == b"trex" {
                            let mut r = Reader::new(body);
                            r.skip(4)?;
                            let id = r.u32()?;
                            r.skip(4)?;
                            let duration = r.u32()?;
                            let size = r.u32()?;
                            let flags = r.u32()?;
                            trex.insert(id, (duration, size, flags));
                        }
                    }
                },
                _ => {},
            }
        }
        if infos.is_empty() {
            return Err(ParseError("moov sem faixas".into()));
        }
        for (id, timing) in &mut timings {
            if let Some(&(duration, size, flags)) = trex.get(id) {
                timing.default_duration = duration;
                timing.default_size = size;
                timing.default_flags = flags;
            }
        }
        self.tracks = timings;
        Ok(infos)
    }

    /// Tempos (`tfdt` + `trun`) e posição dos bytes de cada quadro no `mdat`.
    fn parse_moof(
        &self,
        segment: &[u8],
        moof_start: usize,
        moof_end: usize,
    ) -> Result<(Vec<Frame>, Vec<Range<usize>>), ParseError> {
        let mut frames = Vec::new();
        let mut data = Vec::new();
        let (_, header, _) =
            box_header(&segment[moof_start..])?.ok_or_else(|| ParseError("moof truncado".into()))?;
        // Sem base explícita, os dados da primeira faixa começam no início do
        // moof e os das seguintes, onde terminaram os da anterior.
        let mut next_base = moof_start;
        for (kind, traf) in boxes(&segment[moof_start + header..moof_end])? {
            if &kind == b"traf" {
                next_base = self.parse_traf(traf, segment, moof_start, next_base, &mut frames, &mut data)?;
            }
        }
        Ok((frames, data))
    }

    fn parse_traf(
        &self,
        traf: &[u8],
        segment: &[u8],
        moof_start: usize,
        implicit_base: usize,
        frames: &mut Vec<Frame>,
        data: &mut Vec<Range<usize>>,
    ) -> Result<usize, ParseError> {
        let mut track = None;
        let mut base = implicit_base;
        let mut default_duration = None;
        let mut default_size = None;
        let mut default_flags = None;
        let mut decode_time: Option<u64> = None;
        let mut runs = Vec::new();
        for (kind, body) in boxes(traf)? {
            match &kind {
                b"tfhd" => {
                    let mut r = Reader::new(body);
                    let flags = r.u32()? & 0x00ff_ffff;
                    let id = r.u32()?;
                    if flags & 0x1 != 0 {
                        // Base absoluta no "arquivo": num fluxo MSE não há
                        // arquivo; tratamos como relativa ao moof.
                        r.skip(8)?;
                        base = moof_start;
                    } else if flags & 0x2_0000 != 0 {
                        base = moof_start;
                    }
                    if flags & 0x2 != 0 {
                        r.skip(4)?;
                    }
                    if flags & 0x8 != 0 {
                        default_duration = Some(r.u32()?);
                    }
                    if flags & 0x10 != 0 {
                        default_size = Some(r.u32()?);
                    }
                    if flags & 0x20 != 0 {
                        default_flags = Some(r.u32()?);
                    }
                    track = Some(id);
                },
                b"tfdt" => {
                    let mut r = Reader::new(body);
                    let version = r.u32()? >> 24;
                    decode_time = Some(if version == 1 {
                        r.u64()?
                    } else {
                        u64::from(r.u32()?)
                    });
                },
                b"trun" => runs.push(body),
                b"senc" | b"saiz" | b"saio" => {
                    return Err(ParseError("conteúdo criptografado (DRM) não é suportado".into()));
                },
                _ => {},
            }
        }
        let track = track.ok_or_else(|| ParseError("traf sem tfhd".into()))?;
        let timing = self
            .tracks
            .get(&track)
            .ok_or_else(|| ParseError(format!("faixa {track} não declarada no moov")))?;
        if timing.timescale == 0 {
            return Err(ParseError(format!("faixa {track} sem escala de tempo")));
        }
        let scale = f64::from(timing.timescale);
        let default_duration = default_duration.unwrap_or(timing.default_duration);
        let default_size = default_size.unwrap_or(timing.default_size);
        let default_flags = default_flags.unwrap_or(timing.default_flags);
        let mut dts = decode_time.unwrap_or(0) as i128;
        let mut offset = base;
        for run in runs {
            let mut r = Reader::new(run);
            let vf = r.u32()?;
            let version = vf >> 24;
            let flags = vf & 0x00ff_ffff;
            let count = r.u32()?;
            if flags & 0x1 != 0 {
                let rel = r.u32()? as i32;
                offset = usize::try_from(base as i64 + i64::from(rel))
                    .map_err(|_| ParseError("data_offset inválido".into()))?;
            }
            let first_flags = if flags & 0x4 != 0 { Some(r.u32()?) } else { None };
            for i in 0..count {
                let duration = if flags & 0x100 != 0 {
                    r.u32()?
                } else {
                    default_duration
                };
                let size = if flags & 0x200 != 0 {
                    r.u32()?
                } else {
                    default_size
                } as usize;
                let sample_flags = if flags & 0x400 != 0 {
                    r.u32()?
                } else if i == 0 {
                    first_flags.unwrap_or(default_flags)
                } else {
                    default_flags
                };
                let cto: i64 = if flags & 0x800 != 0 {
                    let raw = r.u32()?;
                    if version == 0 {
                        i64::from(raw)
                    } else {
                        i64::from(raw as i32)
                    }
                } else {
                    0
                };
                let end = offset
                    .checked_add(size)
                    .filter(|&e| e <= segment.len())
                    .ok_or_else(|| ParseError("quadro fora do mdat".into()))?;
                // sample_is_non_sync_sample; áudio é sempre ponto de acesso.
                let keyframe = timing.kind_audio || sample_flags & 0x0001_0000 == 0;
                frames.push(Frame {
                    track,
                    pts: (dts + i128::from(cto)) as f64 / scale,
                    dts: dts as f64 / scale,
                    duration: f64::from(duration) / scale,
                    keyframe,
                });
                data.push(offset..end);
                offset = end;
                dts += i128::from(duration);
            }
        }
        Ok(offset)
    }
}

fn parse_trak(trak: &[u8]) -> Result<(TrackInfo, TrackTiming), ParseError> {
    let mut id = None;
    let mut timescale = 0;
    let mut kind = TrackKind::Other;
    let mut codec = String::new();
    let mut config = CodecConfig::default();
    for (k, body) in boxes(trak)? {
        match &k {
            b"tkhd" => {
                let mut r = Reader::new(body);
                let version = r.u32()? >> 24;
                r.skip(if version == 1 { 16 } else { 8 })?;
                id = Some(r.u32()?);
            },
            b"mdia" => {
                for (k, body) in boxes(body)? {
                    match &k {
                        b"mdhd" => {
                            let mut r = Reader::new(body);
                            let version = r.u32()? >> 24;
                            r.skip(if version == 1 { 16 } else { 8 })?;
                            timescale = r.u32()?;
                        },
                        b"hdlr" => {
                            let mut r = Reader::new(body);
                            r.skip(8)?;
                            kind = match &r.bytes::<4>()? {
                                b"vide" => TrackKind::Video,
                                b"soun" => TrackKind::Audio,
                                b"text" | b"subt" | b"sbtl" => TrackKind::Text,
                                _ => TrackKind::Other,
                            };
                        },
                        b"minf" => {
                            if let Some((c, cfg)) = sample_entry(body, kind)? {
                                codec = c;
                                config = cfg;
                            }
                        },
                        _ => {},
                    }
                }
            },
            _ => {},
        }
    }
    let id = id.ok_or_else(|| ParseError("trak sem tkhd".into()))?;
    let timing = TrackTiming {
        timescale,
        kind_audio: kind == TrackKind::Audio,
        ..Default::default()
    };
    Ok((
        TrackInfo {
            id,
            kind,
            codec,
            config,
        },
        timing,
    ))
}

/// Formato e configuração da primeira entrada de `minf/stbl/stsd`.
fn sample_entry(minf: &[u8], kind: TrackKind) -> Result<Option<(String, CodecConfig)>, ParseError> {
    for (k, body) in boxes(minf)? {
        if &k != b"stbl" {
            continue;
        }
        for (k, body) in boxes(body)? {
            if &k != b"stsd" {
                continue;
            }
            // versão/flags + número de entradas; depois a primeira entrada.
            let Some((format, entry)) = boxes(body.get(8..).unwrap_or_default())?.into_iter().next() else {
                return Ok(None);
            };
            if matches!(&format, b"encv" | b"enca") {
                return Err(ParseError("conteúdo criptografado (DRM) não é suportado".into()));
            }
            let mut config = CodecConfig::default();
            // SampleEntry: 6 reservados + índice de referência (2).
            let children = match kind {
                TrackKind::Video => {
                    let mut r = Reader::new(entry);
                    r.skip(8 + 16)?;
                    config.width = u32::from(r.u16()?);
                    config.height = u32::from(r.u16()?);
                    entry.get(78..)
                },
                TrackKind::Audio => {
                    let mut r = Reader::new(entry);
                    r.skip(8)?;
                    let version = r.u16()?;
                    r.skip(6)?;
                    config.channels = u32::from(r.u16()?);
                    // samplesize, pre_defined, reserved.
                    r.skip(6)?;
                    config.sample_rate = r.u32()? >> 16;
                    // Versões 1 e 2 do QuickTime têm campos a mais.
                    let extra = match version {
                        1 => 16,
                        2 => 36,
                        _ => 0,
                    };
                    entry.get(28 + extra..)
                },
                _ => None,
            };
            for (k, body) in boxes(children.unwrap_or_default()).unwrap_or_default() {
                match &k {
                    b"avcC" | b"hvcC" | b"av1C" | b"vpcC" => config.private = Some(body.to_vec()),
                    b"esds" => {
                        if let Some(asc) = esds_decoder_specific_info(body) {
                            config.private = Some(asc);
                        }
                    },
                    b"dOps" => config.private = Some(opus_head_from_dops(body)?),
                    _ => {},
                }
            }
            return Ok(Some((fourcc(&format), config)));
        }
    }
    Ok(None)
}

/// AudioSpecificConfig (AAC) dentro do `esds`: ES_Descriptor (3) →
/// DecoderConfigDescriptor (4) → DecoderSpecificInfo (5).
fn esds_decoder_specific_info(esds: &[u8]) -> Option<Vec<u8>> {
    fn descriptor(data: &[u8]) -> Option<(u8, &[u8], &[u8])> {
        let (&tag, mut rest) = data.split_first()?;
        let mut len = 0usize;
        for _ in 0..4 {
            let (&b, r) = rest.split_first()?;
            rest = r;
            len = len << 7 | usize::from(b & 0x7f);
            if b & 0x80 == 0 {
                break;
            }
        }
        let body = rest.get(..len)?;
        Some((tag, body, &rest[len..]))
    }
    let (tag, es, _) = descriptor(esds.get(4..)?)?;
    if tag != 3 {
        return None;
    }
    let flags = *es.get(2)?;
    let mut skip = 3;
    if flags & 0x80 != 0 {
        skip += 2;
    }
    if flags & 0x40 != 0 {
        skip += 1 + usize::from(*es.get(skip)?);
    }
    if flags & 0x20 != 0 {
        skip += 2;
    }
    let mut rest = es.get(skip..)?;
    while let Some((tag, body, next)) = descriptor(rest) {
        if tag == 4 {
            let (tag, dsi, _) = descriptor(body.get(13..)?)?;
            return (tag == 5).then(|| dsi.to_vec());
        }
        rest = next;
    }
    None
}

/// `dOps` (Opus em MP4, big-endian) → `OpusHead` (little-endian), o que o
/// decodificador de Opus entende.
fn opus_head_from_dops(dops: &[u8]) -> Result<Vec<u8>, ParseError> {
    if dops.len() < 11 {
        return Err(ParseError("dOps curto demais".into()));
    }
    let mut head = b"OpusHead".to_vec();
    head.push(1);
    head.push(dops[1]);
    head.extend_from_slice(&u16::from_be_bytes([dops[2], dops[3]]).to_le_bytes());
    head.extend_from_slice(&u32::from_be_bytes([dops[4], dops[5], dops[6], dops[7]]).to_le_bytes());
    head.extend_from_slice(&i16::from_be_bytes([dops[8], dops[9]]).to_le_bytes());
    head.push(dops[10]);
    head.extend_from_slice(&dops[11..]);
    Ok(head)
}

fn fourcc(kind: &[u8; 4]) -> String {
    kind.iter()
        .map(|&b| if b.is_ascii_graphic() { b as char } else { '?' })
        .collect()
}

/// Cabeçalho de caixa: tipo, tamanho do cabeçalho e tamanho total.
/// `None` se ainda faltam bytes para o cabeçalho.
fn box_header(data: &[u8]) -> Result<Option<([u8; 4], usize, u64)>, ParseError> {
    if data.len() < 8 {
        return Ok(None);
    }
    let size = u32::from_be_bytes([data[0], data[1], data[2], data[3]]);
    let kind = [data[4], data[5], data[6], data[7]];
    match size {
        0 => Err(ParseError(format!(
            "caixa {} com tamanho indefinido",
            fourcc(&kind)
        ))),
        1 => {
            if data.len() < 16 {
                return Ok(None);
            }
            let mut b = [0; 8];
            b.copy_from_slice(&data[8..16]);
            let large = u64::from_be_bytes(b);
            if large < 16 {
                return Err(ParseError("tamanho de caixa inválido".into()));
            }
            Ok(Some((kind, 16, large)))
        },
        2..=7 => Err(ParseError("tamanho de caixa inválido".into())),
        _ => Ok(Some((kind, 8, u64::from(size)))),
    }
}

type Children<'a> = Vec<([u8; 4], &'a [u8])>;

/// Caixas filhas completas de um corpo já inteiro na memória.
fn boxes(mut data: &[u8]) -> Result<Children<'_>, ParseError> {
    let mut out = Vec::new();
    while !data.is_empty() {
        let (kind, header, size) = box_header(data)?.ok_or_else(|| ParseError("caixa truncada".into()))?;
        let size = usize::try_from(size).map_err(|_| ParseError("caixa grande demais".into()))?;
        if size > data.len() {
            return Err(ParseError(format!("caixa {} truncada", fourcc(&kind))));
        }
        out.push((kind, &data[header..size]));
        data = &data[size..];
    }
    Ok(out)
}

struct Reader<'a> {
    data: &'a [u8],
}

impl<'a> Reader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data }
    }

    fn bytes<const N: usize>(&mut self) -> Result<[u8; N], ParseError> {
        if self.data.len() < N {
            return Err(ParseError("caixa curta demais".into()));
        }
        let mut out = [0; N];
        out.copy_from_slice(&self.data[..N]);
        self.data = &self.data[N..];
        Ok(out)
    }

    fn skip(&mut self, n: usize) -> Result<(), ParseError> {
        if self.data.len() < n {
            return Err(ParseError("caixa curta demais".into()));
        }
        self.data = &self.data[n..];
        Ok(())
    }

    fn u16(&mut self) -> Result<u16, ParseError> {
        Ok(u16::from_be_bytes(self.bytes::<2>()?))
    }

    fn u32(&mut self) -> Result<u32, ParseError> {
        Ok(u32::from_be_bytes(self.bytes::<4>()?))
    }

    fn u64(&mut self) -> Result<u64, ParseError> {
        Ok(u64::from_be_bytes(self.bytes::<8>()?))
    }
}

/// Construtores de fMP4 sintético para os testes deste crate.
#[cfg(test)]
pub(crate) mod build {
    pub fn mp4_box(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut out = ((body.len() + 8) as u32).to_be_bytes().to_vec();
        out.extend_from_slice(kind);
        out.extend_from_slice(body);
        out
    }

    fn full(kind: &[u8; 4], version: u8, flags: u32, body: &[u8]) -> Vec<u8> {
        let mut b = (u32::from(version) << 24 | flags).to_be_bytes().to_vec();
        b.extend_from_slice(body);
        mp4_box(kind, &b)
    }

    fn trak(id: u32, video: bool, timescale: u32) -> Vec<u8> {
        let mut tkhd = vec![0; 8];
        tkhd.extend_from_slice(&id.to_be_bytes());
        tkhd.extend_from_slice(&[0; 68]);
        let mut mdhd = vec![0; 8];
        mdhd.extend_from_slice(&timescale.to_be_bytes());
        mdhd.extend_from_slice(&[0; 8]);
        let mut hdlr = vec![0; 4];
        hdlr.extend_from_slice(if video { b"vide" } else { b"soun" });
        hdlr.extend_from_slice(&[0; 13]);
        let entry = if video {
            let mut e = vec![0; 24];
            e.extend_from_slice(&320u16.to_be_bytes());
            e.extend_from_slice(&240u16.to_be_bytes());
            e.extend_from_slice(&[0; 50]);
            e.extend(mp4_box(b"avcC", &[1, 0x42, 0, 0x1e]));
            mp4_box(b"avc1", &e)
        } else {
            let mut e = vec![0; 16];
            e.extend_from_slice(&2u16.to_be_bytes());
            e.extend_from_slice(&16u16.to_be_bytes());
            e.extend_from_slice(&[0; 4]);
            e.extend_from_slice(&(48_000u32 << 16).to_be_bytes());
            // esds: ES(3) → DecoderConfig(4) → DecoderSpecificInfo(5) = 0x11 0x90
            let dsi = [5, 2, 0x11, 0x90];
            let mut dcd = vec![4, (13 + dsi.len()) as u8, 0x40, 0x15];
            dcd.extend_from_slice(&[0; 11]);
            dcd.extend_from_slice(&dsi);
            let mut es = vec![3, (3 + dcd.len()) as u8, 0, 1, 0];
            es.extend(dcd);
            e.extend(full(b"esds", 0, 0, &es));
            mp4_box(b"mp4a", &e)
        };
        let mut stsd = 1u32.to_be_bytes().to_vec();
        stsd.extend(entry);
        let stbl = mp4_box(b"stbl", &full(b"stsd", 0, 0, &stsd));
        let minf = mp4_box(b"minf", &stbl);
        let mut mdia = full(b"mdhd", 0, 0, &mdhd);
        mdia.extend(full(b"hdlr", 0, 0, &hdlr));
        mdia.extend(minf);
        let mut t = full(b"tkhd", 0, 3, &tkhd);
        t.extend(mp4_box(b"mdia", &mdia));
        mp4_box(b"trak", &t)
    }

    /// `ftyp` + `moov` com as faixas `(id, vídeo?, escala)`.
    pub fn init(tracks: &[(u32, bool, u32)]) -> Vec<u8> {
        let mut out = mp4_box(b"ftyp", b"iso6\0\0\0\0iso6mp41");
        let mut moov = Vec::new();
        let mut mvex = Vec::new();
        for &(id, video, scale) in tracks {
            moov.extend(trak(id, video, scale));
            let mut trex = id.to_be_bytes().to_vec();
            trex.extend_from_slice(&1u32.to_be_bytes());
            trex.extend_from_slice(&0u32.to_be_bytes());
            trex.extend_from_slice(&0u32.to_be_bytes());
            // Quadros sem marcação são não-chave (como faz o ffmpeg).
            trex.extend_from_slice(&0x0001_0000u32.to_be_bytes());
            mvex.extend(full(b"trex", 0, 0, &trex));
        }
        moov.extend(mp4_box(b"mvex", &mvex));
        out.extend(mp4_box(b"moov", &moov));
        out
    }

    /// `moof` + `mdat` de uma faixa: `count` quadros de `duration` a partir de
    /// `base`, com o primeiro marcado como chave. O quadro `i` tem 2 bytes:
    /// `[track, i]`.
    pub fn fragment(track: u32, base: u64, count: u32, duration: u32) -> Vec<u8> {
        let build = |data_offset: u32| {
            let mut tfhd = track.to_be_bytes().to_vec();
            tfhd.extend_from_slice(&duration.to_be_bytes());
            let tfdt = full(b"tfdt", 1, 0, &base.to_be_bytes());
            let mut trun = count.to_be_bytes().to_vec();
            trun.extend_from_slice(&data_offset.to_be_bytes());
            trun.extend_from_slice(&0u32.to_be_bytes()); // first_sample_flags: chave
            for _ in 0..count {
                trun.extend_from_slice(&2u32.to_be_bytes()); // tamanho
            }
            // 0x20000: default-base-is-moof.
            let mut traf = full(b"tfhd", 0, 0x2_0008, &tfhd);
            traf.extend(tfdt);
            traf.extend(full(b"trun", 0, 0x1 | 0x4 | 0x200, &trun));
            let mut moof = full(b"mfhd", 0, 0, &1u32.to_be_bytes());
            moof.extend(mp4_box(b"traf", &traf));
            mp4_box(b"moof", &moof)
        };
        let moof_len = build(0).len() as u32;
        let mut out = build(moof_len + 8);
        let payload: Vec<u8> = (0..count).flat_map(|i| [track as u8, i as u8]).collect();
        out.extend(mp4_box(b"mdat", &payload));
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

    #[test]
    fn init_and_fragments() {
        let init = init(&[(1, true, 90_000), (2, false, 48_000)]);
        let video = fragment(1, 180_000, 50, 3_600); // 2 s, 50 quadros de 40 ms
        let audio = fragment(2, 96_000, 10, 1_024);
        let mut all = init.clone();
        all.extend_from_slice(&video);
        all.extend_from_slice(&audio);
        let parsed = parse_all(&[&all]);
        assert_eq!(parsed.len(), 3);
        let Parsed::Init(i) = &parsed[0] else { panic!() };
        assert_eq!(i.tracks.len(), 2);
        assert_eq!(i.tracks[0].id, 1);
        assert_eq!(i.tracks[0].kind, TrackKind::Video);
        assert_eq!(i.tracks[0].codec, "avc1");
        assert_eq!((i.tracks[0].config.width, i.tracks[0].config.height), (320, 240));
        assert_eq!(
            i.tracks[0].config.private.as_deref(),
            Some(&[1, 0x42, 0, 0x1e][..])
        );
        let audio_cfg = &i.tracks[1].config;
        assert_eq!(i.tracks[1].kind, TrackKind::Audio);
        assert_eq!((audio_cfg.channels, audio_cfg.sample_rate), (2, 48_000));
        assert_eq!(audio_cfg.private.as_deref(), Some(&[0x11, 0x90][..]));
        let Parsed::Media(v) = &parsed[1] else { panic!() };
        assert_eq!(v.frames.len(), 50);
        assert_eq!(v.frames[0].pts, 2.0);
        assert!(v.frames[0].keyframe);
        assert!(!v.frames[1].keyframe);
        assert!((v.frames[49].end() - 4.0).abs() < 1e-9);
        assert_eq!(&v.bytes[v.data[7].clone()], &[1, 7]);
        let Parsed::Media(a) = &parsed[2] else { panic!() };
        assert!(a.frames.iter().all(|f| f.keyframe));
        assert_eq!(a.frames[0].pts, 2.0);
        assert_eq!(&a.bytes[a.data[3].clone()], &[2, 3]);
    }

    #[test]
    fn byte_by_byte_gives_same_result() {
        let mut all = init(&[(1, true, 1_000)]);
        all.extend(fragment(1, 0, 3, 100));
        all.extend(fragment(1, 300, 3, 100));
        let whole = parse_all(&[&all]);
        let pieces: Vec<&[u8]> = all.chunks(1).collect();
        assert_eq!(parse_all(&pieces), whole);
        assert_eq!(whole.len(), 3);
    }

    #[test]
    fn errors() {
        let mut p = Parser::default();
        assert!(
            p.append(&fragment(1, 0, 1, 1)).is_err(),
            "mídia antes da inicialização"
        );
        let mut p = Parser::default();
        p.append(&init(&[(1, true, 1_000)])).unwrap();
        assert!(p.append(&mp4_box(b"mdat", b"x")).is_err(), "mdat sem moof");
        let mut p = Parser::default();
        assert!(p.append(&[0, 0, 0, 3, b'a', b'b', b'c', b'd']).is_err());
    }

    #[test]
    fn reset_drops_partial_segment() {
        let mut p = Parser::default();
        p.append(&init(&[(1, true, 1_000)])).unwrap();
        let frag = fragment(1, 0, 3, 100);
        assert!(p.append(&frag[..frag.len() - 2]).unwrap().is_empty());
        p.reset();
        let parsed = p.append(&fragment(1, 300, 3, 100)).unwrap();
        assert_eq!(parsed.len(), 1);
    }

    #[test]
    fn opus_head_conversion() {
        // dOps: versão 0, 2 canais, pre-skip 312, 48 kHz, ganho 0, família 0.
        let dops = [0, 2, 0x01, 0x38, 0, 0, 0xBB, 0x80, 0, 0, 0];
        let head = opus_head_from_dops(&dops).unwrap();
        assert_eq!(&head[..8], b"OpusHead");
        assert_eq!(head[9], 2);
        assert_eq!(u16::from_le_bytes([head[10], head[11]]), 312);
        assert_eq!(
            u32::from_le_bytes([head[12], head[13], head[14], head[15]]),
            48_000
        );
    }
}
