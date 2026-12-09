//! The Gallery page of the home screen: the screenshots, recordings and
//! replays PlayPort saved, newest first, with a viewer for pictures and a
//! player for videos.

pub(crate) mod media;
pub(crate) mod player;
mod shell;

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        Arc,
        mpsc::{self, Receiver, Sender},
    },
    time::{Duration, Instant, SystemTime},
};

use egui::{
    Align2, Color32, CornerRadius, FontId, Id, Key, Pos2, Rect, Response, Sense, Stroke, Ui, pos2,
    vec2,
};

use crate::{
    i18n::Language,
    record::Folder,
    ui::{Icon, paint_icon, text},
};
use media::Picture;
use player::Player;

/// The current theme's colors.
fn pal() -> &'static crate::theme::Palette {
    crate::theme::palette()
}

/// How often the folders are listed again while the page shows.
const RESCAN: Duration = Duration::from_secs(2);
const THUMB_W: usize = 384;
const THUMB_H: usize = 216;
/// A tile's narrowest width and the space between tiles.
const TILE_MIN: f32 = 220.0;
const GAP: f32 = 14.0;
const TILE_INFO: f32 = 58.0;
const BAR: f32 = 52.0;
const CONTROLS: f32 = 60.0;
/// What the viewer adds around a picture: its top bar, its controls and
/// the margin.
pub const VIEWER_CHROME: f32 = BAR + CONTROLS + 16.0;
/// The controls hide after this long without the pointer moving, while a
/// video plays in fullscreen.
const IDLE: Duration = Duration::from_millis(2500);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Screenshot,
    Recording,
    Replay,
}

impl Kind {
    fn icon(self) -> Icon {
        match self {
            Self::Screenshot => Icon::Camera,
            Self::Recording => Icon::Record,
            Self::Replay => Icon::Replay,
        }
    }

    fn name(self, lang: Language) -> &'static str {
        match self {
            Self::Screenshot => lang.text("Screenshot", "Print"),
            Self::Recording => lang.text("Recording", "Gravação"),
            Self::Replay => lang.text("Replay", "Replay"),
        }
    }

    fn video(self) -> bool {
        self != Self::Screenshot
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Filter {
    All,
    Only(Kind),
}

impl Filter {
    const ALL: [Self; 4] = [
        Self::All,
        Self::Only(Kind::Screenshot),
        Self::Only(Kind::Recording),
        Self::Only(Kind::Replay),
    ];

    fn name(self, lang: Language) -> &'static str {
        match self {
            Self::All => lang.text("All", "Tudo"),
            Self::Only(Kind::Screenshot) => lang.text("Screenshots", "Prints"),
            Self::Only(Kind::Recording) => lang.text("Recordings", "Gravações"),
            Self::Only(Kind::Replay) => lang.text("Replays", "Replays"),
        }
    }

    fn admits(self, kind: Kind) -> bool {
        self == Self::All || self == Self::Only(kind)
    }
}

/// A saved file.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub path: PathBuf,
    pub kind: Kind,
    pub modified: SystemTime,
    pub size: u64,
}

/// What kind of file `path` is, if the gallery shows it. Replays are named
/// "PlayPort Replay …"; any other video is a recording.
fn kind_of(path: &Path) -> Option<Kind> {
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    match extension.as_str() {
        "png" => Some(Kind::Screenshot),
        "mp4" => {
            let name = path.file_name()?.to_str()?;
            Some(if name.starts_with("PlayPort Replay") {
                Kind::Replay
            } else {
                Kind::Recording
            })
        }
        _ => None,
    }
}

/// The screenshots in `pictures` and the videos in `videos`, newest first.
/// A folder may be listed more than once; each file is kept once.
pub fn scan(pictures: &Path, videos: &[&Path]) -> Vec<Item> {
    let mut items = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut list = |folder: &Path, want_video: bool| {
        let Ok(entries) = std::fs::read_dir(folder) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Some(kind) = kind_of(&path) else { continue };
            if kind.video() != want_video || !seen.insert(path.clone()) {
                continue;
            }
            let Ok(metadata) = entry.metadata() else {
                continue;
            };
            if !metadata.is_file() {
                continue;
            }
            items.push(Item {
                path,
                kind,
                modified: metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH),
                size: metadata.len(),
            });
        }
    };
    list(pictures, false);
    for folder in videos {
        list(folder, true);
    }
    items.sort_by(|a, b| b.modified.cmp(&a.modified).then(a.path.cmp(&b.path)));
    items
}

/// "1:05", or "1:02:03" past an hour.
pub fn format_time(seconds: f64) -> String {
    let total = seconds.max(0.0).floor() as u64;
    let (hours, minutes, seconds) = (total / 3600, total / 60 % 60, total % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

/// "850 KB", "45 MB" or "1.2 GB", with the language's decimal mark.
pub fn format_size(bytes: u64, lang: Language) -> String {
    let bytes = bytes as f64;
    let size = if bytes >= 1e9 {
        format!("{:.1} GB", bytes / 1e9)
    } else if bytes >= 1e6 {
        format!("{:.0} MB", bytes / 1e6)
    } else {
        format!("{:.0} KB", (bytes / 1e3).max(1.0))
    };
    match lang {
        Language::English => size,
        Language::Portuguese => size.replace('.', ","),
    }
}

fn format_date(time: SystemTime, lang: Language) -> String {
    crate::clock::local(time).map_or_else(String::new, |local| {
        format!("{} · {}", local.short_date(lang), local.time(lang))
    })
}

/// A finished thumbnail, or why there is none.
type Made = (PathBuf, Result<(Picture, Option<Duration>), String>);

/// Makes thumbnails on a thread of its own, one file at a time.
struct Worker {
    requests: Sender<PathBuf>,
    results: Receiver<Made>,
}

impl Worker {
    fn start() -> Option<Self> {
        let (requests, inbox) = mpsc::channel::<PathBuf>();
        let (outbox, results) = mpsc::channel();
        std::thread::Builder::new()
            .name("gallery thumbnails".into())
            .spawn(move || {
                let _media = crate::record::encode::MediaFoundation::start();
                for path in inbox {
                    let made = match kind_of(&path) {
                        Some(Kind::Screenshot) => media::read_png(&path)
                            .map(|picture| (picture.fit(THUMB_W, THUMB_H), None)),
                        _ => media::video_thumbnail(&path, THUMB_W, THUMB_H)
                            .map(|(picture, duration)| (picture, Some(duration))),
                    };
                    if outbox
                        .send((path, made.map_err(|error| format!("{error:#}"))))
                        .is_err()
                    {
                        break;
                    }
                }
            })
            .ok()?;
        Some(Self { requests, results })
    }
}

#[derive(Default)]
struct Thumb {
    texture: Option<egui::TextureHandle>,
    duration: Option<Duration>,
    /// No thumbnail could be made; the tile shows a mark instead.
    failed: bool,
    /// The file as it was when the thumbnail was asked for.
    stamp: Option<(SystemTime, u64)>,
}

/// The picture on screen in the viewer.
enum Shown {
    /// A screenshot, being read or read.
    Image {
        loading: Option<Receiver<Result<Picture, String>>>,
        texture: Option<egui::TextureHandle>,
        size: Option<[usize; 2]>,
        error: Option<String>,
    },
    Video(Box<Player>),
}

struct Viewer {
    item: Item,
    shown: Shown,
    /// The clip being chosen in a video, from and to, in seconds.
    cut: Option<(f64, f64)>,
    /// Where the seek bar is held while it is dragged, in seconds.
    dragging: Option<f64>,
    last_motion: Instant,
}

/// What the gallery keeps between frames.
pub struct Gallery {
    filter: Filter,
    items: Vec<Item>,
    scanned: Option<(Instant, [PathBuf; 3])>,
    thumbs: HashMap<PathBuf, Thumb>,
    worker: Option<Worker>,
    viewer: Option<Viewer>,
    /// The file waiting for the user to confirm its deletion.
    confirm: Option<PathBuf>,
    message: Option<(String, bool)>,
    /// Cuts being saved and pictures being copied, each with what to say
    /// once it is done.
    jobs: Vec<Receiver<Result<String, String>>>,
    volume: f32,
    muted: bool,
    /// The viewer fills the window, which it made fullscreen if it was not.
    fullscreen: bool,
    restore_window: bool,
}

impl Default for Gallery {
    fn default() -> Self {
        Self {
            filter: Filter::All,
            items: Vec::new(),
            scanned: None,
            thumbs: HashMap::new(),
            worker: None,
            viewer: None,
            confirm: None,
            message: None,
            jobs: Vec::new(),
            volume: 1.0,
            muted: false,
            fullscreen: false,
            restore_window: false,
        }
    }
}

/// Runs `work` on its own thread; what it returns becomes the gallery's
/// message.
fn job(
    work: impl FnOnce() -> Result<String, String> + Send + 'static,
) -> Receiver<Result<String, String>> {
    let (send, receive) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = send.send(work());
    });
    receive
}

/// What the page needs from the app.
pub struct Context {
    pub folders: [Option<PathBuf>; 3],
    pub output: crate::audio::Endpoint,
    pub lang: Language,
    /// Whether the window is fullscreen now.
    pub window_fullscreen: bool,
    /// Set to switch the window in or out of fullscreen.
    pub toggle_window: bool,
}

impl Gallery {
    /// Whether the viewer is open and fills the whole window.
    pub fn fills_window(&self) -> bool {
        self.viewer.is_some() && self.fullscreen
    }

    /// Whether the viewer is open.
    pub fn viewing(&self) -> bool {
        self.viewer.is_some()
    }

    /// Leaves fullscreen and keeps the viewer open.
    pub fn exit_fullscreen(&mut self, cx: &mut Context) {
        self.set_fullscreen(false, cx);
    }

    /// Stops playing, when the page is left.
    pub fn leave(&mut self, cx: &mut Context) {
        if self.viewer.is_some() {
            self.close_viewer(cx);
        }
    }

    fn folder(cx: &Context, kind: Folder) -> PathBuf {
        let index = Folder::ALL
            .iter()
            .position(|each| *each == kind)
            .unwrap_or(0);
        cx.folders[index]
            .clone()
            .or_else(|| crate::record::default_folder(kind).ok())
            .unwrap_or_default()
    }

    fn rescan(&mut self, cx: &Context) {
        let folders = [
            Self::folder(cx, Folder::Screenshot),
            Self::folder(cx, Folder::Recording),
            Self::folder(cx, Folder::Replay),
        ];
        let due = match &self.scanned {
            Some((at, last)) => *last != folders || at.elapsed() >= RESCAN,
            None => true,
        };
        if !due {
            return;
        }
        self.items = scan(&folders[0], &[&folders[1], &folders[2]]);
        self.thumbs
            .retain(|path, _| self.items.iter().any(|item| item.path == *path));
        self.scanned = Some((Instant::now(), folders));
    }

    /// Asks for thumbnails not made yet and takes the finished ones.
    fn thumbnails(&mut self, ctx: &egui::Context) -> bool {
        if self.worker.is_none() {
            self.worker = Worker::start();
        }
        let Some(worker) = &self.worker else {
            return false;
        };
        for item in &self.items {
            let stamp = Some((item.modified, item.size));
            let thumb = self.thumbs.entry(item.path.clone()).or_default();
            if thumb.stamp != stamp {
                thumb.stamp = stamp;
                thumb.failed = false;
                let _ = worker.requests.send(item.path.clone());
            }
        }
        while let Ok((path, made)) = worker.results.try_recv() {
            let Some(thumb) = self.thumbs.get_mut(&path) else {
                continue;
            };
            match made {
                Ok((picture, duration)) => {
                    thumb.texture = Some(ctx.load_texture(
                        format!("gallery thumb {}", path.display()),
                        picture.into_image(),
                        egui::TextureOptions::LINEAR,
                    ));
                    thumb.duration = duration;
                }
                Err(error) => {
                    crate::diagnostics::event(
                        "gallery",
                        format_args!("No thumbnail for {}: {error}", path.display()),
                    );
                    thumb.failed = true;
                }
            }
        }
        self.thumbs
            .values()
            .any(|thumb| thumb.texture.is_none() && !thumb.failed)
    }

    fn open(&mut self, item: Item, output: &crate::audio::Endpoint) {
        let shown = if item.kind.video() {
            // The player starts once the old one has let go of its file.
            self.viewer = None;
            Shown::Video(Box::new(Player::open(
                item.path.clone(),
                output.clone(),
                self.volume,
                self.muted,
            )))
        } else {
            let (send, receive) = mpsc::channel();
            let path = item.path.clone();
            std::thread::spawn(move || {
                let picture = media::read_png(&path)
                    .map(|picture| picture.for_texture())
                    .map_err(|error| format!("{error:#}"));
                let _ = send.send(picture);
            });
            Shown::Image {
                loading: Some(receive),
                texture: None,
                size: None,
                error: None,
            }
        };
        self.viewer = Some(Viewer {
            item,
            shown,
            cut: None,
            dragging: None,
            last_motion: Instant::now(),
        });
    }

    /// Takes the cuts and copies that finished, says how they went, and
    /// lists a new cut. Returns whether one is still running.
    fn poll_jobs(&mut self) -> bool {
        let mut finished = Vec::new();
        self.jobs.retain(|job| match job.try_recv() {
            Ok(result) => {
                finished.push(result);
                false
            }
            Err(mpsc::TryRecvError::Empty) => true,
            Err(mpsc::TryRecvError::Disconnected) => false,
        });
        for result in finished {
            self.message = Some(match result {
                Ok(message) => (message, false),
                Err(message) => (message, true),
            });
            self.scanned = None;
        }
        !self.jobs.is_empty()
    }

    fn close_viewer(&mut self, cx: &mut Context) {
        self.viewer = None;
        self.set_fullscreen(false, cx);
    }

    fn set_fullscreen(&mut self, on: bool, cx: &mut Context) {
        if on == self.fullscreen {
            return;
        }
        self.fullscreen = on;
        if on && !cx.window_fullscreen {
            cx.toggle_window = true;
            self.restore_window = true;
        } else if !on && self.restore_window {
            if cx.window_fullscreen {
                cx.toggle_window = true;
            }
            self.restore_window = false;
        }
    }

    /// The item `step` places from the one in the viewer, among those the
    /// filter shows.
    fn neighbour(&self, step: isize) -> Option<Item> {
        let viewer = self.viewer.as_ref()?;
        let shown: Vec<&Item> = self
            .items
            .iter()
            .filter(|item| self.filter.admits(item.kind))
            .collect();
        let index = shown
            .iter()
            .position(|item| item.path == viewer.item.path)?;
        let next = index.checked_add_signed(step)?;
        shown.get(next).map(|item| (*item).clone())
    }

    /// Draws the grid, in the page's scrolling body.
    pub fn draw_grid(&mut self, ui: &mut Ui, cx: &mut Context) {
        let lang = cx.lang;
        let working = self.poll_jobs();
        self.rescan(cx);
        let pending = self.thumbnails(ui.ctx()) || working;
        ui.ctx().request_repaint_after(if pending {
            Duration::from_millis(60)
        } else {
            RESCAN
        });

        if let Some((message, warning)) = &self.message {
            crate::home::notice(ui, message, *warning);
        }

        // The filters, each with how many files it shows.
        let counts = |filter: Filter| {
            self.items
                .iter()
                .filter(|item| filter.admits(item.kind))
                .count()
        };
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            for filter in Filter::ALL {
                let label = format!("{}  {}", filter.name(lang), counts(filter));
                if chip(ui, &label, self.filter == filter).clicked() {
                    self.filter = filter;
                }
            }
        });
        ui.add_space(18.0);

        let shown: Vec<Item> = self
            .items
            .iter()
            .filter(|item| self.filter.admits(item.kind))
            .cloned()
            .collect();
        if shown.is_empty() {
            let message = if self.items.is_empty() {
                use crate::keys::{Action, in_parens};
                let (screenshot, recording, replay) = (
                    in_parens(Action::Screenshot),
                    in_parens(Action::ToggleRecording),
                    in_parens(Action::SaveReplay),
                );
                match lang {
                    Language::English => format!(
                        "Nothing saved yet. Screenshots{screenshot}, recordings{recording} and replays{replay} show up here, from the folders chosen on the Recording page."
                    ),
                    Language::Portuguese => format!(
                        "Nada salvo ainda. Prints{screenshot}, gravações{recording} e replays{replay} aparecem aqui, das pastas escolhidas na página Gravação."
                    ),
                }
            } else {
                lang.text("Nothing of this kind yet.", "Nada deste tipo ainda.")
                    .to_owned()
            };
            crate::home::notice(ui, &message, false);
            return;
        }

        let width = ui.available_width();
        let columns = (((width + GAP) / (TILE_MIN + GAP)).floor() as usize).max(1);
        let tile_w = (width - GAP * (columns - 1) as f32) / columns as f32;
        let tile_h = tile_w * 9.0 / 16.0 + TILE_INFO;
        let mut open = None;
        for row in shown.chunks(columns) {
            let (line, _) = ui.allocate_exact_size(vec2(width, tile_h), Sense::hover());
            for (column, item) in row.iter().enumerate() {
                let rect = Rect::from_min_size(
                    pos2(line.left() + column as f32 * (tile_w + GAP), line.top()),
                    vec2(tile_w, tile_h),
                );
                if self.tile(ui, rect, item, lang).clicked() {
                    open = Some(item.clone());
                }
            }
            ui.add_space(GAP);
        }
        if let Some(item) = open {
            self.message = None;
            self.open(item, &cx.output);
        }
    }

    fn tile(&self, ui: &mut Ui, rect: Rect, item: &Item, lang: Language) -> Response {
        let response = ui.interact(
            rect,
            Id::unique(("gallery tile", &item.path)),
            Sense::click(),
        );
        let name = item
            .path
            .file_name()
            .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &name));
        let painter = ui.painter_at(rect);
        let hovered = response.hovered();
        painter.rect_filled(
            rect,
            4.0,
            if hovered {
                pal().header
            } else {
                pal().card_head
            },
        );
        let picture = Rect::from_min_size(rect.min, vec2(rect.width(), rect.width() * 9.0 / 16.0));
        painter.rect_filled(
            picture,
            CornerRadius {
                nw: 4,
                ne: 4,
                ..Default::default()
            },
            Color32::from_rgb(8, 6, 12),
        );
        let thumb = self.thumbs.get(&item.path);
        match thumb.and_then(|thumb| thumb.texture.as_ref()) {
            Some(texture) => {
                // Fills the 16:9 frame, cropping what overflows.
                let size = texture.resolution_vec2();
                let (frame_aspect, aspect) = (16.0 / 9.0, size.x / size.y.max(1.0));
                let uv = if aspect > frame_aspect {
                    let keep = frame_aspect / aspect;
                    Rect::from_min_max(pos2((1.0 - keep) / 2.0, 0.0), pos2((1.0 + keep) / 2.0, 1.0))
                } else {
                    let keep = aspect / frame_aspect;
                    Rect::from_min_max(pos2(0.0, (1.0 - keep) / 2.0), pos2(1.0, (1.0 + keep) / 2.0))
                };
                painter.image(texture.id(), picture, uv, Color32::WHITE);
            }
            None => {
                let failed = thumb.is_some_and(|thumb| thumb.failed);
                paint_icon(
                    &painter,
                    if failed {
                        Icon::Close
                    } else {
                        item.kind.icon()
                    },
                    Rect::from_center_size(picture.center(), vec2(28.0, 28.0)),
                    pal().dim,
                );
            }
        }
        if hovered {
            painter.rect_stroke(
                picture,
                CornerRadius {
                    nw: 4,
                    ne: 4,
                    ..Default::default()
                },
                Stroke::new(2.0, pal().accent),
                egui::StrokeKind::Inside,
            );
            if item.kind.video() {
                painter.circle_filled(picture.center(), 22.0, Color32::from_black_alpha(150));
                paint_icon(
                    &painter,
                    Icon::Play,
                    Rect::from_center_size(picture.center() + vec2(1.5, 0.0), vec2(22.0, 22.0)),
                    Color32::WHITE,
                );
            }
        }
        // The kind, top left.
        let kind = item.kind.name(lang);
        let galley =
            painter.layout_no_wrap(kind.to_owned(), FontId::proportional(12.0), Color32::WHITE);
        let badge = Rect::from_min_size(
            picture.min + vec2(8.0, 8.0),
            vec2(galley.size().x + 32.0, 22.0),
        );
        painter.rect_filled(badge, 11.0, Color32::from_black_alpha(170));
        paint_icon(
            &painter,
            item.kind.icon(),
            Rect::from_center_size(
                pos2(badge.left() + 13.0, badge.center().y),
                vec2(13.0, 13.0),
            ),
            Color32::WHITE,
        );
        painter.galley(
            pos2(
                badge.left() + 24.0,
                badge.center().y - galley.size().y / 2.0,
            ),
            galley,
            Color32::WHITE,
        );
        // The length, bottom right.
        let duration = thumb.and_then(|thumb| thumb.duration);
        if let Some(duration) = duration {
            let galley = painter.layout_no_wrap(
                format_time(duration.as_secs_f64()),
                FontId::proportional(12.0),
                Color32::WHITE,
            );
            let pill = Rect::from_min_size(
                picture.max - galley.size() - vec2(20.0, 14.0),
                galley.size() + vec2(12.0, 6.0),
            );
            painter.rect_filled(pill, 4.0, Color32::from_black_alpha(170));
            painter.galley(pill.min + vec2(6.0, 3.0), galley, Color32::WHITE);
        }
        // The date, then the kind's details.
        let room = rect.width() - 24.0;
        let date = format_date(item.modified, lang);
        let galley = single_line(ui, &date, 14.0, 600.0, pal().bright, room);
        painter.galley(
            pos2(rect.left() + 12.0, picture.bottom() + 10.0),
            galley,
            pal().bright,
        );
        let mut details = vec![format_size(item.size, lang)];
        if let Some(duration) = duration {
            details.insert(0, format_time(duration.as_secs_f64()));
        }
        let galley = single_line(ui, &details.join(" · "), 12.5, 450.0, pal().label, room);
        painter.galley(
            pos2(rect.left() + 12.0, picture.bottom() + 32.0),
            galley,
            pal().label,
        );
        response.on_hover_text(name)
    }

    /// Draws the open viewer over `area`.
    pub fn draw_viewer(&mut self, ui: &mut Ui, area: Rect, cx: &mut Context) {
        let lang = cx.lang;
        let Some(viewer) = &mut self.viewer else {
            return;
        };
        let ctx = ui.ctx().clone();
        let painter = ui.painter_at(area);
        painter.rect_filled(area, 0.0, Color32::from_rgb(8, 6, 12));
        let working = !self.jobs.is_empty();
        // Covers what lies behind, so nothing there reacts.
        let backdrop = ui.interact(area, Id::unique("gallery viewer"), Sense::click());
        let mut close = false;
        let mut toggle_fullscreen = false;
        let mut step = 0;
        let mut action = None;
        // Keys, unless a dialog is open. Read before the buttons, so a
        // focused one does not take Space as a click too.
        if self.confirm.is_none() {
            ui.input_mut(|input| {
                if input.consume_key(egui::Modifiers::NONE, Key::Escape) {
                    if self.fullscreen {
                        toggle_fullscreen = true;
                    } else {
                        close = true;
                    }
                }
                if input.consume_key(egui::Modifiers::NONE, Key::F) {
                    toggle_fullscreen = true;
                }
                if input.consume_key(egui::Modifiers::NONE, Key::PageUp) {
                    step = -1;
                }
                if input.consume_key(egui::Modifiers::NONE, Key::PageDown) {
                    step = 1;
                }
                if input.consume_key(egui::Modifiers::NONE, Key::Delete) {
                    action = Some(3);
                }
                if input.consume_key(egui::Modifiers::COMMAND, Key::C) {
                    action = Some(8);
                }
                if let Shown::Video(player) = &mut viewer.shown {
                    if input.consume_key(egui::Modifiers::NONE, Key::X) {
                        action = Some(7);
                    }
                    // The clip starts and ends where the video is, as in
                    // video editors.
                    let at = player.position();
                    if input.consume_key(egui::Modifiers::NONE, Key::I) {
                        let end = viewer.cut.map_or(f64::MAX, |(_, end)| end);
                        viewer.cut = Some((at, end.max(at + 0.5)));
                    }
                    if input.consume_key(egui::Modifiers::NONE, Key::O) {
                        let start = viewer.cut.map_or(0.0, |(start, _)| start);
                        viewer.cut = Some((start.min((at - 0.5).max(0.0)), at));
                    }
                    if input.consume_key(egui::Modifiers::NONE, Key::Space)
                        || input.consume_key(egui::Modifiers::NONE, Key::K)
                    {
                        player.toggle();
                    }
                    let jump = if input.consume_key(egui::Modifiers::NONE, Key::ArrowLeft) {
                        -5.0
                    } else if input.consume_key(egui::Modifiers::NONE, Key::ArrowRight) {
                        5.0
                    } else {
                        0.0
                    };
                    if jump != 0.0 {
                        let to = player.position() + jump;
                        player.seek(to);
                    }
                } else {
                    if input.consume_key(egui::Modifiers::NONE, Key::ArrowLeft) {
                        step = -1;
                    }
                    if input.consume_key(egui::Modifiers::NONE, Key::ArrowRight) {
                        step = 1;
                    }
                }
            });
        }

        // Takes a finished picture or updates the video.
        let mut repaint = None;
        match &mut viewer.shown {
            Shown::Image {
                loading,
                texture,
                size,
                error,
            } => {
                if let Some(receive) = loading {
                    match receive.try_recv() {
                        Ok(Ok(picture)) => {
                            *size = Some([picture.width, picture.height]);
                            *texture = Some(ctx.load_texture(
                                "gallery picture",
                                picture.into_image(),
                                egui::TextureOptions::LINEAR,
                            ));
                            *loading = None;
                        }
                        Ok(Err(message)) => {
                            *error = Some(message);
                            *loading = None;
                        }
                        Err(mpsc::TryRecvError::Empty) => {
                            repaint = Some(Duration::from_millis(30));
                        }
                        Err(mpsc::TryRecvError::Disconnected) => *loading = None,
                    }
                }
            }
            Shown::Video(player) => {
                player.set_volume(self.volume, self.muted);
                repaint = player.update(&ctx);
            }
        }

        let moved = ui.input(|input| {
            input.pointer.delta() != egui::Vec2::ZERO || input.pointer.any_pressed()
        });
        if moved {
            viewer.last_motion = Instant::now();
        }
        let playing = matches!(&viewer.shown, Shown::Video(player) if player.playing());
        let idle = self.fullscreen && playing && viewer.last_motion.elapsed() >= IDLE;
        if self.fullscreen && playing && !idle {
            let left = IDLE.saturating_sub(viewer.last_motion.elapsed());
            repaint = Some(repaint.map_or(left, |at| at.min(left)));
        }
        if let Some(after) = repaint {
            ctx.request_repaint_after(after);
        }

        let video = viewer.item.kind.video();
        let top = Rect::from_min_size(area.min, vec2(area.width(), BAR));
        let bottom = Rect::from_min_max(pos2(area.left(), area.bottom() - CONTROLS), area.max);
        // The clip being cut has a bar of its own above the controls.
        let cut_bar = (video && viewer.cut.is_some()).then(|| {
            Rect::from_min_max(
                pos2(area.left(), bottom.top() - BAR),
                pos2(area.right(), bottom.top()),
            )
        });
        let media = if self.fullscreen {
            area
        } else {
            Rect::from_min_max(
                pos2(area.left(), top.bottom()),
                pos2(
                    area.right(),
                    match cut_bar {
                        Some(bar) => bar.top(),
                        None if video => bottom.top(),
                        None => area.bottom(),
                    },
                ),
            )
            .shrink(8.0)
        };

        // The picture, as large as fits.
        let (texture, size, message) = match &viewer.shown {
            Shown::Image {
                texture,
                size,
                error,
                ..
            } => (
                texture.as_ref().map(egui::TextureHandle::id),
                size.map(|[w, h]| vec2(w as f32, h as f32)),
                error.clone(),
            ),
            Shown::Video(player) => (
                player.texture().map(egui::TextureHandle::id),
                player
                    .info()
                    .map(|info| vec2(info.width as f32, info.height as f32)),
                player.error(),
            ),
        };
        if let (Some(texture), Some(size)) = (texture, size) {
            let scale = (media.width() / size.x).min(media.height() / size.y);
            let rect = Rect::from_center_size(media.center(), size * scale);
            painter.image(
                texture,
                rect,
                Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)),
                Color32::WHITE,
            );
        } else if let Some(message) = &message {
            let galley = ui.painter().layout(
                format!(
                    "{}\n{message}",
                    lang.text(
                        "This file could not be opened.",
                        "Não foi possível abrir este arquivo."
                    )
                ),
                FontId::proportional(14.0),
                pal().label,
                media.width() - 40.0,
            );
            painter.galley(media.center() - galley.size() / 2.0, galley, pal().label);
        } else {
            painter.text(
                media.center(),
                Align2::CENTER_CENTER,
                lang.text("Loading…", "Carregando…"),
                FontId::proportional(14.0),
                pal().label,
            );
        }

        let show_bars = !idle;
        if show_bars {
            // The top bar: back, the file, and what to do with it.
            painter.rect_filled(
                top,
                0.0,
                Color32::from_black_alpha(if self.fullscreen { 170 } else { 0 }),
            );
            let back = Rect::from_min_size(top.min + vec2(10.0, 8.0), vec2(120.0, 36.0));
            if text_button(ui, back, Icon::ChevronLeft, lang.text("Gallery", "Galeria")).clicked() {
                close = true;
            }
            let title = format!(
                "{} · {}",
                viewer.item.kind.name(lang),
                format_date(viewer.item.modified, lang)
            );
            let mut x = top.right() - 10.0;
            let mut buttons = vec![
                (
                    Icon::Trash,
                    lang.text("Move to the Recycle Bin", "Mover para a Lixeira"),
                    3,
                ),
                (
                    Icon::OpenExternal,
                    lang.text("Open in the default app", "Abrir no app padrão"),
                    2,
                ),
                (
                    Icon::Folder,
                    lang.text("Show in File Explorer", "Mostrar no Explorer"),
                    1,
                ),
            ];
            if video {
                buttons.insert(
                    0,
                    (
                        Icon::Scissors,
                        lang.text("Cut a clip · X", "Cortar um trecho · X"),
                        7,
                    ),
                );
            } else {
                buttons.insert(
                    0,
                    (
                        Icon::Copy,
                        lang.text(
                            "Copy to the clipboard · Ctrl+C",
                            "Copiar para a área de transferência · Ctrl+C",
                        ),
                        8,
                    ),
                );
                buttons.insert(
                    0,
                    if self.fullscreen {
                        (
                            Icon::ExitFullscreen,
                            lang.text("Exit fullscreen · F", "Sair da tela cheia · F"),
                            4,
                        )
                    } else {
                        (
                            Icon::Fullscreen,
                            lang.text("Fullscreen · F", "Tela cheia · F"),
                            4,
                        )
                    },
                );
            }
            buttons.push((
                Icon::ChevronRight,
                lang.text("Older · Page Down", "Mais antigo · Page Down"),
                6,
            ));
            buttons.push((
                Icon::ChevronLeft,
                lang.text("Newer · Page Up", "Mais recente · Page Up"),
                5,
            ));
            for (icon, tip, code) in buttons {
                x -= 36.0;
                let rect = Rect::from_min_size(pos2(x, top.top() + 8.0), vec2(36.0, 36.0));
                let enabled = match code {
                    5 => has_neighbour(&self.items, self.filter, &viewer.item, -1),
                    6 => has_neighbour(&self.items, self.filter, &viewer.item, 1),
                    _ => true,
                };
                if icon_button(ui, rect, icon, tip, enabled).clicked() {
                    action = Some(code);
                }
                x -= if code == 1 || code == 6 { 14.0 } else { 4.0 };
            }
            let galley = single_line(
                ui,
                &title,
                15.0,
                600.0,
                pal().bright,
                (x - back.right() - 24.0).max(10.0),
            );
            painter.galley(
                pos2(back.right() + 14.0, top.center().y - galley.size().y / 2.0),
                galley,
                pal().bright,
            );
        }

        if video
            && show_bars
            && let Shown::Video(player) = &mut viewer.shown
        {
            painter.rect_filled(
                bottom,
                0.0,
                Color32::from_black_alpha(if self.fullscreen { 170 } else { 0 }),
            );
            let duration = player
                .info()
                .map_or(0.0, |info| info.duration.as_secs_f64());
            let position = viewer.dragging.unwrap_or_else(|| player.position());
            let y = bottom.center().y;
            let play = Rect::from_center_size(pos2(bottom.left() + 32.0, y), vec2(40.0, 40.0));
            let (icon, tip) = if player.playing() {
                (Icon::Pause, lang.text("Pause · Space", "Pausar · Espaço"))
            } else {
                (Icon::Play, lang.text("Play · Space", "Reproduzir · Espaço"))
            };
            if icon_button(ui, play, icon, tip, true).clicked() {
                player.toggle();
            }
            let full = Rect::from_center_size(pos2(bottom.right() - 30.0, y), vec2(36.0, 36.0));
            let (icon, tip) = if self.fullscreen {
                (
                    Icon::ExitFullscreen,
                    lang.text("Exit fullscreen · F", "Sair da tela cheia · F"),
                )
            } else {
                (
                    Icon::Fullscreen,
                    lang.text("Fullscreen · F", "Tela cheia · F"),
                )
            };
            if icon_button(ui, full, icon, tip, true).clicked() {
                toggle_fullscreen = true;
            }
            let volume_track =
                Rect::from_center_size(pos2(full.left() - 66.0, y), vec2(90.0, 20.0));
            let mute =
                Rect::from_center_size(pos2(volume_track.left() - 22.0, y), vec2(34.0, 34.0));
            let (icon, tip) = if self.muted || self.volume == 0.0 {
                (Icon::Muted, lang.text("Unmute", "Ativar som"))
            } else {
                (Icon::Audio, lang.text("Mute", "Silenciar"))
            };
            if icon_button(ui, mute, icon, tip, true).clicked() {
                self.muted = !self.muted;
            }
            if let Some(volume) = track(
                ui,
                volume_track,
                "gallery volume",
                f64::from(self.volume),
                1.0,
                lang.text("Volume", "Volume"),
            )
            .1
            {
                self.volume = volume as f32;
                self.muted = false;
            }
            let time = format!("{} / {}", format_time(position), format_time(duration));
            let galley =
                ui.painter()
                    .layout_no_wrap(time, FontId::proportional(13.0), pal().bright);
            let time_x = play.right() + 12.0;
            painter.galley(
                pos2(time_x, y - galley.size().y / 2.0),
                galley.clone(),
                pal().bright,
            );
            let seek = Rect::from_min_max(
                pos2(time_x + galley.size().x + 18.0, y - 10.0),
                pos2(mute.left() - 18.0, y + 10.0),
            );
            let (response, value) = track(
                ui,
                seek,
                "gallery seek",
                position,
                duration.max(0.001),
                lang.text("Position", "Posição"),
            );
            if let Some(value) = value {
                viewer.dragging = Some(value);
                if response.dragged() || response.clicked() || response.drag_started() {
                    player.seek(value);
                }
            }
            if response.drag_stopped() || (viewer.dragging.is_some() && !response.dragged()) {
                viewer.dragging = None;
            }
            // The clip over the seek bar.
            if let Some((start, end)) = viewer.cut {
                let x = |time: f64| {
                    seek.left() + seek.width() * (time / duration.max(0.001)).clamp(0.0, 1.0) as f32
                };
                let span = Rect::from_min_max(
                    pos2(x(start), seek.center().y - 7.0),
                    pos2(x(end.min(duration)), seek.center().y + 7.0),
                );
                painter.rect_filled(span, 3.0, pal().accent.gamma_multiply(0.35));
                painter.rect_stroke(
                    span,
                    3.0,
                    egui::Stroke::new(1.5, pal().accent),
                    egui::StrokeKind::Inside,
                );
            }
            if let (Some(bar), Some((start, end))) = (cut_bar, viewer.cut) {
                let end = end.min(duration);
                painter.rect_filled(
                    bar,
                    0.0,
                    Color32::from_black_alpha(if self.fullscreen { 170 } else { 0 }),
                );
                let y = bar.center().y;
                let mut x = bar.left() + 12.0;
                let mut button = |ui: &mut Ui, label: &str, width: f32, primary: bool| {
                    let rect = Rect::from_min_size(pos2(x, y - 17.0), vec2(width, 34.0));
                    x += width + 8.0;
                    plain_button(ui, rect, label, primary).clicked()
                };
                if button(
                    ui,
                    lang.text("Start here · I", "Início aqui · I"),
                    130.0,
                    false,
                ) {
                    viewer.cut = Some((position.min((end - 0.5).max(0.0)), end));
                }
                if button(ui, lang.text("End here · O", "Fim aqui · O"), 120.0, false) {
                    viewer.cut = Some((start, position.max(start + 0.5)));
                }
                let label = format!(
                    "{} – {} · {}",
                    format_time(start),
                    format_time(end),
                    format_time((end - start).max(0.0))
                );
                let galley =
                    ui.painter()
                        .layout_no_wrap(label, FontId::proportional(13.0), pal().bright);
                painter.galley(
                    pos2(x + 4.0, y - galley.size().y / 2.0),
                    galley,
                    pal().bright,
                );
                let save =
                    Rect::from_min_size(pos2(bar.right() - 252.0, y - 17.0), vec2(140.0, 34.0));
                let cancel =
                    Rect::from_min_size(pos2(bar.right() - 104.0, y - 17.0), vec2(92.0, 34.0));
                let save_label = if working {
                    lang.text("Saving…", "Salvando…")
                } else {
                    lang.text("Save the clip", "Salvar o trecho")
                };
                if plain_button(ui, save, save_label, true).clicked() && !working {
                    action = Some(9);
                }
                if plain_button(ui, cancel, lang.text("Cancel", "Cancelar"), false).clicked() {
                    viewer.cut = None;
                }
            }
        }
        // What a cut or a copy said, over the picture.
        if let Some((message, warning)) = &self.message {
            let galley = ui.painter().layout(
                message.clone(),
                FontId::proportional(13.0),
                if *warning {
                    crate::ui::WARN
                } else {
                    pal().bright
                },
                media.width() - 40.0,
            );
            let rect = Rect::from_center_size(
                pos2(
                    media.center().x,
                    media.bottom() - 24.0 - galley.size().y / 2.0,
                ),
                galley.size() + vec2(24.0, 14.0),
            );
            painter.rect_filled(rect, 8.0, Color32::from_black_alpha(190));
            painter.galley(rect.min + vec2(12.0, 7.0), galley, pal().bright);
        }

        // The picture itself: a click plays or pauses, a double click
        // switches fullscreen.
        if backdrop.double_clicked() {
            toggle_fullscreen = true;
        } else if backdrop.clicked()
            && let Shown::Video(player) = &mut viewer.shown
        {
            player.toggle();
        }

        let path = viewer.item.path.clone();
        match action {
            Some(1) => {
                if let Err(error) = shell::show_in_folder(&path) {
                    self.message = Some((format!("{error:#}"), true));
                }
            }
            Some(2) => {
                if let Shown::Video(player) = &mut viewer.shown {
                    player.pause();
                }
                if let Err(error) = shell::open(&path) {
                    self.message = Some((format!("{error:#}"), true));
                }
            }
            Some(3) => {
                if let Shown::Video(player) = &mut viewer.shown {
                    player.pause();
                }
                self.confirm = Some(path.clone());
            }
            Some(4) => toggle_fullscreen = true,
            Some(5) => step = -1,
            Some(6) => step = 1,
            Some(7) => {
                if let Shown::Video(player) = &mut viewer.shown {
                    // A clip of ten seconds from where the video is, to
                    // move from there.
                    let at = player.position();
                    viewer.cut = match viewer.cut {
                        Some(_) => None,
                        None => Some((at, at + 10.0)),
                    };
                }
            }
            Some(8) if !video => {
                let done = lang
                    .text(
                        "Copied to the clipboard",
                        "Copiado para a área de transferência",
                    )
                    .to_owned();
                self.jobs.push(job(move || {
                    crate::clipboard::copy_png(&path)
                        .map(|()| done)
                        .map_err(|error| format!("{error:#}"))
                }));
            }
            Some(9) => {
                if let (Some((start, end)), Shown::Video(player)) = (viewer.cut, &mut viewer.shown)
                {
                    player.pause();
                    let duration = player
                        .info()
                        .map_or(end, |info| info.duration.as_secs_f64());
                    let saved = lang.text("Clip saved", "Trecho salvo").to_owned();
                    self.jobs.push(job(move || {
                        crate::record::trim::trim(&path, start, end.min(duration))
                            .map(|cut| {
                                format!(
                                    "{saved}: {}",
                                    cut.file_name().unwrap_or_default().to_string_lossy()
                                )
                            })
                            .map_err(|error| format!("{error:#}"))
                    }));
                    viewer.cut = None;
                }
            }
            _ => {}
        }
        if step != 0
            && let Some(item) = self.neighbour(step)
        {
            self.open(item, &cx.output);
        }
        if toggle_fullscreen {
            let on = !self.fullscreen;
            self.set_fullscreen(on, cx);
        }
        if close {
            self.close_viewer(cx);
        }
        self.confirm_delete(&ctx, cx);
    }

    /// The dialog that asks before a file goes to the Recycle Bin.
    fn confirm_delete(&mut self, ctx: &egui::Context, cx: &mut Context) {
        let lang = cx.lang;
        let Some(path) = self.confirm.clone() else {
            return;
        };
        let name = path
            .file_name()
            .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
        let mut answer = None;
        let modal = egui::Modal::new(Id::unique("gallery delete"))
            .backdrop_color(Color32::from_black_alpha(150))
            .frame(
                egui::Frame::new()
                    .fill(pal().popup)
                    .corner_radius(6)
                    .inner_margin(egui::Margin::same(22)),
            )
            .show(ctx, |ui| {
                ui.set_width(380.0);
                ui.label(
                    text(
                        lang.text("Move to the Recycle Bin?", "Mover para a Lixeira?"),
                        17.0,
                        650.0,
                    )
                    .color(pal().bright),
                );
                ui.add_space(8.0);
                ui.add(egui::Label::new(text(&name, 13.5, 450.0).color(pal().label)).wrap());
                ui.add_space(4.0);
                ui.add(
                    egui::Label::new(
                        text(
                            lang.text(
                                "You can restore it from the Recycle Bin.",
                                "Você pode restaurá-lo pela Lixeira.",
                            ),
                            13.0,
                            400.0,
                        )
                        .color(pal().dim),
                    )
                    .wrap(),
                );
                ui.add_space(18.0);
                ui.horizontal(|ui| {
                    let (row, _) = ui.allocate_exact_size(vec2(380.0, 36.0), Sense::hover());
                    let confirm = Rect::from_min_max(pos2(row.right() - 170.0, row.top()), row.max);
                    let cancel = Rect::from_min_max(
                        pos2(confirm.left() - 110.0, row.top()),
                        pos2(confirm.left() - 10.0, row.bottom()),
                    );
                    if plain_button(ui, cancel, lang.text("Cancel", "Cancelar"), false).clicked() {
                        answer = Some(false);
                    }
                    if plain_button(
                        ui,
                        confirm,
                        lang.text("Move to Recycle Bin", "Mover para a Lixeira"),
                        true,
                    )
                    .clicked()
                    {
                        answer = Some(true);
                    }
                });
                if ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, Key::Enter)) {
                    answer = Some(true);
                }
            });
        if modal.should_close() && answer.is_none() {
            answer = Some(false);
        }
        let Some(confirmed) = answer else { return };
        self.confirm = None;
        if !confirmed {
            return;
        }
        // The next file to show, once this one is gone.
        let next = self.neighbour(1).or_else(|| self.neighbour(-1));
        // A playing video holds its file open.
        if self
            .viewer
            .as_ref()
            .is_some_and(|viewer| viewer.item.path == path)
        {
            self.viewer = None;
        }
        match shell::trash(&path) {
            Ok(()) => {
                self.items.retain(|item| item.path != path);
                self.thumbs.remove(&path);
                self.message = Some((
                    format!(
                        "{} {name}",
                        lang.text("Moved to the Recycle Bin:", "Movido para a Lixeira:")
                    ),
                    false,
                ));
                match next {
                    Some(item) => self.open(item, &cx.output),
                    None => self.close_viewer(cx),
                }
            }
            Err(error) => {
                self.message = Some((format!("{error:#}"), true));
                self.close_viewer(cx);
            }
        }
    }
}

/// Whether there is an item `step` places from `current` among those
/// `filter` shows.
fn has_neighbour(items: &[Item], filter: Filter, current: &Item, step: isize) -> bool {
    let shown: Vec<&Item> = items
        .iter()
        .filter(|item| filter.admits(item.kind))
        .collect();
    shown
        .iter()
        .position(|item| item.path == current.path)
        .and_then(|index| index.checked_add_signed(step))
        .is_some_and(|index| index < shown.len())
}

fn single_line(
    ui: &Ui,
    value: &str,
    size: f32,
    weight: f32,
    color: Color32,
    width: f32,
) -> Arc<egui::Galley> {
    egui::WidgetText::from(text(value, size, weight).color(color)).into_galley(
        ui,
        Some(egui::TextWrapMode::Truncate),
        width.max(1.0),
        egui::FontSelection::Default,
    )
}

fn focus_ring(ui: &Ui, response: &Response, rect: Rect, radius: f32) {
    if response.has_focus() {
        ui.painter().rect_stroke(
            rect.expand(2.0),
            radius + 2.0,
            Stroke::new(2.0, pal().accent),
            egui::StrokeKind::Outside,
        );
    }
}

/// A filter pill, in the accent while chosen.
fn chip(ui: &mut Ui, label: &str, active: bool) -> Response {
    let galley =
        ui.painter()
            .layout_no_wrap(label.to_owned(), FontId::proportional(13.5), pal().bright);
    let size = vec2(galley.size().x + 28.0, 34.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response
        .widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, active, label));
    let fill = if active {
        pal().accent_tint
    } else if response.hovered() {
        pal().button_hover
    } else {
        pal().button
    };
    ui.painter().rect_filled(rect, 17.0, fill);
    if active {
        ui.painter().rect_stroke(
            rect,
            17.0,
            Stroke::new(1.5, pal().accent),
            egui::StrokeKind::Inside,
        );
    }
    focus_ring(ui, &response, rect, 17.0);
    let color = if active { pal().accent } else { pal().bright };
    ui.painter().galley(
        rect.center() - galley.size() / 2.0,
        ui.painter()
            .layout_no_wrap(label.to_owned(), FontId::proportional(13.5), color),
        color,
    );
    response
}

/// A round icon button named on hover.
fn icon_button(ui: &mut Ui, rect: Rect, icon: Icon, tip: &str, enabled: bool) -> Response {
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let response = ui.interact(rect, Id::unique(("gallery icon", tip)), sense);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, tip));
    if enabled && response.hovered() {
        ui.painter()
            .rect_filled(rect, 6.0, Color32::from_white_alpha(28));
    }
    focus_ring(ui, &response, rect, 6.0);
    let color = if enabled { Color32::WHITE } else { pal().dim };
    paint_icon(ui.painter(), icon, rect.shrink(rect.width() * 0.24), color);
    response.on_hover_text(tip)
}

/// An icon with a label beside it, such as the way back to the grid.
fn text_button(ui: &mut Ui, rect: Rect, icon: Icon, label: &str) -> Response {
    let response = ui.interact(
        rect,
        Id::unique(("gallery text button", label)),
        Sense::click(),
    );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
    if response.hovered() {
        ui.painter()
            .rect_filled(rect, 6.0, Color32::from_white_alpha(28));
    }
    focus_ring(ui, &response, rect, 6.0);
    paint_icon(
        ui.painter(),
        icon,
        Rect::from_center_size(pos2(rect.left() + 18.0, rect.center().y), vec2(18.0, 18.0)),
        Color32::WHITE,
    );
    ui.painter().text(
        pos2(rect.left() + 34.0, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(14.5),
        Color32::WHITE,
    );
    response
}

/// A dialog button: the accent for the main answer.
fn plain_button(ui: &mut Ui, rect: Rect, label: &str, primary: bool) -> Response {
    let response = ui.interact(rect, Id::unique(("gallery dialog", label)), Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
    let (fill, color) = match (primary, response.hovered()) {
        (true, false) => (pal().accent, pal().on_accent),
        (true, true) => (pal().accent_hover, pal().on_accent),
        (false, false) => (pal().button, pal().bright),
        (false, true) => (pal().button_hover, pal().bright),
    };
    ui.painter().rect_filled(rect, 4.0, fill);
    focus_ring(ui, &response, rect, 4.0);
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        label,
        FontId::proportional(14.0),
        color,
    );
    response
}

/// A horizontal track from 0 to `max` with a knob at `value`. Returns the
/// value under the pointer while it is pressed or dragged.
fn track(
    ui: &mut Ui,
    rect: Rect,
    salt: &str,
    value: f64,
    max: f64,
    label: &str,
) -> (Response, Option<f64>) {
    let response = ui.interact(rect, Id::unique(salt), Sense::click_and_drag());
    response.widget_info(|| egui::WidgetInfo::slider(true, value, label));
    let line = Rect::from_min_max(
        pos2(rect.left(), rect.center().y - 2.0),
        pos2(rect.right(), rect.center().y + 2.0),
    );
    let fraction = (value / max).clamp(0.0, 1.0) as f32;
    let knob = pos2(line.left() + line.width() * fraction, line.center().y);
    ui.painter()
        .rect_filled(line, 2.0, Color32::from_white_alpha(60));
    ui.painter().rect_filled(
        Rect::from_min_max(line.min, pos2(knob.x, line.bottom())),
        2.0,
        pal().accent,
    );
    let active = response.hovered() || response.dragged();
    ui.painter()
        .circle_filled(knob, if active { 7.0 } else { 5.5 }, Color32::WHITE);
    focus_ring(ui, &response, rect, 4.0);
    let mut picked = None;
    if (response.dragged() || response.clicked() || response.is_pointer_button_down_on())
        && let Some(pointer) = response.interact_pointer_pos()
    {
        let fraction = ((pointer.x - line.left()) / line.width().max(1.0)).clamp(0.0, 1.0);
        picked = Some(f64::from(fraction) * max);
    }
    if response.has_focus() {
        let step = max / 20.0;
        ui.input_mut(|input| {
            if input.consume_key(egui::Modifiers::NONE, Key::ArrowLeft) {
                picked = Some((value - step).max(0.0));
            }
            if input.consume_key(egui::Modifiers::NONE, Key::ArrowRight) {
                picked = Some((value + step).min(max));
            }
        });
    }
    (response, picked)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_are_told_apart_by_name_and_extension() {
        assert_eq!(
            kind_of(Path::new("a/PlayPort 2026.png")),
            Some(Kind::Screenshot)
        );
        assert_eq!(kind_of(Path::new("a/shot.PNG")), Some(Kind::Screenshot));
        assert_eq!(
            kind_of(Path::new("a/PlayPort Replay 2026-12-06 17-30-00.mp4")),
            Some(Kind::Replay)
        );
        assert_eq!(
            kind_of(Path::new("a/PlayPort 2026-12-06 17-30-00.mp4")),
            Some(Kind::Recording)
        );
        assert_eq!(kind_of(Path::new("a/notes.txt")), None);
    }

    #[test]
    fn scan_lists_each_file_once_newest_first() -> anyhow::Result<()> {
        let pictures = tempfile::tempdir()?;
        let videos = tempfile::tempdir()?;
        let old = SystemTime::now() - Duration::from_secs(3600);
        let write = |path: PathBuf, age: Option<SystemTime>| -> anyhow::Result<()> {
            std::fs::write(&path, b"x")?;
            if let Some(time) = age {
                std::fs::File::options()
                    .write(true)
                    .open(&path)?
                    .set_modified(time)?;
            }
            Ok(())
        };
        write(pictures.path().join("PlayPort a.png"), Some(old))?;
        write(videos.path().join("PlayPort Replay b.mp4"), None)?;
        write(
            videos.path().join("PlayPort c.mp4"),
            Some(old - Duration::from_secs(60)),
        )?;
        write(videos.path().join("notes.txt"), None)?;
        // A video in the pictures folder is not a screenshot.
        write(pictures.path().join("stray.mp4"), None)?;
        // The replay and recording folders are often the same.
        let items = scan(pictures.path(), &[videos.path(), videos.path()]);
        let kinds: Vec<Kind> = items.iter().map(|item| item.kind).collect();
        assert_eq!(kinds, [Kind::Replay, Kind::Screenshot, Kind::Recording]);
        Ok(())
    }

    #[test]
    fn times_and_sizes_read_naturally() {
        assert_eq!(format_time(0.0), "0:00");
        assert_eq!(format_time(65.9), "1:05");
        assert_eq!(format_time(3723.0), "1:02:03");
        assert_eq!(format_size(850_000, Language::English), "850 KB");
        assert_eq!(format_size(45_200_000, Language::English), "45 MB");
        assert_eq!(format_size(1_250_000_000, Language::Portuguese), "1,2 GB");
    }

    #[test]
    fn pictures_shrink_to_fit_and_keep_their_shape() {
        let picture = Picture {
            width: 1920,
            height: 1080,
            pixels: vec![Color32::from_rgb(10, 20, 30); 1920 * 1080],
        };
        let small = picture.fit(THUMB_W, THUMB_H);
        assert_eq!((small.width, small.height), (384, 216));
        assert!(
            small
                .pixels
                .iter()
                .all(|p| *p == Color32::from_rgb(10, 20, 30))
        );
        let tall = Picture {
            width: 100,
            height: 400,
            pixels: vec![Color32::BLACK; 40_000],
        };
        let fitted = tall.fit(384, 216);
        assert_eq!((fitted.width, fitted.height), (54, 216));
    }
}
