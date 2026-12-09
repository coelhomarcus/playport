//! The picture as the window shows it, for a recording: drawn again at a
//! fixed size, turned into NV12 on the GPU and read back without waiting,
//! then handed to the recorder's tap with the capture's arrival time.

use std::sync::{
    Arc,
    atomic::{AtomicU8, Ordering::Relaxed},
};
use std::time::Instant;

use wgpu::*;

use crate::{
    record::VideoTap,
    video::{Color as SourceColor, Matrix, Mode, Packing, Range},
};

/// Read-backs in flight at once; a frame with none free is skipped.
const SLOTS: usize = 3;

const FREE: u8 = 0;
const MAPPING: u8 = 1;
const MAPPED: u8 = 2;
const FAILED: u8 = 3;

struct Slot {
    buffer: Buffer,
    state: Arc<AtomicU8>,
    arrival: Option<Instant>,
}

pub struct RecordPass {
    pub size: (u32, u32),
    /// The mode the recorder sees: NV12, limited-range BT.709.
    mode: Arc<Mode>,
    pub picture_view: TextureView,
    luma: Texture,
    luma_view: TextureView,
    chroma: Texture,
    chroma_view: TextureView,
    luma_pipeline: RenderPipeline,
    chroma_pipeline: RenderPipeline,
    bind: BindGroup,
    /// Bytes per row of both planes in a read-back buffer.
    stride: u32,
    slots: Vec<Slot>,
}

/// The size a recording of the picture is made at: its shape at 1080
/// lines, or at the source's own lines above that, up to 2160, with even
/// sides.
pub fn record_size(shape: [f32; 2], lines: u32) -> (u32, u32) {
    let height = lines.clamp(1080, 2160) & !1;
    let width = ((height as f32 * shape[0] / shape[1].max(1.0)).round() as u32).clamp(2, 3840) & !1;
    (width, height)
}

fn plane(
    device: &Device,
    size: (u32, u32),
    format: TextureFormat,
    usage: TextureUsages,
) -> Texture {
    device.create_texture(&TextureDescriptor {
        label: Some("recording picture"),
        size: Extent3d {
            width: size.0,
            height: size.1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: TextureDimension::D2,
        format,
        usage,
        view_formats: &[],
    })
}

impl RecordPass {
    pub fn new(
        device: &Device,
        queue: &Queue,
        format: TextureFormat,
        size: (u32, u32),
        rate: crate::video::Rate,
    ) -> Self {
        let shader = device.create_shader_module(include_wgsl!("record.wgsl"));
        let target = TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC;
        let picture = plane(
            device,
            size,
            format,
            target | TextureUsages::TEXTURE_BINDING,
        );
        let luma = plane(device, size, TextureFormat::R8Unorm, target);
        let chroma = plane(
            device,
            (size.0 / 2, size.1 / 2),
            TextureFormat::Rg8Unorm,
            target,
        );
        let view = |texture: &Texture| texture.create_view(&Default::default());
        let layout = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("recording conversion"),
            entries: &[
                BindGroupLayoutEntry {
                    binding: 0,
                    visibility: ShaderStages::FRAGMENT,
                    ty: BindingType::Texture {
                        sample_type: TextureSampleType::Float { filterable: true },
                        view_dimension: TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                BindGroupLayoutEntry {
                    binding: 1,
                    visibility: ShaderStages::FRAGMENT,
                    ty: BindingType::Buffer {
                        ty: BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let settings = device.create_buffer(&BufferDescriptor {
            label: Some("recording conversion"),
            size: 16,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut linear = [0u8; 16];
        linear[..4].copy_from_slice(&f32::from(format.is_srgb()).to_le_bytes());
        queue.write_buffer(&settings, 0, &linear);
        let picture_view = view(&picture);
        let bind = device.create_bind_group(&BindGroupDescriptor {
            label: Some("recording conversion"),
            layout: &layout,
            entries: &[
                BindGroupEntry {
                    binding: 0,
                    resource: BindingResource::TextureView(&picture_view),
                },
                BindGroupEntry {
                    binding: 1,
                    resource: settings.as_entire_binding(),
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: Some("recording conversion"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = |entry: &str, format: TextureFormat| {
            device.create_render_pipeline(&RenderPipelineDescriptor {
                label: Some("recording conversion"),
                layout: Some(&pipeline_layout),
                vertex: VertexState {
                    module: &shader,
                    entry_point: Some("vertex"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                fragment: Some(FragmentState {
                    module: &shader,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    targets: &[Some(format.into())],
                }),
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                multiview_mask: None,
                cache: None,
            })
        };
        let stride = size.0.div_ceil(COPY_BYTES_PER_ROW_ALIGNMENT) * COPY_BYTES_PER_ROW_ALIGNMENT;
        let slots = (0..SLOTS)
            .map(|_| Slot {
                buffer: device.create_buffer(&BufferDescriptor {
                    label: Some("recording read-back"),
                    size: u64::from(stride) * u64::from(size.1 + size.1 / 2),
                    usage: BufferUsages::COPY_DST | BufferUsages::MAP_READ,
                    mapped_at_creation: false,
                }),
                state: Arc::new(AtomicU8::new(FREE)),
                arrival: None,
            })
            .collect();
        Self {
            size,
            mode: Arc::new(Mode {
                width: size.0,
                height: size.1,
                packing: Packing::Nv12,
                rate,
                color: SourceColor {
                    range: Range::Limited,
                    matrix: Matrix::Bt709,
                    primaries: Some("BT.709".into()),
                    transfer: Some("BT.709 SDR".into()),
                    ..Default::default()
                },
                pixel_aspect: Some((1, 1)),
            }),
            luma_view: view(&luma),
            chroma_view: view(&chroma),
            picture_view,
            luma,
            chroma,
            luma_pipeline: pipeline("luma", TextureFormat::R8Unorm),
            chroma_pipeline: pipeline("chroma", TextureFormat::Rg8Unorm),
            bind,
            stride,
            slots,
        }
    }

    /// Whether this pass suits a picture of `size` at `rate`.
    pub fn fits(&self, size: (u32, u32), rate: crate::video::Rate) -> bool {
        self.size == size && self.mode.rate == rate
    }

    /// Converts the picture drawn into `picture_view` and copies it out
    /// into a free read-back slot. Returns the slot, or `None` when every
    /// one is still in use.
    pub fn convert(&mut self, encoder: &mut CommandEncoder, arrival: Instant) -> Option<usize> {
        let index = self
            .slots
            .iter()
            .position(|slot| slot.state.load(Relaxed) == FREE)?;
        for (view, pipeline) in [
            (&self.luma_view, &self.luma_pipeline),
            (&self.chroma_view, &self.chroma_pipeline),
        ] {
            let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
                label: Some("recording conversion"),
                color_attachments: &[Some(RenderPassColorAttachment {
                    view,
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
            pass.set_bind_group(0, &self.bind, &[]);
            pass.draw(0..3, 0..1);
        }
        let slot = &mut self.slots[index];
        let rows = self.size.1;
        for (texture, offset, height) in [
            (&self.luma, 0, rows),
            (
                &self.chroma,
                u64::from(self.stride) * u64::from(rows),
                rows / 2,
            ),
        ] {
            encoder.copy_texture_to_buffer(
                texture.as_image_copy(),
                TexelCopyBufferInfo {
                    buffer: &slot.buffer,
                    layout: TexelCopyBufferLayout {
                        offset,
                        bytes_per_row: Some(self.stride),
                        rows_per_image: Some(height),
                    },
                },
                texture.size(),
            );
        }
        slot.arrival = Some(arrival);
        slot.state.store(MAPPING, Relaxed);
        Some(index)
    }

    /// Starts reading back a slot once its copy is submitted.
    pub fn map(&self, index: usize) {
        let state = self.slots[index].state.clone();
        self.slots[index]
            .buffer
            .slice(..)
            .map_async(MapMode::Read, move |result| {
                state.store(if result.is_ok() { MAPPED } else { FAILED }, Relaxed);
            });
    }

    /// Hands every picture read back so far to the tap, in arrival order.
    pub fn collect(&mut self, tap: &VideoTap) {
        let (width, height) = (self.size.0 as usize, self.size.1 as usize);
        let stride = self.stride as usize;
        let mut ready: Vec<usize> = (0..self.slots.len())
            .filter(|&index| matches!(self.slots[index].state.load(Relaxed), MAPPED | FAILED))
            .collect();
        ready.sort_by_key(|&index| self.slots[index].arrival);
        for index in ready {
            let slot = &mut self.slots[index];
            if slot.state.load(Relaxed) == MAPPED {
                // The view is gone before the buffer is unmapped.
                if let Some(arrival) = slot.arrival
                    && let Ok(bytes) = slot.buffer.slice(..).get_mapped_range()
                {
                    tap.send_rendered(&self.mode, arrival, |data| {
                        data.clear();
                        data.reserve(width * height * 3 / 2);
                        for row in bytes.chunks(stride).take(height + height / 2) {
                            data.extend_from_slice(&row[..width]);
                        }
                    });
                }
                slot.buffer.unmap();
            }
            slot.arrival = None;
            slot.state.store(FREE, Relaxed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recordings_are_at_least_1080_lines_with_even_sides() {
        assert_eq!(record_size([4.0, 3.0], 480), (1440, 1080));
        assert_eq!(record_size([16.0, 9.0], 720), (1920, 1080));
        assert_eq!(record_size([16.0, 9.0], 1440), (2560, 1440));
        assert_eq!(record_size([16.0, 9.0], 2160), (3840, 2160));
        assert_eq!(record_size([8.0, 7.0], 224), (1234, 1080));
    }
}
