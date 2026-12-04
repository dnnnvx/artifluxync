//! Turns a verified Flux artifact (`.tar.gz`) into the files to publish.

use std::io::Read;
use std::path::{Component, Path, PathBuf};

use flate2::read::GzDecoder;
use tar::{Archive, EntryType};

pub struct Limits {
    pub max_files: usize,
    pub max_file_bytes: u64,
    /// Decompressed size of the whole tar stream, kept or not: the gzip-bomb guard.
    pub max_archive_bytes: u64,
}

#[derive(Debug, PartialEq, Eq)]
pub struct File {
    pub path: PathBuf,
    pub contents: Vec<u8>,
}

#[derive(Debug, thiserror::Error)]
pub enum UnpackError {
    #[error("reading archive: {0}")]
    Io(#[from] std::io::Error),
    #[error("unsafe path {0:?}")]
    UnsafePath(PathBuf),
    #[error("{path:?} is a {kind:?}, only regular files are allowed")]
    NotRegular { path: PathBuf, kind: EntryType },
    #[error("more than {0} files")]
    TooManyFiles(usize),
    #[error("{path:?} is larger than {limit} bytes")]
    FileTooLarge { path: PathBuf, limit: u64 },
    #[error("archive unpacks to more than {0} bytes")]
    ArchiveTooLarge(u64),
}

/// Keeps the regular files under `include` (relative paths, matched by whole components).
/// Fails on the first bad entry instead of skipping it: a Flux artifact never holds one,
/// so it means tampering, and publishing nothing beats publishing part of a tree.
/// Links and devices outside `include` are ignored, so an unrelated symlink in the repo
/// doesn't block the sync; unsafe paths fail anywhere.
pub fn unpack(
    tar_gz: &[u8],
    include: &[impl AsRef<Path>],
    limits: &Limits,
) -> Result<Vec<File>, UnpackError> {
    // Gzip bomb: deflate reaches ~1000:1, so a small download can inflate to gigabytes.
    // The cap covers the whole stream, skipped entries too, and one byte past it tells
    // "too large" apart from "exactly at the cap".
    let mut tar = Vec::new();
    GzDecoder::new(tar_gz)
        .take(limits.max_archive_bytes.saturating_add(1))
        .read_to_end(&mut tar)?;
    if tar.len() as u64 > limits.max_archive_bytes {
        return Err(UnpackError::ArchiveTooLarge(limits.max_archive_bytes));
    }

    let mut files = Vec::new();
    for entry in Archive::new(tar.as_slice()).entries()? {
        let mut entry = entry?;
        // Zip-slip: Path::starts_with compares components and doesn't resolve "..", so
        // "docs/../../x" would pass the include check and land outside the version folder.
        // Parse the path first, then authorize it.
        let path = safe_path(&entry.path()?)?;
        if !include.iter().any(|dir| path.starts_with(dir)) {
            continue;
        }
        match entry.header().entry_type() {
            EntryType::Directory => continue,
            EntryType::Regular => {}
            kind => return Err(UnpackError::NotRegular { path, kind }),
        }
        if files.len() == limits.max_files {
            return Err(UnpackError::TooManyFiles(limits.max_files));
        }
        if entry.size() > limits.max_file_bytes {
            return Err(UnpackError::FileTooLarge {
                path,
                limit: limits.max_file_bytes,
            });
        }
        // The entry reader stops at the header's size, which was just checked.
        let mut contents = Vec::new();
        entry.read_to_end(&mut contents)?;
        files.push(File { path, contents });
    }
    Ok(files)
}

/// Drops `.` components; rejects `..`, a root or a prefix. An empty result (the
/// archive's `./` entry) is fine: it lies under no include, so it gets skipped.
fn safe_path(raw: &Path) -> Result<PathBuf, UnpackError> {
    let mut clean = PathBuf::new();
    for component in raw.components() {
        match component {
            Component::Normal(part) => clean.push(part),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(UnpackError::UnsafePath(raw.to_path_buf()));
            }
        }
    }
    Ok(clean)
}

#[cfg(test)]
mod tests {
    use flate2::Compression;
    use flate2::write::GzEncoder;
    use tar::{Builder, Header};

    use super::*;

    const LIMITS: Limits = Limits {
        max_files: 10,
        max_file_bytes: 1024,
        max_archive_bytes: 64 * 1024,
    };

    fn archive(entries: &[(&str, EntryType, &[u8])]) -> Vec<u8> {
        let mut builder = Builder::new(GzEncoder::new(Vec::new(), Compression::default()));
        for (path, kind, data) in entries {
            let mut header = Header::new_gnu();
            // Raw name bytes: set_path refuses the unsafe paths these tests need
            header.as_old_mut().name[..path.len()].copy_from_slice(path.as_bytes());
            header.set_entry_type(*kind);
            header.set_size(data.len() as u64);
            header.set_mode(0o644);
            header.set_cksum();
            builder.append(&header, *data).unwrap();
        }
        builder.into_inner().unwrap().finish().unwrap()
    }

    fn docs() -> Vec<PathBuf> {
        vec![PathBuf::from("docs")]
    }

    fn file(path: &str, contents: &[u8]) -> File {
        File {
            path: PathBuf::from(path),
            contents: contents.to_vec(),
        }
    }

    #[test]
    fn keeps_regular_files_under_include() {
        let tar_gz = archive(&[
            ("docs", EntryType::Directory, b""),
            ("docs/a.md", EntryType::Regular, b"a"),
            ("./docs/sub/b.md", EntryType::Regular, b"b"),
            ("src/main.rs", EntryType::Regular, b"fn main() {}"),
        ]);
        let files = unpack(&tar_gz, &docs(), &LIMITS).unwrap();
        assert_eq!(
            files,
            vec![file("docs/a.md", b"a"), file("docs/sub/b.md", b"b")]
        );
    }

    #[test]
    fn include_matches_whole_components() {
        let tar_gz = archive(&[("docs2/a.md", EntryType::Regular, b"a")]);
        assert_eq!(unpack(&tar_gz, &docs(), &LIMITS).unwrap(), vec![]);
    }

    #[test]
    fn rejects_parent_dir_anywhere() {
        for path in ["../a.md", "docs/../../etc/passwd", "src/../../a"] {
            let tar_gz = archive(&[(path, EntryType::Regular, b"x")]);
            let err = unpack(&tar_gz, &docs(), &LIMITS).unwrap_err();
            assert!(matches!(err, UnpackError::UnsafePath(_)), "{path}: {err}");
        }
    }

    #[test]
    fn rejects_absolute_path() {
        let tar_gz = archive(&[("/etc/passwd", EntryType::Regular, b"x")]);
        let err = unpack(&tar_gz, &docs(), &LIMITS).unwrap_err();
        assert!(matches!(err, UnpackError::UnsafePath(_)), "{err}");
    }

    #[test]
    fn rejects_links_and_devices_under_include() {
        for kind in [
            EntryType::Symlink,
            EntryType::Link,
            EntryType::Char,
            EntryType::Block,
            EntryType::Fifo,
        ] {
            let tar_gz = archive(&[("docs/x", kind, b"")]);
            let err = unpack(&tar_gz, &docs(), &LIMITS).unwrap_err();
            assert!(
                matches!(err, UnpackError::NotRegular { kind: k, .. } if k == kind),
                "{kind:?}: {err}"
            );
        }
    }

    #[test]
    fn ignores_links_outside_include() {
        let tar_gz = archive(&[("scripts/link", EntryType::Symlink, b"")]);
        assert_eq!(unpack(&tar_gz, &docs(), &LIMITS).unwrap(), vec![]);
    }

    #[test]
    fn rejects_too_many_files() {
        let limits = Limits {
            max_files: 2,
            ..LIMITS
        };
        let tar_gz = archive(&[
            ("docs/a", EntryType::Regular, b""),
            ("docs/b", EntryType::Regular, b""),
            ("docs/c", EntryType::Regular, b""),
        ]);
        let err = unpack(&tar_gz, &docs(), &limits).unwrap_err();
        assert!(matches!(err, UnpackError::TooManyFiles(2)), "{err}");
    }

    #[test]
    fn rejects_file_too_large() {
        let big = vec![b'x'; 1025];
        let tar_gz = archive(&[("docs/big", EntryType::Regular, &big)]);
        let err = unpack(&tar_gz, &docs(), &LIMITS).unwrap_err();
        assert!(
            matches!(err, UnpackError::FileTooLarge { limit: 1024, .. }),
            "{err}"
        );
    }

    #[test]
    fn rejects_gzip_bomb_even_outside_include() {
        // 1 MiB of zeros compresses to about 1 KiB
        let zeros = vec![0; 1024 * 1024];
        let tar_gz = archive(&[("src/bomb", EntryType::Regular, &zeros)]);
        assert!(tar_gz.len() < 4096);
        let err = unpack(&tar_gz, &docs(), &LIMITS).unwrap_err();
        assert!(matches!(err, UnpackError::ArchiveTooLarge(_)), "{err}");
    }

    #[test]
    fn rejects_non_gzip_input() {
        let err = unpack(b"not a tarball", &docs(), &LIMITS).unwrap_err();
        assert!(matches!(err, UnpackError::Io(_)), "{err}");
    }
}
