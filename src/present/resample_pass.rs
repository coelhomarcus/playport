//! GPU passes that resample the picture to its size in the window: decode
//! the video into a texture, smooth its edges with FXAA when asked, run the
//! method's own passes over it, then draw it into the target. Nearest
//! neighbour without FXAA needs none of this; the video shader samples the
//! capture directly.

use std::sync::mpsc;

use bytemuck::{Pod, Zeroable};
use wgpu::*;

use super::{offscreen, video_pipeline};
use crate::resample::{Method, Resample};

/// Gamma-encoded color with room for 10-bit sources.
const COLOR: TextureFormat = TextureFormat::Rgba16Float;
/// Small codes the pixel-art passes hand on, one per channel.
const CODES: TextureFormat = TextureFormat::Rgba8Uint;

/// Matches `struct Settings` in `resample/common.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
pub struct Settings {
    /// Where the picture goes in the target: left, top, width, height.
    pub rect: [f32; 4],
    /// The smooth kernel, 1 to decode sRGB for an sRGB target, the RCAS
    /// sharpening weight, then unused.
    pub options: [f32; 4],
}

impl Settings {
    pub fn new(rect: [f32; 4], resample: Resample, srgb_target: bool) -> Self {
        Self {
            rect,
            options: [
                resample.method.kernel(),
                f32::from(srgb_target),
                resample.rcas_sharpness(),
                0.0,
            ],
        }
    }
}

/// The pipelines of one method: the passes between decoding and drawing,
/// in order, and the one that draws into the target.
struct Chain {
    method: Method,
    passes: Vec<RenderPipeline>,
    draw: RenderPipeline,
}

impl Chain {
    fn new(device: &Device, method: Method, format: TextureFormat) -> Self {
        let module = |label, code: &str| {
            device.create_shader_module(ShaderModuleDescriptor {
                label: Some(label),
                source: ShaderSource::Wgsl(
                    [include_str!("../resample/common.wgsl"), code]
                        .concat()
                        .into(),
                ),
            })
        };
        let pipeline = |module: &ShaderModule, entry, format| {
            pipeline(device, module, entry, format, "PlayPort resampling")
        };
        let (passes, draw) = match method {
            Method::Xbrz => {
                let shader = module("xBRZ", include_str!("../resample/xbrz.wgsl"));
                (
                    vec![pipeline(&shader, "classify", CODES)],
                    pipeline(&shader, "draw", format),
                )
            }
            Method::ScaleFx => {
                let shader = module("ScaleFX", include_str!("../resample/scalefx.wgsl"));
                (
                    vec![
                        pipeline(&shader, "metric", COLOR),
                        pipeline(&shader, "strength", COLOR),
                        pipeline(&shader, "corners", CODES),
                        pipeline(&shader, "levels", CODES),
                    ],
                    pipeline(&shader, "draw", format),
                )
            }
            Method::Fsr => {
                let shader = module("FSR 1", include_str!("../resample/fsr.wgsl"));
                (
                    vec![pipeline(&shader, "easu", COLOR)],
                    pipeline(&shader, "rcas", format),
                )
            }
            Method::Nearest | Method::Bilinear | Method::Bicubic | Method::Lanczos => {
                let shader = module("smooth", include_str!("../resample/smooth.wgsl"));
                (Vec::new(), pipeline(&shader, "fragment", format))
            }
        };
        Self {
            method,
            passes,
            draw,
        }
    }

    /// The bilinear, bicubic and Lanczos kernels share one shader.
    fn serves(&self, method: Method) -> bool {
        let smooth = |method| {
            matches!(
                method,
                Method::Nearest | Method::Bilinear | Method::Bicubic | Method::Lanczos
            )
        };
        self.method == method || (smooth(self.method) && smooth(method))
    }
}

/// Pipelines compiled on another thread: those a picture still needed.
struct Compiled {
    chain: Option<Chain>,
    decode: Option<RenderPipeline>,
    fxaa: Option<RenderPipeline>,
}

pub(super) struct ResamplePasses {
    format: TextureFormat,
    /// The pipelines another thread is compiling, until it hands them over.
    compiling: Option<mpsc::Receiver<Compiled>>,
    decode: Option<RenderPipeline>,
    /// The settings the textures were last prepared for, which may stand
    /// in for the picture's own when it is drawn smaller than its source.
    prepared: Option<Resample>,
    /// FXAA's pass, built the first time it is used.
    fxaa: Option<RenderPipeline>,
    /// Linear filtering for FXAA's reads between pixels.
    sampler: Sampler,
    chain: Option<Chain>,
    /// Settings for the pass that draws into the target.
    draw_settings: Buffer,
    /// Settings for FSR's enlarging pass, whose target is the picture.
    enlarge_settings: Buffer,
    targets: Option<Targets>,
}

/// Textures sized for one picture.
struct Targets {
    method: Method,
    fxaa: bool,
    /// The size the picture is decoded at.
    source: (u32, u32),
    /// The size of FSR's enlarged picture, or zero.
    output: (u32, u32),
    decoded: TextureView,
    /// FXAA's output and its inputs, when it runs.
    antialiased: Option<(TextureView, BindGroup)>,
    /// The method's passes: what each draws into and reads.
    passes: Vec<(TextureView, BindGroup)>,
    draw: BindGroup,
}

impl ResamplePasses {
    pub fn new(device: &Device, format: TextureFormat) -> Self {
        let uniform = |label| {
            device.create_buffer(&BufferDescriptor {
                label: Some(label),
                size: std::mem::size_of::<Settings>() as u64,
                usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        Self {
            format,
            compiling: None,
            decode: None,
            prepared: None,
            fxaa: None,
            sampler: device.create_sampler(&SamplerDescriptor {
                label: Some("FXAA"),
                mag_filter: FilterMode::Linear,
                min_filter: FilterMode::Linear,
                ..Default::default()
            }),
            chain: None,
            draw_settings: uniform("resampling settings"),
            enlarge_settings: uniform("FSR enlarging settings"),
            targets: None,
        }
    }

    /// Whether `resample` still needs its method's passes, the decode pass
    /// and FXAA's pass compiled.
    fn missing(&self, resample: Resample) -> (bool, bool, bool) {
        let served = |chain: &Chain| chain.serves(resample.method);
        (
            !self.chain.as_ref().is_some_and(served),
            self.decode.is_none(),
            resample.fxaa && self.fxaa.is_none(),
        )
    }

    /// Compiles what `resample` still needs on another thread, and returns
    /// whether it is all there. One method's shaders take over half a
    /// second to compile, which would hold every frame that arrives
    /// meanwhile. `ready` runs on that thread once they are compiled.
    pub fn compile(
        &mut self,
        device: &Device,
        resample: Resample,
        ready: impl FnOnce() + Send + 'static,
    ) -> bool {
        if let Some(compiling) = &self.compiling {
            match compiling.try_recv() {
                Ok(compiled) => {
                    if let Some(chain) = compiled.chain {
                        self.chain = Some(chain);
                        self.targets = None;
                    }
                    self.decode = self.decode.take().or(compiled.decode);
                    self.fxaa = self.fxaa.take().or(compiled.fxaa);
                    self.compiling = None;
                }
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => self.compiling = None,
            }
        }
        let (chain, decode, fxaa) = self.missing(resample);
        if !(chain || decode || fxaa) {
            return true;
        }
        if self.compiling.is_some() {
            return false;
        }
        let (sender, compiled) = mpsc::channel();
        let (device, format, method) = (device.clone(), self.format, resample.method);
        let spawned = std::thread::Builder::new()
            .name("PlayPort shaders".into())
            .spawn(move || {
                let compiled = Compiled {
                    chain: chain.then(|| Chain::new(&device, method, format)),
                    decode: decode.then(|| video_pipeline(&device, COLOR)),
                    fxaa: fxaa.then(|| fxaa_pipeline(&device)),
                };
                if sender.send(compiled).is_ok() {
                    ready();
                }
            });
        if spawned.is_err() {
            // Without the thread, `prepare` compiles them itself.
            return true;
        }
        self.compiling = Some(compiled);
        false
    }

    /// Sizes the textures for a picture decoded at `source` and drawn at
    /// `output`, and writes the draw settings. Compiles here whatever
    /// [`Self::compile`] has not. Returns true when the textures are new
    /// and hold no frame yet.
    pub fn prepare(
        &mut self,
        device: &Device,
        queue: &Queue,
        resample: Resample,
        source: (u32, u32),
        output: (u32, u32),
        settings: &Settings,
    ) -> bool {
        let method = resample.method;
        if !self
            .chain
            .as_ref()
            .is_some_and(|chain| chain.serves(method))
        {
            self.chain = Some(Chain::new(device, method, self.format));
            self.targets = None;
        }
        if self.decode.is_none() {
            self.decode = Some(video_pipeline(device, COLOR));
        }
        if resample.fxaa && self.fxaa.is_none() {
            self.fxaa = Some(fxaa_pipeline(device));
        }
        let chain = self.chain.as_ref().expect("the chain was just built");
        let source = (source.0.max(1), source.1.max(1));
        let output = if method == Method::Fsr {
            (output.0.max(1), output.1.max(1))
        } else {
            (0, 0)
        };
        let fresh = self.targets.as_ref().is_none_or(|t| {
            t.method != method
                || t.fxaa != resample.fxaa
                || t.source != source
                || t.output != output
        });
        if fresh {
            let fxaa = self
                .fxaa
                .as_ref()
                .filter(|_| resample.fxaa)
                .map(|pipeline| (pipeline, &self.sampler));
            self.targets = Some(Targets::new(
                device,
                chain,
                fxaa,
                (&self.draw_settings, &self.enlarge_settings),
                method,
                source,
                output,
            ));
        }
        if method == Method::Fsr {
            let enlarge = Settings {
                rect: [0.0, 0.0, output.0 as f32, output.1 as f32],
                ..*settings
            };
            queue.write_buffer(&self.enlarge_settings, 0, bytemuck::bytes_of(&enlarge));
        }
        queue.write_buffer(&self.draw_settings, 0, bytemuck::bytes_of(settings));
        self.prepared = Some(resample);
        fresh
    }

    /// The settings the passes hold a picture for, while they hold one.
    pub fn prepared(&self) -> Option<Resample> {
        self.prepared.filter(|_| self.targets.is_some())
    }

    /// Replaces the draw settings, as for a screenshot drawn at the origin
    /// of its own texture.
    pub fn write_settings(&self, queue: &Queue, settings: &Settings) {
        queue.write_buffer(&self.draw_settings, 0, bytemuck::bytes_of(settings));
    }

    /// Frees the textures while no method needs them. The compiled
    /// pipelines stay.
    pub fn release(&mut self) {
        self.targets = None;
    }

    /// Records the passes that turn the current video into the textures
    /// the draw reads. `video` binds the captured planes, with settings
    /// that decode at the prepared source size, gamma encoded.
    pub fn encode(&self, encoder: &mut CommandEncoder, video: &BindGroup) {
        let (Some(targets), Some(decode), Some(chain)) = (&self.targets, &self.decode, &self.chain)
        else {
            return;
        };
        offscreen(encoder, &targets.decoded, decode, video);
        if let (Some((target, inputs)), Some(fxaa)) = (&targets.antialiased, &self.fxaa) {
            offscreen(encoder, target, fxaa, inputs);
        }
        for (pipeline, (target, inputs)) in chain.passes.iter().zip(&targets.passes) {
            offscreen(encoder, target, pipeline, inputs);
        }
    }

    /// The pipeline and inputs that draw the picture into a target.
    pub fn draw(&self) -> Option<(&RenderPipeline, &BindGroup)> {
        let chain = self.chain.as_ref()?;
        self.targets.as_ref().map(|t| (&chain.draw, &t.draw))
    }
}

impl Targets {
    fn new(
        device: &Device,
        chain: &Chain,
        fxaa: Option<(&RenderPipeline, &Sampler)>,
        (draw_settings, enlarge_settings): (&Buffer, &Buffer),
        method: Method,
        source: (u32, u32),
        output: (u32, u32),
    ) -> Self {
        let texture = |label, format, (width, height): (u32, u32)| {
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
                    format,
                    usage: TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                })
                .create_view(&Default::default())
        };
        let bind = |pipeline: &RenderPipeline, entries: &[(u32, BindingResource<'_>)]| {
            let entries: Vec<_> = entries
                .iter()
                .map(|(binding, resource)| BindGroupEntry {
                    binding: *binding,
                    resource: resource.clone(),
                })
                .collect();
            device.create_bind_group(&BindGroupDescriptor {
                label: Some("resampling inputs"),
                layout: &pipeline.get_bind_group_layout(0),
                entries: &entries,
            })
        };
        let view = BindingResource::TextureView;
        let decoded_texture = texture("resampling decoded picture", COLOR, source);
        // The method reads FXAA's output when it runs, else the decoded
        // picture.
        let antialiased = fxaa.map(|(pipeline, sampler)| {
            let target = texture("FXAA picture", COLOR, source);
            let inputs = bind(
                pipeline,
                &[
                    (0, view(&decoded_texture)),
                    (1, BindingResource::Sampler(sampler)),
                ],
            );
            (target, inputs)
        });
        let decoded = antialiased
            .as_ref()
            .map_or(&decoded_texture, |(target, _)| target);
        let draw_settings = draw_settings.as_entire_binding();
        let (passes, draw) = match method {
            Method::Xbrz => {
                let blend = texture("xBRZ corners", CODES, source);
                let classify = bind(&chain.passes[0], &[(0, view(decoded))]);
                let draw = bind(
                    &chain.draw,
                    &[(0, view(decoded)), (1, view(&blend)), (2, draw_settings)],
                );
                (vec![(blend, classify)], draw)
            }
            Method::ScaleFx => {
                let metric = texture("ScaleFX metric", COLOR, source);
                let strength = texture("ScaleFX strength", COLOR, source);
                let corners = texture("ScaleFX corners", CODES, source);
                let levels = texture("ScaleFX levels", CODES, source);
                let inputs = [
                    bind(&chain.passes[0], &[(0, view(decoded))]),
                    bind(&chain.passes[1], &[(1, view(&metric))]),
                    bind(
                        &chain.passes[2],
                        &[(1, view(&metric)), (2, view(&strength))],
                    ),
                    bind(&chain.passes[3], &[(3, view(&corners))]),
                ];
                let draw = bind(
                    &chain.draw,
                    &[(0, view(decoded)), (4, view(&levels)), (5, draw_settings)],
                );
                let [a, b, c, d] = inputs;
                (
                    vec![(metric, a), (strength, b), (corners, c), (levels, d)],
                    draw,
                )
            }
            Method::Fsr => {
                let enlarged = texture("FSR enlarged picture", COLOR, output);
                let easu = bind(
                    &chain.passes[0],
                    &[
                        (0, view(decoded)),
                        (1, enlarge_settings.as_entire_binding()),
                    ],
                );
                let draw = bind(&chain.draw, &[(0, view(&enlarged)), (1, draw_settings)]);
                (vec![(enlarged, easu)], draw)
            }
            Method::Nearest | Method::Bilinear | Method::Bicubic | Method::Lanczos => {
                let draw = bind(&chain.draw, &[(0, view(decoded)), (1, draw_settings)]);
                (Vec::new(), draw)
            }
        };
        Self {
            method,
            fxaa: fxaa.is_some(),
            source,
            output,
            decoded: decoded_texture,
            antialiased,
            passes,
            draw,
        }
    }
}

/// FXAA's pass over the decoded picture.
fn fxaa_pipeline(device: &Device) -> RenderPipeline {
    let shader = device.create_shader_module(ShaderModuleDescriptor {
        label: Some("FXAA"),
        source: ShaderSource::Wgsl(
            [
                include_str!("../resample/common.wgsl"),
                include_str!("../resample/fxaa.wgsl"),
            ]
            .concat()
            .into(),
        ),
    });
    pipeline(device, &shader, "antialias", COLOR, "PlayPort FXAA")
}

/// A full-screen triangle pipeline with the layout its entry points use.
pub(super) fn pipeline(
    device: &Device,
    module: &ShaderModule,
    entry: &str,
    format: TextureFormat,
    label: &str,
) -> RenderPipeline {
    device.create_render_pipeline(&RenderPipelineDescriptor {
        label: Some(label),
        layout: None,
        vertex: VertexState {
            module,
            entry_point: Some("vertex"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        fragment: Some(FragmentState {
            module,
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
}
