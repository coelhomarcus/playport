#![cfg_attr(not(test), windows_subsystem = "windows")]

#[cfg(not(target_os = "windows"))]
compile_error!("PlayPort targets Windows only.");

/// `println!` for command output that may go to a pipe the reader closes
/// early, such as `playport --list | Select-Object -First 3`, where
/// `println!` would panic.
macro_rules! outln {
    ($($arg:tt)*) => {{
        use std::io::Write as _;
        let _ = writeln!(std::io::stdout(), $($arg)*);
    }};
}

/// `print!` that ignores a closed pipe, like `outln!`.
macro_rules! out {
    ($($arg:tt)*) => {{
        use std::io::Write as _;
        let _ = write!(std::io::stdout(), $($arg)*);
    }};
}

mod art;
mod audio;
mod awake;
mod cadence;
mod capture;
mod clipboard;
mod clock;
mod crt;
mod diagnostics;
mod filter;
mod gallery;
mod grade;
mod home;
mod hotkeys;
mod hotplug;
mod i18n;
mod keys;
mod layout;
mod lcd;
mod look;
mod metrics;
mod overlay;
mod picture;
mod present;
mod preview_pointer;
mod profiles;
mod record;
mod resample;
mod setup;
mod signal;
mod splash;
mod theme;
mod titlebar;
mod ui;
mod update;
mod video;

use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail, ensure};
use crossbeam_queue::ArrayQueue;
use winit::{
    application::ApplicationHandler,
    dpi::{LogicalSize, PhysicalPosition, PhysicalSize},
    event::{ElementState, MouseButton, WindowEvent},
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy},
    keyboard::{Key, NamedKey},
    monitor::MonitorHandle,
    window::{Fullscreen, Window, WindowId, WindowLevel},
};

use crate::{
    metrics::Metrics,
    present::{Controls, DisplayOutput, FrameObservation, Presenter, Scaling},
    video::{Frame, HdrTransfer, Mode, Packing},
};

#[derive(Debug)]
enum Event {
    Configured {
        generation: u64,
        source: String,
        started: Instant,
        requested: String,
        effective: Mode,
    },
    FrameReady,
    GpuReady,
    /// The resampling shaders compiled, so the picture is drawn with them.
    ShadersReady,
    /// Where a screenshot was saved, or why it was not.
    ScreenshotSaved(Result<PathBuf, String>),
    Failed(String),
    VideoFailed(u64, anyhow::Error),
    AudioStatus(u64, String),
    SetupCatalog(u64, setup::Catalog),
    SetupAudio(u64, setup::AudioCatalog),
    /// A video capture device was connected or removed.
    DevicesChanged,
    /// The file picked for a profile import or export, if any.
    ProfileFile(profiles::FileRequest, Result<Option<PathBuf>, String>),
    /// The `.cube` file picked for the color LUT, already read once
    /// to check it.
    LutFile(Result<Option<PathBuf>, String>),
    /// A saved replay or recording, or a problem with them.
    Record(record::Notice),
    /// The folder picked for replays and recordings, if any.
    RecordFolder(record::Folder, Result<Option<PathBuf>, String>),
    /// The title bar's close button was clicked.
    Close,
    /// A shortcut pressed while another window had the focus.
    GlobalShortcut(keys::Action),
    /// The global shortcuts Windows refused, as another app holds them.
    GlobalShortcutsRefused(Vec<keys::Action>),
}

#[derive(Clone, Copy, Debug)]
enum Source {
    Synthetic(Packing),
    SyntheticSignal,
    SyntheticReconnect,
    SyntheticHdr(HdrTransfer),
    Device(usize, usize),
    Setup,
}

enum Command {
    List,
    ListAudio,
    Setup {
        force: bool,
        path: Option<PathBuf>,
    },
    Preview {
        source: Source,
        preview_p010: bool,
        display_output: DisplayOutput,
        duration: Option<Duration>,
        report: Option<PathBuf>,
        preview_menu_enabled: bool,
        filters: Box<filter::Filters>,
        picture: picture::Picture,
        audio: Option<audio::Options>,
        record: Box<record::Cli>,
    },
    Help,
}

const HELP: &str = "PlayPort — video diagnostics
  playport [--setup] [--profile file]
  playport --list
  playport --list-audio
  playport --capture <device> <mode> [--preview-p010|--capture-hdr pq|hlg] [--seconds N] [--report file] [--hide-controls] [--crt arcade|tube|pvm] [--crt-signal rgb|s-video|composite] [--crt-scan] [--lcd gb|pocket|gbc|gba|lcd] [--lut preset|file.cube [--lut-last]] [--art cartoon|posterize|palette|dither|mono] [--sharpen 0-100] [--resample nearest|bilinear|bicubic|lanczos|xbrz|scalefx|fsr] [--fxaa] [--aspect-4-3] [--fill-bars] [--vrr]
  playport --synthetic [nv12|yuy2|uyvy|mjpeg|p010|hdr-pq|hdr-hlg|signal|reconnect] [--seconds N] [--report file] [--hide-controls] [--crt arcade|tube|pvm] [--crt-signal rgb|s-video|composite] [--crt-scan] [--lcd gb|pocket|gbc|gba|lcd] [--lut preset|file.cube [--lut-last]] [--art cartoon|posterize|palette|dither|mono] [--sharpen 0-100] [--resample nearest|bilinear|bicubic|lanczos|xbrz|scalefx|fsr] [--fxaa] [--aspect-4-3] [--fill-bars] [--vrr]

Replay and recording
  --record records from the first picture until PlayPort closes
  --save-replay keeps a replay and saves it when PlayPort closes
  --record-folder DIR saves there for this run
  --record-as-shown records the picture as the window draws it, with the filters
  By default, F9 saves the replay and F8 starts or stops recording

Optional preview audio
  --audio-input ID|default --audio-output ID|default
  --audio-alternate ID|default --audio-volume 0..100 --audio-muted --audio-night --audio-exercise
  --audio-bypass --audio-delay-ms N
  By default, M toggles mute and O switches outputs

--sdr-surface-10bit selects RGB10A2 sRGB output when available
--hlg-to-pq converts an HLG source for a PQ surface
--tone-map shows a synthetic HDR pattern tone mapped on an SDR surface
Esc or right-click toggles preview controls
Double-click toggles fullscreen";

fn parse_args() -> Result<Command> {
    let mut args = std::env::args().skip(1).peekable();
    let source = match args.next().as_deref() {
        None => {
            return Ok(Command::Setup {
                force: false,
                path: None,
            });
        }
        Some(option @ ("--setup" | "--profile")) => {
            let force = option == "--setup";
            let path = if force && args.peek().is_some() {
                ensure!(
                    args.next().as_deref() == Some("--profile"),
                    "expected --profile after --setup"
                );
                Some(args.next().context("missing profile filename")?.into())
            } else if force {
                None
            } else {
                Some(args.next().context("missing profile filename")?.into())
            };
            ensure!(args.next().is_none(), "unexpected profile argument");
            return Ok(Command::Setup { force, path });
        }
        Some("--help" | "-h") => return Ok(Command::Help),
        Some("--list") => {
            ensure!(args.next().is_none(), "--list does not take arguments");
            return Ok(Command::List);
        }
        Some("--list-audio") => {
            ensure!(
                args.next().is_none(),
                "--list-audio does not take arguments"
            );
            return Ok(Command::ListAudio);
        }
        Some("--capture") => Source::Device(
            args.next().context("missing device index")?.parse()?,
            args.next().context("missing mode index")?.parse()?,
        ),
        Some("--synthetic") => {
            match args
                .next_if(|argument| !argument.starts_with('-'))
                .as_deref()
            {
                None | Some("nv12") => Source::Synthetic(Packing::Nv12),
                Some("yuy2") => Source::Synthetic(Packing::Yuy2),
                Some("uyvy") => Source::Synthetic(Packing::Uyvy),
                Some("mjpeg") => Source::Synthetic(Packing::Mjpeg),
                Some("p010") => Source::Synthetic(Packing::P010),
                Some("hdr-pq") => Source::SyntheticHdr(HdrTransfer::Pq),
                Some("hdr-hlg") => Source::SyntheticHdr(HdrTransfer::Hlg),
                Some("signal") => Source::SyntheticSignal,
                Some("reconnect") => Source::SyntheticReconnect,
                Some(other) => bail!("unknown synthetic packing: {other}"),
            }
        }
        Some(other) => bail!("unknown command: {other}\n{HELP}"),
    };
    let mut duration = None;
    let mut report = None;
    let mut preview_menu_enabled = true;
    let mut crt = crt::Crt::default();
    let mut sharpen = None;
    let mut lcd = None;
    let mut lut = None;
    let mut lut_last = false;
    let mut art = None;
    let mut picture = picture::Picture::default();
    let mut preview_p010 = false;
    let mut sdr_surface_10bit = false;
    let mut capture_hdr = None;
    let mut hlg_to_pq = false;
    let mut tone_map = false;
    let mut audio_in = None;
    let mut audio_out = None;
    let mut audio_alt = None;
    let mut audio_muted = false;
    let mut audio_night = false;
    let mut audio_volume = None;
    let mut audio_exercise = false;
    let mut audio_bypass = false;
    let mut audio_delay = None;
    let mut record = record::Cli::default();
    while let Some(option) = args.next() {
        match option.as_str() {
            "--record" => record.record = true,
            "--save-replay" => record.save_replay = true,
            "--record-as-shown" => record.as_shown = true,
            "--record-folder" => {
                record.folder = Some(PathBuf::from(
                    args.next().context("missing recording folder")?,
                ));
            }
            "--seconds" => {
                let seconds: u32 = args.next().context("missing number of seconds")?.parse()?;
                ensure!(seconds > 0, "duration must be positive");
                duration = Some(Duration::from_secs(seconds.into()));
            }
            "--hide-controls" => preview_menu_enabled = false,
            "--crt" => {
                crt.preset = args
                    .next()
                    .as_deref()
                    .and_then(crt::Preset::parse)
                    .context("--crt requires off, arcade, tube or pvm")?;
            }
            "--crt-scan" => crt.scan = true,
            "--lut-last" => lut_last = true,
            "--lut" => {
                let value = args
                    .next()
                    .context("--lut requires a preset or a .cube file")?;
                lut = Some(match grade::Preset::parse(&value) {
                    Some(preset) => grade::Grade {
                        preset,
                        ..grade::Grade::default()
                    },
                    None => {
                        let path = PathBuf::from(&value);
                        grade::Lut::load(&path).with_context(|| {
                            format!("--lut requires warm, cool, cinema, neon, black-and-white, retro-handheld or a .cube file; {value}")
                        })?;
                        grade::Grade {
                            preset: grade::Preset::File,
                            file: Some(path),
                            ..grade::Grade::default()
                        }
                    }
                });
            }
            "--art" => {
                art = Some(
                    args.next()
                        .as_deref()
                        .and_then(art::Style::parse)
                        .context("--art requires cartoon, posterize, palette, dither or mono")?,
                );
            }
            "--lcd" => {
                lcd = Some(
                    args.next()
                        .as_deref()
                        .and_then(lcd::Screen::parse)
                        .context("--lcd requires gb, pocket, gbc, gba or lcd")?,
                );
            }
            "--resample" => {
                picture.resample.method = args
                    .next()
                    .as_deref()
                    .and_then(resample::Method::parse)
                    .context(
                        "--resample requires nearest, bilinear, bicubic, lanczos, xbrz, scalefx or fsr",
                    )?;
            }
            "--fxaa" => picture.resample.fxaa = true,
            "--fill-bars" => picture.ambient = true,
            "--vrr" => picture.as_they_arrive = true,
            "--audio-night" => audio_night = true,
            "--aspect-4-3" => picture.aspect = picture::Aspect::R4x3,
            "--sharpen" => {
                let amount: i32 = args
                    .next()
                    .context("--sharpen requires a percentage")?
                    .parse()?;
                ensure!(
                    filter::Sharpen::RANGE.contains(&amount),
                    "--sharpen must be between 0 and 100"
                );
                sharpen = Some(amount);
            }
            "--crt-signal" => {
                crt.signal = args
                    .next()
                    .as_deref()
                    .and_then(crt::Signal::parse)
                    .context("--crt-signal requires rgb, s-video or composite")?;
            }
            "--preview-p010" => preview_p010 = true,
            "--sdr-surface-10bit" => sdr_surface_10bit = true,
            "--hlg-to-pq" => hlg_to_pq = true,
            "--tone-map" => tone_map = true,
            "--capture-hdr" => {
                ensure!(
                    matches!(source, Source::Device(..)),
                    "--capture-hdr requires --capture"
                );
                capture_hdr = Some(match args.next().as_deref() {
                    Some("pq") => HdrTransfer::Pq,
                    Some("hlg") => HdrTransfer::Hlg,
                    _ => bail!("--capture-hdr requires pq or hlg"),
                });
            }
            "--audio-input" => {
                audio_in = Some(audio::Endpoint::parse(
                    &args.next().context("missing audio input")?,
                )?)
            }
            "--audio-output" => {
                audio_out = Some(audio::Endpoint::parse(
                    &args.next().context("missing audio output")?,
                )?)
            }
            "--audio-alternate" => {
                audio_alt = Some(audio::Endpoint::parse(
                    &args.next().context("missing alternate audio output")?,
                )?)
            }
            "--audio-muted" => audio_muted = true,
            "--audio-volume" => {
                let percent: u8 = args
                    .next()
                    .context("missing audio volume percentage")?
                    .parse()?;
                ensure!(percent <= 100, "audio volume must be between 0 and 100");
                audio_volume = Some(percent);
            }
            "--audio-exercise" => audio_exercise = true,
            "--audio-bypass" => audio_bypass = true,
            "--audio-delay-ms" => {
                let ms = args
                    .next()
                    .context("missing audio delay in milliseconds")?
                    .parse()?;
                ensure!(
                    ms <= audio::MAX_DELAY_MS,
                    "audio delay must be at most {} ms",
                    audio::MAX_DELAY_MS
                );
                audio_delay = Some(ms);
            }
            "--report" => report = Some(args.next().context("missing report filename")?.into()),
            other => bail!("unknown option: {other}"),
        }
    }
    let audio_enabled = audio_in.is_some() || audio_out.is_some();
    // With `--tone-map` an HDR pattern is shown on an SDR surface, as an
    // HDR mode of a capture device is without `--capture-hdr`.
    let hdr = match source {
        Source::SyntheticHdr(transfer) => Some(transfer),
        _ => capture_hdr,
    }
    .filter(|_| !tone_map);
    ensure!(
        !hlg_to_pq || hdr == Some(HdrTransfer::Hlg),
        "--hlg-to-pq requires an HLG source"
    );
    ensure!(
        hdr.is_none() || !(sdr_surface_10bit || preview_p010),
        "HDR requires an HDR surface and its own input mode"
    );
    let display_output = match hdr {
        Some(HdrTransfer::Hlg) if hlg_to_pq => DisplayOutput::HlgAsPq,
        Some(transfer) => DisplayOutput::Hdr(transfer),
        None if sdr_surface_10bit => DisplayOutput::Sdr10,
        None => DisplayOutput::Sdr8,
    };
    ensure!(
        audio_enabled
            || !(audio_muted
                || audio_volume.is_some()
                || audio_exercise
                || audio_alt.is_some()
                || audio_bypass
                || audio_delay.is_some()),
        "select --audio-input or --audio-output to configure audio"
    );
    let audio = audio_enabled.then(|| audio::Options {
        input: audio_in.unwrap_or_default(),
        output: audio_out.unwrap_or_default(),
        alternate: audio_alt,
        mix: audio::Mix {
            volume: audio_volume.unwrap_or(100),
            muted: audio_muted,
            night: audio_night,
            ..audio::Mix::default()
        },
        exercise: audio_exercise,
        bypass: audio_bypass,
        delay_ms: audio_delay.unwrap_or_default(),
        fallback_output: false,
    });
    ensure!(
        u8::from(sharpen.is_some())
            + u8::from(crt.enabled())
            + u8::from(lcd.is_some())
            + u8::from(art.is_some())
            <= 1,
        "--sharpen, --crt, --lcd and --art are different filters; choose one (--lut goes with any of them)"
    );
    let mut filters = match (sharpen, lcd) {
        _ if let Some(style) = art => filter::Filters {
            kind: filter::Kind::Art,
            art: art::Art::for_style(style),
            ..filter::Filters::default()
        },
        (Some(amount), _) => filter::Filters {
            kind: filter::Kind::Sharpen,
            sharpen: filter::Sharpen { amount },
            ..filter::Filters::default()
        },
        (None, Some(screen)) => filter::Filters {
            kind: filter::Kind::Lcd,
            lcd: lcd::Lcd::for_screen(screen),
            ..filter::Filters::default()
        },
        (None, None) => filter::Filters::from_crt(crt, false),
    };
    if let Some(grade) = lut {
        filters.lut = true;
        filters.lut_last = lut_last;
        filters.grade = grade;
    }
    Ok(Command::Preview {
        source,
        preview_p010,
        display_output,
        duration,
        report,
        preview_menu_enabled: preview_menu_enabled && hdr.is_none(),
        filters: Box::new(filters),
        picture,
        audio,
        record: Box::new(record),
    })
}

/// A short notice over the preview.
struct Toast {
    title: String,
    detail: Option<String>,
    ok: bool,
    until: Instant,
}

/// The window the mini player came from.
struct MiniRestore {
    position: Option<PhysicalPosition<i32>>,
    size: PhysicalSize<u32>,
    maximized: bool,
    fullscreen: bool,
}

/// Brings the window back from the mini player: where it was, or just out
/// of the corner when it goes fullscreen.
fn restore_from_mini(presenter: &mut present::Presenter, restore: Option<MiniRestore>) {
    let window = &presenter.window;
    presenter.mini = false;
    window.set_window_level(WindowLevel::Normal);
    if let Some(restore) = restore {
        let _ = window.request_inner_size(restore.size);
        if let Some(position) = restore.position {
            window.set_outer_position(position);
        }
        window.set_maximized(restore.maximized);
        if restore.fullscreen {
            window.set_fullscreen(Some(Fullscreen::Borderless(None)));
        }
    }
    presenter.resize_pending = true;
}

struct App {
    language: i18n::Language,
    language_path: Option<PathBuf>,
    /// Ctrl, Shift and Alt as the window last reported them.
    modifiers: winit::keyboard::ModifiersState,
    /// Tells a modifier pressed and released alone from one used in a combination.
    tap: keys::ModifierTap,
    theme_path: Option<PathBuf>,
    /// The pause menu's tool windows, and the copy last written to disk.
    layout: layout::Layout,
    saved_layout: layout::Layout,
    /// Layout changes are written a moment later, so dragging a window does
    /// not write on every frame.
    layout_save_at: Option<Instant>,
    source: Source,
    preview_p010: bool,
    display_output: DisplayOutput,
    setup: Option<setup::Setup>,
    cached_catalog: Option<setup::Catalog>,
    setup_auto: bool,
    catalog_request: u64,
    /// Where the profile library is saved, and the library itself while
    /// the home screen is closed; the home screen holds it while it shows.
    profiles_path: Option<PathBuf>,
    profiles: profiles::Store,
    /// The library as last written, and when to write changes.
    saved_profiles: profiles::Store,
    profiles_save_at: Option<Instant>,
    /// Whether an import or export dialog is open.
    file_dialog_open: bool,
    /// The profile of the running preview, with the changes made in it.
    active_profile: Option<setup::Profile>,
    profile_status: Option<String>,
    proxy: EventLoopProxy<Event>,
    /// Instant replay and recording.
    recorder: record::Recorder,
    mailbox: Arc<ArrayQueue<Frame>>,
    metrics: Arc<Metrics>,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
    video_generation: u64,
    pending_video: Option<setup::Profile>,
    video_retry_at: Option<Instant>,
    video_recovering: bool,
    video_reconnect_attempts: u64,
    video_reconnects: u64,
    requested_audio: Option<audio::Options>,
    audio: Option<audio::Monitor>,
    audio_stop: Arc<AtomicBool>,
    audio_revision: u64,
    retiring_audio: Option<audio::Monitor>,
    /// What the running monitor was started with, to restart it with a new
    /// delay.
    audio_options: Option<audio::Options>,
    audio_delay_ms: u32,
    /// A changed delay applies a moment after the slider stops, since the
    /// monitor restarts to apply it.
    audio_delay_at: Option<Instant>,
    /// Keeps the display on while a preview is showing.
    awake: awake::KeepAwake,
    /// Reports connected and removed capture devices.
    _hotplug: Option<hotplug::Watch>,
    /// The shortcuts registered with Windows while the window has no focus.
    hotkeys: hotkeys::Hotkeys,
    /// Whether PlayPort's window has the keyboard focus.
    focused: bool,
    /// When to list devices again after one was connected or removed.
    devices_changed_at: Option<Instant>,
    previous_audio_reports: std::collections::VecDeque<String>,
    audio_status: String,
    audio_video_marks: std::collections::VecDeque<String>,
    presenter: Option<Presenter>,
    mode: Option<Mode>,
    source_name: Option<String>,
    requested: Option<String>,
    first_sample: Option<FrameObservation>,
    video_signal: signal::State,
    video_signal_marks: std::collections::VecDeque<(Duration, signal::State)>,
    next_diagnostics: Option<Instant>,
    opened: Instant,
    started: Option<Instant>,
    finished: Option<Instant>,
    duration: Option<Duration>,
    failure: Option<String>,
    scaling: Scaling,
    filters: filter::Filters,
    picture: picture::Picture,
    /// Saves the next frame as a PNG.
    screenshot_requested: bool,
    /// The original picture shows while its shortcut is held.
    showing_original: bool,
    /// The Filters window asked for a `.cube` file.
    lut_import: bool,
    /// A replay or recording action from the pause overlay.
    record_request: Option<record::Request>,
    toast: Option<Toast>,
    fullscreen: bool,
    /// The window to bring back from the mini player, while it is one.
    mini: Option<MiniRestore>,
    preview_menu_enabled: bool,
    menu_open: bool,
    /// The pause menu's Gallery window.
    gallery: gallery::Gallery,
    pointer: preview_pointer::Pointer,
    ui_dirty: bool,
    occluded_since: Option<Instant>,
    occluded_total: Duration,
}

impl App {
    fn fail(&mut self, event_loop: &ActiveEventLoop, error: impl ToString) {
        let error = error.to_string();
        diagnostics::event("application", format_args!("Error: {error}"));
        self.failure = Some(error);
        event_loop.exit();
    }

    /// Draws a waiting frame from the event that announced it or freed the
    /// GPU. The window's menu runs a loop of its own that delivers these
    /// events but never reaches `about_to_wait`, so a redraw asked for
    /// there would leave the picture frozen until the menu closed.
    fn present_frame(&mut self, event_loop: &ActiveEventLoop) {
        let Some(presenter) = &mut self.presenter else {
            return;
        };
        if self.setup.is_some() || self.occluded_since.is_some() || self.mailbox.is_empty() {
            return;
        }
        // Only a poll tells that the GPU finished the frame before.
        let result = if presenter.in_flight {
            presenter.poll()
        } else {
            self.redraw()
        };
        if let Err(error) = result {
            self.fail(event_loop, format!("{error:#}"));
        }
    }

    fn update_mix(&mut self, mix: audio::Mix) {
        if let Some(audio) = &self.audio {
            audio.set_mix(mix);
            self.remember(|profile| profile.mix = mix);
            self.ui_dirty = true;
        }
    }

    /// The profile library, wherever it is now.
    fn profiles_mut(&mut self) -> &mut profiles::Store {
        match &mut self.setup {
            Some(setup) => &mut setup.store,
            None => &mut self.profiles,
        }
    }

    fn profiles(&self) -> &profiles::Store {
        match &self.setup {
            Some(setup) => &setup.store,
            None => &self.profiles,
        }
    }

    /// Applies a change made in the running preview to its profile, both
    /// the running copy and the library's, and saves it shortly. Only the
    /// changed setting is written, so edits made on the home screen to the
    /// rest of the profile stay.
    fn remember(&mut self, change: impl Fn(&mut setup::Profile)) {
        let Some(profile) = &mut self.active_profile else {
            return;
        };
        change(profile);
        let id = profile.id;
        if let Some(saved) = self.profiles_mut().get_mut(id) {
            change(saved);
        }
        self.schedule_profiles_save();
    }

    fn schedule_profiles_save(&mut self) {
        if self.profiles_path.is_some() && self.profiles_save_at.is_none() {
            self.profiles_save_at = Some(Instant::now() + Duration::from_secs(1));
        }
    }

    /// Writes the library if it changed since it was last written.
    fn save_profiles(&mut self) {
        self.profiles_save_at = None;
        let Some(path) = self.profiles_path.clone() else {
            return;
        };
        if *self.profiles() == self.saved_profiles {
            return;
        }
        let store = self.profiles().clone();
        match store.save(&path) {
            Ok(()) => self.profile_status = None,
            Err(error) => {
                let message = format!("Profiles were not saved · {error:#}");
                diagnostics::event("setup", format_args!("{message}"));
                eprintln!("{message}");
                self.profile_status = Some(message);
            }
        }
        // Not retried until the library changes again.
        self.saved_profiles = store;
    }

    /// Shows the open or save dialog for a profile import or export, on its
    /// own thread so the preview keeps drawing.
    fn ask_for_file(&mut self, request: profiles::FileRequest) {
        let Some(owner) = self
            .presenter
            .as_ref()
            .and_then(|presenter| splash::hwnd(&presenter.window))
        else {
            return;
        };
        if std::mem::replace(&mut self.file_dialog_open, true) {
            return;
        }
        let lang = self.language;
        let (save, title, name) = match request {
            profiles::FileRequest::Import => (
                false,
                lang.text("Import profiles", "Importar perfis"),
                String::new(),
            ),
            profiles::FileRequest::Export(id) => (
                true,
                lang.text("Export profile", "Exportar perfil"),
                self.profiles()
                    .get(id)
                    .map(|profile| profiles::export_name(profile, lang))
                    .unwrap_or_default(),
            ),
        };
        let owner = owner.0 as isize;
        let proxy = self.proxy.clone();
        let spawned = thread::Builder::new()
            .name("profile file dialog".into())
            .spawn(move || {
                let picked =
                    profiles::choose_file(owner, save, title, &name, profiles::FileKind::PROFILE)
                        .map_err(|error| format!("{error:#}"));
                let _ = proxy.send_event(Event::ProfileFile(request, picked));
            });
        if spawned.is_err() {
            self.file_dialog_open = false;
        }
    }

    /// Shows the open dialog for a `.cube` file, on its own thread so the
    /// preview keeps drawing, and reads the file there to check it.
    fn ask_for_lut(&mut self) {
        let Some(owner) = self
            .presenter
            .as_ref()
            .and_then(|presenter| splash::hwnd(&presenter.window))
        else {
            return;
        };
        if std::mem::replace(&mut self.file_dialog_open, true) {
            return;
        }
        let title = self.language.text("Import a 3D LUT", "Importar uma LUT 3D");
        let owner = owner.0 as isize;
        let proxy = self.proxy.clone();
        let spawned = thread::Builder::new()
            .name("LUT file dialog".into())
            .spawn(move || {
                let picked =
                    profiles::choose_file(owner, false, title, "", profiles::FileKind::CUBE)
                        .and_then(|picked| {
                            if let Some(path) = &picked {
                                grade::Lut::load(path)?;
                            }
                            Ok(picked)
                        })
                        .map_err(|error| format!("{error:#}"));
                let _ = proxy.send_event(Event::LutFile(picked));
            });
        if spawned.is_err() {
            self.file_dialog_open = false;
        }
    }

    /// Shows the folder dialog for one kind of file, on its own thread.
    fn ask_for_folder(&mut self, kind: record::Folder) {
        let Some(owner) = self
            .presenter
            .as_ref()
            .and_then(|presenter| splash::hwnd(&presenter.window))
        else {
            return;
        };
        if std::mem::replace(&mut self.file_dialog_open, true) {
            return;
        }
        let title = match kind {
            record::Folder::Replay => self
                .language
                .text("Folder for replays", "Pasta para os replays"),
            record::Folder::Recording => self
                .language
                .text("Folder for recordings", "Pasta para as gravações"),
            record::Folder::Screenshot => self
                .language
                .text("Folder for screenshots", "Pasta para os prints"),
        };
        let owner = owner.0 as isize;
        let proxy = self.proxy.clone();
        let spawned = thread::Builder::new()
            .name("folder dialog".into())
            .spawn(move || {
                let picked =
                    record::page::choose_folder(owner, title).map_err(|error| format!("{error:#}"));
                let _ = proxy.send_event(Event::RecordFolder(kind, picked));
            });
        if spawned.is_err() {
            self.file_dialog_open = false;
        }
    }

    /// Shows a notice over the preview for a few seconds.
    fn notify(&mut self, title: &str, detail: Option<String>, ok: bool) {
        self.toast = Some(Toast {
            title: title.to_owned(),
            detail,
            ok,
            until: Instant::now()
                + if ok {
                    Duration::from_millis(2500)
                } else {
                    Duration::from_secs(4)
                },
        });
        self.ui_dirty = true;
    }

    /// Shows the original picture, or the filtered one again, from a held
    /// shortcut.
    fn show_original(&mut self, shown: bool) {
        if self.showing_original == shown {
            return;
        }
        self.showing_original = shown;
        self.ui_dirty = true;
        if let Some(presenter) = &self.presenter {
            presenter.window.request_redraw();
        }
    }

    /// Registers the global shortcuts while another window has the focus and
    /// a preview runs, and releases them otherwise.
    fn sync_hotkeys(&mut self) {
        // A window opened behind another never hears that it lost the focus.
        if let Some(presenter) = &self.presenter {
            self.focused = presenter.window.has_focus();
        }
        let wanted = if !self.focused && self.setup.is_none() && self.preview_menu_enabled {
            keys::current().global_bindings()
        } else {
            Vec::new()
        };
        self.hotkeys.set(wanted);
    }

    /// Shrinks the preview into the mini player, a small window above the
    /// others in a corner of the screen, or brings back the window it was.
    fn toggle_mini(&mut self) {
        let Some(presenter) = &mut self.presenter else {
            return;
        };
        if self.setup.is_some() {
            return;
        }
        if let Some(restore) = self.mini.take() {
            self.fullscreen = restore.fullscreen;
            restore_from_mini(presenter, Some(restore));
            self.ui_dirty = true;
            return;
        }
        let window = &presenter.window;
        self.mini = Some(MiniRestore {
            position: window.outer_position().ok(),
            size: window.inner_size(),
            maximized: window.is_maximized(),
            fullscreen: self.fullscreen,
        });
        self.menu_open = false;
        self.fullscreen = false;
        window.set_fullscreen(None);
        window.set_maximized(false);
        presenter.mini = true;
        let scale = window.scale_factor();
        // A quarter of the screen's width, in the picture's shape.
        let shape = self
            .mode
            .as_ref()
            .map_or([16.0, 9.0], |mode| self.picture.shape(mode));
        let monitor = window.current_monitor();
        let screen = monitor
            .as_ref()
            .map_or(PhysicalSize::new(1920, 1080), MonitorHandle::size);
        let width = (f64::from(screen.width) / 4.0).clamp(320.0 * scale, 960.0 * scale);
        let height = width * f64::from(shape[1]) / f64::from(shape[0].max(1.0));
        let size = PhysicalSize::new(width.round() as u32, height.round() as u32);
        let _ = window.request_inner_size(size);
        window.set_window_level(WindowLevel::AlwaysOnTop);
        // Bottom right, above the taskbar.
        if let Some(monitor) = monitor {
            let origin = monitor.position();
            let margin = (24.0 * scale) as i32;
            let taskbar = (56.0 * scale) as i32;
            window.set_outer_position(PhysicalPosition::new(
                origin.x + screen.width as i32 - size.width as i32 - margin,
                origin.y + screen.height as i32 - size.height as i32 - margin - taskbar,
            ));
        }
        presenter.resize_pending = true;
        self.ui_dirty = true;
    }

    /// Runs the action of a keyboard or mouse shortcut, or starts one that
    /// lasts while it is held.
    fn run_shortcut(&mut self, action: keys::Action) {
        match action {
            keys::Action::MiniPlayer => self.toggle_mini(),
            keys::Action::ShowOriginal => self.show_original(true),
            keys::Action::Mute => {
                if let Some(audio) = &self.audio {
                    let mut mix = audio.mix();
                    mix.muted = !mix.muted;
                    self.update_mix(mix);
                }
            }
            keys::Action::Screenshot => {
                self.screenshot_requested = true;
                if let Some(presenter) = &self.presenter {
                    presenter.window.request_redraw();
                }
            }
            keys::Action::SaveReplay if self.setup.is_none() => {
                self.run_record_request(record::Request::SaveReplay);
            }
            keys::Action::SaveShortReplay if self.setup.is_none() => {
                self.run_record_request(record::Request::SaveShortReplay);
            }
            keys::Action::ToggleRecording if self.setup.is_none() => {
                self.run_record_request(record::Request::ToggleRecording);
            }
            keys::Action::SwitchOutput => {
                if let Some(audio) = &self.audio {
                    audio.switch_output();
                }
            }
            keys::Action::SaveReplay
            | keys::Action::SaveShortReplay
            | keys::Action::ToggleRecording => {}
        }
    }

    /// Says why a replay or recording could not start.
    /// Saves the replay or starts or stops recording, from a key or the
    /// pause overlay.
    fn run_record_request(&mut self, request: record::Request) {
        match request {
            record::Request::SaveReplay | record::Request::SaveShortReplay => {
                let short = request == record::Request::SaveShortReplay;
                if let Err(refusal) = self.recorder.save_replay(short) {
                    self.refuse(refusal);
                }
            }
            record::Request::ToggleRecording => {
                match self.recorder.toggle_recording() {
                    Ok(true) => {
                        let lang = self.language;
                        self.notify(
                            lang.text("Recording started", "Gravação iniciada"),
                            Some(
                                match (keys::shortcut(keys::Action::ToggleRecording), lang) {
                                    (Some(key), i18n::Language::English) => {
                                        format!("{key} stops it")
                                    }
                                    (Some(key), i18n::Language::Portuguese) => {
                                        format!("{key} para parar")
                                    }
                                    (None, _) => lang
                                        .text(
                                            "Stop it from the pause menu",
                                            "Pare pelo menu de pausa",
                                        )
                                        .to_owned(),
                                },
                            ),
                            true,
                        );
                    }
                    Ok(false) => {}
                    Err(refusal) => self.refuse(refusal),
                }
                self.ui_dirty = true;
            }
        }
    }

    fn refuse(&mut self, refusal: record::Refusal) {
        let lang = self.language;
        let (title, detail) = match refusal {
            record::Refusal::ReplayOff => (
                lang.text(
                    "Instant replay is off",
                    "O replay instantâneo está desligado",
                ),
                lang.text(
                    "Turn it on in Recording on the home screen",
                    "Ligue em Gravação na tela inicial",
                ),
            ),
            record::Refusal::NoPicture => (
                lang.text("No picture to record", "Sem imagem para gravar"),
                lang.text(
                    "Recording starts once the preview shows video",
                    "A gravação começa quando a prévia mostra vídeo",
                ),
            ),
            record::Refusal::Hdr => (
                lang.text(
                    "HDR on an HDR surface can't be recorded",
                    "HDR em uma superfície HDR não pode ser gravado",
                ),
                lang.text(
                    "Open it without --capture-hdr to record it tone mapped",
                    "Abra sem --capture-hdr para gravar com tone mapping",
                ),
            ),
            record::Refusal::NotReady => (
                lang.text(
                    "The replay isn't ready yet",
                    "O replay ainda não está pronto",
                ),
                lang.text("Try again in a moment", "Tente de novo em instantes"),
            ),
        };
        self.notify(title, Some(detail.to_owned()), false);
    }

    /// Shows what happened to a replay or recording.
    fn record_notice(&mut self, notice: record::Notice) {
        let lang = self.language;
        let (saved, title_ok, title_failed) = match notice {
            record::Notice::ReplaySaved(saved) => (
                saved,
                lang.text("Replay saved", "Replay salvo"),
                lang.text(
                    "Couldn't save the replay",
                    "Não foi possível salvar o replay",
                ),
            ),
            record::Notice::RecordingSaved(saved) => (
                saved,
                lang.text("Recording saved", "Gravação salva"),
                lang.text(
                    "Couldn't save the recording",
                    "Não foi possível salvar a gravação",
                ),
            ),
            record::Notice::Problem(problem) => {
                diagnostics::event("record", format_args!("{problem}"));
                eprintln!("Recording: {problem}");
                let title = lang.text("Replay and recording stopped", "Replay e gravação pararam");
                self.notify(title, Some(problem), false);
                return;
            }
        };
        match saved {
            Ok(path) => {
                diagnostics::event("record", format_args!("Saved {}", path.display()));
                self.notify(title_ok, Some(display_path(&path)), true);
            }
            Err(error) => {
                eprintln!("{title_failed}: {error}");
                self.notify(title_failed, Some(error), false);
            }
        }
    }

    /// Turns on the color LUT with the `.cube` file the dialog
    /// returned, or says why it could not be used.
    fn finish_lut(&mut self, picked: Result<Option<PathBuf>, String>) {
        self.file_dialog_open = false;
        let lang = self.language;
        self.toast = Some(match picked {
            Ok(None) => return,
            Ok(Some(path)) => {
                diagnostics::event("filters", format_args!("Imported LUT {}", path.display()));
                // A file imported again may have changed.
                grade::forget();
                let name = path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned());
                self.filters.lut = true;
                self.filters.grade.preset = grade::Preset::File;
                self.filters.grade.file = Some(path);
                let filters = self.filters.clone();
                self.remember(|profile| profile.filters = filters.clone());
                Toast {
                    title: lang.text("LUT imported", "LUT importada").to_owned(),
                    detail: name,
                    ok: true,
                    until: Instant::now() + Duration::from_millis(2500),
                }
            }
            Err(error) => {
                eprintln!("LUT import failed: {error}");
                Toast {
                    title: lang
                        .text("Couldn't import the LUT", "Não foi possível importar a LUT")
                        .to_owned(),
                    detail: Some(error),
                    ok: false,
                    until: Instant::now() + Duration::from_secs(4),
                }
            }
        });
        self.ui_dirty = true;
    }

    /// Imports or exports the profile file the dialog returned.
    fn finish_file(
        &mut self,
        request: profiles::FileRequest,
        picked: Result<Option<PathBuf>, String>,
    ) {
        self.file_dialog_open = false;
        let notice = match (request, picked) {
            (_, Ok(None)) => return,
            (profiles::FileRequest::Import, Err(error)) => profiles::Notice::ImportFailed(error),
            (profiles::FileRequest::Export(_), Err(error)) => profiles::Notice::ExportFailed(error),
            (profiles::FileRequest::Import, Ok(Some(path))) => {
                let imported = std::fs::read(&path)
                    .map_err(anyhow::Error::from)
                    .and_then(|bytes| self.profiles_mut().import(&bytes));
                match imported {
                    Ok(ids) => {
                        if let (Some(setup), Some(&first)) = (&mut self.setup, ids.first()) {
                            setup.focus(first);
                        }
                        self.schedule_profiles_save();
                        profiles::Notice::Imported(ids.len())
                    }
                    Err(error) => profiles::Notice::ImportFailed(format!("{error:#}")),
                }
            }
            (profiles::FileRequest::Export(id), Ok(Some(path))) => {
                match self.profiles().export(id, &path) {
                    Ok(()) => profiles::Notice::Exported(display_path(&path)),
                    Err(error) => profiles::Notice::ExportFailed(format!("{error:#}")),
                }
            }
        };
        diagnostics::event("setup", format_args!("Profile file: {notice:?}"));
        if let Some(setup) = &mut self.setup {
            setup.profiles.notice = Some(notice);
        }
        self.ui_dirty = true;
    }

    /// Opens the window where a launched profile asks: fullscreen or not,
    /// on its preferred monitor when that is connected.
    fn place_window(&mut self, profile: &setup::Profile) {
        let Some(presenter) = &self.presenter else {
            return;
        };
        let window = &presenter.window;
        let monitor = profile
            .monitor
            .as_ref()
            .and_then(|wanted| profiles::find_monitor(window.available_monitors(), wanted));
        if profile.fullscreen {
            let monitor = monitor.or_else(|| window.current_monitor());
            window.set_fullscreen(Some(Fullscreen::Borderless(monitor)));
        } else {
            if self.fullscreen {
                window.set_fullscreen(None);
            }
            if let Some(monitor) = monitor {
                profiles::move_to(window, &monitor);
            }
        }
        self.fullscreen = profile.fullscreen;
        self.ui_dirty = true;
    }

    fn save_layout(&mut self) {
        self.layout_save_at = None;
        if self.layout == self.saved_layout {
            return;
        }
        if let Err(error) = self.layout.save() {
            eprintln!("Could not save the window layout: {error:#}");
        }
        // Not retried until the layout changes again.
        self.saved_layout = self.layout.clone();
    }

    fn preview_status(&self) -> String {
        let mut status = match (&self.mode, &self.source_name) {
            (Some(mode), Some(name)) => format!("{name}\n{mode}"),
            _ if self.video_recovering => "Waiting for the video input to reconnect…".into(),
            _ => "Opening the video input…".into(),
        };
        if self.mode.is_some() && self.video_signal != signal::State::Live {
            status.push_str(" · ");
            status.push_str(self.video_signal.label());
            if self.video_signal == signal::State::NoValidFrame
                && let Some(reason) = self.metrics.first_invalid_reason.get()
            {
                status.push_str(" · ");
                status.push_str(reason);
            }
        }
        if self
            .mode
            .as_ref()
            .is_some_and(|mode| mode.packing == Packing::P010)
        {
            status.push_str(if matches!(self.display_output, DisplayOutput::Sdr10) {
                " · 10-bit sRGB surface"
            } else {
                " · 8-bit SDR output"
            });
        }
        if !self.audio_status.is_empty() {
            status.push('\n');
            status.push_str(&self.audio_status);
        }
        if let Some(message) = &self.profile_status {
            status.push('\n');
            status.push_str(message);
        }
        status
    }

    fn redraw(&mut self) -> Result<()> {
        self.sync_hotkeys();
        if let Some(setup) = &mut self.setup {
            let page = &mut setup.recording;
            page.settings.clone_from(&self.recorder.settings);
            page.encoder = self.recorder.encoder();
            page.held = self.recorder.replay_held();
            page.recording = self.recorder.recording().is_some();
        }
        let recording = self.recorder.recording().map(|started| started.elapsed());
        let mut choose_folder = None;
        let previous_language = self.language;
        let previous_theme = theme::current();
        let previous_keys = keys::current();
        let was_capturing = keys::capturing();
        let was_logging = diagnostics::enabled();
        let Some(presenter) = &mut self.presenter else {
            return Ok(());
        };
        let was_fullscreen = self.fullscreen;
        let was_menu_open = self.menu_open;
        let previous_filters = self.filters.clone();
        let previous_picture = self.picture;
        let previous_scaling = self.scaling;
        let previous_mix = self.audio.as_ref().map(audio::Monitor::mix);
        let mut mix = previous_mix;
        let previous_delay = self.audio.as_ref().map(|_| self.audio_delay_ms);
        let mut audio_delay = previous_delay;
        let mut go_home = false;
        let mut mini_request = false;
        let gallery_folders =
            record::Folder::ALL.map(|kind| self.recorder.settings.chosen(kind).clone());
        let gallery_output = self
            .active_profile
            .as_ref()
            .and_then(|profile| profile.audio_output.as_deref())
            .and_then(|output| audio::Endpoint::parse(output).ok())
            .unwrap_or_default();
        self.ui_dirty = false;
        let frame = presenter.draw(
            self.mode.as_ref(),
            self.video_generation,
            &self.mailbox,
            &self.metrics,
            Controls {
                language: &mut self.language,
                session: setup::SessionInfo {
                    source: self.source_name.as_deref(),
                    signal: self.video_signal,
                    recovering: self.video_recovering,
                    invalid_reason: self.metrics.first_invalid_reason.get().map(String::as_str),
                    ten_bit_output: matches!(self.display_output, DisplayOutput::Sdr10),
                    audio_status: &self.audio_status,
                    profile_status: self.profile_status.as_deref(),
                    alternate_audio: self
                        .audio
                        .as_ref()
                        .is_some_and(audio::Monitor::has_alternate),
                },
                scaling: &mut self.scaling,
                filters: &mut self.filters,
                picture: &mut self.picture,
                layout: &mut self.layout,
                fullscreen: &mut self.fullscreen,
                menu_open: &mut self.menu_open,
                show_picture: !matches!(
                    self.video_signal,
                    signal::State::NoSignal | signal::State::NoValidFrame
                ),
                setup: self.setup.as_mut(),
                mix: mix.as_mut(),
                audio_peaks: self.audio.as_ref().map(audio::Monitor::take_peaks),
                audio_delay: audio_delay.as_mut(),
                go_home: &mut go_home,
                screenshot: &mut self.screenshot_requested,
                lut_import: &mut self.lut_import,
                toast: self
                    .toast
                    .as_ref()
                    .map(|toast| (toast.title.as_str(), toast.detail.as_deref(), toast.ok)),
                overlay_enabled: self.preview_menu_enabled,
                session_time: self.opened.elapsed(),
                recording,
                record_request: &mut self.record_request,
                record_picture: self.recorder.rendered_tap(),
                mini_request: &mut mini_request,
                original: self.showing_original,
                gallery: &mut self.gallery,
                gallery_folders,
                gallery_output,
            },
        )?;
        if let Some(setup) = &mut self.setup {
            if setup.recording.settings != self.recorder.settings {
                self.recorder.settings.clone_from(&setup.recording.settings);
                self.ui_dirty = true;
            }
            choose_folder = std::mem::take(&mut setup.recording.choose_folder);
        }
        if was_menu_open != self.menu_open {
            self.pointer.reset(Instant::now());
            self.ui_dirty = true;
        }
        // The Gallery window plays only while it shows: in the open menu,
        // or pinned over the preview, where it is not fullscreen.
        if !self.menu_open || self.setup.is_some() {
            let pinned = self
                .layout
                .windows
                .get("gallery")
                .is_some_and(|window| window.open && window.pinned);
            let mut cx = gallery::Context {
                folders: Default::default(),
                output: Default::default(),
                lang: self.language,
                window_fullscreen: self.fullscreen,
                toggle_window: false,
            };
            if pinned && self.setup.is_none() {
                self.gallery.exit_fullscreen(&mut cx);
            } else {
                self.gallery.leave(&mut cx);
            }
            if cx.toggle_window {
                self.fullscreen = !self.fullscreen;
            }
        }
        if was_fullscreen != self.fullscreen {
            // Fullscreen leaves the mini player first.
            if self.fullscreen && presenter.mini {
                self.mini = None;
                restore_from_mini(presenter, None);
            }
            presenter
                .window
                .set_fullscreen(self.fullscreen.then_some(Fullscreen::Borderless(None)));
        }
        if was_logging != diagnostics::enabled() {
            self.next_diagnostics = None;
            if diagnostics::enabled() {
                diagnostics::event("renderer", format_args!("{}", presenter.description));
                diagnostics::event("application", format_args!("{}", self.preview_status()));
                if self.started.is_some() {
                    self.log_video_progress("Logging enabled");
                    self.next_diagnostics = Some(Instant::now() + Duration::from_secs(5));
                }
            }
        }
        if self.layout_save_at.is_none() && self.layout != self.saved_layout {
            self.layout_save_at = Some(Instant::now() + Duration::from_secs(1));
        }
        // `keys::set` saves the shortcuts; a change only needs a redraw.
        if keys::current() != previous_keys {
            self.ui_dirty = true;
        }
        if keys::capturing() != was_capturing {
            self.ui_dirty = true;
        }
        if theme::current() != previous_theme {
            if let Some(path) = &self.theme_path
                && let Err(error) = setup::save_json(path, &theme::current())
            {
                eprintln!("Could not save the theme: {error:#}");
            }
            self.ui_dirty = true;
        }
        if self.language != previous_language {
            if let Some(path) = &self.language_path
                && let Err(error) = setup::save_json(path, &self.language)
            {
                eprintln!("Could not save the interface language: {error:#}");
            }
            self.update_title();
            self.ui_dirty = true;
        }
        if let Some(mix) = mix
            && Some(mix) != previous_mix
        {
            self.update_mix(mix);
        }
        if let Some(delay) = audio_delay
            && Some(delay) != previous_delay
        {
            self.audio_delay_ms = delay;
            self.audio_delay_at = Some(Instant::now() + Duration::from_millis(500));
            self.remember(|profile| profile.audio_delay_ms = delay);
        }
        if std::mem::take(&mut self.lut_import) {
            self.ask_for_lut();
        }
        if let Some(kind) = choose_folder {
            self.ask_for_folder(kind);
        }
        if let Some(request) = self.record_request.take() {
            self.run_record_request(request);
        }
        if self.filters != previous_filters {
            let filters = self.filters.clone();
            self.remember(|profile| profile.filters = filters.clone());
            self.ui_dirty = true;
        }
        if self.picture != previous_picture {
            let picture = self.picture;
            self.remember(|profile| profile.picture = picture);
            self.ui_dirty = true;
        }
        if self.scaling != previous_scaling {
            let scaling = self.scaling;
            self.remember(|profile| profile.scaling = scaling);
        }
        if let Some(frame) = frame
            && self.first_sample.is_none()
        {
            diagnostics::event(
                "renderer",
                format_args!(
                    "generation={} first submitted frame sequence={} source_pts={:?} strides={:?}",
                    self.video_generation, frame.sequence, frame.timestamp, frame.source_strides
                ),
            );
            self.first_sample = Some(frame);
            if std::mem::take(&mut self.video_recovering) {
                self.video_reconnects += 1;
                self.update_title();
            }
            self.ui_dirty = true;
            // A profile that shows a picture is the one to reopen.
            if let Some(id) = self.active_profile.as_ref().map(|profile| profile.id)
                && self.profiles().get(id).is_some()
                && self.profiles().last != Some(id)
            {
                self.profiles_mut().last = Some(id);
                self.schedule_profiles_save();
            }
        }
        if let Some(setup) = &mut self.setup
            && std::mem::take(&mut setup.refresh)
        {
            self.load_catalog()?;
        }
        if let Some(request) = self
            .setup
            .as_mut()
            .and_then(|setup| setup.file_request.take())
        {
            self.ask_for_file(request);
        }
        // Edits on the home screen save a moment after they are made.
        if self
            .setup
            .as_ref()
            .is_some_and(|setup| setup.store != self.saved_profiles)
        {
            self.schedule_profiles_save();
        }
        if mini_request {
            self.toggle_mini();
        }
        if go_home {
            self.open_setup(None, true)?;
        }
        if self.setup.as_ref().is_some_and(|setup| setup.cancel) {
            self.close_setup();
        }
        self.activate_setup()?;
        Ok(())
    }

    fn start_preview(&mut self, profile: Option<setup::Profile>) -> Result<()> {
        diagnostics::event(
            "video",
            format_args!(
                "Opening generation={} source={:?} profile_mode={:?} reconnect={}",
                self.video_generation,
                self.source,
                profile.as_ref().map(|profile| &profile.video_mode),
                self.video_recovering,
            ),
        );
        let context = capture::Context {
            mailbox: self.mailbox.clone(),
            metrics: self.metrics.clone(),
            proxy: self.proxy.clone(),
            stop: self.stop.clone(),
            generation: self.video_generation,
            preview_p010: self.preview_p010,
            hdr_input: self.display_output.hdr_input(),
            record: self.recorder.tap(),
        };
        let source = self.source;
        self.worker = Some(thread::Builder::new().name("video capture".into()).spawn(
            move || {
                let result = match source {
                    Source::Synthetic(packing) => capture::synthetic(packing, &context, None),
                    Source::SyntheticSignal => capture::synthetic(
                        Packing::Nv12,
                        &context,
                        Some(capture::SyntheticExercise::Signal),
                    ),
                    Source::SyntheticReconnect => capture::synthetic(
                        Packing::Nv12,
                        &context,
                        Some(capture::SyntheticExercise::Disconnect),
                    ),
                    Source::SyntheticHdr(transfer) => capture::synthetic_hdr(&context, transfer),
                    Source::Device(device, mode) => {
                        capture::run_native(capture::Selection::Index(device, mode), &context)
                    }
                    Source::Setup => {
                        let profile = profile.expect("setup starts with a selected profile");
                        capture::run_native(
                            capture::Selection::Profile {
                                device: &profile.video_device,
                                mode: &profile.video_mode,
                            },
                            &context,
                        )
                    }
                };
                match result {
                    Ok(()) => diagnostics::event(
                        "video",
                        format_args!("Capture worker ended generation={}", context.generation),
                    ),
                    Err(error) => {
                        diagnostics::event(
                            "video",
                            format_args!(
                                "Capture worker failed generation={}: {error:#}",
                                context.generation
                            ),
                        );
                        if !context.stop.load(Relaxed) {
                            let _ = context
                                .proxy
                                .send_event(Event::VideoFailed(context.generation, error));
                        }
                    }
                }
            },
        )?);
        Ok(())
    }

    fn load_catalog(&mut self) -> Result<()> {
        let active = if self.mode.is_some()
            && let Some(profile) = &self.active_profile
            && let Some(catalog) = self.setup.as_ref().and_then(|setup| setup.catalog.as_ref())
        {
            catalog
                .video
                .iter()
                .find(|device| device.id == profile.video_device)
                .cloned()
        } else {
            None
        };
        if let Some(setup) = &mut self.setup {
            setup.catalog = None;
        }
        self.catalog_request += 1;
        let request = self.catalog_request;
        diagnostics::event(
            "setup",
            format_args!("Scanning for devices request={request}"),
        );
        let proxy = self.proxy.clone();
        thread::Builder::new()
            .name("device catalog".into())
            .spawn(move || {
                if proxy
                    .send_event(Event::SetupCatalog(
                        request,
                        setup::Catalog::load_video(active.as_ref()),
                    ))
                    .is_ok()
                {
                    let _ =
                        proxy.send_event(Event::SetupAudio(request, setup::AudioCatalog::load()));
                }
            })?;
        Ok(())
    }

    fn activate_setup(&mut self) -> Result<()> {
        let Some((profile, p010)) = self.setup.as_mut().and_then(|setup| setup.start.take()) else {
            return Ok(());
        };
        let options = match profile.audio_options() {
            Ok(options) => options,
            Err(error) => {
                diagnostics::event(
                    "setup",
                    format_args!("Invalid audio configuration: {error:#}"),
                );
                if let Some(setup) = &mut self.setup {
                    setup.message = Some(format!("Invalid audio configuration · {error:#}"));
                }
                self.ui_dirty = true;
                return Ok(());
            }
        };
        let change_video = self.mode.is_none()
            || self
                .active_profile
                .as_ref()
                .is_none_or(|previous| !previous.same_video(&profile));
        let change_audio = self
            .active_profile
            .as_ref()
            .is_none_or(|previous| !previous.same_audio(&profile));
        // Applying edits to the running profile keeps the window where the
        // player put it, unless its own placement changed.
        let place = self.active_profile.as_ref().is_none_or(|previous| {
            previous.id != profile.id
                || previous.fullscreen != profile.fullscreen
                || previous.monitor != profile.monitor
        });
        if change_audio {
            self.stop_audio();
            self.requested_audio = options;
        } else if let Some(monitor) = &self.audio {
            monitor.set_mix(profile.mix);
        } else if let Some(options) = &mut self.requested_audio {
            options.mix = profile.mix;
        }
        if change_video {
            self.video_retry_at = None;
            self.video_recovering = false;
            if self.worker.is_some() || self.mode.is_some() {
                self.stop_video();
            }
            if !matches!(self.source, Source::Setup) {
                self.source = Source::Setup;
            }
            self.preview_p010 = p010;
            self.pending_video = Some(profile.clone());
        }
        self.filters = profile.filters.clone();
        self.picture = profile.picture;
        self.scaling = profile.scaling;
        diagnostics::event(
            "setup",
            format_args!(
                "Opening profile id={} fullscreen={} monitor={:?}",
                profile.id, profile.fullscreen, profile.monitor
            ),
        );
        self.close_setup();
        if place {
            self.place_window(&profile);
        }
        self.active_profile = Some(profile);
        self.advance_preview()?;
        Ok(())
    }

    fn open_setup(&mut self, message: Option<String>, allow_cancel: bool) -> Result<()> {
        // The home screen opens in the window the mini player came from.
        if let Some(restore) = self.mini.take()
            && let Some(presenter) = &mut self.presenter
        {
            self.fullscreen = restore.fullscreen;
            restore_from_mini(presenter, Some(restore));
        }
        diagnostics::event(
            "setup",
            format_args!("Opening device selection message={message:?}"),
        );
        let mut setup = setup::Setup::new(std::mem::take(&mut self.profiles), message);
        setup.allow_cancel = allow_cancel;
        if let Some(id) = self.active_profile.as_ref().map(|profile| profile.id) {
            setup.running = Some(id);
            setup.focus(id);
        }
        if let Some(presenter) = &self.presenter {
            setup.monitors = profiles::monitors(&presenter.window);
        }
        setup.catalog = self.cached_catalog.take();
        // Inputs may have changed while the preview ran, so a preview's home
        // screen lists them again. After the first request, an absent catalog
        // means a scan is still in flight.
        let scan = (allow_cancel && setup.catalog.is_some())
            || (setup.catalog.is_none() && self.catalog_request == 0);
        self.setup = Some(setup);
        self.update_title();
        self.menu_open = false;
        self.pointer.reset(Instant::now());
        self.ui_dirty = true;
        if scan {
            self.load_catalog()?;
        }
        Ok(())
    }

    fn close_setup(&mut self) {
        if let Some(setup) = self.setup.take() {
            self.cached_catalog = setup.catalog;
            self.profiles = setup.store;
            self.pointer.reset(Instant::now());
            self.schedule_profiles_save();
        }
        self.update_title();
        self.ui_dirty = true;
    }

    fn stop_video(&mut self) {
        if diagnostics::enabled() {
            self.log_video_progress("Stopping video");
        }
        self.stop.store(true, Relaxed);
        self.stop = Arc::default();
        self.video_generation += 1;
        self.mailbox = Arc::new(ArrayQueue::new(1));
        self.metrics = Arc::default();
        self.mode = None;
        self.source_name = None;
        self.requested = None;
        self.first_sample = None;
        self.started = None;
        self.next_diagnostics = None;
        self.video_signal = Default::default();
        self.video_signal_marks.clear();
        if let Some(presenter) = &mut self.presenter {
            presenter.clear_video();
        }
        self.update_title();
        self.ui_dirty = true;
    }

    /// Restarts the running monitor with the delay chosen in the menu,
    /// keeping its volume.
    fn restart_audio_with_delay(&mut self) {
        self.audio_delay_at = None;
        let Some(mut options) = self.audio_options.clone() else {
            return;
        };
        if options.delay_ms == self.audio_delay_ms {
            return;
        }
        options.delay_ms = self.audio_delay_ms;
        if let Some(monitor) = &self.audio {
            options.mix = monitor.mix();
        }
        diagnostics::event(
            "audio",
            format_args!("Restarting monitor with delay_ms={}", options.delay_ms),
        );
        self.stop_audio();
        self.requested_audio = Some(options);
        self.ui_dirty = true;
    }

    fn stop_audio(&mut self) {
        if self.audio.is_some() {
            diagnostics::event(
                "audio",
                format_args!("Stopping monitor revision={}", self.audio_revision),
            );
        }
        self.audio_stop.store(true, Relaxed);
        self.audio_stop = Arc::default();
        self.audio_revision += 1;
        if let Some(monitor) = self.audio.take() {
            self.retiring_audio = Some(monitor);
        }
        self.audio_status.clear();
    }

    fn advance_preview(&mut self) -> Result<()> {
        let retry_due =
            self.setup.is_none() && self.video_retry_at.is_some_and(|at| Instant::now() >= at);
        if (self.pending_video.is_some() || retry_due)
            && self.worker.as_ref().is_none_or(JoinHandle::is_finished)
        {
            if let Some(worker) = self.worker.take() {
                worker
                    .join()
                    .map_err(|_| anyhow::anyhow!("video worker panicked"))?;
            }
            let profile = if retry_due {
                self.video_retry_at = None;
                self.video_reconnect_attempts += 1;
                self.active_profile.clone()
            } else {
                self.pending_video.take()
            };
            self.start_preview(profile)?;
        }
        if self
            .retiring_audio
            .as_ref()
            .is_some_and(audio::Monitor::is_finished)
            && let Some(monitor) = self.retiring_audio.take()
        {
            if self.previous_audio_reports.len() == 8 {
                self.previous_audio_reports.pop_front();
            }
            self.previous_audio_reports.push_back(monitor.finish());
        }
        if self.retiring_audio.is_none()
            && let Some(options) = self.requested_audio.take()
        {
            if self.audio_delay_at.is_none() {
                self.audio_delay_ms = options.delay_ms;
            }
            self.audio_options = Some(options.clone());
            match audio::Monitor::start(
                options,
                self.audio_stop.clone(),
                self.proxy.clone(),
                self.audio_revision,
            ) {
                Ok(monitor) => self.audio = Some(monitor),
                Err(error) => {
                    self.audio_status = format!("Audio is unavailable · {error:#}");
                    diagnostics::event("audio", format_args!("{}", self.audio_status));
                }
            }
            self.ui_dirty = true;
        }
        Ok(())
    }

    fn window_title(&self) -> &'static str {
        let lang = self.language;
        if self.setup.is_some() {
            return lang.text(
                "PlayPort · Configure preview",
                "PlayPort · Configurar prévia",
            );
        }
        if self.video_recovering {
            return lang.text(
                "PlayPort · Waiting for video to reconnect",
                "PlayPort · Aguardando reconexão do vídeo",
            );
        }
        match self.display_output {
            DisplayOutput::HlgAsPq => lang.text("PlayPort · HLG to PQ", "PlayPort · HLG para PQ"),
            DisplayOutput::Hdr(HdrTransfer::Pq) => "PlayPort · HDR PQ",
            DisplayOutput::Hdr(HdrTransfer::Hlg) => "PlayPort · HDR HLG",
            _ => lang.text(
                "PlayPort · Video diagnostics",
                "PlayPort · Diagnóstico de vídeo",
            ),
        }
    }

    fn update_title(&self) {
        if let Some(presenter) = &self.presenter {
            let mut title = self.window_title().to_owned();
            if self.setup.is_none()
                && self.mode.is_some()
                && self.video_signal != signal::State::Live
            {
                title.push_str(&format!(
                    " · {}",
                    self.language.status(self.video_signal.label())
                ));
            }
            presenter.window.set_title(&title);
        }
    }

    fn log_video_progress(&self, event: &str) {
        let metrics = &self.metrics;
        diagnostics::event(
            "video",
            format_args!(
                "{event} generation={} signal={:?} received={} invalid={} native_drops={} pool_drops={} queued={} mailbox_replaced={} submitted={} gpu_completed={} surface_presents={} surface_misses={}",
                self.video_generation,
                self.video_signal,
                metrics.received.load(Relaxed),
                metrics.invalid.load(Relaxed),
                metrics.native_drops.load(Relaxed),
                metrics.pool_drops.load(Relaxed),
                metrics.queued.load(Relaxed),
                metrics.replaced.load(Relaxed),
                metrics.submitted.load(Relaxed),
                metrics.gpu_completed.load(Relaxed),
                metrics.surface_presents.load(Relaxed),
                metrics.surface_misses.load(Relaxed),
            ),
        );
    }

    fn report(&self) -> String {
        let end = self.finished.unwrap_or_else(Instant::now);
        let elapsed = end.saturating_duration_since(self.started.unwrap_or(self.opened));
        let occluded = self.occluded_total
            + self
                .occluded_since
                .map_or(Duration::ZERO, |start| end.saturating_duration_since(start));
        let mut report = String::new();
        report.push_str(&format!(
            "video_generation={}\nvideo_reconnect_attempts={}\nvideo_reconnects={}\naudio_configuration_revision={}\n",
            self.video_generation, self.video_reconnect_attempts, self.video_reconnects, self.audio_revision
        ));
        if let Some(started) = self.started {
            report.push_str(&format!(
                "video_started_since_open_s={:.3}\n",
                started.saturating_duration_since(self.opened).as_secs_f64()
            ));
        }
        if let Some(name) = &self.source_name {
            report.push_str(&format!("source={name}\n"));
        }
        if let Some(requested) = &self.requested {
            report.push_str(&format!("requested={requested}\n"));
        }
        if let Some(mode) = &self.mode {
            report.push_str(&format!(
                "negotiated={mode}\npixel_aspect={:?}\nprimaries={:?}\ntransfer={:?}\nchroma_location={:?}\n",
                mode.pixel_aspect, mode.color.primaries, mode.color.transfer, mode.color.chroma_location
            ));
        }
        if self
            .mode
            .as_ref()
            .is_some_and(|mode| mode.pixel_aspect.is_none())
        {
            report.push_str("display_pixel_aspect=1:1 (inferred)\n");
        }
        if let Some(presenter) = &self.presenter {
            report.push_str(&format!("renderer={}\n", presenter.description));
            if let Some(info) = presenter.display_hdr_info() {
                report.push_str(&format!("display_hdr_at_report={info:?}\n"));
            }
        }
        if let Some(sample) = &self.first_sample {
            let origin = sample
                .timestamp
                .map_or_else(|| "unknown".into(), |t| t.to_string());
            report.push_str(&format!(
                "first_submitted_sample sequence={} origin={} source_strides={:?}\n",
                sample.sequence, origin, sample.source_strides,
            ));
            if let Some(mode) = &self.mode {
                let color = sample.color.as_deref().unwrap_or(&mode.color);
                report.push_str(&format!("received_color={color:?}\n"));
                if mode.packing == Packing::Mjpeg {
                    report.push_str("display_encoding=decoded RGBA8 SDR\n");
                } else if let Some(transfer) = color
                    .hdr_transfer()
                    .filter(|_| self.display_output.hdr_input().is_none())
                {
                    report.push_str(&format!(
                        "display_encoding=P010 BT.2020 NCL {} tone mapped to BT.709 SDR, peak_nits={}
",
                        transfer.name(),
                        self.picture.tone_map.clamped().peak
                    ));
                } else if let Some(transfer) = color.hdr_transfer() {
                    let hlg_to_pq = matches!(self.display_output, DisplayOutput::HlgAsPq);
                    let output = if hlg_to_pq { HdrTransfer::Pq } else { transfer };
                    report.push_str(&format!(
                        "display_encoding=P010 BT.2020 NCL {} to RGB10A2 BT.2100 {} surface\n",
                        transfer.name(),
                        output.name()
                    ));
                    if hlg_to_pq {
                        report.push_str(
                            "hlg_reference_display_peak_nits=1000 gamma=1.2 black_nits=0\n",
                        );
                    }
                } else if mode.packing == Packing::P010 {
                    report.push_str(if matches!(self.display_output, DisplayOutput::Sdr10) {
                        "display_encoding=P010 10-bit input to RGB10A2 sRGB surface\n"
                    } else {
                        "display_encoding=P010 10-bit input to 8-bit SDR surface\n"
                    });
                } else if color.matrix == video::Matrix::Unknown {
                    let guess = if mode.height <= 576 {
                        "BT.601"
                    } else {
                        "BT.709"
                    };
                    report.push_str(&format!("display_matrix={guess} (inferred)\n"));
                }
                if color.range == video::Range::Unknown {
                    report.push_str("display_range=limited (inferred)\n");
                }
            }
        }
        if let Some(error) = &self.failure {
            report.push_str(&format!("failure={error}\n"));
        }
        report.push_str(&format!("preview_menu_open_at_exit={}\n", self.menu_open));
        report.push_str(&format!(
            "video_window_occluded_since_open_s={:.3}\n",
            occluded.as_secs_f64()
        ));
        report.push_str(&format!(
            "mailbox_capacity=1\ncpu_pool_capacity={}\napplication_gpu_submissions_in_flight_limit=1\n",
            video::CPU_POOL_CAPACITY
        ));
        report.push_str(&self.metrics.report(elapsed));
        report.push_str(&self.recorder.report());
        for (elapsed, state) in &self.video_signal_marks {
            report.push_str(&format!(
                "video_signal_event_s={:.3} state={state:?}\n",
                elapsed.as_secs_f64()
            ));
        }
        for mark in &self.audio_video_marks {
            report.push_str(mark);
            report.push('\n');
        }
        report
    }
}

impl ApplicationHandler<Event> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.presenter.is_some() {
            return;
        }
        use winit::platform::windows::WindowAttributesExtWindows;

        // Windows with the menu draw their own title bar. HDR and measurement
        // windows, which have no menu, keep the system one.
        // The picture area opens at 16:9, the shape of most displays, with
        // PlayPort's own title bar above it.
        let title_bar = if self.preview_menu_enabled {
            f64::from(titlebar::HEIGHT)
        } else {
            0.0
        };
        let size = LogicalSize::new(1120.0, 630.0 + title_bar);
        let mut attributes = Window::default_attributes()
            .with_decorations(!self.preview_menu_enabled)
            .with_undecorated_shadow(true)
            .with_title(self.window_title())
            .with_inner_size(size)
            .with_min_inner_size(LogicalSize::new(340, 240))
            .with_visible(false);
        // A profile that reopens at startup opens on its monitor from the
        // start, rather than appearing elsewhere and moving.
        if self.setup_auto
            && let Some(wanted) = self
                .setup
                .as_ref()
                .and_then(|setup| setup.store.startup())
                .and_then(|profile| profile.monitor.clone())
            && let Some(monitor) = profiles::find_monitor(event_loop.available_monitors(), &wanted)
        {
            attributes = attributes.with_position(profiles::centered(
                &monitor,
                size.to_physical(monitor.scale_factor()),
            ));
        }
        let language = self.language;
        let result = event_loop
            .create_window(attributes)
            .map(|window| {
                if !window.is_decorated() {
                    titlebar::take_hit_testing(&window);
                }
                // Created hidden, it appears with its icons, background, logo
                // and a progress bar while the renderer starts.
                splash::set_icons(&window, theme::current());
                let splash = splash::Splash::show(&window, theme::current(), language);
                splash.progress(0.1);
                (Arc::new(window), splash)
            })
            .map_err(anyhow::Error::from)
            .and_then(|(window, splash)| {
                pollster::block_on(Presenter::new(
                    window,
                    self.proxy.clone(),
                    self.display_output,
                    &mut |fraction| splash.progress(fraction),
                ))
            });
        match result {
            Ok(presenter) => {
                diagnostics::event(
                    "renderer",
                    format_args!("Initialized {}", presenter.description),
                );
                if let Some(setup) = &mut self.setup {
                    setup.monitors = profiles::monitors(&presenter.window);
                }
                self.presenter = Some(presenter);
            }
            Err(error) => return self.fail(event_loop, format!("{error:#}")),
        }
        let started = if self.setup.is_some() {
            self.load_catalog()
        } else {
            self.start_preview(None)
        };
        if let Err(error) = started.and_then(|()| self.advance_preview()) {
            return self.fail(event_loop, format!("{error:#}"));
        }
        self.ui_dirty = true;
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: Event) {
        match event {
            Event::SetupCatalog(request, catalog) => {
                if request == self.catalog_request {
                    if let Some(setup) = &mut self.setup {
                        setup.restore(catalog, std::mem::take(&mut self.setup_auto));
                        if let Err(error) = self.activate_setup() {
                            self.fail(event_loop, format!("{error:#}"));
                        }
                        self.ui_dirty = true;
                    } else {
                        self.cached_catalog = Some(catalog);
                    }
                }
            }
            Event::Close => event_loop.exit(),
            Event::GlobalShortcut(action) => {
                // A hidden window draws nothing to save.
                if action != keys::Action::Screenshot || self.occluded_since.is_none() {
                    self.run_shortcut(action);
                    self.ui_dirty = true;
                }
            }
            Event::GlobalShortcutsRefused(actions) => {
                keys::set_refused(actions);
                self.ui_dirty = true;
            }
            Event::ProfileFile(request, picked) => self.finish_file(request, picked),
            Event::LutFile(picked) => self.finish_lut(picked),
            Event::Record(notice) => self.record_notice(notice),
            Event::RecordFolder(kind, picked) => {
                self.file_dialog_open = false;
                match picked {
                    Ok(Some(folder)) => *self.recorder.settings.chosen_mut(kind) = Some(folder),
                    Ok(None) => {}
                    Err(error) => eprintln!("Folder dialog failed: {error}"),
                }
                self.ui_dirty = true;
            }
            Event::DevicesChanged => {
                // One device brings several interfaces, and its driver may
                // still be starting, so wait for the burst to settle.
                self.devices_changed_at = Some(Instant::now() + Duration::from_millis(750));
            }
            Event::SetupAudio(request, audio) => {
                if request == self.catalog_request {
                    if let Some(catalog) =
                        self.setup.as_mut().and_then(|setup| setup.catalog.as_mut())
                    {
                        catalog.audio = Some(audio);
                        self.ui_dirty = true;
                    } else if let Some(catalog) = &mut self.cached_catalog {
                        catalog.audio = Some(audio);
                    }
                }
            }
            Event::Configured {
                generation,
                source,
                started,
                requested,
                effective,
            } if generation == self.video_generation => {
                diagnostics::event(
                    "video",
                    format_args!(
                        "Configured generation={generation} source={source:?} requested={requested} negotiated={effective:?}"
                    ),
                );
                if let Some(presenter) = &mut self.presenter
                    && let Err(error) = presenter.set_mode(&effective)
                {
                    self.fail(event_loop, format!("{error:#}"));
                    return;
                }
                eprintln!(
                    "Video generation {generation}\nRequested {requested}\nNegotiated {effective}"
                );
                self.started = Some(started);
                self.next_diagnostics =
                    diagnostics::enabled().then(|| Instant::now() + Duration::from_secs(5));
                self.source_name = Some(source);
                self.requested = Some(requested);
                self.mode = Some(effective);
                self.ui_dirty = true;
            }
            Event::FrameReady => self.present_frame(event_loop),
            Event::ShadersReady => self.ui_dirty = true,
            Event::GpuReady => {
                if let Some(presenter) = &mut self.presenter {
                    presenter.in_flight = false;
                }
                self.present_frame(event_loop);
            }
            Event::ScreenshotSaved(saved) => {
                let lang = self.language;
                if let Ok(path) = &saved
                    && self.recorder.settings.copy_screenshots
                {
                    let path = path.clone();
                    std::thread::spawn(move || {
                        if let Err(error) = clipboard::copy_png(&path) {
                            diagnostics::event(
                                "screenshot",
                                format_args!("Could not copy the screenshot: {error:#}"),
                            );
                        }
                    });
                }
                self.toast = Some(match saved {
                    Ok(path) => Toast {
                        title: lang.text("Screenshot saved", "Print salvo").to_owned(),
                        detail: Some(display_path(&path)),
                        ok: true,
                        until: Instant::now() + Duration::from_millis(2500),
                    },
                    Err(error) => {
                        eprintln!("Screenshot failed: {error}");
                        Toast {
                            title: lang
                                .text(
                                    "Couldn't save the screenshot",
                                    "Não foi possível salvar o print",
                                )
                                .to_owned(),
                            detail: Some(error),
                            ok: false,
                            until: Instant::now() + Duration::from_secs(4),
                        }
                    }
                });
                self.ui_dirty = true;
            }
            Event::Failed(error) => self.fail(event_loop, error),
            Event::VideoFailed(generation, error) if generation == self.video_generation => {
                let profile_capture =
                    matches!(self.source, Source::Setup) && self.active_profile.is_some();
                if (profile_capture || matches!(self.source, Source::SyntheticReconnect))
                    && error.is::<capture::DeviceUnavailable>()
                {
                    if !self.video_recovering {
                        eprintln!("Video unavailable, waiting to reconnect · {error:#}");
                    }
                    self.video_recovering = true;
                    self.video_retry_at = Some(Instant::now() + Duration::from_secs(1));
                    self.stop_video();
                    if let Some(setup) = &mut self.setup {
                        setup.message = Some(format!("Video is unavailable · {error:#}"));
                    }
                    return;
                }
                if matches!(self.source, Source::Setup) {
                    self.video_recovering = false;
                    self.video_retry_at = None;
                    self.stop_video();
                    let error = format!("Video preview failed · {error:#}");
                    eprintln!("{error}");
                    if let Some(setup) = &mut self.setup {
                        setup.message = Some(error);
                        setup.allow_cancel = false;
                    } else if let Err(error) = self.open_setup(Some(error), false) {
                        self.fail(event_loop, format!("{error:#}"));
                    }
                } else {
                    self.fail(event_loop, format!("{error:#}"));
                }
            }
            Event::AudioStatus(revision, status) if revision == self.audio_revision => {
                let elapsed = self.opened.elapsed().as_secs_f64();
                let submitted = self.metrics.submitted.load(Relaxed);
                diagnostics::event(
                    "audio",
                    format_args!("revision={revision} video_submitted={submitted} {status}"),
                );
                if self.audio_video_marks.len() == 32 {
                    self.audio_video_marks.pop_front();
                }
                self.audio_video_marks.push_back(format!(
                    "video_at_audio_event_since_open_s={elapsed:.3} submitted={submitted} {status}"
                ));
                self.audio_status = status;
                self.ui_dirty = true;
            }
            Event::Configured { .. } | Event::VideoFailed(..) | Event::AudioStatus(..) => {}
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        let Some(presenter) = &mut self.presenter else {
            return;
        };
        // The title bar handles its own clicks: moving, maximizing and the
        // window menu, not the preview's fullscreen and pause menu.
        let on_title_bar = matches!(event, WindowEvent::MouseInput { .. })
            && presenter.title_bar_shown()
            && self
                .pointer
                .position()
                .is_some_and(|at| at.y < f64::from(titlebar::HEIGHT));
        // A key or button pressed while a modifier is held makes a
        // combination, so releasing the modifier is not a shortcut of its own.
        match &event {
            WindowEvent::KeyboardInput { event, .. }
                if event.state == ElementState::Pressed
                    && !matches!(
                        event.logical_key,
                        Key::Named(
                            NamedKey::Shift
                                | NamedKey::Control
                                | NamedKey::Alt
                                | NamedKey::AltGraph
                                | NamedKey::Super
                        )
                    ) =>
            {
                self.tap.other_input();
            }
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                ..
            } => self.tap.other_input(),
            _ => {}
        }
        // With a file open in the menu's Gallery, Esc closes the file first.
        let gallery_escape = self.menu_open
            && self.gallery.viewing()
            && matches!(&event, WindowEvent::KeyboardInput { event, .. }
                if event.logical_key == Key::Named(NamedKey::Escape));
        if self.setup.is_none()
            && self.preview_menu_enabled
            && !on_title_bar
            && !gallery_escape
            // While a shortcut listens for its key, Esc cancels that instead.
            && keys::capturing().is_none()
            && let Some(toggle) = preview_pointer::menu_toggle(&event)
        {
            if toggle {
                self.menu_open = !self.menu_open;
                self.pointer.reset(Instant::now());
                self.ui_dirty = true;
            }
            return;
        }
        self.ui_dirty |= presenter.window_event(&event);
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::ModifiersChanged(modifiers) => {
                self.modifiers = modifiers.state();
                // Modifiers alone show the original while exactly they are held.
                if let Some(keys::Binding {
                    input: keys::Input::Alone,
                    modifiers: bound,
                }) = keys::current().get(keys::Action::ShowOriginal)
                    && keys::capturing().is_none()
                {
                    let held =
                        keys::Mods::from(self.modifiers) == bound && !presenter.editing_text();
                    if held != self.showing_original {
                        self.showing_original = held;
                        self.ui_dirty = true;
                        presenter.window.request_redraw();
                    }
                }
                if let Some(mods) = self.tap.changed(self.modifiers.into()) {
                    let binding = keys::Binding {
                        input: keys::Input::Alone,
                        modifiers: mods,
                    };
                    if keys::capture_other(binding) {
                        self.ui_dirty = true;
                    } else if !presenter.editing_text()
                        && let Some(action) = keys::current().action(binding.input, mods)
                        && !action.held()
                    {
                        self.run_shortcut(action);
                    }
                }
            }
            WindowEvent::MouseInput {
                button: button @ (MouseButton::Middle | MouseButton::Back | MouseButton::Forward),
                state: ElementState::Pressed,
                ..
            } => {
                let Some(mouse) = keys::Mouse::from_winit(button) else {
                    return;
                };
                let binding = keys::Binding {
                    input: keys::Input::Mouse(mouse),
                    modifiers: self.modifiers.into(),
                };
                if keys::capture_other(binding) {
                    self.ui_dirty = true;
                } else if let Some(action) =
                    keys::current().action(binding.input, binding.modifiers)
                {
                    self.run_shortcut(action);
                }
            }
            WindowEvent::CursorMoved { position, .. } => self.pointer.moved(
                position.to_logical(presenter.window.scale_factor()),
                Instant::now(),
            ),
            WindowEvent::MouseInput {
                button: button @ (MouseButton::Middle | MouseButton::Back | MouseButton::Forward),
                state: ElementState::Released,
                ..
            } => {
                if keys::Mouse::from_winit(button).is_some_and(|mouse| {
                    keys::current()
                        .get(keys::Action::ShowOriginal)
                        .is_some_and(|bound| bound.input == keys::Input::Mouse(mouse))
                }) {
                    self.show_original(false);
                }
            }
            WindowEvent::Focused(false) => {
                self.pointer = preview_pointer::Pointer::default();
                presenter.set_cursor_hidden(false);
                // The release of a held shortcut goes to another window.
                self.show_original(false);
                self.sync_hotkeys();
            }
            WindowEvent::Focused(true) => self.sync_hotkeys(),
            WindowEvent::CursorLeft { .. } => {
                self.pointer = preview_pointer::Pointer::default();
                presenter.set_cursor_hidden(false);
            }
            WindowEvent::MouseInput {
                button: MouseButton::Left,
                state,
                ..
            } if self.setup.is_none() && !self.menu_open && !on_title_bar => {
                let double = self.pointer.button(state, Instant::now());
                if self.mini.is_some() {
                    // The mini player moves by its picture, and a double
                    // click brings the window back.
                    if double {
                        self.toggle_mini();
                    } else if state == ElementState::Pressed {
                        let _ = presenter.window.drag_window();
                    }
                } else if double {
                    self.fullscreen = !self.fullscreen;
                    presenter
                        .window
                        .set_fullscreen(self.fullscreen.then_some(Fullscreen::Borderless(None)));
                    self.ui_dirty = true;
                }
            }
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => {
                presenter.resize_pending = true;
                self.ui_dirty = true;
                // Drawn at the new size before Windows shows the window at
                // it. Left for later, Windows stretches the last frame to
                // the new size meanwhile, and the title bar and the rest
                // jump while the window is resized.
                let result = presenter.finish_in_flight().and_then(|()| self.redraw());
                if let Err(error) = result {
                    self.fail(event_loop, format!("{error:#}"));
                }
            }
            WindowEvent::Occluded(occluded) => {
                if occluded {
                    self.occluded_since.get_or_insert_with(Instant::now);
                } else {
                    if let Some(start) = self.occluded_since.take() {
                        self.occluded_total += start.elapsed();
                    }
                    presenter.retry_at = None;
                    self.ui_dirty = true;
                }
            }
            WindowEvent::KeyboardInput { event, .. }
                if event.state == ElementState::Pressed
                    && !event.repeat
                    && !presenter.editing_text()
                    && keys::capturing().is_none() =>
            {
                if event.logical_key == Key::Named(NamedKey::Escape) {
                    if !self.fullscreen || self.preview_menu_enabled {
                        return;
                    }
                    self.fullscreen = false;
                } else {
                    if let Some(action) = keys::from_winit(&event.logical_key).and_then(|key| {
                        keys::current().action(keys::Input::Key(key), self.modifiers.into())
                    }) {
                        self.run_shortcut(action);
                    }
                    return;
                }
                presenter
                    .window
                    .set_fullscreen(self.fullscreen.then_some(Fullscreen::Borderless(None)));
                self.ui_dirty = true;
            }
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Released => {
                // The key of a held shortcut ends it, whatever modifiers are
                // still down.
                if let Some(key) = keys::from_winit(&event.logical_key)
                    && keys::current()
                        .get(keys::Action::ShowOriginal)
                        .is_some_and(|bound| bound.input == keys::Input::Key(key))
                {
                    self.show_original(false);
                }
            }
            WindowEvent::RedrawRequested => {
                if let Err(error) = self.redraw() {
                    self.fail(event_loop, format!("{error:#}"));
                }
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let now = Instant::now();
        if let Err(error) = self.advance_preview() {
            self.fail(event_loop, format!("{error:#}"));
            return;
        }
        if self.devices_changed_at.is_some_and(|at| now >= at) {
            self.devices_changed_at = None;
            // The home screen lists inputs again whenever it opens, so only
            // a home screen already showing needs a new scan.
            if self.setup.is_some() {
                diagnostics::event("setup", format_args!("Capture devices changed"));
                if let Err(error) = self.load_catalog() {
                    self.fail(event_loop, format!("{error:#}"));
                    return;
                }
                self.ui_dirty = true;
            }
        }
        if let Some(started) = self.started {
            let state = self.metrics.signal.state(now, started);
            if state != self.video_signal {
                self.video_signal = state;
                if diagnostics::enabled() {
                    self.log_video_progress("Signal changed");
                }
                self.ui_dirty = true;
                if self.video_signal_marks.len() == 32 {
                    self.video_signal_marks.pop_front();
                }
                self.video_signal_marks
                    .push_back((now.saturating_duration_since(started), state));
                self.update_title();
            }
        }
        if self.next_diagnostics.is_some_and(|next| now >= next) {
            self.log_video_progress("Preview progress");
            self.next_diagnostics = Some(now + Duration::from_secs(5));
        }
        let deadline = self.duration.map(|duration| {
            let start = if matches!(self.source, Source::SyntheticReconnect) {
                self.opened
            } else {
                self.started.unwrap_or(self.opened)
            };
            start + duration
        });
        if deadline.is_some_and(|deadline| now >= deadline) {
            event_loop.exit();
            return;
        }
        let cursor_deadline = if self.setup.is_none() && !self.menu_open {
            self.pointer.deadline()
        } else {
            None
        };
        let mut next_wake = deadline
            .into_iter()
            .chain(cursor_deadline.filter(|&at| at > now))
            .chain(self.started.map(|_| now + Duration::from_millis(200)))
            .chain(self.devices_changed_at)
            .chain(
                (self.pending_video.is_some() || self.retiring_audio.is_some())
                    .then(|| now + Duration::from_millis(25)),
            )
            .chain(
                self.video_retry_at
                    .filter(|_| self.setup.is_none())
                    .map(|at| {
                        if at > now {
                            at
                        } else {
                            now + Duration::from_millis(25)
                        }
                    }),
            )
            .min();
        if let Some(at) = self.layout_save_at {
            if at <= now {
                self.save_layout();
            } else {
                next_wake = Some(next_wake.map_or(at, |wake| wake.min(at)));
            }
        }
        if let Some(at) = self.profiles_save_at {
            if at <= now {
                self.save_profiles();
            } else {
                next_wake = Some(next_wake.map_or(at, |wake| wake.min(at)));
            }
        }
        // Playing with only a controller sends no input the system sees.
        self.awake
            .set(self.setup.is_none() && self.presenter.is_some());
        if let Some(at) = self.audio_delay_at {
            if at <= now {
                self.restart_audio_with_delay();
            } else {
                next_wake = Some(next_wake.map_or(at, |wake| wake.min(at)));
            }
        }
        self.recorder.update(self.mode.as_ref());
        if let Some(presenter) = &mut self.presenter
            && presenter.screenshot_folder != self.recorder.settings.screenshot_folder
        {
            presenter
                .screenshot_folder
                .clone_from(&self.recorder.settings.screenshot_folder);
        }
        if let Some(at) = self.recorder.wake_at() {
            next_wake = Some(next_wake.map_or(at, |wake| wake.min(at)));
        }
        if let Some(toast) = &self.toast {
            if toast.until <= now {
                self.toast = None;
                self.ui_dirty = true;
            } else {
                next_wake = Some(next_wake.map_or(toast.until, |at| at.min(toast.until)));
            }
        }
        if let Some(presenter) = &mut self.presenter {
            // The pointer stays visible over the title bar.
            let on_title_bar = presenter.title_bar_shown()
                && self
                    .pointer
                    .position()
                    .is_some_and(|at| at.y < f64::from(titlebar::HEIGHT));
            presenter
                .set_cursor_hidden(cursor_deadline.is_some_and(|at| at <= now) && !on_title_bar);
            if presenter.saving() && !presenter.in_flight {
                if let Err(error) = presenter.poll() {
                    self.fail(event_loop, error);
                    return;
                }
                let poll_at = now + Duration::from_millis(4);
                next_wake = Some(next_wake.map_or(poll_at, |at| at.min(poll_at)));
            }
            if presenter.in_flight {
                if let Err(error) = presenter.poll() {
                    self.fail(event_loop, error);
                    return;
                }
                let poll_at = now + Duration::from_millis(2);
                next_wake = Some(next_wake.map_or(poll_at, |at| at.min(poll_at)));
            } else if self.occluded_since.is_none() {
                if let Some(retry) = presenter.retry_at.filter(|&at| at > now) {
                    next_wake = Some(next_wake.map_or(retry, |at| at.min(retry)));
                } else if presenter.retry_at.is_some()
                    || presenter.scanning
                    || self.ui_dirty
                    || presenter.ui_repaint_at.is_some_and(|at| at <= now)
                    || (self.setup.is_none() && !self.mailbox.is_empty())
                    || presenter.wake_at().is_some_and(|at| at <= now)
                {
                    presenter.window.request_redraw();
                } else if let Some(at) = presenter
                    .wake_at()
                    .into_iter()
                    .chain(presenter.ui_repaint_at)
                    .min()
                {
                    next_wake = Some(next_wake.map_or(at, |wake| wake.min(at)));
                }
            }
        }
        event_loop.set_control_flow(next_wake.map_or(ControlFlow::Wait, ControlFlow::WaitUntil));
    }

    fn exiting(&mut self, _event_loop: &ActiveEventLoop) {
        // A recording in progress is finished and written before PlayPort
        // closes.
        self.recorder.shutdown();
        self.save_layout();
        self.save_profiles();
        self.awake.set(false);
        self.stop.store(true, Relaxed);
        self.audio_stop.store(true, Relaxed);
        self.finished = Some(Instant::now());
    }
}

fn attach_diagnostic_console() {
    use windows::Win32::System::Console::{
        ATTACH_PARENT_PROCESS, AttachConsole, GetStdHandle, STD_ERROR_HANDLE, STD_OUTPUT_HANDLE,
        SetStdHandle,
    };

    if std::env::args_os().nth(1).is_none() {
        return;
    }
    // Keep redirected output from the launcher. Attach only to an existing parent console.
    unsafe {
        let output = [STD_OUTPUT_HANDLE, STD_ERROR_HANDLE].map(|kind| {
            (
                kind,
                GetStdHandle(kind)
                    .ok()
                    .filter(|handle| !handle.is_invalid()),
            )
        });
        if output.iter().any(|(_, handle)| handle.is_none())
            && AttachConsole(ATTACH_PARENT_PROCESS).is_ok()
        {
            for (kind, handle) in output {
                if let Some(handle) = handle {
                    let _ = SetStdHandle(kind, handle);
                }
            }
        }
    }
}

/// Without a console, a Windows GUI app that fails at startup just vanishes.
/// These errors and panics are shown in a message box instead.
mod fatal_error {
    use std::sync::Mutex;

    use anyhow::Result;
    use windows::{
        Win32::{
            System::Console::{GetStdHandle, STD_ERROR_HANDLE},
            UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MB_SETFOREGROUND, MessageBoxW},
        },
        core::HSTRING,
    };

    static PANIC: Mutex<Option<String>> = Mutex::new(None);

    /// Whether stderr reaches a console or a file, so errors can be printed.
    fn has_stderr() -> bool {
        // SAFETY: GetStdHandle only reads the process's standard handles.
        unsafe { GetStdHandle(STD_ERROR_HANDLE) }
            .ok()
            .is_some_and(|handle| !handle.is_invalid())
    }

    fn show(message: &str) {
        let text = HSTRING::from(format!(
            "PlayPort stopped because of an error:\n\n{message}\n\n\
             Turn on Record diagnostics log on the Startup page for more details."
        ));
        // SAFETY: both strings are valid, null-terminated UTF-16 for the call.
        unsafe {
            MessageBoxW(
                None,
                &text,
                &HSTRING::from("PlayPort"),
                MB_OK | MB_ICONERROR | MB_SETFOREGROUND,
            );
        }
    }

    pub fn run_reporting(run: fn() -> Result<()>) -> Result<()> {
        if has_stderr() {
            return run();
        }
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            if let Ok(mut panic) = PANIC.lock() {
                panic.get_or_insert_with(|| info.to_string());
            }
            previous(info);
        }));
        match std::panic::catch_unwind(run) {
            Ok(Ok(())) => Ok(()),
            Ok(Err(error)) => {
                show(&format!("{error:#}"));
                Err(error)
            }
            Err(payload) => {
                let message = PANIC
                    .lock()
                    .ok()
                    .and_then(|mut panic| panic.take())
                    .unwrap_or_else(|| "unknown panic".into());
                show(&message);
                std::panic::resume_unwind(payload)
            }
        }
    }
}

fn main() -> Result<()> {
    update::startup();
    attach_diagnostic_console();
    let _diagnostics = diagnostics::Session::start();
    let result = fatal_error::run_reporting(run);
    update::finish();
    match &result {
        Ok(()) => diagnostics::event(
            "application",
            format_args!("Application exited successfully"),
        ),
        Err(error) => {
            diagnostics::event("application", format_args!("Application failed: {error:#}"))
        }
    }
    result
}

fn run() -> Result<()> {
    let (
        source,
        preview_p010,
        display_output,
        duration,
        report,
        preview_menu_enabled,
        filters,
        picture,
        requested_audio,
        setup_force,
        record_cli,
    ) = match parse_args()? {
        Command::Help => {
            outln!("{HELP}");
            return Ok(());
        }
        Command::List => return capture::list(),
        Command::ListAudio => return audio::list(),
        Command::Setup { force, path } => (
            Source::Setup,
            false,
            DisplayOutput::Sdr8,
            None,
            None,
            true,
            filter::Filters::default(),
            picture::Picture::default(),
            None,
            Some((force, path)),
            record::Cli::default(),
        ),
        Command::Preview {
            source,
            preview_p010,
            display_output,
            duration,
            report,
            preview_menu_enabled,
            filters,
            picture,
            audio,
            record,
        } => (
            source,
            preview_p010,
            display_output,
            duration,
            report,
            preview_menu_enabled,
            *filters,
            picture,
            audio,
            None,
            *record,
        ),
    };
    diagnostics::event("application", format_args!("Opening source={source:?}"));
    let (setup, setup_auto, profiles_path, saved_profiles) =
        if let Some((force, path)) = setup_force {
            let (path, store, message) = profiles::Store::open(path);
            let auto = !force && store.startup().is_some_and(|profile| profile.auto_open);
            diagnostics::event(
                "setup",
                format_args!(
                    "Profiles loaded={} reopen_preview={auto} message={message:?}",
                    store.profiles.len()
                ),
            );
            (
                Some(setup::Setup::new(store.clone(), message)),
                auto,
                path,
                store,
            )
        } else {
            (None, false, None, profiles::Store::default())
        };
    let event_loop = EventLoop::with_user_event().build()?;
    let language_path = setup::Profile::path()
        .ok()
        .map(|path| path.with_file_name("language.json"));
    let language = language_path
        .as_deref()
        .map(i18n::Language::load)
        .unwrap_or_default();
    let theme_path = setup::Profile::path()
        .ok()
        .map(|path| path.with_file_name("theme.json"));
    theme::set(
        theme_path
            .as_deref()
            .map(theme::Theme::load)
            .unwrap_or_default(),
    );
    if let Ok(path) = setup::Profile::path() {
        keys::open(path.with_file_name("keys.json"));
    }
    let layout = layout::Layout::load();
    update::connect(event_loop.create_proxy());
    let mut app = App {
        language,
        language_path,
        theme_path,
        modifiers: winit::keyboard::ModifiersState::empty(),
        tap: keys::ModifierTap::default(),
        saved_layout: layout.clone(),
        layout,
        layout_save_at: None,
        source,
        preview_p010,
        display_output,
        setup,
        cached_catalog: None,
        setup_auto,
        catalog_request: 0,
        profiles_path,
        profiles: profiles::Store::default(),
        saved_profiles,
        profiles_save_at: None,
        file_dialog_open: false,
        active_profile: None,
        profile_status: None,
        duration,
        proxy: event_loop.create_proxy(),
        recorder: record::Recorder::new(
            setup::Profile::path()
                .ok()
                .map(|path| path.with_file_name("recording.json")),
            event_loop.create_proxy(),
            record_cli,
        ),
        mailbox: Arc::new(ArrayQueue::new(1)),
        metrics: Arc::default(),
        stop: Arc::default(),
        worker: None,
        video_generation: 1,
        pending_video: None,
        video_retry_at: None,
        video_recovering: false,
        video_reconnect_attempts: 0,
        video_reconnects: 0,
        requested_audio,
        audio: None,
        audio_stop: Arc::default(),
        audio_revision: 0,
        retiring_audio: None,
        audio_options: None,
        audio_delay_ms: 0,
        audio_delay_at: None,
        awake: awake::KeepAwake::default(),
        hotkeys: hotkeys::Hotkeys::new(event_loop.create_proxy()),
        focused: true,
        _hotplug: hotplug::Watch::new(event_loop.create_proxy())
            .inspect_err(|error| {
                diagnostics::event("setup", format_args!("Device notifications off: {error:#}"))
            })
            .ok(),
        devices_changed_at: None,
        previous_audio_reports: Default::default(),
        audio_status: String::new(),
        audio_video_marks: Default::default(),
        presenter: None,
        mode: None,
        source_name: None,
        requested: None,
        first_sample: None,
        video_signal: Default::default(),
        video_signal_marks: Default::default(),
        next_diagnostics: None,
        opened: Instant::now(),
        started: None,
        finished: None,
        failure: None,
        scaling: Scaling::Fit,
        filters,
        picture,
        screenshot_requested: false,
        showing_original: false,
        lut_import: false,
        record_request: None,
        toast: None,
        fullscreen: false,
        mini: None,
        preview_menu_enabled,
        menu_open: false,
        gallery: Default::default(),
        pointer: preview_pointer::Pointer::default(),
        ui_dirty: true,
        occluded_since: None,
        occluded_total: Duration::ZERO,
    };
    app.recorder.hdr_output = app.display_output.hdr_input().is_some();
    let run_result = event_loop.run_app(&mut app);
    app.stop.store(true, Relaxed);
    app.audio_stop.store(true, Relaxed);
    app.save_profiles();
    if let Some(worker) = app.worker.take() {
        worker
            .join()
            .map_err(|_| anyhow::anyhow!("video worker panicked"))?;
    }
    drop(app.mailbox.pop());
    if let Some(presenter) = &mut app.presenter
        && let Err(error) = presenter.finish()
        && app.failure.is_none()
    {
        app.failure = Some(format!("GPU shutdown: {error:#}"));
    }
    let mut output = app.report();
    for report in &app.previous_audio_reports {
        output.push_str(report);
    }
    if let Some(monitor) = app.retiring_audio.take() {
        output.push_str(&monitor.finish());
    }
    if let Some(monitor) = app.audio.take() {
        output.push_str(&monitor.finish());
    } else if !app.audio_status.is_empty() {
        output.push_str(&format!("audio_failure={}\n", app.audio_status));
    }
    diagnostics::event(
        "summary",
        format_args!("Final report\n{}", output.trim_end()),
    );
    out!("{output}");
    if let Some(report) = report {
        std::fs::write(&report, output)
            .with_context(|| format!("write report {}", report.display()))?;
    }
    run_result?;
    ensure!(app.failure.is_none(), "{}", app.failure.unwrap_or_default());
    if duration.is_some() {
        ensure!(
            app.first_sample.is_some(),
            "the diagnostic run ended without submitting a video frame"
        );
    }
    Ok(())
}

/// A path with the home folder shortened to "~".
fn display_path(path: &std::path::Path) -> String {
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" });
    match home.and_then(|home| path.strip_prefix(home).ok().map(std::path::Path::to_owned)) {
        Some(relative) => format!("~{}{}", std::path::MAIN_SEPARATOR, relative.display()),
        None => path.display().to_string(),
    }
}
