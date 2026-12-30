//! Versioned rule definitions. Runtime state, keys and agent paths never enter this file.
#[cfg(all(test, unix))]
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::platform::ports_store::Directory;

use super::Rule;

const LIMIT: u64 = 1024 * 1024;
const MAX_RULES: usize = 256;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct SavedRule {
    pub(super) id: u64,
    pub(super) revision: u64,
    pub(super) target: String,
    pub(super) local: u16,
    pub(super) remote: u16,
    pub(super) needs_identity: bool,
    // Records a supplied context only; it does not describe SSH authentication.
    // Older documents omit this field.
    #[serde(default, skip_serializing_if = "is_false")]
    pub(super) had_agent_context: bool,
}

fn is_false(value: &bool) -> bool {
    !*value
}

impl SavedRule {
    pub(super) fn from_rule(rule: &Rule, had_agent_context: bool) -> Self {
        Self {
            id: rule.id,
            revision: rule.revision,
            target: rule.target.clone(),
            local: rule.local,
            remote: rule.remote,
            needs_identity: rule.needs_identity,
            had_agent_context,
        }
    }

    pub(super) fn stopped(self) -> Rule {
        Rule {
            id: self.id,
            revision: self.revision,
            target: self.target,
            local: self.local,
            remote: self.remote,
            temporary: false,
            needs_identity: self.needs_identity,
            listening: false,
            connections: 0,
            error: None,
        }
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Document {
    version: u32,
    rules: Vec<SavedRule>,
}

fn corrupt() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "invalid or unsupported ports rules file",
    )
}

fn decode(bytes: Option<&[u8]>) -> io::Result<Vec<SavedRule>> {
    let Some(bytes) = bytes else {
        return Ok(Vec::new());
    };
    let doc: Document = serde_json::from_slice(bytes).map_err(|_| corrupt())?;
    if doc.version != 1 || doc.rules.len() > MAX_RULES {
        return Err(corrupt());
    }
    let mut ids = std::collections::HashSet::new();
    for rule in &doc.rules {
        if rule.id == 0
            || rule.revision == 0
            || rule.local == 0
            || rule.remote == 0
            || !super::server::valid_target(&rule.target)
            || !ids.insert(rule.id)
        {
            return Err(corrupt());
        }
    }
    Ok(doc.rules)
}

fn persistent_root(
    run: &Path,
    home: Option<&Path>,
    herdr_home: Option<&Path>,
    xdg: Option<&Path>,
) -> bool {
    let explicit = home.is_some_and(Path::is_absolute) || herdr_home.is_some_and(Path::is_absolute);
    let legacy = xdg.is_some_and(|root| {
        root.is_absolute() && run == root.join(crate::config::app_dir_name()).as_path()
    });
    // home::layout otherwise falls back to temp_dir when HOME is missing.
    // Explicit HERDR_HOME or HOME may intentionally select an isolated root.
    run.is_absolute() && (explicit || legacy)
}

fn run_root() -> io::Result<PathBuf> {
    let layout = crate::home::layout();
    let home =
        std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from);
    let herdr_home = std::env::var_os("HERDR_HOME").map(PathBuf::from);
    let xdg = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from);
    if !persistent_root(
        &layout.run,
        home.as_deref(),
        herdr_home.as_deref(),
        xdg.as_deref(),
    ) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "ports rules require a persistent home",
        ));
    }
    Ok(layout.run)
}

pub(super) fn offline() -> io::Result<Vec<Rule>> {
    offline_at(&run_root()?)
}

fn offline_at(run: &Path) -> io::Result<Vec<Rule>> {
    let dir = match Directory::open(run, false) {
        Ok(dir) => dir,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    Ok(decode(dir.read(LIMIT)?.as_deref())?
        .into_iter()
        .map(|saved| {
            let revision = super::revision_token(saved.id, saved.revision, None);
            let mut rule = saved.stopped();
            rule.revision = revision;
            rule
        })
        .collect())
}

pub(super) struct Store {
    dir: Directory,
    baseline: Option<Vec<u8>>,
}

impl Store {
    #[cfg(all(test, unix))]
    pub(super) fn from_test_dir(dir: File) -> io::Result<(Self, Vec<SavedRule>)> {
        let dir = Directory::from_test_dir(dir);
        let baseline = dir.read(LIMIT)?;
        let rules = decode(baseline.as_deref())?;
        Ok((Self { dir, baseline }, rules))
    }

    pub(super) fn open() -> io::Result<(Self, Vec<SavedRule>)> {
        Self::open_at(&run_root()?)
    }

    fn open_at(run: &Path) -> io::Result<(Self, Vec<SavedRule>)> {
        let dir = Directory::open(run, true)?;
        let baseline = dir.read(LIMIT)?;
        let rules = decode(baseline.as_deref())?;
        Ok((Self { dir, baseline }, rules))
    }

    pub(super) fn save(&mut self, rules: Vec<SavedRule>) -> io::Result<()> {
        if rules.len() > MAX_RULES {
            return Err(io::Error::other("too many ports rules"));
        }
        let bytes = serde_json::to_vec(&Document { version: 1, rules }).map_err(|_| corrupt())?;
        decode(Some(&bytes))?;
        if bytes.len() as u64 > LIMIT {
            return Err(corrupt());
        }
        self.dir.replace(
            self.baseline.as_deref(),
            &bytes,
            LIMIT,
            super::server::random_id()?,
        )?;
        self.baseline = Some(bytes);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use std::fs;
    #[cfg(unix)]
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
    #[cfg(unix)]
    use std::sync::atomic::{AtomicU64, Ordering};

    #[cfg(unix)]
    static NEXT: AtomicU64 = AtomicU64::new(1);

    #[cfg(unix)]
    struct Fixture(PathBuf);

    #[cfg(unix)]
    impl Fixture {
        fn new() -> Self {
            let path = PathBuf::from("/tmp").join(format!(
                "herdr-ports-rules-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
            Self(path)
        }
    }

    #[cfg(unix)]
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[cfg(unix)]
    #[test]
    fn group_writable_run_reads_empty_saves_and_reopens_private_rules() {
        let fixture = Fixture::new();
        let run = fixture.0.join("run");
        fs::create_dir(&run).unwrap();
        fs::set_permissions(&run, fs::Permissions::from_mode(0o775)).unwrap();
        assert_eq!(fs::metadata(&run).unwrap().mode() & 0o777, 0o775);
        assert!(offline_at(&run).unwrap().is_empty());
        assert!(!run.join("ports-manager-data").exists());

        let (mut store, rules) = Store::open_at(&run).unwrap();
        assert!(rules.is_empty());
        let private = run.join("ports-manager-data");
        assert_eq!(fs::metadata(&private).unwrap().mode() & 0o777, 0o700);
        let expected = SavedRule {
            id: 17,
            revision: 3,
            target: "host".into(),
            local: 8080,
            remote: 80,
            needs_identity: true,
            had_agent_context: false,
        };
        store.save(vec![expected.clone()]).unwrap();
        assert_eq!(
            fs::metadata(private.join("rules.json")).unwrap().mode() & 0o777,
            0o600
        );
        drop(store);

        let offline = offline_at(&run).unwrap();
        assert_eq!(offline.len(), 1);
        assert_eq!(offline[0].id, expected.id);
        assert_eq!(offline[0].target, expected.target);
        assert_eq!(offline[0].local, expected.local);
        assert_eq!(offline[0].remote, expected.remote);
        assert!(offline[0].needs_identity);
        assert!(!offline[0].listening);
        let (_, reopened) = Store::open_at(&run).unwrap();
        assert_eq!(reopened, vec![expected]);
        assert_eq!(fs::metadata(&run).unwrap().mode() & 0o777, 0o775);
    }

    #[test]
    fn refuses_unknown_versions_and_invalid_rules() {
        assert!(decode(Some(br#"{"version":2,"rules":[]}"#)).is_err());
        assert!(decode(Some(br#"{"version":1,"rules":[{"id":1,"revision":1,"target":"host","local":0,"remote":80,"needs_identity":false}]}"#)).is_err());
        assert!(decode(Some(br#"{"version":1,"rules":[],"future":true}"#)).is_err());
        assert!(decode(None).unwrap().is_empty());
    }

    #[test]
    fn legacy_rule_without_agent_context_remains_readable() {
        let bytes = br#"{"version":1,"rules":[{"id":1,"revision":1,"target":"host","local":8080,"remote":80,"needs_identity":false}]}"#;
        let rules = decode(Some(bytes)).unwrap();
        assert_eq!(rules.len(), 1);
        assert!(!rules[0].had_agent_context);
    }

    #[cfg(unix)]
    #[test]
    fn implicit_temporary_fallback_is_not_a_persistent_root() {
        let fallback = Path::new("/tmp/.herdr/run");
        assert!(!persistent_root(fallback, None, None, None));
        assert!(persistent_root(
            fallback,
            None,
            Some(Path::new("/tmp/fixture")),
            None
        ));
        assert!(persistent_root(
            Path::new("/home/user/.herdr/run"),
            Some(Path::new("/home/user")),
            None,
            None
        ));
        let legacy = Path::new("/config").join(crate::config::app_dir_name());
        assert!(persistent_root(
            &legacy,
            None,
            None,
            Some(Path::new("/config"))
        ));
    }
}
