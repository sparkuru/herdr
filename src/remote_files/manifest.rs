//! Complete download plans, independent of browser pagination and expanded rows.
use super::{fs, valid, Budget, Data};
use crate::protocol::files::{DownloadItem, LIMIT};
use std::{collections::BTreeSet, io, path::Path};

pub(super) fn collect(root: &Path, paths: Vec<String>, budget: &Budget<'_>) -> io::Result<Data> {
    const MAX_ITEMS: usize = 4096;
    if paths.is_empty() || paths.len() > 128 || paths.iter().any(|p| !valid(p)) {
        return Err(io::Error::other("Select 1–128 valid download paths"));
    }
    // Every parent sorts before its descendants, so overlapping selections
    // coalesce in the pending set before we ever visit the shared entries.
    let mut pending: BTreeSet<_> = paths.into_iter().collect();
    let mut items = Vec::new();
    let mut remaining = LIMIT - 4096; // Leave room for the endpoint envelope.
    while let Some(path) = pending.pop_first() {
        budget.check()?;
        let relative = Path::new(&path);
        let (dir, size) = match fs::list(root, relative) {
            Ok(children) => {
                for child in children {
                    budget.check()?;
                    let name = child?
                        .file_name()
                        .into_string()
                        .map_err(|_| io::Error::other("Download contains a non-UTF-8 path"))?;
                    let child = format!("{path}/{name}");
                    if !valid(&child) {
                        return Err(io::Error::other("Unsupported download path"));
                    }
                    pending.insert(child);
                    if items.len() + pending.len() >= MAX_ITEMS {
                        return Err(io::Error::other("Download exceeds 4096 entries"));
                    }
                }
                (true, 0)
            }
            Err(_) => (false, fs::read(root, relative)?.metadata()?.len()),
        };
        let item = DownloadItem { path, dir, size };
        let encoded = serde_json::to_vec(&item)?;
        remaining = remaining
            .checked_sub(encoded.len() + 1)
            .ok_or_else(|| io::Error::other("Download list too large; select fewer entries"))?;
        items.push(item);
    }
    Ok(Data::DownloadManifest { items })
}

#[cfg(test)]
mod tests {
    use super::super::{execute, tests::Fixture, Query, PAGE};
    use super::*;
    use std::sync::atomic::AtomicBool;

    #[test]
    fn remote_workspace_transfer_manifest_includes_empty_dirs_and_overlapping_pages() {
        let fixture = Fixture::new("manifest");
        std::fs::create_dir_all(fixture.0.join("dir/empty")).unwrap();
        for n in 0..=PAGE {
            std::fs::write(fixture.0.join(format!("dir/{n}")), b"abc").unwrap();
        }
        let query = Query::DownloadManifest {
            paths: vec!["dir/0".into(), "dir".into()],
        };
        let Data::DownloadManifest { items } =
            execute(&fixture.0, query.clone(), &AtomicBool::new(false)).unwrap()
        else {
            panic!("expected manifest")
        };
        assert_eq!(items.len(), PAGE + 3);
        assert!(items.iter().any(|x| x.dir && x.path == "dir/empty"));
        assert_eq!(
            items.iter().map(|x| x.size).sum::<u64>(),
            3 * (PAGE as u64 + 1)
        );
        assert!(execute(&fixture.0, query, &AtomicBool::new(true)).is_err());
    }

    #[test]
    fn remote_workspace_transfer_manifest_rejects_incomplete_plans() {
        let fixture = Fixture::new("manifest-invalid");
        std::fs::create_dir(fixture.0.join("dir")).unwrap();
        let fetch = |paths| {
            execute(
                &fixture.0,
                Query::DownloadManifest { paths },
                &AtomicBool::new(false),
            )
        };
        assert!(fetch(vec!["dir".into(), "../escape".into()]).is_err());
        assert!(fetch(vec!["dir".into(), "missing".into()]).is_err());
        assert!(fetch(vec!["dir".into(); 129]).is_err());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&fixture.0, fixture.0.join("dir/link")).unwrap();
            assert!(fetch(vec!["dir".into()]).is_err());
        }
    }
}
