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

use crate::{
    Event,
    metrics::Metrics,
    picture::Picture,
    ui,
    video::{self, Frame, HdrTransfer, Matrix, Mode, Packing, Range, SourceTime},
};

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Uniforms {
    rect: [f32; 4],
    layout: [u32; 4],
    color: [f32; 4],
    crop: [f32; 4],
    adjust: [f32; 4],
    field: [f32; 4],
    /// The color LUT: strength, size and 1 for on, then its input range.
    lut: [[f32; 4]; 3],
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
            usage: TextureUsages::TEXTURE_BINDING
                | TextureUsages::COPY_DST
                | TextureUsages::COPY_SRC,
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
    /// The theme egui's own widgets were last styled for.
    styled_theme: crate::theme::Theme,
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
    video: Option<UploadTextures>,
    video_lut: VideoLut,
    /// The bars beside the picture, filled.
    ambient: ambient_pass::AmbientPass,
    /// The color LUT after a screen filter.
    grade_last: grade_pass::GradePass,
    observed_color: Option<Arc<video::Color>>,
    context: egui::Context,
    ui: egui_winit::State,
    crt: crt_pass::CrtPasses,
    look: look_pass::LookPasses,
    resample: resample_pass::ResamplePasses,
    /// This refresh's place in the rolling scan cycle.
    scan_refresh: u32,
    /// The rolling scan redraws on every display refresh.
    pub scanning: bool,
    /// The display's refresh rate and when it was last read.
    display_rate: Option<(Instant, Option<u32>)>,
    /// The refresh rates the display offers at its current size, in
    /// millihertz, read when its rate changes.
    offered_rates: Vec<u32>,
    /// The present mode that sends frames as they arrive, when the surface
    /// has one.
    immediate: Option<PresentMode>,
    /// The field bob shows: 0 for the first, 1 for the second.
    field: u32,
    /// When bob shows the second field of the current frame.
    second_field_at: Option<Instant>,
    cursor_hidden: bool,
    renderer: Renderer,
    pub in_flight: bool,
    /// A screenshot being read back from the GPU.
    shot: Option<screenshot::PendingShot>,
    /// The picture drawn again for a recording, and the tap it goes to.
    record: Option<(record_pass::RecordPass, Arc<crate::record::VideoTap>)>,
    /// Where screenshots are saved; PlayPort in the Pictures folder when unset.
    pub screenshot_folder: Option<std::path::PathBuf>,
    performance: performance::Performance,
    last_video_submit: Option<Instant>,
    pub resize_pending: bool,
    pub retry_at: Option<Instant>,
    /// Whether the window is the mini player, without its title bar.
    pub mini: bool,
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

struct UploadTextures {
    planes: [TexturePlane; 2],
    views: [TextureView; 2],
    /// A copy of the frame before, which adaptive deinterlacing compares
    /// with the current one. Kept only while it is chosen.
    previous: [TexturePlane; 2],
    previous_views: [TextureView; 2],
    bind: BindGroup,
    /// The planes bound with the ambient pass's settings, made when the
    /// bars are first filled.
    ambient: std::cell::OnceCell<BindGroup>,
    ready: bool,
}

/// The color LUT the decode pass grades with, shared by every video bind
/// group. An identity table until a LUT is used.
struct VideoLut {
    table: TextureView,
    source: Option<Arc<crate::grade::Lut>>,
    sampler: Sampler,
}

impl VideoLut {
    fn new(device: &Device) -> Self {
        Self {
            table: look_pass::table_texture(
                device,
                None,
                &crate::grade::Lut::from_fn(2, |rgb| rgb),
            ),
            source: None,
            sampler: device.create_sampler(&SamplerDescriptor {
                label: Some("video LUT"),
                mag_filter: FilterMode::Linear,
                min_filter: FilterMode::Linear,
                ..Default::default()
            }),
        }
    }

    /// Uploads `lut` when it is a new table. Returns true when it was, so
    /// the video bind group must be made again.
    fn set(&mut self, device: &Device, queue: &Queue, lut: &Arc<crate::grade::Lut>) -> bool {
        if self
            .source
            .as_ref()
            .is_some_and(|held| Arc::ptr_eq(held, lut))
        {
            return false;
        }
        self.table = look_pass::table_texture(device, Some(queue), lut);
        self.source = Some(Arc::clone(lut));
        true
    }
}

/// How the picture fills the window.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scaling {
    /// Largest size that keeps the aspect ratio.
    #[default]
    Fit,
    /// Fills the whole window, ignoring the aspect ratio.
    Stretch,
    /// One source pixel per screen pixel, centered and cropped.
    Native,
    /// The largest whole multiple of the picture that fits, so every source
    /// line is the same height. Falls back to Fit in a smaller window.
    Integer,
}

pub struct Controls<'a> {
    pub language: &'a mut crate::i18n::Language,
    pub session: crate::setup::SessionInfo<'a>,
    pub scaling: &'a mut Scaling,
    pub filters: &'a mut crate::filter::Filters,
    pub picture: &'a mut Picture,
    /// Where the menu's tool windows are, saved between sessions.
    pub layout: &'a mut crate::layout::Layout,
    pub fullscreen: &'a mut bool,
    pub menu_open: &'a mut bool,
    pub show_picture: bool,
    pub setup: Option<&'a mut crate::setup::Setup>,
    pub mix: Option<&'a mut crate::audio::Mix>,
    /// The loudest sound of each channel since the last frame, 0 to 1.
    pub audio_peaks: Option<[f32; 2]>,
    /// Extra audio delay in milliseconds, while audio is monitored.
    pub audio_delay: Option<&'a mut u32>,
    pub go_home: &'a mut bool,
    /// Set to save the next frame as a PNG.
    pub screenshot: &'a mut bool,
    /// Set to choose a `.cube` file for the color LUT filter.
    pub lut_import: &'a mut bool,
    /// A notice over the picture: title, detail and whether it is good news.
    pub toast: Option<(&'a str, Option<&'a str>, bool)>,
    /// How long the recording in progress has run.
    pub recording: Option<Duration>,
    /// Set when the overlay's replay or record button is clicked.
    pub record_request: &'a mut Option<crate::record::Request>,
    /// Set when the overlay's mini player button is clicked.
    pub mini_request: &'a mut bool,
    /// Where a recording that takes the picture as drawn wants it, and
    /// whether with the filters.
    pub record_picture: Option<(Arc<crate::record::VideoTap>, bool)>,
    /// Whether the pause overlay exists in this window (it is off for HDR).
    pub overlay_enabled: bool,
    /// How long the app has been open, shown in the pause overlay.
    pub session_time: Duration,
    /// Shows the picture as captured, without the filters, the LUT and the
    /// picture adjustments, while its shortcut is held.
    pub original: bool,
    /// The Gallery window's state, the Recording page's folders it reads and
    /// the output its videos play on.
    pub gallery: &'a mut crate::gallery::Gallery,
    pub gallery_folders: [Option<std::path::PathBuf>; 3],
    pub gallery_output: crate::audio::Endpoint,
}

/// Two bars showing how loud each channel plays, on a decibel scale from
/// -60 dB, falling back slowly after a peak.
fn level_meter(ui: &mut egui::Ui, peaks: [f32; 2], lang: crate::i18n::Language) {
    let id = egui::Id::unique("audio level meter");
    let now = ui.input(|input| input.time);
    let (held, at): ([f32; 2], f64) = ui.data(|d| d.get_temp(id)).unwrap_or(([0.0; 2], now));
    // 20 dB a second down from what was shown, or up at once.
    let fall = ((now - at) as f32 * 20.0 / 60.0).max(0.0);
    let shown: [f32; 2] = std::array::from_fn(|channel| {
        let db = 20.0 * peaks[channel].max(1e-6).log10();
        let level = ((db + 60.0) / 60.0).clamp(0.0, 1.0);
        level.max(held[channel] - fall)
    });
    ui.data_mut(|d| d.insert_temp(id, (shown, now)));
    ui.ctx()
        .request_repaint_after(std::time::Duration::from_millis(33));
    ui.add_space(6.0);
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, 22.0), egui::Sense::hover());
    let painter = ui.painter();
    let label_width = 104.0;
    painter.text(
        egui::pos2(rect.left(), rect.center().y),
        egui::Align2::LEFT_CENTER,
        lang.text("Level", "Nível"),
        egui::FontId::proportional(13.0),
        ui::SOFT,
    );
    let bars = egui::Rect::from_min_max(
        egui::pos2(rect.left() + label_width, rect.top() + 2.0),
        egui::pos2(rect.right() - 52.0, rect.bottom() - 2.0),
    );
    for (channel, level) in shown.iter().enumerate() {
        let top = bars.top() + channel as f32 * (bars.height() / 2.0 + 1.0);
        let track = egui::Rect::from_min_size(
            egui::pos2(bars.left(), top),
            egui::vec2(bars.width(), bars.height() / 2.0 - 1.0),
        );
        painter.rect_filled(track, 2.0, egui::Color32::from_white_alpha(25));
        let fill =
            egui::Rect::from_min_size(track.min, egui::vec2(track.width() * level, track.height()));
        // Green, then amber above -12 dB and red above -3 dB.
        let color = if *level > 57.0 / 60.0 {
            egui::Color32::from_rgb(235, 80, 70)
        } else if *level > 48.0 / 60.0 {
            ui::WARN
        } else {
            egui::Color32::from_rgb(90, 200, 120)
        };
        painter.rect_filled(fill, 2.0, color);
    }
}

/// The pass that draws a picture outside the window.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Drawn {
    Look,
    Crt,
    Resample,
    Plain,
}

/// The tool windows of the pause overlay, in taskbar order.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Tool {
    Display,
    Picture,
    Filters,
    Audio,
    Signal,
    Performance,
    Shortcuts,
    Gallery,
}

impl Tool {
    const ALL: [Self; 8] = [
        Self::Display,
        Self::Picture,
        Self::Filters,
        Self::Audio,
        Self::Signal,
        Self::Performance,
        Self::Shortcuts,
        Self::Gallery,
    ];

    fn index(self) -> usize {
        Self::ALL.iter().position(|tool| *tool == self).unwrap_or(0)
    }

    /// The name the saved layout uses.
    fn key(self) -> &'static str {
        match self {
            Self::Display => "display",
            Self::Picture => "picture",
            Self::Filters => "filters",
            Self::Audio => "audio",
            Self::Signal => "signal",
            Self::Performance => "performance",
            Self::Shortcuts => "shortcuts",
            Self::Gallery => "gallery",
        }
    }

    /// The window's saved state. Only Display is open by default.
    fn state(self, layout: &mut crate::layout::Layout) -> &mut crate::layout::WindowLayout {
        layout.window(self.key(), self == Self::Display)
    }

    fn id(self) -> egui::Id {
        crate::overlay::window_id(self.index())
    }

    fn name(self, lang: crate::i18n::Language) -> (ui::Icon, &'static str) {
        use ui::Icon;
        match self {
            Self::Display => (Icon::Display, lang.text("Display", "Exibição")),
            Self::Picture => (Icon::Sliders, lang.text("Picture", "Imagem")),
            Self::Filters => (Icon::Filters, lang.text("Filters", "Filtros")),
            Self::Audio => (Icon::Audio, lang.text("Audio", "Áudio")),
            Self::Signal => (Icon::Signal, lang.text("Signal", "Sinal")),
            Self::Performance => (Icon::Gauge, lang.text("Performance", "Desempenho")),
            Self::Shortcuts => (Icon::Keyboard, lang.text("Shortcuts", "Atalhos")),
            Self::Gallery => (Icon::Images, lang.text("Gallery", "Galeria")),
        }
    }

    /// The width a window opens with. The frame counter starts narrow and
    /// the gallery, the largest, wide.
    fn width(self) -> f32 {
        match self {
            Self::Performance => 300.0,
            Self::Gallery => 720.0,
            _ => crate::overlay::WINDOW_WIDTH,
        }
    }

    /// The widest a window gets: half again its opening width, where its
    /// rows stay easy to read across. The gallery takes all it is given.
    fn max_width(self) -> f32 {
        match self {
            Self::Gallery => f32::INFINITY,
            _ => self.width() * 1.5,
        }
    }

    /// Where the window opens the first time, as its top-left corner, in
    /// the `area` under the header and over the icon bar. Windows that are
    /// often open together start apart.
    fn position(self, area: egui::Rect) -> egui::Pos2 {
        let width = self.width().min(area.width());
        let top = area.top();
        let left = area.left();
        let right = area.right() - width;
        let center = area.center().x - width / 2.0;
        match self {
            Self::Display => egui::pos2(center, top),
            Self::Picture => egui::pos2(left, top),
            Self::Filters => egui::pos2(right, top),
            Self::Audio => egui::pos2(right, top + 48.0),
            Self::Signal => egui::pos2(left, top + 48.0),
            Self::Performance => egui::pos2(right, top),
            Self::Shortcuts => egui::pos2(center + 36.0, top + 48.0),
            Self::Gallery => egui::pos2(center, top + 24.0),
        }
    }

    /// The window to draw in `space`, in the menu or pinned over the preview.
    fn window(
        self,
        space: &crate::overlay::Space,
        interactive: bool,
        lang: crate::i18n::Language,
    ) -> crate::overlay::Window<'static> {
        let (icon, title) = self.name(lang);
        crate::overlay::Window {
            id: self.id(),
            icon,
            title,
            default_pos: self.position(space.comfort()),
            width: self.width(),
            max_width: self.max_width(),
            interactive,
            lang,
        }
    }
}

/// Frame rate, timing, lost frames and capture latency. Pinned, it shrinks to
/// the rate and the graph, like a game's frame counter.
fn performance_content(
    ui: &mut egui::Ui,
    perf: &performance::Summary,
    mode: Option<&Mode>,
    display_rate: Option<u32>,
    lang: crate::i18n::Language,
    pinned: bool,
) {
    use crate::overlay::{frame_graph, gap, note, row, section};
    // The rate keeps updating when frames stop arriving.
    ui.ctx().request_repaint_after(Duration::from_millis(250));
    let expected =
        mode.map(|mode| 1000.0 * mode.rate.denominator as f32 / mode.rate.numerator.max(1) as f32);
    let target = expected.map(|ms| 1000.0 / ms);
    ui.horizontal(|ui| {
        ui.add_space(10.0);
        ui.spacing_mut().item_spacing.x = 6.0;
        let healthy = target.is_none_or(|target| perf.fps >= target * 0.97);
        ui.label(
            ui::text(
                format!("{:.0}", perf.fps),
                if pinned { 26.0 } else { 34.0 },
                700.0,
            )
            .color(if healthy { ui::TEXT } else { ui::WARN }),
        );
        ui.label(ui::text("fps", 14.0, 600.0).color(ui::MUTED));
        if let Some(target) = target {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(10.0);
                let label = match lang {
                    crate::i18n::Language::Portuguese => format!("de {target:.0}"),
                    crate::i18n::Language::English => format!("of {target:.0}"),
                };
                ui.label(ui::text(label, 13.0, 500.0).color(ui::MUTED));
            });
        }
    });
    ui.add_space(6.0);
    frame_graph(
        ui,
        &perf.intervals,
        performance::GRAPH,
        expected,
        if pinned { 44.0 } else { 72.0 },
    );
    if pinned {
        return;
    }
    let ms = |value: Option<f32>| value.map_or_else(|| "–".to_owned(), |ms| format!("{ms:.1} ms"));
    ui.add_space(10.0);
    section(ui, lang.text("Last second", "Último segundo"));
    row(
        ui,
        lang.text("Frame time", "Intervalo"),
        &match perf.worst_ms {
            Some(worst) => format!(
                "{} · {} {worst:.1}",
                ms(perf.average_ms),
                lang.text("worst", "pior"),
            ),
            None => ms(None),
        },
    );
    row(ui, lang.text("Latency", "Latência"), &ms(perf.latency_ms));
    row(
        ui,
        lang.text("Lost frames", "Quadros perdidos"),
        &format!(
            "{} {} · {} {}",
            perf.lost_recent,
            lang.text("in 10 s", "em 10 s"),
            perf.lost_total,
            lang.text("total", "no total"),
        ),
    );
    if let Some(display) = display_rate {
        row(
            ui,
            lang.text("Display", "Tela"),
            &format!("{:.2} Hz", display as f32 / 1000.0).replace(".00 Hz", " Hz"),
        );
    }
    if let Some(mode) = mode
        && let Some(display) = display_rate
    {
        cadence_rows(ui, perf, mode, display, lang);
    }
    gap(ui);
    note(
        ui,
        lang.text(
            "Pin to keep it over the game.",
            "Fixe para manter sobre o jogo.",
        ),
        ui::MUTED,
    );
}

/// How the renderer description names a present mode.
fn present_name(mode: PresentMode) -> &'static str {
    match mode {
        PresentMode::Immediate => "Immediate",
        PresentMode::Mailbox => "Mailbox",
        _ => "FIFO",
    }
}

/// How the source's frames line up with the display's refreshes, and the
/// display rates that would show them evenly.
fn cadence_rows(
    ui: &mut egui::Ui,
    perf: &performance::Summary,
    mode: &Mode,
    display: u32,
    lang: crate::i18n::Language,
) {
    use crate::cadence::{Cadence, cadence, even_rates};
    let source = f64::from(mode.rate.numerator) / f64::from(mode.rate.denominator.max(1));
    let shown = |rate: u32| format!("{:.2} Hz", f64::from(rate) / 1000.0).replace(".00 Hz", " Hz");
    if perf.as_they_arrive {
        crate::overlay::row(
            ui,
            lang.text("Cadence", "Cadência"),
            lang.text("As frames arrive", "Conforme chegam"),
        );
        return;
    }
    let Some(found) = cadence(source, f64::from(display) / 1000.0) else {
        return;
    };
    let (value, good) = match found {
        Cadence::Even { refreshes: 1 } => (lang.text("Even", "Uniforme").to_owned(), true),
        Cadence::Even { refreshes } => (
            match lang {
                crate::i18n::Language::Portuguese => format!("Uniforme · {refreshes}×"),
                crate::i18n::Language::English => format!("Even · {refreshes}×"),
            },
            true,
        ),
        Cadence::Slip { seconds, .. } => (
            match lang {
                crate::i18n::Language::Portuguese => {
                    format!("1 quadro repetido a cada {seconds:.0} s")
                }
                crate::i18n::Language::English => format!("1 frame repeats every {seconds:.0} s"),
            },
            seconds > 600.0,
        ),
        Cadence::Uneven { refreshes } => (
            match lang {
                crate::i18n::Language::Portuguese => format!("Irregular · {refreshes:.2}×"),
                crate::i18n::Language::English => format!("Uneven · {refreshes:.2}×"),
            },
            false,
        ),
    };
    crate::overlay::row(ui, lang.text("Cadence", "Cadência"), &value);
    if good {
        return;
    }
    let better: Vec<String> = even_rates(source, &perf.offered_rates)
        .into_iter()
        .map(shown)
        .collect();
    let advice = if better.is_empty() {
        lang.text(
            "Turn on \"Show frames as they arrive\" in Display on a VRR screen.",
            "Ative \"Mostrar quadros ao chegar\" em Tela numa tela VRR.",
        )
        .to_owned()
    } else {
        match lang {
            crate::i18n::Language::Portuguese => format!(
                "Para movimento suave, ponha a tela em {} ou use VRR.",
                better.join(" ou ")
            ),
            crate::i18n::Language::English => format!(
                "For smooth motion, set the display to {} or use VRR.",
                better.join(" or ")
            ),
        }
    };
    crate::overlay::note(ui, &advice, ui::SOFT);
}

/// The display window: how the picture is scaled, shaped, cropped and
/// deinterlaced.
fn display_controls(
    ui: &mut egui::Ui,
    scaling: &mut Scaling,
    picture: &mut Picture,
    mode: Option<&Mode>,
    filter_pixels: bool,
    lang: crate::i18n::Language,
) -> bool {
    use crate::overlay::{dropdown, section, section_action, slider, toggle_row};
    use crate::picture::{Aspect, Crop, Deinterlace};

    // Everything but the colors, which have their own window.
    let defaults = Picture {
        adjust: picture.adjust,
        ..Picture::default()
    };
    if section_action(
        ui,
        lang.text("Scale", "Escala"),
        lang.text("Restore defaults", "Restaurar padrão"),
        *scaling != Scaling::Fit || *picture != defaults,
    ) {
        *scaling = Scaling::Fit;
        *picture = defaults;
    }
    let modes = [
        Scaling::Fit,
        Scaling::Stretch,
        Scaling::Native,
        Scaling::Integer,
    ];
    if let Some(index) = dropdown(
        ui,
        "scale",
        &[
            (
                lang.text("Fit", "Ajustar"),
                lang.text("Keeps the aspect ratio", "Mantém a proporção"),
            ),
            (
                lang.text("Stretch", "Esticar"),
                lang.text("Fills the window", "Ocupa a janela toda"),
            ),
            (
                lang.text("1:1 pixels", "Pixels 1:1"),
                lang.text("No scaling", "Sem escala"),
            ),
            (
                lang.text("Integer scale", "Escala inteira"),
                lang.text("Even pixels, no shimmer", "Pixels iguais, sem tremer"),
            ),
        ],
        modes.iter().position(|mode| mode == scaling).unwrap_or(0),
    ) {
        *scaling = modes[index];
    }

    crate::overlay::gap(ui);
    let region = mode.map(|mode| picture.region(mode));
    resample_controls(ui, &mut picture.resample, region, filter_pixels, lang);

    crate::overlay::gap(ui);
    section(ui, lang.text("Aspect ratio", "Proporção"));
    let options: Vec<_> = Aspect::ALL
        .iter()
        .map(|aspect| (aspect.label(lang), aspect.detail(lang)))
        .collect();
    let current = Aspect::ALL.iter().position(|a| *a == picture.aspect);
    if let Some(index) = dropdown(ui, "aspect", &options, current.unwrap_or(0)) {
        picture.aspect = Aspect::ALL[index];
    }
    crate::overlay::toggle_row(
        ui,
        &mut picture.ambient,
        lang.text("Fill the bars", "Preencher as faixas"),
        Some(lang.text(
            "With a blurred copy of the picture",
            "Com uma cópia desfocada da imagem",
        )),
    );
    crate::overlay::toggle_row(
        ui,
        &mut picture.as_they_arrive,
        lang.text("Show frames as they arrive", "Mostrar quadros ao chegar"),
        Some(lang.text(
            "For VRR screens (G-Sync, FreeSync). It may tear without VRR.",
            "Para telas VRR (G-Sync, FreeSync). Pode rasgar sem VRR.",
        )),
    );

    crate::overlay::gap(ui);
    let crop_top = ui.cursor().top();
    // Linked, one slider crops both sides and another the top and bottom,
    // which is what most consoles need. It starts linked when the saved
    // crop is even.
    let linked_id = egui::Id::unique("display crop linked");
    let crop = &mut picture.crop;
    let mut linked = ui
        .data(|d| d.get_temp(linked_id))
        .unwrap_or(crop.left == crop.right && crop.top == crop.bottom);
    let (reset, toggled) = crate::overlay::section_tools(
        ui,
        lang.text("Overscan crop", "Recorte de bordas"),
        (*crop != Crop::default()).then_some(lang.text("Reset", "Zerar")),
        Some(crate::overlay::SectionToggle {
            on: ui::Icon::Link,
            off: ui::Icon::Unlink,
            label: if linked {
                lang.text("Crop each side on its own", "Cortar cada lado separado")
            } else {
                lang.text("Crop opposite sides alike", "Cortar lados opostos igual")
            },
            active: linked,
        }),
    );
    if reset {
        *crop = Crop::default();
    }
    if toggled {
        linked = !linked;
        if linked {
            // Keep the larger cut, so no border comes back.
            crop.left = crop.left.max(crop.right);
            crop.right = crop.left;
            crop.top = crop.top.max(crop.bottom);
            crop.bottom = crop.top;
        }
    }
    ui.data_mut(|d| d.insert_temp(linked_id, linked));
    let (width, height) = mode.map_or((720, 480), |mode| (mode.width, mode.height));
    let pixels = |value: i32| format!("{value} px");
    if linked {
        for (first, second, label, length) in [
            (
                &mut crop.left,
                &mut crop.right,
                lang.text("Sides", "Laterais"),
                width,
            ),
            (
                &mut crop.top,
                &mut crop.bottom,
                lang.text("Top and bottom", "Topo e base"),
                height,
            ),
        ] {
            let limit = Crop::limit(length) as i32;
            let mut value = (*first as i32).min(limit);
            if slider(ui, &mut value, 0..=limit, 0, label, pixels) {
                *first = value as u32;
                *second = value as u32;
            }
        }
    } else {
        for (side, label, length) in [
            (&mut crop.left, lang.text("Left", "Esquerda"), width),
            (&mut crop.right, lang.text("Right", "Direita"), width),
            (&mut crop.top, lang.text("Top", "Topo"), height),
            (&mut crop.bottom, lang.text("Bottom", "Base"), height),
        ] {
            let limit = Crop::limit(length) as i32;
            let mut value = (*side as i32).min(limit);
            if slider(ui, &mut value, 0..=limit, 0, label, pixels) {
                *side = value as u32;
            }
        }
    }
    // Pointing at the crop, or dragging one of its sliders, shows the whole
    // frame with the crop drawn over it.
    let crop_rect =
        egui::Rect::from_x_y_ranges(ui.max_rect().x_range(), crop_top..=ui.cursor().top());
    let crop_guide = ui.rect_contains_pointer(crop_rect)
        || ui.input(|input| {
            input.pointer.primary_down()
                && input
                    .pointer
                    .press_origin()
                    .is_some_and(|origin| crop_rect.contains(origin))
        });

    crate::overlay::gap(ui);
    section(ui, lang.text("Deinterlacing", "Desentrelaçamento"));
    let options: Vec<_> = Deinterlace::ALL
        .iter()
        .map(|mode| (mode.label(lang), mode.detail(lang)))
        .collect();
    let current = Deinterlace::ALL
        .iter()
        .position(|d| *d == picture.deinterlace);
    if let Some(index) = dropdown(ui, "deinterlace", &options, current.unwrap_or(0)) {
        picture.deinterlace = Deinterlace::ALL[index];
    }
    if picture.deinterlace.bobs() {
        ui.add_space(6.0);
        toggle_row(
            ui,
            &mut picture.bottom_field_first,
            lang.text("Bottom field first", "Campo inferior primeiro"),
            None,
        );
    }
    crop_guide
}

/// How the picture is resampled to the window, and the settings of the
/// chosen method. `region` is the visible source region, when known.
fn resample_controls(
    ui: &mut egui::Ui,
    resample: &mut crate::resample::Resample,
    region: Option<[u32; 4]>,
    filter_pixels: bool,
    lang: crate::i18n::Language,
) {
    use crate::overlay::{dropdown, gap, note, section, slider, toggle_row};
    use crate::resample::{Lines, Method, Resample};

    section(ui, lang.text("Resampling", "Reamostragem"));
    let options: Vec<_> = Method::ALL
        .iter()
        .map(|method| (method.label(lang), method.detail(lang)))
        .collect();
    let current = Method::ALL.iter().position(|m| *m == resample.method);
    if let Some(index) = dropdown(ui, "resample", &options, current.unwrap_or(0)) {
        resample.method = Method::ALL[index];
    }
    if filter_pixels {
        note(
            ui,
            lang.text(
                "The filter draws its own pixels instead.",
                "O filtro desenha os próprios pixels no lugar.",
            ),
            ui::MUTED,
        );
        return;
    }
    ui.add_space(6.0);
    toggle_row(
        ui,
        &mut resample.fxaa,
        lang.text("Anti-aliasing (FXAA)", "Anti-serrilhado (FXAA)"),
        Some(lang.text(
            "Smooths stair-stepped edges before enlarging",
            "Suaviza bordas serrilhadas antes de ampliar",
        )),
    );
    if resample.method.pixel_art() {
        gap(ui);
        section(ui, lang.text("Game lines", "Linhas do jogo"));
        let options: Vec<_> = Lines::ALL
            .iter()
            .map(|lines| (lines.label(lang), lines.detail(lang)))
            .collect();
        let current = Lines::ALL.iter().position(|l| *l == resample.lines);
        if let Some(index) = dropdown(ui, "resample lines", &options, current.unwrap_or(0)) {
            resample.lines = Lines::ALL[index];
        }
        gap(ui);
        section(ui, lang.text("Pixels per line", "Pixels por linha"));
        let widths = crate::crt::Columns::ALL;
        let options: Vec<_> = widths
            .iter()
            .map(|columns| (columns.label(lang), columns.detail(lang)))
            .collect();
        let current = widths.iter().position(|c| *c == resample.columns);
        if let Some(index) = dropdown(ui, "resample columns", &options, current.unwrap_or(0)) {
            resample.columns = widths[index];
        }
        if let Some([_, _, width, height]) = region {
            let (columns, lines) = resample.grid(width, height);
            let message = match lang {
                crate::i18n::Language::Portuguese => {
                    format!("Procura as bordas em {columns} × {lines} pixels.")
                }
                crate::i18n::Language::English => {
                    format!("Finds edges at {columns} × {lines} pixels.")
                }
            };
            note(ui, &message, ui::MUTED);
        }
    }
    if resample.method == Method::Fsr {
        gap(ui);
        section(ui, "FSR 1");
        slider(
            ui,
            &mut resample.sharpness,
            Resample::SHARPNESS,
            Resample::default().sharpness,
            lang.text("Sharpening", "Nitidez"),
            |value| format!("{value}%"),
        );
    }
}

/// The picture window: brightness, contrast, saturation and gamma.
fn color_controls(
    ui: &mut egui::Ui,
    adjust: &mut crate::picture::Adjust,
    lang: crate::i18n::Language,
) {
    use crate::overlay::{section_action, slider};
    use crate::picture::Adjust;

    if section_action(
        ui,
        lang.text("Color", "Cor"),
        lang.text("Restore defaults", "Restaurar padrão"),
        *adjust != Adjust::default(),
    ) {
        *adjust = Adjust::default();
    }
    let defaults = Adjust::default();
    slider(
        ui,
        &mut adjust.brightness,
        Adjust::BRIGHTNESS,
        defaults.brightness,
        lang.text("Brightness", "Brilho"),
        |value| format!("{value:+}"),
    );
    slider(
        ui,
        &mut adjust.contrast,
        Adjust::CONTRAST,
        defaults.contrast,
        lang.text("Contrast", "Contraste"),
        |value| format!("{value}%"),
    );
    slider(
        ui,
        &mut adjust.saturation,
        Adjust::SATURATION,
        defaults.saturation,
        lang.text("Saturation", "Saturação"),
        |value| format!("{value}%"),
    );
    slider(
        ui,
        &mut adjust.gamma,
        Adjust::GAMMA,
        defaults.gamma,
        lang.text("Gamma", "Gama"),
        |value| format!("{:.2}", value as f32 / 100.0),
    );
}

/// The tone mapping of an HDR input, shown while one plays.
fn tone_map_controls(
    ui: &mut egui::Ui,
    tone_map: &mut crate::picture::ToneMap,
    lang: crate::i18n::Language,
) {
    use crate::overlay::{gap, note, section_action, slider};
    use crate::picture::ToneMap;

    gap(ui);
    if section_action(
        ui,
        "HDR",
        lang.text("Restore defaults", "Restaurar padrão"),
        *tone_map != ToneMap::default(),
    ) {
        *tone_map = ToneMap::default();
    }
    let mut steps = tone_map.clamped().peak / ToneMap::STEP;
    if slider(
        ui,
        &mut steps,
        ToneMap::PEAK.start() / ToneMap::STEP..=ToneMap::PEAK.end() / ToneMap::STEP,
        ToneMap::default().peak / ToneMap::STEP,
        lang.text("Peak", "Pico"),
        |value| format!("{}", value * ToneMap::STEP),
    ) {
        tone_map.peak = steps * ToneMap::STEP;
    }
    note(
        ui,
        lang.text(
            "The brightest light the game sends, in cd/m². Lower it when highlights look dull, raise it when they clip.",
            "A luz mais forte que o jogo envia, em cd/m². Diminua se os realces parecerem apagados e aumente se estourarem.",
        ),
        ui::SOFT,
    );
}

fn tool_content(
    ui: &mut egui::Ui,
    tool: Tool,
    controls: &mut Controls<'_>,
    mode: Option<&Mode>,
    display_rate: Option<u32>,
    perf: &performance::Summary,
    pinned: bool,
) -> bool {
    use crate::overlay::{gap, note, section, section_action, toggle_row, volume};
    let lang = *controls.language;
    let mut crop_guide = false;
    match tool {
        Tool::Display => {
            let own = controls.filters.draws_picture();
            crop_guide = display_controls(ui, controls.scaling, controls.picture, mode, own, lang);
        }
        Tool::Picture => {
            color_controls(ui, &mut controls.picture.adjust, lang);
            if mode.is_some_and(|mode| mode.color.hdr_transfer().is_some()) {
                tone_map_controls(ui, &mut controls.picture.tone_map, lang);
            }
        }
        Tool::Filters => {
            let region = mode.map(|mode| controls.picture.region(mode));
            filter_controls(
                ui,
                controls.filters,
                mode,
                region,
                display_rate,
                controls.lut_import,
                lang,
            );
        }
        Tool::Audio => {
            section(ui, lang.text("Monitor", "Monitor"));
            match controls.mix.as_deref_mut() {
                Some(mix) => {
                    volume(ui, mix, lang.text("Volume", "Volume"));
                    toggle_row(ui, &mut mix.muted, lang.text("Mute", "Mudo"), None);
                    if let Some(peaks) = controls.audio_peaks {
                        level_meter(ui, peaks, lang);
                    }
                    toggle_row(
                        ui,
                        &mut mix.night,
                        lang.text("Night mode", "Modo noturno"),
                        Some(lang.text(
                            "Quiet sounds up, loud ones down",
                            "Sons baixos mais altos, altos mais baixos",
                        )),
                    );
                    gap(ui);
                    if section_action(
                        ui,
                        lang.text("Equalizer", "Equalizador"),
                        lang.text("Restore defaults", "Restaurar padrão"),
                        (mix.bass, mix.mid, mix.treble) != (0, 0, 0),
                    ) {
                        (mix.bass, mix.mid, mix.treble) = (0, 0, 0);
                    }
                    let range = *crate::audio::tone::BAND_DB.start() as i32
                        ..=*crate::audio::tone::BAND_DB.end() as i32;
                    for (band, label) in [
                        (&mut mix.bass, lang.text("Bass", "Graves")),
                        (&mut mix.mid, lang.text("Mid", "Médios")),
                        (&mut mix.treble, lang.text("Treble", "Agudos")),
                    ] {
                        let mut value = i32::from(*band);
                        if crate::overlay::slider(ui, &mut value, range.clone(), 0, label, |db| {
                            format!("{db:+} dB")
                        }) {
                            *band = value as i8;
                        }
                    }
                    if let Some(delay) = controls.audio_delay.as_deref_mut() {
                        gap(ui);
                        if section_action(
                            ui,
                            lang.text("Sync", "Sincronia"),
                            lang.text("Restore defaults", "Restaurar padrão"),
                            *delay != 0,
                        ) {
                            *delay = 0;
                        }
                        let mut value = (*delay).min(crate::audio::MAX_DELAY_MS) as i32;
                        if crate::overlay::slider(
                            ui,
                            &mut value,
                            0..=crate::audio::MAX_DELAY_MS as i32,
                            0,
                            lang.text("Delay", "Atraso"),
                            |value| format!("{value} ms"),
                        ) {
                            *delay = value as u32;
                        }
                    }
                }
                None => note(
                    ui,
                    lang.text(
                        "Off. Turn it on in the home screen.",
                        "Desligado. Ative na tela inicial.",
                    ),
                    ui::SOFT,
                ),
            }
        }
        Tool::Signal => crate::setup::signal_details(ui, &controls.session, mode, lang),
        Tool::Performance => performance_content(ui, perf, mode, display_rate, lang, pinned),
        Tool::Shortcuts => {
            crate::setup::shortcuts(ui, controls.session.alternate_audio, lang);
        }
        Tool::Gallery => gallery_content(ui, controls),
    }
    crop_guide
}

fn gallery_context(controls: &Controls<'_>) -> crate::gallery::Context {
    crate::gallery::Context {
        folders: controls.gallery_folders.clone(),
        output: controls.gallery_output.clone(),
        lang: *controls.language,
        window_fullscreen: *controls.fullscreen,
        toggle_window: false,
    }
}

/// The Gallery window: the grid, or the open file in a 16:9 viewer as wide
/// as the window.
fn gallery_content(ui: &mut egui::Ui, controls: &mut Controls<'_>) {
    let mut cx = gallery_context(controls);
    if !controls.gallery.viewing() {
        ui.add_space(4.0);
        controls.gallery.draw_grid(ui, &mut cx);
    } else if !controls.gallery.fills_window() {
        // As tall as a 16:9 picture needs, but never taller than the window
        // can grow, so the window never scrolls it.
        let room = crate::overlay::body_room(ui);
        let width = ui.available_width();
        let height = (room.x * 9.0 / 16.0 + crate::gallery::VIEWER_CHROME)
            .min(room.y.max(crate::gallery::VIEWER_CHROME));
        let (rect, _) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::hover());
        controls.gallery.draw_viewer(ui, rect, &mut cx);
    }
    if cx.toggle_window {
        *controls.fullscreen = !*controls.fullscreen;
    }
}

/// The filters window: which main filter is on and its settings, the color
/// LUT that goes with it, and whether screenshots keep them.
fn filter_controls(
    ui: &mut egui::Ui,
    filters: &mut crate::filter::Filters,
    mode: Option<&Mode>,
    region: Option<[u32; 4]>,
    display_rate: Option<u32>,
    lut_import: &mut bool,
    lang: crate::i18n::Language,
) {
    use crate::filter::{Kind, Sharpen};
    use crate::overlay::{dropdown, gap, section, section_action, slider, toggle_row};

    // Restores the chosen filter's own settings.
    let changed = match filters.kind {
        Kind::None => false,
        Kind::Crt => {
            filters.crt
                != crate::crt::Crt {
                    preset: filters.crt.preset,
                    ..Default::default()
                }
        }
        Kind::Sharpen => filters.sharpen != Sharpen::default(),
        Kind::Lcd => filters.lcd != filters.lcd.restored(),
        Kind::Art => filters.art != filters.art.restored(),
    };
    if section_action(
        ui,
        lang.text("Filter", "Filtro"),
        lang.text("Restore defaults", "Restaurar padrão"),
        changed,
    ) {
        match filters.kind {
            Kind::None => {}
            Kind::Crt => {
                filters.crt = crate::crt::Crt {
                    preset: filters.crt.preset,
                    ..Default::default()
                };
            }
            Kind::Sharpen => filters.sharpen = Sharpen::default(),
            Kind::Lcd => filters.lcd = filters.lcd.restored(),
            Kind::Art => filters.art = filters.art.restored(),
        }
    }
    let options: Vec<_> = Kind::ALL
        .iter()
        .map(|kind| (kind.label(lang), kind.detail(lang)))
        .collect();
    let current = Kind::ALL.iter().position(|kind| *kind == filters.kind);
    if let Some(index) = dropdown(ui, "filter", &options, current.unwrap_or(0)) {
        filters.kind = Kind::ALL[index];
    }

    match filters.kind {
        Kind::None => {}
        Kind::Crt => crt_controls(ui, &mut filters.crt, mode, display_rate, lang),
        Kind::Lcd => lcd_controls(ui, &mut filters.lcd, region, lang),
        Kind::Art => art_controls(ui, &mut filters.art, region, lang),
        Kind::Sharpen => {
            gap(ui);
            section(ui, lang.text("Sharpen", "Nitidez"));
            slider(
                ui,
                &mut filters.sharpen.amount,
                Sharpen::RANGE,
                Sharpen::default().amount,
                lang.text("Strength", "Força"),
                |value| format!("{value}%"),
            );
        }
    }
    gap(ui);
    if section_action(
        ui,
        lang.text("Color LUT", "LUT de cor"),
        lang.text("Restore defaults", "Restaurar padrão"),
        filters.lut && filters.grade != filters.grade.restored(),
    ) {
        filters.grade = filters.grade.restored();
    }
    let screen_filter = matches!(filters.kind, Kind::Crt | Kind::Lcd | Kind::Art);
    toggle_row(
        ui,
        &mut filters.lut,
        lang.text("Grade the colors", "Ajustar as cores"),
        Some(if screen_filter && filters.lut_last {
            lang.text("After the screen filter", "Depois do filtro de tela")
        } else {
            lang.text(
                "Before upscaling and the screen filter",
                "Antes da ampliação e do filtro de tela",
            )
        }),
    );
    if filters.lut {
        if screen_filter {
            let order = [
                (
                    lang.text("LUT first", "LUT primeiro"),
                    lang.text(
                        "The filter draws the graded picture",
                        "O filtro desenha a imagem já ajustada",
                    ),
                ),
                (
                    lang.text("Filter first", "Filtro primeiro"),
                    lang.text(
                        "The LUT grades what the filter drew, glow and mask included",
                        "A LUT ajusta o que o filtro desenhou, com brilho e máscara",
                    ),
                ),
            ];
            if let Some(index) =
                crate::overlay::dropdown(ui, "lut order", &order, usize::from(filters.lut_last))
            {
                filters.lut_last = index == 1;
            }
        }
        let grid = filters.kind == Kind::None;
        grade_controls(ui, &mut filters.grade, region, grid, lut_import, lang);
    }
    if filters.kind == Kind::None && !filters.lut {
        return;
    }
    gap(ui);
    section(ui, lang.text("Screenshots", "Prints"));
    let mut in_screenshots = !filters.plain_screenshots;
    toggle_row(
        ui,
        &mut in_screenshots,
        lang.text("Apply to screenshots", "Aplicar nos prints"),
        None,
    );
    filters.plain_screenshots = !in_screenshots;
}

/// The LCD filter's settings: the screen, its game pixels and fine tuning.
fn lcd_controls(
    ui: &mut egui::Ui,
    lcd: &mut crate::lcd::Lcd,
    region: Option<[u32; 4]>,
    lang: crate::i18n::Language,
) {
    use crate::lcd::{Columns, Lcd, Lines, Screen};
    use crate::overlay::{dropdown, gap, note, section, section_action, slider, toggle_row};
    gap(ui);
    section(ui, lang.text("Screen", "Tela"));
    let options: Vec<_> = Screen::ALL
        .iter()
        .map(|screen| (screen.label(lang), screen.detail(lang)))
        .collect();
    let current = Screen::ALL.iter().position(|s| *s == lcd.screen);
    if let Some(index) = dropdown(ui, "lcd screen", &options, current.unwrap_or(0)) {
        lcd.switch(Screen::ALL[index]);
    }
    gap(ui);
    section(ui, lang.text("Game lines", "Linhas do jogo"));
    let options: Vec<_> = Lines::ALL
        .iter()
        .map(|lines| (lines.label(lang), lines.detail(lang)))
        .collect();
    let current = Lines::ALL.iter().position(|l| *l == lcd.lines);
    if let Some(index) = dropdown(ui, "lcd lines", &options, current.unwrap_or(0)) {
        lcd.lines = Lines::ALL[index];
    }
    gap(ui);
    section(ui, lang.text("Pixels per line", "Pixels por linha"));
    let options: Vec<_> = Columns::ALL
        .iter()
        .map(|columns| (columns.label(lang), columns.detail(lang)))
        .collect();
    let current = Columns::ALL.iter().position(|c| *c == lcd.columns);
    if let Some(index) = dropdown(ui, "lcd columns", &options, current.unwrap_or(0)) {
        lcd.columns = Columns::ALL[index];
    }
    if let Some([_, _, width, height]) = region {
        let (columns, lines) = lcd.grid(width, height);
        note(
            ui,
            &match lang {
                crate::i18n::Language::English => {
                    format!("{columns} × {lines} game pixels. Crop the borders in Display.")
                }
                crate::i18n::Language::Portuguese => {
                    format!("{columns} × {lines} pixels do jogo. Corte as bordas em Exibição.")
                }
            },
            ui::MUTED,
        );
    }

    gap(ui);
    let defaults = lcd.restored();
    let tuning = |lcd: &Lcd| {
        (
            lcd.grid,
            lcd.spacing,
            lcd.contrast,
            lcd.color,
            lcd.ghosting,
            lcd.four_shades,
            lcd.subpixels,
        )
    };
    if section_action(
        ui,
        lang.text("Fine tuning", "Ajustes finos"),
        lang.text("Reset", "Zerar"),
        tuning(lcd) != tuning(&defaults),
    ) {
        *lcd = defaults;
    }
    let percent = |value: i32| format!("{value}%");
    slider(
        ui,
        &mut lcd.grid,
        Lcd::GRID,
        defaults.grid,
        lang.text("Grid", "Grade"),
        percent,
    );
    slider(
        ui,
        &mut lcd.spacing,
        Lcd::SPACING,
        defaults.spacing,
        lang.text("Spacing", "Espaçamento"),
        percent,
    );
    slider(
        ui,
        &mut lcd.contrast,
        Lcd::CONTRAST,
        defaults.contrast,
        lang.text("Contrast", "Contraste"),
        percent,
    );
    if lcd.screen.treats_color() {
        slider(
            ui,
            &mut lcd.color,
            Lcd::COLOR,
            defaults.color,
            lang.text("Screen color", "Cor da tela"),
            percent,
        );
    }
    slider(
        ui,
        &mut lcd.ghosting,
        Lcd::GHOSTING,
        defaults.ghosting,
        lang.text("Ghosting", "Rastro"),
        percent,
    );
    gap(ui);
    section(ui, lang.text("Options", "Opções"));
    if lcd.screen.monochrome() {
        toggle_row(
            ui,
            &mut lcd.four_shades,
            lang.text("Four shades", "Quatro tons"),
            Some(lang.text("Off for a smooth ramp", "Desligado para uma rampa suave")),
        );
    } else {
        toggle_row(
            ui,
            &mut lcd.subpixels,
            lang.text("RGB subpixels", "Subpixels RGB"),
            Some(lang.text("Needs large game pixels", "Precisa de pixels grandes")),
        );
    }
}

/// The color LUT's settings: the preset or `.cube` file, its strength,
/// and the retro handheld's grid when it draws one, with no main filter.
fn grade_controls(
    ui: &mut egui::Ui,
    grade: &mut crate::grade::Grade,
    region: Option<[u32; 4]>,
    grid: bool,
    lut_import: &mut bool,
    lang: crate::i18n::Language,
) {
    use crate::grade::{Grade, Preset};
    use crate::i18n::Language;
    use crate::lcd::{Columns, Lines};
    use crate::overlay::{dropdown, gap, note, section, section_action, slider};
    gap(ui);
    if section_action(
        ui,
        lang.text("Look", "Visual"),
        lang.text("Import .cube…", "Importar .cube…"),
        true,
    ) {
        *lut_import = true;
    }
    let file_name = grade
        .file
        .as_deref()
        .and_then(std::path::Path::file_name)
        .map(|name| name.to_string_lossy().into_owned());
    let options: Vec<_> = Preset::ALL
        .iter()
        .map(|preset| match (preset, &file_name) {
            (Preset::File, Some(name)) => (preset.label(lang), name.as_str()),
            _ => (preset.label(lang), preset.detail(lang)),
        })
        .collect();
    let current = Preset::ALL.iter().position(|p| *p == grade.preset);
    if let Some(index) = dropdown(ui, "grade preset", &options, current.unwrap_or(0)) {
        grade.preset = Preset::ALL[index];
    }
    if grade.preset == Preset::File {
        match (&grade.file, grade.lut()) {
            (None, _) => note(
                ui,
                lang.text(
                    "Import a .cube 3D LUT, the format FFmpeg's lut3d reads.",
                    "Importe uma LUT 3D .cube, o formato que o lut3d do FFmpeg lê.",
                ),
                ui::MUTED,
            ),
            (Some(_), Ok(lut)) => note(
                ui,
                &format!(
                    "{} · {}³",
                    file_name.as_deref().unwrap_or_default(),
                    lut.size
                ),
                ui::MUTED,
            ),
            (Some(_), Err(error)) => note(
                ui,
                &match lang {
                    Language::English => format!("Couldn't read the LUT: {error}"),
                    Language::Portuguese => format!("Não foi possível ler a LUT: {error}"),
                },
                ui::WARN,
            ),
        }
    }
    gap(ui);
    section(ui, lang.text("Grade", "Ajuste"));
    slider(
        ui,
        &mut grade.strength,
        Grade::STRENGTH,
        Grade::default().strength,
        lang.text("Strength", "Força"),
        |value| format!("{value}%"),
    );
    if grade.preset == Preset::RetroHandheld && !grid {
        note(
            ui,
            lang.text(
                "With a main filter, only its colors apply.",
                "Com um filtro principal, só as cores dele valem.",
            ),
            ui::MUTED,
        );
    }
    if grade.preset == Preset::RetroHandheld && grid {
        gap(ui);
        section(ui, lang.text("Game lines", "Linhas do jogo"));
        let options: Vec<_> = Lines::ALL
            .iter()
            .map(|lines| (lines.label(lang), lines.detail(lang)))
            .collect();
        let current = Lines::ALL.iter().position(|l| *l == grade.lines);
        if let Some(index) = dropdown(ui, "grade lines", &options, current.unwrap_or(0)) {
            grade.lines = Lines::ALL[index];
        }
        gap(ui);
        section(ui, lang.text("Pixels per line", "Pixels por linha"));
        let options: Vec<_> = Columns::ALL
            .iter()
            .map(|columns| (columns.label(lang), columns.detail(lang)))
            .collect();
        let current = Columns::ALL.iter().position(|c| *c == grade.columns);
        if let Some(index) = dropdown(ui, "grade columns", &options, current.unwrap_or(0)) {
            grade.columns = Columns::ALL[index];
        }
        if let Some([_, _, width, height]) = region {
            let (columns, lines) = grade.grid(width, height);
            note(
                ui,
                &match lang {
                    Language::English => format!("{columns} × {lines} game pixels."),
                    Language::Portuguese => format!("{columns} × {lines} pixels do jogo."),
                },
                ui::MUTED,
            );
        }
    }
    note(
        ui,
        lang.text(
            "LUTs expect SDR video. HDR previews are shown without them.",
            "LUTs esperam vídeo SDR. Prévias em HDR são mostradas sem elas.",
        ),
        ui::MUTED,
    );
}

/// The artistic filter's settings: the style, the pixels it works on, and
/// the style's own options.
fn art_controls(
    ui: &mut egui::Ui,
    art: &mut crate::art::Art,
    region: Option<[u32; 4]>,
    lang: crate::i18n::Language,
) {
    use crate::art::{Art, Palette, Pattern, Style, Tint};
    use crate::i18n::Language;
    use crate::lcd::Columns;
    use crate::overlay::{dropdown, gap, note, section, section_action, slider, toggle_row};
    gap(ui);
    section(ui, lang.text("Style", "Estilo"));
    let options: Vec<_> = Style::ALL
        .iter()
        .map(|style| (style.label(lang), style.detail(lang)))
        .collect();
    let current = Style::ALL.iter().position(|s| *s == art.style);
    if let Some(index) = dropdown(ui, "art style", &options, current.unwrap_or(0)) {
        art.switch(Style::ALL[index]);
    }
    gap(ui);
    section(ui, lang.text("Game lines", "Linhas do jogo"));
    let options: Vec<_> = Art::LINES
        .iter()
        .map(|lines| (lines.label(lang), lines.detail(lang)))
        .collect();
    let current = Art::LINES.iter().position(|l| *l == art.lines);
    if let Some(index) = dropdown(ui, "art lines", &options, current.unwrap_or(0)) {
        art.lines = Art::LINES[index];
    }
    gap(ui);
    section(ui, lang.text("Pixels per line", "Pixels por linha"));
    let options: Vec<_> = Columns::ALL
        .iter()
        .map(|columns| (columns.label(lang), columns.detail(lang)))
        .collect();
    let current = Columns::ALL.iter().position(|c| *c == art.columns);
    if let Some(index) = dropdown(ui, "art columns", &options, current.unwrap_or(0)) {
        art.columns = Columns::ALL[index];
    }
    if let Some([_, _, width, height]) = region {
        let (columns, lines) = art.grid(width, height);
        note(
            ui,
            &match lang {
                Language::English => format!("Works on {columns} × {lines} pixels."),
                Language::Portuguese => format!("Atua em {columns} × {lines} pixels."),
            },
            ui::MUTED,
        );
    }

    gap(ui);
    let defaults = art.restored();
    if section_action(
        ui,
        lang.text("Fine tuning", "Ajustes finos"),
        lang.text("Reset", "Zerar"),
        *art != defaults,
    ) {
        *art = defaults;
    }
    if matches!(art.style, Style::Cartoon | Style::Posterize | Style::Dither) {
        slider(
            ui,
            &mut art.levels,
            Art::LEVELS,
            defaults.levels,
            lang.text("Tones", "Tons"),
            |value| value.to_string(),
        );
    }
    if art.style == Style::Cartoon {
        slider(
            ui,
            &mut art.edges,
            Art::EDGES,
            defaults.edges,
            lang.text("Outlines", "Contornos"),
            |value| format!("{value}%"),
        );
    }
    if art.style == Style::Palette {
        let options: Vec<_> = Palette::ALL
            .iter()
            .map(|palette| (palette.label(lang), palette.detail(lang)))
            .collect();
        let current = Palette::ALL.iter().position(|p| *p == art.palette);
        if let Some(index) = dropdown(ui, "art palette", &options, current.unwrap_or(0)) {
            art.palette = Palette::ALL[index];
        }
        toggle_row(
            ui,
            &mut art.dither,
            lang.text("Dither between colors", "Pontilhar entre as cores"),
            None,
        );
    }
    if art.style == Style::Dither || (art.style == Style::Palette && art.dither) {
        let options: Vec<_> = Pattern::ALL
            .iter()
            .map(|pattern| (pattern.label(), pattern.detail(lang)))
            .collect();
        let current = Pattern::ALL.iter().position(|p| *p == art.pattern);
        if let Some(index) = dropdown(ui, "art pattern", &options, current.unwrap_or(0)) {
            art.pattern = Pattern::ALL[index];
        }
    }
    if art.style == Style::Monochrome {
        let options: Vec<_> = Tint::ALL
            .iter()
            .map(|tint| (tint.label(lang), tint.detail(lang)))
            .collect();
        let current = Tint::ALL.iter().position(|t| *t == art.tint);
        if let Some(index) = dropdown(ui, "art tint", &options, current.unwrap_or(0)) {
            art.tint = Tint::ALL[index];
        }
        if art.tint == Tint::Custom {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.add_space(10.0);
                ui.label(
                    egui::RichText::new(lang.text("Color", "Cor"))
                        .size(14.0)
                        .color(ui::TEXT),
                );
                ui.color_edit_button_srgb(&mut art.custom);
            });
        }
    }
}

/// The CRT filter's settings: the display, how it draws, and fine tuning.
fn crt_controls(
    ui: &mut egui::Ui,
    crt: &mut crate::crt::Crt,
    mode: Option<&Mode>,
    display_rate: Option<u32>,
    lang: crate::i18n::Language,
) {
    use crate::crt::Tuning;
    use crate::overlay::{dropdown, gap, section, section_action, slider, toggle_row};
    gap(ui);
    section(ui, lang.text("Display type", "Tipo de tela"));
    let presets = crate::crt::Preset::DISPLAYS;
    let options: Vec<_> = presets
        .iter()
        .map(|preset| (preset.label(lang), preset.detail(lang)))
        .collect();
    let current = presets.iter().position(|p| *p == crt.preset);
    if let Some(index) = dropdown(ui, "crt", &options, current.unwrap_or(0)) {
        crt.preset = presets[index];
    }
    gap(ui);
    section(ui, lang.text("Scanlines", "Linhas de varredura"));
    let counts = crate::crt::Lines::ALL;
    let options: Vec<_> = counts
        .iter()
        .map(|lines| (lines.label(lang), lines.detail(lang)))
        .collect();
    let current = counts.iter().position(|l| *l == crt.lines);
    if let Some(index) = dropdown(ui, "crt lines", &options, current.unwrap_or(0)) {
        crt.lines = counts[index];
    }
    gap(ui);
    section(ui, lang.text("Pixels per line", "Pixels por linha"));
    let widths = crate::crt::Columns::ALL;
    let options: Vec<_> = widths
        .iter()
        .map(|columns| (columns.label(lang), columns.detail(lang)))
        .collect();
    let current = widths.iter().position(|c| *c == crt.columns);
    if let Some(index) = dropdown(ui, "crt columns", &options, current.unwrap_or(0)) {
        crt.columns = widths[index];
    }
    gap(ui);
    section(ui, lang.text("Signal", "Sinal"));
    let signals = crate::crt::Signal::ALL;
    let options: Vec<_> = signals
        .iter()
        .map(|signal| (signal.label(lang), signal.detail(lang)))
        .collect();
    let current = signals.iter().position(|s| *s == crt.signal);
    if let Some(index) = dropdown(ui, "crt signal", &options, current.unwrap_or(0)) {
        crt.signal = signals[index];
    }

    gap(ui);
    let tuning = &mut crt.tuning;
    if section_action(
        ui,
        lang.text("Fine tuning", "Ajustes finos"),
        lang.text("Reset", "Zerar"),
        *tuning != Tuning::default(),
    ) {
        *tuning = Tuning::default();
    }
    let percent = |value: i32| format!("{value}%");
    slider(
        ui,
        &mut tuning.scanlines,
        Tuning::SCANLINES,
        100,
        lang.text("Scanlines", "Linhas"),
        percent,
    );
    slider(
        ui,
        &mut tuning.mask,
        Tuning::MASK,
        100,
        lang.text("Mask", "Máscara"),
        percent,
    );
    slider(
        ui,
        &mut tuning.sharpness,
        Tuning::SHARPNESS,
        0,
        lang.text("Sharpness", "Nitidez"),
        |value| format!("{value:+}"),
    );
    slider(
        ui,
        &mut tuning.glow,
        Tuning::GLOW,
        100,
        lang.text("Glow", "Brilho"),
        percent,
    );
    // Only curved glass has a bend to adjust.
    if crt.preset == crate::crt::Preset::Tube {
        slider(
            ui,
            &mut crt.tuning.curvature,
            Tuning::CURVATURE,
            100,
            lang.text("Curvature", "Curvatura"),
            percent,
        );
    }
    let cycle = mode
        .zip(display_rate)
        .and_then(|(mode, display)| crate::crt::scan_cycle(display, mode.rate));
    // Only said when the display cannot run it.
    let hint = cycle
        .is_none()
        .then(|| lang.text("Needs 2× the frame rate", "Precisa de 2× a taxa"));
    gap(ui);
    section(ui, lang.text("Options", "Opções"));
    toggle_row(
        ui,
        &mut crt.scan,
        lang.text("Rolling scan", "Varredura de feixe"),
        hint,
    );
}

/// UI zoom for the preview: 1.0 for a 1600 × 950 point window, so a typical
/// 1280 × 760 window shows the overlay at 0.8. It scales with the smaller
/// side ratio and is rounded so live resizing reuses font atlases.
fn overlay_zoom(width: u32, height: u32, scale: f32) -> f32 {
    let scale = scale.max(0.5);
    let fit = (width as f32 / scale / 1600.0).min(height as f32 / scale / 950.0);
    (fit.clamp(0.7, 1.4) * 50.0).round() / 50.0
}

fn window_layer(id: egui::Id) -> egui::LayerId {
    egui::LayerId::new(egui::Order::Middle, id)
}

/// What the pause overlay drew and asks of the picture behind it.
#[derive(Default)]
struct OverlayOutput {
    /// The taskbar and every open tool window.
    rects: Vec<egui::Rect>,
    /// Show the whole frame, with the crop drawn over it.
    crop_guide: bool,
}

/// Shades what the overscan crop removes and outlines what it keeps, over the
/// whole frame, which the preview shows uncropped meanwhile.
fn crop_guide_shapes(
    ctx: &egui::Context,
    mode: &Mode,
    scaling: Scaling,
    picture: &Picture,
) -> Vec<egui::Shape> {
    let screen = ctx.content_rect();
    let scale = ctx.pixels_per_point();
    let whole = Picture {
        crop: crate::picture::Crop::default(),
        ..*picture
    };
    let [x, y, width, height] = uniforms(
        mode,
        &mode.color,
        (screen.width() * scale).round() as u32,
        (screen.height() * scale).round() as u32,
        scaling,
        &whole,
        false,
    )
    .rect;
    let frame = egui::Rect::from_min_size(
        screen.min + egui::vec2(x, y) / scale,
        egui::vec2(width, height) / scale,
    );
    let [left, top, kept_width, kept_height] = picture.region(mode);
    let at = |px: u32, py: u32| {
        egui::pos2(
            frame.left() + frame.width() * px as f32 / mode.width.max(1) as f32,
            frame.top() + frame.height() * py as f32 / mode.height.max(1) as f32,
        )
    };
    let kept = egui::Rect::from_min_max(at(left, top), at(left + kept_width, top + kept_height));
    let shade = egui::Color32::from_black_alpha(170);
    let mut shapes: Vec<_> = [
        egui::Rect::from_min_max(frame.min, egui::pos2(frame.right(), kept.top())),
        egui::Rect::from_min_max(egui::pos2(frame.left(), kept.bottom()), frame.max),
        egui::Rect::from_min_max(
            egui::pos2(frame.left(), kept.top()),
            egui::pos2(kept.left(), kept.bottom()),
        ),
        egui::Rect::from_min_max(
            egui::pos2(kept.right(), kept.top()),
            egui::pos2(frame.right(), kept.bottom()),
        ),
    ]
    .into_iter()
    .filter(|band| band.is_positive())
    .map(|band| egui::Shape::rect_filled(band, 0.0, shade))
    .collect();
    shapes.push(egui::Shape::rect_stroke(
        kept,
        0.0,
        egui::Stroke::new(1.5, crate::theme::accent()),
        egui::StrokeKind::Outside,
    ));
    shapes
}

/// The pause overlay. Returns the rectangles it drew: the taskbar and every
/// open tool window.
fn preview_overlay(
    root: &mut egui::Ui,
    controls: &mut Controls<'_>,
    mode: Option<&Mode>,
    display_rate: Option<u32>,
    perf: &performance::Summary,
) -> OverlayOutput {
    use crate::overlay;
    let lang = *controls.language;
    let ctx = root.ctx().clone();
    // The gallery's file in fullscreen covers the menu.
    if controls.gallery.fills_window() {
        let screen = ctx.content_rect();
        let mut cx = gallery_context(controls);
        egui::Area::new(egui::Id::unique("gallery fullscreen"))
            .order(egui::Order::Foreground)
            .fixed_pos(screen.min)
            .show(&ctx, |ui| {
                ui.set_min_size(screen.size());
                controls.gallery.draw_viewer(ui, screen, &mut cx);
            });
        if cx.toggle_window {
            *controls.fullscreen = !*controls.fullscreen;
        }
        return OverlayOutput {
            rects: vec![screen],
            crop_guide: false,
        };
    }
    // Double-clicking the picture toggles fullscreen, as without the menu.
    if overlay::backdrop(root).double_clicked() {
        *controls.fullscreen = !*controls.fullscreen;
    }
    // The crop guide is only known once the windows are drawn, but goes
    // under the header and the taskbar.
    let guide_slot = root.painter().add(egui::Shape::Noop);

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

    // The stop button says how long the recording has run, since the
    // corner badge hides under the menu.
    let stop_label = controls.recording.map(|elapsed| {
        ctx.request_repaint_after(Duration::from_millis(500));
        let seconds = elapsed.as_secs();
        format!(
            "{} · {:02}:{:02}",
            lang.text("Stop recording", "Parar gravação"),
            seconds / 60,
            seconds % 60
        )
    });
    let count = Tool::ALL.len();
    let mut tools: Vec<_> = Tool::ALL
        .iter()
        .map(|tool| overlay::Tool {
            icon: tool.name(lang).0,
            label: tool.name(lang).1,
            active: tool.state(controls.layout).open,
        })
        .collect();
    tools.push(overlay::Tool {
        icon: ui::Icon::Camera,
        label: lang.text("Screenshot", "Print da tela"),
        active: false,
    });
    tools.push(overlay::Tool {
        icon: ui::Icon::Replay,
        label: lang.text("Save replay", "Salvar replay"),
        active: false,
    });
    tools.push(overlay::Tool {
        icon: if stop_label.is_some() {
            ui::Icon::Stop
        } else {
            ui::Icon::Record
        },
        label: stop_label
            .as_deref()
            .unwrap_or_else(|| lang.text("Record", "Gravar")),
        active: stop_label.is_some(),
    });
    tools.push(overlay::Tool {
        icon: ui::Icon::Pin,
        label: lang.text("Mini player", "Mini player"),
        active: false,
    });
    tools.push(overlay::Tool {
        icon: ui::Icon::Fullscreen,
        label: if *controls.fullscreen {
            lang.text("Exit fullscreen", "Sair da tela cheia")
        } else {
            lang.text("Fullscreen", "Tela cheia")
        },
        active: *controls.fullscreen,
    });
    let (clicked, taskbar) = overlay::taskbar(root, &tools, count);
    match clicked {
        Some(index) if index == count => *controls.screenshot = true,
        Some(index) if index == count + 1 => {
            *controls.record_request = Some(crate::record::Request::SaveReplay);
        }
        Some(index) if index == count + 2 => {
            *controls.record_request = Some(crate::record::Request::ToggleRecording);
        }
        Some(index) if index == count + 3 => *controls.mini_request = true,
        Some(index) if index == count + 4 => *controls.fullscreen = !*controls.fullscreen,
        Some(index) => {
            let tool = Tool::ALL[index];
            let layer = window_layer(tool.id());
            let state = tool.state(controls.layout);
            state.open = !state.open;
            if state.open {
                ctx.move_to_top(layer);
            } else {
                state.pinned = false;
            }
        }
        None => {}
    }
    // Windows open under the header and never cover the icon bar, and the
    // windows pinned over the preview keep to the same space.
    let space = overlay::Space::menu(ctx.content_rect(), header.bottom, taskbar);
    space.remember(&ctx);
    let mut output = OverlayOutput {
        rects: vec![taskbar],
        crop_guide: false,
    };
    let open: Vec<_> = Tool::ALL
        .into_iter()
        .filter(|tool| tool.state(controls.layout).open)
        .collect();
    // Closed windows are drawn too, while they fade out.
    for tool in Tool::ALL {
        let was_open = tool.state(controls.layout).open;
        let others: Vec<_> = open
            .iter()
            .filter(|other| **other != tool)
            .filter_map(|other| {
                let layer = window_layer(other.id());
                ctx.memory(|memory| memory.area_rect(layer.id))
            })
            .collect();
        let mut state = *tool.state(controls.layout);
        let mut crop_guide = false;
        if let Some(rect) = overlay::window(
            &ctx,
            &tool.window(&space, true, lang),
            &space,
            &others,
            &mut state,
            |ui| crop_guide = tool_content(ui, tool, controls, mode, display_rate, perf, false),
        ) && was_open
        {
            output.rects.push(rect);
        }
        output.crop_guide |= crop_guide;
        *tool.state(controls.layout) = state;
    }
    // The gallery stays over the other windows.
    if Tool::Gallery.state(controls.layout).open {
        ctx.move_to_top(window_layer(Tool::Gallery.id()));
    }
    if output.crop_guide
        && let Some(mode) = mode
    {
        let shapes = crop_guide_shapes(&ctx, mode, *controls.scaling, controls.picture);
        root.painter().set(guide_slot, egui::Shape::Vec(shapes));
    }
    output
}

/// Pinned tool windows stay over the running preview, without taking input.
fn pinned_windows(
    root: &mut egui::Ui,
    controls: &mut Controls<'_>,
    mode: Option<&Mode>,
    display_rate: Option<u32>,
    perf: &performance::Summary,
) {
    let ctx = root.ctx().clone();
    if !controls.layout.any_pinned() {
        return;
    }
    let lang = *controls.language;
    let space = crate::overlay::Space::recall(&ctx);
    for tool in Tool::ALL {
        let mut state = *tool.state(controls.layout);
        if !(state.open && state.pinned) {
            continue;
        }
        crate::overlay::window(
            &ctx,
            &tool.window(&space, false, lang),
            &space,
            &[],
            &mut state,
            |ui| {
                tool_content(ui, tool, controls, mode, display_rate, perf, true);
            },
        );
        *tool.state(controls.layout) = state;
    }
}

impl Presenter {
    pub async fn new(
        window: Arc<Window>,
        proxy: EventLoopProxy<Event>,
        output: DisplayOutput,
        // Told how far the start has got, from 0 to 1, for the splash.
        progress: &mut dyn FnMut(f32),
    ) -> Result<Self> {
        let instance = Instance::new(InstanceDescriptor::new_without_display_handle());
        let surface = instance.create_surface(window.clone())?;
        let adapter = instance
            .request_adapter(&RequestAdapterOptions {
                // On laptops with two GPUs, prefer the discrete one, which keeps
                // the CRT filter and HDR paths fast.
                power_preference: PowerPreference::HighPerformance,
                compatible_surface: Some(&surface),
                ..Default::default()
            })
            .await
            .context("no compatible GPU adapter")?;
        progress(0.35);
        let (device, queue) = adapter.request_device(&DeviceDescriptor::default()).await?;
        progress(0.5);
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
        // Immediate lets a variable-refresh display follow the frames; it
        // may tear on one without.
        let immediate = [PresentMode::Immediate, PresentMode::Mailbox]
            .into_iter()
            .find(|mode| caps.present_modes.contains(mode));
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

        progress(0.55);
        let pipeline = video_pipeline(&device, config.format);
        progress(0.7);
        let uniforms = video_uniform_buffer(&device);
        let context = egui::Context::default();
        ui::configure(&context);
        let crt = crt_pass::CrtPasses::new(&device, config.format);
        let look = look_pass::LookPasses::new(&device, config.format);
        progress(0.85);
        let resample = resample_pass::ResamplePasses::new(&device, config.format);
        progress(0.9);
        let ui = egui_winit::State::new(
            context.clone(),
            egui::ViewportId::ROOT,
            window.as_ref(),
            Some(window.scale_factor() as f32),
            window.theme(),
            None,
        );
        let renderer = Renderer::new(&device, config.format, RendererOptions::default());
        let video_lut = VideoLut::new(&device);
        let grade_last = grade_pass::GradePass::new(&device, config.format);
        let ambient = ambient_pass::AmbientPass::new(&device, config.format);
        progress(1.0);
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
            video_lut,
            grade_last,
            ambient,
            observed_color: None,
            context,
            ui,
            crt,
            look,
            resample,
            scan_refresh: 0,
            scanning: false,
            display_rate: None,
            offered_rates: Vec::new(),
            immediate,
            field: 0,
            second_field_at: None,
            cursor_hidden: false,
            styled_theme: crate::theme::current(),
            renderer,
            in_flight: false,
            shot: None,
            record: None,
            screenshot_folder: None,
            performance: Default::default(),
            last_video_submit: None,
            resize_pending: false,
            retry_at: None,
            mini: false,
            ui_repaint_at: None,
        })
    }

    pub fn display_hdr_info(&self) -> Option<DisplayHdrInfo> {
        self.hdr_adapter
            .as_ref()
            .map(|adapter| self.surface.display_hdr_info(adapter))
    }

    /// When the presenter must draw again without a new frame.
    pub fn wake_at(&self) -> Option<Instant> {
        self.second_field_at
    }

    /// The current display's refresh rate, read at most once a second.
    fn display_millihertz(&mut self) -> Option<u32> {
        let now = Instant::now();
        if self
            .display_rate
            .is_none_or(|(at, _)| now.duration_since(at) > Duration::from_secs(1))
        {
            let monitor = self.window.current_monitor();
            let rate = monitor
                .as_ref()
                .and_then(|monitor| monitor.refresh_rate_millihertz());
            if self.display_rate.is_none_or(|(_, old)| old != rate)
                && let Some(monitor) = monitor
            {
                let size = monitor.size();
                self.offered_rates = monitor
                    .video_modes()
                    .filter(|mode| mode.size() == size)
                    .map(|mode| mode.refresh_rate_millihertz())
                    .collect();
                self.offered_rates.sort_unstable();
                self.offered_rates.dedup();
            }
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

    /// Whether PlayPort's own title bar runs across the top of the window.
    pub fn title_bar_shown(&self) -> bool {
        !self.window.is_decorated() && self.window.fullscreen().is_none() && !self.mini
    }

    /// The title bar's height in physical pixels, or 0 without it.
    fn title_bar_pixels(&self) -> u32 {
        if self.title_bar_shown() {
            (crate::titlebar::HEIGHT * self.window.scale_factor() as f32).round() as u32
        } else {
            0
        }
    }

    pub fn set_cursor_hidden(&mut self, hidden: bool) {
        if self.cursor_hidden != hidden {
            self.cursor_hidden = hidden;
            self.window.set_cursor_visible(!hidden);
        }
    }

    /// Waits a moment for the frame on the GPU, so the next one can be
    /// drawn at once. A frame still not done stays in flight.
    pub fn finish_in_flight(&mut self) -> Result<()> {
        if self.in_flight
            && self
                .device
                .poll(PollType::Wait {
                    submission_index: None,
                    timeout: Some(Duration::from_millis(50)),
                })
                .is_ok()
        {
            self.in_flight = false;
        }
        self.poll()
    }

    pub fn poll(&mut self) -> Result<()> {
        self.device.poll(PollType::Poll)?;
        if let Some(shot) = self.shot.take() {
            self.shot = shot.finish(&self.proxy);
        }
        if let Some((pass, tap)) = &mut self.record {
            pass.collect(tap);
        }
        Ok(())
    }

    /// Draws the picture of a new frame again for a recording that takes it
    /// as shown, turns it into NV12 and starts reading it back.
    #[allow(clippy::too_many_arguments)]
    fn record_frame(
        &mut self,
        tap: Arc<crate::record::VideoTap>,
        with_filters: bool,
        mode: &Mode,
        color: &video::Color,
        picture: &Picture,
        field: f32,
        filters: &crate::filter::Filters,
        arrival: Instant,
    ) -> Result<()> {
        let [_, _, _, lines] = picture.region(mode);
        let size = record_pass::record_size(picture.shape(mode), lines);
        let (mut pass, _) = match self.record.take() {
            Some((pass, _)) if pass.fits(size, mode.rate) => (pass, ()),
            _ => (
                record_pass::RecordPass::new(
                    &self.device,
                    &self.queue,
                    self.config.format,
                    size,
                    mode.rate,
                ),
                (),
            ),
        };
        pass.collect(&tap);
        let plain = !with_filters;
        let drawn = self.drawn_by(filters, plain);
        let mut encoder = self
            .device
            .create_command_encoder(&CommandEncoderDescriptor {
                label: Some("recording picture"),
            });
        let rendered = self.render_picture(
            &mut encoder,
            &pass.picture_view,
            size,
            mode,
            color,
            picture,
            field,
            filters,
            plain,
            drawn,
        );
        let slot = rendered
            .is_ok()
            .then(|| pass.convert(&mut encoder, arrival))
            .flatten();
        self.queue.submit([encoder.finish()]);
        match slot {
            Some(index) => pass.map(index),
            None => {
                tap.dropped.fetch_add(1, Relaxed);
            }
        }
        self.record = Some((pass, tap));
        rendered
    }

    /// Whether a screenshot is still being read back.
    pub fn saving(&self) -> bool {
        self.shot.is_some()
    }

    /// Draws the picture again without the overlay and starts reading it
    /// back. `window` is the picture's rectangle in the window, which sets
    /// the size of a screenshot with the CRT simulation or a resampling method.
    fn take_screenshot(
        &mut self,
        mode: &Mode,
        color: &video::Color,
        picture: &Picture,
        field: f32,
        filters: &crate::filter::Filters,
        window: [f32; 4],
    ) -> Result<()> {
        if self.shot.is_some() {
            bail!("the previous screenshot is still being saved");
        }
        if self.output.hdr_input().is_some() {
            bail!("screenshots are not available for HDR video");
        }
        let format = self.config.format;
        if !screenshot::readable(format) {
            bail!("screenshots cannot read the {format:?} surface");
        }
        if self
            .video
            .as_ref()
            .and_then(UploadTextures::bind_group)
            .is_none()
        {
            bail!("there is no picture to save");
        }
        let plain = filters.plain_screenshots;
        let drawn = self.drawn_by(filters, plain);
        // A pass draws the picture at its size in the window; the decode
        // pass alone, at the source's visible lines in their shape.
        let size = match drawn {
            Drawn::Plain => {
                let [_, _, _, visible_height] = picture.region(mode);
                screenshot::plain_size(visible_height, picture.shape(mode))?
            }
            _ => (
                window[2].round().max(1.0) as u32,
                window[3].round().max(1.0) as u32,
            ),
        };
        let mut encoder = self
            .device
            .create_command_encoder(&CommandEncoderDescriptor {
                label: Some("screenshot"),
            });
        let texture = screenshot::target(&self.device, format, size.0, size.1);
        let view = texture.create_view(&Default::default());
        self.render_picture(
            &mut encoder,
            &view,
            size,
            mode,
            color,
            picture,
            field,
            filters,
            plain,
            drawn,
        )?;
        self.shot = Some(screenshot::PendingShot::submit(
            &self.device,
            &self.queue,
            encoder,
            &texture,
            self.screenshot_folder.clone(),
        ));
        Ok(())
    }

    /// The pass that draws a picture saved or recorded outside the window:
    /// the look, the CRT, a resampling method, or the decode pass alone.
    /// `plain` leaves the filters out.
    fn drawn_by(&self, filters: &crate::filter::Filters, plain: bool) -> Drawn {
        // The resampling passes hold the frame on screen while they are in
        // use: for a method, FXAA or a picture drawn smaller than its
        // source. They are released while a filter draws its own pixels.
        if !plain && filters.active_look().is_some() && self.look.draw().is_some() {
            Drawn::Look
        } else if !plain && filters.active_crt().is_some() && self.crt.draw().is_some() {
            Drawn::Crt
        } else if !filters.draws_picture()
            && self.resample.prepared().is_some()
            && self.resample.draw().is_some()
        {
            Drawn::Resample
        } else {
            Drawn::Plain
        }
    }

    /// Draws the picture into `target`, `size` pixels, as `drawn` says.
    #[allow(clippy::too_many_arguments)]
    fn render_picture(
        &mut self,
        encoder: &mut CommandEncoder,
        target: &TextureView,
        size: (u32, u32),
        mode: &Mode,
        color: &video::Color,
        picture: &Picture,
        field: f32,
        filters: &crate::filter::Filters,
        plain: bool,
        drawn: Drawn,
    ) -> Result<()> {
        let format = self.config.format;
        let Some(bind) = self.video.as_ref().and_then(UploadTextures::bind_group) else {
            bail!("there is no picture to save");
        };
        let [_, _, visible_width, visible_height] = picture.region(mode);
        let (width, height) = size;
        let rect = [0.0, 0.0, width as f32, height as f32];
        // With the LUT last, a screen filter draws into a canvas the LUT
        // grades into the target.
        let canvas = match filters.active_lut() {
            Some((grade, lut))
                if !plain && filters.grades_last() && matches!(drawn, Drawn::Look | Drawn::Crt) =>
            {
                Some(
                    self.grade_last
                        .prepare(&self.device, &self.queue, size, grade, &lut),
                )
            }
            _ => None,
        };
        let filter_target = canvas.map_or(target, |canvas| self.grade_last.view(canvas));
        match drawn {
            Drawn::Look => {
                let (Some(look), Some((pipeline, inputs))) =
                    (filters.active_look(), self.look.draw())
                else {
                    bail!("the filter is not ready");
                };
                let settings = look.uniforms(visible_width, visible_height, rect, format.is_srgb());
                self.look.write_settings(&self.queue, &settings);
                offscreen(encoder, filter_target, pipeline, inputs);
            }
            Drawn::Resample => {
                let (Some(prepared), Some((pipeline, inputs))) =
                    (self.resample.prepared(), self.resample.draw())
                else {
                    bail!("the resampling method is not ready");
                };
                if plain && (filters.sharpen_strength() > 0.0 || filters.active_lut().is_some()) {
                    // Decode again without the sharpen filter and the LUT.
                    // The next draw decodes the frame with them.
                    let (columns, lines) = prepared.grid(visible_width, visible_height);
                    let mut settings = uniforms(
                        mode,
                        color,
                        columns,
                        lines,
                        Scaling::Stretch,
                        picture,
                        false,
                    );
                    settings.field[1] = field;
                    self.queue
                        .write_buffer(&self.uniforms, 0, bytemuck::bytes_of(&settings));
                    self.resample.encode(encoder, bind);
                }
                self.resample.write_settings(
                    &self.queue,
                    &resample_pass::Settings::new(rect, prepared, format.is_srgb()),
                );
                offscreen(encoder, target, pipeline, inputs);
            }
            Drawn::Crt => {
                let (Some(crt), Some((pipeline, inputs))) = (filters.active_crt(), self.crt.draw())
                else {
                    bail!("the filter is not ready");
                };
                let settings = crate::crt::Uniforms::new(
                    crt,
                    visible_width,
                    visible_height,
                    rect,
                    self.window.scale_factor() as f32,
                    !format.is_srgb(),
                );
                self.crt.write_settings(&self.queue, &settings);
                offscreen(encoder, filter_target, pipeline, inputs);
            }
            Drawn::Plain => {
                let mut settings = uniforms(
                    mode,
                    color,
                    width,
                    height,
                    Scaling::Stretch,
                    picture,
                    format.is_srgb(),
                );
                settings.field[1] = field;
                if !plain {
                    settings.field[2] = filters.sharpen_strength();
                    if let Some((grade, lut)) = filters.active_lut() {
                        settings.lut = grade.decode_settings(&lut);
                    }
                }
                self.queue
                    .write_buffer(&self.uniforms, 0, bytemuck::bytes_of(&settings));
                offscreen(encoder, target, &self.pipeline, bind);
            }
        }
        if let Some(canvas) = canvas {
            let (pipeline, inputs) = self.grade_last.draw(canvas);
            offscreen(encoder, target, pipeline, inputs);
        }
        Ok(())
    }

    pub fn set_mode(&mut self, mode: &Mode) -> Result<()> {
        // An SDR surface tone maps an HDR input; an HDR surface takes only
        // its own encoding.
        let required = self.output.hdr_input();
        anyhow::ensure!(
            required.is_none() || mode.color.hdr_transfer() == required,
            "video color encoding differs from surface input {required:?}"
        );
        self.video = Some(UploadTextures::new(
            &self.device,
            &self.pipeline,
            &self.uniforms,
            mode,
            &self.video_lut,
        ));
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
        let present_mode = match self.immediate {
            Some(immediate) if controls.picture.as_they_arrive => immediate,
            _ => PresentMode::Fifo,
        };
        if present_mode != self.config.present_mode {
            crate::diagnostics::event("renderer", format_args!("Present mode {present_mode:?}"));
            self.description = self.description.replacen(
                &format!("; {}; ", present_name(self.config.present_mode)),
                &format!("; {}; ", present_name(present_mode)),
                1,
            );
            self.config.present_mode = present_mode;
            self.resize_pending = true;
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
        // the picture instead of snapping when the window changes size.
        let zoom = if showing_setup {
            1.0
        } else {
            overlay_zoom(size.width, size.height, self.window.scale_factor() as f32)
        };
        if (self.context.zoom_factor() - zoom).abs() > f32::EPSILON {
            self.context.set_zoom_factor(zoom);
        }
        let mut perf = self.performance.summary(Instant::now(), metrics);
        perf.offered_rates = self.offered_rates.clone();
        perf.as_they_arrive = self.config.present_mode != PresentMode::Fifo;
        let theme = crate::theme::current();
        if theme != self.styled_theme {
            ui::apply_theme(&self.context);
            crate::splash::set_icons(&self.window, theme);
            self.styled_theme = theme;
        }
        let mut ui_input = self.ui.take_egui_input(&self.window);
        // Without the Windows caption, PlayPort draws its own title bar above
        // the home screen and the preview, except in fullscreen.
        let title_bar = self.title_bar_shown();
        let chrome_scale = 1.0 / zoom;
        ui_input.safe_area_insets = Some(egui::SafeAreaInsets(egui::epaint::MarginF32 {
            top: if title_bar {
                crate::titlebar::HEIGHT * chrome_scale
            } else {
                0.0
            },
            ..Default::default()
        }));
        let mut close = false;
        let mut overlay = OverlayOutput::default();
        let mut output = self.context.run_ui(ui_input, |ui| {
            crate::keys::begin_frame();
            if let Some(setup) = controls.setup.as_deref_mut() {
                let lang = *controls.language;
                setup.window_fullscreen = *controls.fullscreen;
                if setup.draw(ui, &controls.session, mode, lang) {
                    *controls.language = lang.other();
                }
                if std::mem::take(&mut setup.toggle_fullscreen) {
                    *controls.fullscreen = !*controls.fullscreen;
                }
            } else if *controls.menu_open {
                overlay = preview_overlay(ui, &mut controls, mode, display_rate, &perf);
            } else if controls.overlay_enabled {
                pinned_windows(ui, &mut controls, mode, display_rate, &perf);
            }
            if let Some((title, detail, ok)) = controls.toast.filter(|_| !showing_setup) {
                crate::overlay::toast(ui.ctx(), title, detail, ok);
            }
            if controls.original && !showing_setup {
                crate::overlay::original_badge(ui.ctx(), *controls.language);
            }
            if let Some(elapsed) = controls
                .recording
                .filter(|_| !showing_setup && !*controls.menu_open)
            {
                crate::overlay::recording_badge(ui.ctx(), elapsed);
            }
            if title_bar {
                close = crate::titlebar::bar(ui.ctx(), &self.window, "PlayPort", chrome_scale);
            }
            crate::keys::end_frame();
        });
        if close {
            let _ = self.proxy.send_event(crate::Event::Close);
        }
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
        let hdr = self.output.hdr_input().is_some();
        // The original picture draws as with no filter, LUT, picture
        // adjustments, deinterlacing, resampling method or FXAA; the scale and
        // crop stay, so the picture keeps its place and size.
        let unfiltered;
        let filters = if controls.original {
            unfiltered = controls.filters.original();
            &unfiltered
        } else {
            &*controls.filters
        };
        let crt_settings = filters.active_crt().filter(|_| !hdr);
        let look_settings = filters.active_look().filter(|_| !hdr);
        let sharpen = if hdr { 0.0 } else { filters.sharpen_strength() };
        let scan = crt_settings
            .filter(|crt| crt.scan && !showing_setup && !*controls.menu_open)
            .zip(mode)
            .and_then(|(_, mode)| crate::crt::scan_cycle(display_rate?, mode.rate));
        let refresh = scan.map_or(0, |cycle| self.scan_refresh % cycle);
        // The rolling scan takes a new frame once per cycle.
        let new_frame = refresh == 0;
        // Adaptive deinterlacing compares each frame with the one before.
        let keep_previous = controls.picture.deinterlace == crate::picture::Deinterlace::Adaptive;
        // Consume after obtaining the drawable and preparing controls.
        let observation = if self.video.is_some() && !showing_setup && new_frame {
            mailbox
                .pop()
                .filter(|frame| frame.generation == generation)
                .map(|frame| self.update_video(frame, metrics, keep_previous))
                .transpose()?
        } else {
            None
        };
        // The color LUT grades in the decode pass, before the resampling
        // method or the screen filter.
        // Or after the CRT, LCD or artistic filter, when asked.
        let lut_last = filters
            .active_lut()
            .filter(|_| !hdr && filters.grades_last());
        if lut_last.is_none() {
            self.grade_last.release();
        }
        let lut_settings = filters
            .active_lut()
            .filter(|_| !hdr && lut_last.is_none())
            .map(|(grade, lut)| {
                if self.video_lut.set(&self.device, &self.queue, &lut)
                    && let Some(video) = &mut self.video
                {
                    video.rebind(
                        &self.device,
                        &self.pipeline,
                        &self.uniforms,
                        &self.video_lut,
                    );
                }
                grade.decode_settings(&lut)
            });
        let video_bind = if !showing_setup && (controls.show_picture || observation.is_some()) {
            self.video.as_ref().and_then(UploadTextures::bind_group)
        } else {
            None
        };
        let mut fresh_crt = false;
        let crt = match (crt_settings, mode, video_bind) {
            (Some(crt), Some(mode), Some(_)) => Some((crt, mode)),
            _ => None,
        };
        if crt_settings.is_none() {
            self.crt.release();
        }
        let has_look = look_settings.is_some();
        if !has_look {
            self.look.release();
        }
        let look = look_settings.filter(|_| mode.is_some() && video_bind.is_some());
        let mut fresh_look = false;
        let mut picture = *controls.picture;
        if overlay.crop_guide {
            picture.crop = crate::picture::Crop::default();
        }
        if self.output.hdr_input().is_some() || controls.original {
            picture.adjust = crate::picture::Adjust::default();
        }
        if controls.original {
            picture.deinterlace = crate::picture::Deinterlace::Off;
            picture.resample.method = crate::resample::Method::Nearest;
            picture.resample.fxaa = false;
        }
        // Bob and adaptive show the second field of each frame half a frame
        // later.
        let mut field_changed = false;
        match mode.filter(|_| picture.deinterlace.bobs() && !showing_setup) {
            Some(mode) => {
                let now = Instant::now();
                if observation.is_some() {
                    self.field = 0;
                    let period = f64::from(mode.rate.denominator) / f64::from(mode.rate.numerator);
                    self.second_field_at = Some(now + Duration::from_secs_f64(period / 2.0));
                } else if self
                    .second_field_at
                    .is_some_and(|at| now + Duration::from_millis(1) >= at)
                {
                    self.field = 1;
                    self.second_field_at = None;
                    field_changed = true;
                }
            }
            None => {
                self.field = 0;
                self.second_field_at = None;
            }
        }
        let field = (self.field ^ u32::from(picture.bottom_field_first)) as f32;
        // The picture fits the window below the title bar.
        let top = self.title_bar_pixels().min(size.height.saturating_sub(1));
        // Resampling other than nearest neighbour, FXAA and a picture drawn
        // smaller than its source have their own passes. The CRT and look
        // filters draw their own picture, and HDR stays untouched.
        let resample = mode
            .and_then(|mode| {
                let [_, _, width, height] = picture.region(mode);
                let rect = uniforms(
                    mode,
                    &mode.color,
                    size.width,
                    size.height - top,
                    *controls.scaling,
                    &picture,
                    false,
                )
                .rect;
                picture
                    .resample
                    .for_size((width, height), (rect[2], rect[3]))
            })
            .filter(|_| !hdr && crt_settings.is_none() && !has_look)
            // The video shader draws the picture while the method's own
            // shaders compile.
            .filter(|&resample| {
                let proxy = self.proxy.clone();
                self.resample.compile(&self.device, resample, move || {
                    let _ = proxy.send_event(Event::ShadersReady);
                })
            });
        if resample.is_none() {
            self.resample.release();
        }
        let resampling = resample.is_some() && mode.is_some() && video_bind.is_some();
        let mut shot_input = None;
        if let (Some(mode), Some(_)) = (mode, video_bind) {
            let color = self.observed_color.as_deref().unwrap_or(&mode.color);
            let mut uniforms = uniforms(
                mode,
                color,
                size.width,
                size.height - top,
                *controls.scaling,
                &picture,
                self.config.format.is_srgb(),
            );
            uniforms.rect[1] += top as f32;
            uniforms.color[3] = f32::from(matches!(self.output, DisplayOutput::HlgAsPq));
            uniforms.field[1] = field;
            uniforms.field[2] = sharpen;
            if hdr {
                // An HDR surface takes the encoded picture as it is.
                uniforms.field[3] = 0.0;
            }
            shot_input = Some((mode, color.clone(), uniforms.rect));
            let [_, _, visible_width, visible_height] = picture.region(mode);
            if let Some((crt, mode)) = crt {
                let mut settings = crate::crt::Uniforms::new(
                    crt,
                    visible_width,
                    visible_height,
                    uniforms.rect,
                    self.window.scale_factor() as f32,
                    !self.config.format.is_srgb(),
                );
                if let Some(cycle) = scan {
                    settings.scan = [cycle as f32, refresh as f32, 0.0, 0.0];
                }
                fresh_crt = self.crt.prepare(
                    &self.device,
                    &self.queue,
                    crt,
                    (visible_width, visible_height),
                    &settings,
                );
                // The decode pass fills a texture the size of the visible
                // region, in linear light.
                uniforms = self::uniforms(
                    mode,
                    color,
                    visible_width,
                    visible_height,
                    Scaling::Stretch,
                    &picture,
                    true,
                );
                uniforms.field[1] = field;
            } else if let Some(look) = &look {
                let grid = look.grid(visible_width, visible_height);
                let settings = look.uniforms(
                    visible_width,
                    visible_height,
                    uniforms.rect,
                    self.config.format.is_srgb(),
                );
                fresh_look =
                    self.look
                        .prepare(&self.device, &self.queue, grid, look.lut(), &settings);
                // The decode pass fills a texture with one texel per game
                // pixel, gamma encoded as the console sent it.
                uniforms = self::uniforms(
                    mode,
                    color,
                    grid.0,
                    grid.1,
                    Scaling::Stretch,
                    &picture,
                    false,
                );
                uniforms.field[1] = field;
            } else if let Some(resample) = resample {
                let decoded = resample.grid(visible_width, visible_height);
                let output = (uniforms.rect[2] as u32, uniforms.rect[3] as u32);
                let settings = resample_pass::Settings::new(
                    uniforms.rect,
                    resample,
                    self.config.format.is_srgb(),
                );
                self.resample.prepare(
                    &self.device,
                    &self.queue,
                    resample,
                    decoded,
                    output,
                    &settings,
                );
                // The decode pass fills a texture at the size the method
                // reads, gamma encoded as the console sent it.
                uniforms = self::uniforms(
                    mode,
                    color,
                    decoded.0,
                    decoded.1,
                    Scaling::Stretch,
                    &picture,
                    false,
                );
                uniforms.field[1] = field;
                uniforms.field[2] = sharpen;
            }
            if let Some(lut) = lut_settings {
                uniforms.lut = lut;
            }
            self.queue
                .write_buffer(&self.uniforms, 0, bytemuck::bytes_of(&uniforms));
        }
        if let (Some(_), Some(bind)) = (crt, video_bind)
            && (new_frame || fresh_crt || field_changed)
        {
            self.crt.encode(&mut encoder, bind);
        }
        // A look with trails takes each frame once, so that redrawing the
        // same frame does not shorten them.
        if let (Some(look), Some(bind)) = (&look, video_bind)
            && (observation.is_some() || fresh_look || field_changed || look.persistence() == 0.0)
        {
            self.look.encode(&mut encoder, bind);
        }
        // Without the rolling scan every draw takes the current frame, so
        // the resampling passes run each time.
        if resampling && let Some(bind) = video_bind {
            self.resample.encode(&mut encoder, bind);
        }
        // The bars beside the picture: the frame decoded small, to spread
        // over them once the picture is drawn.
        let mut ambient_draw = None;
        if picture.ambient
            && !hdr
            && !showing_setup
            && let (Some((mode, color, rect)), Some(video)) = (&shot_input, &self.video)
            && video.bind_group().is_some()
        {
            let area = [
                0.0,
                top as f32,
                size.width as f32,
                size.height.saturating_sub(top) as f32,
            ];
            if rect[2] < area[2] - 1.0 || rect[3] < area[3] - 1.0 {
                let small = self.ambient.small();
                let mut settings = uniforms(
                    mode,
                    color,
                    small.0,
                    small.1,
                    Scaling::Stretch,
                    &picture,
                    self.config.format.is_srgb(),
                );
                settings.field[1] = field;
                self.queue
                    .write_buffer(&self.ambient.uniforms, 0, bytemuck::bytes_of(&settings));
                let bind = video.ambient_bind(
                    &self.device,
                    &self.pipeline,
                    &self.ambient.uniforms,
                    &self.video_lut,
                );
                offscreen(&mut encoder, self.ambient.view(), &self.pipeline, bind);
                ambient_draw = Some(self.ambient.prepare(&self.queue, *rect, area));
            }
        }
        let crt_draw = crt.and(self.crt.draw());
        let look_draw = look.as_ref().and(self.look.draw());
        let resample_draw = if resampling {
            self.resample.draw()
        } else {
            None
        };
        // The LUT last: the filter draws into a canvas the LUT grades into
        // the window.
        let mut graded = None;
        if let (Some((grade, lut)), Some((pipeline, inputs))) = (&lut_last, crt_draw.or(look_draw))
        {
            let canvas = self.grade_last.prepare(
                &self.device,
                &self.queue,
                (size.width, size.height),
                grade,
                lut,
            );
            offscreen(&mut encoder, self.grade_last.view(canvas), pipeline, inputs);
            graded = Some(self.grade_last.draw(canvas));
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
            if let Some((pipeline, inputs)) = graded.or(crt_draw).or(look_draw).or(resample_draw) {
                pass.set_pipeline(pipeline);
                pass.set_bind_group(0, inputs, &[]);
                pass.draw(0..3, 0..1);
            } else if let Some(bind) = video_bind {
                pass.set_pipeline(&self.pipeline);
                pass.set_bind_group(0, bind, &[]);
                pass.draw(0..3, 0..1);
            }
            if let Some((pipeline, bind)) = ambient_draw {
                pass.set_pipeline(pipeline);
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
            self.performance.record(submitted, arrival, metrics);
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
        self.queue.on_submitted_work_done(move || {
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
        // A recording that takes the picture as shown gets each new frame,
        // drawn without the overlay and without the rolling scan. An HDR
        // surface's picture cannot be recorded.
        match (controls.record_picture.take(), &shot_input, arrival) {
            (Some((tap, with_filters)), Some((mode, color, _)), Some(arrival))
                if !showing_setup && !hdr =>
            {
                if let Err(error) = self.record_frame(
                    tap,
                    with_filters,
                    mode,
                    color,
                    &picture,
                    field,
                    filters,
                    arrival,
                ) {
                    crate::diagnostics::event(
                        "record",
                        format_args!("Could not draw the picture for the recording: {error:#}"),
                    );
                }
            }
            (None, ..) => self.record = None,
            _ => {}
        }
        if std::mem::take(controls.screenshot) && !showing_setup {
            let taken = match shot_input {
                Some((mode, color, window)) => {
                    self.take_screenshot(mode, &color, &picture, field, filters, window)
                }
                None => Err(anyhow!("there is no picture to save")),
            };
            if let Err(error) = taken {
                let _ = self
                    .proxy
                    .send_event(Event::ScreenshotSaved(Err(format!("{error:#}"))));
            }
        }
        for id in textures_to_free {
            self.renderer.free_texture(&id);
        }
        Ok(observation)
    }

    /// Uploads a new frame; with `keep_previous`, the frame it replaces is
    /// copied aside first, for adaptive deinterlacing.
    fn update_video(
        &mut self,
        frame: Frame,
        metrics: &Metrics,
        keep_previous: bool,
    ) -> Result<FrameObservation> {
        let start = Instant::now();
        let Some(upload) = &mut self.video else {
            bail!("a capture frame arrived before the video mode was set");
        };
        if keep_previous && upload.ready {
            // The copy is submitted now: the uploads below wait for the
            // next submission, so they land after it.
            let mut encoder = self
                .device
                .create_command_encoder(&CommandEncoderDescriptor {
                    label: Some("previous frame"),
                });
            for (from, to) in upload.planes.iter().zip(&upload.previous) {
                encoder.copy_texture_to_texture(
                    from.texture.as_image_copy(),
                    to.texture.as_image_copy(),
                    from.extent,
                );
            }
            self.queue.submit([encoder.finish()]);
        }
        for (plane, bytes) in upload.planes.iter().zip(&frame.pixels.planes) {
            if !bytes.is_empty() {
                plane.upload(&self.queue, bytes);
                metrics.upload_bytes.fetch_add(bytes.len() as u64, Relaxed);
            }
        }
        metrics.upload.record(start.elapsed());
        upload.ready = true;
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
    settings: &Picture,
    srgb_target: bool,
) -> Uniforms {
    let area = [width as f32, height as f32];
    let region = settings.region(mode).map(|value| value as f32);
    let source = [region[2], region[3]];
    let picture = settings.shape(mode);
    let fit = (area[0] / picture[0]).min(area[1] / picture[1]);
    let size = match scaling {
        Scaling::Native => source,
        Scaling::Stretch => area,
        Scaling::Fit => [(picture[0] * fit).round(), (picture[1] * fit).round()],
        Scaling::Integer => {
            // A small tolerance keeps an exact fit from rounding down.
            let whole = (fit + 1e-4).floor().max(1.0);
            let scale = if fit >= 1.0 { whole } else { fit };
            [(picture[0] * scale).round(), (picture[1] * scale).round()]
        }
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
        crop: region,
        adjust: settings.adjust.factors(),
        // An HDR input is tone mapped unless the surface takes it as it is.
        field: [
            settings.deinterlace.shader_mode(),
            0.0,
            0.0,
            settings.tone_map.factor(mode.color.hdr_transfer()),
        ],
        lut: [[0.0; 4]; 3],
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
            BindGroupLayoutEntry {
                binding: 3,
                visibility: ShaderStages::FRAGMENT,
                ty: BindingType::Texture {
                    sample_type: TextureSampleType::Float { filterable: true },
                    view_dimension: TextureViewDimension::D3,
                    multisampled: false,
                },
                count: None,
            },
            BindGroupLayoutEntry {
                binding: 4,
                visibility: ShaderStages::FRAGMENT,
                ty: BindingType::Sampler(SamplerBindingType::Filtering),
                count: None,
            },
            plane(5),
            plane(6),
        ],
    });
    let layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
        label: Some("video"),
        bind_group_layouts: &[Some(&inputs)],
        immediate_size: 0,
    });
    fullscreen_pipeline(device, format, &shader, "PlayPort video", Some(&layout))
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
    fn bind_group(&self) -> Option<&BindGroup> {
        self.ready.then_some(&self.bind)
    }

    fn new(
        device: &Device,
        pipeline: &RenderPipeline,
        uniforms: &Buffer,
        mode: &Mode,
        lut: &VideoLut,
    ) -> Self {
        let (width, height) = (mode.width, mode.height);
        let new_planes = || match mode.packing {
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
        let planes = new_planes();
        let previous = new_planes();
        let view_of = |plane: &TexturePlane| plane.texture.create_view(&Default::default());
        let views = planes.each_ref().map(view_of);
        let previous_views = previous.each_ref().map(view_of);
        let bind = video_bind_group(device, pipeline, uniforms, &views, &previous_views, lut);
        Self {
            planes,
            views,
            previous,
            previous_views,
            bind,
            ambient: std::cell::OnceCell::new(),
            ready: false,
        }
    }

    /// Binds the planes again with a new LUT table.
    fn rebind(
        &mut self,
        device: &Device,
        pipeline: &RenderPipeline,
        uniforms: &Buffer,
        lut: &VideoLut,
    ) {
        self.bind = video_bind_group(
            device,
            pipeline,
            uniforms,
            &self.views,
            &self.previous_views,
            lut,
        );
        self.ambient = std::cell::OnceCell::new();
    }

    /// The planes bound with `uniforms`, for the ambient pass.
    fn ambient_bind(
        &self,
        device: &Device,
        pipeline: &RenderPipeline,
        uniforms: &Buffer,
        lut: &VideoLut,
    ) -> &BindGroup {
        self.ambient.get_or_init(|| {
            video_bind_group(
                device,
                pipeline,
                uniforms,
                &self.views,
                &self.previous_views,
                lut,
            )
        })
    }
}

fn video_bind_group(
    device: &Device,
    pipeline: &RenderPipeline,
    uniforms: &Buffer,
    views: &[TextureView; 2],
    previous: &[TextureView; 2],
    lut: &VideoLut,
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
            BindGroupEntry {
                binding: 3,
                resource: BindingResource::TextureView(&lut.table),
            },
            BindGroupEntry {
                binding: 4,
                resource: BindingResource::Sampler(&lut.sampler),
            },
            BindGroupEntry {
                binding: 5,
                resource: BindingResource::TextureView(&previous[0]),
            },
            BindGroupEntry {
                binding: 6,
                resource: BindingResource::TextureView(&previous[1]),
            },
        ],
    })
}

mod ambient_pass;
mod crt_pass;
mod grade_pass;
mod look_pass;
mod performance;
mod record_pass;
mod resample_pass;
mod screenshot;

#[cfg(test)]
mod validation;
