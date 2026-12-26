//! Resolve every argument against one connection-owned root before touching the PTY.
use super::*;
use crate::terminal::TerminalRuntime;

pub(super) fn insert(
    roots: &Mutex<Roots>,
    target: Option<(Target, &TerminalRuntime)>,
    token: u64,
    paths: Vec<String>,
) -> Result<Payload, String> {
    let (owner, runtime) = target.ok_or("No active pane")?;
    if !cfg!(unix) || paths.len() < 2 || owner.runtime != runtime.runtime_identity() {
        return Err("Path insertion unavailable".into());
    }
    // Keep the binding stable through the single nonblocking paste. A long root
    // repeated for short names can expand well beyond the JSON request budget.
    let state = roots.try_lock().map_err(|_| "Folder busy")?;
    let mut remaining = files::LIMIT;
    let mut absolute = Vec::with_capacity(paths.len());
    for path in paths {
        let selection = PathSelection {
            path,
            absolute: true,
            insert: true,
        };
        let argument = state.path(&owner, token, &selection)?;
        // Include quotes, separators and the three extra bytes per escaped apostrophe.
        let separator = usize::from(!absolute.is_empty());
        let bytes = argument.len() + 2 + separator + 3 * argument.matches('\'').count();
        remaining = remaining.checked_sub(bytes).ok_or("Path paste too large")?;
        absolute.push(argument);
    }
    queue_paths(runtime, &absolute)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspace_files_path_batch_requires_an_established_provider() {
        let mut session = Session::default();
        let action = Action::PathBatch {
            token: 4,
            paths: vec!["a".into(), "b".into()],
        };
        assert!(!session.accept_provider(&action, true));
        assert!(session.accept_provider(&Action::LocalContext, true));
        assert!(!session.accept_provider(&action, false));
        assert!(session.accept_provider(&action, true));
        let mut ssh = Session::default();
        assert!(ssh.accept_provider(&Action::Context, false));
        assert!(ssh.accept_provider(&action, false));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn workspace_files_path_batch_validates_all_before_one_quoted_paste() {
        let (runtime, mut rx) = TerminalRuntime::test_with_channel(80, 24);
        let (other, mut other_rx) = TerminalRuntime::test_with_channel(80, 24);
        let owner = Target {
            space: "one".into(),
            pane: crate::layout::PaneId::from_raw(7),
            runtime: runtime.runtime_identity(),
        };
        let roots = Mutex::new(Roots {
            current: Some((owner.clone(), "/work dir".into())),
            token: 4,
            ..Default::default()
        });
        let paths = || vec!["z 中".into(), "sub/a'b$(echo x);*".into()];
        let target = || Some((owner.clone(), &runtime));
        for invalid in ["", "../b", "/b", "b\n", "b\r", "b\x1b", "b\u{85}"] {
            let mut names = paths();
            names[1] = invalid.into();
            assert!(insert(&roots, target(), 4, names).is_err());
        }
        assert!(insert(&roots, target(), 3, paths()).is_err());
        assert!(insert(&roots, None, 4, paths()).is_err());
        assert!(insert(&roots, target(), 4, vec!["a".into()]).is_err());
        assert!(insert(&roots, Some((owner.clone(), &other)), 4, paths()).is_err());
        let mut changed = owner.clone();
        changed.runtime = other.runtime_identity();
        assert!(insert(&roots, Some((changed, &other)), 4, paths()).is_err());
        let mut other_space = owner.clone();
        other_space.space = "two".into();
        assert!(insert(&roots, Some((other_space, &runtime)), 4, paths()).is_err());
        for root in ["/unsafe\nroot".to_owned(), format!("/{}", "x".repeat(2048))] {
            let invalid = Mutex::new(Roots {
                current: Some((owner.clone(), root.into())),
                token: 4,
                ..Default::default()
            });
            let names = (0..300).map(|i| i.to_string()).collect();
            assert!(insert(&invalid, target(), 4, names).is_err());
        }
        assert!(rx.try_recv().is_err() && other_rx.try_recv().is_err());
        assert!(matches!(
            insert(&roots, target(), 4, paths()),
            Ok(Payload::PathQueued)
        ));
        assert_eq!(
            &rx.try_recv().unwrap()[..],
            r"'/work dir/z 中' '/work dir/sub/a'\''b$(echo x);*'".as_bytes()
        );
        assert!(rx.try_recv().is_err());
        drop(rx);
        assert!(insert(&roots, target(), 4, paths()).is_err());
    }
}
