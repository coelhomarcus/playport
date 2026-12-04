use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    thread,
    time::Instant,
};

use anyhow::Result;
use crossbeam_queue::ArrayQueue;
use winit::event_loop::EventLoopProxy;

use crate::{
    Event,
    metrics::Metrics,
    video::{
        Color, Frame, HdrTransfer, Matrix, Mode, Packing, Plane, Publisher, Range, Rate, Sample,
        SourceTime, VideoPath, period,
    },
};

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::{catalog, list, run as run_native};
#[cfg(target_os = "windows")]
mod windows;
#[cfg(target_os = "windows")]
pub use windows::{catalog, list, run as run_native};

pub const JPEG_PATTERN: &[u8] = include_bytes!("../../assets/sdr-bars.jpg");

#[derive(Debug)]
pub struct DeviceUnavailable(pub &'static str);

impl std::fmt::Display for DeviceUnavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for DeviceUnavailable {}

#[derive(Clone, Copy)]
pub enum SyntheticExercise {
    Signal,
    Disconnect,
}

#[derive(Clone, Debug)]
pub struct DeviceModes {
    pub id: String,
    pub name: String,
    pub modes: Vec<Mode>,
}

#[derive(Clone, Copy)]
pub enum Selection<'a> {
    Index(usize, usize),
    Profile { device: &'a str, mode: &'a str },
}

pub fn profile_mode_key(mode: &Mode) -> String {
    format!(
        "{mode} · aspect={:?} · color={:?}",
        mode.pixel_aspect, mode.color
    )
}

pub struct Context {
    pub mailbox: Arc<ArrayQueue<Frame>>,
    pub metrics: Arc<Metrics>,
    pub proxy: EventLoopProxy<Event>,
    pub stop: Arc<AtomicBool>,
    pub generation: u64,
    pub video_path: VideoPath,
    pub preview_p010: bool,
    pub hdr_input: Option<HdrTransfer>,
}

impl Context {
    pub fn check_native_mode(&self, mode: &Mode) -> Result<()> {
        check_native_color_mode(mode, self.hdr_input, self.preview_p010)
    }

    pub fn publisher(&self, mode: Mode) -> Result<Publisher> {
        Publisher::new(
            mode,
            self.metrics.clone(),
            self.proxy.clone(),
            self.generation,
            self.mailbox.clone(),
            self.video_path,
        )
    }

    pub fn configured(&self, source: String, requested: &Mode, effective: Mode) {
        let _ = self.proxy.send_event(Event::Configured {
            generation: self.generation,
            source,
            started: Instant::now(),
            requested: requested.to_string(),
            effective,
        });
    }
}

fn check_native_color_mode(
    mode: &Mode,
    hdr_input: Option<HdrTransfer>,
    preview_p010: bool,
) -> Result<()> {
    let reported = mode.color.hdr_transfer();
    if let Some(required) = hdr_input {
        anyhow::ensure!(
            mode.packing == Packing::P010 && reported == Some(required),
            "--capture-hdr {} requires that the device advertise P010 {} metadata. Selected {mode}, transfer={:?}",
            required.name().to_lowercase(),
            required.name(),
            mode.color.transfer
        );
    } else {
        if let Some(reported) = reported {
            anyhow::bail!(
                "select --capture-hdr {} to open this HDR mode",
                reported.name().to_lowercase()
            );
        }
        anyhow::ensure!(
            mode.packing != Packing::P010 || preview_p010,
            "select --preview-p010 to allow experimental P010 SDR input"
        );
    }
    mode.check()
}

pub fn synthetic(
    packing: Packing,
    context: &Context,
    exercise: Option<SyntheticExercise>,
) -> Result<()> {
    let mut mode = Mode {
        width: 1280,
        height: 720,
        packing,
        rate: Rate::new(60, 1)?,
        pixel_aspect: Some((1, 1)),
        color: Color {
            range: Range::Limited,
            matrix: Matrix::Bt709,
            primaries: Some("BT.709".into()),
            transfer: Some("BT.709 SDR".into()),
            chroma_location: None,
            unsupported_transfer: false,
        },
    };
    if packing == Packing::Mjpeg {
        mode.color = Color {
            range: Range::Full,
            ..Color::default()
        };
        let publisher = context.publisher(mode.clone())?;
        context.configured("Synthetic MJPEG pattern".into(), &mode, mode.clone());
        return run_synthetic(context, &mode, |_, timestamp| {
            let arrival = Instant::now();
            publisher.record_arrival(arrival);
            publisher.publish_jpeg(JPEG_PATTERN, timestamp, arrival);
            publisher.record_callback(arrival);
            Ok(())
        });
    }
    let publisher = context.publisher(mode.clone())?;

    // Limited-range BT.709 bars, with an alternating one-pixel luma strip.
    let bars = [
        [235, 128, 128],
        [219, 16, 138],
        [188, 154, 16],
        [173, 42, 26],
        [78, 214, 230],
        [63, 102, 240],
        [32, 240, 118],
        [16, 128, 128],
    ];
    let width = mode.width as usize;
    let height = mode.height as usize;
    let [(row0, _), (row1, _)] = mode.plane_sizes();
    let mut first = vec![0; row0 * height];
    let mut second = vec![0; row1 * height / 2];
    for y in 0..height {
        for x in (0..width).step_by(2) {
            let [mut y0, u, v] = bars[x * bars.len() / width];
            let mut y1 = y0;
            if (height * 4 / 5..height * 9 / 10).contains(&y) {
                y0 = 16;
                y1 = 235;
            }
            if packing == Packing::P010 {
                let first_offset = y * row0 + x * 2;
                for (target, code) in first[first_offset..][..4]
                    .as_chunks_mut::<2>()
                    .0
                    .iter_mut()
                    .zip([y0, y1])
                {
                    *target = (u16::from(code) << 8).to_le_bytes();
                }
                let second_offset = y / 2 * row1 + x * 2;
                for (target, code) in second[second_offset..][..4]
                    .as_chunks_mut::<2>()
                    .0
                    .iter_mut()
                    .zip([u, v])
                {
                    *target = (u16::from(code) << 8).to_le_bytes();
                }
            } else if packing == Packing::Nv12 {
                first[y * row0 + x..][..2].copy_from_slice(&[y0, y1]);
                second[y / 2 * row1 + x..][..2].copy_from_slice(&[u, v]);
            } else {
                let pair = if packing == Packing::Yuy2 {
                    [y0, u, y1, v]
                } else {
                    [u, y0, v, y1]
                };
                first[y * row0 + x * 2..][..4].copy_from_slice(&pair);
            }
        }
    }
    let name = match exercise {
        Some(SyntheticExercise::Signal) => "Synthetic signal exercise",
        Some(SyntheticExercise::Disconnect) => "Synthetic reconnection exercise",
        None => "Synthetic pattern",
    };
    context.configured(name.into(), &mode, mode.clone());
    run_synthetic(context, &mode, |step, mut timestamp| {
        if matches!(exercise, Some(SyntheticExercise::Disconnect))
            && ((context.generation == 1 && step >= 120) || context.generation == 2)
        {
            return Err(DeviceUnavailable("simulated disconnection").into());
        }
        let step = if matches!(exercise, Some(SyntheticExercise::Signal)) {
            match step {
                120..300 => 120,
                420..600 => return Ok(()),
                720..900 => {
                    if let Some(time) = &mut timestamp {
                        time.value = 720;
                    }
                    step
                }
                _ => step,
            }
        } else {
            step
        };
        let marker = (step as usize * 8) % (width - 64);
        let white = (step / 30).is_multiple_of(2);
        for y in height * 9 / 10..height {
            for x in 0..width {
                let code = if (marker..marker + 64).contains(&x) && white {
                    235
                } else {
                    16
                };
                let row = &mut first[y * row0..][..row0];
                match packing {
                    Packing::Nv12 => row[x] = code,
                    Packing::Yuy2 => row[x * 2] = code,
                    Packing::Uyvy => row[x * 2 + 1] = code,
                    Packing::P010 => {
                        let code = if white && (marker..marker + 64).contains(&x) {
                            940
                        } else {
                            (64 + x * 876 / (width - 1)) as u16
                        };
                        row[x * 2..][..2].copy_from_slice(&(code << 6).to_le_bytes());
                    }
                    Packing::Mjpeg => unreachable!(),
                }
            }
            if packing == Packing::P010 {
                for word in second[y / 2 * row1..][..row1].as_chunks_mut::<2>().0 {
                    *word = (512u16 << 6).to_le_bytes();
                }
            } else if packing == Packing::Nv12 {
                second[y / 2 * row1..][..width].fill(128);
            } else {
                let chroma = usize::from(packing == Packing::Yuy2);
                for pair in first[y * row0..][..row0].as_chunks_mut::<4>().0 {
                    pair[chroma] = 128;
                    pair[chroma + 2] = 128;
                }
            }
        }

        let arrival = Instant::now();
        publisher.record_arrival(arrival);
        publisher.publish(Sample {
            planes: [
                Some(Plane {
                    bytes: &first,
                    stride: row0,
                }),
                packing.is_biplanar().then_some(Plane {
                    bytes: &second,
                    stride: row1,
                }),
            ],
            timestamp,
            color: None,
            arrival,
        })?;
        publisher.record_callback(arrival);
        Ok(())
    })
}

pub fn synthetic_hdr(context: &Context, transfer: HdrTransfer) -> Result<()> {
    let mode = Mode {
        width: 1280,
        height: 720,
        packing: Packing::P010,
        rate: Rate::new(60, 1)?,
        pixel_aspect: Some((1, 1)),
        color: Color {
            range: Range::Limited,
            matrix: Matrix::Bt2020Ncl,
            primaries: Some("BT.2020".into()),
            transfer: Some(transfer.label().into()),
            chroma_location: None,
            unsupported_transfer: false,
        },
    };
    let publisher = context.publisher(mode.clone())?;
    let [(y_stride, y_rows), (uv_stride, uv_rows)] = mode.plane_sizes();
    let mut luma = vec![0; y_stride * y_rows];
    let mut chroma = vec![0; uv_stride * uv_rows];
    let (encode, grey_levels, color_level): (fn(f64) -> f64, _, _) = match transfer {
        HdrTransfer::Pq => (
            pq_encode,
            [0.0, 0.1, 1.0, 10.0, 100.0, 203.0, 400.0, 1000.0],
            100.0,
        ),
        HdrTransfer::Hlg => (
            hlg_encode,
            [0.0, 0.01, 0.04, 1.0 / 12.0, 0.15, 0.265, 0.5, 1.0],
            0.265,
        ),
    };
    let grey = grey_levels.map(|level| bt2020_patch([encode(level); 3]));
    let primary = encode(color_level);
    let colors = [
        bt2020_patch([primary, 0.0, 0.0]),
        bt2020_patch([0.0, primary, 0.0]),
        bt2020_patch([0.0, 0.0, primary]),
        bt2020_patch([primary; 3]),
    ];
    for (row, (y, uv)) in luma
        .chunks_exact_mut(y_stride * 2)
        .zip(chroma.chunks_exact_mut(uv_stride))
        .enumerate()
    {
        let palette = if row < uv_rows * 3 / 4 {
            &grey[..]
        } else {
            &colors[..]
        };
        let columns = mode.width as usize / 2;
        let (upper, lower) = y.split_at_mut(y_stride);
        for (column, ((upper, lower), pair)) in upper
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(lower.as_chunks_mut::<4>().0)
            .zip(uv.as_chunks_mut::<4>().0)
            .enumerate()
        {
            let [luma, cb, cr] = palette[column * palette.len() / columns];
            upper[..2].copy_from_slice(&luma);
            upper[2..].copy_from_slice(&luma);
            *lower = *upper;
            pair[..2].copy_from_slice(&cb);
            pair[2..].copy_from_slice(&cr);
        }
    }
    context.configured(
        format!("Synthetic HDR pattern {}", transfer.name()),
        &mode,
        mode.clone(),
    );
    run_synthetic(context, &mode, |_, timestamp| {
        let arrival = Instant::now();
        publisher.record_arrival(arrival);
        publisher.publish(Sample {
            planes: [
                Some(Plane {
                    bytes: &luma,
                    stride: y_stride,
                }),
                Some(Plane {
                    bytes: &chroma,
                    stride: uv_stride,
                }),
            ],
            timestamp,
            color: None,
            arrival,
        })?;
        publisher.record_callback(arrival);
        Ok(())
    })
}

fn pq_encode(nits: f64) -> f64 {
    // Inverse ST 2084 EOTF. The input is absolute display luminance.
    let lm = (nits / 10_000.0).powf(2610.0 / 16384.0);
    ((3424.0 / 4096.0 + 2413.0 / 128.0 * lm) / (1.0 + 2392.0 / 128.0 * lm)).powf(2523.0 / 32.0)
}

fn hlg_encode(scene: f64) -> f64 {
    if scene <= 1.0 / 12.0 {
        (3.0 * scene).sqrt()
    } else {
        0.178_832_77 * (12.0 * scene - 0.284_668_92).ln() + 0.559_910_73
    }
}

fn bt2020_patch([r, g, b]: [f64; 3]) -> [[u8; 2]; 3] {
    let y = 0.2627 * r + 0.6780 * g + 0.0593 * b;
    [
        64.0 + 876.0 * y,
        512.0 + 896.0 * (b - y) / 1.8814,
        512.0 + 896.0 * (r - y) / 1.4746,
    ]
    .map(|code| ((code.round() as u16) << 6).to_le_bytes())
}

fn run_synthetic(
    context: &Context,
    mode: &Mode,
    mut frame: impl FnMut(u64, Option<SourceTime>) -> Result<()>,
) -> Result<()> {
    let interval = period(mode.rate);
    let mut next = Instant::now();
    let mut step = 0u64;
    while !context.stop.load(Relaxed) {
        thread::sleep(next.saturating_duration_since(Instant::now()));
        if context.stop.load(Relaxed) {
            break;
        }
        frame(
            step,
            Some(SourceTime {
                value: step as i64,
                timescale: 60,
                epoch: 0,
                domain: "synthetic timeline",
            }),
        )?;
        next += interval;
        step += 1;
        while next < Instant::now() {
            next += interval;
            step += 1;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_hdr_requires_matching_explicit_capture_route() -> Result<()> {
        let mut mode = Mode {
            width: 1280,
            height: 720,
            packing: Packing::P010,
            rate: Rate::new(60, 1)?,
            pixel_aspect: None,
            color: Color {
                range: Range::Limited,
                matrix: Matrix::Bt2020Ncl,
                primaries: Some("BT.2020".into()),
                transfer: Some(HdrTransfer::Pq.label().into()),
                ..Color::default()
            },
        };
        check_native_color_mode(&mode, Some(HdrTransfer::Pq), false)?;
        assert!(check_native_color_mode(&mode, None, true).is_err());
        assert!(check_native_color_mode(&mode, Some(HdrTransfer::Hlg), false).is_err());
        mode.color.range = Range::Full;
        assert!(check_native_color_mode(&mode, Some(HdrTransfer::Pq), false).is_err());
        mode.color = Color::default();
        assert!(check_native_color_mode(&mode, Some(HdrTransfer::Pq), false).is_err());
        assert!(check_native_color_mode(&mode, None, false).is_err());
        check_native_color_mode(&mode, None, true)
    }

    #[test]
    fn pq_neutral_patches_match_reference_code_values() {
        for (nits, luma) in [(0.0, 64), (100.0, 509), (203.0, 573), (1000.0, 723)] {
            assert_eq!(
                bt2020_patch([pq_encode(nits); 3]).map(|word| u16::from_le_bytes(word) >> 6),
                [luma, 512, 512]
            );
        }
    }

    #[test]
    fn hlg_neutral_patches_match_reference_code_values() {
        for (scene, luma) in [(0.0, 64), (1.0 / 48.0, 283), (1.0 / 12.0, 502), (1.0, 940)] {
            assert_eq!(
                bt2020_patch([hlg_encode(scene); 3]).map(|word| u16::from_le_bytes(word) >> 6),
                [luma, 512, 512]
            );
        }
    }
}
