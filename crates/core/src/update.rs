//! «Проверить обновления»: asks GitHub for the latest release of the program's
//! repository and compares its version with this one.
//!
//! One GET of `https://api.github.com/repos/<owner>/<name>/releases/latest`,
//! when the button is pressed, and in the background at start-up once in
//! [`crate::config::UPDATE_EVERY_SECS`] while «Проверять обновления» is on. It carries a User-Agent with the program's
//! name and version (GitHub refuses requests without one) and nothing else: no
//! token, no cookies, no Windows credentials, no data about the computer or the
//! user. The answer gives a version number, the address of the release page,
//! its notes and its files; downloading and installing one is
//! [`crate::selfupdate`]'s, and only when the user says so.

use std::cmp::Ordering;
use std::fmt;

/// The program's GitHub repository, `owner/name` (a github.com address works
/// too): the one place to set it. While its owner is [`PLACEHOLDER_OWNER`] (a fork that blanked it out)
/// (or it is empty) there is no check: the button is disabled, nothing is sent.
pub const REPOSITORY: &str = "monta1nary/FrameCut";

/// The owner [`REPOSITORY`] has until the real one is written in.
pub const PLACEHOLDER_OWNER: &str = "OWNER";

/// Overrides [`REPOSITORY`], to try the check before the address is set.
pub const REPOSITORY_ENV: &str = "FRAMECUT_UPDATE_REPO";

/// How long each step of the request (name lookup, connection, answer) may take.
const TIMEOUT_MS: u32 = 5_000;
/// Each step of a download may take this long (the whole of it any time).
const DOWNLOAD_TIMEOUT_MS: u32 = 30_000;
/// A release answer is a few kilobytes; anything far larger is not one.
const MAX_ANSWER: usize = 4 << 20;

/// The repository to ask, if one is set.
pub fn repository() -> Option<Repository> {
    let env = std::env::var(REPOSITORY_ENV)
        .ok()
        .filter(|s| !s.trim().is_empty());
    configured(env.as_deref().unwrap_or(REPOSITORY))
}

/// `text` as a repository, unless it is the placeholder.
fn configured(text: &str) -> Option<Repository> {
    Repository::parse(text).filter(|r| !r.owner.eq_ignore_ascii_case(PLACEHOLDER_OWNER))
}

/// Seconds since 1970, the clock the background check is timed by.
pub fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Whether the background check runs at this start: switched on, and
/// [`crate::config::UPDATE_EVERY_SECS`] since the last one (or the clock went back).
pub fn due(enabled: bool, last_checked: u64, now: u64) -> bool {
    enabled && (now < last_checked || now - last_checked >= crate::config::UPDATE_EVERY_SECS)
}

/// A release remembered from an earlier check that is still newer than `current`.
pub fn still_newer(note: Option<&crate::config::UpdateNote>, current: &str) -> bool {
    note.is_some_and(|n| compare(&n.version, current) == Ordering::Greater)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Repository {
    pub owner: String,
    pub name: String,
}

impl Repository {
    /// `owner/name` or `https://github.com/owner/name` (with or without `.git`
    /// and a trailing slash). Anything else, including an empty text, is `None`.
    pub fn parse(text: &str) -> Option<Self> {
        let t = text.trim();
        let t = t
            .strip_prefix("https://")
            .or_else(|| t.strip_prefix("http://"))
            .unwrap_or(t);
        let t = t.strip_prefix("www.").unwrap_or(t);
        let t = t.strip_prefix("github.com/").unwrap_or(t);
        let t = t.trim_end_matches('/');
        let t = t.strip_suffix(".git").unwrap_or(t);
        let mut parts = t.split('/');
        let (owner, name) = (parts.next()?, parts.next()?);
        let valid = |s: &str| {
            !s.is_empty()
                && s.len() <= 100
                && s != "."
                && s != ".."
                && s.chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        };
        (parts.next().is_none() && valid(owner) && valid(name)).then(|| Self {
            owner: owner.to_string(),
            name: name.to_string(),
        })
    }

    fn api_path(&self) -> String {
        format!("/repos/{}/{}/releases/latest", self.owner, self.name)
    }

    /// The repository on github.com.
    pub fn home_page(&self) -> String {
        format!("https://github.com/{}/{}", self.owner, self.name)
    }

    /// Its releases on github.com, where the files of each version are.
    pub fn releases_page(&self) -> String {
        format!("{}/releases", self.home_page())
    }
}

impl fmt::Display for Repository {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.owner, self.name)
    }
}

/// The latest release.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Release {
    /// Its tag without a leading `v`: "1.2.0".
    pub version: String,
    /// The release page on github.com, where its files are.
    pub page: String,
    /// What it says about itself (Markdown), for «Что нового».
    pub notes: String,
    /// Its files.
    pub assets: Vec<Asset>,
}

/// A file of a release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asset {
    pub name: String,
    /// `https://github.com/<owner>/<name>/releases/download/...`.
    pub url: String,
    pub size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// The release is newer than this program.
    Newer(Release),
    Same(Release),
    /// This program is newer than the release (a build ahead of it).
    Older(Release),
}

impl Outcome {
    pub fn release(&self) -> &Release {
        match self {
            Self::Newer(r) | Self::Same(r) | Self::Older(r) => r,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// No connection, no name lookup, no answer in time, a failed TLS handshake.
    Offline(String),
    /// 404: the repository has no published release, or there is no such repository.
    NoRelease,
    /// 403 / 429: GitHub limits requests without a token (60 an hour per address).
    RateLimited,
    Status(u16),
    BadAnswer(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Offline(why) => f.write_str(&crate::tr!("update.offline", why = why)),
            Self::NoRelease => f.write_str(crate::i18n::t("update.no_release")),
            Self::RateLimited => f.write_str(crate::i18n::t("update.rate_limited")),
            Self::Status(code) => f.write_str(&crate::tr!("update.status", code = code)),
            Self::BadAnswer(why) => f.write_str(&crate::tr!("update.bad_answer", why = why)),
        }
    }
}

impl std::error::Error for Error {}

/// Asks GitHub for the latest release of `repository` and compares it with
/// `current`, this program's version. Blocks for up to a few times [`TIMEOUT_MS`].
pub fn check(repository: &Repository, current: &str) -> Result<Outcome, Error> {
    let agent = format!("FrameCut/{current}");
    let (status, body) = http::get("api.github.com", &repository.api_path(), &agent)?;
    answer(status, &body, current)
}

/// What an answer of GitHub means.
fn answer(status: u16, body: &[u8], current: &str) -> Result<Outcome, Error> {
    match status {
        200 => {
            let release = parse_release(body)?;
            Ok(match compare(&release.version, current) {
                Ordering::Greater => Outcome::Newer(release),
                Ordering::Equal => Outcome::Same(release),
                Ordering::Less => Outcome::Older(release),
            })
        }
        404 => Err(Error::NoRelease),
        403 | 429 => Err(Error::RateLimited),
        other => Err(Error::Status(other)),
    }
}

/// `tag_name` and `html_url` of a release, as the GitHub API gives it.
fn parse_release(body: &[u8]) -> Result<Release, Error> {
    let value: serde_json::Value = serde_json::from_slice(body)
        .map_err(|e| Error::BadAnswer(crate::tr!("update.not_json", error = e)))?;
    let tag = value["tag_name"]
        .as_str()
        .ok_or_else(|| Error::BadAnswer(crate::tr!("update.missing", field = "tag_name")))?;
    let version = tag.trim().trim_start_matches(['v', 'V']).to_string();
    if !version.starts_with(|c: char| c.is_ascii_digit()) {
        return Err(Error::BadAnswer(crate::tr!("update.bad_tag", tag = tag)));
    }
    let page = value["html_url"]
        .as_str()
        .ok_or_else(|| Error::BadAnswer(crate::tr!("update.missing", field = "html_url")))?;
    // Only a page of github.com is ever offered for opening.
    if !github_address(page) {
        return Err(Error::BadAnswer(crate::tr!("update.bad_page", page = page)));
    }
    // «latest» never is a pre-release or a draft; should one come, it is not offered.
    if value["prerelease"].as_bool() == Some(true) || value["draft"].as_bool() == Some(true) {
        return Err(Error::NoRelease);
    }
    let assets = value["assets"]
        .as_array()
        .map(|list| {
            list.iter()
                .filter_map(|a| {
                    let url = a["browser_download_url"].as_str()?;
                    let name = a["name"].as_str()?;
                    github_address(url).then(|| Asset {
                        name: name.to_string(),
                        url: url.to_string(),
                        size: a["size"].as_u64().unwrap_or(0),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(Release {
        version,
        page: page.to_string(),
        notes: value["body"]
            .as_str()
            .unwrap_or_default()
            .trim()
            .to_string(),
        assets,
    })
}

/// An address of github.com, without anything odd in it.
fn github_address(url: &str) -> bool {
    url.starts_with("https://github.com/") && url.chars().all(|c| c.is_ascii_graphic())
}

/// How much of a download has come, and of how much (when the server said).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Progress {
    pub done: u64,
    pub total: Option<u64>,
}

/// Downloads `url` (https, redirects followed) into `sink`, telling
/// `progress` after each piece. `cancel` stops it between pieces. The status
/// code is checked: anything but 200 is an error.
pub fn download(
    url: &str,
    agent: &str,
    sink: &mut dyn std::io::Write,
    progress: &mut dyn FnMut(Progress),
    cancel: &crate::CancelToken,
) -> Result<(), Error> {
    let status = http::download(url, agent, sink, progress, cancel)?;
    match status {
        200 => Ok(()),
        404 => Err(Error::NoRelease),
        403 | 429 => Err(Error::RateLimited),
        other => Err(Error::Status(other)),
    }
}

/// Compares version numbers like "1.10.0" and "1.9", "2.0.0-beta.2" and
/// "2.0.0" (a pre-release is older than the release); a leading `v` and
/// build metadata after `+` are ignored.
pub fn compare(a: &str, b: &str) -> Ordering {
    let (a_numbers, a_pre) = split_version(a);
    let (b_numbers, b_pre) = split_version(b);
    for k in 0..a_numbers.len().max(b_numbers.len()) {
        let order = a_numbers
            .get(k)
            .unwrap_or(&0)
            .cmp(b_numbers.get(k).unwrap_or(&0));
        if order != Ordering::Equal {
            return order;
        }
    }
    match (a_pre, b_pre) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(x), Some(y)) => compare_pre_release(x, y),
    }
}

fn split_version(v: &str) -> (Vec<u64>, Option<&str>) {
    let v = v.trim().trim_start_matches(['v', 'V']);
    let v = v.split('+').next().unwrap_or(v);
    let (numbers, pre) = match v.split_once('-') {
        Some((numbers, pre)) => (numbers, Some(pre)),
        None => (v, None),
    };
    (
        numbers.split('.').map(|n| n.parse().unwrap_or(0)).collect(),
        pre,
    )
}

/// Semantic-versioning order of pre-release parts: numbers by value and below words.
fn compare_pre_release(a: &str, b: &str) -> Ordering {
    let mut a_parts = a.split('.');
    let mut b_parts = b.split('.');
    loop {
        let order = match (a_parts.next(), b_parts.next()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) => match (x.parse::<u64>(), y.parse::<u64>()) {
                (Ok(x), Ok(y)) => x.cmp(&y),
                (Ok(_), Err(_)) => Ordering::Less,
                (Err(_), Ok(_)) => Ordering::Greater,
                (Err(_), Err(_)) => x.cmp(y),
            },
        };
        if order != Ordering::Equal {
            return order;
        }
    }
}

/// WinHTTP: the system's proxy settings apply, cookies are off and Windows
/// credentials are never sent.
#[cfg(windows)]
mod http {
    use super::{DOWNLOAD_TIMEOUT_MS, Error, MAX_ANSWER, TIMEOUT_MS};
    use std::ffi::c_void;
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::Foundation::GetLastError;
    use windows_sys::Win32::Networking::WinHttp::{
        ERROR_WINHTTP_CANNOT_CONNECT, ERROR_WINHTTP_CONNECTION_ERROR,
        ERROR_WINHTTP_NAME_NOT_RESOLVED, ERROR_WINHTTP_SECURE_FAILURE, ERROR_WINHTTP_TIMEOUT,
        WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_ADDREQ_FLAG_ADD,
        WINHTTP_AUTOLOGON_SECURITY_LEVEL_HIGH, WINHTTP_DISABLE_COOKIES, WINHTTP_FLAG_SECURE,
        WINHTTP_OPTION_AUTOLOGON_POLICY, WINHTTP_OPTION_DISABLE_FEATURE,
        WINHTTP_QUERY_CONTENT_LENGTH, WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE,
        WinHttpAddRequestHeaders, WinHttpCloseHandle, WinHttpConnect, WinHttpOpen,
        WinHttpOpenRequest, WinHttpQueryDataAvailable, WinHttpQueryHeaders, WinHttpReadData,
        WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetOption, WinHttpSetTimeouts,
    };

    struct Handle(*mut c_void);

    impl Drop for Handle {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: a handle WinHTTP gave and nobody closed.
                unsafe { WinHttpCloseHandle(self.0) };
            }
        }
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    /// The last WinHTTP error, in words for the user.
    fn failed(step: &str) -> Error {
        // SAFETY: no arguments; reads the calling thread's last error.
        let code = unsafe { GetLastError() };
        Error::Offline(match code {
            ERROR_WINHTTP_NAME_NOT_RESOLVED => crate::i18n::t("update.no_name").into(),
            ERROR_WINHTTP_CANNOT_CONNECT | ERROR_WINHTTP_CONNECTION_ERROR => {
                crate::i18n::t("update.no_connect").into()
            }
            ERROR_WINHTTP_TIMEOUT => crate::i18n::t("update.timeout").into(),
            ERROR_WINHTTP_SECURE_FAILURE => crate::i18n::t("update.no_tls").into(),
            _ => crate::tr!("update.step_error", step = step, code = code),
        })
    }

    fn set_option(handle: &Handle, option: u32, value: u32) {
        // SAFETY: the option takes a DWORD; failing leaves WinHTTP's default.
        unsafe { WinHttpSetOption(handle.0, option, (&raw const value).cast(), 4) };
    }

    /// `https://host/path?query` as host and the rest.
    fn split_url(url: &str) -> Option<(&str, &str)> {
        let rest = url.strip_prefix("https://")?;
        let slash = rest.find('/').unwrap_or(rest.len());
        let (host, path) = rest.split_at(slash);
        (!host.is_empty() && !host.contains(['@', ':']))
            .then_some((host, if path.is_empty() { "/" } else { path }))
    }

    /// `GET url`, its body handed to `sink` piece by piece: the status code.
    pub fn download(
        url: &str,
        agent: &str,
        sink: &mut dyn std::io::Write,
        progress: &mut dyn FnMut(super::Progress),
        cancel: &crate::CancelToken,
    ) -> Result<u16, Error> {
        let (host, path) = split_url(url)
            .ok_or_else(|| Error::BadAnswer(crate::tr!("update.bad_page", page = url)))?;
        // A file of a hundred megabytes: each read may wait longer than a page.
        request(host, path, agent, "", DOWNLOAD_TIMEOUT_MS, |request| {
            // SAFETY: `request` is a live request handle with its answer received.
            unsafe {
                let mut length = 0u32;
                let mut size = 4u32;
                let total = (WinHttpQueryHeaders(
                    request,
                    WINHTTP_QUERY_CONTENT_LENGTH | WINHTTP_QUERY_FLAG_NUMBER,
                    null(),
                    (&raw mut length).cast(),
                    &mut size,
                    null_mut(),
                ) != 0)
                    .then_some(u64::from(length));
                let mut done = 0u64;
                progress(super::Progress { done, total });
                let mut buf = vec![0u8; 256 * 1024];
                loop {
                    if cancel.is_cancelled() {
                        return Err(Error::Offline(crate::i18n::t("update.cancelled").into()));
                    }
                    let mut read = 0u32;
                    if WinHttpReadData(
                        request,
                        buf.as_mut_ptr().cast(),
                        buf.len() as u32,
                        &mut read,
                    ) == 0
                    {
                        return Err(failed("WinHttpReadData"));
                    }
                    if read == 0 {
                        break;
                    }
                    sink.write_all(&buf[..read as usize])
                        .map_err(|e| Error::BadAnswer(e.to_string()))?;
                    done += u64::from(read);
                    progress(super::Progress { done, total });
                }
                Ok(())
            }
        })
    }

    /// `GET https://<host><path>`: the status code and the body.
    pub fn get(host: &str, path: &str, agent: &str) -> Result<(u16, Vec<u8>), Error> {
        let mut body = Vec::new();
        let status = request(
            host,
            path,
            agent,
            "Accept: application/vnd.github+json\r\nX-GitHub-Api-Version: 2022-11-28",
            TIMEOUT_MS,
            |request| read_all(request, &mut body),
        )?;
        Ok((status, body))
    }

    /// The whole answer of `request`, at most [`MAX_ANSWER`].
    fn read_all(request: *mut c_void, body: &mut Vec<u8>) -> Result<(), Error> {
        // SAFETY: `request` is a live request handle with its answer received.
        unsafe {
            loop {
                let mut available = 0u32;
                if WinHttpQueryDataAvailable(request, &mut available) == 0 {
                    return Err(failed("WinHttpQueryDataAvailable"));
                }
                if available == 0 {
                    break;
                }
                let start = body.len();
                if start + available as usize > MAX_ANSWER {
                    return Err(Error::BadAnswer(crate::i18n::t("update.too_long").into()));
                }
                body.resize(start + available as usize, 0);
                let mut read = 0u32;
                if WinHttpReadData(
                    request,
                    body.as_mut_ptr().add(start).cast(),
                    available,
                    &mut read,
                ) == 0
                {
                    return Err(failed("WinHttpReadData"));
                }
                body.truncate(start + read as usize);
                if read == 0 {
                    break;
                }
            }
        }
        Ok(())
    }

    /// One GET over https, `headers` added; `read` takes the answer once its
    /// status is known. Returns the status code.
    fn request(
        host: &str,
        path: &str,
        agent: &str,
        headers: &str,
        timeout_ms: u32,
        read: impl FnOnce(*mut c_void) -> Result<(), Error>,
    ) -> Result<u16, Error> {
        let timeout = timeout_ms as i32;
        // SAFETY: every string passed is NUL terminated and outlives the call;
        // handles are closed by `Handle` after their children.
        unsafe {
            let session = Handle(WinHttpOpen(
                wide(agent).as_ptr(),
                WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                null(),
                null(),
                0,
            ));
            if session.0.is_null() {
                return Err(failed("WinHttpOpen"));
            }
            WinHttpSetTimeouts(session.0, timeout, timeout, timeout, timeout);
            let connect = Handle(WinHttpConnect(session.0, wide(host).as_ptr(), 443, 0));
            if connect.0.is_null() {
                return Err(failed("WinHttpConnect"));
            }
            let request = Handle(WinHttpOpenRequest(
                connect.0,
                wide("GET").as_ptr(),
                wide(path).as_ptr(),
                null(),
                null(),
                null(),
                WINHTTP_FLAG_SECURE,
            ));
            if request.0.is_null() {
                return Err(failed("WinHttpOpenRequest"));
            }
            set_option(
                &request,
                WINHTTP_OPTION_DISABLE_FEATURE,
                WINHTTP_DISABLE_COOKIES,
            );
            set_option(
                &request,
                WINHTTP_OPTION_AUTOLOGON_POLICY,
                WINHTTP_AUTOLOGON_SECURITY_LEVEL_HIGH,
            );
            if !headers.is_empty() {
                let headers = wide(headers);
                WinHttpAddRequestHeaders(
                    request.0,
                    headers.as_ptr(),
                    u32::MAX,
                    WINHTTP_ADDREQ_FLAG_ADD,
                );
            }
            if WinHttpSendRequest(request.0, null(), 0, null(), 0, 0, 0) == 0 {
                return Err(failed("WinHttpSendRequest"));
            }
            if WinHttpReceiveResponse(request.0, null_mut()) == 0 {
                return Err(failed("WinHttpReceiveResponse"));
            }
            let mut status = 0u32;
            let mut size = 4u32;
            if WinHttpQueryHeaders(
                request.0,
                WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                null(),
                (&raw mut status).cast(),
                &mut size,
                null_mut(),
            ) == 0
            {
                return Err(failed("WinHttpQueryHeaders"));
            }
            // Only a good answer is read whole; an error page is not saved.
            if status == 200 || headers.contains("github+json") {
                read(request.0)?;
            }
            Ok(status as u16)
        }
    }
}

/// curl, which every desktop Linux and macOS has.
#[cfg(not(windows))]
mod http {
    use super::{Error, MAX_ANSWER, TIMEOUT_MS};
    use std::process::Command;

    pub fn get(host: &str, path: &str, agent: &str) -> Result<(u16, Vec<u8>), Error> {
        let output = Command::new("curl")
            .args(["--silent", "--show-error", "--location", "--max-time"])
            .arg((TIMEOUT_MS / 1000 * 2).to_string())
            .args([
                "--user-agent",
                agent,
                "--header",
                "Accept: application/vnd.github+json",
            ])
            .args(["--write-out", "\n%{http_code}"])
            .arg(format!("https://{host}{path}"))
            .output()
            .map_err(|e| Error::Offline(format!("curl: {e}")))?;
        if !output.status.success() {
            return Err(Error::Offline(
                String::from_utf8_lossy(&output.stderr).trim().to_string(),
            ));
        }
        let mut body = output.stdout;
        let split = body.iter().rposition(|&b| b == b'\n').unwrap_or(0);
        let status = String::from_utf8_lossy(&body[split..])
            .trim()
            .parse()
            .unwrap_or(0);
        body.truncate(split);
        if body.len() > MAX_ANSWER {
            return Err(Error::BadAnswer(crate::i18n::t("update.too_long").into()));
        }
        Ok((status, body))
    }

    /// curl into a temporary file, then into `sink`.
    pub fn download(
        url: &str,
        agent: &str,
        sink: &mut dyn std::io::Write,
        progress: &mut dyn FnMut(super::Progress),
        cancel: &crate::CancelToken,
    ) -> Result<u16, Error> {
        let file = std::env::temp_dir().join(format!("framecut-dl-{}", std::process::id()));
        let output = Command::new("curl")
            .args([
                "--silent",
                "--show-error",
                "--location",
                "--user-agent",
                agent,
            ])
            .args(["--write-out", "%{http_code}", "--output"])
            .arg(&file)
            .arg(url)
            .output()
            .map_err(|e| Error::Offline(format!("curl: {e}")))?;
        let status = String::from_utf8_lossy(&output.stdout)
            .trim()
            .parse()
            .unwrap_or(0);
        let data = std::fs::read(&file).unwrap_or_default();
        let _ = std::fs::remove_file(&file);
        if cancel.is_cancelled() {
            return Err(Error::Offline(crate::i18n::t("update.cancelled").into()));
        }
        sink.write_all(&data)
            .map_err(|e| Error::BadAnswer(e.to_string()))?;
        let done = data.len() as u64;
        progress(super::Progress {
            done,
            total: Some(done),
        });
        Ok(status)
    }
}

/// Days since 1970-01-01 of a civil date (Howard Hinnant's algorithm).
fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m = i64::from(month);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// A civil date of days since 1970-01-01.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(month <= 2), month, day)
}

/// «Проверено сегодня в 13:05», «вчера в 9:40», «16.12.2026 в 13:05»: when
/// the check was (`checked`, seconds since 1970) by the local clock, which
/// reads `local_now` at `now`.
pub fn checked_text(checked: u64, now: u64, local_now: crate::export::Stamp) -> String {
    let local_secs = days_from_civil(
        i64::from(local_now.year),
        u32::from(local_now.month),
        u32::from(local_now.day),
    ) * 86_400
        + i64::from(local_now.hour) * 3600
        + i64::from(local_now.minute) * 60
        + i64::from(local_now.second);
    // The time zone's offset, to the minute.
    let offset = ((local_secs - now as i64) as f64 / 60.0).round() as i64 * 60;
    let at = checked as i64 + offset;
    let (day, rest) = (at.div_euclid(86_400), at.rem_euclid(86_400));
    let today = local_secs.div_euclid(86_400);
    let time = format!("{}:{:02}", rest / 3600, rest / 60 % 60);
    if day == today {
        crate::tr!("update.checked_today", time = time)
    } else if day == today - 1 {
        crate::tr!("update.checked_yesterday", time = time)
    } else {
        let (y, m, d) = civil_from_days(day);
        crate::tr!(
            "update.checked_on",
            date = format!("{d:02}.{m:02}.{y}"),
            time = time
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repository_addresses() {
        let repo = |o: &str, n: &str| {
            Some(Repository {
                owner: o.into(),
                name: n.into(),
            })
        };
        assert_eq!(Repository::parse("owner/name"), repo("owner", "name"));
        assert_eq!(
            Repository::parse(" https://github.com/Some-One/frame.cut.git/ "),
            repo("Some-One", "frame.cut")
        );
        assert_eq!(Repository::parse("github.com/a_b/c-d"), repo("a_b", "c-d"));
        assert_eq!(
            Repository::parse("owner/name").unwrap().to_string(),
            "owner/name"
        );
        assert_eq!(
            Repository::parse("o/n").unwrap().releases_page(),
            "https://github.com/o/n/releases"
        );
        assert_eq!(
            Repository::parse("owner/name").unwrap().api_path(),
            "/repos/owner/name/releases/latest"
        );
        for bad in [
            "",
            "   ",
            "owner",
            "owner/",
            "/name",
            "a/b/c",
            "https://github.com/a/b/releases",
            "../x",
            "a b/c",
            "о/н",
            "a/b?x=1",
        ] {
            assert_eq!(Repository::parse(bad), None, "{bad}");
        }
        // Not set: the button is disabled.
        // The placeholder asks nothing; a real owner does.
        assert_eq!(configured("OWNER/FrameCut"), None);
        assert_eq!(
            configured(REPOSITORY),
            Repository::parse("monta1nary/FrameCut")
        );
        assert_eq!(configured("owner/FrameCut"), None, "case aside");
        assert_eq!(configured(""), None);
        assert!(configured("someone/FrameCut").is_some());
    }

    #[test]
    fn the_background_check_runs_once_in_three_days() {
        let every = crate::config::UPDATE_EVERY_SECS;
        assert_eq!(every, 3 * 24 * 60 * 60);
        let now = 1_800_000_000;
        assert!(due(true, 0, now), "never checked");
        assert!(!due(true, now - every + 1, now));
        assert!(due(true, now - every, now));
        assert!(due(true, now + 3600, now), "the clock went back");
        assert!(!due(false, 0, now), "switched off");
    }

    #[test]
    fn a_remembered_release_shows_only_while_newer() {
        let note = |v: &str| crate::config::UpdateNote {
            version: v.into(),
            page: "https://github.com/o/n/releases/tag/v1".into(),
        };
        assert!(still_newer(Some(&note("0.6.0")), "0.5.0"));
        assert!(!still_newer(Some(&note("0.5.0")), "0.5.0"), "updated since");
        assert!(!still_newer(Some(&note("0.4.1")), "0.5.0"));
        assert!(!still_newer(None, "0.5.0"));
    }

    #[test]
    fn version_order() {
        use Ordering::*;
        for (a, b, order) in [
            ("1.2.0", "1.2.0", Equal),
            ("v1.2.0", "1.2", Equal),
            ("1.10.0", "1.9.9", Greater),
            ("0.1.0", "0.2.0", Less),
            ("2.0.0-beta.2", "2.0.0", Less),
            ("2.0.0-beta.10", "2.0.0-beta.2", Greater),
            ("2.0.0-beta", "2.0.0-alpha", Greater),
            ("2.0.0-1", "2.0.0-alpha", Less),
            ("2.0.0-beta", "2.0.0-beta.1", Less),
            ("1.0.0+build.5", "1.0.0", Equal),
        ] {
            assert_eq!(compare(a, b), order, "{a} vs {b}");
            assert_eq!(compare(b, a), order.reverse(), "{b} vs {a}");
        }
    }

    const RELEASE: &str = r#"{"url":"https://api.github.com/repos/o/n/releases/1","html_url":"https://github.com/o/n/releases/tag/v0.2.0","tag_name":"v0.2.0","name":"FrameCut 0.2.0","draft":false,"prerelease":false,"assets":[]}"#;

    #[test]
    fn answers() {
        let release = Release {
            version: "0.2.0".into(),
            page: "https://github.com/o/n/releases/tag/v0.2.0".into(),
            ..Release::default()
        };
        assert_eq!(
            answer(200, RELEASE.as_bytes(), "0.1.0"),
            Ok(Outcome::Newer(release.clone()))
        );
        assert_eq!(
            answer(200, RELEASE.as_bytes(), "0.2.0"),
            Ok(Outcome::Same(release.clone()))
        );
        assert_eq!(
            answer(200, RELEASE.as_bytes(), "0.3.0-dev"),
            Ok(Outcome::Older(release.clone()))
        );
        assert_eq!(Outcome::Same(release.clone()).release(), &release);
        assert_eq!(
            answer(404, b"{\"message\":\"Not Found\"}", "0.1.0"),
            Err(Error::NoRelease)
        );
        assert_eq!(answer(403, b"{}", "0.1.0"), Err(Error::RateLimited));
        assert_eq!(answer(429, b"", "0.1.0"), Err(Error::RateLimited));
        assert_eq!(answer(502, b"", "0.1.0"), Err(Error::Status(502)));
        assert!(matches!(
            answer(200, b"<html>", "0.1.0"),
            Err(Error::BadAnswer(_))
        ));
        assert!(matches!(
            answer(200, br#"{"html_url":"https://github.com/o/n"}"#, "0.1.0"),
            Err(Error::BadAnswer(_))
        ));
        assert!(matches!(
            answer(
                200,
                br#"{"tag_name":"nightly","html_url":"https://github.com/o/n"}"#,
                "0.1.0"
            ),
            Err(Error::BadAnswer(_))
        ));
        // Only github.com pages are offered.
        assert!(matches!(
            answer(
                200,
                br#"{"tag_name":"v9","html_url":"https://evil.example/x"}"#,
                "0.1.0"
            ),
            Err(Error::BadAnswer(_))
        ));
        assert!(matches!(
            answer(
                200,
                br#"{"tag_name":"v9","html_url":"file:///C:/x"}"#,
                "0.1.0"
            ),
            Err(Error::BadAnswer(_))
        ));
        assert!(
            Error::Offline("нет ответа".into())
                .to_string()
                .contains("интернет")
        );
    }

    #[test]
    fn a_release_gives_its_notes_and_files_and_pre_releases_are_not_offered() {
        let full = r#"{"html_url":"https://github.com/o/n/releases/tag/v0.6.0","tag_name":"v0.6.0",
            "prerelease":false,"draft":false,"body":"Добавлено:\n\n- Скорость.\n",
            "assets":[
              {"name":"FrameCut-0.6.0.zip","size":140000000,
               "browser_download_url":"https://github.com/o/n/releases/download/v0.6.0/FrameCut-0.6.0.zip"},
              {"name":"FrameCut-0.6.0.zip.sha256","size":85,
               "browser_download_url":"https://github.com/o/n/releases/download/v0.6.0/FrameCut-0.6.0.zip.sha256"},
              {"name":"elsewhere.zip","size":1,"browser_download_url":"https://evil.example/x.zip"}
            ]}"#;
        let Ok(Outcome::Newer(r)) = answer(200, full.as_bytes(), "0.5.0") else {
            panic!("newer")
        };
        assert_eq!(r.version, "0.6.0");
        assert_eq!(r.notes, "Добавлено:\n\n- Скорость.");
        assert_eq!(r.assets.len(), 2, "only files on github.com");
        assert_eq!(r.assets[0].name, "FrameCut-0.6.0.zip");
        assert_eq!(r.assets[0].size, 140_000_000);
        let pre = full.replace(r#""prerelease":false"#, r#""prerelease":true"#);
        assert_eq!(answer(200, pre.as_bytes(), "0.5.0"), Err(Error::NoRelease));
        let draft = full.replace(r#""draft":false"#, r#""draft":true"#);
        assert_eq!(
            answer(200, draft.as_bytes(), "0.5.0"),
            Err(Error::NoRelease)
        );
    }

    /// No network: a name that never resolves (`.invalid` is reserved for this).
    /// Run by hand: `cargo test -p framecut-core update -- --ignored`.
    #[test]
    #[ignore = "makes a DNS lookup"]
    fn unreachable_host_is_offline() {
        let started = std::time::Instant::now();
        let result = http::get("framecut-update-check.invalid", "/", "FrameCut/test");
        assert!(matches!(result, Err(Error::Offline(_))), "{result:?}");
        assert!(started.elapsed().as_secs() < 60);
    }

    /// The real API, for the repository in FRAMECUT_UPDATE_REPO.
    #[test]
    #[ignore = "asks api.github.com"]
    fn real_repository() {
        let Some(repository) = repository() else {
            eprintln!("FRAMECUT_UPDATE_REPO is not set");
            return;
        };
        let result = check(&repository, "0.0.1");
        eprintln!("{repository}: {result:?}");
        match result {
            Ok(outcome) => assert!(outcome.release().page.starts_with("https://github.com/")),
            Err(e) => assert!(matches!(e, Error::NoRelease | Error::RateLimited), "{e}"),
        }
    }

    #[test]
    fn the_check_is_told_by_the_local_clock() {
        crate::i18n::scoped(crate::i18n::Lang::En, told_by_the_local_clock);
    }

    fn told_by_the_local_clock() {
        let stamp = |day, hour, minute| crate::export::Stamp {
            year: 2026,
            month: 12,
            day,
            hour,
            minute,
            second: 0,
        };
        // 2026-12-18 10:05 UTC; the clock is three hours ahead.
        let now = (days_from_civil(2026, 12, 18) * 86_400 + 10 * 3600 + 5 * 60) as u64;
        let local = stamp(18, 13, 5);
        assert_eq!(checked_text(now, now, local), "Checked today at 13:05");
        // 13 hours before is just after local midnight: still today.
        assert_eq!(
            checked_text(now - 13 * 3600, now, local),
            "Checked today at 0:05"
        );
        assert_eq!(
            checked_text(now - 14 * 3600, now, local),
            "Checked yesterday at 23:05"
        );
        assert_eq!(
            checked_text(now - 2 * 86_400, now, local),
            "Checked on 16.12.2026 at 13:05"
        );
        // Just after local midnight, a check before it was yesterday.
        let late = now + 11 * 3600;
        assert_eq!(
            checked_text(late - 3600, late, stamp(19, 0, 5)),
            "Checked yesterday at 23:05"
        );
        assert_eq!(civil_from_days(days_from_civil(2024, 2, 29)), (2024, 2, 29));
        assert_eq!(days_from_civil(1970, 1, 1), 0);
    }
}
