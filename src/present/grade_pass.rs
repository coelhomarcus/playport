//! The color LUT after a screen filter: the filter draws into a texture the
//! size of the target, and this pass grades it into the target.

use std::sync::Arc;

use wgpu::*;

use crate::grade::{Grade, Lut};

/// A texture the filter draws into, and its bind group.
struct Canvas {
    size: (u32, u32),
    /// The table the bind group holds.
    lut: Arc<Lut>,
    view: TextureView,
    bind: BindGroup,
    /// When it was last used, to let the oldest go.
    used: u64,
}

pub struct GradePass {
    format: TextureFormat,
    pipeline: RenderPipeline,
    layout: BindGroupLayout,
    settings: Buffer,
    sampler: Sampler,
    table: Option<(Arc<Lut>, TextureView)>,
    /// One for the window and one for a screenshot or a recording, which
    /// are drawn at their own sizes.
    canvases: Vec<Canvas>,
    clock: u64,
}

impl GradePass {
    pub fn new(device: &Device, format: TextureFormat) -> Self {
        let shader = device.create_shader_module(include_wgsl!("grade.wgsl"));
        let entry = |binding, ty| BindGroupLayoutEntry {
            binding,
            visibility: ShaderStages::FRAGMENT,
            ty,
            count: None,
        };
        let layout = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("LUT after the filter"),
            entries: &[
                entry(
                    0,
                    BindingType::Texture {
                        sample_type: TextureSampleType::Float { filterable: true },
                        view_dimension: TextureViewDimension::D2,
                        multisampled: false,
                    },
                ),
                entry(
                    1,
                    BindingType::Texture {
                        sample_type: TextureSampleType::Float { filterable: true },
                        view_dimension: TextureViewDimension::D3,
                        multisampled: false,
                    },
                ),
                entry(2, BindingType::Sampler(SamplerBindingType::Filtering)),
                entry(
                    3,
                    BindingType::Buffer {
                        ty: BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                ),
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: Some("LUT after the filter"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&RenderPipelineDescriptor {
            label: Some("LUT after the filter"),
            layout: Some(&pipeline_layout),
            vertex: VertexState {
                module: &shader,
                entry_point: Some("vertex"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(FragmentState {
                module: &shader,
                entry_point: Some("fragment"),
                compilation_options: Default::default(),
                targets: &[Some(format.into())],
            }),
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        });
        Self {
            format,
            pipeline,
            layout,
            settings: device.create_buffer(&BufferDescriptor {
                label: Some("LUT after the filter"),
                size: 48,
                usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            sampler: device.create_sampler(&SamplerDescriptor {
                label: Some("LUT after the filter"),
                mag_filter: FilterMode::Linear,
                min_filter: FilterMode::Linear,
                ..Default::default()
            }),
            table: None,
            canvases: Vec::new(),
            clock: 0,
        }
    }

    /// Makes ready a canvas of `size` graded through `lut`, writes the
    /// settings and returns the canvas's index; draw the filter into
    /// `view(index)`, then `draw(index)` into the target.
    pub fn prepare(
        &mut self,
        device: &Device,
        queue: &Queue,
        size: (u32, u32),
        grade: &Grade,
        lut: &Arc<Lut>,
    ) -> usize {
        let mut settings = grade.decode_settings(lut);
        settings[0][3] = f32::from(self.format.is_srgb());
        queue.write_buffer(&self.settings, 0, bytemuck::cast_slice(&settings));
        if !self
            .table
            .as_ref()
            .is_some_and(|(held, _)| Arc::ptr_eq(held, lut))
        {
            let table = super::look_pass::table_texture(device, Some(queue), lut);
            self.table = Some((Arc::clone(lut), table));
        }
        self.clock += 1;
        // A canvas for an old table is of no more use.
        self.canvases.retain(|canvas| Arc::ptr_eq(&canvas.lut, lut));
        if let Some(index) = self.canvases.iter().position(|canvas| canvas.size == size) {
            self.canvases[index].used = self.clock;
            return index;
        }
        if self.canvases.len() >= 2
            && let Some(oldest) = (0..self.canvases.len()).min_by_key(|&i| self.canvases[i].used)
        {
            self.canvases.remove(oldest);
        }
        let texture = device.create_texture(&TextureDescriptor {
            label: Some("picture before the LUT"),
            size: Extent3d {
                width: size.0.max(1),
                height: size.1.max(1),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format: self.format,
            usage: TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let view = texture.create_view(&Default::default());
        let (_, table) = self.table.as_ref().expect("the table was just made");
        let bind = device.create_bind_group(&BindGroupDescriptor {
            label: Some("LUT after the filter"),
            layout: &self.layout,
            entries: &[
                BindGroupEntry {
                    binding: 0,
                    resource: BindingResource::TextureView(&view),
                },
                BindGroupEntry {
                    binding: 1,
                    resource: BindingResource::TextureView(table),
                },
                BindGroupEntry {
                    binding: 2,
                    resource: BindingResource::Sampler(&self.sampler),
                },
                BindGroupEntry {
                    binding: 3,
                    resource: self.settings.as_entire_binding(),
                },
            ],
        });
        self.canvases.push(Canvas {
            size,
            lut: Arc::clone(lut),
            view,
            bind,
            used: self.clock,
        });
        self.canvases.len() - 1
    }

    pub fn view(&self, index: usize) -> &TextureView {
        &self.canvases[index].view
    }

    /// The pipeline and inputs that grade canvas `index` into the target.
    pub fn draw(&self, index: usize) -> (&RenderPipeline, &BindGroup) {
        (&self.pipeline, &self.canvases[index].bind)
    }

    /// Lets the textures go while the LUT does not come last.
    pub fn release(&mut self) {
        self.canvases.clear();
        self.table = None;
    }
}
