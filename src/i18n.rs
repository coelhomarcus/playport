use serde::{Deserialize, Serialize};
use std::{borrow::Cow, path::Path};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Language {
    #[default]
    #[serde(rename = "en")]
    English,
    #[serde(rename = "pt-BR")]
    Portuguese,
}

impl Language {
    pub fn load(path: &Path) -> Self {
        std::fs::read(path)
            .ok()
            .and_then(|data| serde_json::from_slice(&data).ok())
            .unwrap_or_default()
    }

    pub fn other(self) -> Self {
        match self {
            Self::English => Self::Portuguese,
            Self::Portuguese => Self::English,
        }
    }

    pub fn text<'a>(self, english: &'a str, portuguese: &'a str) -> &'a str {
        match self {
            Self::English => english,
            Self::Portuguese => portuguese,
        }
    }

    // Status producers also feed the diagnostic reports. Localize their summaries
    // here so existing statuses can be redrawn in the newly selected language.
    pub fn status(self, message: &str) -> Cow<'_, str> {
        if self == Self::English {
            return Cow::Borrowed(message);
        }
        let (summary, details) = message
            .split_once(" · ")
            .map_or((message, None), |(summary, details)| {
                (summary, Some(details))
            });
        let translated = match summary {
            "Waiting for video" => "Aguardando vídeo",
            "No video signal" => "Sem sinal de vídeo",
            "No recent valid frames" => "Sem quadros válidos recentes",
            "No change detected in the image" => "Nenhuma mudança detectada na imagem",
            "Repeated source timestamp" => "O horário do quadro se repetiu",
            "Video inputs are unavailable" => "Entradas de vídeo indisponíveis",
            "Audio devices are unavailable" => "Dispositivos de áudio indisponíveis",
            "The saved input or mode is unavailable. Choose a configuration." => {
                "A entrada ou o modo salvo está indisponível. Escolha uma configuração."
            }
            "Profile is unavailable" => "Perfil indisponível",
            "Profiles were not saved" => "Não foi possível salvar os perfis",
            "Invalid audio configuration" => "Configuração de áudio inválida",
            "Video is unavailable" => "Vídeo indisponível",
            "Video preview failed" => "Falha na prévia de vídeo",
            "Audio is unavailable" => "Áudio indisponível",
            "Could not create the diagnostics log" => {
                "Não foi possível criar o registro de diagnóstico"
            }
            "Could not read the diagnostics preference" => {
                "Não foi possível ler a preferência de diagnóstico"
            }
            "Could not save the diagnostics preference" => {
                "Não foi possível salvar a preferência de diagnóstico"
            }
            "Audio active" => "Áudio ativo",
            "Audio waiting" => "Aguardando áudio",
            "Opening audio" => "Iniciando áudio",
            "Audio disabled" => "Áudio desativado",
            "Audio disconnected" => "Áudio desconectado",
            "Audio route or configuration changed" => "A rota ou a configuração de áudio mudou",
            "Audio stream error" => "Falha na transmissão de áudio",
            "Simulated audio disconnection" => "Desconexão de áudio simulada",
            "Audio callbacks stopped" => "O dispositivo parou de enviar áudio",
            _ => return Cow::Borrowed(message),
        };
        match details {
            Some("retrying") => Cow::Owned(format!("{translated} · tentando reconectar")),
            Some(details) if summary == "Audio active" => {
                let details = details
                    .replace(", channels preserved,", ", canais preservados,")
                    .replace("mono→stereo", "mono→estéreo")
                    .replace(", buffers=", ", buffers de ")
                    .replace(
                        crate::audio::FALLBACK_NOTE,
                        "saída salva ausente, tocando no padrão do sistema",
                    );
                Cow::Owned(format!("{translated} · {details}"))
            }
            Some(details) => Cow::Owned(format!("{translated} · {details}")),
            None => Cow::Borrowed(translated),
        }
    }
}
