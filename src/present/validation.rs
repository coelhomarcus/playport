use anyhow::{Context, ensure};

use super::*;
use crate::video::{Color as SourceColor, Rate};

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
    let rect = |w, h, scale| uniforms(&mode, &mode.color, w, h, scale, false).rect;
    assert_eq!(rect(1920, 1080, ScaleMode::Stretch), [0., 0., 1920., 1080.]);
    assert_eq!(rect(341, 689, ScaleMode::Stretch), [0., 0., 341., 689.]);
    assert_eq!(rect(1920, 1080, ScaleMode::Fit), [240., 0., 1440., 1080.]);
    assert_eq!(
        rect(640, 360, ScaleMode::OneToOne),
        [-40., -60., 720., 480.]
    );
    Ok(())
}

#[test]
#[ignore = "requires a physical Metal or DX12 adapter"]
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
                let textures = UploadTextures::new(&device, &pipeline, &uniform, &mode);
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
                    ScaleMode::OneToOne,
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
#[ignore = "requires a physical Metal or DX12 adapter"]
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
        let textures = UploadTextures::new(&device, &pipeline, &uniform, &mode);
        let luma = [black, white, 509, 510, 509, 510, 509, 510];
        textures.planes[0].upload(&queue, &p010_words(&luma));
        textures.planes[1].upload(&queue, &p010_words(&[512, 512, 448, 596]));
        let settings = uniforms(&mode, &mode.color, 4, 2, ScaleMode::OneToOne, false);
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
#[ignore = "requires a physical Metal or DX12 adapter"]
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
#[ignore = "requires a physical Metal or DX12 adapter"]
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
    let textures = UploadTextures::new(&device, &pipeline, &uniform, &mode);
    textures.planes[0].upload(&queue, &p010_words(&luma));
    textures.planes[1].upload(&queue, &p010_words(&[512, 512, 448, 740]));
    for &(hlg_to_pq, expected) in cases {
        let mut settings = uniforms(&mode, &mode.color, 4, 2, ScaleMode::OneToOne, false);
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

#[cfg(target_os = "macos")]
mod metal;

#[test]
fn preview_controls_fit_inside_the_window_with_and_without_audio() {
    let ctx = egui::Context::default();
    let textures = ui::configure(&ctx);
    let mut mix = crate::audio::Mix::default();
    let mut page = None;
    let mut open = true;
    let mut fullscreen = false;
    let mut scale = ScaleMode::Fit;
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
            scale: &mut scale,
            fullscreen: &mut fullscreen,
            menu_open: &mut open,
            show_picture: true,
            setup: None,
            mix: with_audio.then_some(&mut mix),
            open_page: &mut page,
        };
        for size in [egui::vec2(1100.0, 690.0), egui::vec2(340.0, 240.0)] {
            let window = egui::Rect::from_min_size(egui::Pos2::ZERO, size);

            // Anchored areas resolve their position from the preceding layout pass.
            for _ in 0..3 {
                let input = egui::RawInput {
                    screen_rect: Some(window),
                    ..Default::default()
                };
                let mut output = ctx.run_ui(input, |root| {
                    ui::preview_modal(root.ctx(), &textures, *controls.language, |ui| {
                        preview_menu(ui, &mut controls)
                    });
                });
                output.textures_delta.clear();
            }
            let panel = ctx
                .memory(|mem| mem.area_rect(egui::Id::unique("preview controls modal")))
                .unwrap();
            assert!(
                window.shrink(10.0).contains_rect(panel),
                "with_audio={with_audio}: {window:?} {panel:?}"
            );
            assert!(panel.center().distance(window.center()) <= 1.0);
        }
    }
}
