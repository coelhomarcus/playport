//! Cuts a part of a recording PlayPort made into a file of its own, without
//! encoding it again: the samples are read back from the MP4 and written
//! anew, from the group of pictures the cut starts in.

use std::{
    fs::File,
    io::{BufWriter, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::{Context, Result, bail, ensure};

use super::{AudioFormat, Codec, Packet, Track, VideoFormat, mp4};

/// One sample of a track: where its bytes are and its times in the
/// track's units.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Sample {
    offset: u64,
    size: u32,
    dts: i64,
    pts: i64,
    keyframe: bool,
}

/// What a recording holds, read from its `moov`.
struct Contents {
    video: VideoFormat,
    video_samples: Vec<Sample>,
    /// The sound, with how long after the first picture it starts in its
    /// own units.
    audio: Option<(AudioFormat, Vec<Sample>, i64)>,
}

/// Writes the part of `source` between `from` and `to` seconds into a new
/// file beside it, and returns its path. The cut starts at the last
/// keyframe before `from`, at most a second earlier.
pub fn trim(source: &Path, from: f64, to: f64) -> Result<PathBuf> {
    ensure!(to > from, "the end of the cut comes before its start");
    let mut file = File::open(source).with_context(|| format!("open {}", source.display()))?;
    let moov = top_level_moov(&mut file)?;
    let contents = parse(&moov)?;
    let video_scale = f64::from(contents.video.timescale);
    let start_pts = (from * video_scale) as i64;
    let end_pts = (to * video_scale).ceil() as i64;
    let first = contents
        .video_samples
        .iter()
        .rposition(|sample| sample.keyframe && sample.pts <= start_pts)
        .or_else(|| {
            contents
                .video_samples
                .iter()
                .position(|sample| sample.keyframe)
        })
        .context("the recording has no keyframe")?;
    let video: Vec<_> = contents.video_samples[first..]
        .iter()
        .take_while(|sample| sample.pts < end_pts)
        .copied()
        .collect();
    ensure!(!video.is_empty(), "the cut holds no picture");
    let path = trimmed_path(source);
    let result = (|| {
        let out = File::create(&path).with_context(|| format!("create {}", path.display()))?;
        let audio_format = contents.audio.as_ref().map(|(format, ..)| format.clone());
        let mut writer =
            mp4::Writer::new(BufWriter::new(out), contents.video.clone(), audio_format)?;
        let mut packets: Vec<(f64, Track, Sample)> = video
            .iter()
            .map(|sample| (sample.dts as f64 / video_scale, Track::Video, *sample))
            .collect();
        if let Some((format, samples, delay)) = &contents.audio {
            let rate = f64::from(format.rate);
            let end = to;
            packets.extend(
                samples
                    .iter()
                    .map(|sample| Sample {
                        dts: sample.dts + delay,
                        pts: sample.pts + delay,
                        ..*sample
                    })
                    .filter(|sample| (sample.pts as f64) / rate < end)
                    .map(|sample| (sample.dts as f64 / rate, Track::Audio, sample)),
            );
        }
        // Interleaved by time, as a recording is written. The writer drops
        // sound from before the first picture.
        packets.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut data = Vec::new();
        for (_, track, sample) in packets {
            file.seek(SeekFrom::Start(sample.offset))?;
            data.resize(sample.size as usize, 0);
            file.read_exact(&mut data)
                .context("the recording ends before its samples")?;
            writer.write(&Packet {
                track,
                pts: sample.pts,
                dts: sample.dts,
                keyframe: sample.keyframe,
                data: Arc::from(data.as_slice()),
            })?;
        }
        writer.finish()?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&path);
    }
    result.map(|()| path)
}

/// `name (cut).mp4` beside `source`, numbered when it is taken.
fn trimmed_path(source: &Path) -> PathBuf {
    let folder = source.parent().unwrap_or(Path::new("."));
    let stem = source
        .file_stem()
        .map_or_else(|| "PlayPort".into(), |stem| stem.to_string_lossy());
    let mut path = folder.join(format!("{stem} (cut).mp4"));
    let mut index = 2;
    while path.exists() {
        path = folder.join(format!("{stem} (cut {index}).mp4"));
        index += 1;
    }
    path
}

/// The body of the file's `moov`, read without reading the media.
fn top_level_moov(file: &mut File) -> Result<Vec<u8>> {
    let length = file.metadata()?.len();
    let mut at = 0;
    while at + 8 <= length {
        file.seek(SeekFrom::Start(at))?;
        let mut header = [0; 16];
        file.read_exact(&mut header[..8])?;
        let mut size = u64::from(u32::from_be_bytes(header[..4].try_into()?));
        let mut header_size = 8;
        if size == 1 {
            file.read_exact(&mut header[8..])?;
            size = u64::from_be_bytes(header[8..].try_into()?);
            header_size = 16;
        } else if size == 0 {
            size = length - at;
        }
        ensure!(size >= header_size, "the file is not an MP4");
        if &header[4..8] == b"moov" {
            ensure!(size < 512 << 20, "the MP4 index is too large");
            let mut body = vec![0; (size - header_size) as usize];
            file.read_exact(&mut body)?;
            return Ok(body);
        }
        at += size;
    }
    bail!("the file has no MP4 index")
}

fn u16_at(data: &[u8], at: usize) -> Result<u16> {
    Ok(u16::from_be_bytes(
        data.get(at..at + 2).context("box too short")?.try_into()?,
    ))
}

fn u32_at(data: &[u8], at: usize) -> Result<u32> {
    Ok(u32::from_be_bytes(
        data.get(at..at + 4).context("box too short")?.try_into()?,
    ))
}

fn u64_at(data: &[u8], at: usize) -> Result<u64> {
    Ok(u64::from_be_bytes(
        data.get(at..at + 8).context("box too short")?.try_into()?,
    ))
}

/// The direct children of a box body, with their kinds.
fn children(data: &[u8]) -> Vec<([u8; 4], &[u8])> {
    let mut list = Vec::new();
    let mut at = 0;
    while at + 8 <= data.len() {
        let size = u32::from_be_bytes(data[at..at + 4].try_into().unwrap_or_default()) as usize;
        let (size, header) = if size == 1 && at + 16 <= data.len() {
            (
                u64::from_be_bytes(data[at + 8..at + 16].try_into().unwrap_or_default()) as usize,
                16,
            )
        } else {
            (size, 8)
        };
        if size < header || at + size > data.len() {
            break;
        }
        let kind = data[at + 4..at + 8].try_into().unwrap_or_default();
        list.push((kind, &data[at + header..at + size]));
        at += size;
    }
    list
}

fn parse(moov: &[u8]) -> Result<Contents> {
    let movie_scale = {
        let mvhd = mp4::find_box(moov, &[b"mvhd"]).context("no movie header")?;
        if mvhd[0] == 1 {
            u32_at(mvhd, 20)?
        } else {
            u32_at(mvhd, 12)?
        }
    };
    let mut video = None;
    let mut audio = None;
    for (kind, trak) in children(moov) {
        if &kind != b"trak" {
            continue;
        }
        let handler = mp4::find_box(trak, &[b"mdia", b"hdlr"]).context("no handler")?;
        let handler = handler.get(8..12).context("handler too short")?;
        let mdhd = mp4::find_box(trak, &[b"mdia", b"mdhd"]).context("no media header")?;
        let timescale = if mdhd[0] == 1 {
            u32_at(mdhd, 20)?
        } else {
            u32_at(mdhd, 12)?
        };
        let stbl = mp4::find_box(trak, &[b"mdia", b"minf", b"stbl"]).context("no sample table")?;
        let samples = samples(stbl)?;
        let stsd = mp4::find_box(stbl, &[b"stsd"]).context("no sample description")?;
        let (entry_kind, entry) = children(stsd.get(8..).context("stsd too short")?)
            .into_iter()
            .next()
            .context("no sample entry")?;
        match handler {
            b"vide" => {
                let codec = match &entry_kind {
                    b"avc1" | b"avc3" => Codec::H264,
                    b"hvc1" | b"hev1" => Codec::Hevc,
                    other => bail!("{} video is not supported", String::from_utf8_lossy(other)),
                };
                // The visual sample entry's fields, then its boxes.
                let boxes = children(entry.get(78..).context("video entry too short")?);
                let config = boxes
                    .iter()
                    .find(|(kind, _)| kind == b"avcC" || kind == b"hvcC")
                    .context("no decoder configuration")?
                    .1
                    .to_vec();
                let (color, full_range) = boxes
                    .iter()
                    .find(|(kind, body)| kind == b"colr" && body.starts_with(b"nclx"))
                    .map_or(Ok(((1, 1, 1), false)), |(_, body)| -> Result<_> {
                        Ok((
                            (u16_at(body, 4)?, u16_at(body, 6)?, u16_at(body, 8)?),
                            body.get(10).is_some_and(|flags| flags & 0x80 != 0),
                        ))
                    })?;
                let frame_duration = samples
                    .windows(2)
                    .last()
                    .map_or(timescale / 60, |pair| (pair[1].dts - pair[0].dts) as u32);
                video = Some((
                    VideoFormat {
                        width: u32::from(u16_at(entry, 24)?),
                        height: u32::from(u16_at(entry, 26)?),
                        timescale,
                        frame_duration: frame_duration.max(1),
                        codec,
                        config,
                        color,
                        full_range,
                    },
                    samples,
                ));
            }
            b"soun" if &entry_kind == b"mp4a" => {
                let channels = u16_at(entry, 16)?;
                let rate = u32_at(entry, 24)? >> 16;
                let esds = children(entry.get(28..).context("audio entry too short")?)
                    .into_iter()
                    .find(|(kind, _)| kind == b"esds")
                    .context("no audio configuration")?
                    .1;
                let (config, bitrate) = audio_config(esds.get(4..).context("esds too short")?)?;
                // An edit list delays the sound behind the first picture.
                let delay = mp4::find_box(trak, &[b"edts", b"elst"])
                    .and_then(|elst| {
                        (elst[0] == 1
                            && u32_at(elst, 4).ok()? >= 2
                            && u64_at(elst, 16).ok()? == u64::MAX)
                            .then(|| u64_at(elst, 8).ok())
                            .flatten()
                    })
                    .map_or(0, |movie| {
                        (u128::from(movie) * u128::from(rate) / u128::from(movie_scale.max(1)))
                            as i64
                    });
                let frame_samples = samples
                    .windows(2)
                    .next()
                    .map_or(1024, |pair| (pair[1].dts - pair[0].dts) as u32);
                audio = Some((
                    AudioFormat {
                        rate,
                        channels,
                        config,
                        bitrate,
                        frame_samples,
                    },
                    samples,
                    delay,
                ));
            }
            _ => {}
        }
    }
    let (video, video_samples) = video.context("the file has no video")?;
    ensure!(
        !video_samples.is_empty(),
        "this recording was not finished; it can be cut once it has been saved again"
    );
    Ok(Contents {
        video,
        video_samples,
        audio,
    })
}

/// The AudioSpecificConfig and the average bitrate from an `esds` body.
fn audio_config(mut data: &[u8]) -> Result<(Vec<u8>, u32)> {
    let mut bitrate = 0;
    // Descriptors: ES (3), then DecoderConfig (4), then the specific info
    // (5) inside it.
    loop {
        let (&tag, rest) = data.split_first().context("no audio configuration")?;
        let mut length = 0usize;
        let mut index = 0;
        loop {
            let byte = *rest.get(index).context("descriptor too short")?;
            length = (length << 7) | usize::from(byte & 0x7F);
            index += 1;
            if byte & 0x80 == 0 {
                break;
            }
        }
        let body = rest
            .get(index..index + length)
            .context("descriptor too short")?;
        match tag {
            3 => {
                let flags = *body.get(2).context("descriptor too short")?;
                let mut skip = 3;
                if flags & 0x80 != 0 {
                    skip += 2;
                }
                if flags & 0x40 != 0 {
                    skip += 1 + usize::from(*body.get(skip).context("descriptor too short")?);
                }
                if flags & 0x20 != 0 {
                    skip += 2;
                }
                data = body.get(skip..).context("descriptor too short")?;
            }
            4 => {
                bitrate = u32_at(body, 9)?;
                data = body.get(13..).context("descriptor too short")?;
            }
            5 => return Ok((body.to_vec(), bitrate)),
            _ => bail!("unexpected audio descriptor {tag}"),
        }
    }
}

/// Every sample of a track from its sample table.
fn samples(stbl: &[u8]) -> Result<Vec<Sample>> {
    let boxes = children(stbl);
    let find = |kind: &[u8; 4]| {
        boxes
            .iter()
            .find(|(found, _)| found == kind)
            .map(|(_, body)| *body)
    };
    let stsz = find(b"stsz").context("no sample sizes")?;
    let fixed = u32_at(stsz, 4)?;
    let count = u32_at(stsz, 8)? as usize;
    let sizes: Vec<u32> = if fixed != 0 {
        vec![fixed; count]
    } else {
        (0..count)
            .map(|index| u32_at(stsz, 12 + index * 4))
            .collect::<Result<_>>()?
    };
    let mut times = Vec::with_capacity(count);
    let stts = find(b"stts").context("no sample times")?;
    let mut dts = 0i64;
    for entry in 0..u32_at(stts, 4)? as usize {
        let samples = u32_at(stts, 8 + entry * 8)?;
        let delta = i64::from(u32_at(stts, 12 + entry * 8)?);
        for _ in 0..samples {
            times.push(dts);
            dts += delta;
        }
    }
    ensure!(times.len() >= count, "sample times are missing");
    let mut offsets_in_time = vec![0i64; count];
    if let Some(ctts) = find(b"ctts") {
        let version = ctts[0];
        let mut index = 0;
        for entry in 0..u32_at(ctts, 4)? as usize {
            let samples = u32_at(ctts, 8 + entry * 8)?;
            let raw = u32_at(ctts, 12 + entry * 8)?;
            let offset = if version == 1 {
                i64::from(raw as i32)
            } else {
                i64::from(raw)
            };
            for _ in 0..samples {
                if index < count {
                    offsets_in_time[index] = offset;
                }
                index += 1;
            }
        }
    }
    let keys: Option<Vec<usize>> = find(b"stss")
        .map(|stss| -> Result<_> {
            (0..u32_at(stss, 4)? as usize)
                .map(|index| Ok(u32_at(stss, 8 + index * 4)? as usize - 1))
                .collect()
        })
        .transpose()?;
    let chunks: Vec<u64> = if let Some(co64) = find(b"co64") {
        (0..u32_at(co64, 4)? as usize)
            .map(|index| u64_at(co64, 8 + index * 8))
            .collect::<Result<_>>()?
    } else {
        let stco = find(b"stco").context("no chunk offsets")?;
        (0..u32_at(stco, 4)? as usize)
            .map(|index| u32_at(stco, 8 + index * 4).map(u64::from))
            .collect::<Result<_>>()?
    };
    // Samples per chunk, in runs from a first chunk on.
    let stsc = find(b"stsc").context("no sample chunks")?;
    let runs: Vec<(usize, usize)> = (0..u32_at(stsc, 4)? as usize)
        .map(|entry| {
            Ok((
                u32_at(stsc, 8 + entry * 12)? as usize - 1,
                u32_at(stsc, 12 + entry * 12)? as usize,
            ))
        })
        .collect::<Result<_>>()?;
    let mut list = Vec::with_capacity(count);
    let mut index = 0;
    for (chunk, &offset) in chunks.iter().enumerate() {
        let per_chunk = runs
            .iter()
            .rev()
            .find(|(first, _)| *first <= chunk)
            .map_or(1, |(_, samples)| *samples);
        let mut at = offset;
        for _ in 0..per_chunk {
            if index >= count {
                break;
            }
            list.push(Sample {
                offset: at,
                size: sizes[index],
                dts: times[index],
                pts: times[index] + offsets_in_time[index],
                keyframe: keys
                    .as_ref()
                    .is_none_or(|keys| keys.binary_search(&index).is_ok()),
            });
            at += u64::from(sizes[index]);
            index += 1;
        }
    }
    ensure!(list.len() == count, "the sample table is incomplete");
    Ok(list)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Three seconds of video at 60 fps with a keyframe each second, and
    /// sound starting a little after the first picture.
    fn recording(path: &Path) -> Result<()> {
        let mut sets = mp4::ParameterSets::default();
        mp4::length_prefixed(
            &[0, 0, 0, 1, 0x67, 100, 0, 40, 0, 0, 1, 0x68, 0xEE],
            &mut sets,
            Codec::H264,
        );
        let video = VideoFormat {
            width: 1280,
            height: 720,
            timescale: 90_000,
            frame_duration: 1500,
            codec: Codec::H264,
            config: sets.record(Codec::H264).context("no parameter sets")?,
            color: (1, 1, 1),
            full_range: false,
        };
        let audio = AudioFormat::aac(192_000);
        let mut writer = mp4::Writer::new(BufWriter::new(File::create(path)?), video, Some(audio))?;
        let mut packets = Vec::new();
        for frame in 0..180i64 {
            let time = frame * 1500;
            packets.push((
                time as f64 / 90_000.0,
                Packet {
                    track: Track::Video,
                    pts: time,
                    dts: time,
                    keyframe: frame % 60 == 0,
                    data: Arc::from(vec![frame as u8; 20 + (frame % 7) as usize]),
                },
            ));
        }
        // Sound from 0.1 s on.
        for frame in 0..140i64 {
            let time = 4800 + frame * 1024;
            packets.push((
                time as f64 / 48_000.0,
                Packet {
                    track: Track::Audio,
                    pts: time,
                    dts: time,
                    keyframe: true,
                    data: Arc::from(vec![0xA0 | (frame % 16) as u8; 9]),
                },
            ));
        }
        packets.sort_by(|a, b| a.0.total_cmp(&b.0));
        for (_, packet) in &packets {
            writer.write(packet)?;
        }
        writer.finish()?;
        Ok(())
    }

    #[test]
    fn a_recording_reads_back_as_it_was_written() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("whole.mp4");
        recording(&path)?;
        let mut file = File::open(&path)?;
        let contents = parse(&top_level_moov(&mut file)?)?;
        assert_eq!((contents.video.width, contents.video.height), (1280, 720));
        assert_eq!(contents.video.frame_duration, 1500);
        assert_eq!(contents.video_samples.len(), 180);
        assert_eq!(contents.video_samples[61].dts, 61 * 1500);
        let keys: Vec<_> = contents
            .video_samples
            .iter()
            .enumerate()
            .filter(|(_, sample)| sample.keyframe)
            .map(|(index, _)| index)
            .collect();
        assert_eq!(keys, [0, 60, 120]);
        let sample = contents.video_samples[13];
        file.seek(SeekFrom::Start(sample.offset))?;
        let mut data = vec![0; sample.size as usize];
        file.read_exact(&mut data)?;
        assert_eq!(data, vec![13; 20 + 13 % 7]);
        let (audio, sounds, delay) = contents.audio.context("no sound")?;
        assert_eq!(audio, AudioFormat::aac(192_000));
        assert_eq!(sounds.len(), 140);
        assert_eq!(delay, 4800);
        Ok(())
    }

    #[test]
    fn a_cut_starts_at_the_keyframe_before_it() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("whole.mp4");
        recording(&path)?;
        let cut = trim(&path, 1.5, 2.5)?;
        assert_eq!(cut, dir.path().join("whole (cut).mp4"));
        let mut file = File::open(&cut)?;
        let contents = parse(&top_level_moov(&mut file)?)?;
        // From the keyframe at 1 s to the picture before 2.5 s.
        assert_eq!(contents.video_samples.len(), 90);
        assert!(contents.video_samples[0].keyframe);
        assert_eq!(contents.video_samples[0].dts, 0);
        let first = contents.video_samples[0];
        file.seek(SeekFrom::Start(first.offset))?;
        let mut data = vec![0; first.size as usize];
        file.read_exact(&mut data)?;
        assert_eq!(data, vec![60; 20 + 60 % 7]);
        // The sound from 1 s on, starting with the picture.
        let (_, sounds, delay) = contents.audio.context("no sound")?;
        assert!(delay < 1024, "{delay}");
        let seconds = (sounds.len() as f64 * 1024.0) / 48_000.0;
        assert!((seconds - 1.5).abs() < 0.05, "{seconds}");
        // A second cut takes the next name.
        assert_eq!(trim(&path, 0.0, 1.0)?, dir.path().join("whole (cut 2).mp4"));
        assert!(trim(&path, 2.0, 1.0).is_err());
        Ok(())
    }
}
