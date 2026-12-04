use std::{
    sync::{Arc, atomic::Ordering::Relaxed},
    time::{Duration, Instant},
};

use anyhow::{Context, Result, anyhow, bail};
use bytemuck::{Pod, Zeroable};
use crossbeam_queue::ArrayQueue;
use egui_wgpu::{Renderer, RendererOptions, ScreenDescriptor};
use wgpu::*;
use winit::{event::WindowEvent, event_loop::EventLoopProxy, window::Window};

#[cfg(target_os = "macos")]
use crate::metal_video::{MetalImporter, RetainedPlanes};
use crate::{
    Event,
    metrics::Metrics,
    ui,
    video::{
        self, Frame, FramePixels, HdrTransfer, Matrix, Mode, Packing, Range, SourceTime, VideoPath,
    },
};

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Uniforms {
    rect: [f32; 4],
    layout: [u32; 4],
    color: [f32; 4],
}

struct TexturePlane {
    texture: Texture,
    extent: Extent3d,
    row_bytes: u32,
}

impl TexturePlane {
    fn new(device: &Device, width: u32, height: u32, format: TextureFormat, bytes: u32) -> Self {
        let extent = Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        let texture = device.create_texture(&TextureDescriptor {
            label: Some("video plane"),
            size: extent,
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format,
            usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
            view_formats: &[],
        });
        Self {
            texture,
            extent,
            row_bytes: width * bytes,
        }
    }

    fn upload(&self, queue: &Queue, bytes: &[u8]) {
        queue.write_texture(
            self.texture.as_image_copy(),
            bytes,
            TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(self.row_bytes),
                rows_per_image: Some(self.extent.height),
            },
            self.extent,
        );
    }
}

pub struct Presenter {
    pub window: Arc<Window>,
    instance: Instance,
    surface: Surface<'static>,
    config: SurfaceConfiguration,
    device: Device,
    queue: Queue,
    pub description: String,
    hdr_adapter: Option<Adapter>,
    output: DisplayOutput,
    proxy: EventLoopProxy<Event>,
    pipeline: RenderPipeline,
    uniforms: Buffer,
    video: Option<VideoTextures>,
    observed_color: Option<Arc<video::Color>>,
    context: egui::Context,
    textures: ui::Textures,
    ui: egui_winit::State,
    cursor_hidden: bool,
    renderer: Renderer,
    pub in_flight: bool,
    last_video_submit: Option<Instant>,
    pub resize_pending: bool,
    pub retry_at: Option<Instant>,
    pub ui_repaint_at: Option<Instant>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScaleMode {
    Fit,
    OneToOne,
    Stretch,
}

#[derive(Clone, Copy)]
pub enum DisplayOutput {
    Sdr8,
    Sdr10,
    Hdr(HdrTransfer),
    HlgAsPq,
}

impl DisplayOutput {
    pub fn hdr_input(self) -> Option<HdrTransfer> {
        match self {
            Self::Sdr8 | Self::Sdr10 => None,
            Self::Hdr(transfer) => Some(transfer),
            Self::HlgAsPq => Some(HdrTransfer::Hlg),
        }
    }
}

enum VideoTextures {
    Upload(UploadTextures),
    #[cfg(target_os = "macos")]
    Iosurface {
        importer: MetalImporter,
        current: Option<RenderedIosurface>,
    },
}

impl VideoTextures {
    fn bind_group(&self) -> Option<&BindGroup> {
        match self {
            Self::Upload(upload) => upload.ready.then_some(&upload.bind),
            #[cfg(target_os = "macos")]
            Self::Iosurface { current, .. } => current.as_ref().map(|frame| &frame.bind),
        }
    }
}

struct UploadTextures {
    planes: [TexturePlane; 2],
    bind: BindGroup,
    ready: bool,
}

#[cfg(target_os = "macos")]
struct RenderedIosurface {
    bind: BindGroup,
    references: RetainedPlanes,
}

pub struct Controls<'a> {
    pub language: &'a mut crate::i18n::Language,
    pub session: crate::setup::SessionInfo<'a>,
    pub scale: &'a mut ScaleMode,
    pub fullscreen: &'a mut bool,
    pub menu_open: &'a mut bool,
    pub show_picture: bool,
    pub setup: Option<&'a mut crate::setup::Setup>,
    pub mix: Option<&'a mut crate::audio::Mix>,
    pub open_page: &'a mut Option<crate::setup::SetupPage>,
}

fn preview_menu(ui: &mut egui::Ui, controls: &mut Controls<'_>) {
    let lang = *controls.language;
    let available = (ui.available_height() - 45.0).max(1.0);
    egui::ScrollArea::vertical()
        .id_salt("live controls")
        .min_scrolled_height(1.0)
        .max_height(available)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            ui::section(ui, lang.text("IMAGE SCALE", "ESCALA DA IMAGEM"));
            if let Some(mode) = ui::picker(
                ui,
                lang,
                "preview scale",
                Some(*controls.scale),
                [
                    (ScaleMode::Fit, lang.text("FIT TO WINDOW", "AJUSTAR")),
                    (ScaleMode::OneToOne, lang.text("1:1 PIXELS", "PIXELS 1:1")),
                    (ScaleMode::Stretch, lang.text("STRETCH", "ESTICAR")),
                ]
                .into_iter(),
            ) {
                *controls.scale = mode;
            }
            ui::toggle(
                ui,
                controls.fullscreen,
                lang.text("Fullscreen", "Tela cheia"),
                lang,
            );
            if ui
                .add_sized(
                    egui::vec2(ui.available_width(), 30.0),
                    egui::Button::new(lang.text("CHANGE VIDEO INPUT", "TROCAR ENTRADA DE VÍDEO")),
                )
                .clicked()
            {
                *controls.open_page = Some(crate::setup::SetupPage::Video);
            }
            if let Some(mix) = controls.mix.as_deref_mut() {
                ui.separator();
                ui::section(ui, lang.text("AUDIO", "ÁUDIO"));
                ui::draw_mix(ui, mix, lang);
            }
        });
    ui.separator();
    if ui
        .add_sized(
            egui::vec2(ui.available_width(), 30.0),
            egui::Button::new(lang.text("< HOME SCREEN", "< TELA INICIAL")),
        )
        .clicked()
    {
        *controls.open_page = Some(crate::setup::SetupPage::Menu);
    }
}

impl Presenter {
    pub async fn new(
        window: Arc<Window>,
        proxy: EventLoopProxy<Event>,
        output: DisplayOutput,
    ) -> Result<Self> {
        let instance = Instance::new(InstanceDescriptor::new_without_display_handle());
        let surface = instance.create_surface(window.clone())?;
        let adapter = instance
            .request_adapter(&RequestAdapterOptions {
                compatible_surface: Some(&surface),
                ..Default::default()
            })
            .await
            .context("no compatible GPU adapter")?;
        let (device, queue) = adapter.request_device(&DeviceDescriptor::default()).await?;
        let fail = proxy.clone();
        device.set_device_lost_callback(move |reason, message| {
            if reason != DeviceLostReason::Destroyed {
                let _ = fail.send_event(Event::Failed(format!("GPU lost: {reason:?} {message}")));
            }
        });
        let size = window.inner_size();
        let caps = surface.get_capabilities(&adapter);
        let mut config = surface
            .get_default_config(&adapter, size.width.max(1), size.height.max(1))
            .ok_or_else(|| anyhow!("surface is incompatible with the selected GPU"))?;
        if matches!(output, DisplayOutput::Sdr8) {
            config.format = caps
                .formats
                .iter()
                .copied()
                .find(|format| {
                    matches!(
                        format,
                        TextureFormat::Bgra8Unorm | TextureFormat::Rgba8Unorm
                    )
                })
                .or_else(|| caps.formats.iter().copied().find(TextureFormat::is_srgb))
                .ok_or_else(|| anyhow!("no supported SDR surface format"))?;
        } else {
            let (color_space, required) = match output {
                DisplayOutput::Sdr10 => (SurfaceColorSpace::Srgb, SurfaceColorSpaces::SRGB),
                DisplayOutput::Hdr(HdrTransfer::Pq) | DisplayOutput::HlgAsPq => {
                    (SurfaceColorSpace::Bt2100Pq, SurfaceColorSpaces::BT2100_PQ)
                }
                DisplayOutput::Hdr(HdrTransfer::Hlg) => {
                    (SurfaceColorSpace::Bt2100Hlg, SurfaceColorSpaces::BT2100_HLG)
                }
                DisplayOutput::Sdr8 => unreachable!(),
            };
            config.format = TextureFormat::Rgb10a2Unorm;
            config.color_space = color_space;
            anyhow::ensure!(
                caps.color_spaces(config.format).contains(required),
                "this surface does not support RGB10A2 with {color_space:?}"
            );
        }
        config.present_mode = PresentMode::Fifo;
        config.desired_maximum_frame_latency = 1;
        surface.configure(&device, &config);
        let info = adapter.get_info();
        let description = format!(
            "{} ({:?}); {:?}/{:?}; FIFO; desired latency 1",
            info.name, info.backend, config.format, config.color_space
        );
        crate::diagnostics::event(
            "renderer",
            format_args!(
                "GPU driver={:?} driver_info={:?}",
                info.driver, info.driver_info
            ),
        );

        let pipeline = video_pipeline(&device, config.format);
        let uniforms = video_uniform_buffer(&device);
        let context = egui::Context::default();
        let textures = ui::configure(&context);
        let ui = egui_winit::State::new(
            context.clone(),
            egui::ViewportId::ROOT,
            window.as_ref(),
            Some(window.scale_factor() as f32),
            window.theme(),
            None,
        );
        let renderer = Renderer::new(&device, config.format, RendererOptions::default());
        Ok(Self {
            window,
            instance,
            surface,
            config,
            device,
            queue,
            description,
            hdr_adapter: matches!(output, DisplayOutput::Hdr(_) | DisplayOutput::HlgAsPq)
                .then_some(adapter),
            output,
            proxy,
            pipeline,
            uniforms,
            video: None,
            observed_color: None,
            context,
            textures,
            ui,
            cursor_hidden: false,
            renderer,
            in_flight: false,
            last_video_submit: None,
            resize_pending: false,
            retry_at: None,
            ui_repaint_at: None,
        })
    }

    pub fn display_hdr_info(&self) -> Option<DisplayHdrInfo> {
        self.hdr_adapter
            .as_ref()
            .map(|adapter| self.surface.display_hdr_info(adapter))
    }

    pub fn editing_text(&self) -> bool {
        self.context.text_edit_focused()
    }

    pub fn window_event(&mut self, event: &WindowEvent) -> bool {
        self.ui.on_window_event(&self.window, event).repaint
    }

    pub fn set_cursor_hidden(&mut self, hidden: bool) {
        if self.cursor_hidden != hidden {
            self.cursor_hidden = hidden;
            self.window.set_cursor_visible(!hidden);
        }
    }

    pub fn poll(&self) -> Result<()> {
        self.device.poll(PollType::Poll)?;
        Ok(())
    }

    pub fn set_mode(&mut self, mode: &Mode, path: VideoPath) -> Result<()> {
        let required = self.output.hdr_input();
        anyhow::ensure!(
            mode.color.hdr_transfer() == required,
            "video color encoding differs from surface input {required:?}"
        );
        self.video = Some(match path {
            VideoPath::Upload => VideoTextures::Upload(UploadTextures::new(
                &self.device,
                &self.pipeline,
                &self.uniforms,
                mode,
            )),
            #[cfg(target_os = "macos")]
            VideoPath::Iosurface => VideoTextures::Iosurface {
                importer: MetalImporter::new(&self.device)?,
                current: None,
            },
        });
        self.observed_color = None;
        Ok(())
    }

    pub fn finish(&mut self) -> Result<()> {
        self.clear_video();
        self.device.poll(PollType::Wait {
            submission_index: None,
            timeout: Some(Duration::from_secs(2)),
        })?;
        Ok(())
    }

    pub fn clear_video(&mut self) {
        self.video = None;
        self.observed_color = None;
        self.last_video_submit = None;
    }

    pub fn draw(
        &mut self,
        mode: Option<&Mode>,
        generation: u64,
        mailbox: &ArrayQueue<Frame>,
        metrics: &Arc<Metrics>,
        mut controls: Controls<'_>,
    ) -> Result<Option<FrameObservation>> {
        if self.in_flight || self.retry_at.is_some_and(|retry| retry > Instant::now()) {
            return Ok(None);
        }
        self.retry_at = None;
        let size = self.window.inner_size();
        if size.width == 0 || size.height == 0 {
            self.retry_at = Some(Instant::now() + Duration::from_millis(100));
            return Ok(None);
        }
        if self.resize_pending
            || size.width != self.config.width
            || size.height != self.config.height
        {
            self.config.width = size.width;
            self.config.height = size.height;
            self.surface.configure(&self.device, &self.config);
            self.resize_pending = false;
        }

        let acquire_start = Instant::now();
        let target = match self.surface.get_current_texture() {
            CurrentSurfaceTexture::Success(target) => target,
            CurrentSurfaceTexture::Suboptimal(target) => {
                self.resize_pending = true;
                target
            }
            CurrentSurfaceTexture::Lost => {
                self.surface = self.instance.create_surface(self.window.clone())?;
                self.resize_pending = true;
                self.retry_at = Some(Instant::now() + Duration::from_millis(16));
                record_surface_miss(metrics, "lost");
                return Ok(None);
            }
            failure @ (CurrentSurfaceTexture::Outdated | CurrentSurfaceTexture::Timeout) => {
                self.resize_pending = true;
                self.retry_at = Some(Instant::now() + Duration::from_millis(16));
                let reason = if matches!(failure, CurrentSurfaceTexture::Outdated) {
                    "outdated"
                } else {
                    "timeout"
                };
                record_surface_miss(metrics, reason);
                return Ok(None);
            }
            CurrentSurfaceTexture::Occluded => {
                self.retry_at = Some(Instant::now() + Duration::from_millis(100));
                return Ok(None);
            }
            CurrentSurfaceTexture::Validation => bail!("surface validation failed"),
        };
        metrics.acquire.record(acquire_start.elapsed());
        let view = target.texture.create_view(&Default::default());
        let ui_input = self.ui.take_egui_input(&self.window);
        let showing_setup = controls.setup.is_some();
        let mut output = self.context.run_ui(ui_input, |ui| {
            if let Some(setup) = controls.setup.as_deref_mut() {
                let lang = *controls.language;
                if ui::screen(
                    ui,
                    &self.textures,
                    setup.title(lang),
                    setup.is_home(),
                    lang,
                    |ui| setup.draw(ui, &controls.session, mode, lang),
                ) {
                    *controls.language = lang.other();
                }
            } else if *controls.menu_open
                && ui::preview_modal(ui.ctx(), &self.textures, *controls.language, |ui| {
                    preview_menu(ui, &mut controls)
                })
            {
                *controls.menu_open = false;
            }
        });
        self.ui_repaint_at = output
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .and_then(|viewport| Instant::now().checked_add(viewport.repaint_delay));
        if self.cursor_hidden && !showing_setup && !*controls.menu_open {
            output.platform_output.cursor_icon = egui::CursorIcon::None;
        }
        self.ui
            .handle_platform_output(&self.window, output.platform_output);
        let screen = ScreenDescriptor {
            size_in_pixels: [size.width, size.height],
            pixels_per_point: output.pixels_per_point,
        };
        let paint = self
            .context
            .tessellate(output.shapes, output.pixels_per_point);
        let textures_to_free = std::mem::take(&mut output.textures_delta.free);
        for (id, deltas) in output.textures_delta.set.drain() {
            for delta in &deltas {
                self.renderer
                    .update_texture(&self.device, &self.queue, id, delta);
            }
        }
        let encoder_desc = CommandEncoderDescriptor {
            label: Some("PlayPort"),
        };
        let mut encoder = self.device.create_command_encoder(&encoder_desc);
        let extra =
            self.renderer
                .update_buffers(&self.device, &self.queue, &mut encoder, &paint, &screen);

        // Consume after obtaining the drawable and preparing controls.
        let observation = if self.video.is_some() && !showing_setup {
            mailbox
                .pop()
                .filter(|frame| frame.generation == generation)
                .map(|frame| self.update_video(frame, metrics))
                .transpose()?
        } else {
            None
        };
        let video_bind = if !showing_setup && (controls.show_picture || observation.is_some()) {
            self.video.as_ref().and_then(VideoTextures::bind_group)
        } else {
            None
        };
        if let (Some(mode), Some(_)) = (mode, video_bind) {
            let mut uniforms = uniforms(
                mode,
                self.observed_color.as_deref().unwrap_or(&mode.color),
                size.width,
                size.height,
                *controls.scale,
                self.config.format.is_srgb(),
            );
            uniforms.color[3] = f32::from(matches!(self.output, DisplayOutput::HlgAsPq));
            self.queue
                .write_buffer(&self.uniforms, 0, bytemuck::bytes_of(&uniforms));
        }
        {
            let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
                label: Some("video and control surface"),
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
            if let Some(bind) = video_bind {
                pass.set_pipeline(&self.pipeline);
                pass.set_bind_group(0, bind, &[]);
                pass.draw(0..3, 0..1);
            }
            self.renderer
                .render(&mut pass.forget_lifetime(), &paint, &screen);
        }
        self.queue
            .submit(extra.into_iter().chain(Some(encoder.finish())));
        let submitted = Instant::now();
        let arrival = observation.as_ref().map(|frame| frame.arrival);
        if let Some(arrival) = arrival {
            metrics.submitted.fetch_add(1, Relaxed);
            metrics.submit_age.record(submitted.duration_since(arrival));
            if let Some(previous) = self.last_video_submit.replace(submitted) {
                let interval = submitted.duration_since(previous);
                metrics.submit_intervals.record(interval);
                metrics
                    .max_submit_interval_us
                    .fetch_max(interval.as_micros() as u64, Relaxed);
            }
        }
        self.in_flight = true;
        let proxy = self.proxy.clone();
        let gpu_metrics = Arc::clone(metrics);
        #[cfg(target_os = "macos")]
        let references = match &self.video {
            Some(VideoTextures::Iosurface {
                current: Some(frame),
                ..
            }) => Some(frame.references.clone()),
            _ => None,
        };
        self.queue.on_submitted_work_done(move || {
            // An older frame may be replaced or the window may close before
            // the command buffer finishes. Its Core Video references stay here.
            #[cfg(target_os = "macos")]
            drop(references);
            if let Some(arrival) = arrival {
                let now = Instant::now();
                gpu_metrics.gpu_completed.fetch_add(1, Relaxed);
                gpu_metrics
                    .completion_age
                    .record(now.duration_since(arrival));
                gpu_metrics
                    .submit_to_completion
                    .record(now.duration_since(submitted));
            }
            let _ = proxy.send_event(Event::GpuReady);
        });
        self.window.pre_present_notify();
        self.queue.present(target);
        metrics.surface_presents.fetch_add(1, Relaxed);
        for id in textures_to_free {
            self.renderer.free_texture(&id);
        }
        Ok(observation)
    }

    fn update_video(&mut self, frame: Frame, metrics: &Metrics) -> Result<FrameObservation> {
        let start = Instant::now();
        match (&mut self.video, frame.pixels) {
            (Some(VideoTextures::Upload(upload)), FramePixels::Cpu(frame)) => {
                for (plane, bytes) in upload.planes.iter().zip(&frame.planes) {
                    if !bytes.is_empty() {
                        plane.upload(&self.queue, bytes);
                        metrics.upload_bytes.fetch_add(bytes.len() as u64, Relaxed);
                    }
                }
                metrics.upload.record(start.elapsed());
                upload.ready = true;
            }
            #[cfg(target_os = "macos")]
            (
                Some(VideoTextures::Iosurface { importer, current }),
                FramePixels::Iosurface(image),
            ) => {
                let imported = importer
                    .import(image)
                    .context("import NV12 IOSurface; use --video-path upload for CPU upload")?;
                let views = imported
                    .textures
                    .each_ref()
                    .map(|texture| texture.create_view(&Default::default()));
                let bind = video_bind_group(&self.device, &self.pipeline, &self.uniforms, &views);
                *current = Some(RenderedIosurface {
                    bind,
                    references: imported.references,
                });
                metrics.iosurface_imports.fetch_add(1, Relaxed);
                metrics.iosurface_import.record(start.elapsed());
            }
            _ => bail!("capture frame does not match the configured video path"),
        }
        self.observed_color = frame.color.clone();
        Ok(FrameObservation {
            arrival: frame.arrival,
            sequence: frame.sequence,
            timestamp: frame.timestamp,
            source_strides: frame.source_strides,
            color: frame.color,
        })
    }
}

pub struct FrameObservation {
    pub arrival: Instant,
    pub sequence: u64,
    pub timestamp: Option<SourceTime>,
    pub source_strides: [usize; 2],
    pub color: Option<Arc<video::Color>>,
}

fn record_surface_miss(metrics: &Metrics, reason: &str) {
    let count = metrics.surface_misses.fetch_add(1, Relaxed) + 1;
    if count <= 4 || count.is_power_of_two() {
        crate::diagnostics::event(
            "renderer",
            format_args!("Could not acquire surface reason={reason} count={count}"),
        );
    }
}

fn uniforms(
    mode: &Mode,
    color: &video::Color,
    width: u32,
    height: u32,
    scale: ScaleMode,
    srgb_target: bool,
) -> Uniforms {
    let area = [width as f32, height as f32];
    let source = [mode.width as f32, mode.height as f32];
    let size = match scale {
        ScaleMode::Fit => {
            let (horizontal, vertical) = mode.pixel_aspect.unwrap_or((1, 1));
            let picture = [source[0] * horizontal as f32 / vertical as f32, source[1]];
            let fit = (area[0] / picture[0]).min(area[1] / picture[1]);
            [(picture[0] * fit).round(), (picture[1] * fit).round()]
        }
        ScaleMode::OneToOne => source,
        ScaleMode::Stretch => area,
    };
    let left = ((area[0] - size[0]) * 0.5).floor();
    let y = ((area[1] - size[1]) * 0.5).floor();
    let matrix = if color.matrix == Matrix::Unknown {
        if mode.height <= 576 {
            Matrix::Bt601
        } else {
            Matrix::Bt709
        }
    } else {
        color.matrix
    };
    let (kr, kb) = match matrix {
        Matrix::Bt601 => (0.299, 0.114),
        Matrix::Bt2020Ncl => (0.2627, 0.0593),
        _ => (0.2126, 0.0722),
    };
    let layout = match mode.packing {
        Packing::Nv12 => 0,
        Packing::Yuy2 => 1,
        Packing::Uyvy => 2,
        Packing::Mjpeg => 3,
        Packing::P010 => 4,
    };
    Uniforms {
        rect: [left, y, size[0].max(1.0), size[1].max(1.0)],
        layout: [
            mode.width,
            mode.height,
            layout,
            u32::from(color.range == Range::Full),
        ],
        color: [kr, kb, f32::from(srgb_target), 0.0],
    }
}

fn video_pipeline(device: &Device, format: TextureFormat) -> RenderPipeline {
    let shader = device.create_shader_module(include_wgsl!("present.wgsl"));
    device.create_render_pipeline(&RenderPipelineDescriptor {
        label: Some("PlayPort video"),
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
    })
}

fn video_uniform_buffer(device: &Device) -> Buffer {
    device.create_buffer(&BufferDescriptor {
        label: Some("video settings"),
        size: std::mem::size_of::<Uniforms>() as u64,
        usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

impl UploadTextures {
    fn new(device: &Device, pipeline: &RenderPipeline, uniforms: &Buffer, mode: &Mode) -> Self {
        let (width, height) = (mode.width, mode.height);
        let planes = match mode.packing {
            Packing::Nv12 => [
                TexturePlane::new(device, width, height, TextureFormat::R8Unorm, 1),
                TexturePlane::new(device, width / 2, height / 2, TextureFormat::Rg8Unorm, 2),
            ],
            Packing::Yuy2 | Packing::Uyvy => [
                TexturePlane::new(device, width / 2, height, TextureFormat::Rgba8Unorm, 4),
                TexturePlane::new(device, 1, 1, TextureFormat::Rg8Unorm, 2),
            ],
            Packing::Mjpeg => [
                TexturePlane::new(device, width, height, TextureFormat::Rgba8Unorm, 4),
                TexturePlane::new(device, 1, 1, TextureFormat::Rg8Unorm, 2),
            ],
            // Store the little-endian bytes in color lanes. Both texture
            // formats are core and retain all bits without optional features.
            Packing::P010 => [
                TexturePlane::new(device, width, height, TextureFormat::Rg8Unorm, 2),
                TexturePlane::new(device, width / 2, height / 2, TextureFormat::Rgba8Unorm, 4),
            ],
        };
        let views = planes
            .each_ref()
            .map(|plane| plane.texture.create_view(&Default::default()));
        let bind = video_bind_group(device, pipeline, uniforms, &views);
        Self {
            planes,
            bind,
            ready: false,
        }
    }
}

fn video_bind_group(
    device: &Device,
    pipeline: &RenderPipeline,
    uniforms: &Buffer,
    views: &[TextureView; 2],
) -> BindGroup {
    device.create_bind_group(&BindGroupDescriptor {
        label: Some("video inputs"),
        layout: &pipeline.get_bind_group_layout(0),
        entries: &[
            BindGroupEntry {
                binding: 0,
                resource: BindingResource::TextureView(&views[0]),
            },
            BindGroupEntry {
                binding: 1,
                resource: BindingResource::TextureView(&views[1]),
            },
            BindGroupEntry {
                binding: 2,
                resource: uniforms.as_entire_binding(),
            },
        ],
    })
}

#[cfg(test)]
mod validation;
