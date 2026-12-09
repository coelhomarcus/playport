//! The bars beside a picture that does not fill the window, filled with a
//! blurred and darker copy of it instead of black.

use wgpu::*;

/// The tiny picture the blur spreads: about the shape of a wide screen.
const SMALL: (u32, u32) = (16, 9);

/// How bright the copy is beside the picture.
const BRIGHTNESS: f32 = 0.45;

pub struct AmbientPass {
    /// Video settings for decoding into the tiny texture, apart from the
    /// window's.
    pub uniforms: Buffer,
    view: TextureView,
    settings: Buffer,
    pipeline: RenderPipeline,
    bind: BindGroup,
}

impl AmbientPass {
    pub fn new(device: &Device, format: TextureFormat) -> Self {
        let texture = device.create_texture(&TextureDescriptor {
            label: Some("ambient picture"),
            size: Extent3d {
                width: SMALL.0,
                height: SMALL.1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format,
            usage: TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let view = texture.create_view(&Default::default());
        let shader = device.create_shader_module(include_wgsl!("ambient.wgsl"));
        let pipeline = device.create_render_pipeline(&RenderPipelineDescriptor {
            label: Some("ambient"),
            layout: None,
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
        let settings = device.create_buffer(&BufferDescriptor {
            label: Some("ambient settings"),
            size: 48,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let sampler = device.create_sampler(&SamplerDescriptor {
            label: Some("ambient"),
            mag_filter: FilterMode::Linear,
            min_filter: FilterMode::Linear,
            ..Default::default()
        });
        let bind = device.create_bind_group(&BindGroupDescriptor {
            label: Some("ambient"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[
                BindGroupEntry {
                    binding: 0,
                    resource: BindingResource::TextureView(&view),
                },
                BindGroupEntry {
                    binding: 1,
                    resource: BindingResource::Sampler(&sampler),
                },
                BindGroupEntry {
                    binding: 2,
                    resource: settings.as_entire_binding(),
                },
            ],
        });
        Self {
            uniforms: super::video_uniform_buffer(device),
            view,
            settings,
            pipeline,
            bind,
        }
    }

    /// The size the picture is decoded at, for its video settings.
    pub fn small(&self) -> (u32, u32) {
        SMALL
    }

    /// Where the picture is decoded.
    pub fn view(&self) -> &TextureView {
        &self.view
    }

    /// Writes where the picture lies in the window, `area` being the part
    /// of the window below the title bar, and returns what draws the bars.
    pub fn prepare(
        &self,
        queue: &Queue,
        picture: [f32; 4],
        area: [f32; 4],
    ) -> (&RenderPipeline, &BindGroup) {
        let [_, _, width, height] = picture;
        // The copy covers the area in the picture's shape, a little larger
        // so its blurred edges stay out of sight.
        let scale = (area[2] / width.max(1.0)).max(area[3] / height.max(1.0)) * 1.15;
        let settings: [f32; 12] = [
            picture[0],
            picture[1],
            picture[2],
            picture[3],
            area[0] + area[2] / 2.0,
            area[1] + area[3] / 2.0,
            width * scale,
            height * scale,
            BRIGHTNESS,
            SMALL.0 as f32,
            SMALL.1 as f32,
            0.0,
        ];
        queue.write_buffer(&self.settings, 0, bytemuck::cast_slice(&settings));
        (&self.pipeline, &self.bind)
    }
}
