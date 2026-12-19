//! Fork package resolution for remote bootstrap.
//!
//! This module deliberately has no archive dependency. Full packages are
//! inspected through their manifest and, for tarballs, known members are read
//! with `tar -xO`; untrusted archive names are never extracted to disk.

use super::{InstallSource, RemotePlatform};
use serde::Deserialize;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};

const FULL_ENV: &str = "HERDR_FULL_PACKAGE";
const LATEST_ENV: &str = "HERDR_REMOTE_LATEST";
const REPOSITORY: &str = "sparkuru/herdr";
const MAX_PACKAGE_SIZE: u64 = 512 * 1024 * 1024;

#[derive(Debug, Deserialize)]
struct Release {
    tag_name: String,
    #[serde(default)]
    assets: Vec<ReleaseAsset>,
}

#[derive(Debug, Clone, Deserialize)]
struct ReleaseAsset {
    name: String,
    browser_download_url: String,
    size: u64,
    #[serde(default)]
    digest: Option<String>,
}

#[derive(Debug, Deserialize)]
struct FullManifest {
    schema_version: u32,
    version: String,
    packages: Vec<FullPackage>,
}

#[derive(Debug, Deserialize)]
struct FullPackage {
    target: String,
    platform: String,
    architecture: String,
    archive: String,
    size: u64,
    sha256: String,
}

struct Lock {
    _file: File,
}

pub(super) fn resolve_install_source(
    platform: &RemotePlatform,
    override_path: Option<PathBuf>,
) -> io::Result<InstallSource> {
    if let Some(path) = override_path {
        return verify_explicit(platform, path);
    }

    if !platform.is_windows() && *platform == RemotePlatform::local() {
        let path = std::env::current_exe()?;
        if !crate::update::is_package_manager_managed_exe_path(&path) {
            return Ok(InstallSource::persistent(path));
        }
    }

    let version = crate::build_info::version();
    let target = platform.asset_key();
    if !canonical_fork_version(&version) {
        return Err(super::missing_fork_install_source(platform));
    }
    let cache = cache_path(&version, &target);
    if let Some(source) = verified_cache(&cache, &version, &target)? {
        return materialize_for_platform(platform, source);
    }

    if let Some(full) = std::env::var_os(FULL_ENV).filter(|value| !value.is_empty()) {
        let lock = acquire_lock(&cache)?;
        if let Some(source) = verified_cache(&cache, &version, &target)? {
            drop(lock);
            return materialize_for_platform(platform, source);
        }
        let source = source_from_full(platform, &version, &PathBuf::from(full))?;
        let result = publish_cached(source, &cache, &version, &target);
        drop(lock);
        return result.and_then(|source| materialize_for_platform(platform, source));
    }

    download_release_asset(platform).and_then(|source| materialize_for_platform(platform, source))
}

/// Check source eligibility without metadata, network, or user interaction.
pub(super) fn can_resolve_install_source(
    platform: &RemotePlatform,
    override_path: Option<&Path>,
) -> io::Result<bool> {
    if let Some(path) = override_path {
        return verify_explicit(platform, path.to_path_buf()).map(|_| true);
    }
    if !platform.is_windows() && *platform == RemotePlatform::local() {
        let path = std::env::current_exe()?;
        if !crate::update::is_package_manager_managed_exe_path(&path) {
            return Ok(true);
        }
    }
    Ok(canonical_fork_version(&crate::build_info::version()))
}

fn verify_explicit(platform: &RemotePlatform, path: PathBuf) -> io::Result<InstallSource> {
    if platform.is_windows() && path.extension().and_then(|value| value.to_str()) != Some("zip") {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "HERDR_REMOTE_BINARY for Windows must be a complete .zip with herdr.exe and conpty/",
        ));
    }
    Ok(InstallSource::persistent(path))
}

pub(super) fn download_release_asset(platform: &RemotePlatform) -> io::Result<InstallSource> {
    let version = crate::build_info::version();
    if !canonical_fork_version(&version) {
        return Err(super::missing_fork_install_source(platform));
    }
    let target = platform.asset_key();
    let cache = cache_path(&version, &target);
    if let Some(source) = verified_cache(&cache, &version, &target)? {
        return Ok(source);
    }

    confirm_metadata(&version, &target, &cache)?;
    let (asset, asset_version) = find_release_asset(&version, &target)?;
    if asset.size == 0 || asset.size > MAX_PACKAGE_SIZE {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("release asset has invalid size: {} bytes", asset.size),
        ));
    }
    let selected_cache = cache_path(&asset_version, &target);
    let lock = acquire_lock(&selected_cache)?;
    if let Some(source) = verified_cache(&selected_cache, &asset_version, &target)? {
        drop(lock);
        return Ok(source);
    }
    confirm_download(&asset_version, &target, asset.size, &selected_cache)?;
    let parent = selected_cache
        .parent()
        .ok_or_else(|| io::Error::other("remote package cache has no parent"))?;
    fs::create_dir_all(parent)?;
    let (temporary, temporary_file) = unique_temporary_file(parent, "download")?;
    drop(temporary_file);
    let result = (|| {
        let status = crate::noninteractive_process::curl_command()
            .args(["-sfL", "--max-time", "120", "-o"])
            .arg(&temporary)
            .arg(&asset.browser_download_url)
            .status()
            .map_err(|error| io::Error::new(error.kind(), format!("download failed: {error}")))?;
        if !status.success() {
            return Err(io::Error::other("download failed"));
        }
        verify_download(&temporary, &asset)?;
        publish_file(&temporary, &selected_cache, &asset_version, &target)
    })();
    let _ = fs::remove_file(&temporary);
    drop(lock);
    result.map(InstallSource::persistent)
}

fn find_release_asset(version: &str, target: &str) -> io::Result<(ReleaseAsset, String)> {
    let releases = fetch_json(&format!(
        "https://api.github.com/repos/{REPOSITORY}/releases?per_page=30"
    ))?;
    let releases: Vec<Release> = serde_json::from_slice(&releases)
        .map_err(|error| io::Error::other(format!("invalid GitHub release metadata: {error}")))?;
    let exact = releases
        .iter()
        .find(|release| version_matches(&release.tag_name, version));
    let exact_match = exact.is_some();
    let release = match exact {
        Some(release) => release,
        None if std::env::var_os(LATEST_ENV).is_some() => releases
            .iter()
            .find(|release| {
                release
                    .assets
                    .iter()
                    .any(|asset| asset.name.contains(target))
            })
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no compatible fork release"))?,
        None => {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("GitHub has no exact fork release for {version}"),
            ))
        }
    };
    let release_version = if exact_match {
        version.to_owned()
    } else {
        release.tag_name.to_owned()
    };
    if !canonical_fork_version(&release_version) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "compatible GitHub release does not have a canonical fork version",
        ));
    }
    let expected = archive_name(&release_version, target);
    let asset = release
        .assets
        .iter()
        .find(|asset| asset.name == expected)
        .cloned()
        .ok_or_else(|| {
            io::Error::new(io::ErrorKind::NotFound, format!("release lacks {expected}"))
        })?;
    if !trusted_download_url(&asset.browser_download_url) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "release asset is not a sparkuru/herdr GitHub download",
        ));
    }
    Ok((asset, release_version))
}

fn confirm_metadata(version: &str, target: &str, destination: &Path) -> io::Result<()> {
    confirm_yes_no(&format!(
        "Query GitHub metadata for fork Herdr {version} ({target}) before downloading? destination: {} [y/N] ",
        destination.display()
    ))
}

fn confirm_download(version: &str, target: &str, size: u64, destination: &Path) -> io::Result<()> {
    confirm_yes_no(&format!(
        "Download fork Herdr {version} for {target}, {size} bytes, to {}? [y/N] ",
        destination.display()
    ))
}

fn confirm_yes_no(prompt: &str) -> io::Result<()> {
    let stdin = io::stdin();
    if !stdin.is_terminal() {
        return Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "remote package acquisition requires an interactive confirmation",
        ));
    }
    eprint!("{prompt}");
    io::stderr().flush()?;
    let mut answer = String::new();
    stdin.lock().read_line(&mut answer)?;
    if matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes") {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "remote package acquisition cancelled",
        ))
    }
}

fn fetch_json(url: &str) -> io::Result<Vec<u8>> {
    let output = crate::noninteractive_process::curl_command()
        .args([
            "-sfL",
            "--retry",
            "2",
            "--connect-timeout",
            "10",
            "--max-time",
            "20",
        ])
        .arg("-H")
        .arg("Accept: application/vnd.github+json")
        .arg("-H")
        .arg("User-Agent: herdr-remote-bootstrap")
        .arg(url)
        .output()
        .map_err(|error| {
            io::Error::new(error.kind(), format!("GitHub metadata failed: {error}"))
        })?;
    if !output.status.success() {
        return Err(io::Error::other("GitHub metadata request failed"));
    }
    Ok(output.stdout)
}

fn trusted_download_url(url: &str) -> bool {
    url.starts_with("https://github.com/sparkuru/herdr/releases/download/")
}

fn source_from_full(
    platform: &RemotePlatform,
    version: &str,
    full: &Path,
) -> io::Result<InstallSource> {
    let target = platform.asset_key();
    let (manifest_bytes, package_reader) = if full.is_dir() {
        validate_extracted_member(full, &full.join("manifest.json"))?;
        let manifest = fs::read(full.join("manifest.json"))?;
        let path = full.join("packages").join(archive_name(version, &target));
        validate_extracted_member(full, &path)?;
        (manifest, FullPackageReader::Path(path))
    } else {
        (
            tar_member(full, "manifest.json")?,
            FullPackageReader::Tar(full.to_owned()),
        )
    };
    let manifest: FullManifest = serde_json::from_slice(&manifest_bytes)
        .map_err(|error| io::Error::other(format!("invalid Full manifest: {error}")))?;
    if manifest.schema_version != 1 || manifest.version != version {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Full package version or schema does not match this build",
        ));
    }
    let record = manifest
        .packages
        .iter()
        .find(|record| record.target == target)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("Full lacks {target}")))?;
    if record.platform != platform.os || record.architecture != platform.arch {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Full target metadata mismatch",
        ));
    }
    let expected_name = archive_name(version, &target);
    if record.archive != expected_name || record.size > MAX_PACKAGE_SIZE {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Full archive name or size mismatch",
        ));
    }
    let bytes = package_reader.read(&format!("packages/{expected_name}"))?;
    if bytes.len() as u64 != record.size {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Full package size mismatch",
        ));
    }
    let temporary_dir = private_temp_dir(&target)?;
    let temporary = temporary_dir.join("package");
    fs::write(&temporary, &bytes)?;
    crate::checksum::verify_sha256(&temporary, &record.sha256)?;
    Ok(InstallSource::temporary(temporary.clone(), temporary_dir))
}

fn materialize_for_platform(
    platform: &RemotePlatform,
    source: InstallSource,
) -> io::Result<InstallSource> {
    if platform.is_windows() {
        return Ok(source);
    }
    let temporary_dir = unique_temporary_dir("remote-executable")?;
    let temporary = temporary_dir.join("herdr");
    let output = std::process::Command::new("tar")
        .args(["-xOzf"])
        .arg(&source.path)
        .arg("--")
        .arg("herdr")
        .output()?;
    if !output.status.success() || output.stdout.is_empty() {
        let _ = fs::remove_dir_all(&temporary_dir);
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "remote package does not contain herdr",
        ));
    }
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)?;
    file.write_all(&output.stdout)?;
    drop(file);
    set_executable(&temporary)?;
    source.cleanup();
    Ok(InstallSource::temporary(temporary, temporary_dir))
}

#[cfg(unix)]
fn set_executable(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    let mut permissions = fs::metadata(path)?.permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(path, permissions)
}

#[cfg(not(unix))]
fn set_executable(_path: &Path) -> io::Result<()> {
    Ok(())
}

fn validate_extracted_member(root: &Path, path: &Path) -> io::Result<()> {
    let relative = path
        .strip_prefix(root)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "Full member escapes its root"))?;
    let mut current = root.to_path_buf();
    for component in relative.components() {
        let std::path::Component::Normal(component) = component else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Full member has an unsafe path",
            ));
        };
        current.push(component);
        if fs::symlink_metadata(&current)
            .map(|metadata| metadata.file_type().is_symlink())
            .unwrap_or(false)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Full member may not traverse symlinks",
            ));
        }
    }
    Ok(())
}

enum FullPackageReader {
    Path(PathBuf),
    Tar(PathBuf),
}

impl FullPackageReader {
    fn read(&self, member: &str) -> io::Result<Vec<u8>> {
        match self {
            Self::Path(path) => fs::read(path),
            Self::Tar(path) => tar_member(path, member),
        }
    }
}

fn tar_member(path: &Path, member: &str) -> io::Result<Vec<u8>> {
    if member.is_empty()
        || member
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
        || member.contains('\\')
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "unsafe Full archive member",
        ));
    }
    let output = std::process::Command::new("tar")
        .args(["-xOzf"])
        .arg(path)
        .arg("--")
        .arg(member)
        .output()?;
    if !output.status.success() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("Full archive lacks {member}"),
        ));
    }
    if output.stdout.len() as u64 > MAX_PACKAGE_SIZE {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Full member is too large",
        ));
    }
    Ok(output.stdout)
}

fn publish_cached(
    source: InstallSource,
    cache: &Path,
    version: &str,
    target: &str,
) -> io::Result<InstallSource> {
    let bytes = fs::read(&source.path)?;
    let parent = cache
        .parent()
        .ok_or_else(|| io::Error::other("invalid cache path"))?;
    fs::create_dir_all(parent)?;
    let (temporary, temporary_file) = unique_temporary_file(parent, "full-cache")?;
    drop(temporary_file);
    fs::write(&temporary, &bytes)?;
    let path = publish_file_with_digest(&temporary, cache, version, target)?;
    source.cleanup();
    Ok(InstallSource::persistent(path))
}

fn publish_file(
    temporary: &Path,
    cache: &Path,
    version: &str,
    target: &str,
) -> io::Result<PathBuf> {
    publish_file_with_digest(temporary, cache, version, target)
}

fn publish_file_with_digest(
    temporary: &Path,
    cache: &Path,
    version: &str,
    target: &str,
) -> io::Result<PathBuf> {
    if let Some(parent) = cache.parent() {
        fs::create_dir_all(parent)?;
    }
    let metadata = metadata_path(cache);
    if fs::symlink_metadata(cache).is_ok() || fs::symlink_metadata(&metadata).is_ok() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "refusing to replace an existing package cache entry",
        ));
    }
    let size = fs::metadata(temporary)?.len();
    let sha256 = crate::checksum::file_sha256(temporary)?;
    let metadata_parent = metadata
        .parent()
        .ok_or_else(|| io::Error::other("cache metadata has no parent"))?;
    let (metadata_tmp, mut metadata_file) = unique_temporary_file(metadata_parent, "metadata")?;
    writeln!(
        metadata_file,
        "version={version}\ntarget={target}\nsize={size}\nsha256={sha256}"
    )?;
    metadata_file.sync_all()?;
    if let Err(error) = fs::rename(temporary, cache) {
        let _ = fs::remove_file(&metadata_tmp);
        return Err(error);
    }
    if let Err(error) = fs::rename(&metadata_tmp, &metadata) {
        let _ = fs::remove_file(cache);
        let _ = fs::remove_file(&metadata_tmp);
        return Err(error);
    }
    Ok(cache.to_path_buf())
}

fn verify_download(path: &Path, asset: &ReleaseAsset) -> io::Result<()> {
    let size = fs::metadata(path)?.len();
    if size != asset.size {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "download size mismatch",
        ));
    }
    if let Some(digest) = asset
        .digest
        .as_deref()
        .and_then(|value| value.strip_prefix("sha256:"))
    {
        crate::checksum::verify_sha256(path, digest)?;
    } else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "release asset lacks SHA-256",
        ));
    }
    Ok(())
}

fn verified_cache(path: &Path, version: &str, target: &str) -> io::Result<Option<InstallSource>> {
    reject_cache_symlinks(path)?;
    let metadata = match fs::read_to_string(metadata_path(path)) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let fields: std::collections::BTreeMap<_, _> = metadata
        .lines()
        .filter_map(|line| line.split_once('='))
        .collect();
    if fields.get("version") != Some(&version)
        || fields.get("target") != Some(&target)
        || fields
            .get("size")
            .and_then(|value| value.parse::<u64>().ok())
            != fs::metadata(path).ok().map(|value| value.len())
        || fields
            .get("sha256")
            .is_none_or(|digest| crate::checksum::verify_sha256(path, digest).is_err())
    {
        return Ok(None);
    }
    Ok(Some(InstallSource::persistent(path.to_path_buf())))
}

fn acquire_lock(cache: &Path) -> io::Result<Lock> {
    let parent = cache
        .parent()
        .ok_or_else(|| io::Error::other("invalid package cache path"))?;
    reject_cache_symlinks(cache)?;
    fs::create_dir_all(parent)?;
    let lock_path = cache.with_extension("lock");
    reject_cache_symlinks(&lock_path)?;
    let file = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(lock_path)?;
    file.lock()?;
    Ok(Lock { _file: file })
}

fn cache_path(version: &str, target: &str) -> PathBuf {
    crate::home::layout()
        .packages
        .join("remote")
        .join(version)
        .join(format!(
            "herdr-{version}-{target}{}",
            archive_suffix(target)
        ))
}

fn reject_cache_symlinks(path: &Path) -> io::Result<()> {
    let root = crate::home::layout().packages;
    if fs::symlink_metadata(&root)
        .map(|metadata| metadata.file_type().is_symlink())
        .unwrap_or(false)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "packages root may not be a symlink",
        ));
    }
    let relative = path
        .strip_prefix(&root)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "cache escapes packages root"))?;
    let mut current = root;
    for component in relative.components() {
        let std::path::Component::Normal(component) = component else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "unsafe cache path",
            ));
        };
        current.push(component);
        if fs::symlink_metadata(&current)
            .map(|metadata| metadata.file_type().is_symlink())
            .unwrap_or(false)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "package cache path contains a symlink",
            ));
        }
    }
    Ok(())
}

fn metadata_path(path: &Path) -> PathBuf {
    path.with_extension("meta")
}

fn private_temp_dir(target: &str) -> io::Result<PathBuf> {
    unique_temporary_dir(target)
}

fn unique_temporary_dir(prefix: &str) -> io::Result<PathBuf> {
    let parent = crate::home::layout().packages.join("remote");
    reject_cache_symlinks(&parent)?;
    fs::create_dir_all(&parent)?;
    for attempt in 0..100 {
        let directory = parent.join(format!(".herdr-{}-{prefix}-{attempt}", std::process::id()));
        match fs::create_dir(&directory) {
            Ok(()) => return Ok(directory),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "could not allocate a private package temporary directory",
    ))
}

fn unique_temporary_file(parent: &Path, prefix: &str) -> io::Result<(PathBuf, File)> {
    for attempt in 0..100 {
        let path = parent.join(format!(
            ".herdr-{}-{prefix}-{attempt}.tmp",
            std::process::id()
        ));
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => return Ok((path, file)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "could not allocate a private package temporary file",
    ))
}

fn archive_name(version: &str, target: &str) -> String {
    format!("herdr-{version}-{target}{}", archive_suffix(target))
}

fn archive_suffix(target: &str) -> &'static str {
    if target == "windows-x86_64" {
        ".zip"
    } else {
        ".tar.gz"
    }
}

fn version_matches(tag: &str, version: &str) -> bool {
    tag == version
}

fn canonical_fork_version(version: &str) -> bool {
    let Some((upstream, suffix)) = version
        .strip_prefix('v')
        .and_then(|version| version.split_once("-sparkuru-patch-v"))
    else {
        return false;
    };
    let Some((fork, digits)) = suffix.rsplit_once('-') else {
        return false;
    };
    let mut components = fork.split('.');
    let (Some(major), Some(minor), Some(patch)) =
        (components.next(), components.next(), components.next())
    else {
        return false;
    };
    if components.next().is_some()
        || upstream.split('.').count() != 3
        || !upstream
            .split('.')
            .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
        || !major.bytes().all(|byte| byte.is_ascii_digit())
        || !minor.bytes().all(|byte| byte.is_ascii_digit())
        || !patch.bytes().all(|byte| byte.is_ascii_digit())
        || !digits.bytes().all(|byte| byte.is_ascii_digit())
        || digits.len() != 4
        || (major.len() > 1 && major.starts_with('0'))
        || (minor.len() > 1 && minor.starts_with('0'))
        || (patch.len() > 1 && patch.starts_with('0'))
    {
        return false;
    }
    let (Ok(major), Ok(minor), Ok(patch)) = (
        major.parse::<u16>(),
        minor.parse::<u16>(),
        patch.parse::<u16>(),
    ) else {
        return false;
    };
    major <= 9
        && minor <= 99
        && patch <= 9
        && format!("{:04}", major * 1000 + minor * 10 + patch) == digits
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;
    use std::process::Command;

    struct TestHome {
        root: PathBuf,
        previous: Option<OsString>,
    }

    impl TestHome {
        fn new() -> Self {
            let base = std::env::temp_dir();
            for attempt in 0..100 {
                let root = base.join(format!(
                    "herdr-package-test-{}-{attempt}",
                    std::process::id()
                ));
                if fs::create_dir(&root).is_ok() {
                    let previous = std::env::var_os(crate::home::HERDR_HOME_ENV_VAR);
                    std::env::set_var(crate::home::HERDR_HOME_ENV_VAR, &root);
                    return Self { root, previous };
                }
            }
            panic!("could not allocate isolated HERDR_HOME");
        }
    }

    impl Drop for TestHome {
        fn drop(&mut self) {
            match self.previous.take() {
                Some(value) => std::env::set_var(crate::home::HERDR_HOME_ENV_VAR, value),
                None => std::env::remove_var(crate::home::HERDR_HOME_ENV_VAR),
            }
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn accepts_only_canonical_fork_versions() {
        assert!(canonical_fork_version("v0.9.5-sparkuru-patch-v0.4.1-0041"));
        assert!(!canonical_fork_version("0.9.5-sparkuru-patch-v1.2.3-1023"));
        assert!(!canonical_fork_version("0.9.5"));
        assert!(!canonical_fork_version("v0.9.5-sparkuru-patch-v0.4.1-0040"));
        assert!(!canonical_fork_version(
            "v0.9.5-sparkuru-patch-v0.04.1-0041"
        ));
    }

    #[test]
    fn archive_names_match_full_release_contract() {
        assert_eq!(
            archive_name("v0.9.5-sparkuru-patch-v0.4.1-0041", "linux-x86_64"),
            "herdr-v0.9.5-sparkuru-patch-v0.4.1-0041-linux-x86_64.tar.gz"
        );
        assert_eq!(archive_suffix("windows-x86_64"), ".zip");
    }

    #[test]
    fn rejects_non_github_release_downloads() {
        assert!(!trusted_download_url("https://example.test/herdr.zip"));
        assert!(trusted_download_url(
            "https://github.com/sparkuru/herdr/releases/download/v1/herdr.zip"
        ));
    }

    #[test]
    fn noninteractive_acquisition_fails_closed() {
        if !io::stdin().is_terminal() {
            assert!(confirm_yes_no("unused").is_err());
        }
    }

    #[test]
    fn full_fixture_is_verified_and_posix_binary_is_materialized() {
        let _env_lock = crate::config::test_config_env_lock().lock().unwrap();
        let home = TestHome::new();
        let version = "v0.9.5-sparkuru-patch-v0.4.1-0041";
        let platform = RemotePlatform {
            os: "linux",
            arch: "x86_64",
        };
        let root = home.root.join("fixture");
        let payload = root.join("payload");
        let packages = root.join("packages");
        fs::create_dir_all(&payload).expect("fixture payload");
        fs::create_dir_all(&packages).expect("fixture packages");
        fs::write(payload.join("herdr"), b"fixture-herdr").expect("fixture binary");
        let archive = packages.join(archive_name(version, "linux-x86_64"));
        let status = Command::new("tar")
            .args(["-czf"])
            .arg(&archive)
            .arg("-C")
            .arg(&payload)
            .arg("herdr")
            .status()
            .expect("tar");
        assert!(status.success());
        let size = fs::metadata(&archive).expect("archive metadata").len();
        let digest = crate::checksum::file_sha256(&archive).expect("archive digest");
        let manifest = serde_json::json!({
            "schema_version": 1,
            "version": version,
            "packages": [{
                "target": "linux-x86_64",
                "platform": "linux",
                "architecture": "x86_64",
                "archive": archive_name(version, "linux-x86_64"),
                "size": size,
                "sha256": digest
            }]
        });
        fs::write(
            root.join("manifest.json"),
            serde_json::to_vec(&manifest).expect("manifest"),
        )
        .expect("manifest write");
        let source = source_from_full(&platform, version, &root).expect("full source");
        let cache = cache_path(version, "linux-x86_64");
        let cached =
            publish_cached(source, &cache, version, "linux-x86_64").expect("publish full cache");
        let reused = verified_cache(&cache, version, "linux-x86_64")
            .expect("cache check")
            .expect("cache reuse");
        assert_eq!(cached.path, reused.path);
        let executable = materialize_for_platform(&platform, reused).expect("materialize");
        assert_eq!(
            fs::read(&executable.path).expect("executable"),
            b"fixture-herdr"
        );
        executable.cleanup();
        fs::write(&cache, b"corrupt").expect("corrupt cache");
        assert!(verified_cache(&cache, version, "linux-x86_64")
            .expect("corrupt cache check")
            .is_none());
    }

    #[test]
    fn failed_publication_does_not_replace_existing_cache() {
        let _env_lock = crate::config::test_config_env_lock().lock().unwrap();
        let home = TestHome::new();
        let root = home.root.join("publish");
        fs::create_dir(&root).expect("publish root");
        let source = root.join("source");
        let cache = root.join("cache");
        fs::write(&source, b"old").expect("source");
        fs::write(&cache, b"existing").expect("existing cache");
        let result = publish_file_with_digest(&source, &cache, "v0", "linux-x86_64");
        assert_eq!(
            result.expect_err("replacement must fail").kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(fs::read(&cache).expect("cache"), b"existing");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn cache_lock_serializes_competing_publishers() {
        let _env_lock = crate::config::test_config_env_lock().lock().unwrap();
        let _home = TestHome::new();
        let version = "v9.9.9-sparkuru-patch-v9.9.9-9999";
        let cache = cache_path(version, "linux-x86_64");
        let lock = acquire_lock(&cache).expect("first lock");
        let contender = OpenOptions::new()
            .read(true)
            .write(true)
            .open(cache.with_extension("lock"))
            .expect("contender");
        assert!(contender.try_lock().is_err());
        drop(lock);
        contender.try_lock().expect("lock released");
    }
}
