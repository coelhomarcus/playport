//! The Recording page of the home screen.

use std::time::Duration;

use crate::{
    home,
    i18n::Language,
    keys::{self, Action},
};

use super::{
    Codec, Folder, FrameRate, Quality, REPLAY_MAX_SECONDS, REPLAY_MIN_SECONDS,
    SHORT_REPLAY_MAX_SECONDS, SHORT_REPLAY_MIN_SECONDS, Settings, replay_memory,
};

/// The replay length moves in steps of this many seconds.
const REPLAY_STEP_SECONDS: u32 = 30;

/// A length such as "45 s", "5 min" or "1:30 min".
fn format_length(seconds: u32) -> String {
    match (seconds / 60, seconds % 60) {
        (0, seconds) => format!("{seconds} s"),
        (minutes, 0) => format!("{minutes} min"),
        (minutes, seconds) => format!("{minutes}:{seconds:02} min"),
    }
}

/// A size such as "450 MB" or "2.9 GB", with the language's decimal mark.
fn format_bytes(bytes: u64, lang: Language) -> String {
    const GB: f64 = 1_000_000_000.0;
    let bytes = bytes as f64;
    if bytes >= GB {
        let size = format!("{:.1} GB", bytes / GB);
        match lang {
            Language::English => size,
            Language::Portuguese => size.replace('.', ","),
        }
    } else {
        format!("{:.0} MB", bytes / 1_000_000.0)
    }
}

/// What the page edits and shows. The app copies its settings in before
/// each frame and takes the edits back after.
#[derive(Default)]
pub struct Page {
    pub settings: Settings,
    /// The encoder in use and whether it is the GPU's.
    pub encoder: Option<(String, bool)>,
    /// How much replay is held, while the buffer runs.
    pub held: Option<Duration>,
    pub recording: bool,
    /// Set to the folder row that was clicked.
    pub choose_folder: Option<Folder>,
}

/// Draws the page. `inputs` are the audio inputs, once listed.
pub fn draw(
    ui: &mut egui::Ui,
    page: &mut Page,
    inputs: Option<&[(String, String)]>,
    lang: Language,
) {
    let on_off = [lang.text("Off", "Desligado"), lang.text("On", "Ligado")];
    if page.recording {
        home::notice(
            ui,
            lang.text(
                "Recording. Changes to quality, frame rate and audio sources apply to the next recording.",
                "Gravando. Mudanças de qualidade, taxa de quadros e fontes de áudio valem para a próxima gravação.",
            ),
            false,
        );
    }
    let settings = &mut page.settings;
    home::card(
        ui,
        lang.text("Instant replay", "Replay instantâneo"),
        None,
        |ui| {
            home::switch(
                ui,
                "replay",
                lang.text("Keep the last seconds", "Guardar os últimos segundos"),
                Some(&match lang {
                    Language::English => format!(
                        "Encodes the game in the background while the preview shows, so saving a replay{} keeps what just happened. Uses the graphics card's encoder and some memory.",
                        keys::in_parens(Action::SaveReplay)
                    ),
                    Language::Portuguese => format!(
                        "Codifica o jogo em segundo plano enquanto a prévia aparece, para que salvar o replay{} guarde o que acabou de acontecer. Usa o codificador da placa de vídeo e um pouco de memória.",
                        keys::in_parens(Action::SaveReplay)
                    ),
                }),
                &mut settings.replay,
                on_off,
                true,
            );
            let steps = (REPLAY_MAX_SECONDS - REPLAY_MIN_SECONDS) / REPLAY_STEP_SECONDS;
            let mut step = (settings
                .replay_length()
                .as_secs()
                .saturating_sub(u64::from(REPLAY_MIN_SECONDS))
                / u64::from(REPLAY_STEP_SECONDS)) as usize;
            let memory = replay_memory(
                settings.quality,
                settings.codec,
                settings.replay_length().as_secs() as u32,
            );
            let info = match lang {
                Language::English => format!(
                    "From 30 seconds to 20 minutes. The replay is kept in memory: about {} at 1080p and 60 fps with this quality, more at 4K.",
                    format_bytes(memory, lang)
                ),
                Language::Portuguese => format!(
                    "De 30 segundos a 20 minutos. O replay fica na memória: cerca de {} em 1080p a 60 fps com esta qualidade, mais em 4K.",
                    format_bytes(memory, lang)
                ),
            };
            if home::step_slider(
                ui,
                "replay length",
                lang.text("Length", "Duração"),
                Some(&info),
                &mut step,
                steps as usize,
                0,
                2,
                |step| format_length(REPLAY_MIN_SECONDS + step as u32 * REPLAY_STEP_SECONDS),
                settings.replay,
            ) {
                settings.replay_seconds = REPLAY_MIN_SECONDS + step as u32 * REPLAY_STEP_SECONDS;
            }
            let short_steps = (SHORT_REPLAY_MAX_SECONDS - SHORT_REPLAY_MIN_SECONDS) / 5;
            let mut short_step = ((settings.short_replay_length().as_secs() as u32)
                .saturating_sub(SHORT_REPLAY_MIN_SECONDS)
                / 5) as usize;
            let short_info = match lang {
                Language::English => format!(
                    "Saving the replay with its own shortcut{} keeps only this much, for a quick clip to share.",
                    keys::in_parens(Action::SaveShortReplay)
                ),
                Language::Portuguese => format!(
                    "Salvar o replay com o atalho próprio{} guarda só esse tanto, para um clipe rápido de compartilhar.",
                    keys::in_parens(Action::SaveShortReplay)
                ),
            };
            if home::step_slider(
                ui,
                "short replay length",
                lang.text("Short replay", "Replay curto"),
                Some(&short_info),
                &mut short_step,
                short_steps as usize,
                2,
                1,
                |step| format_length(SHORT_REPLAY_MIN_SECONDS + step as u32 * 5),
                settings.replay,
            ) {
                settings.short_replay_seconds = SHORT_REPLAY_MIN_SECONDS + short_step as u32 * 5;
            }
            let status = match page.held {
                Some(held) if held.as_secs() > 0 => format!(
                    "{} · {}",
                    lang.text("Ready", "Pronto"),
                    format_length(held.as_secs().min(settings.replay_length().as_secs()) as u32)
                ),
                Some(_) => lang.text("Starting…", "Iniciando…").to_owned(),
                None if settings.replay => lang
                    .text("Starts with the preview", "Começa com a prévia")
                    .to_owned(),
                None => on_off[0].to_owned(),
            };
            home::value(
                ui,
                lang.text("Status", "Estado"),
                None,
                &status,
                page.held.is_none(),
            );
        },
    );
    home::card(ui, lang.text("Video", "Vídeo"), None, |ui| {
        let qualities = [
            lang.text("Low", "Baixa"),
            lang.text("Medium", "Média"),
            lang.text("High", "Alta"),
            lang.text("Highest", "Máxima"),
        ];
        if let Some(index) = home::dropdown(
            ui,
            "quality",
            lang.text("Quality", "Qualidade"),
            Some(lang.text(
                "About 6, 12, 20 or 36 Mbit/s at 1080p and 60 fps, less for smaller pictures.",
                "Cerca de 6, 12, 20 ou 36 Mbit/s em 1080p a 60 fps, menos em imagens menores.",
            )),
            &qualities,
            Quality::ALL.iter().position(|q| *q == settings.quality),
            "",
            true,
            "",
            "",
        ) {
            settings.quality = Quality::ALL[index];
        }
        let codecs = ["H.264", "HEVC (H.265)"];
        if let Some(index) = home::dropdown(
            ui,
            "codec",
            lang.text("Codec", "Codec"),
            Some(lang.text(
                "H.264 plays everywhere. HEVC keeps about the same picture in two thirds of the size, so a replay takes less memory, but needs a graphics card that encodes it, and Windows plays it with its HEVC Video Extensions. Without such a card, PlayPort records H.264.",
                "H.264 toca em qualquer lugar. HEVC mantém quase a mesma imagem em dois terços do tamanho, então o replay ocupa menos memória, mas precisa de uma placa de vídeo que o codifique, e o Windows o reproduz com as Extensões de Vídeo HEVC. Sem essa placa, o PlayPort grava em H.264.",
            )),
            &codecs,
            Codec::ALL.iter().position(|c| *c == settings.codec),
            "",
            true,
            "",
            "",
        ) {
            settings.codec = Codec::ALL[index];
        }
        let rates = [
            lang.text("Same as the source", "Igual à fonte"),
            "60 fps",
            "30 fps",
        ];
        if let Some(index) = home::dropdown(
            ui,
            "frame rate",
            lang.text("Frame rate", "Taxa de quadros"),
            Some(lang.text(
                "A lower rate keeps every second or fourth frame of a faster source.",
                "Uma taxa menor mantém um a cada dois ou quatro quadros de uma fonte mais rápida.",
            )),
            &rates,
            FrameRate::ALL
                .iter()
                .position(|r| *r == settings.frame_rate),
            "",
            true,
            "",
            "",
        ) {
            settings.frame_rate = FrameRate::ALL[index];
        }
        home::switch(
            ui,
            "as shown",
            lang.text("Record as shown", "Gravar como exibido"),
            Some(lang.text(
                "Records the picture with the filters, the CRT and the color settings, at 1080 lines or more, instead of the frames as captured. It needs the preview window drawn: while it is minimized, nothing is recorded. HDR input is always recorded this way, tone mapped.",
                "Grava a imagem com os filtros, o CRT e os ajustes de cor, com 1080 linhas ou mais, em vez dos quadros como capturados. Precisa da janela de prévia desenhada: enquanto está minimizada, nada é gravado. Entrada HDR é sempre gravada assim, com tone mapping.",
            )),
            &mut settings.as_shown,
            on_off,
            true,
        );
        let encoder = match &page.encoder {
            Some((name, true)) => name.clone(),
            Some((name, false)) => format!("{name} · {}", lang.text("software", "software")),
            None => lang
                .text(
                    "Chosen when encoding starts",
                    "Escolhido quando a codificação começa",
                )
                .to_owned(),
        };
        home::value(
            ui,
            lang.text("Encoder", "Codificador"),
            Some(lang.text(
                "MP4 files. The graphics card's encoder when there is one, otherwise Windows' software encoder, which makes H.264.",
                "Arquivos MP4. O codificador da placa de vídeo quando houver, senão o codificador de software do Windows, que gera H.264.",
            )),
            &encoder,
            page.encoder.is_none(),
        );
    });
    home::card(ui, lang.text("Audio", "Áudio"), None, |ui| {
        home::switch(
            ui,
            "game audio",
            lang.text("Game audio", "Áudio do jogo"),
            Some(lang.text(
                "The profile's audio input, while audio monitoring is on. The monitor's volume and mute do not change it.",
                "A entrada de áudio do perfil, com o monitoramento ligado. O volume e o mudo do monitor não o alteram.",
            )),
            &mut settings.game_audio,
            on_off,
            true,
        );
        home::slider(
            ui,
            "game volume",
            lang.text("Game volume", "Volume do jogo"),
            &mut settings.game_volume,
            100,
            settings.game_audio,
        );
        home::switch(
            ui,
            "microphone",
            lang.text("Microphone", "Microfone"),
            None,
            &mut settings.microphone,
            on_off,
            true,
        );
        match inputs {
            Some(inputs) => {
                let labels: Vec<&str> = inputs
                    .iter()
                    .map(|(id, name)| {
                        if id == "default" {
                            lang.text("System default", "Padrão do sistema")
                        } else {
                            name.as_str()
                        }
                    })
                    .collect();
                let current = settings.microphone_device.as_deref().unwrap_or("default");
                if let Some(index) = home::dropdown(
                    ui,
                    "microphone device",
                    lang.text("Microphone device", "Dispositivo do microfone"),
                    None,
                    &labels,
                    inputs.iter().position(|(id, _)| id == current),
                    lang.text("Selection unavailable", "Seleção indisponível"),
                    settings.microphone,
                    lang.text("Filter options…", "Filtrar opções…"),
                    lang.text("No matching options", "Nenhuma opção encontrada"),
                ) {
                    let id = &inputs[index].0;
                    settings.microphone_device = (id != "default").then(|| id.clone());
                }
            }
            None => home::value(
                ui,
                lang.text("Microphone device", "Dispositivo do microfone"),
                None,
                lang.text("Looking for devices…", "Buscando dispositivos…"),
                true,
            ),
        }
        home::slider(
            ui,
            "microphone volume",
            lang.text("Microphone volume", "Volume do microfone"),
            &mut settings.microphone_volume,
            100,
            settings.microphone,
        );
    });
    let custom = Folder::ALL
        .iter()
        .any(|kind| settings.chosen(*kind).is_some());
    let reset = home::card(
        ui,
        lang.text("Files", "Arquivos"),
        custom.then(|| (lang.text("Use the defaults", "Usar os padrões"), true)),
        |ui| {
            for kind in Folder::ALL {
                let (id, label, hint) = match kind {
                    Folder::Replay => (
                        "replay folder",
                        lang.text("Replays", "Replays"),
                        match lang {
                            Language::English => format!(
                                "Where replays{} are saved. By default, PlayPort in your Videos folder.",
                                keys::in_parens(Action::SaveReplay)
                            ),
                            Language::Portuguese => format!(
                                "Onde os replays{} são salvos. Por padrão, PlayPort na sua pasta Vídeos.",
                                keys::in_parens(Action::SaveReplay)
                            ),
                        },
                    ),
                    Folder::Recording => (
                        "recording folder",
                        lang.text("Recordings", "Gravações"),
                        match lang {
                            Language::English => format!(
                                "Where recordings{} are saved. By default, PlayPort in your Videos folder.",
                                keys::in_parens(Action::ToggleRecording)
                            ),
                            Language::Portuguese => format!(
                                "Onde as gravações{} são salvas. Por padrão, PlayPort na sua pasta Vídeos.",
                                keys::in_parens(Action::ToggleRecording)
                            ),
                        },
                    ),
                    Folder::Screenshot => (
                        "screenshot folder",
                        lang.text("Screenshots", "Prints"),
                        match lang {
                            Language::English => format!(
                                "Where screenshots{} are saved. By default, PlayPort in your Pictures folder.",
                                keys::in_parens(Action::Screenshot)
                            ),
                            Language::Portuguese => format!(
                                "Onde os prints{} são salvos. Por padrão, PlayPort na sua pasta Imagens.",
                                keys::in_parens(Action::Screenshot)
                            ),
                        },
                    ),
                };
                let folder = settings
                    .folder(kind)
                    .map(|folder| crate::display_path(&folder))
                    .unwrap_or_else(|_| lang.text("Unavailable", "Indisponível").to_owned());
                if home::link(ui, id, label, Some(&hint), &folder, false) {
                    page.choose_folder = Some(kind);
                }
            }
            let none = lang.text("None", "Nenhum");
            home::key(
                ui,
                lang.text("Save the replay", "Salvar o replay"),
                &keys::shortcut(Action::SaveReplay).unwrap_or_else(|| none.to_owned()),
            );
            home::key(
                ui,
                lang.text("Save the short replay", "Salvar o replay curto"),
                &keys::shortcut(Action::SaveShortReplay).unwrap_or_else(|| none.to_owned()),
            );
            home::key(
                ui,
                lang.text("Start or stop recording", "Iniciar ou parar a gravação"),
                &keys::shortcut(Action::ToggleRecording).unwrap_or_else(|| none.to_owned()),
            );
            home::switch(
                ui,
                "copy screenshots",
                lang.text("Copy screenshots", "Copiar prints"),
                Some(lang.text(
                    "Puts each new screenshot on the clipboard too, ready to paste into a chat.",
                    "Coloca cada print novo também na área de transferência, pronto para colar num chat.",
                )),
                &mut settings.copy_screenshots,
                on_off,
                true,
            );
        },
    );
    if reset {
        for kind in Folder::ALL {
            *page.settings.chosen_mut(kind) = None;
        }
    }
}

/// Asks for a folder, on the calling thread. `None` when cancelled.
pub fn choose_folder(owner: isize, title: &str) -> anyhow::Result<Option<std::path::PathBuf>> {
    use windows::{
        Win32::{
            Foundation::{ERROR_CANCELLED, HWND},
            System::Com::{
                CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
                CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize,
            },
            UI::Shell::{
                FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS, FileOpenDialog, IFileOpenDialog,
                SIGDN_FILESYSPATH,
            },
        },
        core::{HRESULT, HSTRING},
    };
    // SAFETY: COM is started and stopped on this thread around the dialog,
    // and the path the dialog returns is freed once copied.
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).ok()?;
        let result = (|| -> anyhow::Result<Option<std::path::PathBuf>> {
            let dialog: IFileOpenDialog =
                CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
            dialog.SetTitle(&HSTRING::from(title))?;
            dialog.SetOptions(dialog.GetOptions()? | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM)?;
            if let Err(error) = dialog.Show(Some(HWND(owner as *mut _))) {
                if error.code() == HRESULT::from_win32(ERROR_CANCELLED.0) {
                    return Ok(None);
                }
                return Err(error.into());
            }
            let path = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
            let text = path.to_string();
            CoTaskMemFree(Some(path.0 as *const _));
            Ok(Some(std::path::PathBuf::from(text?)))
        })();
        CoUninitialize();
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lengths_and_sizes_read_well() {
        assert_eq!(format_length(30), "30 s");
        assert_eq!(format_length(60), "1 min");
        assert_eq!(format_length(90), "1:30 min");
        assert_eq!(format_length(1200), "20 min");
        assert_eq!(format_bytes(450_000_000, Language::English), "450 MB");
        assert_eq!(format_bytes(2_940_000_000, Language::English), "2.9 GB");
        assert_eq!(format_bytes(2_940_000_000, Language::Portuguese), "2,9 GB");
    }
}
