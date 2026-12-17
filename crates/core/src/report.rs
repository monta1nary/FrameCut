//! «Скопировать отчёт»: a short text for a bug report. The program's and
//! Windows' versions, ffmpeg's, the encoder, the last failed ffmpeg command
//! with the end of its output, and the journal's last lines. The user's
//! profile folder and name in paths are replaced by `%USERPROFILE%` and
//! `%USERNAME%` before it is copied: nothing personal leaves with it.

use std::sync::Mutex;

use crate::process::lock;

/// The last ffmpeg run that failed: its command and the end of its output.
static LAST_FAILURE: Mutex<Option<(String, String)>> = Mutex::new(None);

/// Lines of the journal a report carries.
pub const LOG_LINES: usize = 30;
/// Lines of ffmpeg's error output a report carries.
pub const STDERR_LINES: usize = 40;

/// ffmpeg's version line and the encoder in use, set by the program as they
/// become known: a crash report has no other way to learn them.
static CONTEXT: Mutex<(String, String)> = Mutex::new((String::new(), String::new()));

pub fn set_ffmpeg(version: &str) {
    lock(&CONTEXT).0 = version.to_string();
}

pub fn set_encoder(encoder: &str) {
    lock(&CONTEXT).1 = encoder.to_string();
}

/// The facts at hand, with what [`set_ffmpeg`] and [`set_encoder`] said.
pub fn facts(problem: Option<String>) -> Facts {
    // A crash may come while another thread holds the lock: then without.
    let (ffmpeg, encoder) = CONTEXT.try_lock().map(|c| c.clone()).unwrap_or_default();
    Facts::now(&ffmpeg, &encoder, problem)
}

/// Remembers a failed ffmpeg run for the next report.
pub fn record_failure(command: &str, stderr: &str) {
    *lock(&LAST_FAILURE) = Some((
        command.to_string(),
        crate::applog::tail(stderr, STDERR_LINES),
    ));
}

/// What a report is made of.
#[derive(Debug, Clone, Default)]
pub struct Facts {
    pub app_version: String,
    pub windows: String,
    pub ffmpeg: String,
    pub encoder: String,
    /// A message shown to the user (an export's failure, a crash).
    pub problem: Option<String>,
    pub command: Option<String>,
    pub stderr: Option<String>,
    pub log: Vec<String>,
}

impl Facts {
    /// The facts at hand: the last failure and the journal's last lines.
    pub fn now(ffmpeg: &str, encoder: &str, problem: Option<String>) -> Self {
        let failure = LAST_FAILURE.try_lock().ok().and_then(|f| f.clone());
        Self {
            app_version: env!("CARGO_PKG_VERSION").to_string(),
            windows: windows_version(),
            ffmpeg: ffmpeg.to_string(),
            encoder: encoder.to_string(),
            problem,
            command: failure.as_ref().map(|f| f.0.clone()),
            stderr: failure.map(|f| f.1),
            log: crate::applog::recent(LOG_LINES),
        }
    }

    /// The text, not yet made anonymous (see [`anonymize`]).
    pub fn render(&self) -> String {
        let mut out = String::new();
        let mut line = |k: &str, v: &str| {
            out.push_str(&format!("{k}: {}\n", if v.is_empty() { "?" } else { v }))
        };
        line("FrameCut", &self.app_version);
        line("Windows", &self.windows);
        line("ffmpeg", &self.ffmpeg);
        line("Encoder", &self.encoder);
        if let Some(problem) = &self.problem {
            out.push_str(&format!("\nProblem:\n{}\n", problem.trim()));
        }
        if let Some(command) = &self.command {
            out.push_str(&format!(
                "\nLast failed ffmpeg command:\n{}\n",
                command.trim()
            ));
        }
        if let Some(stderr) = self.stderr.as_deref().filter(|s| !s.trim().is_empty()) {
            out.push_str(&format!("\nffmpeg output (end):\n{}\n", stderr.trim()));
        }
        if !self.log.is_empty() {
            out.push_str(&format!(
                "\nJournal (last {} lines):\n{}\n",
                self.log.len(),
                self.log.join("\n")
            ));
        }
        out
    }
}

/// The finished report, anonymous, for the clipboard.
pub fn text(facts: &Facts) -> String {
    let profile = std::env::var("USERPROFILE").unwrap_or_default();
    let user = std::env::var("USERNAME").unwrap_or_default();
    anonymize(&facts.render(), &profile, &user)
}

/// Replaces the profile folder (`C:\Users\name`, either slash, any case) by
/// `%USERPROFILE%`, and the user's name where it is a whole part of a path
/// (`D:\name\video.mp4`) by `%USERNAME%`.
pub fn anonymize(text: &str, profile: &str, user: &str) -> String {
    let mut out = text.to_string();
    let profile = profile.trim_end_matches(['\\', '/']);
    if profile.len() > 3 {
        for form in [profile.to_string(), profile.replace('\\', "/")] {
            out = replace_ignoring_case(&out, &form, "%USERPROFILE%");
        }
    }
    if user.chars().count() >= 2 {
        for sep in ['\\', '/'] {
            let whole = |s: &str| format!("{sep}{s}{sep}");
            out = replace_ignoring_case(&out, &whole(user), &whole("%USERNAME%"));
        }
    }
    out
}

fn replace_ignoring_case(text: &str, needle: &str, with: &str) -> String {
    if needle.is_empty() {
        return text.to_string();
    }
    let (lower, lower_needle) = (text.to_lowercase(), needle.to_lowercase());
    // Lower-casing may change byte lengths (rare letters): then exact matches only.
    if lower.len() != text.len() || lower_needle.len() != needle.len() {
        return text.replace(needle, with);
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = 0;
    for (at, _) in lower.match_indices(&lower_needle) {
        if at < rest {
            continue;
        }
        out.push_str(&text[rest..at]);
        out.push_str(with);
        rest = at + needle.len();
    }
    out.push_str(&text[rest..]);
    out
}

/// «Windows 11 Pro 24H2 (26100.2605)», from the registry.
#[cfg(windows)]
pub fn windows_version() -> String {
    use windows_sys::Win32::System::Registry::{
        HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegGetValueW,
    };
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let key = wide(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion");
    let text = |name: &str| -> Option<String> {
        let name = wide(name);
        let mut buf = [0u16; 256];
        let mut size = (buf.len() * 2) as u32;
        // SAFETY: the buffer and its size in bytes are passed together; the type is checked.
        let status = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                key.as_ptr(),
                name.as_ptr(),
                RRF_RT_REG_SZ,
                std::ptr::null_mut(),
                buf.as_mut_ptr().cast(),
                &mut size,
            )
        };
        (status == 0)
            .then(|| String::from_utf16_lossy(&buf[..(size as usize / 2).saturating_sub(1)]))
    };
    let number = |name: &str| -> Option<u32> {
        let name = wide(name);
        let mut value = 0u32;
        let mut size = 4u32;
        // SAFETY: a DWORD is read into a u32 of the size given.
        let status = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                key.as_ptr(),
                name.as_ptr(),
                RRF_RT_REG_DWORD,
                std::ptr::null_mut(),
                (&raw mut value).cast(),
                &mut size,
            )
        };
        (status == 0).then_some(value)
    };
    let build = text("CurrentBuild").unwrap_or_default();
    let mut product = text("ProductName").unwrap_or_else(|| "Windows".into());
    // Windows 11 still calls itself Windows 10 there; the build tells.
    if build.parse::<u32>().is_ok_and(|b| b >= 22000) {
        product = product.replace("Windows 10", "Windows 11");
    }
    let release = text("DisplayVersion").unwrap_or_default();
    let ubr = number("UBR").map(|u| format!(".{u}")).unwrap_or_default();
    format!("{product} {release} ({build}{ubr})").replace("  ", " ")
}

#[cfg(not(windows))]
pub fn windows_version() -> String {
    std::env::consts::OS.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_users_name_does_not_leave_with_the_report() {
        let text = "ffmpeg -i \"C:\\Users\\Monta\\Videos\\клип.mp4\" C:/users/monta/Desktop/out.mp4\n\
                    D:\\monta\\запись.mkv and montage.mp4 stays\n\
                    C:\\Users\\monta\\AppData\\Roaming\\FrameCut\\logs";
        let out = anonymize(text, "C:\\Users\\monta", "monta");
        assert!(
            !out.to_lowercase().contains("users\\monta")
                && !out.to_lowercase().contains("users/monta"),
            "{out}"
        );
        assert!(out.contains("%USERPROFILE%\\Videos\\клип.mp4"), "{out}");
        assert!(out.contains("%USERPROFILE%/Desktop/out.mp4"), "{out}");
        assert!(out.contains("D:\\%USERNAME%\\запись.mkv"), "{out}");
        // Not a path part: left alone.
        assert!(out.contains("montage.mp4"), "{out}");
        assert!(
            out.contains("%USERPROFILE%\\AppData\\Roaming\\FrameCut\\logs"),
            "{out}"
        );
        // Nothing to hide, nothing changed.
        assert_eq!(anonymize("plain", "", ""), "plain");
    }

    #[test]
    fn a_report_holds_what_was_asked_for() {
        let facts = Facts {
            app_version: "0.5.0".into(),
            windows: "Windows 11 Pro 24H2 (26100.1)".into(),
            ffmpeg: "ffmpeg version 9.1".into(),
            encoder: "x264".into(),
            problem: Some("Не удалось".into()),
            command: Some("ffmpeg -i a.mp4 b.mp4".into()),
            stderr: Some("[error] broken".into()),
            log: vec!["line 1".into(), "line 2".into()],
        };
        let text = facts.render();
        for part in [
            "FrameCut: 0.5.0",
            "Windows: Windows 11",
            "ffmpeg: ffmpeg version 9.1",
            "Encoder: x264",
            "Не удалось",
            "ffmpeg -i a.mp4 b.mp4",
            "[error] broken",
            "line 2",
        ] {
            assert!(text.contains(part), "{part} in {text}");
        }
        assert!(Facts::default().render().contains("FrameCut: ?"));
    }

    #[cfg(windows)]
    #[test]
    fn the_windows_version_is_read() {
        let v = windows_version();
        assert!(v.starts_with("Windows"), "{v}");
        assert!(v.contains('('), "{v}");
    }
}
