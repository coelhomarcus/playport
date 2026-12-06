use std::{
    sync::{Arc, atomic::Ordering::Relaxed},
    time::{Duration, Instant},
};

use anyhow::{Context, Result, anyhow, bail};
use bytemuck::{Pod, Zeroable};
use crossbeam_queue::ArrayQueue;
use egui_wgpu::{Renderer, RendererOptions, ScreenDescriptor};
use wgpu::{util::DeviceExt, *};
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
    ui: egui_winit::State,
    blur: RenderPipeline,
    backdrop: Option<Backdrop>,
    crt: crt_pass::CrtPasses,
    /// This refresh's place in the rolling scan cycle.
    scan_refresh: u32,
    /// The rolling scan redraws on every display refresh.
    pub scanning: bool,
    /// The display's refresh rate and when it was last read.
    display_rate: Option<(Instant, Option<u32>)>,
    cursor_hidden: bool,
    renderer: Renderer,
    pub in_flight: bool,
    last_video_submit: Option<Instant>,
    pub resize_pending: bool,
    pub retry_at: Option<Instant>,
    pub ui_repaint_at: Option<Instant>,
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

/// How the picture fills the window.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Scaling {
    /// Largest size that keeps the aspect ratio.
    #[default]
    Fit,
    /// Fills the whole window, ignoring the aspect ratio.
    Stretch,
    /// One source pixel per screen pixel, centered and cropped.
    Native,
}

pub struct Controls<'a> {
    pub language: &'a mut crate::i18n::Language,
    pub session: crate::setup::SessionInfo<'a>,
    pub scaling: &'a mut Scaling,
    pub crt: &'a mut crate::crt::Crt,
    pub fullscreen: &'a mut bool,
    pub menu_open: &'a mut bool,
    pub show_picture: bool,
    pub setup: Option<&'a mut crate::setup::Setup>,
    pub mix: Option<&'a mut crate::audio::Mix>,
    pub go_home: &'a mut bool,
    /// Whether the pause overlay exists in this window (it is off for HDR).
    pub overlay_enabled: bool,
    /// How long the app has been open, shown in the pause overlay.
    pub session_time: Duration,
}

/// The tool windows of the pause overlay, in taskbar order.
const TOOLS: usize = 4;

fn tool_name(index: usize, lang: crate::i18n::Language) -> (ui::Icon, &'static str) {
    use ui::Icon;
    match index {
        0 => (Icon::Display, lang.text("Display", "Exibição")),
        1 => (Icon::Audio, lang.text("Audio", "Áudio")),
        2 => (Icon::Signal, lang.text("Signal", "Sinal")),
        _ => (Icon::Keyboard, lang.text("Shortcuts", "Atalhos")),
    }
}

fn tool_content(
    ui: &mut egui::Ui,
    index: usize,
    controls: &mut Controls<'_>,
    mode: Option<&Mode>,
    display_rate: Option<u32>,
) {
    use crate::overlay::{dropdown, gap, key_row, note, row, section, toggle_row, volume};
    let lang = *controls.language;
    match index {
        0 => {
            section(ui, lang.text("Scale", "Escala"));
            let modes = [Scaling::Fit, Scaling::Stretch, Scaling::Native];
            if let Some(index) = dropdown(
                ui,
                "scale",
                &[
                    (
                        lang.text("Fit", "Ajustar"),
                        lang.text(
                            "Fills the window and keeps the aspect ratio.",
                            "Ocupa a janela mantendo a proporção.",
                        ),
                    ),
                    (
                        lang.text("Stretch", "Esticar"),
                        lang.text(
                            "Fills the whole window and ignores the aspect ratio.",
                            "Ocupa a janela inteira e ignora a proporção.",
                        ),
                    ),
                    (
                        lang.text("1:1 pixels", "Pixels 1:1"),
                        lang.text(
                            "One source pixel per screen pixel. Large frames are cropped.",
                            "Um pixel da fonte por pixel da tela. Quadros grandes são cortados.",
                        ),
                    ),
                ],
                modes
                    .iter()
                    .position(|mode| mode == controls.scaling)
                    .unwrap_or(0),
            ) {
                *controls.scaling = modes[index];
            }
            gap(ui);
            section(ui, "CRT");
            let presets = crate::crt::Preset::ALL;
            let options: Vec<_> = presets
                .iter()
                .map(|preset| (preset.label(lang), preset.detail(lang)))
                .collect();
            let current = presets.iter().position(|p| *p == controls.crt.preset);
            if let Some(index) = dropdown(ui, "crt", &options, current.unwrap_or(0)) {
                controls.crt.preset = presets[index];
            }
            if controls.crt.enabled() {
                ui.add_space(6.0);
                section(ui, lang.text("Scanlines", "Linhas de varredura"));
                let counts = crate::crt::Lines::ALL;
                let options: Vec<_> = counts
                    .iter()
                    .map(|lines| (lines.label(lang), lines.detail(lang)))
                    .collect();
                let current = counts.iter().position(|l| *l == controls.crt.lines);
                if let Some(index) = dropdown(ui, "crt lines", &options, current.unwrap_or(0)) {
                    controls.crt.lines = counts[index];
                }
                ui.add_space(6.0);
                section(ui, lang.text("Signal", "Sinal"));
                let signals = crate::crt::Signal::ALL;
                let options: Vec<_> = signals
                    .iter()
                    .map(|signal| (signal.label(lang), signal.detail(lang)))
                    .collect();
                let current = signals.iter().position(|s| *s == controls.crt.signal);
                if let Some(index) = dropdown(ui, "crt signal", &options, current.unwrap_or(0)) {
                    controls.crt.signal = signals[index];
                }
                let cycle = mode
                    .zip(display_rate)
                    .and_then(|(mode, display)| crate::crt::scan_cycle(display, mode.rate));
                let hint = match (cycle, display_rate) {
                    (Some(cycle), Some(display)) => format!(
                        "{} Hz · {cycle} {}",
                        (display + 500) / 1000,
                        lang.text("refreshes per frame", "atualizações por quadro"),
                    ),
                    _ => lang
                        .text(
                            "Needs a display with twice the video's frame rate",
                            "Precisa de uma tela com o dobro da taxa do vídeo",
                        )
                        .to_owned(),
                };
                ui.add_space(8.0);
                toggle_row(
                    ui,
                    &mut controls.crt.scan,
                    lang.text("Rolling scan", "Varredura de feixe"),
                    Some(&hint),
                );
            }
            gap(ui);
            section(ui, lang.text("Window", "Janela"));
            toggle_row(
                ui,
                controls.fullscreen,
                lang.text("Fullscreen", "Tela cheia"),
                Some(lang.text("Or double-click the preview", "Ou clique duplo na prévia")),
            );
        }
        1 => {
            section(ui, lang.text("Monitor", "Monitor"));
            match controls.mix.as_deref_mut() {
                Some(mix) => {
                    volume(ui, mix, lang.text("Volume", "Volume"));
                    toggle_row(
                        ui,
                        &mut mix.muted,
                        lang.text("Mute", "Mudo"),
                        Some(lang.text(
                            "Keeps the audio session open · M",
                            "Mantém a sessão de áudio aberta · M",
                        )),
                    );
                }
                None => note(
                    ui,
                    lang.text(
                        "Audio monitoring is off. Turn it on in Home screen › Audio.",
                        "O monitoramento de áudio está desligado. Ative em Tela inicial › Áudio.",
                    ),
                    ui::SOFT,
                ),
            }
        }
        2 => {
            let report = crate::setup::signal_report(&controls.session, mode, lang);
            section(ui, lang.text("Input", "Entrada"));
            row(ui, lang.text("Status", "Estado"), &report.status);
            if let Some(reason) = report.reason {
                note(ui, reason, ui::WARN);
            }
            for (label, value) in &report.rows {
                row(ui, label, value);
            }
            if let Some(audio) = &report.audio {
                gap(ui);
                section(ui, lang.text("Audio", "Áudio"));
                row(ui, lang.text("Status", "Estado"), audio);
            }
            if let Some(message) = &report.profile {
                note(ui, message, ui::WARN);
            }
        }
        _ => {
            for (group, (name, keys)) in
                crate::setup::shortcut_groups(controls.session.alternate_audio, lang)
                    .into_iter()
                    .enumerate()
            {
                if group > 0 {
                    gap(ui);
                }
                section(ui, name);
                for (key, label) in keys {
                    key_row(ui, key, label);
                }
            }
        }
    }
}

/// UI zoom for the preview: 1.0 for a 1280 × 760 point window, scaled with
/// the smaller side ratio and rounded so live resizing reuses font atlases.
fn overlay_zoom(width: u32, height: u32, scale: f32) -> f32 {
    let scale = scale.max(0.5);
    let fit = (width as f32 / scale / 1280.0).min(height as f32 / scale / 760.0);
    (fit.clamp(0.85, 1.75) * 50.0).round() / 50.0
}

/// Where a tool window opens the first time, as its top-left corner.
fn default_position(index: usize, area: egui::Rect) -> egui::Pos2 {
    let width = crate::overlay::WINDOW_WIDTH.min(area.width() - 8.0);
    let top = area.top() + 8.0;
    match index {
        1 => egui::pos2(area.right() - width - 8.0, top),
        2 => egui::pos2(area.left() + 8.0, top),
        3 => egui::pos2(area.center().x - width / 2.0 + 36.0, top + 48.0),
        _ => egui::pos2(area.center().x - width / 2.0, top),
    }
}

fn window_layer(index: usize) -> egui::LayerId {
    egui::LayerId::new(
        egui::Order::Middle,
        egui::Id::unique(("overlay window", index)),
    )
}

/// The pause overlay. Returns the rectangles it drew: the taskbar and every
/// open tool window.
fn preview_overlay(
    root: &mut egui::Ui,
    controls: &mut Controls<'_>,
    mode: Option<&Mode>,
    display_rate: Option<u32>,
) -> Vec<egui::Rect> {
    use crate::overlay;
    let lang = *controls.language;
    let ctx = root.ctx().clone();
    overlay::backdrop(root);

    let report = crate::setup::signal_report(&controls.session, mode, lang);
    let details = mode.map_or_else(
        || {
            lang.text("Waiting for video", "Aguardando vídeo")
                .to_owned()
        },
        |mode| {
            format!(
                "{} × {} · {} · {}",
                mode.width,
                mode.height,
                crate::setup::short_rate(mode.rate, lang),
                mode.packing,
            )
        },
    );
    let now = crate::clock::now();
    let header = overlay::header(
        root,
        &overlay::Header {
            time: now.as_ref().map(|now| now.time(lang)),
            date: now.as_ref().map(|now| now.date(lang)),
            session: crate::clock::session(controls.session_time, lang),
            title: controls.session.source.unwrap_or("PlayPort"),
            details,
            status: report.status.into_owned(),
            healthy: report.healthy,
            back: lang.text("Back to preview", "Voltar à prévia"),
            back_hint: "Esc",
            home: lang.text("Home screen", "Tela inicial"),
        },
    );
    if header.close {
        *controls.menu_open = false;
    }
    if header.home {
        *controls.go_home = true;
        *controls.menu_open = false;
    }

    let mut windows = overlay::Windows::load(&ctx, TOOLS, 0);
    let mut tools: Vec<_> = (0..TOOLS)
        .map(|index| {
            let (icon, label) = tool_name(index, lang);
            overlay::Tool {
                icon,
                label,
                active: windows.open[index],
            }
        })
        .collect();
    tools.push(overlay::Tool {
        icon: ui::Icon::Fullscreen,
        label: if *controls.fullscreen {
            lang.text("Exit fullscreen", "Sair da tela cheia")
        } else {
            lang.text("Fullscreen", "Tela cheia")
        },
        active: *controls.fullscreen,
    });
    let (clicked, taskbar) = overlay::taskbar(root, &tools);
    match clicked {
        Some(TOOLS) => *controls.fullscreen = !*controls.fullscreen,
        Some(index) => {
            windows.open[index] = !windows.open[index];
            if windows.open[index] {
                ctx.move_to_top(window_layer(index));
            } else {
                windows.pinned[index] = false;
            }
        }
        None => {}
    }

    let screen = ctx.content_rect();
    let mut area = egui::Rect::from_min_max(
        egui::pos2(screen.left() + 8.0, header.bottom),
        egui::pos2(screen.right() - 8.0, taskbar.top() - 12.0),
    );
    if area.height() < 220.0 {
        // Small windows: let the tool windows cover the header.
        area = egui::Rect::from_min_max(
            screen.min + egui::vec2(4.0, 4.0),
            egui::pos2(screen.right() - 4.0, taskbar.top() - 6.0),
        );
    }
    let mut rects = vec![taskbar];
    for index in 0..TOOLS {
        if !windows.open[index] {
            continue;
        }
        let (_, title) = tool_name(index, lang);
        if let Some(rect) = overlay::window(
            &ctx,
            index,
            title,
            default_position(index, area),
            area,
            true,
            &mut windows,
            |ui| tool_content(ui, index, controls, mode, display_rate),
        ) {
            rects.push(rect);
        }
    }
    windows.store(&ctx);
    rects
}

/// Pinned tool windows stay over the running preview, without taking input.
fn pinned_windows(
    root: &mut egui::Ui,
    controls: &mut Controls<'_>,
    mode: Option<&Mode>,
    display_rate: Option<u32>,
) {
    let ctx = root.ctx().clone();
    let mut windows = crate::overlay::Windows::load(&ctx, TOOLS, 0);
    if !windows.any_pinned() {
        return;
    }
    let lang = *controls.language;
    let area = ctx.content_rect().shrink(8.0);
    for index in 0..TOOLS {
        if !(windows.open[index] && windows.pinned[index]) {
            continue;
        }
        let (_, title) = tool_name(index, lang);
        crate::overlay::window(
            &ctx,
            index,
            title,
            default_position(index, area),
            area,
            false,
            &mut windows,
            |ui| tool_content(ui, index, controls, mode, display_rate),
        );
    }
}

/// Quarter-size targets for the blurred backdrop behind the pause overlay.
struct Backdrop {
    size: (u32, u32),
    views: [TextureView; 2],
    /// Horizontal blur, vertical blur, and the final stretch over the window.
    passes: [BindGroup; 3],
}

const BACKDROP_SCALE: u32 = 4;
const BACKDROP_ROUNDS: usize = 2;

impl Backdrop {
    fn size_for(width: u32, height: u32) -> (u32, u32) {
        (
            width.div_ceil(BACKDROP_SCALE).max(1),
            height.div_ceil(BACKDROP_SCALE).max(1),
        )
    }

    fn new(
        device: &Device,
        pipeline: &RenderPipeline,
        format: TextureFormat,
        width: u32,
        height: u32,
    ) -> Self {
        let size = Self::size_for(width, height);
        let views = [0, 1].map(|_| {
            device
                .create_texture(&TextureDescriptor {
                    label: Some("backdrop"),
                    size: Extent3d {
                        width: size.0,
                        height: size.1,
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
        });
        let sampler = device.create_sampler(&SamplerDescriptor {
            label: Some("backdrop"),
            mag_filter: FilterMode::Linear,
            min_filter: FilterMode::Linear,
            ..Default::default()
        });
        let texel = [1.0 / size.0 as f32, 1.0 / size.1 as f32];
        let layout = pipeline.get_bind_group_layout(0);
        let pass = |source: &TextureView, step: [f32; 2], gain: f32| {
            let params = device.create_buffer_init(&util::BufferInitDescriptor {
                label: Some("backdrop blur"),
                contents: bytemuck::cast_slice(&[step[0], step[1], gain, 0.0]),
                usage: BufferUsages::UNIFORM,
            });
            device.create_bind_group(&BindGroupDescriptor {
                label: Some("backdrop blur"),
                layout: &layout,
                entries: &[
                    BindGroupEntry {
                        binding: 0,
                        resource: BindingResource::TextureView(source),
                    },
                    BindGroupEntry {
                        binding: 1,
                        resource: BindingResource::Sampler(&sampler),
                    },
                    BindGroupEntry {
                        binding: 2,
                        resource: params.as_entire_binding(),
                    },
                ],
            })
        };
        let spread = 1.6;
        let passes = [
            pass(&views[0], [texel[0] * spread, 0.0], 1.0),
            pass(&views[1], [0.0, texel[1] * spread], 1.0),
            pass(&views[0], [0.0, 0.0], 0.5),
        ];
        Self {
            size,
            views,
            passes,
        }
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
        ui::configure(&context);
        let blur = blur_pipeline(&device, config.format);
        let crt = crt_pass::CrtPasses::new(&device, config.format);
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
            ui,
            blur,
            backdrop: None,
            crt,
            scan_refresh: 0,
            scanning: false,
            display_rate: None,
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

    /// The current display's refresh rate, read at most once a second.
    fn display_millihertz(&mut self) -> Option<u32> {
        let now = Instant::now();
        if self
            .display_rate
            .is_none_or(|(at, _)| now.duration_since(at) > Duration::from_secs(1))
        {
            let rate = self
                .window
                .current_monitor()
                .and_then(|monitor| monitor.refresh_rate_millihertz());
            self.display_rate = Some((now, rate));
        }
        self.display_rate.and_then(|(_, rate)| rate)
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
        let showing_setup = controls.setup.is_some();
        let display_rate = self.display_millihertz();
        // The overlay grows and shrinks with the window, so it scales along with
        // the picture instead of snapping when the window changes size, as in
        // the macOS fullscreen animation.
        let zoom = if showing_setup {
            1.0
        } else {
            overlay_zoom(size.width, size.height, self.window.scale_factor() as f32)
        };
        if (self.context.zoom_factor() - zoom).abs() > f32::EPSILON {
            self.context.set_zoom_factor(zoom);
        }
        let ui_input = self.ui.take_egui_input(&self.window);
        let mut output = self.context.run_ui(ui_input, |ui| {
            if let Some(setup) = controls.setup.as_deref_mut() {
                let lang = *controls.language;
                if setup.draw(ui, &controls.session, mode, lang) {
                    *controls.language = lang.other();
                }
            } else if *controls.menu_open {
                preview_overlay(ui, &mut controls, mode, display_rate);
            } else if controls.overlay_enabled {
                pinned_windows(ui, &mut controls, mode, display_rate);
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

        // HDR output keeps the picture untouched.
        let crt_settings =
            Some(*controls.crt).filter(|crt| crt.enabled() && self.output.hdr_input().is_none());
        let scan = crt_settings
            .filter(|crt| crt.scan && !showing_setup && !*controls.menu_open)
            .zip(mode)
            .and_then(|(_, mode)| crate::crt::scan_cycle(display_rate?, mode.rate));
        let refresh = scan.map_or(0, |cycle| self.scan_refresh % cycle);
        // The rolling scan takes a new frame once per cycle.
        let new_frame = refresh == 0;
        // Consume after obtaining the drawable and preparing controls.
        let observation = if self.video.is_some() && !showing_setup && new_frame {
            mailbox
                .pop()
                .filter(|frame| frame.generation == generation)
                .map(|frame| self.update_video(frame, metrics))
                .transpose()?
        } else {
            None
        };
        // The paused preview shows a blurred copy of the picture behind the overlay.
        let blurred = !showing_setup && *controls.menu_open;
        if !blurred {
            self.backdrop = None;
        } else if self
            .backdrop
            .as_ref()
            .is_none_or(|b| b.size != Backdrop::size_for(size.width, size.height))
        {
            self.backdrop = Some(Backdrop::new(
                &self.device,
                &self.blur,
                self.config.format,
                size.width,
                size.height,
            ));
        }
        let video_bind = if !showing_setup && (controls.show_picture || observation.is_some()) {
            self.video.as_ref().and_then(VideoTextures::bind_group)
        } else {
            None
        };
        let backdrop = blurred.then_some(self.backdrop.as_ref()).flatten();
        let mut fresh_crt = false;
        let crt = match (crt_settings, mode, video_bind) {
            (Some(crt), Some(mode), Some(_)) => Some((crt, mode)),
            _ => None,
        };
        if crt_settings.is_none() {
            self.crt.release();
        }
        if let (Some(mode), Some(_)) = (mode, video_bind) {
            let color = self.observed_color.as_deref().unwrap_or(&mode.color);
            let mut uniforms = uniforms(
                mode,
                color,
                size.width,
                size.height,
                *controls.scaling,
                self.config.format.is_srgb(),
            );
            uniforms.color[3] = f32::from(matches!(self.output, DisplayOutput::HlgAsPq));
            if let Some(backdrop) = backdrop {
                let x = backdrop.size.0 as f32 / size.width as f32;
                let y = backdrop.size.1 as f32 / size.height as f32;
                for (value, scale) in uniforms.rect.iter_mut().zip([x, y, x, y]) {
                    *value *= scale;
                }
            }
            if let Some((crt, mode)) = crt {
                let mut settings = crate::crt::Uniforms::new(
                    crt,
                    mode.width,
                    mode.height,
                    uniforms.rect,
                    self.window.scale_factor() as f32,
                    !self.config.format.is_srgb(),
                );
                if backdrop.is_some() {
                    // The mask only adds moiré to the blurred backdrop.
                    settings.mask[0] = 0.0;
                }
                if let Some(cycle) = scan {
                    settings.scan = [cycle as f32, refresh as f32, 0.0, 0.0];
                }
                fresh_crt = self.crt.prepare(
                    &self.device,
                    &self.queue,
                    crt,
                    (mode.width, mode.height),
                    &settings,
                );
                // The decode pass fills the source-sized texture in linear light.
                uniforms =
                    self::uniforms(mode, color, mode.width, mode.height, Scaling::Stretch, true);
            }
            self.queue
                .write_buffer(&self.uniforms, 0, bytemuck::bytes_of(&uniforms));
        }
        if let (Some(_), Some(bind)) = (crt, video_bind)
            && (new_frame || fresh_crt)
        {
            self.crt.encode(&mut encoder, bind);
        }
        let crt_draw = crt.and(self.crt.draw());
        let backdrop = backdrop.filter(|_| video_bind.is_some());
        if let (Some(backdrop), Some(bind)) = (backdrop, video_bind) {
            match crt_draw {
                Some((pipeline, inputs)) => {
                    offscreen(&mut encoder, &backdrop.views[0], pipeline, inputs);
                }
                None => offscreen(&mut encoder, &backdrop.views[0], &self.pipeline, bind),
            }
            for _ in 0..BACKDROP_ROUNDS {
                offscreen(
                    &mut encoder,
                    &backdrop.views[1],
                    &self.blur,
                    &backdrop.passes[0],
                );
                offscreen(
                    &mut encoder,
                    &backdrop.views[0],
                    &self.blur,
                    &backdrop.passes[1],
                );
            }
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
            if let Some(backdrop) = backdrop {
                pass.set_pipeline(&self.blur);
                pass.set_bind_group(0, &backdrop.passes[2], &[]);
                pass.draw(0..3, 0..1);
            } else if let Some((pipeline, inputs)) = crt_draw {
                pass.set_pipeline(pipeline);
                pass.set_bind_group(0, inputs, &[]);
                pass.draw(0..3, 0..1);
            } else if let Some(bind) = video_bind {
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
        self.scan_refresh = scan.map_or(0, |cycle| (refresh + 1) % cycle);
        self.scanning = scan.is_some();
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
    scaling: Scaling,
    srgb_target: bool,
) -> Uniforms {
    let area = [width as f32, height as f32];
    let source = [mode.width as f32, mode.height as f32];
    let (horizontal, vertical) = mode.pixel_aspect.unwrap_or((1, 1));
    let picture = [source[0] * horizontal as f32 / vertical as f32, source[1]];
    let fit = (area[0] / picture[0]).min(area[1] / picture[1]);
    let size = match scaling {
        Scaling::Native => source,
        Scaling::Stretch => area,
        Scaling::Fit => [(picture[0] * fit).round(), (picture[1] * fit).round()],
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

/// The video shader has an explicit layout so its bind groups work with every
/// video pipeline, whatever the target format.
fn video_pipeline(device: &Device, format: TextureFormat) -> RenderPipeline {
    let shader = device.create_shader_module(include_wgsl!("present.wgsl"));
    let plane = |binding| BindGroupLayoutEntry {
        binding,
        visibility: ShaderStages::FRAGMENT,
        ty: BindingType::Texture {
            sample_type: TextureSampleType::Float { filterable: true },
            view_dimension: TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    };
    let inputs = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
        label: Some("video inputs"),
        entries: &[
            plane(0),
            plane(1),
            BindGroupLayoutEntry {
                binding: 2,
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
    let layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
        label: Some("video"),
        bind_group_layouts: &[Some(&inputs)],
        immediate_size: 0,
    });
    fullscreen_pipeline(device, format, &shader, "PlayPort video", Some(&layout))
}

fn blur_pipeline(device: &Device, format: TextureFormat) -> RenderPipeline {
    let shader = device.create_shader_module(include_wgsl!("backdrop.wgsl"));
    fullscreen_pipeline(device, format, &shader, "PlayPort backdrop", None)
}

/// Draws one full-screen triangle into a cleared offscreen target.
fn offscreen(
    encoder: &mut CommandEncoder,
    target: &TextureView,
    pipeline: &RenderPipeline,
    bind: &BindGroup,
) {
    let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
        label: Some("offscreen"),
        color_attachments: &[Some(RenderPassColorAttachment {
            view: target,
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

fn crt_pipeline(device: &Device, format: TextureFormat) -> RenderPipeline {
    let shader = device.create_shader_module(include_wgsl!("crt.wgsl"));
    fullscreen_pipeline(device, format, &shader, "PlayPort CRT", None)
}

/// A pipeline that draws one full-screen triangle with the shader's `vertex` and `fragment`.
fn fullscreen_pipeline(
    device: &Device,
    format: TextureFormat,
    shader: &ShaderModule,
    label: &str,
    layout: Option<&PipelineLayout>,
) -> RenderPipeline {
    device.create_render_pipeline(&RenderPipelineDescriptor {
        label: Some(label),
        layout,
        vertex: VertexState {
            module: shader,
            entry_point: Some("vertex"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        fragment: Some(FragmentState {
            module: shader,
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

mod crt_pass;

#[cfg(test)]
mod validation;
