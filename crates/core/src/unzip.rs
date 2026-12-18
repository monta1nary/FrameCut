//! Unpacks the update's zip: entries stored or deflated (what .NET's
//! ZipFile and every common tool writes), each checked against its CRC-32.
//! No ZIP64 (the release is far below 4 GB), no encryption.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};

/// One file of the archive, as its central directory lists it.
#[derive(Debug, Clone)]
pub struct Entry {
    /// The name inside the archive, with `/` between folders.
    pub name: String,
    method: u16,
    crc: u32,
    compressed: u64,
    size: u64,
    local: u64,
}

impl Entry {
    pub fn is_dir(&self) -> bool {
        self.name.ends_with('/')
    }
}

#[derive(Debug)]
pub enum Error {
    Io(std::io::Error),
    /// Not a zip, or one this reader does not take.
    Format(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(e) => write!(f, "{e}"),
            Self::Format(why) => f.write_str(why),
        }
    }
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

fn bad(why: &str) -> Error {
    Error::Format(why.to_string())
}

fn u16_at(b: &[u8], i: usize) -> u16 {
    u16::from_le_bytes([b[i], b[i + 1]])
}

fn u32_at(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]])
}

/// The entries of the zip at `path`.
pub fn entries(path: &Path) -> Result<Vec<Entry>, Error> {
    let mut f = File::open(path)?;
    let len = f.seek(SeekFrom::End(0))?;
    // The end record is 22 bytes and a comment of up to 65535.
    let tail_len = len.min(22 + 65_535);
    f.seek(SeekFrom::Start(len - tail_len))?;
    let mut tail = vec![0u8; tail_len as usize];
    f.read_exact(&mut tail)?;
    let end = (0..tail.len().saturating_sub(21))
        .rev()
        .find(|&i| u32_at(&tail, i) == 0x0605_4b50)
        .ok_or_else(|| bad("no end of central directory"))?;
    let count = u16_at(&tail, end + 10) as usize;
    let dir_size = u32_at(&tail, end + 12) as u64;
    let dir_start = u32_at(&tail, end + 16) as u64;
    if count == 0xFFFF || dir_start == 0xFFFF_FFFF {
        return Err(bad("ZIP64 is not supported"));
    }
    if dir_start + dir_size > len {
        return Err(bad("central directory outside the file"));
    }
    f.seek(SeekFrom::Start(dir_start))?;
    let mut dir = vec![0u8; dir_size as usize];
    f.read_exact(&mut dir)?;
    let mut out = Vec::with_capacity(count);
    let mut i = 0;
    for _ in 0..count {
        if i + 46 > dir.len() || u32_at(&dir, i) != 0x0201_4b50 {
            return Err(bad("broken central directory"));
        }
        let flags = u16_at(&dir, i + 8);
        let method = u16_at(&dir, i + 10);
        let crc = u32_at(&dir, i + 16);
        let compressed = u32_at(&dir, i + 20) as u64;
        let size = u32_at(&dir, i + 24) as u64;
        let name_len = u16_at(&dir, i + 28) as usize;
        let extra_len = u16_at(&dir, i + 30) as usize;
        let comment_len = u16_at(&dir, i + 32) as usize;
        let local = u32_at(&dir, i + 42) as u64;
        let name_end = i + 46 + name_len;
        if name_end > dir.len() {
            return Err(bad("broken central directory"));
        }
        if flags & 1 != 0 {
            return Err(bad("encrypted entries are not supported"));
        }
        // Names are UTF-8 (flag 11) or, from old tools, the DOS code page:
        // the program's own archive has ASCII names only.
        let name = String::from_utf8_lossy(&dir[i + 46..name_end]).replace('\\', "/");
        out.push(Entry {
            name,
            method,
            crc,
            compressed,
            size,
            local,
        });
        i = name_end + extra_len + comment_len;
    }
    Ok(out)
}

/// The bytes of `entry`, unpacked and checked.
pub fn read(path: &Path, entry: &Entry) -> Result<Vec<u8>, Error> {
    let mut f = File::open(path)?;
    f.seek(SeekFrom::Start(entry.local))?;
    let mut header = [0u8; 30];
    f.read_exact(&mut header)?;
    if u32_at(&header, 0) != 0x0403_4b50 {
        return Err(bad("broken local header"));
    }
    let skip = u16_at(&header, 26) as i64 + u16_at(&header, 28) as i64;
    f.seek(SeekFrom::Current(skip))?;
    let mut packed = vec![0u8; entry.compressed as usize];
    f.read_exact(&mut packed)?;
    let data = match entry.method {
        0 => packed,
        8 => miniz_oxide::inflate::decompress_to_vec_with_limit(&packed, entry.size as usize)
            .map_err(|e| Error::Format(format!("{}: {e:?}", entry.name)))?,
        m => return Err(Error::Format(format!("{}: method {m}", entry.name))),
    };
    if data.len() as u64 != entry.size || crc32fast::hash(&data) != entry.crc {
        return Err(Error::Format(format!("{}: CRC mismatch", entry.name)));
    }
    Ok(data)
}

/// A name of the archive as a path under `dir`; `None` for names that would
/// leave it (`..`, a drive, an absolute path).
pub fn target(dir: &Path, name: &str) -> Option<PathBuf> {
    let rel = Path::new(name);
    let safe = rel
        .components()
        .all(|c| matches!(c, Component::Normal(_)) || matches!(c, Component::CurDir));
    (safe && !name.is_empty() && !name.contains(':')).then(|| dir.join(rel))
}

/// Unpacks every entry of the zip at `zip` into `dir`.
pub fn extract(zip: &Path, dir: &Path) -> Result<(), Error> {
    for entry in entries(zip)? {
        let Some(to) = target(dir, &entry.name) else {
            return Err(Error::Format(format!("unsafe name {}", entry.name)));
        };
        if entry.is_dir() {
            std::fs::create_dir_all(&to)?;
            continue;
        }
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&to, read(zip, &entry)?)?;
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A zip as .NET writes it: `files` deflated (or stored), names with `/`.
    pub(crate) fn make_zip(path: &Path, files: &[(&str, &[u8], bool)]) {
        let mut out = Vec::new();
        let mut central = Vec::new();
        for (name, data, deflate) in files {
            let packed = if *deflate {
                miniz_oxide::deflate::compress_to_vec(data, 6)
            } else {
                data.to_vec()
            };
            let method: u16 = if *deflate { 8 } else { 0 };
            let crc = crc32fast::hash(data);
            let offset = out.len() as u32;
            let mut header = Vec::new();
            header.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
            header.extend_from_slice(&20u16.to_le_bytes());
            header.extend_from_slice(&0x0800u16.to_le_bytes());
            header.extend_from_slice(&method.to_le_bytes());
            header.extend_from_slice(&[0; 4]);
            header.extend_from_slice(&crc.to_le_bytes());
            header.extend_from_slice(&(packed.len() as u32).to_le_bytes());
            header.extend_from_slice(&(data.len() as u32).to_le_bytes());
            header.extend_from_slice(&(name.len() as u16).to_le_bytes());
            header.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&header);
            out.extend_from_slice(name.as_bytes());
            out.extend_from_slice(&packed);
            central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
            central.extend_from_slice(&20u16.to_le_bytes());
            central.extend_from_slice(&header[4..]);
            central.extend_from_slice(&[0; 2]); // comment
            central.extend_from_slice(&[0; 2]); // disk
            central.extend_from_slice(&[0; 2]); // internal attributes
            central.extend_from_slice(&[0; 4]); // external attributes
            central.extend_from_slice(&offset.to_le_bytes());
            central.extend_from_slice(name.as_bytes());
        }
        let start = out.len() as u32;
        out.extend_from_slice(&central);
        out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        out.extend_from_slice(&[0; 4]);
        out.extend_from_slice(&(files.len() as u16).to_le_bytes());
        out.extend_from_slice(&(files.len() as u16).to_le_bytes());
        out.extend_from_slice(&(central.len() as u32).to_le_bytes());
        out.extend_from_slice(&start.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        std::fs::write(path, out).unwrap();
    }

    #[test]
    fn unpacks_stored_and_deflated_entries_and_checks_them() {
        let dir = tempfile::tempdir().unwrap();
        let zip = dir.path().join("a.zip");
        let big: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
        make_zip(
            &zip,
            &[
                ("FrameCut-0.6.0/FrameCut.exe", &big, true),
                ("FrameCut-0.6.0/licenses/a.txt", b"text", false),
            ],
        );
        let out = dir.path().join("out");
        extract(&zip, &out).unwrap();
        assert_eq!(
            std::fs::read(out.join("FrameCut-0.6.0/FrameCut.exe")).unwrap(),
            big
        );
        assert_eq!(
            std::fs::read(out.join("FrameCut-0.6.0/licenses/a.txt")).unwrap(),
            b"text"
        );
        // A damaged byte: the CRC says so.
        let mut bytes = std::fs::read(&zip).unwrap();
        let at = bytes.len() / 3;
        bytes[at] ^= 0xFF;
        std::fs::write(&zip, &bytes).unwrap();
        assert!(extract(&zip, &dir.path().join("bad")).is_err());
        // Not a zip at all.
        std::fs::write(&zip, b"not a zip").unwrap();
        assert!(entries(&zip).is_err());
    }

    #[test]
    fn names_never_leave_the_folder() {
        let dir = Path::new("C:/tmp/x");
        assert!(target(dir, "a/b.txt").is_some());
        assert!(target(dir, "../evil.exe").is_none());
        assert!(target(dir, "a/../../evil.exe").is_none());
        assert!(target(dir, "/abs.exe").is_none());
        assert!(target(dir, "C:/abs.exe").is_none());
        assert!(target(dir, "").is_none());
    }
}
