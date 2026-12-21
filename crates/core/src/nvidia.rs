//! NVIDIA: what the driver allows NVENC, found without running ffmpeg, and
//! what ffmpeg's complaints about NVENC mean.
//!
//! The pinned ffmpeg ([`crate::ffmpeg_pin`]) speaks NVENC API 12.0, which
//! drivers from 522.25 on have. `nvEncodeAPI64.dll` (installed with the
//! driver) tells the newest API it has; `nvml.dll` (or `nvidia-smi`) the
//! driver's version, to show. Neither is needed: without them NVENC is
//! simply not there, and the processor encodes.

use serde::{Deserialize, Serialize};

use crate::ffmpeg_pin::{MIN_NVENC_API, MIN_NVIDIA_DRIVER};

/// What the NVIDIA driver says about itself.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DriverInfo {
    /// The newest NVENC API the driver has, `(major << 4) | minor`; `None`:
    /// no `nvEncodeAPI64.dll` (no NVIDIA card or driver).
    pub api: Option<u32>,
    /// «566.36»; `None` when it could not be told.
    pub version: Option<String>,
}

impl DriverInfo {
    /// Whether the driver has NVENC at all.
    pub fn present(&self) -> bool {
        self.api.is_some()
    }

    /// Whether NVENC of the pinned ffmpeg can work with this driver.
    pub fn new_enough(&self) -> bool {
        self.api.is_some_and(api_supported)
    }

    /// Stands for the driver in the key of what is remembered about the
    /// encoders: another driver, another check.
    pub fn key(&self) -> String {
        format!(
            "api={};driver={}",
            self.api.map_or("-".into(), |a| format!("{a:#x}")),
            self.version.as_deref().unwrap_or("-")
        )
    }
}

/// `0xC0` → `(12, 0)`.
pub fn api_parts(api: u32) -> (u32, u32) {
    (api >> 4, api & 0xF)
}

/// `0xC2` → «12.2».
pub fn api_text(api: u32) -> String {
    let (major, minor) = api_parts(api);
    format!("{major}.{minor}")
}

/// Whether a driver with NVENC API `api` runs NVENC of the pinned ffmpeg:
/// 12.0 or newer.
pub fn api_supported(api: u32) -> bool {
    api_parts(api) >= api_parts(MIN_NVENC_API)
}

/// The driver as it is now; slow parts (a DLL, perhaps `nvidia-smi`), so
/// called off the interface's thread.
pub fn driver_info() -> DriverInfo {
    let api = sys::max_api();
    // Without NVENC's library there is no NVIDIA driver to ask.
    let version = api.and_then(|_| sys::nvml_version().or_else(smi_version));
    DriverInfo { api, version }
}

/// `nvidia-smi --query-gpu=driver_version --format=csv,noheader`.
fn smi_version() -> Option<String> {
    let mut command = crate::process::command(
        std::path::Path::new("nvidia-smi"),
        crate::process::Priority::Background,
    );
    command.args(["--query-gpu=driver_version", "--format=csv,noheader"]);
    let out = crate::process::run(command, &crate::CancelToken::new()).ok()?;
    out.status
        .success()
        .then(|| parse_smi(&String::from_utf8_lossy(&out.stdout)))
        .flatten()
}

/// The first line of `nvidia-smi`'s answer: «566.36».
fn parse_smi(text: &str) -> Option<String> {
    let line = text.lines().next()?.trim();
    (!line.is_empty() && line.chars().all(|c| c.is_ascii_digit() || c == '.'))
        .then(|| line.to_string())
}

/// What went wrong with an NVENC encoder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ProblemKind {
    /// The driver is older than 522.25 (its NVENC API is below 12.0).
    DriverTooOld,
    /// No NVIDIA card or no driver (`nvEncodeAPI64.dll` cannot be loaded).
    NoDriver,
    /// The driver is there, the card does not encode (or is busy elsewhere).
    NoDevice,
    /// The card has NVENC, not for this codec (AV1 before the RTX 40).
    CodecNotSupported,
    /// This ffmpeg has no such encoder.
    NotInBuild,
    /// Something else: ffmpeg's words are in the journal.
    Other,
}

/// What ffmpeg's complaint about NVENC says, with the versions it names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Complaint {
    pub kind: ProblemKind,
    /// «Required: 12.0»: the API version ffmpeg wanted.
    #[serde(default)]
    pub required: Option<String>,
    /// «Found: 11.1»: the driver's.
    #[serde(default)]
    pub found: Option<String>,
    /// «The minimum required Nvidia driver for nvenc is 522.25 or newer».
    #[serde(default)]
    pub min_driver: Option<String>,
}

/// The words after `marker` up to the end of the line or a space.
fn word_after<'a>(text: &'a str, marker: &str) -> Option<&'a str> {
    let at = text.find(marker)? + marker.len();
    text[at..]
        .split_whitespace()
        .next()
        .map(|w| w.trim_end_matches(['.', ',', ')']))
}

/// Reads ffmpeg's stderr after a failed NVENC run.
pub fn classify(stderr: &str) -> Complaint {
    let lower = stderr.to_lowercase();
    let mut complaint = Complaint {
        kind: ProblemKind::Other,
        required: None,
        found: None,
        min_driver: None,
    };
    if lower.contains("driver does not support the required nvenc api version")
        || lower.contains("minimum required nvidia driver for nvenc")
    {
        complaint.kind = ProblemKind::DriverTooOld;
        complaint.required = word_after(stderr, "Required:").map(String::from);
        complaint.found = word_after(stderr, "Found:").map(String::from);
        complaint.min_driver = word_after(stderr, "nvenc is").map(String::from);
    } else if lower.contains("cannot load nvencodeapi64.dll")
        || lower.contains("cannot load nvencodeapi.dll")
        || lower.contains("cannot load libnvidia-encode")
    {
        complaint.kind = ProblemKind::NoDriver;
    } else if lower.contains("provided device doesn't support required nvenc features")
        || lower.contains("codec not supported")
    {
        complaint.kind = ProblemKind::CodecNotSupported;
    } else if lower.contains("no nvenc capable devices found")
        || lower.contains("openencodesessionex failed: unsupported device")
        || lower.contains("no capable devices found")
    {
        complaint.kind = ProblemKind::NoDevice;
    } else if lower.contains("unknown encoder") || lower.contains("encoder not found") {
        complaint.kind = ProblemKind::NotInBuild;
    }
    complaint
}

/// The driver's own version for a message: what was found, else «?».
pub fn shown_version(info: &DriverInfo) -> String {
    info.version.clone().unwrap_or_else(|| "?".into())
}

/// The driver needed, to say so.
pub fn needed_driver() -> &'static str {
    MIN_NVIDIA_DRIVER
}

#[cfg(windows)]
mod sys {
    use std::ffi::c_void;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn LoadLibraryW(name: *const u16) -> *mut c_void;
        fn GetProcAddress(module: *mut c_void, name: *const u8) -> *mut c_void;
        fn FreeLibrary(module: *mut c_void) -> i32;
    }

    /// A DLL, freed when dropped.
    struct Library(*mut c_void);

    impl Library {
        fn load(name: &str) -> Option<Self> {
            let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
            // SAFETY: a NUL-terminated wide string; a null result is checked.
            let module = unsafe { LoadLibraryW(wide.as_ptr()) };
            (!module.is_null()).then_some(Self(module))
        }

        /// `name` must end in NUL.
        fn symbol(&self, name: &[u8]) -> Option<*mut c_void> {
            debug_assert_eq!(name.last(), Some(&0));
            // SAFETY: a loaded module and a NUL-terminated name.
            let f = unsafe { GetProcAddress(self.0, name.as_ptr()) };
            (!f.is_null()).then_some(f)
        }
    }

    impl Drop for Library {
        fn drop(&mut self) {
            // SAFETY: loaded by `load`, freed once.
            unsafe {
                FreeLibrary(self.0);
            }
        }
    }

    /// `NvEncodeAPIGetMaxSupportedVersion` of `nvEncodeAPI64.dll`.
    pub fn max_api() -> Option<u32> {
        let lib = Library::load("nvEncodeAPI64.dll")?;
        let f = lib.symbol(b"NvEncodeAPIGetMaxSupportedVersion\0")?;
        type MaxVersion = unsafe extern "system" fn(*mut u32) -> i32;
        // SAFETY: the function's documented signature (NVENCSTATUS NVENCAPI
        // NvEncodeAPIGetMaxSupportedVersion(uint32_t*)).
        let f: MaxVersion = unsafe { std::mem::transmute::<*mut c_void, MaxVersion>(f) };
        let mut version = 0u32;
        // SAFETY: a valid pointer to a u32 for the call to fill.
        let status = unsafe { f(&mut version) };
        (status == 0 && version != 0).then_some(version)
    }

    /// The driver's version from NVML: `nvml.dll` in System32, or in
    /// NVSMI of older drivers.
    pub fn nvml_version() -> Option<String> {
        let lib = Library::load("nvml.dll").or_else(|| {
            let base = std::env::var("ProgramW6432")
                .or_else(|_| std::env::var("ProgramFiles"))
                .ok()?;
            Library::load(&format!("{base}\\NVIDIA Corporation\\NVSMI\\nvml.dll"))
        })?;
        type Init = unsafe extern "C" fn() -> i32;
        type Version = unsafe extern "C" fn(*mut u8, u32) -> i32;
        type Shutdown = unsafe extern "C" fn() -> i32;
        let init = lib.symbol(b"nvmlInit_v2\0")?;
        let version = lib.symbol(b"nvmlSystemGetDriverVersion\0")?;
        let shutdown = lib.symbol(b"nvmlShutdown\0")?;
        // SAFETY: NVML's documented signatures.
        let (init, version, shutdown) = unsafe {
            (
                std::mem::transmute::<*mut c_void, Init>(init),
                std::mem::transmute::<*mut c_void, Version>(version),
                std::mem::transmute::<*mut c_void, Shutdown>(shutdown),
            )
        };
        // SAFETY: init before use, shut down after.
        if unsafe { init() } != 0 {
            return None;
        }
        let mut buf = [0u8; 96];
        // SAFETY: the buffer and its length.
        let status = unsafe { version(buf.as_mut_ptr(), buf.len() as u32) };
        // SAFETY: after a successful init.
        unsafe {
            shutdown();
        }
        if status != 0 {
            return None;
        }
        let end = buf.iter().position(|b| *b == 0).unwrap_or(buf.len());
        let text = String::from_utf8_lossy(&buf[..end]).trim().to_string();
        (!text.is_empty()).then_some(text)
    }
}

#[cfg(not(windows))]
mod sys {
    pub fn max_api() -> Option<u32> {
        None
    }

    pub fn nvml_version() -> Option<String> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn api_versions_read_as_major_and_minor() {
        assert_eq!(api_parts(0xB1), (11, 1));
        assert_eq!(api_parts(0xC0), (12, 0));
        assert_eq!(api_parts(0xC2), (12, 2));
        assert_eq!(api_parts(0xD0), (13, 0));
        assert_eq!(api_text(0xC2), "12.2");
        assert_eq!(api_text(0xB1), "11.1");
    }

    #[test]
    fn a_driver_is_new_enough_from_api_12() {
        assert!(!api_supported(0xB1), "11.1: older than 522.25");
        assert!(!api_supported(0xBF));
        assert!(api_supported(0xC0));
        assert!(api_supported(0xC2));
        assert!(api_supported(0xD0));
        let old = DriverInfo {
            api: Some(0xB1),
            version: Some("516.94".into()),
        };
        assert!(old.present() && !old.new_enough());
        let none = DriverInfo::default();
        assert!(!none.present() && !none.new_enough());
        let new = DriverInfo {
            api: Some(0xC2),
            version: None,
        };
        assert!(new.new_enough());
        // Another driver: another key, so the encoders are checked again.
        assert_ne!(old.key(), new.key());
        assert_eq!(none.key(), "api=-;driver=-");
    }

    #[test]
    fn ffmpegs_nvenc_complaints_are_told_apart() {
        let old = classify(
            "[h264_nvenc @ 0000] Driver does not support the required nvenc API version. Required: 12.0 Found: 11.1\n\
             [h264_nvenc @ 0000] The minimum required Nvidia driver for nvenc is 522.25 or newer\n\
             Error initializing output stream 0:0",
        );
        assert_eq!(old.kind, ProblemKind::DriverTooOld);
        assert_eq!(old.required.as_deref(), Some("12.0"));
        assert_eq!(old.found.as_deref(), Some("11.1"));
        assert_eq!(old.min_driver.as_deref(), Some("522.25"));
        let only_minimum = classify(
            "[hevc_nvenc @ 01] The minimum required Nvidia driver for nvenc is 522.25 or newer",
        );
        assert_eq!(only_minimum.kind, ProblemKind::DriverTooOld);
        assert_eq!(only_minimum.found, None);
        assert_eq!(
            classify("[h264_nvenc @ 01] Cannot load nvEncodeAPI64.dll").kind,
            ProblemKind::NoDriver
        );
        assert_eq!(
            classify("[h264_nvenc @ 01] No NVENC capable devices found").kind,
            ProblemKind::NoDevice
        );
        assert_eq!(
            classify(
                "[h264_nvenc @ 01] OpenEncodeSessionEx failed: unsupported device (2): (no details)"
            )
            .kind,
            ProblemKind::NoDevice
        );
        assert_eq!(
            classify("[av1_nvenc @ 01] Provided device doesn't support required NVENC features")
                .kind,
            ProblemKind::CodecNotSupported
        );
        assert_eq!(
            classify("Unknown encoder 'av1_nvenc'").kind,
            ProblemKind::NotInBuild
        );
        assert_eq!(classify("Conversion failed!").kind, ProblemKind::Other);
    }

    #[test]
    fn smi_answers_are_read() {
        assert_eq!(parse_smi("566.36\r\n").as_deref(), Some("566.36"));
        assert_eq!(parse_smi("566.36\n566.36\n").as_deref(), Some("566.36"));
        assert_eq!(parse_smi("NVIDIA-SMI has failed"), None);
        assert_eq!(parse_smi(""), None);
    }

    #[test]
    fn asking_the_driver_never_fails() {
        // Whatever this machine has: an answer, not a crash.
        let info = driver_info();
        if let Some(api) = info.api {
            assert!(api >= 0x10, "{api:#x}");
        } else {
            assert_eq!(info.version, None);
        }
    }
}
