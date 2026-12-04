//! Publishes unpacked files as `<root>/<dest>`: a relative symlink to a version folder
//! under `<root>/.artifluxync/<dest>/`, flipped in one `rename`.

use std::os::unix::fs::symlink;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};
use std::{fs, io};

use crate::config::Dest;
use crate::unpack::File;

const VERSIONS: &str = ".artifluxync";

/// Writes `files` and `.revision` into a new version folder, points `<root>/<dest>` at
/// it, then removes the other versions. On error the link still points at the old copy.
/// `files` paths must come from `unpack`.
pub fn publish(root: &Path, dest: &Dest, revision: &str, files: &[File]) -> io::Result<()> {
    let name = dest.as_str();
    let link = root.join(name);
    // Not ours to delete (sync.sh's folder, say): it has to go once, by hand.
    if fs::symlink_metadata(&link).is_ok_and(|meta| !meta.is_symlink()) {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!(
                "{} is not a symlink: remove it once by hand",
                link.display()
            ),
        ));
    }

    // A new name every time, so this never writes into the folder the link points at.
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(io::Error::other)?
        .as_nanos();
    // Relative to root: the volume is mounted at a different path in each container.
    let target = Path::new(VERSIONS).join(name).join(nanos.to_string());
    let dir = root.join(&target);
    let versions = root.join(VERSIONS).join(name);
    fs::create_dir_all(&versions).map_err(at(&versions))?;
    fs::create_dir(&dir).map_err(at(&dir))?;
    if let Err(err) = write_tree(&dir, revision, files) {
        // Best effort: cleanup() removes it on the next run anyway.
        let _ = fs::remove_dir_all(&dir);
        return Err(err);
    }

    // The dot keeps the temporary link out of SilverBullet's index.
    let tmp = root.join(format!(".{name}.link"));
    match fs::remove_file(&tmp) {
        Err(err) if err.kind() != io::ErrorKind::NotFound => return Err(at(&tmp)(err)),
        _ => {}
    }
    symlink(&target, &tmp).map_err(at(&tmp))?;
    // Atomic replace: POSIX rename() swaps an existing name in one step, so every lookup
    // finds the old link or the new one. remove + symlink would leave a gap (until the
    // next sync, after a crash): a 404 in SilverBullet and its pages dropped from the index.
    fs::rename(&tmp, &link).map_err(at(&link))?;
    cleanup(root, dest)
}

/// No fsync anywhere: after a power cut the link may point at files that never reached
/// disk, so the caller re-syncs everything at start instead of trusting this state.
///
/// Removes every version of `dest` except the one its link points at, which covers
/// what a crash between writing and flipping leaves behind.
pub fn cleanup(root: &Path, dest: &Dest) -> io::Result<()> {
    let dest = dest.as_str();
    let versions = root.join(VERSIONS).join(dest);
    let current = fs::read_link(root.join(dest)).ok();
    let keep = current.as_deref().and_then(Path::file_name);
    let entries = match fs::read_dir(&versions) {
        Ok(entries) => entries,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(at(&versions)(err)),
    };
    for entry in entries {
        let entry = entry.map_err(at(&versions))?;
        if Some(entry.file_name().as_os_str()) == keep {
            continue;
        }
        let path = entry.path();
        if entry.file_type().map_err(at(&path))?.is_dir() {
            fs::remove_dir_all(&path)
        } else {
            fs::remove_file(&path)
        }
        .map_err(at(&path))?;
    }
    Ok(())
}

fn write_tree(dir: &Path, revision: &str, files: &[File]) -> io::Result<()> {
    for file in files {
        let path = dir.join(&file.path);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(at(parent))?;
        }
        fs::write(&path, &file.contents).map_err(at(&path))?;
    }
    let path = dir.join(".revision");
    fs::write(&path, format!("{revision}\n")).map_err(at(&path))
}

/// io::Error doesn't name the path, and a log line without it is useless.
fn at(path: &Path) -> impl FnOnce(io::Error) -> io::Error + '_ {
    move |err| io::Error::new(err.kind(), format!("{}: {err}", path.display()))
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;

    use tempfile::TempDir;

    use super::*;

    fn files(entries: &[(&str, &str)]) -> Vec<File> {
        entries
            .iter()
            .map(|(path, contents)| File {
                path: PathBuf::from(path),
                contents: contents.as_bytes().to_vec(),
            })
            .collect()
    }

    fn infra() -> Dest {
        Dest::try_from("infra".to_owned()).unwrap()
    }

    fn versions(root: &Path) -> usize {
        fs::read_dir(root.join(".artifluxync/infra"))
            .unwrap()
            .count()
    }

    #[test]
    fn publishes_through_a_relative_link() {
        let root = TempDir::new().unwrap();
        publish(
            root.path(),
            &infra(),
            "main@sha1:aaa",
            &files(&[("docs/a.md", "a")]),
        )
        .unwrap();

        let link = fs::read_link(root.path().join("infra")).unwrap();
        assert!(link.starts_with(".artifluxync/infra"), "{link:?}");
        let read = |p: &str| fs::read_to_string(root.path().join("infra").join(p)).unwrap();
        assert_eq!(read("docs/a.md"), "a");
        assert_eq!(read(".revision"), "main@sha1:aaa\n");
    }

    #[test]
    fn second_publish_replaces_the_first() {
        let root = TempDir::new().unwrap();
        publish(
            root.path(),
            &infra(),
            "main@sha1:aaa",
            &files(&[("docs/a.md", "a")]),
        )
        .unwrap();
        publish(
            root.path(),
            &infra(),
            "main@sha1:bbb",
            &files(&[("docs/b.md", "b")]),
        )
        .unwrap();

        let dest = root.path().join("infra");
        assert!(!dest.join("docs/a.md").exists());
        assert_eq!(fs::read_to_string(dest.join("docs/b.md")).unwrap(), "b");
        assert_eq!(versions(root.path()), 1);
    }

    #[test]
    fn failed_publish_keeps_the_old_copy() {
        let root = TempDir::new().unwrap();
        publish(
            root.path(),
            &infra(),
            "main@sha1:aaa",
            &files(&[("docs/a.md", "a")]),
        )
        .unwrap();
        // docs/x is both a file and a folder: the second write fails
        let conflict = files(&[("docs/x", "file"), ("docs/x/y", "child")]);
        publish(root.path(), &infra(), "main@sha1:bbb", &conflict).unwrap_err();

        let dest = root.path().join("infra");
        assert_eq!(fs::read_to_string(dest.join("docs/a.md")).unwrap(), "a");
        assert_eq!(
            fs::read_to_string(dest.join(".revision")).unwrap(),
            "main@sha1:aaa\n"
        );
        assert_eq!(versions(root.path()), 1);
    }

    #[test]
    fn cleanup_keeps_only_the_linked_version() {
        let root = TempDir::new().unwrap();
        publish(
            root.path(),
            &infra(),
            "main@sha1:aaa",
            &files(&[("docs/a.md", "a")]),
        )
        .unwrap();
        // what a crash between writing and flipping leaves behind
        let leftovers = root.path().join(".artifluxync/infra");
        fs::create_dir_all(leftovers.join("123/docs")).unwrap();
        fs::write(leftovers.join("stray"), "x").unwrap();

        cleanup(root.path(), &infra()).unwrap();
        assert_eq!(versions(root.path()), 1);
        assert!(root.path().join("infra/docs/a.md").exists());
    }

    #[test]
    fn refuses_to_replace_a_real_directory() {
        let root = TempDir::new().unwrap();
        // what sync.sh leaves on the volume
        fs::create_dir_all(root.path().join("infra/docs")).unwrap();
        fs::write(root.path().join("infra/docs/old.md"), "old").unwrap();

        let err = publish(
            root.path(),
            &infra(),
            "main@sha1:aaa",
            &files(&[("docs/a.md", "a")]),
        )
        .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::AlreadyExists, "{err}");
        assert!(root.path().join("infra/docs/old.md").exists());
    }
}
