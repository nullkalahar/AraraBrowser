//! fMP4 (ISO BMFF fragmentado), formato "video/mp4" do registro de formatos
//! do MSE: inicialização = `ftyp` + `moov`; mídia = `moof` + `mdat`.

use std::collections::HashMap;

use crate::{Frame, InitSegment, MediaSegment, ParseError, Parsed, TrackInfo, TrackKind};

#[derive(Clone, Copy, Debug, Default)]
struct TrackTiming {
    timescale: u32,
    default_duration: u32,
    default_flags: u32,
    kind_audio: bool,
}

#[derive(Default)]
pub struct Parser {
    buf: Vec<u8>,
    /// Caixas lidas desde o último segmento (`ftyp`, `styp`, `sidx`…), que
    /// vão junto com o próximo.
    prefix: Vec<u8>,
    /// `moof` à espera do `mdat`.
    moof: Option<Vec<u8>>,
    tracks: HashMap<u32, TrackTiming>,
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
                    let tracks = self.parse_moov(body)?;
                    let mut bytes = std::mem::take(&mut self.prefix);
                    bytes.extend_from_slice(whole);
                    out.push(Parsed::Init(InitSegment { bytes, tracks }));
                },
                b"moof" => {
                    if self.tracks.is_empty() {
                        return Err(ParseError("segmento de mídia antes da inicialização".into()));
                    }
                    let mut bytes = std::mem::take(&mut self.prefix);
                    bytes.extend_from_slice(whole);
                    self.moof = Some(bytes);
                },
                b"mdat" => {
                    let Some(mut bytes) = self.moof.take() else {
                        return Err(ParseError("mdat sem moof".into()));
                    };
                    let moof_len = bytes.len();
                    bytes.extend_from_slice(whole);
                    let frames = self.parse_moof(&bytes, moof_len)?;
                    out.push(Parsed::Media(MediaSegment { bytes, frames }));
                },
                _ => {
                    if let Some(moof) = &mut self.moof {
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
                            r.skip(4)?;
                            let flags = r.u32()?;
                            trex.insert(id, (duration, flags));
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
            if let Some(&(duration, flags)) = trex.get(id) {
                timing.default_duration = duration;
                timing.default_flags = flags;
            }
        }
        self.tracks = timings;
        Ok(infos)
    }

    /// `segment` é `moof` (em `..moof_len`, com caixas de prefixo antes) +
    /// `mdat`; os tempos vêm de `tfdt` + `trun`.
    fn parse_moof(&self, segment: &[u8], moof_len: usize) -> Result<Vec<Frame>, ParseError> {
        let mut frames = Vec::new();
        for (kind, body) in boxes(&segment[..moof_len])? {
            if &kind != b"moof" {
                continue;
            }
            for (kind, traf) in boxes(body)? {
                if &kind == b"traf" {
                    self.parse_traf(traf, &mut frames)?;
                }
            }
        }
        Ok(frames)
    }

    fn parse_traf(&self, traf: &[u8], frames: &mut Vec<Frame>) -> Result<(), ParseError> {
        let mut track = None;
        let mut default_duration = None;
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
                        r.skip(8)?;
                    }
                    if flags & 0x2 != 0 {
                        r.skip(4)?;
                    }
                    if flags & 0x8 != 0 {
                        default_duration = Some(r.u32()?);
                    }
                    if flags & 0x10 != 0 {
                        r.skip(4)?;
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
        let default_flags = default_flags.unwrap_or(timing.default_flags);
        let mut dts = decode_time.unwrap_or(0) as i128;
        for run in runs {
            let mut r = Reader::new(run);
            let vf = r.u32()?;
            let version = vf >> 24;
            let flags = vf & 0x00ff_ffff;
            let count = r.u32()?;
            if flags & 0x1 != 0 {
                r.skip(4)?;
            }
            let first_flags = if flags & 0x4 != 0 { Some(r.u32()?) } else { None };
            for i in 0..count {
                let duration = if flags & 0x100 != 0 {
                    r.u32()?
                } else {
                    default_duration
                };
                if flags & 0x200 != 0 {
                    r.skip(4)?;
                }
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
                // sample_is_non_sync_sample; áudio é sempre ponto de acesso.
                let keyframe = timing.kind_audio || sample_flags & 0x0001_0000 == 0;
                frames.push(Frame {
                    track,
                    pts: (dts + i128::from(cto)) as f64 / scale,
                    dts: dts as f64 / scale,
                    duration: f64::from(duration) / scale,
                    keyframe,
                });
                dts += i128::from(duration);
            }
        }
        Ok(())
    }
}

fn parse_trak(trak: &[u8]) -> Result<(TrackInfo, TrackTiming), ParseError> {
    let mut id = None;
    let mut timescale = 0;
    let mut kind = TrackKind::Other;
    let mut codec = String::new();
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
                        b"minf" => codec = sample_entry(body)?.unwrap_or_default(),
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
    Ok((TrackInfo { id, kind, codec }, timing))
}

/// Formato da primeira entrada de `minf/stbl/stsd`.
fn sample_entry(minf: &[u8]) -> Result<Option<String>, ParseError> {
    for (k, body) in boxes(minf)? {
        if &k != b"stbl" {
            continue;
        }
        for (k, body) in boxes(body)? {
            if &k == b"stsd" && body.len() >= 16 {
                return Ok(Some(fourcc(&[body[12], body[13], body[14], body[15]])));
            }
        }
    }
    Ok(None)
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

/// Caixas filhas completas de um corpo já inteiro na memória.
type Children<'a> = Vec<([u8; 4], &'a [u8])>;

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

    fn trak(id: u32, handler: &[u8; 4], format: &[u8; 4], timescale: u32) -> Vec<u8> {
        let mut tkhd = vec![0; 8];
        tkhd.extend_from_slice(&id.to_be_bytes());
        tkhd.extend_from_slice(&[0; 68]);
        let mut mdhd = vec![0; 8];
        mdhd.extend_from_slice(&timescale.to_be_bytes());
        mdhd.extend_from_slice(&[0; 8]);
        let mut hdlr = vec![0; 4];
        hdlr.extend_from_slice(handler);
        hdlr.extend_from_slice(&[0; 13]);
        let mut entry = mp4_box(format, &[0; 8]);
        let mut stsd = 1u32.to_be_bytes().to_vec();
        stsd.append(&mut entry);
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
            let (h, f) = if video {
                (b"vide", b"avc1")
            } else {
                (b"soun", b"mp4a")
            };
            moov.extend(trak(id, h, f, scale));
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
    /// `base`, com o primeiro marcado como chave.
    pub fn fragment(track: u32, base: u64, count: u32, duration: u32) -> Vec<u8> {
        let mut tfhd = track.to_be_bytes().to_vec();
        tfhd.extend_from_slice(&duration.to_be_bytes());
        let tfdt = full(b"tfdt", 1, 0, &base.to_be_bytes());
        let mut trun = count.to_be_bytes().to_vec();
        trun.extend_from_slice(&0u32.to_be_bytes()); // data_offset (não usado)
        trun.extend_from_slice(&0u32.to_be_bytes()); // first_sample_flags: chave
        for _ in 0..count {
            trun.extend_from_slice(&1u32.to_be_bytes()); // tamanho
        }
        let mut traf = full(b"tfhd", 0, 0x8, &tfhd);
        traf.extend(tfdt);
        traf.extend(full(b"trun", 0, 0x1 | 0x4 | 0x200, &trun));
        let mut moof = full(b"mfhd", 0, 0, &1u32.to_be_bytes());
        moof.extend(mp4_box(b"traf", &traf));
        let mut out = mp4_box(b"moof", &moof);
        out.extend(mp4_box(b"mdat", &vec![0xAB; count as usize]));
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
        assert_eq!(i.bytes, init);
        assert_eq!(i.tracks.len(), 2);
        assert_eq!(
            i.tracks[0],
            TrackInfo {
                id: 1,
                kind: TrackKind::Video,
                codec: "avc1".into()
            }
        );
        assert_eq!(i.tracks[1].kind, TrackKind::Audio);
        let Parsed::Media(v) = &parsed[1] else { panic!() };
        assert_eq!(v.bytes, video);
        assert_eq!(v.frames.len(), 50);
        assert_eq!(v.frames[0].pts, 2.0);
        assert!(v.frames[0].keyframe);
        assert!(!v.frames[1].keyframe);
        assert!((v.frames[49].end() - 4.0).abs() < 1e-9);
        let Parsed::Media(a) = &parsed[2] else { panic!() };
        assert!(a.frames.iter().all(|f| f.keyframe));
        assert_eq!(a.frames[0].pts, 2.0);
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
}
