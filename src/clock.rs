//! Local wall-clock time for the pause overlay.

use crate::i18n::Language;

pub struct LocalTime {
    pub year: i32,
    /// 1 to 12.
    pub month: u32,
    pub day: u32,
    /// 0 is Sunday.
    pub weekday: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
}

#[cfg(target_os = "macos")]
pub fn now() -> Option<LocalTime> {
    // SAFETY: `time` accepts a null pointer, and `localtime_r` writes only to
    // the provided `tm`, so it is safe to call from any thread.
    unsafe {
        let seconds = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&seconds, &mut tm).is_null() {
            return None;
        }
        Some(LocalTime {
            year: tm.tm_year + 1900,
            month: (tm.tm_mon + 1) as u32,
            day: tm.tm_mday as u32,
            weekday: tm.tm_wday as u32,
            hour: tm.tm_hour as u32,
            minute: tm.tm_min as u32,
            second: tm.tm_sec as u32,
        })
    }
}

#[cfg(target_os = "windows")]
pub fn now() -> Option<LocalTime> {
    // SAFETY: GetLocalTime has no preconditions and only returns a value.
    let time = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    Some(LocalTime {
        year: i32::from(time.wYear),
        month: u32::from(time.wMonth),
        day: u32::from(time.wDay),
        weekday: u32::from(time.wDayOfWeek),
        hour: u32::from(time.wHour),
        minute: u32::from(time.wMinute),
        second: u32::from(time.wSecond),
    })
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub fn now() -> Option<LocalTime> {
    None
}

impl LocalTime {
    /// "14:32" in Portuguese, "2:32 pm" in English.
    pub fn time(&self, lang: Language) -> String {
        match lang {
            Language::Portuguese => format!("{:02}:{:02}", self.hour, self.minute),
            Language::English => {
                let hour = match self.hour % 12 {
                    0 => 12,
                    hour => hour,
                };
                let suffix = if self.hour < 12 { "am" } else { "pm" };
                format!("{hour}:{:02} {suffix}", self.minute)
            }
        }
    }

    /// "sáb., 5 de dez. de 2026" in Portuguese, "Sat, December 5, 2026" in English.
    pub fn date(&self, lang: Language) -> String {
        let weekday = self.weekday.min(6) as usize;
        let month = self.month.clamp(1, 12) as usize - 1;
        match lang {
            Language::Portuguese => {
                const DAYS: [&str; 7] = ["dom.", "seg.", "ter.", "qua.", "qui.", "sex.", "sáb."];
                const MONTHS: [&str; 12] = [
                    "jan.", "fev.", "mar.", "abr.", "mai.", "jun.", "jul.", "ago.", "set.", "out.",
                    "nov.", "dez.",
                ];
                format!(
                    "{}, {} de {} de {}",
                    DAYS[weekday], self.day, MONTHS[month], self.year
                )
            }
            Language::English => {
                const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
                const MONTHS: [&str; 12] = [
                    "January",
                    "February",
                    "March",
                    "April",
                    "May",
                    "June",
                    "July",
                    "August",
                    "September",
                    "October",
                    "November",
                    "December",
                ];
                format!(
                    "{}, {} {}, {}",
                    DAYS[weekday], MONTHS[month], self.day, self.year
                )
            }
        }
    }
}

/// "12 minutes this session" or "1 h 05 min nesta sessão".
pub fn session(elapsed: std::time::Duration, lang: Language) -> String {
    let minutes = elapsed.as_secs() / 60;
    let (hours, minutes) = (minutes / 60, minutes % 60);
    match (lang, hours, minutes) {
        (Language::English, 0, 0) => "Session just started".into(),
        (Language::Portuguese, 0, 0) => "Sessão iniciada agora".into(),
        (Language::English, 0, 1) => "1 minute this session".into(),
        (Language::English, 0, m) => format!("{m} minutes this session"),
        (Language::English, h, m) => format!("{h} h {m:02} min this session"),
        (Language::Portuguese, 0, 1) => "1 minuto nesta sessão".into(),
        (Language::Portuguese, 0, m) => format!("{m} minutos nesta sessão"),
        (Language::Portuguese, h, m) => format!("{h} h {m:02} min nesta sessão"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_both_languages() {
        let time = LocalTime {
            year: 2026,
            month: 12,
            day: 5,
            weekday: 6,
            hour: 0,
            minute: 7,
            second: 9,
        };
        assert_eq!(time.time(Language::English), "12:07 am");
        assert_eq!(time.time(Language::Portuguese), "00:07");
        assert_eq!(time.date(Language::English), "Sat, December 5, 2026");
        assert_eq!(time.date(Language::Portuguese), "sáb., 5 de dez. de 2026");
        let elapsed = std::time::Duration::from_secs(3900);
        assert_eq!(
            session(elapsed, Language::Portuguese),
            "1 h 05 min nesta sessão"
        );
        assert_eq!(
            session(std::time::Duration::from_secs(61), Language::English),
            "1 minute this session"
        );
    }
}
