use crate::platform::workspace_files::same_staged_file;
use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const STAGED_CLIPBOARD_IMAGE_MAX_AGE: Duration = Duration::from_secs(24 * 60 * 60);

// One descriptor pins each original until the attachment is released.
pub(crate) const MAX_STAGED_IMAGES: usize = 64;

#[derive(Clone, Debug)]
pub(crate) struct StagedFile {
    path: PathBuf,
    original: Arc<fs::File>,
    size: u64,
    modified: SystemTime,
}

impl StagedFile {
    fn owned(&self) -> bool {
        self.original.metadata().is_ok_and(|meta| {
            meta.len() == self.size && meta.modified().ok() == Some(self.modified)
        }) && same_staged_file(&self.original, &self.path)
    }

    pub(crate) fn still_staged(&self) -> bool {
        self.modified
            .elapsed()
            .is_ok_and(|age| age <= STAGED_CLIPBOARD_IMAGE_MAX_AGE)
            && self.owned()
    }

    fn remove(self) {
        if self.owned() {
            let _ = fs::remove_file(self.path);
        }
    }
}

#[derive(Debug)]
pub(crate) struct StagedClipboardImage {
    pub(crate) file: StagedFile,
    pub(crate) paste_text: String,
}

pub(crate) fn stage(
    client_id: u64,
    extension: &str,
    data: &[u8],
) -> io::Result<StagedClipboardImage> {
    let extension = sanitize_extension(extension);
    let dir = ensure_staging_dir()?;
    cleanup_stale(&dir);

    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);

    for attempt in 0..100 {
        let path = dir.join(format!(
            "client-{client_id}-clipboard-{unique}-{attempt}.{extension}"
        ));
        let paste_text = path
            .to_str()
            .filter(|text| path.is_absolute() && !text.chars().any(char::is_control))
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidData, "invalid clipboard staging path")
            })?;
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        restrict_file_options(&mut options);
        let file = match options.open(&path) {
            Ok(file) => file,
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err),
        };
        let file = write_image(file, &path, data)?;
        return Ok(StagedClipboardImage {
            paste_text: paste_text.to_owned(),
            file,
        });
    }

    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "failed to allocate unique clipboard image staging path",
    ))
}

fn write_image(mut file: fs::File, path: &Path, data: &[u8]) -> io::Result<StagedFile> {
    let result = file
        .write_all(data)
        .and_then(|()| file.metadata()?.modified());
    let modified = match result {
        Ok(modified) if same_staged_file(&file, path) => modified,
        Ok(_) => return Err(io::Error::other("clipboard file replaced")),
        Err(error) => {
            if same_staged_file(&file, path) {
                let _ = fs::remove_file(path);
            }
            return Err(error);
        }
    };
    Ok(StagedFile {
        path: path.to_owned(),
        original: Arc::new(file),
        size: data.len() as u64,
        modified,
    })
}

/// Unclaimed worker output must be removed even if the client or server
/// disconnects before the completion event can be delivered.
#[derive(Debug)]
pub(crate) struct PendingImage(pub(crate) Option<StagedClipboardImage>);

impl Drop for PendingImage {
    fn drop(&mut self) {
        if let Some(image) = self.0.take() {
            image.file.remove();
        }
    }
}

pub(crate) fn remove_files(files: Vec<StagedFile>) {
    for file in files {
        file.remove();
    }
}

fn sanitize_extension(extension: &str) -> &'static str {
    if extension.eq_ignore_ascii_case("png") {
        "png"
    } else if extension.eq_ignore_ascii_case("jpg") || extension.eq_ignore_ascii_case("jpeg") {
        "jpg"
    } else if extension.eq_ignore_ascii_case("gif") {
        "gif"
    } else if extension.eq_ignore_ascii_case("webp") {
        "webp"
    } else if extension.eq_ignore_ascii_case("bmp") {
        "bmp"
    } else {
        "png"
    }
}

fn staging_dir() -> PathBuf {
    #[cfg(unix)]
    let user_id = unsafe { libc::geteuid() };
    #[cfg(windows)]
    let user_id = std::process::id();
    std::env::temp_dir().join(format!("herdr-clipboard-images-{user_id}"))
}

fn ensure_staging_dir() -> io::Result<PathBuf> {
    let dir = staging_dir();
    fs::create_dir_all(&dir)?;
    let metadata = fs::symlink_metadata(&dir)?;
    if !metadata.is_dir() {
        return Err(io::Error::other(format!(
            "clipboard image staging path is not a directory: {}",
            dir.display()
        )));
    }
    restrict_dir_permissions(&dir)?;
    Ok(dir)
}

#[cfg(unix)]
fn restrict_file_options(options: &mut fs::OpenOptions) {
    use std::os::unix::fs::OpenOptionsExt;

    options.mode(0o600);
}

#[cfg(windows)]
fn restrict_file_options(_options: &mut fs::OpenOptions) {}

#[cfg(unix)]
fn restrict_dir_permissions(dir: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;

    fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
}

#[cfg(windows)]
fn restrict_dir_permissions(_dir: &Path) -> io::Result<()> {
    Ok(())
}

fn generated_name(name: &str) -> bool {
    let Some((stem, extension)) = name.rsplit_once('.') else {
        return false;
    };
    if extension != sanitize_extension(extension) {
        return false;
    }
    let Some((client, stamp)) = stem
        .strip_prefix("client-")
        .and_then(|s| s.split_once("-clipboard-"))
    else {
        return false;
    };
    let Some((stamp, attempt)) = stamp.split_once('-') else {
        return false;
    };
    [client, stamp, attempt]
        .iter()
        .all(|s| s.bytes().all(|c| c.is_ascii_digit()))
        && client.parse::<u64>().is_ok()
        && stamp.parse::<u128>().is_ok()
        && attempt.parse::<u8>().is_ok_and(|n| n < 100)
}

fn cleanup_stale(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if !entry.file_name().to_str().is_some_and(generated_name) {
            continue;
        }
        let path = entry.path();
        let Ok(metadata) = path.symlink_metadata() else {
            continue;
        };
        let Ok(modified) = metadata.modified() else {
            continue;
        };
        if metadata.is_file()
            && modified.elapsed().unwrap_or_default() > STAGED_CLIPBOARD_IMAGE_MAX_AGE
        {
            let _ = fs::remove_file(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_extension_accepts_known_image_extensions() {
        assert_eq!(sanitize_extension("PNG"), "png");
        assert_eq!(sanitize_extension("jpeg"), "jpg");
        assert_eq!(sanitize_extension("webp"), "webp");
        assert_eq!(sanitize_extension("sh"), "png");
    }

    #[test]
    fn failed_writes_and_disconnected_workers_remove_their_files() {
        let path = std::env::temp_dir().join(format!(
            "herdr-paste-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let file = fs::File::create_new(&path).unwrap();
        let staged = write_image(file, &path, b"").unwrap();
        assert!(staged.still_staged());
        staged
            .original
            .set_modified(
                SystemTime::now() - STAGED_CLIPBOARD_IMAGE_MAX_AGE - Duration::from_secs(2),
            )
            .unwrap();
        assert!(!staged.still_staged());
        drop(staged);
        let read_only = fs::File::open(&path).unwrap();
        assert!(write_image(read_only, &path, b"partial").is_err());
        assert!(!path.exists());
        let file = write_image(fs::File::create_new(&path).unwrap(), &path, b"").unwrap();
        drop(PendingImage(Some(StagedClipboardImage {
            file,
            paste_text: String::new(),
        })));
        assert!(!path.exists());
    }

    #[test]
    fn replacement_cannot_be_recovered_or_removed_by_the_previous_owner() {
        let dir = std::env::temp_dir().join(format!(
            "herdr-image-owner-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("client-1-clipboard-42-0.png");
        let original = write_image(fs::File::create_new(&path).unwrap(), &path, b"abc").unwrap();
        let moved = dir.join("moved.png");
        fs::rename(&path, &moved).unwrap();
        let mut replacement = fs::File::create_new(&path).unwrap();
        replacement.write_all(b"xyz").unwrap();
        replacement.set_modified(original.modified).unwrap();
        drop(replacement);
        assert!(!original.still_staged());
        remove_files(vec![original]);
        assert_eq!(fs::read(&path).unwrap(), b"xyz");
        let unrelated = dir.join("notes.png");
        let old = SystemTime::now() - STAGED_CLIPBOARD_IMAGE_MAX_AGE - Duration::from_secs(2);
        fs::File::create_new(&unrelated)
            .unwrap()
            .set_modified(old)
            .unwrap();
        let stale = dir.join("client-1-clipboard-42-1.png");
        fs::File::create_new(&stale)
            .unwrap()
            .set_modified(old)
            .unwrap();
        cleanup_stale(&dir);
        assert!(unrelated.exists());
        assert!(!stale.exists());
        fs::remove_file(moved).unwrap();
        fs::remove_file(unrelated).unwrap();
        fs::remove_file(path).unwrap();
        fs::remove_dir(dir).unwrap();
    }
}
