//! A small MP4 writer for one H.264 or HEVC track and one optional AAC
//! track.
//!
//! Samples go into a single `mdat` as they arrive. The sample tables stay in
//! memory and `finish` writes the `moov` after the media, then fills in the
//! `mdat` size. Every sample is its own chunk with a 64-bit offset, so audio
//! and video can arrive in any interleaving. Written from ISO/IEC 14496-12
//! and 14496-15.
//!
//! A recording is written so that a crash leaves a file that plays: an
//! opening `moov` declares the tracks as fragmented, and each second of
//! media goes out as a `moof` and an `mdat` of its own. `finish` then turns
//! the file into a plain MP4, which every editor reads: it writes the full
//! `moov` at the end, wraps all the fragments in one `mdat` and retires the
//! opening `moov` as a `free` box. This is the layout OBS calls hybrid MP4.

use std::{
    io::{Seek, SeekFrom, Write},
    sync::Arc,
};

use anyhow::{Context, Result, ensure};

use super::{AudioFormat, Codec, Packet, Track, VideoFormat};

/// The movie's own clock, used for track durations and edit lists.
const MOVIE_TIMESCALE: u32 = 90_000;

struct Sample {
    offset: u64,
    size: u32,
    dts: i64,
    /// Presentation minus decode time.
    cts: i64,
    keyframe: bool,
}

#[derive(Default)]
struct Table {
    samples: Vec<Sample>,
    /// The first sample's time on the session clock, in the track's units.
    base: Option<i64>,
}

pub struct Writer<W: Write + Seek> {
    out: W,
    mdat: u64,
    position: u64,
    video_format: VideoFormat,
    audio_format: Option<AudioFormat>,
    video: Table,
    audio: Table,
    /// Set while the file is written in fragments.
    fragments: Option<Fragments>,
}

/// The fragment being gathered and what `finish` rewrites.
struct Fragments {
    /// Where the opening `moov` box starts.
    opening: u64,
    /// Where its movie and fragment durations are, kept current so that a
    /// file cut off by a crash says how long it is.
    durations: [u64; 2],
    sequence: u32,
    /// The first sample of each track that no fragment holds yet, and the
    /// data of those samples.
    video_from: usize,
    audio_from: usize,
    video_data: Vec<Arc<[u8]>>,
    audio_data: Vec<Arc<[u8]>>,
}

/// One track's samples in a fragment.
struct Run<'a> {
    id: u32,
    decode_time: u64,
    samples: &'a [Sample],
    durations: Vec<u32>,
    /// Where its data starts in the fragment's `mdat`.
    offset: usize,
    video: bool,
}

/// Sample flags: a picture others depend on, and one that is no sync point.
const KEY_SAMPLE: u32 = 0x0200_0000;
const DELTA_SAMPLE: u32 = 0x0101_0000;

impl<W: Write + Seek> Writer<W> {
    /// Writes the file header and opens the media box.
    pub fn new(mut out: W, video: VideoFormat, audio: Option<AudioFormat>) -> Result<Self> {
        let mut head = Vec::new();
        boxed(&mut head, b"ftyp", |b| {
            b.extend_from_slice(b"isom");
            put_u32(b, 0x200);
            for brand in [b"isom", b"iso2", b"avc1", b"mp41"] {
                b.extend_from_slice(brand);
            }
        });
        let mdat = head.len() as u64;
        // A 64-bit `mdat`, its size filled in by `finish`.
        put_u32(&mut head, 1);
        head.extend_from_slice(b"mdat");
        head.extend_from_slice(&[0; 8]);
        out.write_all(&head)?;
        Ok(Self {
            out,
            mdat,
            position: head.len() as u64,
            video_format: video,
            audio_format: audio,
            video: Table::default(),
            audio: Table::default(),
            fragments: None,
        })
    }

    /// Opens a file that plays even if it is never finished: the media is
    /// written in fragments, about one for each group of pictures, and each
    /// is flushed as it is written.
    pub fn crash_safe(mut out: W, video: VideoFormat, audio: Option<AudioFormat>) -> Result<Self> {
        let mut head = Vec::new();
        boxed(&mut head, b"ftyp", |b| {
            b.extend_from_slice(b"isom");
            put_u32(b, 0x200);
            for brand in [b"isom", b"iso2", b"iso6", b"avc1", b"mp41"] {
                b.extend_from_slice(brand);
            }
        });
        let opening = head.len() as u64;
        opening_moov(&mut head, &video, audio.as_ref());
        // The 64-bit durations of `mvhd` and `mehd`, after their dates and
        // time scale, and after nothing.
        let at = |kind: &[u8; 4], skip: u64| {
            head.windows(4)
                .position(|window| window == kind)
                .map(|tag| tag as u64 + 8 + skip)
                .context("opening index")
        };
        let durations = [at(b"mvhd", 20)?, at(b"mehd", 0)?];
        // Room for the header of the `mdat` that `finish` wraps the
        // fragments in.
        boxed(&mut head, b"free", |b| b.extend_from_slice(&[0; 8]));
        out.write_all(&head)?;
        out.flush()?;
        Ok(Self {
            out,
            mdat: head.len() as u64 - 16,
            position: head.len() as u64,
            video_format: video,
            audio_format: audio,
            video: Table::default(),
            audio: Table::default(),
            fragments: Some(Fragments {
                opening,
                durations,
                sequence: 0,
                video_from: 0,
                audio_from: 0,
                video_data: Vec::new(),
                audio_data: Vec::new(),
            }),
        })
    }

    /// Whether the file has a picture yet: it starts on a video keyframe.
    pub fn started(&self) -> bool {
        self.video.base.is_some()
    }

    /// Appends a packet. Video before the first keyframe is skipped, and so
    /// is audio from before the first picture.
    pub fn write(&mut self, packet: &Packet) -> Result<()> {
        match packet.track {
            Track::Video => {
                if self.video.base.is_none() {
                    if !packet.keyframe {
                        return Ok(());
                    }
                    self.video.base = Some(packet.dts);
                }
            }
            Track::Audio => {
                let Some(format) = &self.audio_format else {
                    return Ok(());
                };
                let Some(video) = self.video.base else {
                    return Ok(());
                };
                if self.audio.base.is_none() {
                    // Both clocks count from the same session start.
                    let video_start = i128::from(video) * i128::from(format.rate);
                    let audio_start =
                        i128::from(packet.pts) * i128::from(self.video_format.timescale);
                    if audio_start < video_start {
                        return Ok(());
                    }
                    self.audio.base = Some(packet.dts);
                }
            }
        }
        let size = u32::try_from(packet.data.len()).context("sample too large")?;
        // A fragment ends where the next group of pictures starts.
        if packet.track == Track::Video
            && packet.keyframe
            && self
                .fragments
                .as_ref()
                .is_some_and(|fragments| self.video.samples.len() > fragments.video_from)
        {
            let next = packet.dts - self.video.base.unwrap_or_default();
            self.write_fragment(Some(next))?;
        }
        match &mut self.fragments {
            Some(fragments) => match packet.track {
                Track::Video => fragments.video_data.push(packet.data.clone()),
                Track::Audio => fragments.audio_data.push(packet.data.clone()),
            },
            None => self.out.write_all(&packet.data)?,
        }
        let table = match packet.track {
            Track::Video => &mut self.video,
            Track::Audio => &mut self.audio,
        };
        let base = table.base.unwrap_or_default();
        ensure!(
            table
                .samples
                .last()
                .is_none_or(|last| packet.dts - base > last.dts),
            "decode times must increase"
        );
        // A fragment gives its samples their place once it is written.
        table.samples.push(Sample {
            offset: self.position,
            size,
            dts: packet.dts - base,
            cts: packet.pts - packet.dts,
            keyframe: packet.keyframe,
        });
        if self.fragments.is_none() {
            self.position += u64::from(size);
        }
        Ok(())
    }

    /// Writes the samples gathered since the last fragment as a `moof` and
    /// its `mdat`, and flushes them. `next_video` is the decode time of the
    /// picture that follows, which gives the last one its length.
    fn write_fragment(&mut self, next_video: Option<i64>) -> Result<()> {
        let Some(fragments) = &mut self.fragments else {
            return Ok(());
        };
        let video = &self.video.samples[fragments.video_from..];
        let audio = &self.audio.samples[fragments.audio_from..];
        if video.is_empty() && audio.is_empty() {
            return Ok(());
        }
        let mut runs = Vec::new();
        let mut offset = 0;
        if let Some(first) = video.first() {
            let last = next_video.zip(video.last()).map_or(
                i64::from(self.video_format.frame_duration),
                |(next, last)| next - last.dts,
            );
            runs.push(Run {
                id: 1,
                decode_time: first.dts.max(0) as u64,
                samples: video,
                durations: durations(video, last.clamp(1, i64::from(u32::MAX)) as u32),
                offset,
                video: true,
            });
            offset += video
                .iter()
                .map(|sample| sample.size as usize)
                .sum::<usize>();
        }
        if let (Some(first), Some(format)) = (audio.first(), &self.audio_format) {
            // The sound counts from the first picture, as the plain file's
            // edit list has it start.
            let zero = i128::from(self.video.base.unwrap_or_default()) * i128::from(format.rate)
                / i128::from(self.video_format.timescale.max(1));
            let start = i128::from(self.audio.base.unwrap_or_default() + first.dts) - zero;
            runs.push(Run {
                id: 2,
                decode_time: start.max(0) as u64,
                samples: audio,
                durations: durations(audio, format.frame_samples),
                offset,
                video: false,
            });
            offset += audio
                .iter()
                .map(|sample| sample.size as usize)
                .sum::<usize>();
        }
        fragments.sequence += 1;
        let mut moof = Vec::new();
        let mut patches = Vec::new();
        boxed(&mut moof, b"moof", |b| {
            full_box(b, b"mfhd", 0, 0, |b| put_u32(b, fragments.sequence));
            for run in &runs {
                boxed(b, b"traf", |b| {
                    // Offsets count from the start of this `moof`.
                    full_box(b, b"tfhd", 0, 0x02_0000, |b| put_u32(b, run.id));
                    full_box(b, b"tfdt", 1, 0, |b| put_u64(b, run.decode_time));
                    // Data offset, then each sample's duration and size; a
                    // picture also has its flags and composition offset.
                    let flags = 0x1 | 0x100 | 0x200 | if run.video { 0x400 | 0x800 } else { 0 };
                    full_box(b, b"trun", 1, flags, |b| {
                        put_u32(b, run.samples.len() as u32);
                        patches.push((b.len(), run.offset));
                        put_u32(b, 0);
                        for (sample, duration) in run.samples.iter().zip(&run.durations) {
                            put_u32(b, *duration);
                            put_u32(b, sample.size);
                            if run.video {
                                put_u32(
                                    b,
                                    if sample.keyframe {
                                        KEY_SAMPLE
                                    } else {
                                        DELTA_SAMPLE
                                    },
                                );
                                put_u32(b, sample.cts as i32 as u32);
                            }
                        }
                    });
                });
            }
        });
        // Where the pictures written so far end, for the opening index.
        let video_end = runs
            .first()
            .filter(|run| run.video)
            .map(|run| run.decode_time + run.durations.iter().map(|&d| u64::from(d)).sum::<u64>());
        drop(runs);
        let data = moof.len() + 8;
        for (at, offset) in patches {
            moof[at..at + 4].copy_from_slice(&((data + offset) as u32).to_be_bytes());
        }
        put_u32(
            &mut moof,
            u32::try_from(offset + 8).context("fragment too large")?,
        );
        moof.extend_from_slice(b"mdat");
        self.out.write_all(&moof)?;
        let mut position = self.position + moof.len() as u64;
        let tables = [
            (
                &mut self.video.samples,
                fragments.video_from,
                &fragments.video_data,
            ),
            (
                &mut self.audio.samples,
                fragments.audio_from,
                &fragments.audio_data,
            ),
        ];
        for (samples, from, data) in tables {
            for (sample, bytes) in samples[from..].iter_mut().zip(data) {
                self.out.write_all(bytes)?;
                sample.offset = position;
                position += u64::from(sample.size);
            }
        }
        self.position = position;
        // The opening index says how long the fragments are so far.
        if let Some(end) = video_end {
            let movie = rescale(end, self.video_format.timescale).to_be_bytes();
            for at in fragments.durations {
                self.out.seek(SeekFrom::Start(at))?;
                self.out.write_all(&movie)?;
            }
            self.out.seek(SeekFrom::Start(position))?;
        }
        fragments.video_from = self.video.samples.len();
        fragments.audio_from = self.audio.samples.len();
        fragments.video_data.clear();
        fragments.audio_data.clear();
        // What reached the system survives a crash of PlayPort.
        self.out.flush()?;
        Ok(())
    }

    /// The length of the video written so far.
    #[cfg(test)]
    pub fn duration(&self) -> std::time::Duration {
        let ticks = self.video.samples.last().map_or(0, |last| {
            last.dts + i64::from(self.video_format.frame_duration)
        });
        std::time::Duration::from_secs_f64(
            ticks as f64 / f64::from(self.video_format.timescale.max(1)),
        )
    }

    /// Writes the index and closes the media box. Returns the output.
    pub fn finish(mut self) -> Result<W> {
        ensure!(!self.video.samples.is_empty(), "no video was written");
        self.write_fragment(None)?;
        let mdat_size = self.position - self.mdat;
        let mut moov = Vec::new();
        self.write_moov(&mut moov);
        self.out.write_all(&moov)?;
        if let Some(fragments) = &self.fragments {
            // The index is safe on disk before the fragments are hidden:
            // one `mdat` takes them all in, and the opening `moov` goes.
            self.out.flush()?;
            self.out.seek(SeekFrom::Start(self.mdat))?;
            self.out.write_all(&1u32.to_be_bytes())?;
            self.out.write_all(b"mdat")?;
            self.out.write_all(&mdat_size.to_be_bytes())?;
            self.out.seek(SeekFrom::Start(fragments.opening + 4))?;
            self.out.write_all(b"free")?;
        } else {
            self.out.seek(SeekFrom::Start(self.mdat + 8))?;
            self.out.write_all(&mdat_size.to_be_bytes())?;
        }
        self.out.seek(SeekFrom::End(0))?;
        self.out.flush()?;
        Ok(self.out)
    }

    fn write_moov(&self, out: &mut Vec<u8>) {
        let video = &self.video_format;
        let video_duration = durations(&self.video.samples, video.frame_duration);
        let video_movie = rescale(total_of(&video_duration), video.timescale);
        // Audio starts this long after the first picture.
        let audio = self.audio_format.as_ref().filter(|_| {
            !self.audio.samples.is_empty() && self.audio.base.is_some() && self.video.base.is_some()
        });
        let audio_track = audio.map(|format| {
            let lengths = durations(&self.audio.samples, format.frame_samples);
            let start = i128::from(self.audio.base.unwrap_or_default())
                * i128::from(MOVIE_TIMESCALE)
                / i128::from(format.rate)
                - i128::from(self.video.base.unwrap_or_default()) * i128::from(MOVIE_TIMESCALE)
                    / i128::from(video.timescale);
            (format, lengths, start.max(0) as u64)
        });
        let total = audio_track
            .as_ref()
            .map_or(video_movie, |(format, lengths, delay)| {
                video_movie.max(delay + rescale(total_of(lengths), format.rate))
            });
        boxed(out, b"moov", |b| {
            full_box(b, b"mvhd", 1, 0, |b| {
                put_u64(b, 0);
                put_u64(b, 0);
                put_u32(b, MOVIE_TIMESCALE);
                put_u64(b, total);
                put_u32(b, 0x0001_0000);
                put_u16(b, 0x0100);
                b.extend_from_slice(&[0; 10]);
                matrix(b);
                b.extend_from_slice(&[0; 24]);
                put_u32(b, if audio_track.is_some() { 3 } else { 2 });
            });
            let video_table = &self.video.samples;
            trak(
                b,
                &TrackBox {
                    id: 1,
                    handler: b"vide",
                    timescale: video.timescale,
                    durations: &video_duration,
                    delay: 0,
                    samples: video_table,
                    size: Some((video.width, video.height)),
                    entry: &|b| avc1(b, video),
                    sync: true,
                },
            );
            if let Some((format, lengths, delay)) = &audio_track {
                trak(
                    b,
                    &TrackBox {
                        id: 2,
                        handler: b"soun",
                        timescale: format.rate,
                        durations: lengths,
                        delay: *delay,
                        samples: &self.audio.samples,
                        size: None,
                        entry: &|b| mp4a(b, format),
                        sync: false,
                    },
                );
            }
        });
    }
}

/// The `moov` a fragmented file opens with: the tracks without samples,
/// and `mvex` saying the samples come in fragments.
fn opening_moov(out: &mut Vec<u8>, video: &VideoFormat, audio: Option<&AudioFormat>) {
    boxed(out, b"moov", |b| {
        full_box(b, b"mvhd", 1, 0, |b| {
            put_u64(b, 0);
            put_u64(b, 0);
            put_u32(b, MOVIE_TIMESCALE);
            put_u64(b, 0);
            put_u32(b, 0x0001_0000);
            put_u16(b, 0x0100);
            b.extend_from_slice(&[0; 10]);
            matrix(b);
            b.extend_from_slice(&[0; 24]);
            put_u32(b, if audio.is_some() { 3 } else { 2 });
        });
        trak(
            b,
            &TrackBox {
                id: 1,
                handler: b"vide",
                timescale: video.timescale,
                durations: &[],
                delay: 0,
                samples: &[],
                size: Some((video.width, video.height)),
                entry: &|b| avc1(b, video),
                sync: true,
            },
        );
        if let Some(format) = audio {
            trak(
                b,
                &TrackBox {
                    id: 2,
                    handler: b"soun",
                    timescale: format.rate,
                    durations: &[],
                    delay: 0,
                    samples: &[],
                    size: None,
                    entry: &|b| mp4a(b, format),
                    sync: false,
                },
            );
        }
        boxed(b, b"mvex", |b| {
            // The length of all fragments, kept current as they are written.
            full_box(b, b"mehd", 1, 0, |b| put_u64(b, 0));
            let tracks = [
                Some((1, video.frame_duration, DELTA_SAMPLE)),
                audio.map(|format| (2, format.frame_samples, KEY_SAMPLE)),
            ];
            for (id, duration, flags) in tracks.into_iter().flatten() {
                full_box(b, b"trex", 0, 0, |b| {
                    put_u32(b, id);
                    put_u32(b, 1);
                    put_u32(b, duration);
                    put_u32(b, 0);
                    put_u32(b, flags);
                });
            }
        });
    });
}

struct TrackBox<'a> {
    id: u32,
    handler: &'a [u8; 4],
    timescale: u32,
    durations: &'a [u32],
    /// An empty edit before the media, in the movie's units.
    delay: u64,
    samples: &'a [Sample],
    size: Option<(u32, u32)>,
    entry: &'a dyn Fn(&mut Vec<u8>),
    /// Whether to list the keyframes; audio samples are all sync samples.
    sync: bool,
}

fn trak(out: &mut Vec<u8>, track: &TrackBox<'_>) {
    let media = total_of(track.durations);
    let media_movie = rescale(media, track.timescale);
    boxed(out, b"trak", |b| {
        full_box(b, b"tkhd", 1, 3, |b| {
            put_u64(b, 0);
            put_u64(b, 0);
            put_u32(b, track.id);
            put_u32(b, 0);
            put_u64(b, track.delay + media_movie);
            b.extend_from_slice(&[0; 8]);
            put_u16(b, 0);
            put_u16(b, 0);
            put_u16(b, if track.size.is_none() { 0x0100 } else { 0 });
            put_u16(b, 0);
            matrix(b);
            let (width, height) = track.size.unwrap_or_default();
            put_u32(b, width << 16);
            put_u32(b, height << 16);
        });
        if track.delay > 0 {
            boxed(b, b"edts", |b| {
                full_box(b, b"elst", 1, 0, |b| {
                    put_u32(b, 2);
                    put_u64(b, track.delay);
                    put_u64(b, u64::MAX);
                    put_u32(b, 0x0001_0000);
                    put_u64(b, media_movie);
                    put_u64(b, 0);
                    put_u32(b, 0x0001_0000);
                });
            });
        }
        boxed(b, b"mdia", |b| {
            full_box(b, b"mdhd", 1, 0, |b| {
                put_u64(b, 0);
                put_u64(b, 0);
                put_u32(b, track.timescale);
                put_u64(b, media);
                // "und"
                put_u16(b, 0x55C4);
                put_u16(b, 0);
            });
            full_box(b, b"hdlr", 0, 0, |b| {
                put_u32(b, 0);
                b.extend_from_slice(track.handler);
                b.extend_from_slice(&[0; 12]);
                b.extend_from_slice(if track.size.is_some() {
                    b"PlayPort video\0"
                } else {
                    b"PlayPort audio\0"
                });
            });
            boxed(b, b"minf", |b| {
                if track.size.is_some() {
                    full_box(b, b"vmhd", 0, 1, |b| b.extend_from_slice(&[0; 8]));
                } else {
                    full_box(b, b"smhd", 0, 0, |b| put_u32(b, 0));
                }
                boxed(b, b"dinf", |b| {
                    full_box(b, b"dref", 0, 0, |b| {
                        put_u32(b, 1);
                        full_box(b, b"url ", 0, 1, |_| {});
                    });
                });
                stbl(b, track);
            });
        });
    });
}

fn stbl(out: &mut Vec<u8>, track: &TrackBox<'_>) {
    boxed(out, b"stbl", |b| {
        full_box(b, b"stsd", 0, 0, |b| {
            put_u32(b, 1);
            (track.entry)(b);
        });
        full_box(b, b"stts", 0, 0, |b| {
            let runs = runs(track.durations.iter().copied());
            put_u32(b, runs.len() as u32);
            for (count, duration) in runs {
                put_u32(b, count);
                put_u32(b, duration);
            }
        });
        if track.samples.iter().any(|sample| sample.cts != 0) {
            full_box(b, b"ctts", 1, 0, |b| {
                let runs = runs(track.samples.iter().map(|sample| sample.cts as i32 as u32));
                put_u32(b, runs.len() as u32);
                for (count, offset) in runs {
                    put_u32(b, count);
                    put_u32(b, offset);
                }
            });
        }
        // A track without samples yet has them in fragments, which carry
        // their own sync flags.
        if track.sync && !track.samples.is_empty() {
            full_box(b, b"stss", 0, 0, |b| {
                let keys: Vec<u32> = track
                    .samples
                    .iter()
                    .enumerate()
                    .filter(|(_, sample)| sample.keyframe)
                    .map(|(index, _)| index as u32 + 1)
                    .collect();
                put_u32(b, keys.len() as u32);
                for key in keys {
                    put_u32(b, key);
                }
            });
        }
        full_box(b, b"stsc", 0, 0, |b| {
            if track.samples.is_empty() {
                put_u32(b, 0);
            } else {
                put_u32(b, 1);
                put_u32(b, 1);
                put_u32(b, 1);
                put_u32(b, 1);
            }
        });
        full_box(b, b"stsz", 0, 0, |b| {
            put_u32(b, 0);
            put_u32(b, track.samples.len() as u32);
            for sample in track.samples {
                put_u32(b, sample.size);
            }
        });
        full_box(b, b"co64", 0, 0, |b| {
            put_u32(b, track.samples.len() as u32);
            for sample in track.samples {
                put_u64(b, sample.offset);
            }
        });
    });
}

/// The video sample entry: `avc1` with `avcC`, or `hvc1` with `hvcC`. The
/// parameter sets are only in the record, as both entries require.
fn avc1(out: &mut Vec<u8>, format: &VideoFormat) {
    let (entry, record, label): (&[u8; 4], &[u8; 4], &[u8]) = match format.codec {
        Codec::H264 => (b"avc1", b"avcC", b"PlayPort H.264"),
        Codec::Hevc => (b"hvc1", b"hvcC", b"PlayPort HEVC"),
    };
    boxed(out, entry, |b| {
        b.extend_from_slice(&[0; 6]);
        put_u16(b, 1);
        b.extend_from_slice(&[0; 16]);
        put_u16(b, format.width as u16);
        put_u16(b, format.height as u16);
        put_u32(b, 0x0048_0000);
        put_u32(b, 0x0048_0000);
        put_u32(b, 0);
        put_u16(b, 1);
        let mut name = [0u8; 32];
        name[0] = label.len() as u8;
        name[1..=label.len()].copy_from_slice(label);
        b.extend_from_slice(&name);
        put_u16(b, 0x0018);
        put_u16(b, 0xFFFF);
        boxed(b, record, |b| b.extend_from_slice(&format.config));
        boxed(b, b"colr", |b| {
            b.extend_from_slice(b"nclx");
            let (primaries, transfer, matrix) = format.color;
            put_u16(b, primaries);
            put_u16(b, transfer);
            put_u16(b, matrix);
            b.push(if format.full_range { 0x80 } else { 0 });
        });
    });
}

fn mp4a(out: &mut Vec<u8>, format: &AudioFormat) {
    boxed(out, b"mp4a", |b| {
        b.extend_from_slice(&[0; 6]);
        put_u16(b, 1);
        b.extend_from_slice(&[0; 8]);
        put_u16(b, format.channels);
        put_u16(b, 16);
        put_u16(b, 0);
        put_u16(b, 0);
        put_u32(b, format.rate << 16);
        full_box(b, b"esds", 0, 0, |b| {
            let mut config = Vec::new();
            config.push(0x40);
            config.push(0x15);
            config.extend_from_slice(&[0, 0x18, 0]);
            put_u32(&mut config, format.bitrate);
            put_u32(&mut config, format.bitrate);
            descriptor(&mut config, 5, &format.config);
            let mut es = Vec::new();
            put_u16(&mut es, 0);
            es.push(0);
            descriptor(&mut es, 4, &config);
            descriptor(&mut es, 6, &[2]);
            descriptor(b, 3, &es);
        });
    });
}

/// An MPEG-4 descriptor with its length in the four-byte form.
fn descriptor(out: &mut Vec<u8>, tag: u8, body: &[u8]) {
    out.push(tag);
    let length = body.len() as u32;
    out.extend_from_slice(&[
        0x80 | (length >> 21) as u8 & 0x7F,
        0x80 | (length >> 14) as u8 & 0x7F,
        0x80 | (length >> 7) as u8 & 0x7F,
        length as u8 & 0x7F,
    ]);
    out.extend_from_slice(body);
}

/// Each sample's duration: the gap to the next one, and `last` for the end.
fn durations(samples: &[Sample], last: u32) -> Vec<u32> {
    let mut durations: Vec<u32> = samples
        .windows(2)
        .map(|pair| (pair[1].dts - pair[0].dts).clamp(1, i64::from(u32::MAX)) as u32)
        .collect();
    if !samples.is_empty() {
        durations.push(last.max(1));
    }
    durations
}

/// Run-length pairs of (count, value).
fn runs(values: impl Iterator<Item = u32>) -> Vec<(u32, u32)> {
    let mut runs: Vec<(u32, u32)> = Vec::new();
    for value in values {
        match runs.last_mut() {
            Some((count, last)) if *last == value => *count += 1,
            _ => runs.push((1, value)),
        }
    }
    runs
}

fn total_of(durations: &[u32]) -> u64 {
    durations.iter().map(|&duration| u64::from(duration)).sum()
}

/// A track's time in the movie's units.
fn rescale(value: u64, timescale: u32) -> u64 {
    (u128::from(value) * u128::from(MOVIE_TIMESCALE) / u128::from(timescale.max(1))) as u64
}

fn matrix(out: &mut Vec<u8>) {
    for value in [0x0001_0000, 0, 0, 0, 0x0001_0000, 0, 0, 0, 0x4000_0000u32] {
        put_u32(out, value);
    }
}

fn boxed(out: &mut Vec<u8>, kind: &[u8; 4], body: impl FnOnce(&mut Vec<u8>)) {
    let start = out.len();
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(kind);
    body(out);
    let size = (out.len() - start) as u32;
    out[start..start + 4].copy_from_slice(&size.to_be_bytes());
}

fn full_box(
    out: &mut Vec<u8>,
    kind: &[u8; 4],
    version: u8,
    flags: u32,
    body: impl FnOnce(&mut Vec<u8>),
) {
    boxed(out, kind, |b| {
        put_u32(b, (u32::from(version) << 24) | (flags & 0x00FF_FFFF));
        body(b);
    });
}

fn put_u16(out: &mut Vec<u8>, value: u16) {
    out.extend_from_slice(&value.to_be_bytes());
}

fn put_u32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_be_bytes());
}

fn put_u64(out: &mut Vec<u8>, value: u64) {
    out.extend_from_slice(&value.to_be_bytes());
}

/// The NAL units of an Annex B stream, without their start codes.
pub fn nal_units(data: &[u8]) -> impl Iterator<Item = &[u8]> {
    let mut starts = Vec::new();
    let mut index = 0;
    while index + 3 <= data.len() {
        if data[index] == 0 && data[index + 1] == 0 && data[index + 2] == 1 {
            starts.push(index + 3);
            index += 3;
        } else {
            index += 1;
        }
    }
    let ends: Vec<usize> = starts
        .iter()
        .skip(1)
        .map(|&start| {
            // Trailing zeros belong to the next start code.
            let mut end = start - 3;
            while end > 0 && data[end - 1] == 0 {
                end -= 1;
            }
            end
        })
        .chain(std::iter::once(data.len()))
        .collect();
    starts
        .into_iter()
        .zip(ends)
        .map(move |(start, end)| &data[start..end.max(start)])
        .filter(|nal| !nal.is_empty())
}

/// The parameter sets seen in the stream; HEVC has a video parameter set
/// too.
#[derive(Clone, Default)]
pub struct ParameterSets {
    pub vps: Option<Vec<u8>>,
    pub sps: Option<Vec<u8>>,
    pub pps: Option<Vec<u8>>,
}

impl ParameterSets {
    /// The decoder configuration record, once every set was seen.
    pub fn record(&self, codec: Codec) -> Option<Vec<u8>> {
        match codec {
            Codec::H264 => self.avcc(),
            Codec::Hevc => self.hvcc(),
        }
    }

    /// The `hvcC` record (ISO/IEC 14496-15, 8.3.3). The profile, tier and
    /// level are copied from the sequence parameter set; the encoder takes
    /// 8-bit 4:2:0 pictures.
    fn hvcc(&self) -> Option<Vec<u8>> {
        let (vps, sps, pps) = (self.vps.as_ref()?, self.sps.as_ref()?, self.pps.as_ref()?);
        // After the two-byte NAL header: the VPS id, the sub-layers and
        // their nesting, then twelve bytes of profile, tier and level.
        let rbsp = unescape(sps.get(2..)?);
        let layers = rbsp.first()?;
        let profile = rbsp.get(1..13)?;
        let sub_layers = (layers >> 1) & 0x07;
        let nested = layers & 1;
        let mut record = vec![1];
        record.extend_from_slice(profile);
        // No spatial segmentation or parallelism; 4:2:0; 8 bits.
        record.extend_from_slice(&[0xF0, 0x00, 0xFC, 0xFD, 0xF8, 0xF8]);
        put_u16(&mut record, 0);
        record.push(((sub_layers + 1) << 3) | (nested << 2) | 3);
        record.push(3);
        for (kind, nal) in [(32u8, vps), (33, sps), (34, pps)] {
            record.push(0x80 | kind);
            put_u16(&mut record, 1);
            put_u16(&mut record, nal.len() as u16);
            record.extend_from_slice(nal);
        }
        Some(record)
    }

    /// The `avcC` record.
    fn avcc(&self) -> Option<Vec<u8>> {
        let (sps, pps) = (self.sps.as_ref()?, self.pps.as_ref()?);
        if sps.len() < 4 {
            return None;
        }
        let mut record = vec![1, sps[1], sps[2], sps[3], 0xFF, 0xE1];
        put_u16(&mut record, sps.len() as u16);
        record.extend_from_slice(sps);
        record.push(1);
        put_u16(&mut record, pps.len() as u16);
        record.extend_from_slice(pps);
        if matches!(sps[1], 100 | 110 | 122 | 144) {
            // 4:2:0, 8-bit, no extensions.
            record.extend_from_slice(&[0xFD, 0xF8, 0xF8, 0]);
        }
        Some(record)
    }
}

/// A NAL unit's payload without its emulation prevention bytes: each 3
/// that follows two zeros.
fn unescape(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len());
    let mut zeros = 0;
    for &byte in data {
        if zeros >= 2 && byte == 3 {
            zeros = 0;
            continue;
        }
        zeros = if byte == 0 { zeros + 1 } else { 0 };
        out.push(byte);
    }
    out
}

/// What a NAL unit is, for one codec.
enum Unit {
    Vps,
    Sps,
    Pps,
    Delimiter,
    /// A slice of a picture that starts a group: IDR, or in HEVC any
    /// random access point.
    Key,
    Other,
}

fn unit(nal: &[u8], codec: Codec) -> Unit {
    match codec {
        Codec::H264 => match nal[0] & 0x1F {
            7 => Unit::Sps,
            8 => Unit::Pps,
            9 => Unit::Delimiter,
            5 => Unit::Key,
            _ => Unit::Other,
        },
        Codec::Hevc => match (nal[0] >> 1) & 0x3F {
            32 => Unit::Vps,
            33 => Unit::Sps,
            34 => Unit::Pps,
            35 => Unit::Delimiter,
            16..=21 => Unit::Key,
            _ => Unit::Other,
        },
    }
}

/// Converts an Annex B access unit into length-prefixed NAL units, keeping
/// the parameter sets aside. Returns the sample and whether it starts a
/// group of pictures.
pub fn length_prefixed(data: &[u8], sets: &mut ParameterSets, codec: Codec) -> (Vec<u8>, bool) {
    let mut sample = Vec::with_capacity(data.len() + 16);
    let mut keyframe = false;
    for nal in nal_units(data) {
        // HEVC's NAL header is two bytes.
        if codec == Codec::Hevc && nal.len() < 2 {
            continue;
        }
        match unit(nal, codec) {
            Unit::Vps => sets.vps = Some(nal.to_vec()),
            Unit::Sps => sets.sps = Some(nal.to_vec()),
            Unit::Pps => sets.pps = Some(nal.to_vec()),
            // Access unit delimiters are not used in MP4.
            Unit::Delimiter => {}
            kind => {
                keyframe |= matches!(kind, Unit::Key);
                sample.extend_from_slice(&(nal.len() as u32).to_be_bytes());
                sample.extend_from_slice(nal);
            }
        }
    }
    (sample, keyframe)
}

/// The body of the first box along `path`, for reading a file back.
pub(crate) fn find_box<'a>(data: &'a [u8], path: &[&[u8; 4]]) -> Option<&'a [u8]> {
    let (first, rest) = path.split_first()?;
    let mut index = 0;
    while index + 8 <= data.len() {
        let mut size = u32::from_be_bytes(data[index..index + 4].try_into().ok()?) as usize;
        let kind = &data[index + 4..index + 8];
        let mut header = 8;
        if size == 1 {
            size = u64::from_be_bytes(data[index + 8..index + 16].try_into().ok()?) as usize;
            header = 16;
        }
        if size < header || index + size > data.len() {
            return None;
        }
        if kind == *first {
            let body = &data[index + header..index + size];
            if rest.is_empty() {
                return Some(body);
            }
            // Full boxes and sample entries with children.
            let skip = match *first {
                b"stsd" => 8,
                b"dref" => 8,
                _ => 0,
            };
            return find_box(&body[skip.min(body.len())..], rest);
        }
        index += size;
    }
    None
}

#[cfg(test)]
mod tests {
    use std::{io::Cursor, sync::Arc};

    use super::*;

    fn video_format() -> VideoFormat {
        let mut sets = ParameterSets::default();
        length_prefixed(
            &[0, 0, 0, 1, 0x67, 100, 0, 40, 0, 0, 1, 0x68, 0xEE],
            &mut sets,
            Codec::H264,
        );
        VideoFormat {
            width: 1280,
            height: 720,
            timescale: 90_000,
            frame_duration: 1500,
            codec: Codec::H264,
            config: sets.record(Codec::H264).unwrap(),
            color: (1, 1, 1),
            full_range: false,
        }
    }

    fn audio_format() -> AudioFormat {
        AudioFormat::aac(128_000)
    }

    fn packet(track: Track, time: i64, keyframe: bool) -> Packet {
        Packet {
            track,
            pts: time,
            dts: time,
            keyframe,
            data: Arc::from(&[1u8, 2, 3][..]),
        }
    }

    #[test]
    fn splits_annex_b_with_both_start_codes() {
        let data = [
            0, 0, 0, 1, 9, 0x10, 0, 0, 1, 0x65, 1, 2, 0, 0, 0, 1, 0x41, 7,
        ];
        let units: Vec<_> = nal_units(&data).collect();
        assert_eq!(units, [&[9, 0x10][..], &[0x65, 1, 2], &[0x41, 7]]);
    }

    #[test]
    fn avcc_keeps_parameter_sets_aside_and_flags_idr() {
        let mut sets = ParameterSets::default();
        let data = [
            0, 0, 0, 1, 0x67, 100, 0, 40, 0, 0, 1, 0x68, 0xEE, 0, 0, 1, 0x65, 0xAA,
        ];
        let (sample, keyframe) = length_prefixed(&data, &mut sets, Codec::H264);
        assert!(keyframe);
        assert_eq!(sample, [0, 0, 0, 2, 0x65, 0xAA]);
        let record = sets.record(Codec::H264).unwrap();
        assert_eq!(&record[..6], &[1, 100, 0, 40, 0xFF, 0xE1]);
        assert_eq!(&record[record.len() - 4..], &[0xFD, 0xF8, 0xF8, 0]);
        let (_, keyframe) = length_prefixed(&[0, 0, 1, 0x41, 1], &mut sets, Codec::H264);
        assert!(!keyframe);
    }

    #[test]
    fn hvcc_copies_the_profile_from_the_escaped_sps() {
        let mut sets = ParameterSets::default();
        // VPS, then an SPS whose constraint flags carry emulation
        // prevention bytes, a PPS, an IDR slice and a trailing slice.
        let sps = [
            0x42, 0x01, 0x01, 0x01, 0x60, 0, 0, 0, 0x90, 0, 0, 3, 0, 0, 3, 0, 0x5D, 0xA0,
        ];
        let mut stream = vec![0, 0, 0, 1, 0x40, 0x01, 0x0C];
        stream.extend_from_slice(&[0, 0, 0, 1]);
        stream.extend_from_slice(&sps);
        stream.extend_from_slice(&[0, 0, 0, 1, 0x44, 0x01, 0xC1]);
        stream.extend_from_slice(&[0, 0, 0, 1, 0x46, 0x01, 0x50]);
        stream.extend_from_slice(&[0, 0, 0, 1, 0x26, 0x01, 0xAF]);
        let (sample, keyframe) = length_prefixed(&stream, &mut sets, Codec::Hevc);
        assert!(keyframe);
        // Only the slice is left, the delimiter gone.
        assert_eq!(sample, [0, 0, 0, 3, 0x26, 0x01, 0xAF]);
        let record = sets.record(Codec::Hevc).unwrap();
        assert_eq!(
            &record[..23],
            &[
                1, 0x01, 0x60, 0, 0, 0, 0x90, 0, 0, 0, 0, 0, 0x5D, 0xF0, 0, 0xFC, 0xFD, 0xF8, 0xF8,
                0, 0, 0x0F, 3
            ]
        );
        assert_eq!(&record[23..28], &[0xA0, 0, 1, 0, 3]);
        let (_, keyframe) = length_prefixed(&[0, 0, 1, 0x02, 0x01, 0xD0], &mut sets, Codec::Hevc);
        assert!(!keyframe);
        assert!(ParameterSets::default().record(Codec::Hevc).is_none());
    }

    #[test]
    fn starts_on_a_keyframe_and_delays_late_audio() -> Result<()> {
        let mut writer = Writer::new(
            Cursor::new(Vec::new()),
            video_format(),
            Some(audio_format()),
        )?;
        // Audio before any picture, then a picture before the keyframe.
        writer.write(&packet(Track::Audio, 0, true))?;
        writer.write(&packet(Track::Video, 1500, false))?;
        assert!(!writer.started());
        writer.write(&packet(Track::Video, 3000, true))?;
        // 3000/90000 s is 1600 audio frames: this packet starts before it.
        writer.write(&packet(Track::Audio, 1024, true))?;
        writer.write(&packet(Track::Audio, 2048, true))?;
        writer.write(&packet(Track::Video, 4500, false))?;
        writer.write(&packet(Track::Audio, 3072, true))?;
        writer.write(&packet(Track::Video, 6000, true))?;
        assert!(writer.duration().as_secs_f64() > 0.049);
        let file = writer.finish()?.into_inner();

        let mdat = find_box(&file, &[b"mdat"]).unwrap();
        assert_eq!(mdat.len(), 5 * 3);
        let video = find_box(&file, &[b"moov", b"trak"]).unwrap();
        let stss = find_box(video, &[b"mdia", b"minf", b"stbl", b"stss"]).unwrap();
        assert_eq!(stss, [0, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0, 1, 0, 0, 0, 3]);
        let stts = find_box(video, &[b"mdia", b"minf", b"stbl", b"stts"]).unwrap();
        assert_eq!(stts, [0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 3, 0, 0, 5, 220]);
        let avcc = find_box(video, &[b"mdia", b"minf", b"stbl", b"stsd", b"avc1"]).unwrap();
        assert!(avcc.windows(4).any(|w| w == b"avcC"));

        // The second track is the audio, delayed by (2048 / 48000 - 3000 /
        // 90000) s in the movie's units.
        let moov = find_box(&file, &[b"moov"]).unwrap();
        let traks: Vec<_> = children(moov)
            .into_iter()
            .filter(|(kind, _)| kind == b"trak")
            .collect();
        assert_eq!(traks.len(), 2);
        let audio = traks[1].1;
        let elst = find_box(audio, &[b"edts", b"elst"]).unwrap();
        let delay = u64::from_be_bytes(elst[8..16].try_into().unwrap());
        assert_eq!(delay, 2048 * 90_000 / 48_000 - 3000);
        let stsz = find_box(audio, &[b"mdia", b"minf", b"stbl", b"stsz"]).unwrap();
        assert_eq!(&stsz[8..12], &[0, 0, 0, 2]);
        Ok(())
    }

    fn children(data: &[u8]) -> Vec<([u8; 4], &[u8])> {
        let mut boxes = Vec::new();
        let mut index = 0;
        while index + 8 <= data.len() {
            let mut size = u32::from_be_bytes(data[index..index + 4].try_into().unwrap()) as usize;
            let kind = data[index + 4..index + 8].try_into().unwrap();
            let mut header = 8;
            if size == 1 {
                size = u64::from_be_bytes(data[index + 8..index + 16].try_into().unwrap()) as usize;
                header = 16;
            }
            boxes.push((kind, &data[index + header..index + size]));
            index += size;
        }
        boxes
    }

    /// Two seconds of pictures with a keyframe each second, and sound.
    fn two_seconds(writer: &mut Writer<Cursor<Vec<u8>>>) -> Result<()> {
        for frame in 0..120i64 {
            writer.write(&packet(Track::Video, 3000 + frame * 1500, frame % 60 == 0))?;
            // 800 audio frames a picture: 1024-frame packets, a little late.
            if frame % 4 == 3 {
                writer.write(&packet(Track::Audio, 2048 + (frame / 4) * 1024, true))?;
            }
        }
        Ok(())
    }

    #[test]
    fn a_recording_is_fragments_until_it_is_finished() -> Result<()> {
        let mut writer = Writer::crash_safe(
            Cursor::new(Vec::new()),
            video_format(),
            Some(audio_format()),
        )?;
        two_seconds(&mut writer)?;
        // A crash now leaves the first second: the opening index and one
        // fragment, which ended when the second keyframe arrived.
        let crashed = writer.out.get_ref().clone();
        let kinds: Vec<_> = children(&crashed)
            .into_iter()
            .map(|(kind, _)| kind)
            .collect();
        assert_eq!(kinds, [*b"ftyp", *b"moov", *b"free", *b"moof", *b"mdat"]);
        let moov = find_box(&crashed, &[b"moov"]).unwrap();
        assert!(find_box(moov, &[b"mvex", b"trex"]).is_some());
        let moof = find_box(&crashed, &[b"moof"]).unwrap();
        let trafs: Vec<_> = children(moof)
            .into_iter()
            .filter(|(kind, _)| kind == b"traf")
            .collect();
        assert_eq!(trafs.len(), 2);
        let trun = find_box(trafs[0].1, &[b"trun"]).unwrap();
        assert_eq!(&trun[4..8], &60u32.to_be_bytes(), "one second of pictures");
        // The first picture's data follows the `moof` and the `mdat` header.
        let moof_start = crashed.windows(4).position(|w| w == b"moof").unwrap() - 4;
        let data_offset = u32::from_be_bytes(trun[8..12].try_into().unwrap()) as usize;
        assert_eq!(data_offset, moof.len() + 8 + 8);
        assert_eq!(&crashed[moof_start + data_offset..][..3], &[1, 2, 3]);
        // The first run's sample is 1500 long, 3 bytes and a keyframe.
        assert_eq!(&trun[12..20], &[0, 0, 5, 220, 0, 0, 0, 3]);
        assert_eq!(&trun[20..24], &KEY_SAMPLE.to_be_bytes());
        // The sound starts 2048 / 48000 - 3000 / 90000 s after the picture:
        // the picture's start is 1600 in the sound's units.
        let tfdt = find_box(trafs[1].1, &[b"tfdt"]).unwrap();
        assert_eq!(&tfdt[4..12], &(2048u64 - 1600).to_be_bytes());

        // Finished, it is a plain MP4: the fragments are media, the opening
        // index is gone and the full one is at the end.
        let file = writer.finish()?.into_inner();
        let kinds: Vec<_> = children(&file).into_iter().map(|(kind, _)| kind).collect();
        assert_eq!(kinds, [*b"ftyp", *b"free", *b"mdat", *b"moov"]);
        let video = find_box(&file, &[b"moov", b"trak"]).unwrap();
        let stbl = find_box(video, &[b"mdia", b"minf", b"stbl"]).unwrap();
        let stsz = find_box(stbl, &[b"stsz"]).unwrap();
        assert_eq!(&stsz[8..12], &120u32.to_be_bytes());
        let stss = find_box(stbl, &[b"stss"]).unwrap();
        assert_eq!(&stss[4..], &[0, 0, 0, 2, 0, 0, 0, 1, 0, 0, 0, 61]);
        // Every sample is where the index says.
        let co64 = find_box(stbl, &[b"co64"]).unwrap();
        for entry in co64[8..].as_chunks::<8>().0 {
            let offset = u64::from_be_bytes(*entry) as usize;
            assert_eq!(&file[offset..offset + 3], &[1, 2, 3]);
        }
        assert!(find_box(&file, &[b"moov", b"mvex"]).is_none());
        Ok(())
    }

    #[test]
    fn needs_a_picture() {
        let writer = Writer::new(Cursor::new(Vec::new()), video_format(), None).unwrap();
        assert!(writer.finish().is_err());
    }
}
