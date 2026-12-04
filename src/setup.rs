use std::{
    env, fs,
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::{
    audio,
    capture::{self, DeviceModes, profile_mode_key},
    video::Packing,
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profile {
    pub video_device: String,
    pub video_mode: String,
    pub audio_input: Option<String>,
    pub audio_output: Option<String>,
    #[serde(default)]
    pub mix: audio::Mix,
    pub auto_open: bool,
}

impl Profile {
    pub fn same_video(&self, other: &Self) -> bool {
        self.video_device == other.video_device && self.video_mode == other.video_mode
    }

    pub fn same_audio(&self, other: &Self) -> bool {
        self.audio_input == other.audio_input && self.audio_output == other.audio_output
    }

    pub fn path() -> Result<PathBuf> {
        #[cfg(target_os = "macos")]
        let directory = env::home_dir()
            .context("home directory is unavailable")?
            .join("Library/Application Support");
        #[cfg(target_os = "windows")]
        let directory =
            PathBuf::from(env::var_os("LOCALAPPDATA").context("LOCALAPPDATA is unavailable")?);
        Ok(directory.join("PlayPort/profile.json"))
    }

    pub fn load(path: &Path) -> Result<Option<Self>> {
        let bytes = match fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        let mut profile: Self = serde_json::from_slice(&bytes)?;
        profile.mix.volume = profile.mix.volume.min(100);
        Ok(Some(profile))
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        let directory = path
            .parent()
            .filter(|path| !path.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(directory)?;
        let mut file = tempfile::NamedTempFile::new_in(directory)?;
        serde_json::to_writer_pretty(&mut file, self)?;
        writeln!(file)?;
        file.as_file().sync_all()?;
        file.persist(path)?;
        Ok(())
    }

    pub fn audio_options(&self) -> Result<Option<audio::Options>> {
        if self.audio_input.is_none() && self.audio_output.is_none() {
            return Ok(None);
        }
        Ok(Some(audio::Options {
            input: audio::Endpoint::parse(self.audio_input.as_deref().unwrap_or("default"))?,
            output: audio::Endpoint::parse(self.audio_output.as_deref().unwrap_or("default"))?,
            alternate: None,
            mix: self.mix,
            exercise: false,
            bypass: false,
            delay_ms: 0,
        }))
    }
}

#[derive(Debug)]
pub struct Catalog {
    pub video: Vec<DeviceModes>,
    pub audio: Option<AudioCatalog>,
    messages: Vec<String>,
}

#[derive(Debug)]
pub struct AudioCatalog {
    inputs: Vec<(String, String)>,
    outputs: Vec<(String, String)>,
    messages: Vec<String>,
}

impl Catalog {
    pub fn load_video(active: Option<&DeviceModes>) -> Self {
        let mut messages = Vec::new();
        let video = capture::catalog(active).unwrap_or_else(|error| {
            crate::diagnostics::event(
                "setup",
                format_args!("Video inputs are unavailable: {error:#}"),
            );
            messages.push(format!("Video inputs are unavailable · {error:#}"));
            Vec::new()
        });
        Self {
            video,
            audio: None,
            messages,
        }
    }
}

impl AudioCatalog {
    pub fn load() -> Self {
        let mut messages = Vec::new();
        let mut endpoints = |input| {
            let mut available = vec![("default".into(), "System default".into())];
            match audio::catalog(input) {
                Ok(devices) => available.extend(devices),
                Err(error) => {
                    let direction = if input { "input" } else { "output" };
                    crate::diagnostics::event(
                        "audio",
                        format_args!("Could not enumerate {direction} devices: {error:#}"),
                    );
                    messages.push(format!("Audio devices are unavailable · {error:#}"));
                }
            }
            available
        };
        let inputs = endpoints(true);
        let outputs = endpoints(false);
        Self {
            inputs,
            outputs,
            messages,
        }
    }
}

pub struct Setup {
    pub catalog: Option<Catalog>,
    pub start: Option<(Profile, bool)>,
    pub refresh: bool,
    pub cancel: bool,
    pub allow_cancel: bool,
    pub message: Option<String>,
    video_id: String,
    mode_key: String,
    input_id: String,
    output_id: String,
    use_audio: bool,
    mix: audio::Mix,
    auto_open: bool,
}

impl Setup {
    pub fn new(profile: Option<&Profile>, message: Option<String>) -> Self {
        Self {
            catalog: None,
            start: None,
            refresh: false,
            cancel: false,
            allow_cancel: false,
            message,
            video_id: profile.map(|p| p.video_device.clone()).unwrap_or_default(),
            mode_key: profile.map(|p| p.video_mode.clone()).unwrap_or_default(),
            input_id: profile
                .and_then(|p| p.audio_input.clone())
                .unwrap_or_else(|| "default".into()),
            output_id: profile
                .and_then(|p| p.audio_output.clone())
                .unwrap_or_else(|| "default".into()),
            use_audio: profile.is_some_and(|p| p.audio_input.is_some() || p.audio_output.is_some()),
            mix: profile.map(|p| p.mix).unwrap_or_default(),
            auto_open: profile.is_none_or(|p| p.auto_open),
        }
    }

    pub fn restore(&mut self, catalog: Catalog, auto: bool) {
        self.catalog = Some(catalog);
        if auto {
            if let Some(selection) = self.selection() {
                self.start = Some(selection);
            } else {
                self.message =
                    Some("The saved input or mode is unavailable. Choose a configuration.".into());
            }
        }
    }

    fn selection(&self) -> Option<(Profile, bool)> {
        let device = self
            .catalog
            .as_ref()?
            .video
            .iter()
            .find(|device| device.id == self.video_id)?;
        let mode = device.modes.iter().find(|mode| {
            mode.color.hdr_transfer().is_none() && profile_mode_key(mode) == self.mode_key
        })?;
        Some((
            Profile {
                video_device: self.video_id.clone(),
                video_mode: self.mode_key.clone(),
                audio_input: self.use_audio.then(|| self.input_id.clone()),
                audio_output: self.use_audio.then(|| self.output_id.clone()),
                mix: self.mix,
                auto_open: self.auto_open,
            },
            mode.packing == Packing::P010,
        ))
    }

    pub fn draw(&mut self, ui: &mut egui::Ui, logo: &egui::TextureHandle) {
        ui.vertical_centered(|ui| {
            crate::ui::logo(ui, logo, 62.0);
            ui.label(egui::RichText::new("PlayPort").size(35.0).strong());
            ui.weak("Configure your capture preview");
        });
        ui.add_space(8.0);
        let width = ui.available_width();
        crate::ui::panel(18).show(ui, |ui| {
            ui.set_width((width - 38.0).max(1.0));
            ui.spacing_mut().item_spacing.y = 5.0;
            if let Some(message) = &self.message {
                let warning = egui::RichText::new(message).color(ui.visuals().warn_fg_color);
                ui.add(egui::Label::new(warning).selectable(true).wrap());
                ui.separator();
            }
            self.draw_inputs(ui);
        });
        ui.horizontal_wrapped(|ui| {
            if self.allow_cancel && ui.button("Back to preview").clicked() {
                self.cancel = true;
            }
            if ui
                .add_enabled(self.catalog.is_some(), egui::Button::new("Refresh devices"))
                .clicked()
            {
                self.refresh = true;
            }
            #[cfg(target_os = "windows")]
            if let Some(path) = crate::diagnostics::path() {
                if ui
                    .button("Copy diagnostics log path")
                    .on_hover_text(path.to_string_lossy())
                    .clicked()
                {
                    ui.ctx().copy_text(path.to_string_lossy().into_owned());
                }
            } else {
                ui.weak("Could not create a diagnostics log.");
            }
        });
    }

    fn draw_inputs(&mut self, ui: &mut egui::Ui) {
        ui.heading("Video");
        let Some(catalog) = &self.catalog else {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Looking for devices…");
            });
            return;
        };
        for message in &catalog.messages {
            ui.weak(message);
        }
        ui.weak("Capture device");
        let previous = self.video_id.clone();
        choose(
            ui,
            "setup video",
            &mut self.video_id,
            catalog
                .video
                .iter()
                .map(|entry| (entry.id.as_str(), entry.name.as_str())),
        );
        if self.video_id != previous {
            self.mode_key.clear();
        }
        if let Some(device) = catalog
            .video
            .iter()
            .find(|device| device.id == self.video_id)
        {
            let modes: Vec<_> = device
                .modes
                .iter()
                .filter(|mode| mode.color.hdr_transfer().is_none())
                .map(|mode| (profile_mode_key(mode), mode.to_string()))
                .collect();
            ui.weak("Video mode");
            if modes.is_empty() {
                ui.weak("No SDR mode available.");
            } else {
                choose(
                    ui,
                    "setup mode",
                    &mut self.mode_key,
                    modes
                        .iter()
                        .map(|(id, label)| (id.as_str(), label.as_str())),
                );
            }
        }
        ui.add_space(4.0);
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            ui.heading("Audio");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.checkbox(&mut self.use_audio, "Monitor audio");
            });
        });
        if self.use_audio
            && let Some(audio) = &catalog.audio
        {
            for message in &audio.messages {
                ui.label(message);
            }
            ui.weak("Audio input");
            choose(
                ui,
                "setup input",
                &mut self.input_id,
                audio
                    .inputs
                    .iter()
                    .map(|(id, label)| (id.as_str(), label.as_str())),
            );
            ui.weak("Audio output");
            choose(
                ui,
                "setup output",
                &mut self.output_id,
                audio
                    .outputs
                    .iter()
                    .map(|(id, label)| (id.as_str(), label.as_str())),
            );
        } else if self.use_audio {
            ui.weak("Looking for audio devices…");
        }
        if self.use_audio {
            crate::ui::draw_mix(ui, &mut self.mix);
        }
        ui.add_space(4.0);
        ui.separator();
        ui.checkbox(&mut self.auto_open, "Reopen this preview at startup");
        let selection = self.selection();
        let action = if self.allow_cancel {
            "Apply changes"
        } else {
            "Open preview"
        };
        let button = crate::ui::primary(action).min_size(egui::vec2(ui.available_width(), 40.0));
        if ui.add_enabled(selection.is_some(), button).clicked() {
            self.start = selection;
        }
    }
}

fn choose<'a>(
    ui: &mut egui::Ui,
    salt: &str,
    selected: &mut String,
    choices: impl Iterator<Item = (&'a str, &'a str)> + Clone,
) {
    let caption = choices.clone().find(|&(id, _)| id == selected).map_or(
        if selected.is_empty() {
            "Select"
        } else {
            "Selection unavailable"
        },
        |(_, label)| label,
    );
    egui::ComboBox::from_id_salt(salt)
        .width(ui.available_width())
        .truncate()
        .selected_text(caption)
        .show_ui(ui, |ui| {
            for (id, label) in choices {
                if ui.selectable_label(id == selected, label).clicked() {
                    selected.clear();
                    selected.push_str(id);
                }
            }
        })
        .response
        .on_hover_text(caption);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::video::{Color, Mode, Rate};

    #[test]
    fn profile_round_trips_and_can_be_replaced() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("settings/profile.json");
        assert_eq!(Profile::load(&path)?, None);
        let mut profile = Profile {
            video_device: "device α".into(),
            video_mode: "mode 1280 × 720".into(),
            audio_input: None,
            audio_output: Some("default".into()),
            mix: audio::Mix {
                volume: 42,
                muted: true,
            },
            auto_open: true,
        };
        profile.save(&path)?;
        assert_eq!(Profile::load(&path)?, Some(profile.clone()));
        profile.auto_open = false;
        profile.save(&path)?;
        assert_eq!(Profile::load(&path)?, Some(profile));
        Ok(())
    }

    #[test]
    fn legacy_profiles_open_with_default_mix() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("profile.json");
        fs::write(
            &path,
            r#"{"video_device":"camera","video_mode":"mode","audio_input":"default","audio_output":"default","auto_open":true}"#,
        )?;
        let profile = Profile::load(&path)?.context("missing test profile")?;
        assert_eq!(profile.mix, audio::Mix::default());
        assert_eq!(
            profile
                .audio_options()?
                .context("missing audio options")?
                .mix,
            audio::Mix::default()
        );
        Ok(())
    }

    #[test]
    fn profile_changes_identify_independent_media_routes() {
        let original = Profile {
            video_device: "camera".into(),
            video_mode: "720p30".into(),
            audio_input: Some("input".into()),
            audio_output: Some("output".into()),
            mix: audio::Mix::default(),
            auto_open: true,
        };
        let mut next = original.clone();
        next.mix.muted = true;
        assert!(original.same_video(&next) && original.same_audio(&next));
        next.video_mode = "480p30".into();
        assert!(!original.same_video(&next) && original.same_audio(&next));
        next.video_mode = original.video_mode.clone();
        next.audio_output = Some("another output".into());
        assert!(original.same_video(&next) && !original.same_audio(&next));
        next.audio_input = None;
        next.audio_output = None;
        assert!(!original.same_audio(&next));
    }

    #[test]
    fn restoration_uses_device_id_and_exact_mode() -> Result<()> {
        let mode = Mode {
            width: 1280,
            height: 720,
            packing: Packing::Nv12,
            rate: Rate::new(60, 1)?,
            color: Color::default(),
            pixel_aspect: None,
        };
        let profile = Profile {
            video_device: "original".into(),
            video_mode: profile_mode_key(&mode),
            audio_input: None,
            audio_output: None,
            mix: audio::Mix::default(),
            auto_open: true,
        };
        let catalog = || Catalog {
            video: vec![
                DeviceModes {
                    id: "other".into(),
                    name: "Camera".into(),
                    modes: vec![mode.clone()],
                },
                DeviceModes {
                    id: "original".into(),
                    name: "Camera".into(),
                    modes: vec![mode.clone()],
                },
            ],
            audio: None,
            messages: vec![],
        };
        let mut restored = Setup::new(Some(&profile), None);
        restored.restore(catalog(), true);
        assert_eq!(restored.start, Some((profile.clone(), false)));

        let mut unavailable = catalog();
        unavailable.video[1].modes[0].rate = Rate::new(60_000, 1001)?;
        let mut restored = Setup::new(Some(&profile), None);
        restored.restore(unavailable, true);
        assert!(restored.start.is_none());
        assert!(restored.message.is_some());
        Ok(())
    }
}
