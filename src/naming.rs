//! Portable filenames and shared, in-process reservations for new captures.
use std::{
    collections::HashSet,
    io,
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex},
};

static CAPTURES: LazyLock<Mutex<HashSet<PathBuf>>> = LazyLock::new(Mutex::default);

pub fn filename(prefix: &str, number: u32) -> io::Result<String> {
    let prefix = prefix.trim();
    if prefix.is_empty()
        || prefix.len() > 200
        || prefix.ends_with('.')
        || prefix.contains(|ch: char| {
            ch.is_control() || matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
        })
        || matches!(
            prefix
                .split('.')
                .next()
                .unwrap_or("")
                .trim_end()
                .to_ascii_uppercase()
                .as_str(),
            "CON"
                | "PRN"
                | "AUX"
                | "NUL"
                | "COM1"
                | "COM2"
                | "COM3"
                | "COM4"
                | "COM5"
                | "COM6"
                | "COM7"
                | "COM8"
                | "COM9"
                | "LPT1"
                | "LPT2"
                | "LPT3"
                | "LPT4"
                | "LPT5"
                | "LPT6"
                | "LPT7"
                | "LPT8"
                | "LPT9"
        )
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Enter a portable filename prefix.",
        ));
    }
    let separator = if prefix.ends_with(['-', '_']) {
        " "
    } else {
        " - "
    };
    Ok(format!("{prefix}{separator}{number:03}.tiff"))
}

pub struct CapturePath(pub PathBuf);

impl CapturePath {
    pub fn reserve(folder: &Path, prefix: &str, mut number: u32) -> io::Result<(Self, u32)> {
        let mut active = CAPTURES.lock().unwrap_or_else(|error| error.into_inner());
        loop {
            let path = folder.join(filename(prefix, number)?);
            if crate::tiff_destination_available(&path)? && active.insert(path.clone()) {
                return Ok((Self(path), number));
            }
            number = number
                .checked_add(1)
                .ok_or_else(|| io::Error::other("No sequence number remains."))?;
        }
    }
}

impl Drop for CapturePath {
    fn drop(&mut self) {
        CAPTURES
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skips_names_with_an_orphaned_sidecar() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(filename("Film", 1).unwrap());
        std::fs::write(crate::repair::sidecar_path(&path), b"previous").unwrap();
        assert_eq!(CapturePath::reserve(dir.path(), "Film", 1).unwrap().1, 2);
    }

    #[test]
    fn generates_user_prefix_and_skips_reserved_names() {
        let dir = tempfile::tempdir().unwrap();
        let prefix = "2026-08 Verona Leica M2 FP4 -";
        assert_eq!(
            filename(prefix, 1).unwrap(),
            "2026-08 Verona Leica M2 FP4 - 001.tiff"
        );
        assert!(filename("../other", 1).is_err());
        std::fs::write(dir.path().join(filename(prefix, 1).unwrap()), b"original").unwrap();
        let (first, number) = CapturePath::reserve(dir.path(), prefix, 1).unwrap();
        assert_eq!(number, 2);
        assert_eq!(CapturePath::reserve(dir.path(), prefix, 1).unwrap().1, 3);
        drop(first);
        assert_eq!(CapturePath::reserve(dir.path(), prefix, 1).unwrap().1, 2);
    }
}
