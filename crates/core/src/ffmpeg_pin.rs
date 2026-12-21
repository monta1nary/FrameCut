//! The ffmpeg that ships with FrameCut: one pinned build, the same in the
//! program, in `scripts\ffmpeg-pin.ps1` (read by `scripts\fetch-ffmpeg.ps1`
//! and `scripts\build-release.ps1`) and in the release workflow. A test
//! checks that the script says the same as this module.
//!
//! Checked to hold NVENC (minimum driver 522.25, NVENC API 12.0),
//! libsvtav1, librav1e, libaom, libx264, libx265, QSV and AMF.

/// The version of ffmpeg, as its banner says it.
pub const VERSION: &str = "6.0";
/// gyan.dev's «full build», static, 64-bit, GPL v3, from its GitHub mirror.
pub const URL: &str =
    "https://github.com/GyanD/codexffmpeg/releases/download/6.0/ffmpeg-6.0-full_build.zip";
/// The archive's size in bytes.
pub const SIZE: u64 = 157_599_465;
/// SHA-256 of the archive.
pub const SHA256_ZIP: &str = "f5df7a970919aa0df2a4f6df4ef0bbe85e6b7c41d343556e7210837a63b3133c";
/// SHA-256 of `bin/ffmpeg.exe` in it.
pub const SHA256_FFMPEG: &str = "b9fb1e0934e04b91b6924de97edd2e1b80fc5dfa0a7f08c32b9c5cca3a12717b";
/// SHA-256 of `bin/ffprobe.exe` in it.
pub const SHA256_FFPROBE: &str = "715cfcbe8b1d2da94074a56cb772ac63a572b85ad87ddb73b2292f96d05c1fe9";
/// The build's license.
pub const LICENSE: &str = "GPL v3";
/// The exact source of the build.
pub const SOURCE_URL: &str = "https://github.com/FFmpeg/FFmpeg/commit/ea3d24bbe3";
/// Where the builds come from.
pub const BUILDS_URL: &str = "https://www.gyan.dev/ffmpeg/builds/";

/// The oldest NVIDIA driver NVENC of this ffmpeg works with (Windows).
pub const MIN_NVIDIA_DRIVER: &str = "522.25";
/// The NVENC API that driver brings: 12.0, as `(major << 4) | minor`.
pub const MIN_NVENC_API: u32 = 0xC0;

/// Whether `hex` (any case) is the SHA-256 `expected`.
pub fn same_sha256(hex: &str, expected: &str) -> bool {
    let hex = hex.trim();
    hex.len() == 64 && hex.eq_ignore_ascii_case(expected)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The value of `$name = '…'` in the PowerShell file.
    fn ps_value(text: &str, name: &str) -> String {
        let line = text
            .lines()
            .find(|l| l.trim_start().starts_with(&format!("${name} =")))
            .unwrap_or_else(|| panic!("no ${name} in scripts/ffmpeg-pin.ps1"));
        let value = line.split_once('=').unwrap().1.trim();
        value.trim_matches(|c| c == '\'' || c == '"').to_string()
    }

    #[test]
    fn the_scripts_pin_the_same_build() {
        let text = include_str!("../../../scripts/ffmpeg-pin.ps1");
        assert_eq!(ps_value(text, "FfmpegVersion"), VERSION);
        assert_eq!(ps_value(text, "FfmpegUrl"), URL);
        assert_eq!(ps_value(text, "FfmpegSize"), SIZE.to_string());
        assert_eq!(ps_value(text, "FfmpegZipSha256"), SHA256_ZIP);
        assert_eq!(ps_value(text, "FfmpegExeSha256"), SHA256_FFMPEG);
        assert_eq!(ps_value(text, "FfprobeExeSha256"), SHA256_FFPROBE);
        assert_eq!(ps_value(text, "FfmpegSourceUrl"), SOURCE_URL);
        assert_eq!(ps_value(text, "FfmpegBuildsUrl"), BUILDS_URL);
    }

    #[test]
    fn checksums_are_compared_whole_and_without_case() {
        assert!(same_sha256(&SHA256_ZIP.to_uppercase(), SHA256_ZIP));
        assert!(same_sha256(&format!(" {SHA256_ZIP}\n"), SHA256_ZIP));
        assert!(!same_sha256(&SHA256_ZIP[..63], SHA256_ZIP));
        assert!(!same_sha256(SHA256_FFMPEG, SHA256_ZIP));
        assert!(!same_sha256("", SHA256_ZIP));
        // Every pinned checksum is 64 hex digits.
        for sum in [SHA256_ZIP, SHA256_FFMPEG, SHA256_FFPROBE] {
            assert!(sum.len() == 64 && sum.bytes().all(|b| b.is_ascii_hexdigit()));
        }
    }
}
