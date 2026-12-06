//! The Recording page of the home screen.

use std::time::Duration;

use crate::{home, i18n::Language};

use super::{Folder, FrameRate, Quality, Settings};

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
                Some(lang.text(
                    "Encodes the game in the background while the preview shows, so F9 saves what just happened. Uses the graphics card's encoder and some memory.",
                    "Codifica o jogo em segundo plano enquanto a prévia aparece, para o F9 salvar o que acabou de acontecer. Usa o codificador da placa de vídeo e um pouco de memória.",
                )),
                &mut settings.replay,
                on_off,
                true,
            );
            let lengths = [
                lang.text("30 seconds", "30 segundos"),
                lang.text("60 seconds", "60 segundos"),
            ];
            if let Some(index) = home::dropdown(
                ui,
                "replay length",
                lang.text("Length", "Duração"),
                None,
                &lengths,
                Some(usize::from(settings.replay_seconds >= 60)),
                "",
                settings.replay,
                "",
                "",
            ) {
                settings.replay_seconds = if index == 1 { 60 } else { 30 };
            }
            let status = match page.held {
                Some(held) if held.as_secs() > 0 => format!(
                    "{} · {} s",
                    lang.text("Ready", "Pronto"),
                    held.as_secs().min(settings.replay_length().as_secs())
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
                "H.264 in MP4. The graphics card's encoder when there is one, otherwise Windows' software encoder.",
                "H.264 em MP4. O codificador da placa de vídeo quando houver, senão o codificador de software do Windows.",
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
                        lang.text(
                            "Where F9 saves. By default, PlayPort in your Videos folder.",
                            "Onde o F9 salva. Por padrão, PlayPort na sua pasta Vídeos.",
                        ),
                    ),
                    Folder::Recording => (
                        "recording folder",
                        lang.text("Recordings", "Gravações"),
                        lang.text(
                            "Where F8 saves. By default, PlayPort in your Videos folder.",
                            "Onde o F8 salva. Por padrão, PlayPort na sua pasta Vídeos.",
                        ),
                    ),
                    Folder::Screenshot => (
                        "screenshot folder",
                        lang.text("Screenshots", "Prints"),
                        lang.text(
                            "Where F12 saves. By default, PlayPort in your Pictures folder.",
                            "Onde o F12 salva. Por padrão, PlayPort na sua pasta Imagens.",
                        ),
                    ),
                };
                let folder = settings
                    .folder(kind)
                    .map(|folder| crate::display_path(&folder))
                    .unwrap_or_else(|_| lang.text("Unavailable", "Indisponível").to_owned());
                if home::link(ui, id, label, Some(hint), &folder, false) {
                    page.choose_folder = Some(kind);
                }
            }
            home::key(ui, lang.text("Save the replay", "Salvar o replay"), "F9");
            home::key(
                ui,
                lang.text("Start or stop recording", "Iniciar ou parar a gravação"),
                "F8",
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
