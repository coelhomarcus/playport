//! GPU passes for the CRT simulation: decode the video into linear light,
//! reduce it to the simulated grid, blur that for halation, then draw the
//! tube over the window.

use wgpu::{util::DeviceExt, *};

use super::{crt_pipeline, fullscreen_pipeline, offscreen, video_pipeline};
use crate::crt::{Crt, Uniforms};

/// Linear light needs more than 8 bits to keep dark gradients smooth.
const FORMAT: TextureFormat = TextureFormat::Rgba16Float;
/// Distance between halation blur taps, in simulated pixels.
const HALATION_SPREAD: f32 = 2.0;

pub(super) struct CrtPasses {
    decode: RenderPipeline,
    signal: RenderPipeline,
    blur: RenderPipeline,
    draw: RenderPipeline,
    signal_settings: Buffer,
    settings: Buffer,
    sampler: Sampler,
    targets: Option<Targets>,
}

/// Textures sized for one source and simulated grid.
struct Targets {
    source: (u32, u32),
    grid: (u32, u32),
    decoded: TextureView,
    /// The picture at the simulated grid for two frames in turn, so the
    /// rolling scan can fade out the previous one.
    frames: [TextureView; 2],
    /// Which of `frames` holds the newest frame.
    newest: usize,
    /// A blur scratch target and the blurred halation.
    halation: [TextureView; 2],
    signal: BindGroup,
    /// Horizontal blur of each frame, then the vertical blur.
    blur: [BindGroup; 3],
    /// Inputs for drawing with each frame as the newest.
    draw: [BindGroup; 2],
}

impl CrtPasses {
    pub fn new(device: &Device, format: TextureFormat) -> Self {
        let signal = device.create_shader_module(include_wgsl!("../crt_signal.wgsl"));
        let blur = device.create_shader_module(include_wgsl!("../backdrop.wgsl"));
        let uniform = |label, size| {
            device.create_buffer(&BufferDescriptor {
                label: Some(label),
                size,
                usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        Self {
            decode: video_pipeline(device, FORMAT),
            signal: fullscreen_pipeline(device, FORMAT, &signal, "CRT signal", None),
            blur: fullscreen_pipeline(device, FORMAT, &blur, "CRT halation", None),
            draw: crt_pipeline(device, format),
            signal_settings: uniform("CRT signal settings", 16),
            settings: uniform("CRT settings", std::mem::size_of::<Uniforms>() as u64),
            sampler: device.create_sampler(&SamplerDescriptor {
                label: Some("CRT"),
                mag_filter: FilterMode::Linear,
                min_filter: FilterMode::Linear,
                ..Default::default()
            }),
            targets: None,
        }
    }

    /// Sizes the textures for this source and writes the frame's settings.
    /// Returns true when the textures are new and hold no frame yet.
    pub fn prepare(
        &mut self,
        device: &Device,
        queue: &Queue,
        crt: Crt,
        source: (u32, u32),
        settings: &Uniforms,
    ) -> bool {
        let grid = crt.grid(source.0, source.1);
        let fresh = self
            .targets
            .as_ref()
            .is_none_or(|t| t.source != source || t.grid != grid);
        if fresh {
            self.targets = Some(Targets::new(device, self, source, grid));
        }
        queue.write_buffer(
            &self.signal_settings,
            0,
            bytemuck::cast_slice(&crt.signal_uniforms(source.0, source.1)),
        );
        queue.write_buffer(&self.settings, 0, bytemuck::bytes_of(settings));
        fresh
    }

    /// Replaces the draw settings, as for a screenshot drawn at another size.
    pub fn write_settings(&self, queue: &Queue, settings: &Uniforms) {
        queue.write_buffer(&self.settings, 0, bytemuck::bytes_of(settings));
    }

    /// Frees the textures while the simulation is off.
    pub fn release(&mut self) {
        self.targets = None;
    }

    /// Records the passes that turn the current video into a new frame on
    /// the simulated grid. The frame before it is kept for the rolling scan.
    /// `video` binds the captured planes, with settings that decode at the
    /// source size into linear light.
    pub fn encode(&mut self, encoder: &mut CommandEncoder, video: &BindGroup) {
        let Some(targets) = &mut self.targets else {
            return;
        };
        targets.newest ^= 1;
        let newest = targets.newest;
        offscreen(encoder, &targets.decoded, &self.decode, video);
        offscreen(
            encoder,
            &targets.frames[newest],
            &self.signal,
            &targets.signal,
        );
        offscreen(
            encoder,
            &targets.halation[0],
            &self.blur,
            &targets.blur[newest],
        );
        offscreen(encoder, &targets.halation[1], &self.blur, &targets.blur[2]);
    }

    /// The pipeline and inputs that draw the tube into a target.
    pub fn draw(&self) -> Option<(&RenderPipeline, &BindGroup)> {
        self.targets
            .as_ref()
            .map(|t| (&self.draw, &t.draw[t.newest]))
    }
}

impl Targets {
    fn new(device: &Device, passes: &CrtPasses, source: (u32, u32), grid: (u32, u32)) -> Self {
        let texture = |label, (width, height): (u32, u32)| {
            device
                .create_texture(&TextureDescriptor {
                    label: Some(label),
                    size: Extent3d {
                        width,
                        height,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: TextureDimension::D2,
                    format: FORMAT,
                    usage: TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                })
                .create_view(&Default::default())
        };
        let decoded = texture("CRT decoded picture", source);
        let frames = [
            texture("CRT simulated grid", grid),
            texture("CRT simulated grid", grid),
        ];
        let halation = [
            texture("CRT halation scratch", grid),
            texture("CRT halation", grid),
        ];
        let bind = |pipeline: &RenderPipeline, label, resources: &[BindingResource<'_>]| {
            let entries: Vec<_> = resources
                .iter()
                .enumerate()
                .map(|(binding, resource)| BindGroupEntry {
                    binding: binding as u32,
                    resource: resource.clone(),
                })
                .collect();
            device.create_bind_group(&BindGroupDescriptor {
                label: Some(label),
                layout: &pipeline.get_bind_group_layout(0),
                entries: &entries,
            })
        };
        let blur_step = |step: [f32; 2]| {
            device.create_buffer_init(&util::BufferInitDescriptor {
                label: Some("CRT halation step"),
                contents: bytemuck::cast_slice(&[step[0], step[1], 1.0, 0.0]),
                usage: BufferUsages::UNIFORM,
            })
        };
        let horizontal = blur_step([HALATION_SPREAD / grid.0 as f32, 0.0]);
        let vertical = blur_step([0.0, HALATION_SPREAD / grid.1 as f32]);
        let sampler = BindingResource::Sampler(&passes.sampler);
        let blur = |source: &TextureView, step: &Buffer| {
            bind(
                &passes.blur,
                "CRT halation inputs",
                &[
                    BindingResource::TextureView(source),
                    sampler.clone(),
                    step.as_entire_binding(),
                ],
            )
        };
        let draw = |newest: usize| {
            bind(
                &passes.draw,
                "CRT inputs",
                &[
                    BindingResource::TextureView(&frames[newest]),
                    BindingResource::TextureView(&frames[newest ^ 1]),
                    BindingResource::TextureView(&halation[1]),
                    sampler.clone(),
                    passes.settings.as_entire_binding(),
                ],
            )
        };
        Self {
            source,
            grid,
            signal: bind(
                &passes.signal,
                "CRT signal inputs",
                &[
                    BindingResource::TextureView(&decoded),
                    sampler.clone(),
                    passes.signal_settings.as_entire_binding(),
                ],
            ),
            blur: [
                blur(&frames[0], &horizontal),
                blur(&frames[1], &horizontal),
                blur(&halation[0], &vertical),
            ],
            draw: [draw(0), draw(1)],
            decoded,
            frames,
            newest: 1,
            halation,
        }
    }
}
