//! Read-only workspace queries. Called from bounded server workers only.
use crate::platform::{workspace_files as fs, ChildPipe};
use crate::protocol::files::{Data, Item, Query};
use base64::{engine::general_purpose::STANDARD, Engine};
use std::io::{self, Read};
use std::path::{Component, Path};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

mod diff;
pub(crate) mod edit;
mod literal;
mod manifest;

const PAGE: usize = 128;
const MAX_BYTES: usize = 64 * 1024;
const MAX_TOOL_BYTES: usize = 1024 * 1024;
const MAX_PATH: usize = 3000;
const MAX_MATCHES: usize = 200;

pub(crate) fn tool_available(name: &str) -> bool {
    fs::executable(name).is_some()
}

pub(crate) fn execute(root: &Path, query: Query, cancelled: &AtomicBool) -> Result<Data, String> {
    let budget = Budget {
        cancelled,
        deadline: Instant::now() + Duration::from_secs(4),
    };
    let run = || -> io::Result<Data> {
        budget.check()?;
        if !root.is_absolute() {
            return Err(io::Error::other("Workspace directory unavailable"));
        }
        let root = root.canonicalize()?;
        let data = match query {
            Query::DownloadManifest { paths } => manifest::collect(&root, paths, &budget)?,
            Query::List { path, offset } => list(&root, &path, offset, &budget)?,
            Query::Read { path } => text(&root, &path)?,
            Query::Image { path } => image(&root, &path)?,
            Query::ImageChunk { path, offset } => image_chunk(&root, &path, offset, false, None)?,
            Query::GifChunk { path, offset } => image_chunk(&root, &path, offset, true, None)?,
            Query::Tools | Query::SearchTools => {
                // A slow or broken helper must not consume the other helper's budget.
                let probe = || Budget {
                    cancelled,
                    deadline: Instant::now() + Duration::from_millis(1200),
                };
                let git = git(&root, &["rev-parse", "--is-inside-work-tree"], &probe())
                    .is_ok_and(|result| result.trim() == "true");
                let literal = !tool_available("rg");
                let search = !literal
                    && command(&root, "rg", &["--version"], &probe()).is_ok_and(
                        |(output, truncated)| !truncated && output.starts_with(b"ripgrep "),
                    );
                if matches!(query, Query::SearchTools) {
                    Data::SearchTools {
                        git,
                        search,
                        literal,
                    }
                } else {
                    Data::Tools { git, search }
                }
            }
            Query::Git => Data::Git {
                changes: changes(&root, &budget, None)?.rows,
            },
            Query::Diff { path, staged } => diff::preview(&root, &path, staged, &budget)?,
            Query::Search { query } => search(&root, &query, SearchOptions::default(), &budget)?,
            Query::SearchOptions {
                query,
                case_sensitive,
                whole_word,
                regex,
            } => search(
                &root,
                &query,
                SearchOptions {
                    case_sensitive,
                    whole_word,
                    regex,
                },
                &budget,
            )?,
            Query::SearchLiteral { query } => {
                if tool_available("rg") {
                    return Err(io::Error::other("Search tools changed, refresh workspace"));
                }
                literal::search(&root, &query, &budget)?
            }
        };
        budget.check()?;
        Ok(data)
    };
    run().map_err(|err| err.to_string())
}

struct Budget<'a> {
    cancelled: &'a AtomicBool,
    deadline: Instant,
}

impl Budget<'_> {
    fn check(&self) -> io::Result<()> {
        if self.cancelled.load(Ordering::Relaxed) {
            return Err(io::Error::other("Workspace request cancelled"));
        }
        if Instant::now() >= self.deadline {
            return Err(io::Error::other("Workspace request timed out"));
        }
        Ok(())
    }
}

// A component must remain one normal component on the host, including when
// joining it independently. Reject ambiguous separators and terminal controls.
pub(crate) fn valid(path: &str) -> bool {
    path.len() <= MAX_PATH
        && !path.chars().any(char::is_control)
        && path.split('/').all(|s| {
            !s.contains('\\')
                && matches!(Path::new(s).components().next(), Some(Component::Normal(_)))
        })
}

fn list(root: &Path, path: &str, offset: usize, budget: &Budget<'_>) -> io::Result<Data> {
    if !path.is_empty() && !valid(path) {
        return Err(io::Error::other("Invalid directory path"));
    }
    if offset > 100_000 {
        return Err(io::Error::other("Directory exceeds the browsing limit"));
    }
    let mut items = Vec::new();
    let mut bytes = 0;
    let mut more = false;
    let mut skipped = 0;
    for child in fs::list(root, Path::new(path))? {
        budget.check()?;
        let child = child?;
        let Some(name) = child.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let name = if path.is_empty() {
            name
        } else {
            format!("{path}/{name}")
        };
        if !valid(&name) {
            continue;
        }
        let kind = child.file_type()?;
        if !kind.is_dir() && !kind.is_file() {
            continue;
        }
        if skipped < offset {
            skipped += 1;
            continue;
        }
        bytes += name.len();
        if items.len() == PAGE || bytes > MAX_BYTES {
            more = true;
            break;
        }
        items.push(Item {
            path: name,
            dir: kind.is_dir(),
        });
    }
    items.sort_unstable_by(|a, b| b.dir.cmp(&a.dir).then_with(|| a.path.cmp(&b.path)));
    Ok(Data::List { items, more })
}

// Start at the filesystem root, not the parent directory. This makes the
// existing workspace reader check every ancestor for symlinks.
pub(crate) fn preview_link(path: &str, cancelled: &AtomicBool) -> Result<Data, String> {
    let (root, path) = link_parts(path)?;
    execute(root, Query::Read { path }, cancelled)
}

fn link_parts(path: &str) -> Result<(&Path, String), String> {
    let path = Path::new(path);
    if !path.is_absolute() {
        return Err("Expected an absolute file path on this host".into());
    }
    let root = path.ancestors().last().ok_or("Missing filesystem root")?;
    let relative = path
        .strip_prefix(root)
        .ok()
        .and_then(Path::to_str)
        .ok_or("Invalid file path")?;
    let relative = relative.replace(std::path::MAIN_SEPARATOR, "/");
    Ok((root, relative))
}

// Retain only block fingerprints to detect same-length, same-mtime rewrites.
pub(crate) type LinkBlocks = std::sync::OnceLock<Vec<[u8; 32]>>;

pub(crate) fn link_image(
    path: &str,
    offset: u64,
    gif: bool,
    blocks: &LinkBlocks,
    cancelled: &AtomicBool,
) -> Result<Data, String> {
    let (root, relative) = link_parts(path)?;
    image_chunk(root, &relative, offset, gif, Some((blocks, cancelled))).map_err(|e| e.to_string())
}

fn check_image_header(bytes: &[u8]) -> io::Result<()> {
    if !bytes.starts_with(b"\x89PNG\r\n\x1a\n") && !bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        return Err(io::Error::other("Expected a PNG or JPEG image"));
    }
    Ok(())
}

fn image_chunk(
    root: &Path,
    path: &str,
    offset: u64,
    gif: bool,
    link: Option<(&LinkBlocks, &AtomicBool)>,
) -> io::Result<Data> {
    use crate::protocol::files::{IMAGE_CHUNK_SIZE, IMAGE_TOTAL_LIMIT};
    use std::io::{Seek, SeekFrom};

    if !valid(path) {
        return Err(io::Error::other("Invalid file path"));
    }
    let mut file = fs::read(root, Path::new(path))?;
    let metadata = file.metadata()?;
    let modified = metadata.modified().ok();
    let total = metadata.len();
    if total > IMAGE_TOTAL_LIMIT as u64 {
        return Err(io::Error::other("Over 10 MiB preview limit"));
    }
    if offset >= total {
        return Err(io::Error::other("Invalid image offset"));
    }
    // Requests are independent. Validate even a non-initial chunk against
    // the same open file we use for its bytes.
    let mut header = [0; 8];
    file.read_exact(&mut header[..total.min(8) as usize])?;
    if gif {
        if !header.starts_with(b"GIF87a") && !header.starts_with(b"GIF89a") {
            return Err(io::Error::other("Expected a GIF image"));
        }
    } else {
        check_image_header(&header)?;
    }
    file.seek(SeekFrom::Start(offset))?;
    let mut bytes = vec![0; (total - offset).min(IMAGE_CHUNK_SIZE as u64) as usize];
    file.read_exact(&mut bytes)?;
    if let Some((blocks, cancelled)) = link {
        use sha2::{Digest, Sha256};
        let changed = || io::Error::other("Image changed, reopen it");
        let digest: [u8; 32] = Sha256::digest(&bytes).into();
        if offset == 0 {
            let mut hashes = vec![digest];
            let mut remaining = total as usize - bytes.len();
            let mut buffer = vec![0; remaining.min(IMAGE_CHUNK_SIZE)];
            while remaining != 0 {
                if cancelled.load(Ordering::Acquire) {
                    return Err(io::Error::other("Preview cancelled"));
                }
                let len = remaining.min(buffer.len());
                file.read_exact(&mut buffer[..len])?;
                hashes.push(Sha256::digest(&buffer[..len]).into());
                remaining -= len;
            }
            blocks.set(hashes).map_err(|_| changed())?;
        } else if !offset.is_multiple_of(IMAGE_CHUNK_SIZE as u64)
            || blocks
                .get()
                .and_then(|v| v.get(offset as usize / IMAGE_CHUNK_SIZE))
                != Some(&digest)
        {
            return Err(changed());
        }
    }
    let after = file.metadata()?;
    if after.len() != total || after.modified().ok() != modified {
        return Err(io::Error::other("Image changed, reopen it"));
    }
    Ok(Data::ImageChunk {
        modified: modified.and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()),
        base64: STANDARD.encode(bytes),
        total,
        offset,
    })
}

fn image(root: &Path, path: &str) -> io::Result<Data> {
    use crate::protocol::files::IMAGE_LIMIT;

    if !valid(path) {
        return Err(io::Error::other("Invalid file path"));
    }
    let mut bytes = Vec::new();
    fs::read(root, Path::new(path))?
        .take(IMAGE_LIMIT as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > IMAGE_LIMIT {
        return Err(io::Error::other(format!(
            "Image limit: {} KiB",
            IMAGE_LIMIT / 1024
        )));
    }
    check_image_header(&bytes)?;
    Ok(Data::Image {
        base64: STANDARD.encode(bytes),
    })
}

fn text(root: &Path, path: &str) -> io::Result<Data> {
    if !valid(path) {
        return Err(io::Error::other("Invalid file path"));
    }
    let mut bytes = Vec::new();
    fs::read(root, Path::new(path))?
        .take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    let mut truncated = bytes.len() > MAX_BYTES;
    bytes.truncate(MAX_BYTES);
    let text = match std::str::from_utf8(&bytes) {
        Ok(text) => text,
        Err(err) if truncated && err.error_len().is_none() => {
            std::str::from_utf8(&bytes[..err.valid_up_to()]).map_err(io::Error::other)?
        }
        Err(_) => return Err(io::Error::other("Preview requires UTF-8 text")),
    };
    if text
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\t' | '\r' | '\n'))
    {
        return Err(io::Error::other("Cannot preview binary or control data"));
    }
    let mut source = text.lines();
    let lines = source
        .by_ref()
        .take(4096)
        .map(|line| line.replace('\r', " "))
        .collect();
    truncated |= source.next().is_some();
    Ok(Data::Text { lines, truncated })
}

fn command(
    root: &Path,
    tool: &str,
    args: &[&str],
    budget: &Budget<'_>,
) -> io::Result<(Vec<u8>, bool)> {
    budget.check()?;
    let exe =
        fs::executable(tool).ok_or_else(|| io::Error::other(format!("{tool} unavailable")))?;
    let mut cmd = Command::new(exe);
    cmd.current_dir(root)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    crate::platform::configure_background_command(&mut cmd);
    if tool == "git" {
        for (key, _) in std::env::vars_os() {
            if key.to_string_lossy().starts_with("GIT_") {
                cmd.env_remove(key);
            }
        }
        cmd.env("GIT_OPTIONAL_LOCKS", "0")
            .env("GIT_NO_LAZY_FETCH", "1")
            .env("GIT_TERMINAL_PROMPT", "0");
    }
    let mut child = cmd.spawn()?;
    let result = (|| {
        let mut pipe = ChildPipe::new_reader(
            child
                .stdout
                .take()
                .ok_or_else(|| io::Error::other("No tool output pipe"))?,
        )?;
        let mut buf = [0; 8192];
        let mut bytes = Vec::new();
        loop {
            budget.check()?;
            match pipe.read(&mut buf) {
                Ok(0) => match child.try_wait()? {
                    Some(status)
                        if status.success()
                            || (tool == "rg"
                                && status.code() == Some(1)
                                && args != ["--version"]) =>
                    {
                        return Ok((bytes, false))
                    }
                    Some(_)
                        if tool == "rg"
                            && args.contains(&"--json")
                            && !args.contains(&"--fixed-strings") =>
                    {
                        return Err(io::Error::other(
                            "rg search failed, check regular expression",
                        ))
                    }
                    Some(_) => return Err(io::Error::other(format!("{tool} command failed"))),
                    None => std::thread::sleep(Duration::from_millis(5)),
                },
                Ok(n) => {
                    if bytes.len() + n > MAX_TOOL_BYTES {
                        return Ok((bytes, true));
                    }
                    bytes.extend_from_slice(&buf[..n]);
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => pipe.wait(false)?,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            }
        }
    })();
    if !matches!(result, Ok((_, false))) {
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}

fn git(root: &Path, args: &[&str], budget: &Budget<'_>) -> io::Result<String> {
    let mut argv = vec!["-c", "core.fsmonitor=false"];
    argv.extend_from_slice(args);
    let (bytes, overflow) = command(root, "git", &argv, budget)?;
    if overflow {
        return Err(io::Error::other("Git status exceeds output limit"));
    }
    String::from_utf8(bytes).map_err(io::Error::other)
}

struct Changes {
    rows: Vec<(String, String)>,
    source: Option<String>,
}

fn changes(root: &Path, budget: &Budget<'_>, selected: Option<&str>) -> io::Result<Changes> {
    let mut source = None;
    // Porcelain always uses repository-relative names even from a subdirectory.
    let prefix = git(root, &["rev-parse", "--show-prefix"], budget)?;
    let prefix = prefix.trim_end_matches(['\r', '\n']);
    let status = git(
        root,
        &[
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
            "--ignore-submodules=all",
            "--",
            ".",
        ],
        budget,
    )?;
    let mut changes = Vec::new();
    let mut bytes = 0;
    let mut rows = status.split_terminator('\0');
    while let Some(row) = rows.next() {
        let (Some(xy), Some(name)) = (row.get(..2), row.get(3..)) else {
            continue;
        };
        // For a rename or copy -z puts the source in the following field.
        let old = xy.contains(['R', 'C']).then(|| rows.next()).flatten();
        let Some(path) = name.strip_prefix(prefix).filter(|p| valid(p)) else {
            continue;
        };
        if selected == Some(path) {
            source = old
                .and_then(|p| p.strip_prefix(prefix))
                .filter(|p| valid(p))
                .map(str::to_owned);
        }
        bytes += path.len();
        if bytes > MAX_BYTES || changes.len() == 2048 {
            return Err(io::Error::other("Too many Git changes"));
        }
        changes.push((path.to_owned(), xy.to_owned()));
    }
    Ok(Changes {
        rows: changes,
        source,
    })
}

#[derive(Default)]
struct SearchOptions {
    case_sensitive: bool,
    whole_word: bool,
    regex: bool,
}

fn validate_query(query: &str) -> io::Result<()> {
    if query.is_empty() || query.len() > 1024 || query.chars().any(char::is_control) {
        return Err(io::Error::other(
            "Expected a single-line search up to 1024 bytes",
        ));
    }
    Ok(())
}

fn search(
    root: &Path,
    query: &str,
    options: SearchOptions,
    budget: &Budget<'_>,
) -> io::Result<Data> {
    validate_query(query)?;
    let mut args = vec![
        "--no-config",
        "--json",
        "--threads",
        "2",
        "--max-filesize",
        "8M",
        "--path-separator",
        "/",
        "--hidden",
        "--glob",
        "!.git",
        if options.case_sensitive {
            "--case-sensitive"
        } else {
            "--ignore-case"
        },
    ];
    if !options.regex {
        args.push("--fixed-strings");
    }
    if options.whole_word {
        args.push("--word-regexp");
    }
    args.extend_from_slice(&["--", query, "."]);
    let (output, mut truncated) = command(root, "rg", &args, budget)?;
    let mut matches = Vec::new();
    let mut bytes = 0;
    for row in output.split(|c| *c == b'\n') {
        budget.check()?;
        let Ok(record) = serde_json::from_slice::<serde_json::Value>(row) else {
            continue;
        };
        if record["type"] != "match" {
            continue;
        }
        let data = &record["data"];
        let (Some(path), Some(line), Some(content)) = (
            data["path"]["text"].as_str(),
            data["line_number"].as_u64(),
            data["lines"]["text"].as_str(),
        ) else {
            continue;
        };
        let path = path.trim_start_matches("./");
        if !valid(path) {
            continue;
        }
        let content: String = content
            .chars()
            .take(320)
            .filter(|c| !c.is_control())
            .collect();
        bytes += path.len() + content.len();
        if matches.len() == MAX_MATCHES || bytes > MAX_BYTES {
            truncated = true;
            break;
        }
        matches.push((path.to_owned(), line as usize, content));
    }
    Ok(Data::Search { matches, truncated })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, path::PathBuf};

    pub(super) struct Fixture(pub(super) PathBuf);

    impl Fixture {
        pub(super) fn new(label: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "herdr-workspace-{}-{}-{label}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            fs::create_dir(&path).unwrap();
            Self(path)
        }

        fn query(&self, query: Query) -> Result<Data, String> {
            execute(&self.0, query, &AtomicBool::new(false))
        }

        fn read(&self, path: &str) -> Result<Data, String> {
            self.query(Query::Read { path: path.into() })
        }

        fn page(&self, path: &str, offset: usize) -> Result<Data, String> {
            self.query(Query::List {
                path: path.into(),
                offset,
            })
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn remote_workspace_image_is_confined_and_fits_the_file_reply() {
        use crate::protocol::files::{Payload, Reply, IMAGE_LIMIT, LIMIT};

        let tmp = Fixture::new("image");
        let query = |path: &str| tmp.query(Query::Image { path: path.into() });
        let file = tmp.0.join("preview.png");
        let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
        bytes.resize(IMAGE_LIMIT, 0);
        fs::write(&file, &bytes).unwrap();
        let data = query("preview.png").unwrap();
        let Data::Image { base64 } = &data else {
            panic!("expected encoded image");
        };
        assert_eq!(STANDARD.decode(base64).unwrap(), bytes);
        let reply = Reply {
            id: u64::MAX,
            result: Ok(Payload::Data(data)),
        };
        assert!(serde_json::to_vec(&reply).unwrap().len() <= LIMIT);
        assert!(query("../preview.png").is_err());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&file, tmp.0.join("alias.png")).unwrap();
            assert!(query("alias.png").is_err());
        }
        bytes.push(0);
        fs::write(&file, &bytes).unwrap();
        assert!(query("preview.png").unwrap_err().contains("limit"));
        fs::write(&file, "plain text").unwrap();
        assert!(query("preview.png").unwrap_err().contains("PNG"));
        fs::write(tmp.0.join("photo.jpg"), [0xff, 0xd8, 0xff, 0xe0]).unwrap();
        assert!(matches!(query("photo.jpg"), Ok(Data::Image { .. })));
    }

    #[test]
    fn remote_workspace_image_chunks_bound_offsets_and_reassemble() {
        use crate::protocol::files::{Payload, Reply, IMAGE_CHUNK_SIZE, IMAGE_TOTAL_LIMIT, LIMIT};
        let tmp = Fixture::new("image-chunks");
        let file = tmp.0.join("image.png");
        let query = |path: &str, offset| {
            tmp.query(Query::ImageChunk {
                path: path.into(),
                offset,
            })
        };
        let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
        bytes.resize(IMAGE_CHUNK_SIZE, 1);
        bytes.extend_from_slice(b"tail");
        fs::write(&file, &bytes).unwrap();
        let mut result = Vec::new();
        for start in [0, IMAGE_CHUNK_SIZE as u64] {
            let data = query("image.png", start).unwrap();
            let Data::ImageChunk {
                modified: _,
                base64,
                total,
                offset,
            } = &data
            else {
                panic!("expected image chunk")
            };
            assert_eq!((*offset, *total), (start, bytes.len() as u64));
            result.extend(STANDARD.decode(base64).unwrap());
            let reply = Reply {
                id: u64::MAX,
                result: Ok(Payload::Data(data)),
            };
            assert!(serde_json::to_vec(&reply).unwrap().len() <= LIMIT);
        }
        assert_eq!(result, bytes);
        assert!(query("image.png", bytes.len() as u64).is_err());
        assert!(query("../image.png", 0).is_err());
        let handle = fs::OpenOptions::new().write(true).open(&file).unwrap();
        handle.set_len(IMAGE_TOTAL_LIMIT as u64).unwrap();
        assert!(query("image.png", IMAGE_TOTAL_LIMIT as u64 - 1).is_ok());
        handle.set_len(IMAGE_TOTAL_LIMIT as u64 + 1).unwrap();
        assert!(query("image.png", 0).unwrap_err().contains("limit"));
        drop(handle);
        fs::write(&file, b"plain text").unwrap();
        assert!(query("image.png", 2).unwrap_err().contains("PNG"));
    }

    #[test]
    fn terminal_link_image_chunks_check_source_and_isolate_gif() {
        use crate::protocol::files::{IMAGE_CHUNK_SIZE, IMAGE_TOTAL_LIMIT};
        let tmp = Fixture::new("link-chunks");
        let file = tmp.0.canonicalize().unwrap().join("test.gif");
        let path = file.to_str().unwrap();
        let blocks = LinkBlocks::new();
        let chunk = |offset| link_image(path, offset, true, &blocks, &AtomicBool::new(false));
        let mut bytes = b"GIF89a".to_vec();
        bytes.resize(IMAGE_CHUNK_SIZE + 1, 42);
        fs::write(&file, &bytes).unwrap();
        assert!(tmp
            .query(Query::ImageChunk {
                path: "test.gif".into(),
                offset: 0
            })
            .is_err());
        assert!(tmp
            .query(Query::GifChunk {
                path: "test.gif".into(),
                offset: 0
            })
            .is_ok());
        let next = IMAGE_CHUNK_SIZE as u64;
        assert!(chunk(next).is_err());
        assert!(matches!(chunk(0), Ok(Data::ImageChunk { offset: 0, .. })));
        assert!(chunk(1).is_err());
        assert!(
            matches!(chunk(next),Ok(Data::ImageChunk{base64,..}) if STANDARD.decode(&base64).unwrap()==[42])
        );
        bytes[IMAGE_CHUNK_SIZE] = 43;
        fs::write(&file, &bytes).unwrap();
        assert!(chunk(next).unwrap_err().contains("changed"));
        let handle = fs::OpenOptions::new().write(true).open(&file).unwrap();
        handle.set_len(IMAGE_TOTAL_LIMIT as u64 + 1).unwrap();
        assert!(chunk(0).unwrap_err().contains("limit"));
    }

    #[test]
    fn terminal_link_preview_checks_ancestors_and_preserves_text_limits() {
        let tmp = Fixture::new("terminal-link");
        let root = tmp.0.canonicalize().unwrap();
        let preview = |path: &Path| preview_link(path.to_str().unwrap(), &AtomicBool::new(false));
        let source = root.join("code.rs");
        fs::write(&source, "x".repeat(MAX_BYTES + 1)).unwrap();
        assert!(matches!(
            preview(&source),
            Ok(Data::Text {
                truncated: true,
                ..
            })
        ));
        assert!(preview(Path::new("code.rs")).is_err());
        assert!(preview(&root).is_err());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&root, root.join("alias")).unwrap();
            assert!(preview(&root.join("alias/code.rs")).is_err());
        }
    }

    #[test]
    fn workspace_files_reject_invalid_paths_and_cancel_before_io() {
        let tmp = Fixture::new("invalid");
        fs::write(tmp.0.join("a"), "ok").unwrap();
        for name in ["..", "../a", "/a", "./a", "x/../a", "x//a", "x\\a", "a\x1b"] {
            assert!(tmp.read(name).is_err(), "{name:?}");
            assert!(tmp.page(name, 0).is_err(), "{name:?}");
        }
        let result = execute(
            &tmp.0,
            Query::Read { path: "a".into() },
            &AtomicBool::new(true),
        );
        assert!(result.unwrap_err().contains("cancelled"));
    }

    #[cfg(unix)]
    #[test]
    fn workspace_files_refuse_links_even_after_directory_was_listed() {
        use std::os::unix::fs::symlink;
        let tmp = Fixture::new("links");
        let outside = Fixture::new("other");
        fs::write(outside.0.join("data"), "other").unwrap();
        fs::create_dir(tmp.0.join("child")).unwrap();
        tmp.page("", 0).unwrap();
        fs::remove_dir(tmp.0.join("child")).unwrap();
        symlink(&outside.0, tmp.0.join("child")).unwrap();
        symlink(outside.0.join("data"), tmp.0.join("data")).unwrap();
        assert!(tmp.page("child", 0).is_err());
        assert!(tmp.read("child/data").is_err());
        assert!(tmp.read("data").is_err());
    }

    #[test]
    fn workspace_files_page_directory_and_bound_utf8_preview() {
        let tmp = Fixture::new("page");
        fs::create_dir(tmp.0.join("sub")).unwrap();
        for i in 0..=PAGE {
            fs::write(tmp.0.join(format!("sub/{i}")), "text").unwrap();
        }
        let Data::List { items, more } = tmp.page("sub", 0).unwrap() else {
            panic!()
        };
        assert!(more);
        assert_eq!(items.len(), PAGE);
        let Data::List { items: next, more } = tmp.page("sub", items.len()).unwrap() else {
            panic!()
        };
        assert!(!more);
        assert_eq!(next.len(), 1);
        assert!(!items.contains(&next[0]));
        assert_eq!(
            tmp.read(&next[0].path).unwrap(),
            Data::Text {
                lines: vec!["text".into()],
                truncated: false
            }
        );
        fs::write(
            tmp.0.join("big"),
            format!("{}尾", "a".repeat(MAX_BYTES - 1)),
        )
        .unwrap();
        let Data::Text { lines, truncated } = tmp.read("big").unwrap() else {
            panic!()
        };
        assert!(truncated);
        assert_eq!(lines[0].len(), MAX_BYTES - 1);
        fs::write(tmp.0.join("binary"), b"ABC\0DEF").unwrap();
        assert!(tmp.read("binary").is_err());
    }

    #[test]
    fn workspace_files_search_options_preserve_case_word_and_regex_semantics() {
        if !tool_available("rg") {
            return;
        }
        let tmp = Fixture::new("options");
        fs::write(tmp.0.join("code"), "Demo1\ndemo1\nDemo12\nDemo1x\n").unwrap();
        let options = |query: &str| Query::SearchOptions {
            query: query.into(),
            case_sensitive: true,
            whole_word: true,
            regex: true,
        };
        assert_eq!(
            tmp.query(options("Demo[0-9]")).unwrap(),
            Data::Search {
                matches: vec![("code".into(), 1, "Demo1".into())],
                truncated: false,
            }
        );
        // A malformed regex must not be retried as a literal.
        assert!(tmp.query(options("[")).is_err());
        assert!(tmp
            .query(Query::SearchLiteral {
                query: "demo".into()
            })
            .is_err());
    }

    #[test]
    fn workspace_files_scope_git_changes_and_literal_search_to_current_directory() {
        let tmp = Fixture::new("tools");
        let root = tmp.0.join("inside");
        fs::create_dir(&root).unwrap();
        fs::write(tmp.0.join("outside"), "a+b").unwrap();
        fs::write(root.join("file.txt"), "aaab\nA+B\n").unwrap();
        let run = |query| execute(&root, query, &AtomicBool::new(false)).unwrap();
        if tool_available("git") {
            let budget = Budget {
                cancelled: &AtomicBool::new(false),
                deadline: Instant::now() + Duration::from_secs(4),
            };
            git(&tmp.0, &["init", "-q"], &budget).unwrap();
            assert_eq!(
                run(Query::Git),
                Data::Git {
                    changes: vec![("file.txt".into(), "??".into())]
                }
            );
        }
        if tool_available("rg") {
            assert_eq!(
                run(Query::Search {
                    query: "a+b".into()
                }),
                Data::Search {
                    matches: vec![("file.txt".into(), 2, "A+B".into())],
                    truncated: false
                }
            );
        }
    }
}
