use anyhow::{Context, ensure};

use super::*;
use crate::video::{Color as SourceColor, Rate};
use wgpu::util::DeviceExt;

#[test]
fn stretch_fills_the_surface_for_wide_and_tall_windows() -> Result<()> {
    let mode = Mode {
        width: 720,
        height: 480,
        rate: Rate::new(30, 1)?,
        packing: Packing::Nv12,
        color: SourceColor::default(),
        pixel_aspect: Some((8, 9)),
    };
    let picture = Picture::default();
    let rect = |w, h, scale| uniforms(&mode, &mode.color, w, h, scale, &picture, false).rect;
    assert_eq!(rect(1920, 1080, Scaling::Stretch), [0., 0., 1920., 1080.]);
    assert_eq!(rect(341, 689, Scaling::Stretch), [0., 0., 341., 689.]);
    assert_eq!(rect(1920, 1080, Scaling::Fit), [240., 0., 1440., 1080.]);
    assert_eq!(rect(640, 360, Scaling::Native), [-40., -60., 720., 480.]);
    // Twice the 640 × 480 picture, the largest whole multiple in 1080p.
    assert_eq!(rect(1920, 1080, Scaling::Integer), [320., 60., 1280., 960.]);
    assert_eq!(rect(1280, 960, Scaling::Integer), [0., 0., 1280., 960.]);
    // A window smaller than the picture fits it instead.
    assert_eq!(rect(640, 360, Scaling::Integer), [80., 0., 480., 360.]);
    Ok(())
}

#[test]
#[ignore = "requires a physical DX12 adapter"]
fn gpu_yuv_layout_and_range() -> Result<()> {
    let instance = Instance::new(InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&RequestAdapterOptions::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&DeviceDescriptor::default()))?;
    for target_format in [TextureFormat::Rgba8Unorm, TextureFormat::Rgba8UnormSrgb] {
        let pipeline = video_pipeline(&device, target_format);
        let uniform = video_uniform_buffer(&device);
        for packing in [Packing::Nv12, Packing::Yuy2, Packing::Uyvy, Packing::Mjpeg] {
            for (matrix, range) in [
                (Matrix::Bt709, Range::Limited),
                (Matrix::Bt709, Range::Full),
                (Matrix::Bt601, Range::Limited),
                (Matrix::Bt601, Range::Full),
            ] {
                let mode = Mode {
                    width: 4,
                    height: 2,
                    packing,
                    rate: Rate::new(60, 1)?,
                    color: SourceColor {
                        range,
                        matrix,
                        ..Default::default()
                    },
                    pixel_aspect: Some((1, 1)),
                };
                let textures = UploadTextures::new(
                    &device,
                    &pipeline,
                    &uniform,
                    &mode,
                    &VideoLut::new(&device),
                );
                let (black, white, red_y, red_u, red_v) = match (matrix, range) {
                    (Matrix::Bt709, Range::Limited) => (16, 235, 63, 102, 240),
                    (Matrix::Bt709, Range::Full) => (0, 255, 54, 99, 255),
                    (Matrix::Bt601, Range::Limited) => (16, 235, 81, 90, 240),
                    (Matrix::Bt601, Range::Full) => (0, 255, 76, 85, 255),
                    _ => unreachable!(),
                };
                match packing {
                    Packing::Nv12 => {
                        textures.planes[0].upload(
                            &queue,
                            &[black, white, red_y, red_y, white, black, red_y, red_y],
                        );
                        textures.planes[1].upload(&queue, &[128, 128, red_u, red_v]);
                    }
                    Packing::Yuy2 => textures.planes[0].upload(
                        &queue,
                        &[
                            black, 128, white, 128, red_y, red_u, red_y, red_v, white, 128, black,
                            128, red_y, red_u, red_y, red_v,
                        ],
                    ),
                    Packing::Uyvy => textures.planes[0].upload(
                        &queue,
                        &[
                            128, black, 128, white, red_u, red_y, red_v, red_y, 128, white, 128,
                            black, red_u, red_y, red_v, red_y,
                        ],
                    ),
                    Packing::Mjpeg => {
                        let mut rgba = vec![0; 1280 * 720 * 4];
                        let full = Mode {
                            width: 1280,
                            height: 720,
                            ..mode.clone()
                        };
                        crate::video::decode_jpeg(&full, crate::capture::JPEG_PATTERN, &mut rgba)?;
                        let mut pixels = [0; 32];
                        for (target, x) in pixels
                            .as_chunks_mut::<4>()
                            .0
                            .iter_mut()
                            .zip([1200, 80, 880, 880, 80, 1200, 880, 880])
                        {
                            let start = (1280 * 250 + x) * 4;
                            target.copy_from_slice(&rgba[start..start + 4]);
                        }
                        textures.planes[0].upload(&queue, &pixels);
                    }
                    Packing::P010 => unreachable!(),
                }
                let settings = uniforms(
                    &mode,
                    &mode.color,
                    4,
                    2,
                    Scaling::Native,
                    &Picture::default(),
                    target_format.is_srgb(),
                );
                queue.write_buffer(&uniform, 0, bytemuck::bytes_of(&settings));
                validate_pixels(
                    &device,
                    &queue,
                    &pipeline,
                    &textures.bind,
                    target_format,
                    (),
                )
                .with_context(|| format!("{packing} {matrix:?} {range:?}"))?;
            }
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires a physical DX12 adapter"]
fn gpu_picture_crop_adjust_and_deinterlace() -> Result<()> {
    use crate::picture::{Adjust, Crop, Deinterlace};
    let instance = Instance::new(InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&RequestAdapterOptions::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&DeviceDescriptor::default()))?;
    let format = TextureFormat::Rgba8Unorm;
    let pipeline = video_pipeline(&device, format);
    let uniform = video_uniform_buffer(&device);
    let mode = Mode {
        width: 4,
        height: 4,
        packing: Packing::Nv12,
        rate: Rate::new(60, 1)?,
        color: SourceColor {
            range: Range::Full,
            matrix: Matrix::Bt601,
            ..Default::default()
        },
        pixel_aspect: Some((1, 1)),
    };
    let textures =
        UploadTextures::new(&device, &pipeline, &uniform, &mode, &VideoLut::new(&device));
    // Gray levels that tell every source pixel apart.
    let level = |x: usize, y: usize| (y * 64 + x * 8) as f32;
    let luma: Vec<u8> = (0..16).map(|i| level(i % 4, i / 4) as u8).collect();
    textures.planes[0].upload(&queue, &luma);
    textures.planes[1].upload(&queue, &[128; 8]);
    // The 4 × 2 target samples source lines 1 and 3 without a crop.
    let lines = |rows: [f32; 2]| rows.map(|row| [0, 1, 2, 3].map(|x| level(x, 0) + row));
    let cases = [
        (Picture::default(), 0.0, lines([64.0, 192.0])),
        (
            Picture {
                crop: Crop {
                    left: 1,
                    top: 1,
                    right: 1,
                    bottom: 1,
                },
                ..Picture::default()
            },
            0.0,
            [1, 2].map(|y| [1, 1, 2, 2].map(|x| level(x, y))),
        ),
        (
            Picture {
                adjust: Adjust {
                    brightness: 10,
                    ..Adjust::default()
                },
                ..Picture::default()
            },
            0.0,
            lines([64.0 + 25.5, 192.0 + 25.5]),
        ),
        (
            Picture {
                deinterlace: Deinterlace::Blend,
                ..Picture::default()
            },
            0.0,
            lines([32.0, 160.0]),
        ),
        // Bob on the top field: lines 0 and 2 only.
        (
            Picture {
                deinterlace: Deinterlace::Bob,
                ..Picture::default()
            },
            0.0,
            lines([32.0, 128.0]),
        ),
        // Bob on the bottom field: lines 1 and 3 only.
        (
            Picture {
                deinterlace: Deinterlace::Bob,
                ..Picture::default()
            },
            1.0,
            lines([64.0, 160.0]),
        ),
        // Adaptive against a blank frame before: everything moved, so it
        // bobs like Bob on the top field.
        (
            Picture {
                deinterlace: Deinterlace::Adaptive,
                ..Picture::default()
            },
            0.0,
            lines([32.0, 128.0]),
        ),
        // Once the frame before matches, nothing moved and both fields
        // weave into every line, as with deinterlacing off.
        (
            Picture {
                deinterlace: Deinterlace::Adaptive,
                ..Picture::default()
            },
            0.0,
            lines([64.0, 192.0]),
        ),
    ];
    for (index, (picture, field, expected)) in cases.into_iter().enumerate() {
        if index == 7 {
            textures.previous[0].upload(&queue, &luma);
            textures.previous[1].upload(&queue, &[128; 8]);
        }
        let mut settings = uniforms(&mode, &mode.color, 4, 2, Scaling::Stretch, &picture, false);
        settings.field[1] = field;
        queue.write_buffer(&uniform, 0, bytemuck::bytes_of(&settings));
        let rows = read_pixels(&device, &queue, &pipeline, &textures.bind, format, ())?;
        for (row, expected) in rows.iter().zip(expected) {
            let red = [0, 4, 8, 12].map(|i| row[i]);
            ensure!(
                red.iter()
                    .zip(expected)
                    .all(|(&actual, target)| (f32::from(actual) - target).abs() <= 2.0),
                "{picture:?} field {field}: got {red:?}, expected {expected:?}"
            );
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires a physical DX12 adapter"]
fn gpu_sharpen_steepens_soft_edges_without_halos() -> Result<()> {
    let instance = Instance::new(InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&RequestAdapterOptions::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&DeviceDescriptor::default()))?;
    let format = TextureFormat::Rgba8Unorm;
    let pipeline = video_pipeline(&device, format);
    let uniform = video_uniform_buffer(&device);
    let mode = Mode {
        width: 4,
        height: 2,
        packing: Packing::Nv12,
        rate: Rate::new(60, 1)?,
        color: SourceColor {
            range: Range::Full,
            matrix: Matrix::Bt601,
            ..Default::default()
        },
        pixel_aspect: Some((1, 1)),
    };
    let textures =
        UploadTextures::new(&device, &pipeline, &uniform, &mode, &VideoLut::new(&device));
    textures.planes[1].upload(&queue, &[128; 4]);
    let strength = crate::filter::Sharpen { amount: 100 }.strength();
    let cases: [([u8; 4], f32, [f32; 4]); 4] = [
        // Off leaves the picture as captured.
        ([32, 80, 176, 224], 0.0, [32.0, 80.0, 176.0, 224.0]),
        // A soft edge gets steeper, but never past its neighbours. CAS
        // holds back more where the neighbourhood nears white.
        ([32, 80, 176, 224], strength, [32.0, 73.8, 181.1, 224.0]),
        // A hard edge is already sharp and gains no halo.
        ([0, 0, 255, 255], strength, [0.0, 0.0, 255.0, 255.0]),
        // Next to black there is no room to darken, so CAS leaves it.
        ([0, 64, 192, 255], strength, [0.0, 64.0, 192.0, 255.0]),
    ];
    for (row, sharpen, expected) in cases {
        textures.planes[0].upload(&queue, &[row, row].concat());
        let mut settings = uniforms(
            &mode,
            &mode.color,
            4,
            2,
            Scaling::Stretch,
            &Picture::default(),
            false,
        );
        settings.field[2] = sharpen;
        queue.write_buffer(&uniform, 0, bytemuck::bytes_of(&settings));
        let rows = read_pixels(&device, &queue, &pipeline, &textures.bind, format, ())?;
        for row in rows {
            let red = [0, 4, 8, 12].map(|i| row[i]);
            ensure!(
                red.iter()
                    .zip(expected)
                    .all(|(&actual, target)| (f32::from(actual) - target).abs() <= 2.0),
                "sharpen {sharpen}: got {red:?}, expected {expected:?}"
            );
        }
    }
    Ok(())
}

fn validate_pixels(
    device: &Device,
    queue: &Queue,
    pipeline: &RenderPipeline,
    bind: &BindGroup,
    target_format: TextureFormat,
    lease: impl Send + 'static,
) -> Result<()> {
    let rows = read_pixels(device, queue, pipeline, bind, target_format, lease)?;
    let black = [0, 0, 0, 255];
    let white = [255, 255, 255, 255];
    let red = [255, 0, 0, 255];
    for (row, expected) in rows
        .into_iter()
        .zip([[black, white, red, red], [white, black, red, red]])
    {
        ensure!(
            row.into_iter()
                .zip(expected.into_iter().flatten())
                .all(|(actual, target)| actual.abs_diff(target) <= 2),
            "{target_format:?}, row {row:?}"
        );
    }
    Ok(())
}

#[test]
#[ignore = "requires a physical DX12 adapter"]
fn gpu_p010_preserves_low_bits_and_converts_sdr_range() -> Result<()> {
    let instance = Instance::new(InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&RequestAdapterOptions::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&DeviceDescriptor::default()))?;
    let target = TextureFormat::Rgb10a2Unorm;
    let pipeline = video_pipeline(&device, target);
    let uniform = video_uniform_buffer(&device);
    for (range, black, white, chroma_span) in [
        (Range::Full, 0, 1023, 1023.0),
        (Range::Limited, 64, 940, 896.0),
    ] {
        let mode = Mode {
            width: 4,
            height: 2,
            packing: Packing::P010,
            rate: Rate::new(60, 1)?,
            color: SourceColor {
                range,
                matrix: Matrix::Bt709,
                ..Default::default()
            },
            pixel_aspect: Some((1, 1)),
        };
        let textures =
            UploadTextures::new(&device, &pipeline, &uniform, &mode, &VideoLut::new(&device));
        let luma = [black, white, 509, 510, 509, 510, 509, 510];
        textures.planes[0].upload(&queue, &p010_words(&luma));
        textures.planes[1].upload(&queue, &p010_words(&[512, 512, 448, 596]));
        let settings = uniforms(
            &mode,
            &mode.color,
            4,
            2,
            Scaling::Native,
            &Picture::default(),
            false,
        );
        queue.write_buffer(&uniform, 0, bytemuck::bytes_of(&settings));
        let rows = read_pixels(&device, &queue, &pipeline, &textures.bind, target, ())?;
        let pixels = rgb10_pixels(rows);
        for (index, (actual, y)) in pixels.iter().zip(luma).enumerate() {
            let y = f64::from(y - black) / f64::from(white - black);
            let (r, b) = if index % 4 < 2 {
                (y, y)
            } else {
                (
                    y + 1.5748 * 84.0 / chroma_span,
                    y - 1.8556 * 64.0 / chroma_span,
                )
            };
            let g = (y - 0.2126 * r - 0.0722 * b) / 0.7152;
            let expected = [r, g, b].map(|v| (v.clamp(0.0, 1.0) * 1023.0).round() as u32);
            ensure!(
                *actual == expected,
                "{range:?} pixel {index}: {actual:?} expected {expected:?}"
            );
        }
        ensure!(
            pixels[4] != pixels[5],
            "adjacent 10-bit codes became indistinguishable"
        );
    }
    Ok(())
}

#[test]
#[ignore = "requires a physical DX12 adapter"]
fn gpu_p010_pq_converts_bt2020_ncl_without_changing_pq_encoding() -> Result<()> {
    check_hdr_p010(
        [509, 723, 181, 181, 64, 573, 181, 181],
        &[(
            false,
            [
                [520; 3],
                [770; 3],
                [520, 0, 0],
                [520, 0, 0],
                [0; 3],
                [594; 3],
                [520, 0, 0],
                [520, 0, 0],
            ],
        )],
    )
}

#[test]
#[ignore = "requires a physical DX12 adapter"]
fn gpu_p010_hlg_preserves_encoding_or_converts_to_reference_pq() -> Result<()> {
    check_hdr_p010(
        [502, 940, 181, 181, 64, 283, 181, 181],
        &[
            (
                false,
                [
                    [512; 3],
                    [1023; 3],
                    [520, 0, 0],
                    [520, 0, 0],
                    [0; 3],
                    [256; 3],
                    [520, 0, 0],
                    [520, 0, 0],
                ],
            ),
            (
                true,
                [
                    [452; 3],
                    [769; 3],
                    [430, 0, 0],
                    [430, 0, 0],
                    [0; 3],
                    [303; 3],
                    [430, 0, 0],
                    [430, 0, 0],
                ],
            ),
        ],
    )
}

/// The tone mapping `present.wgsl` applies to a gray PQ code, as an 8-bit
/// sRGB value: the BT.2390 roll-off from `peak` to SDR white at 203 cd/m².
fn tone_mapped_gray(code: f64, peak: f64) -> f64 {
    let pq_code = |nits: f64| {
        let lm = (nits / 10000.0).powf(2610.0 / 16384.0);
        ((0.8359375 + 18.8515625 * lm) / (1.0 + 18.6875 * lm)).powf(2523.0 / 32.0)
    };
    let pq_nits = |code: f64| {
        let root = code.powf(32.0 / 2523.0);
        10000.0
            * ((root - 0.8359375).max(0.0) / (18.8515625 - 18.6875 * root)).powf(16384.0 / 2610.0)
    };
    // Gray keeps its level through the BT.2020 to BT.709 matrix, whose rows
    // each add up to one.
    let nits = pq_nits(code);
    let source_peak = pq_code(peak);
    let source = (pq_code(nits) / source_peak).min(1.0);
    let limit = pq_code(203.0) / source_peak;
    let knee = 1.5 * limit - 0.5;
    let mapped = if source > knee {
        let t = (source - knee) / (1.0 - knee);
        (2.0 * t.powi(3) - 3.0 * t * t + 1.0) * knee
            + (t.powi(3) - 2.0 * t * t + t) * (1.0 - knee)
            + (3.0 * t * t - 2.0 * t.powi(3)) * limit
    } else {
        source
    };
    let sdr = (pq_nits(mapped * source_peak) / 203.0).clamp(0.0, 1.0);
    let encoded = if sdr > 0.0031308 {
        1.055 * sdr.powf(1.0 / 2.4) - 0.055
    } else {
        sdr * 12.92
    };
    encoded * 255.0
}

#[test]
#[ignore = "requires a physical DX12 adapter"]
fn gpu_hdr_pq_is_tone_mapped_for_an_sdr_surface() -> Result<()> {
    let instance = Instance::new(InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&RequestAdapterOptions::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&DeviceDescriptor::default()))?;
    let target = TextureFormat::Rgba8Unorm;
    let pipeline = video_pipeline(&device, target);
    let uniform = video_uniform_buffer(&device);
    let mode = Mode {
        width: 4,
        height: 2,
        packing: Packing::P010,
        rate: Rate::new(60, 1)?,
        color: SourceColor {
            range: Range::Limited,
            matrix: Matrix::Bt2020Ncl,
            primaries: Some("BT.2020".into()),
            transfer: Some(HdrTransfer::Pq.label().into()),
            ..Default::default()
        },
        pixel_aspect: Some((1, 1)),
    };
    mode.check()?;
    // Black, shadows, 100 cd/m², SDR white, then highlights up to and past
    // the 1,000 cd/m² peak.
    let luma: [u16; 8] = [64, 300, 509, 573, 650, 723, 800, 940];
    let textures =
        UploadTextures::new(&device, &pipeline, &uniform, &mode, &VideoLut::new(&device));
    textures.planes[0].upload(&queue, &p010_words(&luma));
    textures.planes[1].upload(&queue, &p010_words(&[512; 4]));
    let settings = uniforms(
        &mode,
        &mode.color,
        4,
        2,
        Scaling::Native,
        &Picture::default(),
        false,
    );
    ensure!(settings.field[3] == 1000.0, "a PQ input is tone mapped");
    queue.write_buffer(&uniform, 0, bytemuck::bytes_of(&settings));
    let rows = read_pixels(&device, &queue, &pipeline, &textures.bind, target, ())?;
    let mut before = 0;
    for (index, code) in luma.into_iter().enumerate() {
        let pixel = &rows[index / 4][index % 4 * 4..][..3];
        let expected = tone_mapped_gray((f64::from(code) - 64.0) / 876.0, 1000.0);
        ensure!(
            pixel
                .iter()
                .all(|&value| (f64::from(value) - expected).abs() <= 2.0),
            "PQ code {code} drew {pixel:?}, expected gray {expected:.1}"
        );
        ensure!(pixel[1] >= before, "brighter light never draws darker");
        before = pixel[1];
    }
    // SDR white stays below full white, which the peak reaches.
    ensure!(rows[0][0] == 0 && rows[0][13] < 250 && rows[1][5] >= 253 && rows[1][13] == 255);
    Ok(())
}

fn check_hdr_p010(luma: [u16; 8], cases: &[(bool, [[u32; 3]; 8])]) -> Result<()> {
    let instance = Instance::new(InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&RequestAdapterOptions::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&DeviceDescriptor::default()))?;
    let target = TextureFormat::Rgb10a2Unorm;
    let pipeline = video_pipeline(&device, target);
    let uniform = video_uniform_buffer(&device);
    let mode = Mode {
        width: 4,
        height: 2,
        packing: Packing::P010,
        rate: Rate::new(60, 1)?,
        color: SourceColor {
            range: Range::Limited,
            matrix: Matrix::Bt2020Ncl,
            ..Default::default()
        },
        pixel_aspect: Some((1, 1)),
    };
    let textures =
        UploadTextures::new(&device, &pipeline, &uniform, &mode, &VideoLut::new(&device));
    textures.planes[0].upload(&queue, &p010_words(&luma));
    textures.planes[1].upload(&queue, &p010_words(&[512, 512, 448, 740]));
    for &(hlg_to_pq, expected) in cases {
        let mut settings = uniforms(
            &mode,
            &mode.color,
            4,
            2,
            Scaling::Native,
            &Picture::default(),
            false,
        );
        settings.color[3] = f32::from(hlg_to_pq);
        queue.write_buffer(&uniform, 0, bytemuck::bytes_of(&settings));
        let rows = read_pixels(&device, &queue, &pipeline, &textures.bind, target, ())?;
        for (actual, expected) in rgb10_pixels(rows).into_iter().zip(expected) {
            ensure!(
                actual
                    .into_iter()
                    .zip(expected)
                    .all(|(a, b)| a.abs_diff(b) <= 1),
                "BT.2020 mismatch with HLG-to-PQ={hlg_to_pq}: {actual:?}, expected {expected:?}"
            );
        }
    }
    Ok(())
}

fn p010_words(codes: &[u16]) -> Vec<u8> {
    codes
        .iter()
        .flat_map(|code| (code << 6).to_le_bytes())
        .collect()
}

fn rgb10_pixels(rows: [[u8; 16]; 2]) -> [[u32; 3]; 8] {
    std::array::from_fn(|index| {
        let packed = u32::from_le_bytes(rows[index / 4].as_chunks::<4>().0[index % 4]);
        [packed & 1023, (packed >> 10) & 1023, (packed >> 20) & 1023]
    })
}

fn read_pixels(
    device: &Device,
    queue: &Queue,
    pipeline: &RenderPipeline,
    bind: &BindGroup,
    target_format: TextureFormat,
    lease: impl Send + 'static,
) -> Result<[[u8; 16]; 2]> {
    let extent = Extent3d {
        width: 4,
        height: 2,
        depth_or_array_layers: 1,
    };
    let target = device.create_texture(&TextureDescriptor {
        label: Some("YUV validation target"),
        size: extent,
        mip_level_count: 1,
        sample_count: 1,
        dimension: TextureDimension::D2,
        format: target_format,
        usage: TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = target.create_view(&Default::default());
    let stride = COPY_BYTES_PER_ROW_ALIGNMENT;
    let readback = device.create_buffer(&BufferDescriptor {
        label: Some("YUV validation readback"),
        size: u64::from(stride) * 2,
        usage: BufferUsages::COPY_DST | BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
            color_attachments: &[Some(RenderPassColorAttachment {
                view: &view,
                depth_slice: None,
                resolve_target: None,
                ops: Operations {
                    load: LoadOp::Clear(Color::BLACK),
                    store: StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, bind, &[]);
        pass.draw(0..3, 0..1);
    }
    encoder.copy_texture_to_buffer(
        target.as_image_copy(),
        TexelCopyBufferInfo {
            buffer: &readback,
            layout: TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(stride),
                rows_per_image: Some(2),
            },
        },
        extent,
    );
    let work = queue.submit([encoder.finish()]);
    let (send, receive) = std::sync::mpsc::sync_channel(1);
    let slice = readback.slice(..);
    slice.map_async(MapMode::Read, move |result| {
        let _ = send.try_send(result);
    });
    queue.on_submitted_work_done(move || drop(lease));
    device.poll(PollType::Wait {
        submission_index: Some(work),
        timeout: Some(Duration::from_secs(5)),
    })?;
    receive
        .recv_timeout(Duration::from_secs(5))
        .context("GPU pixel readback timeout")??;
    let bytes = slice.get_mapped_range()?;
    Ok([0, stride as usize].map(|start| bytes[start..][..16].try_into().unwrap()))
}

#[test]
fn preview_controls_fit_inside_the_window_with_and_without_audio() {
    let ctx = egui::Context::default();
    ui::configure(&ctx);
    let mut mix = crate::audio::Mix::default();
    let mut home = false;
    let mut open = true;
    let mut fullscreen = false;
    let mut scale = Scaling::Fit;
    let mut filters = crate::filter::Filters::default();
    let mut picture = Picture::default();
    let mut layout = crate::layout::Layout::default();
    let mut screenshot = false;
    for (mut language, with_audio) in [
        (crate::i18n::Language::English, true),
        (crate::i18n::Language::English, false),
        (crate::i18n::Language::Portuguese, true),
        (crate::i18n::Language::Portuguese, false),
    ] {
        let mut controls = Controls {
            language: &mut language,
            session: crate::setup::SessionInfo {
                source: Some("Capture device"),
                signal: crate::signal::State::Live,
                recovering: false,
                invalid_reason: None,
                ten_bit_output: false,
                audio_status: "",
                profile_status: None,
                alternate_audio: true,
            },
            scaling: &mut scale,
            filters: &mut filters,
            picture: &mut picture,
            layout: &mut layout,
            fullscreen: &mut fullscreen,
            menu_open: &mut open,
            show_picture: true,
            setup: None,
            mix: with_audio.then_some(&mut mix),
            audio_peaks: None,
            audio_delay: None,
            go_home: &mut home,
            screenshot: &mut screenshot,
            lut_import: &mut false,
            toast: None,
            recording: None,
            record_request: &mut None,
            record_picture: None,
            mini_request: &mut false,
            overlay_enabled: true,
            session_time: std::time::Duration::from_secs(754),
            original: false,
            gallery: &mut crate::gallery::Gallery::default(),
            gallery_folders: [None, None, None],
            gallery_output: crate::audio::Endpoint::Default,
        };
        for size in [egui::vec2(1100.0, 690.0), egui::vec2(340.0, 240.0)] {
            let window = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
            let mut drawn = OverlayOutput::default();
            for _ in 0..3 {
                let input = egui::RawInput {
                    screen_rect: Some(window),
                    ..Default::default()
                };
                let mut output = ctx.run_ui(input, |root| {
                    drawn = preview_overlay(
                        root,
                        &mut controls,
                        None,
                        Some(120_000),
                        &super::performance::Summary::default(),
                    );
                });
                output.textures_delta.clear();
            }
            // The taskbar and the Display window, open by default.
            assert_eq!(drawn.rects.len(), 2, "{:?}", drawn.rects);
            assert!(!drawn.crop_guide);
            for rect in &drawn.rects {
                assert!(
                    window.shrink(2.0).contains_rect(*rect),
                    "with_audio={with_audio}: {window:?} {rect:?}"
                );
            }
            assert!(*controls.menu_open);
        }
    }
}

#[test]
fn tool_windows_resize_from_their_edges_and_keep_the_size_when_pinned() {
    let ctx = egui::Context::default();
    ui::configure(&ctx);
    let mut language = crate::i18n::Language::English;
    let (mut scale, mut filters, mut picture) = (
        Scaling::Fit,
        crate::filter::Filters::default(),
        Picture::default(),
    );
    let mut layout = crate::layout::Layout::default();
    let (mut fullscreen, mut open, mut home, mut screenshot) = (false, true, false, false);
    let mut controls = Controls {
        language: &mut language,
        session: crate::setup::SessionInfo {
            source: None,
            signal: crate::signal::State::Live,
            recovering: false,
            invalid_reason: None,
            ten_bit_output: false,
            audio_status: "",
            profile_status: None,
            alternate_audio: false,
        },
        scaling: &mut scale,
        filters: &mut filters,
        picture: &mut picture,
        layout: &mut layout,
        fullscreen: &mut fullscreen,
        menu_open: &mut open,
        show_picture: true,
        setup: None,
        mix: None,
        audio_peaks: None,
        audio_delay: None,
        go_home: &mut home,
        screenshot: &mut screenshot,
        lut_import: &mut false,
        toast: None,
        recording: None,
        record_request: &mut None,
        record_picture: None,
        mini_request: &mut false,
        overlay_enabled: true,
        session_time: Duration::ZERO,
        original: false,
        gallery: &mut crate::gallery::Gallery::default(),
        gallery_folders: [None, None, None],
        gallery_output: crate::audio::Endpoint::Default,
    };
    let perf = super::performance::Summary::default();
    let window = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1400.0, 900.0));
    let frame = |events: Vec<egui::Event>, menu: bool, controls: &mut Controls<'_>| {
        let mut drawn = OverlayOutput::default();
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(window),
                events,
                ..Default::default()
            },
            |root| {
                if menu {
                    drawn = preview_overlay(root, controls, None, Some(60_000), &perf);
                } else {
                    pinned_windows(root, controls, None, Some(60_000), &perf);
                }
            },
        );
        output.textures_delta.clear();
        drawn.rects
    };
    for _ in 0..3 {
        frame(vec![], true, &mut controls);
    }
    // The Display window, beside the taskbar.
    let before = frame(vec![], true, &mut controls)[1];
    let edge = egui::pos2(before.right() - 1.0, before.center().y);
    let target = edge + egui::vec2(120.0, 0.0);
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Default::default(),
    };
    frame(vec![egui::Event::PointerMoved(edge)], true, &mut controls);
    frame(vec![button(edge, true)], true, &mut controls);
    for step in 1..=6 {
        let pos = edge + egui::vec2(20.0 * step as f32, 0.0);
        frame(vec![egui::Event::PointerMoved(pos)], true, &mut controls);
    }
    frame(vec![button(target, false)], true, &mut controls);
    let after = frame(vec![], true, &mut controls)[1];
    assert!(
        (after.width() - before.width() - 120.0).abs() < 4.0,
        "{before:?} → {after:?}"
    );

    // The layout to save has the new width.
    let saved = *Tool::Display.state(controls.layout);
    assert!(
        (saved.width.unwrap() - after.width()).abs() < 0.5,
        "{saved:?}"
    );

    // Pinned, the window keeps the new width over the preview.
    Tool::Display.state(controls.layout).pinned = true;
    *controls.menu_open = false;
    for _ in 0..3 {
        frame(vec![], false, &mut controls);
    }
    let layer = window_layer(Tool::Display.id());
    let pinned = ctx.memory(|memory| memory.area_rect(layer.id)).unwrap();
    assert!(
        (pinned.width() - after.width()).abs() < 4.0,
        "{after:?} vs {pinned:?}"
    );

    *controls.menu_open = true;

    for _ in 0..3 {
        frame(vec![], true, &mut controls);
    }
    let reset = frame(vec![], true, &mut controls)[1];

    // Dragged far past it, the width stops at half again the default.
    let edge = egui::pos2(reset.right() - 1.0, reset.center().y);
    frame(vec![egui::Event::PointerMoved(edge)], true, &mut controls);
    frame(vec![button(edge, true)], true, &mut controls);
    for step in 1..=10 {
        let pos = edge + egui::vec2(60.0 * step as f32, 0.0);
        frame(vec![egui::Event::PointerMoved(pos)], true, &mut controls);
    }
    frame(
        vec![button(edge + egui::vec2(600.0, 0.0), false)],
        true,
        &mut controls,
    );
    let widest = frame(vec![], true, &mut controls)[1];
    assert!(
        (widest.width() - crate::overlay::WINDOW_WIDTH * 1.5).abs() < 2.0,
        "{widest:?}"
    );
}

/// Draws a flat linear-light picture, one texel per simulated pixel, through
/// the CRT shader into a 32 × 64 RGBA8 target and returns its rows. The same
/// picture stands in for the previous frame and the halation.
fn render_crt(
    device: &Device,
    queue: &Queue,
    source: (u32, u32),
    level: f32,
    settings: &crate::crt::Uniforms,
) -> Result<Vec<[u8; 128]>> {
    let (width, height) = (32, 64);
    let extent = |width, height| Extent3d {
        width,
        height,
        depth_or_array_layers: 1,
    };
    let picture = device.create_texture(&TextureDescriptor {
        label: Some("CRT validation source"),
        size: extent(source.0, source.1),
        mip_level_count: 1,
        sample_count: 1,
        dimension: TextureDimension::D2,
        format: TextureFormat::Rgba16Float,
        usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let half = half_float(level).to_le_bytes();
    let one = half_float(1.0).to_le_bytes();
    let texel = [
        half[0], half[1], half[0], half[1], half[0], half[1], one[0], one[1],
    ];
    let pixels = texel.repeat((source.0 * source.1) as usize);
    queue.write_texture(
        picture.as_image_copy(),
        &pixels,
        TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(source.0 * 8),
            rows_per_image: Some(source.1),
        },
        extent(source.0, source.1),
    );
    let pipeline = crt_pipeline(device, TextureFormat::Rgba8Unorm);
    let buffer = device.create_buffer_init(&util::BufferInitDescriptor {
        label: Some("CRT validation settings"),
        contents: bytemuck::bytes_of(settings),
        usage: BufferUsages::UNIFORM,
    });
    let sampler = device.create_sampler(&SamplerDescriptor {
        mag_filter: FilterMode::Linear,
        min_filter: FilterMode::Linear,
        ..Default::default()
    });
    let view = picture.create_view(&Default::default());
    let bind = device.create_bind_group(&BindGroupDescriptor {
        label: Some("CRT validation inputs"),
        layout: &pipeline.get_bind_group_layout(0),
        entries: &[
            BindGroupEntry {
                binding: 0,
                resource: BindingResource::TextureView(&view),
            },
            BindGroupEntry {
                binding: 1,
                resource: BindingResource::TextureView(&view),
            },
            BindGroupEntry {
                binding: 2,
                resource: BindingResource::TextureView(&view),
            },
            BindGroupEntry {
                binding: 3,
                resource: BindingResource::Sampler(&sampler),
            },
            BindGroupEntry {
                binding: 4,
                resource: buffer.as_entire_binding(),
            },
        ],
    });
    let target = device.create_texture(&TextureDescriptor {
        label: Some("CRT validation target"),
        size: extent(width, height),
        mip_level_count: 1,
        sample_count: 1,
        dimension: TextureDimension::D2,
        format: TextureFormat::Rgba8Unorm,
        usage: TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let target_view = target.create_view(&Default::default());
    let stride = COPY_BYTES_PER_ROW_ALIGNMENT.max(width * 4);
    let readback = device.create_buffer(&BufferDescriptor {
        label: Some("CRT validation readback"),
        size: u64::from(stride * height),
        usage: BufferUsages::COPY_DST | BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
            color_attachments: &[Some(RenderPassColorAttachment {
                view: &target_view,
                depth_slice: None,
                resolve_target: None,
                ops: Operations {
                    load: LoadOp::Clear(Color::BLACK),
                    store: StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &bind, &[]);
        pass.draw(0..3, 0..1);
    }
    encoder.copy_texture_to_buffer(
        target.as_image_copy(),
        TexelCopyBufferInfo {
            buffer: &readback,
            layout: TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(stride),
                rows_per_image: Some(height),
            },
        },
        extent(width, height),
    );
    let work = queue.submit([encoder.finish()]);
    let (send, receive) = std::sync::mpsc::sync_channel(1);
    let slice = readback.slice(..);
    slice.map_async(MapMode::Read, move |result| {
        let _ = send.try_send(result);
    });
    device.poll(PollType::Wait {
        submission_index: Some(work),
        timeout: Some(Duration::from_secs(5)),
    })?;
    receive
        .recv_timeout(Duration::from_secs(5))
        .context("GPU pixel readback timeout")??;
    let bytes = slice.get_mapped_range()?;
    Ok((0..height as usize)
        .map(|row| bytes[row * stride as usize..][..128].try_into().unwrap())
        .collect())
}

/// IEEE half precision for values in 0..=1.
fn half_float(value: f32) -> u16 {
    if value <= 0.0 {
        return 0;
    }
    let bits = value.to_bits();
    let exponent = ((bits >> 23) & 0xff) as i32 - 127 + 15;
    ((exponent as u16) << 10) | ((bits >> 13) & 0x3ff) as u16
}

#[test]
#[ignore = "requires a physical DX12 adapter"]
fn gpu_crt_draws_scanlines_and_curved_corners() -> Result<()> {
    use crate::crt::{Crt, Lines, Preset, Uniforms};
    let instance = Instance::new(InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&RequestAdapterOptions::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&DeviceDescriptor::default()))?;
    let rect = [0.0, 0.0, 32.0, 64.0];
    let red = |rows: &[[u8; 128]], x: usize, y: usize| rows[y][x * 4];

    // Four source lines drawn 16 pixels tall: bright centers, darker gaps.
    let flat = Crt {
        preset: Preset::Arcade,
        lines: Lines::Native,
        ..Crt::default()
    };
    let mut settings = Uniforms::new(flat, 8, 4, rect, 1.0, true);
    settings.mask[0] = 0.0;
    settings.finish[1] = 0.0;
    let rows = render_crt(&device, &queue, (8, 4), 0.5, &settings)?;
    for line in 1..3 {
        let center = red(&rows, 16, line * 16 + 8);
        let gap = red(&rows, 16, line * 16);
        ensure!(
            center > gap.saturating_add(30),
            "line {line}: center {center} gap {gap}"
        );
    }

    // The tube preset bends the picture and rounds its corners.
    let tube = Crt {
        preset: Preset::Tube,
        lines: Lines::Native,
        ..Crt::default()
    };
    let rows = render_crt(
        &device,
        &queue,
        (8, 4),
        1.0,
        &Uniforms::new(tube, 8, 4, rect, 1.0, true),
    )?;
    ensure!(red(&rows, 0, 0) == 0, "corner {}", red(&rows, 0, 0));
    ensure!(red(&rows, 16, 24) > 150, "center {}", red(&rows, 16, 24));
    Ok(())
}

#[test]
#[ignore = "requires a physical DX12 adapter"]
fn gpu_crt_rolling_scan_keeps_brightness_across_the_cycle() -> Result<()> {
    use crate::crt::{Crt, Lines, Preset, Uniforms};
    let instance = Instance::new(InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&RequestAdapterOptions::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&DeviceDescriptor::default()))?;
    let crt = Crt {
        preset: Preset::Arcade,
        lines: Lines::Native,
        ..Crt::default()
    };
    let mut settings = Uniforms::new(crt, 8, 4, [0.0, 0.0, 32.0, 64.0], 1.0, true);
    settings.mask[0] = 0.0;
    settings.finish[1] = 0.0;
    let linear = |rows: &[[u8; 128]], y: usize| {
        let code = f64::from(rows[y][16 * 4]) / 255.0;
        if code <= 0.04045 {
            code / 12.92
        } else {
            ((code + 0.055) / 1.055).powf(2.4)
        }
    };
    // Dark grey uses about half of a two-refresh cycle. The top line is lit
    // just after the beam draws it and dark in the next refresh, and every
    // line averages to its brightness without the scan.
    let steady = render_crt(&device, &queue, (8, 4), 0.2, &settings)?;
    let mut refreshes = Vec::new();
    for refresh in 0..2 {
        settings.scan = [2.0, refresh as f32, 0.0, 0.0];
        refreshes.push(render_crt(&device, &queue, (8, 4), 0.2, &settings)?);
    }
    ensure!(
        linear(&refreshes[0], 8) > 0.4 && linear(&refreshes[1], 8) < 0.01,
        "top line: {} then {}",
        linear(&refreshes[0], 8),
        linear(&refreshes[1], 8)
    );
    for y in [8, 24, 40, 56] {
        let average = (linear(&refreshes[0], y) + linear(&refreshes[1], y)) / 2.0;
        let expected = linear(&steady, y);
        ensure!(
            (average - expected).abs() < 0.015,
            "row {y}: scan average {average:.3}, steady {expected:.3}"
        );
    }
    Ok(())
}

#[test]
fn a_dropped_window_snaps_beside_another() {
    let ctx = egui::Context::default();
    ui::configure(&ctx);
    let mut language = crate::i18n::Language::English;
    let (mut scale, mut filters, mut picture) = (
        Scaling::Fit,
        crate::filter::Filters::default(),
        Picture::default(),
    );
    let mut layout = crate::layout::Layout::default();
    Tool::Picture.state(&mut layout).open = true;
    let (mut fullscreen, mut open, mut home, mut screenshot) = (false, true, false, false);
    let mut controls = Controls {
        language: &mut language,
        session: crate::setup::SessionInfo {
            source: None,
            signal: crate::signal::State::Live,
            recovering: false,
            invalid_reason: None,
            ten_bit_output: false,
            audio_status: "",
            profile_status: None,
            alternate_audio: false,
        },
        scaling: &mut scale,
        filters: &mut filters,
        picture: &mut picture,
        layout: &mut layout,
        fullscreen: &mut fullscreen,
        menu_open: &mut open,
        show_picture: true,
        setup: None,
        mix: None,
        audio_peaks: None,
        audio_delay: None,
        go_home: &mut home,
        screenshot: &mut screenshot,
        lut_import: &mut false,
        toast: None,
        recording: None,
        record_request: &mut None,
        record_picture: None,
        mini_request: &mut false,
        overlay_enabled: true,
        session_time: Duration::ZERO,
        original: false,
        gallery: &mut crate::gallery::Gallery::default(),
        gallery_folders: [None, None, None],
        gallery_output: crate::audio::Endpoint::Default,
    };
    let perf = super::performance::Summary::default();
    let window = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1400.0, 900.0));
    let frame = |events: Vec<egui::Event>, controls: &mut Controls<'_>| {
        let mut drawn = OverlayOutput::default();
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(window),
                events,
                ..Default::default()
            },
            |root| drawn = preview_overlay(root, controls, None, Some(60_000), &perf),
        );
        output.textures_delta.clear();
        drawn.rects
    };
    for _ in 0..3 {
        frame(vec![], &mut controls);
    }
    // Display, then Picture, after the taskbar.
    let drawn = frame(vec![], &mut controls);
    let (display, before) = (drawn[1], drawn[2]);
    // Drag Picture by its title so it ends a few points off Display's left
    // side, a little lower than its top.
    let grab = egui::pos2(before.left() + 30.0, before.top() + 20.0);
    let offset = egui::vec2(
        display.left() - 3.0 - before.right(),
        display.top() + 6.0 - before.top(),
    );
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Default::default(),
    };
    frame(vec![egui::Event::PointerMoved(grab)], &mut controls);
    frame(vec![button(grab, true)], &mut controls);
    let mut held = before;
    for step in 1..=8 {
        let pos = grab + offset * (step as f32 / 8.0);
        held = frame(vec![egui::Event::PointerMoved(pos)], &mut controls)[2];
    }
    // It is already in place while still held: one gap from Display's
    // side, with the tops lined up.
    assert!(
        (held.right() - (display.left() - 8.0)).abs() < 1.0,
        "{display:?} {held:?}"
    );
    assert!(
        (held.top() - display.top()).abs() < 1.0,
        "{display:?} {held:?}"
    );
    // Dropped, it stays there.
    frame(vec![button(grab + offset, false)], &mut controls);
    for _ in 0..3 {
        frame(vec![], &mut controls);
    }
    let after = frame(vec![], &mut controls)[2];
    assert_eq!(after, held);
    // The layout to save puts it back there.
    let saved = *Tool::Picture.state(controls.layout);
    let space = crate::overlay::Space::recall(&ctx);
    let again = crate::overlay::fit(saved.place.unwrap(), after.size(), &space);
    assert!(
        (again.min - after.min).length() < 1.0,
        "{again:?} {after:?}"
    );

    // With Ctrl held it goes where the pointer takes it, lined up with
    // nothing.
    let grab = egui::pos2(after.left() + 30.0, after.top() + 20.0);
    let ctrl = |held| {
        egui::Event::ModifiersChanged(egui::Modifiers {
            ctrl: held,
            ..Default::default()
        })
    };
    frame(vec![ctrl(true), button(grab, true)], &mut controls);
    let nudged = frame(
        vec![egui::Event::PointerMoved(grab + egui::vec2(-4.0, 5.0))],
        &mut controls,
    )[2];
    frame(
        vec![button(grab + egui::vec2(-4.0, 5.0), false), ctrl(false)],
        &mut controls,
    );
    assert!(
        (nudged.min - (after.min + egui::vec2(-4.0, 5.0))).length() < 1.0,
        "{after:?} {nudged:?}"
    );

    // Double-clicking the picture beside the windows toggles fullscreen.
    let empty = egui::pos2(1300.0, 700.0);
    assert!(!drawn.iter().any(|rect| rect.contains(empty)));
    frame(vec![egui::Event::PointerMoved(empty)], &mut controls);
    for _ in 0..2 {
        frame(vec![button(empty, true)], &mut controls);
        frame(vec![button(empty, false)], &mut controls);
    }
    assert!(*controls.fullscreen);
}

#[test]
fn tool_windows_reach_the_corners_and_stay_there() {
    let ctx = egui::Context::default();
    ui::configure(&ctx);
    let mut language = crate::i18n::Language::English;
    let (mut scale, mut filters, mut picture) = (
        Scaling::Fit,
        crate::filter::Filters::default(),
        Picture::default(),
    );
    let mut layout = crate::layout::Layout::default();
    Tool::Performance.state(&mut layout).open = true;
    let (mut fullscreen, mut open, mut home, mut screenshot) = (false, true, false, false);
    let mut controls = Controls {
        language: &mut language,
        session: crate::setup::SessionInfo {
            source: None,
            signal: crate::signal::State::Live,
            recovering: false,
            invalid_reason: None,
            ten_bit_output: false,
            audio_status: "",
            profile_status: None,
            alternate_audio: false,
        },
        scaling: &mut scale,
        filters: &mut filters,
        picture: &mut picture,
        layout: &mut layout,
        fullscreen: &mut fullscreen,
        menu_open: &mut open,
        show_picture: true,
        setup: None,
        mix: None,
        audio_peaks: None,
        audio_delay: None,
        go_home: &mut home,
        screenshot: &mut screenshot,
        lut_import: &mut false,
        toast: None,
        recording: None,
        record_request: &mut None,
        record_picture: None,
        mini_request: &mut false,
        overlay_enabled: true,
        session_time: Duration::ZERO,
        original: false,
        gallery: &mut crate::gallery::Gallery::default(),
        gallery_folders: [None, None, None],
        gallery_output: crate::audio::Endpoint::Default,
    };
    let perf = super::performance::Summary::default();
    // Draws one frame of the menu, or of the preview with its pinned
    // windows, and returns where the Performance window is.
    let frame = |size: egui::Vec2, events: Vec<egui::Event>, controls: &mut Controls<'_>| {
        let menu = *controls.menu_open;
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                events,
                ..Default::default()
            },
            |root| {
                if menu {
                    preview_overlay(root, controls, None, Some(60_000), &perf);
                } else {
                    pinned_windows(root, controls, None, Some(60_000), &perf);
                }
            },
        );
        output.textures_delta.clear();
        let layer = window_layer(Tool::Performance.id());
        ctx.memory(|memory| memory.area_rect(layer.id)).unwrap()
    };
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Default::default(),
    };
    // Drags the window by its title and returns where it ends up.
    let drag = |size: egui::Vec2, by: egui::Vec2, controls: &mut Controls<'_>| {
        let from = frame(size, vec![], controls);
        let grab = egui::pos2(from.left() + 30.0, from.top() + 20.0);
        frame(size, vec![egui::Event::PointerMoved(grab)], controls);
        frame(size, vec![button(grab, true)], controls);
        for step in 1..=4 {
            let pos = grab + by * (step as f32 / 4.0);
            frame(size, vec![egui::Event::PointerMoved(pos)], controls);
        }
        frame(size, vec![button(grab + by, false)], controls);
        frame(size, vec![], controls)
    };
    let small = egui::vec2(1500.0, 900.0);
    let large = egui::vec2(1800.0, 1000.0);
    for _ in 0..3 {
        frame(small, vec![], &mut controls);
    }

    // It opens against the right edge, under the header.
    let opened = frame(small, vec![], &mut controls);
    assert_eq!(opened.right(), 1492.0);
    assert!(opened.top() > 60.0, "{opened:?}");

    // Dragged up, it goes over the header into the corner of the screen.
    let corner = drag(small, egui::vec2(300.0, -600.0), &mut controls);
    assert_eq!(corner.right_top(), egui::pos2(1492.0, 8.0));

    // It stays in the corner when the app window changes size.
    for _ in 0..2 {
        frame(large, vec![], &mut controls);
    }
    let grown = frame(large, vec![], &mut controls);
    assert_eq!(grown.right_top(), egui::pos2(1792.0, 8.0));
    assert_eq!(grown.size(), corner.size());
    for _ in 0..2 {
        frame(small, vec![], &mut controls);
    }
    assert_eq!(frame(small, vec![], &mut controls), corner);

    // Pinned over the preview it keeps the corner, with less to show.
    Tool::Performance.state(controls.layout).pinned = true;
    *controls.menu_open = false;
    for _ in 0..3 {
        frame(small, vec![], &mut controls);
    }
    let pinned = frame(small, vec![], &mut controls);
    assert_eq!(pinned.right_top(), corner.right_top());
    assert_eq!(pinned.width(), corner.width());
    assert!(pinned.height() < corner.height(), "{pinned:?} {corner:?}");

    // Dragged down beside the icon bar, it rests on the bottom of the
    // screen, and keeps its bottom edge there when pinned.
    *controls.menu_open = true;
    for _ in 0..3 {
        frame(small, vec![], &mut controls);
    }
    let docked = drag(small, egui::vec2(100.0, 2000.0), &mut controls);
    assert_eq!(docked.right_bottom(), egui::pos2(1492.0, 892.0));
    assert_eq!(docked.size(), corner.size());
    *controls.menu_open = false;
    for _ in 0..3 {
        frame(small, vec![], &mut controls);
    }
    let pinned = frame(small, vec![], &mut controls);
    assert_eq!(pinned.right_bottom(), docked.right_bottom());
    assert!(pinned.height() < docked.height());

    // Over the icon bar it stops above it.
    *controls.menu_open = true;
    for _ in 0..3 {
        frame(small, vec![], &mut controls);
    }
    let over = drag(small, egui::vec2(-570.0, 2000.0), &mut controls);
    assert!(over.bottom() < 892.0 - 60.0, "{over:?}");
    assert!((over.center().x - 750.0).abs() < 60.0, "{over:?}");

    // A double click on its border gives it back its opening width.
    let edge = egui::pos2(over.left() + 1.0, over.center().y);
    frame(small, vec![egui::Event::PointerMoved(edge)], &mut controls);
    frame(small, vec![button(edge, true)], &mut controls);
    frame(
        small,
        vec![egui::Event::PointerMoved(edge - egui::vec2(80.0, 0.0))],
        &mut controls,
    );
    frame(
        small,
        vec![button(edge - egui::vec2(80.0, 0.0), false)],
        &mut controls,
    );
    let wider = frame(small, vec![], &mut controls);
    assert!(
        (wider.width() - over.width() - 80.0).abs() < 1.0,
        "{wider:?}"
    );
    assert_eq!(wider.right(), over.right());
    let edge = egui::pos2(wider.left() + 1.0, wider.center().y);
    frame(small, vec![egui::Event::PointerMoved(edge)], &mut controls);
    for _ in 0..2 {
        frame(small, vec![button(edge, true)], &mut controls);
        frame(small, vec![button(edge, false)], &mut controls);
    }
    let restored = frame(small, vec![], &mut controls);
    assert_eq!(restored.width(), over.width());
    assert_eq!(Tool::Performance.state(controls.layout).width, None);
}

/// Resamples an 8 × 8 full-range NV12 grey picture with `resample`, drawn
/// into `rect` of a 32 × 32 target, and reads back the red channel.
fn render_resample(
    device: &Device,
    queue: &Queue,
    resample: crate::resample::Resample,
    luma: &[u8; 64],
    rect: [f32; 4],
) -> Result<[[u8; 32]; 32]> {
    render_graded_resample(device, queue, resample, luma, rect, None)
}

/// [`render_resample`], with the picture graded through `lut` first.
fn render_graded_resample(
    device: &Device,
    queue: &Queue,
    resample: crate::resample::Resample,
    luma: &[u8; 64],
    rect: [f32; 4],
    lut: Option<&Arc<crate::grade::Lut>>,
) -> Result<[[u8; 32]; 32]> {
    let format = TextureFormat::Rgba8Unorm;
    let mut passes = resample_pass::ResamplePasses::new(device, format);
    render_passes(&mut passes, device, queue, resample, luma, rect, lut)
}

/// [`render_graded_resample`] through `passes`, which compile here
/// whatever they still need.
fn render_passes(
    passes: &mut resample_pass::ResamplePasses,
    device: &Device,
    queue: &Queue,
    resample: crate::resample::Resample,
    luma: &[u8; 64],
    rect: [f32; 4],
    lut: Option<&Arc<crate::grade::Lut>>,
) -> Result<[[u8; 32]; 32]> {
    let grid = resample.grid(8, 8);
    passes.prepare(
        device,
        queue,
        resample,
        grid,
        (rect[2] as u32, rect[3] as u32),
        &resample_pass::Settings::new(rect, resample, false),
    );
    render_video(
        device,
        queue,
        luma,
        lut,
        grid,
        false,
        |encoder, video, target| {
            passes.encode(encoder, video);
            let (draw, inputs) = passes.draw().context("no resampling passes")?;
            offscreen(encoder, target, draw, inputs);
            Ok(())
        },
    )
}

/// Decodes an 8 × 8 full-range NV12 grey picture at `decoded`, graded
/// through `lut` at full strength, into linear light when `linear`; lets
/// `draw` turn it into a 32 × 32 target, and reads back the red channel.
fn render_video(
    device: &Device,
    queue: &Queue,
    luma: &[u8; 64],
    lut: Option<&Arc<crate::grade::Lut>>,
    decoded: (u32, u32),
    linear: bool,
    draw: impl FnOnce(&mut CommandEncoder, &BindGroup, &TextureView) -> Result<()>,
) -> Result<[[u8; 32]; 32]> {
    let (width, height) = (32, 32);
    let format = TextureFormat::Rgba8Unorm;
    let mode = Mode {
        width: 8,
        height: 8,
        packing: Packing::Nv12,
        rate: Rate::new(60, 1)?,
        color: SourceColor {
            range: Range::Full,
            matrix: Matrix::Bt601,
            ..Default::default()
        },
        pixel_aspect: Some((1, 1)),
    };
    let pipeline = video_pipeline(device, format);
    let uniform = video_uniform_buffer(device);
    let mut video_lut = VideoLut::new(device);
    let mut settings = uniforms(
        &mode,
        &mode.color,
        decoded.0,
        decoded.1,
        Scaling::Stretch,
        &Picture::default(),
        linear,
    );
    if let Some(lut) = lut {
        video_lut.set(device, queue, lut);
        settings.lut = crate::grade::Grade::default().decode_settings(lut);
    }
    let textures = UploadTextures::new(device, &pipeline, &uniform, &mode, &video_lut);
    textures.planes[0].upload(queue, luma);
    textures.planes[1].upload(queue, &[128; 32]);
    queue.write_buffer(&uniform, 0, bytemuck::bytes_of(&settings));
    let target = device.create_texture(&TextureDescriptor {
        label: Some("video validation target"),
        size: Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: TextureDimension::D2,
        format,
        usage: TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = target.create_view(&Default::default());
    let mut encoder = device.create_command_encoder(&Default::default());
    draw(&mut encoder, &textures.bind, &view)?;
    let stride = COPY_BYTES_PER_ROW_ALIGNMENT.max(width * 4);
    let readback = device.create_buffer(&BufferDescriptor {
        label: Some("video validation readback"),
        size: u64::from(stride * height),
        usage: BufferUsages::COPY_DST | BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    encoder.copy_texture_to_buffer(
        target.as_image_copy(),
        TexelCopyBufferInfo {
            buffer: &readback,
            layout: TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(stride),
                rows_per_image: Some(height),
            },
        },
        target.size(),
    );
    let work = queue.submit([encoder.finish()]);
    let (send, receive) = std::sync::mpsc::sync_channel(1);
    let slice = readback.slice(..);
    slice.map_async(MapMode::Read, move |result| {
        let _ = send.try_send(result);
    });
    device.poll(PollType::Wait {
        submission_index: Some(work),
        timeout: Some(Duration::from_secs(5)),
    })?;
    receive
        .recv_timeout(Duration::from_secs(5))
        .context("GPU pixel readback timeout")??;
    let bytes = slice.get_mapped_range()?;
    Ok(std::array::from_fn(|y| {
        std::array::from_fn(|x| bytes[y * stride as usize + x * 4])
    }))
}

/// A LUT that turns each color to its negative; exact at any size, as
/// the GPU interpolates between its entries.
fn negative() -> Arc<crate::grade::Lut> {
    Arc::new(crate::grade::Lut::from_fn(2, |rgb| rgb.map(|c| 1.0 - c)))
}

#[test]
#[ignore = "requires a physical DX12 adapter"]
fn gpu_decode_grades_through_the_lut_after_sharpening() -> Result<()> {
    let instance = Instance::new(InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&RequestAdapterOptions::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&DeviceDescriptor::default()))?;
    let format = TextureFormat::Rgba8Unorm;
    let pipeline = video_pipeline(&device, format);
    let uniform = video_uniform_buffer(&device);
    let mode = Mode {
        width: 4,
        height: 2,
        packing: Packing::Nv12,
        rate: Rate::new(60, 1)?,
        color: SourceColor {
            range: Range::Full,
            matrix: Matrix::Bt601,
            ..Default::default()
        },
        pixel_aspect: Some((1, 1)),
    };
    let lut = negative();
    let mut video_lut = VideoLut::new(&device);
    assert!(video_lut.set(&device, &queue, &lut));
    assert!(
        !video_lut.set(&device, &queue, &lut),
        "the same table uploads once"
    );
    let textures = UploadTextures::new(&device, &pipeline, &uniform, &mode, &video_lut);
    textures.planes[1].upload(&queue, &[128; 4]);
    let row = [32u8, 80, 176, 224];
    textures.planes[0].upload(&queue, &[row, row].concat());
    let strength = crate::filter::Sharpen { amount: 100 }.strength();
    let grade = |strength| crate::grade::Grade {
        strength,
        ..crate::grade::Grade::default()
    };
    // The sharpened edge, then its negative: the LUT comes after the
    // sharpen filter, and its strength blends the two.
    let cases: [(i32, [f32; 4]); 3] = [
        (100, [223.0, 181.2, 73.9, 31.0]),
        (50, [127.5, 127.5, 127.5, 127.5]),
        (0, [32.0, 73.8, 181.1, 224.0]),
    ];
    for (amount, expected) in cases {
        let mut settings = uniforms(
            &mode,
            &mode.color,
            4,
            2,
            Scaling::Stretch,
            &Picture::default(),
            false,
        );
        settings.field[2] = strength;
        settings.lut = grade(amount).decode_settings(&lut);
        queue.write_buffer(&uniform, 0, bytemuck::bytes_of(&settings));
        let rows = read_pixels(&device, &queue, &pipeline, &textures.bind, format, ())?;
        for row in rows {
            let red = [0, 4, 8, 12].map(|i| row[i]);
            ensure!(
                red.iter()
                    .zip(expected)
                    .all(|(&actual, target)| (f32::from(actual) - target).abs() <= 2.0),
                "LUT at {amount}%: got {red:?}, expected {expected:?}"
            );
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires a physical DX12 adapter"]
fn gpu_every_resampling_method_draws_the_graded_picture() -> Result<()> {
    use crate::resample::{Method, Resample};
    let instance = Instance::new(InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&RequestAdapterOptions::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&DeviceDescriptor::default()))?;
    let rect = [4.0, 2.0, 24.0, 28.0];
    let lut = negative();
    for method in Method::ALL.into_iter().filter(|m| *m != Method::Nearest) {
        let resample = Resample {
            method,
            ..Resample::default()
        };
        let rows = render_graded_resample(&device, &queue, resample, &[160; 64], rect, Some(&lut))?;
        // The negative of 160 inside, and black borders that stay black.
        ensure!(
            rows[16][16].abs_diff(95) <= 1 && rows[0][0] == 0,
            "{method:?}: center {}, corner {}",
            rows[16][16],
            rows[0][0]
        );
    }
    Ok(())
}

#[test]
#[ignore = "requires a physical DX12 adapter"]
fn gpu_crt_draws_the_graded_palette() -> Result<()> {
    use crate::crt::{Crt, Lines, Preset, Uniforms};
    let instance = Instance::new(InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&RequestAdapterOptions::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&DeviceDescriptor::default()))?;
    let crt = Crt {
        preset: Preset::Arcade,
        lines: Lines::Native,
        ..Crt::default()
    };
    let rect = [0.0, 0.0, 32.0, 32.0];
    let render = |luma: u8, lut: Option<&Arc<crate::grade::Lut>>| {
        let mut passes = crt_pass::CrtPasses::new(&device, TextureFormat::Rgba8Unorm);
        let settings = Uniforms::new(crt, 8, 8, rect, 1.0, true);
        passes.prepare(&device, &queue, crt, (8, 8), &settings);
        // The CRT decodes into linear light; the LUT grades before that,
        // on the colors the console sent.
        render_video(
            &device,
            &queue,
            &[luma; 64],
            lut,
            (8, 8),
            true,
            |encoder, video, target| {
                passes.encode(encoder, video);
                let (draw, inputs) = passes.draw().context("no CRT passes")?;
                offscreen(encoder, target, draw, inputs);
                Ok(())
            },
        )
    };
    let average = |rows: [[u8; 32]; 32]| {
        rows.iter()
            .flatten()
            .map(|&red| u32::from(red))
            .sum::<u32>()
            / (32 * 32)
    };
    // A dark picture through the negative LUT draws as the light one would.
    let lut = negative();
    let graded = average(render(40, Some(&lut))?);
    let light = average(render(215, None)?);
    let dark = average(render(40, None)?);
    ensure!(
        graded.abs_diff(light) <= 2 && graded > dark + 40,
        "graded {graded}, light {light}, dark {dark}"
    );
    Ok(())
}

#[test]
#[ignore = "requires a physical DX12 adapter"]
fn gpu_lut_after_the_crt_grades_what_it_drew() -> Result<()> {
    use crate::crt::{Crt, Lines, Preset, Uniforms};
    let instance = Instance::new(InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&RequestAdapterOptions::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&DeviceDescriptor::default()))?;
    let crt = Crt {
        preset: Preset::Arcade,
        lines: Lines::Native,
        ..Crt::default()
    };
    let format = TextureFormat::Rgba8Unorm;
    let lut = negative();
    let render = |last: bool| {
        let mut passes = crt_pass::CrtPasses::new(&device, format);
        let settings = Uniforms::new(crt, 8, 8, [0.0, 0.0, 32.0, 32.0], 1.0, true);
        passes.prepare(&device, &queue, crt, (8, 8), &settings);
        let mut grade = grade_pass::GradePass::new(&device, format);
        render_video(
            &device,
            &queue,
            &[180; 64],
            None,
            (8, 8),
            true,
            |encoder, video, target| {
                passes.encode(encoder, video);
                let (draw, inputs) = passes.draw().context("no CRT passes")?;
                if last {
                    let canvas = grade.prepare(
                        &device,
                        &queue,
                        (32, 32),
                        &crate::grade::Grade::default(),
                        &lut,
                    );
                    offscreen(encoder, grade.view(canvas), draw, inputs);
                    let (pipeline, bind) = grade.draw(canvas);
                    offscreen(encoder, target, pipeline, bind);
                } else {
                    offscreen(encoder, target, draw, inputs);
                }
                Ok(())
            },
        )
    };
    // The negative of what the CRT drew: its dark scanline gaps turn
    // light, as a LUT first could not make them.
    let drawn = render(false)?;
    let graded = render(true)?;
    let flat: Vec<_> = drawn.iter().flatten().collect();
    let (darkest, lightest) = (**flat.iter().min().unwrap(), **flat.iter().max().unwrap());
    ensure!(
        lightest > darkest + 40,
        "the CRT drew no scanlines: {darkest}..{lightest}"
    );
    for (row, graded_row) in drawn.iter().zip(&graded) {
        for (&before, &after) in row.iter().zip(graded_row) {
            ensure!(
                (255 - before).abs_diff(after) <= 2,
                "drawn {before}, graded {after}"
            );
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires a physical DX12 adapter"]
fn gpu_resampling_shaders_compile_on_another_thread() -> Result<()> {
    use crate::resample::{Method, Resample};
    let instance = Instance::new(InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&RequestAdapterOptions::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&DeviceDescriptor::default()))?;
    let mut passes = resample_pass::ResamplePasses::new(&device, TextureFormat::Rgba8Unorm);
    let rect = [0.0, 0.0, 32.0, 32.0];
    let mut luma = [0u8; 64];
    for (index, value) in luma.iter_mut().enumerate() {
        *value = if index % 8 < 4 { 16 } else { 235 };
    }
    // Lanczos with FXAA, then a method with passes of its own.
    for method in [Method::Lanczos, Method::Xbrz] {
        let resample = Resample {
            method,
            fxaa: true,
            ..Resample::default()
        };
        let (sender, ready) = std::sync::mpsc::channel();
        // The call returns at once, with nothing to draw the method yet.
        ensure!(
            !passes.compile(&device, resample, move || {
                let _ = sender.send(());
            }),
            "{method:?} was compiled already"
        );
        ready
            .recv_timeout(Duration::from_secs(60))
            .with_context(|| format!("{method:?} never compiled"))?;
        ensure!(
            passes.compile(&device, resample, || {}),
            "{method:?} is not there after compiling"
        );
        // They draw what passes compiled on this thread draw.
        let drawn = render_passes(&mut passes, &device, &queue, resample, &luma, rect, None)?;
        let expected = render_resample(&device, &queue, resample, &luma, rect)?;
        ensure!(drawn == expected, "{method:?} drew another picture");
    }
    Ok(())
}

#[test]
#[ignore = "requires a physical DX12 adapter"]
fn gpu_every_resampling_method_keeps_flat_color_and_black_borders() -> Result<()> {
    use crate::resample::{Method, Resample};
    let instance = Instance::new(InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&RequestAdapterOptions::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&DeviceDescriptor::default()))?;
    // The picture drawn 24 pixels wide and 28 tall, 4 and 2 from the edges.
    let rect = [4.0, 2.0, 24.0, 28.0];
    for method in Method::ALL.into_iter().filter(|m| *m != Method::Nearest) {
        let resample = Resample {
            method,
            ..Resample::default()
        };
        let rows = render_resample(&device, &queue, resample, &[160; 64], rect)?;
        for (y, row) in rows.iter().enumerate() {
            for (x, &red) in row.iter().enumerate() {
                let inside = (4..28).contains(&x) && (2..30).contains(&y);
                let expected = if inside { 160 } else { 0 };
                ensure!(
                    red.abs_diff(expected) <= 1,
                    "{method:?} at {x}, {y}: {red}, expected {expected}"
                );
            }
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires a physical DX12 adapter"]
fn gpu_resampling_methods_shape_edges_their_own_way() -> Result<()> {
    use crate::resample::{Method, Resample};
    let instance = Instance::new(InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&RequestAdapterOptions::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&DeviceDescriptor::default()))?;
    let rect = [0.0, 0.0, 32.0, 32.0];
    let render = |method, luma: &[u8; 64]| {
        let resample = Resample {
            method,
            ..Resample::default()
        };
        render_resample(&device, &queue, resample, luma, rect)
    };

    // A vertical edge: four black columns, then four white ones, drawn four
    // times larger. Bilinear ramps across the edge; the kernels with
    // negative lobes ring a little past it, and FSR keeps it steep.
    let edge: [u8; 64] = std::array::from_fn(|i| if i % 8 < 4 { 0 } else { 255 });
    let bilinear = render(Method::Bilinear, &edge)?;
    let ramp: Vec<_> = bilinear[16][12..20].to_vec();
    ensure!(
        ramp.windows(2).all(|pair| pair[0] <= pair[1]) && ramp[0] < 40 && ramp[7] > 215,
        "bilinear ramp {ramp:?}"
    );
    ensure!(
        bilinear[16][15].abs_diff(96) <= 6 && bilinear[16][16].abs_diff(159) <= 6,
        "bilinear middle {:?}",
        &bilinear[16][12..20]
    );
    for method in [Method::Bicubic, Method::Lanczos, Method::Fsr] {
        let rows = render(method, &edge)?;
        ensure!(
            rows[16][..6].iter().all(|&red| red <= 8)
                && rows[16][26..].iter().all(|&red| red >= 247),
            "{method:?} far from the edge: {:?}",
            rows[16]
        );
        ensure!(
            rows[16][14] < bilinear[16][14] + 4 && rows[16][17] + 4 > bilinear[16][17],
            "{method:?} is softer than bilinear: {:?} vs {:?}",
            &rows[16][12..20],
            &bilinear[16][12..20]
        );
    }

    // A white triangle below a 45° staircase. Nearest neighbour keeps the
    // steps; the pixel-art methods cut the corner of each step, which
    // takes the corner nearest the edge to black, and keep flat areas.
    let stairs: [u8; 64] = std::array::from_fn(|i| if i % 8 <= i / 8 { 255 } else { 0 });
    for method in [Method::Xbrz, Method::ScaleFx] {
        let rows = render(method, &stairs)?;
        ensure!(
            rows[31][0] == 255 && rows[0][31] == 0 && rows[20][4] == 255 && rows[4][20] == 0,
            "{method:?} changed flat areas"
        );
        // Source pixel (4, 4) is a white step; its top right corner sticks
        // out into the black.
        let corner = rows[16][19];
        let center = rows[18][17];
        ensure!(
            center == 255 && corner < 128,
            "{method:?} kept the step: corner {corner}, center {center}"
        );
        // Every pixel on the edge is black, white or between them, with
        // the edge kept on its diagonal.
        let below = (0..32).all(|y| (0..32).all(|x| x + 6 > y || rows[y][x] == 255));
        let above = (0..32).all(|y| (0..32).all(|x| x < y + 10 || rows[y][x] == 0));
        ensure!(below && above, "{method:?} moved the edge");
    }
    Ok(())
}

#[test]
#[ignore = "requires a physical DX12 adapter"]
fn gpu_fxaa_softens_stair_steps_and_keeps_flat_areas() -> Result<()> {
    use crate::resample::{Method, Resample};
    let instance = Instance::new(InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&RequestAdapterOptions::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&DeviceDescriptor::default()))?;
    let rect = [0.0, 0.0, 32.0, 32.0];
    // A shallow edge, white below black, that steps down one line halfway
    // across: the stair step FXAA is for.
    let stairs: [u8; 64] = std::array::from_fn(|i| {
        let (x, y) = (i % 8, i / 8);
        if y >= 3 + x / 4 { 255 } else { 0 }
    });
    let intermediate = |rows: &[[u8; 32]; 32]| {
        rows.iter()
            .flatten()
            .filter(|&&red| (16..240).contains(&red))
            .count()
    };
    // Nearest neighbour through the resampling passes stays nearest.
    let plain = render_resample(&device, &queue, Resample::default(), &stairs, rect)?;
    ensure!(
        intermediate(&plain) == 0,
        "nearest without FXAA blended: {plain:?}"
    );
    for method in [Method::Nearest, Method::Bilinear, Method::Fsr] {
        let resample = Resample {
            method,
            fxaa: true,
            ..Resample::default()
        };
        let rows = render_resample(&device, &queue, resample, &stairs, rect)?;
        // Away from the edge the picture is untouched.
        ensure!(
            rows[..8].iter().flatten().all(|&red| red <= 8)
                && rows[24..].iter().flatten().all(|&red| red >= 247),
            "{method:?} with FXAA changed flat areas"
        );
        // Near the step, pixels blend between black and white.
        let blended = intermediate(&rows);
        let without = render_resample(
            &device,
            &queue,
            Resample {
                fxaa: false,
                ..resample
            },
            &stairs,
            rect,
        )?;
        ensure!(
            blended > intermediate(&without),
            "{method:?} with FXAA blended {blended} pixels, without {}",
            intermediate(&without)
        );
    }
    Ok(())
}

#[test]
#[ignore = "requires a physical DX12 adapter"]
fn gpu_a_picture_drawn_smaller_averages_what_each_pixel_covers() -> Result<()> {
    use crate::resample::{Method, Resample};
    let instance = Instance::new(InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&RequestAdapterOptions::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&DeviceDescriptor::default()))?;
    // One-pixel black and white columns, drawn at half their width: each
    // screen pixel covers one of each, so it should be their gray average
    // rather than whichever column it happened to land on.
    let columns: [u8; 64] = std::array::from_fn(|i| if i % 2 == 0 { 255 } else { 0 });
    let half_width = [0.0, 0.0, 4.0, 8.0];
    for method in [
        Method::Nearest,
        Method::Bilinear,
        Method::Bicubic,
        Method::Lanczos,
    ] {
        let resample = Resample {
            method,
            ..Resample::default()
        };
        let rows = render_resample(&device, &queue, resample, &columns, half_width)?;
        // Bicubic and Lanczos stretch past the picture's edge, which repeats
        // its last column, so only the middle columns are an even mix.
        let middle = if method.kernel() >= 2.0 { 1..3 } else { 0..4 };
        for row in &rows[..8] {
            ensure!(
                row[middle.clone()]
                    .iter()
                    .all(|&red| red.abs_diff(128) <= 16),
                "{method:?} skipped columns: {:?}",
                &row[..4]
            );
        }
    }
    // A fine checkerboard at a quarter of its size turns an even gray.
    let checks: [u8; 64] = std::array::from_fn(|i| if (i % 8 + i / 8) % 2 == 0 { 255 } else { 0 });
    let quarter = [0.0, 0.0, 4.0, 4.0];
    let rows = render_resample(&device, &queue, Resample::default(), &checks, quarter)?;
    ensure!(
        rows[..4]
            .iter()
            .all(|row| row[..4].iter().all(|&red| red.abs_diff(128) <= 4)),
        "nearest checkerboard: {:?}",
        &rows[..4]
    );
    // Enlarged, nearest keeps its sharp blocks.
    let rows = render_resample(
        &device,
        &queue,
        Resample::default(),
        &checks,
        [0.0, 0.0, 32.0, 32.0],
    )?;
    ensure!(
        rows.iter().flatten().all(|&red| red <= 2 || red >= 253),
        "nearest enlarged blended"
    );
    Ok(())
}

/// A full-range NV12 source and the look passes that draw it.
struct LookRig {
    device: Device,
    queue: Queue,
    mode: Mode,
    uniform: Buffer,
    textures: UploadTextures,
    passes: look_pass::LookPasses,
}

impl LookRig {
    const FORMAT: TextureFormat = TextureFormat::Rgba8Unorm;

    /// An 8 × 8 source.
    fn new() -> Result<Self> {
        Self::sized(8, 8)
    }

    fn sized(width: u32, height: u32) -> Result<Self> {
        let instance = Instance::new(InstanceDescriptor::new_without_display_handle());
        let adapter =
            pollster::block_on(instance.request_adapter(&RequestAdapterOptions::default()))?;
        let (device, queue) =
            pollster::block_on(adapter.request_device(&DeviceDescriptor::default()))?;
        let mode = Mode {
            width,
            height,
            packing: Packing::Nv12,
            rate: Rate::new(60, 1)?,
            color: SourceColor {
                range: Range::Full,
                matrix: Matrix::Bt601,
                ..Default::default()
            },
            pixel_aspect: Some((1, 1)),
        };
        let pipeline = video_pipeline(&device, Self::FORMAT);
        let uniform = video_uniform_buffer(&device);
        let textures =
            UploadTextures::new(&device, &pipeline, &uniform, &mode, &VideoLut::new(&device));
        let passes = look_pass::LookPasses::new(&device, Self::FORMAT);
        Ok(Self {
            device,
            queue,
            mode,
            uniform,
            textures,
            passes,
        })
    }

    /// Draws a gray 8 × 8 frame of `luma` through `look` into 32 × 32
    /// pixels and reads back RGB.
    fn frame(&mut self, look: &crate::look::Look, luma: &[u8; 64]) -> Result<Vec<Vec<[u8; 3]>>> {
        self.draw(look, luma, &[128; 32], (32, 32))
    }

    /// Draws an NV12 frame through `look` into `width` × `height` pixels
    /// and reads back RGB rows.
    fn draw(
        &mut self,
        look: &crate::look::Look,
        luma: &[u8],
        chroma: &[u8],
        (width, height): (u32, u32),
    ) -> Result<Vec<Vec<[u8; 3]>>> {
        self.textures.planes[0].upload(&self.queue, luma);
        self.textures.planes[1].upload(&self.queue, chroma);
        let (source_width, source_height) = (self.mode.width, self.mode.height);
        let grid = look.grid(source_width, source_height);
        let rect = [0.0, 0.0, width as f32, height as f32];
        let settings = look.uniforms(source_width, source_height, rect, false);
        self.passes
            .prepare(&self.device, &self.queue, grid, look.lut(), &settings);
        let video = uniforms(
            &self.mode,
            &self.mode.color,
            grid.0,
            grid.1,
            Scaling::Stretch,
            &Picture::default(),
            false,
        );
        self.queue
            .write_buffer(&self.uniform, 0, bytemuck::bytes_of(&video));
        let target = self.device.create_texture(&TextureDescriptor {
            label: Some("look validation target"),
            size: Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format: Self::FORMAT,
            usage: TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = target.create_view(&Default::default());
        let mut encoder = self.device.create_command_encoder(&Default::default());
        self.passes.encode(&mut encoder, &self.textures.bind);
        let (draw, inputs) = self.passes.draw().context("no look passes")?;
        offscreen(&mut encoder, &view, draw, inputs);
        let stride = COPY_BYTES_PER_ROW_ALIGNMENT.max(width * 4);
        let readback = self.device.create_buffer(&BufferDescriptor {
            label: Some("look validation readback"),
            size: u64::from(stride * height),
            usage: BufferUsages::COPY_DST | BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        encoder.copy_texture_to_buffer(
            target.as_image_copy(),
            TexelCopyBufferInfo {
                buffer: &readback,
                layout: TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(stride),
                    rows_per_image: Some(height),
                },
            },
            target.size(),
        );
        let work = self.queue.submit([encoder.finish()]);
        let (send, receive) = std::sync::mpsc::sync_channel(1);
        let slice = readback.slice(..);
        slice.map_async(MapMode::Read, move |result| {
            let _ = send.try_send(result);
        });
        self.device.poll(PollType::Wait {
            submission_index: Some(work),
            timeout: Some(Duration::from_secs(5)),
        })?;
        receive
            .recv_timeout(Duration::from_secs(5))
            .context("GPU pixel readback timeout")??;
        let bytes = slice.get_mapped_range()?;
        Ok((0..height as usize)
            .map(|y| {
                (0..width as usize)
                    .map(|x| {
                        let at = y * stride as usize + x * 4;
                        [bytes[at], bytes[at + 1], bytes[at + 2]]
                    })
                    .collect()
            })
            .collect())
    }
}

/// An LCD look over the 8 × 8 test source, one cell per source pixel.
fn test_lcd(screen: crate::lcd::Screen) -> crate::lcd::Lcd {
    crate::lcd::Lcd {
        lines: crate::lcd::Lines::Source,
        ..crate::lcd::Lcd::for_screen(screen)
    }
}

#[test]
#[ignore = "requires a physical DX12 adapter"]
fn gpu_lcd_grid_darkens_pixel_edges_and_keeps_centers() -> Result<()> {
    use crate::lcd::Screen;
    use crate::look::Look;
    let mut rig = LookRig::new()?;
    let mut flat = |lcd| rig.frame(&Look::Lcd(lcd), &[160; 64]);
    let lcd = crate::lcd::Lcd {
        grid: 100,
        spacing: 25,
        subpixels: false,
        ..test_lcd(Screen::Generic)
    };
    let rows = flat(lcd)?;
    // Each source pixel covers target pixels 4n to 4n + 3: the middle two
    // keep the color, the outer two take half the grid line.
    for (x, y) in [(5, 5), (17, 18), (30, 29)] {
        let [red, green, blue] = rows[y][x];
        ensure!(
            red.abs_diff(160) <= 1 && green == red && blue == red,
            "center {x}, {y}: {:?}",
            rows[y][x]
        );
    }
    let center = rows[17][17][0];
    let edge = rows[17][16][0];
    let corner = rows[16][16][0];
    ensure!(
        edge + 20 < center && corner + 10 < edge,
        "center {center}, edge {edge}, corner {corner}"
    );
    // Without a grid every pixel keeps the color.
    let rows = flat(crate::lcd::Lcd { grid: 0, ..lcd })?;
    ensure!(
        rows.iter().flatten().all(|rgb| rgb[0].abs_diff(160) <= 1),
        "no grid changed the picture"
    );
    Ok(())
}

#[test]
#[ignore = "requires a physical DX12 adapter"]
fn gpu_game_boy_maps_to_four_shades_over_a_pale_panel() -> Result<()> {
    use crate::lcd::Screen;
    use crate::look::Look;
    let mut rig = LookRig::new()?;
    // Four columns of each level: black, dark gray, light gray, white.
    let levels = [0u8, 90, 170, 255];
    let luma: [u8; 64] = std::array::from_fn(|i| levels[i % 8 / 2]);
    let lcd = test_lcd(Screen::GameBoy);
    let rows = rig.frame(&Look::Lcd(lcd), &luma)?;
    let (shades, background) = Screen::GameBoy.shades();
    for (index, shade) in shades.iter().enumerate() {
        let x = index * 8 + 2;
        let expected = shade.map(|value| (value * 255.0).round() as u8);
        let got = rows[17][x];
        ensure!(
            got.iter().zip(expected).all(|(a, b)| a.abs_diff(b) <= 2),
            "shade {index}: {got:?}, expected {expected:?}"
        );
    }
    // Between dark pixels the grid shows the pale panel, so their edges are
    // lighter than their centers.
    let edge = rows[16][2];
    ensure!(
        edge[1] > rows[17][2][1] + 20,
        "edge {edge:?} center {:?}",
        rows[17][2]
    );
    let panel = background.map(|value| (value * 255.0) as u8);
    ensure!(edge[1] < panel[1], "edge {edge:?} panel {panel:?}");
    Ok(())
}

#[test]
#[ignore = "requires a physical DX12 adapter"]
fn gpu_lcd_ghosting_keeps_a_share_of_the_previous_frame() -> Result<()> {
    use crate::lcd::Screen;
    use crate::look::Look;
    let mut rig = LookRig::new()?;
    let lcd = crate::lcd::Lcd {
        grid: 0,
        subpixels: false,
        ..test_lcd(Screen::Generic)
    };
    // Clean motion: black follows white at once.
    rig.frame(&Look::Lcd(lcd), &[255; 64])?;
    let rows = rig.frame(&Look::Lcd(lcd), &[0; 64])?;
    ensure!(rows[10][10][0] == 0, "clean motion left {:?}", rows[10][10]);
    // Half the light stays for a frame: 50% linear light encodes as 188.
    // The first frame after the textures are made starts without a trail.
    let mut rig = LookRig::new()?;
    let trails = Look::Lcd(crate::lcd::Lcd {
        ghosting: 50,
        ..lcd
    });
    rig.frame(&trails, &[255; 64])?;
    let rows = rig.frame(&trails, &[0; 64])?;
    ensure!(
        rows[10][10][0].abs_diff(188) <= 2,
        "trail {:?}",
        rows[10][10]
    );
    let rows = rig.frame(&trails, &[0; 64])?;
    ensure!(
        rows[10][10][0].abs_diff(137) <= 2,
        "second frame {:?}",
        rows[10][10]
    );
    Ok(())
}

/// Full-range BT.601 NV12 planes for a `width` × `height` picture.
fn nv12(width: u32, height: u32, rgb: impl Fn(u32, u32) -> [u8; 3]) -> (Vec<u8>, Vec<u8>) {
    let yuv = |[r, g, b]: [u8; 3]| {
        let [r, g, b] = [r, g, b].map(f32::from);
        let y = 0.299 * r + 0.587 * g + 0.114 * b;
        [y, (b - y) / 1.772 + 128.0, (r - y) / 1.402 + 128.0]
    };
    let mut luma = Vec::new();
    for y in 0..height {
        for x in 0..width {
            luma.push(yuv(rgb(x, y))[0].round().clamp(0.0, 255.0) as u8);
        }
    }
    let mut chroma = Vec::new();
    for y in (0..height).step_by(2) {
        for x in (0..width).step_by(2) {
            let [_, u, v] = yuv(rgb(x, y));
            chroma.push(u.round().clamp(0.0, 255.0) as u8);
            chroma.push(v.round().clamp(0.0, 255.0) as u8);
        }
    }
    (luma, chroma)
}

#[test]
#[ignore = "requires a physical DX12 adapter"]
fn gpu_lut_grades_by_strength_and_domain() -> Result<()> {
    use crate::grade::{Grade, Lut, Preset};
    use crate::look::Look;
    use std::sync::Arc;
    let mut rig = LookRig::new()?;
    let (luma, chroma) = nv12(8, 8, |_, _| [255, 0, 0]);
    let grade = |strength| Grade {
        preset: Preset::File,
        strength,
        ..Grade::default()
    };
    let swap = Arc::new(Lut::from_fn(2, |[r, g, b]| [b, g, r]));
    let center = |rows: Vec<Vec<[u8; 3]>>| rows[17][17];
    // The table swaps red and blue, all of it or half.
    let full = center(rig.draw(
        &Look::Grade(grade(100), Arc::clone(&swap)),
        &luma,
        &chroma,
        (32, 32),
    )?);
    ensure!(
        full[0] <= 2 && full[1] <= 2 && full[2] >= 253,
        "full strength {full:?}"
    );
    let half = center(rig.draw(
        &Look::Grade(grade(50), Arc::clone(&swap)),
        &luma,
        &chroma,
        (32, 32),
    )?);
    ensure!(
        half[0].abs_diff(128) <= 3 && half[2].abs_diff(128) <= 3,
        "half strength {half:?}"
    );
    let none = center(rig.draw(&Look::Grade(grade(0), swap), &luma, &chroma, (32, 32))?);
    ensure!(none[0] >= 253 && none[2] <= 2, "no strength {none:?}");
    // A table over 0 to 2 reads white halfway along.
    let wide = Lut {
        domain: [[0.0; 3], [2.0; 3]],
        ..Lut::from_fn(2, |rgb| rgb)
    };
    let gray = center(rig.frame(&Look::Grade(grade(100), Arc::new(wide)), &[255; 64])?);
    ensure!(
        gray.iter().all(|c| c.abs_diff(128) <= 2),
        "wide domain {gray:?}"
    );
    // Black and white turns red to gray.
    let preset = Grade {
        preset: Preset::BlackAndWhite,
        ..Grade::default()
    };
    let lut = preset.lut().map_err(anyhow::Error::msg)?;
    let gray = center(rig.draw(&Look::Grade(preset, lut), &luma, &chroma, (32, 32))?);
    ensure!(
        gray[0] == gray[1] && gray[1] == gray[2] && gray[0] > 60,
        "black and white {gray:?}"
    );
    Ok(())
}

#[test]
#[ignore = "requires a physical DX12 adapter"]
fn gpu_artistic_styles_change_color_their_own_way() -> Result<()> {
    use crate::art::{Art, Palette, Pattern, Style, Tint};
    use crate::look::Look;
    let mut rig = LookRig::new()?;
    let art = |style| Art {
        lines: crate::lcd::Lines::Source,
        ..Art::for_style(style)
    };
    // Posterize to two tones rounds each gray to black or white.
    let two = Look::Art(Art {
        levels: 2,
        ..art(Style::Posterize)
    });
    ensure!(rig.frame(&two, &[100; 64])?[17][17] == [0; 3], "dark gray");
    ensure!(
        rig.frame(&two, &[160; 64])?[17][17] == [255; 3],
        "light gray"
    );

    // Middle gray dithered to two tones with a 2 × 2 pattern: half of the
    // pixels white, in a checkerboard.
    let dither = Look::Art(Art {
        pattern: Pattern::Two,
        ..art(Style::Dither)
    });
    let rows = rig.frame(&dither, &[128; 64])?;
    let cells: Vec<u8> = (0..8)
        .flat_map(|y| (0..8).map(move |x| (x, y)))
        .map(|(x, y)| rows[y * 4 + 2][x * 4 + 2][0])
        .collect();
    ensure!(
        cells.iter().all(|&c| c == 0 || c == 255)
            && cells.iter().filter(|&&c| c == 255).count() == 32,
        "dither {cells:?}"
    );
    ensure!(
        cells[0] != cells[1] && cells[0] != cells[8],
        "not a checkerboard"
    );

    // Red takes the nearest CGA color, magenta.
    let (luma, chroma) = nv12(8, 8, |_, _| [255, 0, 0]);
    let cga = Look::Art(Art {
        palette: Palette::Cga,
        dither: false,
        ..art(Style::Palette)
    });
    let magenta = rig.draw(&cga, &luma, &chroma, (32, 32))?[17][17];
    ensure!(
        magenta[0] >= 253 && magenta[1].abs_diff(85) <= 2 && magenta[2] >= 253,
        "palette {magenta:?}"
    );

    // White on an amber monochrome screen is the amber itself.
    let amber = Look::Art(Art {
        tint: Tint::Amber,
        ..art(Style::Monochrome)
    });
    let color = rig.frame(&amber, &[255; 64])?[17][17];
    let expected = Art {
        tint: Tint::Amber,
        ..Art::default()
    }
    .tint_color()
    .map(|c| (c * 255.0).round() as u8);
    ensure!(
        color.iter().zip(expected).all(|(a, b)| a.abs_diff(b) <= 2),
        "amber {color:?}, expected {expected:?}"
    );

    // A cartoon outlines an edge and leaves flat areas alone.
    let edge: [u8; 64] = std::array::from_fn(|i| if i % 8 < 4 { 0 } else { 255 });
    let rows = rig.frame(&Look::Art(art(Style::Cartoon)), &edge)?;
    let outline = rows[17][17][0];
    let flat = rows[17][29][0];
    ensure!(
        flat == 255 && outline < 120,
        "outline {outline}, flat {flat}"
    );
    Ok(())
}
