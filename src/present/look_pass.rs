//! GPU passes for the filters that draw the game's own pixels: decode the
//! video at one texel per game pixel, treat its color and keep a share of
//! the previous frame there, then draw the pixels into the target.

use std::sync::Arc;

use wgpu::*;

use super::{offscreen, resample_pass::pipeline, video_pipeline};
use crate::grade::Lut;
use crate::look::Uniforms;

/// Room for 10-bit sources, and linear light without banding.
const FORMAT: TextureFormat = TextureFormat::Rgba16Float;

pub(super) struct LookPasses {
    decode: RenderPipeline,
    grade: RenderPipeline,
    draw: RenderPipeline,
    settings: Buffer,
    /// The 3D LUT on the GPU and the table it holds; an identity table
    /// until a LUT is used.
    table: TextureView,
    table_source: Option<Arc<Lut>>,
    sampler: Sampler,
    targets: Option<Targets>,
    /// Whether the newest frame was graded since the textures were made,
    /// so the next one can keep part of it.
    primed: bool,
}

/// Textures sized for one grid of game pixels.
struct Targets {
    grid: (u32, u32),
    decoded: TextureView,
    /// The treated picture for two frames in turn: the newest, and the one
    /// before it that the newest keeps a share of.
    frames: [TextureView; 2],
    /// Which of `frames` holds the newest frame.
    newest: usize,
    /// Inputs for grading into each frame.
    grade: [BindGroup; 2],
    /// Inputs for drawing with each frame as the newest.
    draw: [BindGroup; 2],
}

impl LookPasses {
    pub fn new(device: &Device, format: TextureFormat) -> Self {
        let shader = device.create_shader_module(include_wgsl!("../look.wgsl"));
        Self {
            table: table_texture(device, None, &Lut::from_fn(2, |rgb| rgb)),
            table_source: None,
            sampler: device.create_sampler(&SamplerDescriptor {
                label: Some("look LUT"),
                mag_filter: FilterMode::Linear,
                min_filter: FilterMode::Linear,
                ..Default::default()
            }),
            decode: video_pipeline(device, FORMAT),
            grade: pipeline(device, &shader, "grade", FORMAT, "PlayPort look grade"),
            draw: pipeline(device, &shader, "draw", format, "PlayPort look"),
            settings: device.create_buffer(&BufferDescriptor {
                label: Some("look settings"),
                size: std::mem::size_of::<Uniforms>() as u64,
                usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            targets: None,
            primed: false,
        }
    }

    /// Sizes the textures for this grid, uploads `lut` when it is a new
    /// table, and writes the frame's settings. Returns true when the
    /// textures are new and hold no frame yet.
    pub fn prepare(
        &mut self,
        device: &Device,
        queue: &Queue,
        grid: (u32, u32),
        lut: Option<&Arc<Lut>>,
        settings: &Uniforms,
    ) -> bool {
        if let Some(lut) = lut
            && !self
                .table_source
                .as_ref()
                .is_some_and(|held| Arc::ptr_eq(held, lut))
        {
            self.table = table_texture(device, Some(queue), lut);
            self.table_source = Some(Arc::clone(lut));
            // The grading inputs bind the old table.
            self.targets = None;
        }
        let grid = (grid.0.max(1), grid.1.max(1));
        let fresh = self.targets.as_ref().is_none_or(|t| t.grid != grid);
        if fresh {
            self.targets = Some(Targets::new(device, self, grid));
            self.primed = false;
        }
        let mut settings = *settings;
        if !self.primed {
            settings.options[2] = 1.0;
        }
        queue.write_buffer(&self.settings, 0, bytemuck::bytes_of(&settings));
        fresh
    }

    /// Replaces the draw settings, as for a screenshot drawn at another size.
    pub fn write_settings(&self, queue: &Queue, settings: &Uniforms) {
        queue.write_buffer(&self.settings, 0, bytemuck::bytes_of(settings));
    }

    /// Frees the textures while no look filter is on. A LUT stays, so
    /// switching back to it needs no upload.
    pub fn release(&mut self) {
        self.targets = None;
        self.primed = false;
    }

    /// Records the passes that turn the current video into a new frame of
    /// game pixels. `video` binds the captured planes, with settings that
    /// decode at the grid size, gamma encoded.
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
            &self.grade,
            &targets.grade[newest],
        );
        self.primed = true;
    }

    /// The pipeline and inputs that draw the picture into a target.
    pub fn draw(&self) -> Option<(&RenderPipeline, &BindGroup)> {
        self.targets
            .as_ref()
            .map(|t| (&self.draw, &t.draw[t.newest]))
    }
}

impl Targets {
    fn new(device: &Device, passes: &LookPasses, grid: (u32, u32)) -> Self {
        let texture = |label| {
            device
                .create_texture(&TextureDescriptor {
                    label: Some(label),
                    size: Extent3d {
                        width: grid.0,
                        height: grid.1,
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
        let decoded = texture("look decoded picture");
        let frames = [texture("look frame"), texture("look frame")];
        let bind = |pipeline: &RenderPipeline, entries: &[(u32, BindingResource<'_>)]| {
            let entries: Vec<_> = entries
                .iter()
                .map(|(binding, resource)| BindGroupEntry {
                    binding: *binding,
                    resource: resource.clone(),
                })
                .collect();
            device.create_bind_group(&BindGroupDescriptor {
                label: Some("look inputs"),
                layout: &pipeline.get_bind_group_layout(0),
                entries: &entries,
            })
        };
        let view = BindingResource::TextureView;
        let settings = passes.settings.as_entire_binding();
        let grade = |newest: usize| {
            bind(
                &passes.grade,
                &[
                    (0, view(&decoded)),
                    (1, view(&frames[newest ^ 1])),
                    (2, settings.clone()),
                    (4, view(&passes.table)),
                    (5, BindingResource::Sampler(&passes.sampler)),
                ],
            )
        };
        let draw = |newest: usize| {
            bind(
                &passes.draw,
                &[(2, settings.clone()), (3, view(&frames[newest]))],
            )
        };
        Self {
            grid,
            grade: [grade(0), grade(1)],
            draw: [draw(0), draw(1)],
            decoded,
            frames,
            newest: 1,
        }
    }
}

/// A 3D texture for `lut`, 10 bits per channel, filled through `queue`
/// when one is given. The placeholder made before any LUT is used is left
/// empty: the shader does not read it.
pub(super) fn table_texture(device: &Device, queue: Option<&Queue>, lut: &Lut) -> TextureView {
    let size = lut.size as u32;
    let extent = Extent3d {
        width: size,
        height: size,
        depth_or_array_layers: size,
    };
    let texture = device.create_texture(&TextureDescriptor {
        label: Some("look LUT"),
        size: extent,
        mip_level_count: 1,
        sample_count: 1,
        dimension: TextureDimension::D3,
        format: TextureFormat::Rgb10a2Unorm,
        usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
        view_formats: &[],
    });
    if let Some(queue) = queue {
        let quantize = |value: f32| (value.clamp(0.0, 1.0) * 1023.0).round() as u32;
        let texels: Vec<u8> = lut
            .entries
            .iter()
            .flat_map(|[r, g, b]| {
                (quantize(*r) | quantize(*g) << 10 | quantize(*b) << 20 | 3 << 30).to_le_bytes()
            })
            .collect();
        queue.write_texture(
            texture.as_image_copy(),
            &texels,
            TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(size * 4),
                rows_per_image: Some(size),
            },
            extent,
        );
    }
    texture.create_view(&Default::default())
}
