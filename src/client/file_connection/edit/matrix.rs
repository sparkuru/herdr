//! Exercise the same open, save and uncertain-receipt path as the editor.
use super::*;

pub(in crate::client::file_connection) fn save(
    endpoints: &mut EndpointRegistry,
    mut receive: impl FnMut() -> Reply,
    context: (&str, u64, String),
    path: &str,
    original: &[u8],
    changed: Vec<u8>,
) {
    let (boot, token, root) = context;
    let mut files = FileConnection {
        identity: Some((1, boot.into())),
        token: Some(token),
        focus: Some("pane".into()),
        workspace: Some("space".into()),
        ..Default::default()
    };
    files.browser.set_root(root);
    let open = |files: &mut FileConnection, endpoints: &mut EndpointRegistry| {
        files.send(
            endpoints,
            Action::Edit {
                token,
                step: Step::Open { path: path.into() },
            },
        );
    };
    open(&mut files, endpoints);
    files.receive(1, receive());
    let opened = files.editor.opened.take().expect("complete document");
    assert_eq!(opened.bytes, original);
    let source = serde_json::to_string(&opened.source).unwrap();
    let now = Instant::now();
    let mut active = Save::start(
        &files,
        true,
        source.clone(),
        opened.version.clone(),
        changed.clone(),
        now,
        endpoints,
    )
    .unwrap();
    let mut lost = None;
    let version = loop {
        let reply = receive();
        assert_eq!(reply.id, active.id);
        if let Phase::Commit(operation) = active.phase {
            let Ok(Payload::Edit(Response::Saved {
                operation: id,
                version,
                digest: hash,
            })) = reply.result
            else {
                panic!("missing commit receipt");
            };
            assert_eq!(id, operation);
            assert_eq!(hash, digest(&changed));
            assert!(lost.replace(version).is_none(), "commit replayed");
            // Drop this successful reply before delivery. Only Result may follow.
            let deadline = active.deadline;
            assert_eq!(
                active.advance(&files, true, deadline, endpoints).unwrap(),
                None
            );
            assert_eq!(active.phase, Phase::Confirm(operation));
            continue;
        }
        files.editor.active = Some(active);
        files.receive(1, reply);
        active = files.editor.active.take().unwrap();
        if let Some(version) = active
            .advance(&files, true, Instant::now(), endpoints)
            .unwrap()
        {
            break version;
        }
    };
    assert_eq!(lost.as_ref(), Some(&version));
    assert_ne!(opened.version, version);

    let mut stale = Save::start(
        &files,
        true,
        source,
        opened.version,
        original.to_vec(),
        Instant::now(),
        endpoints,
    )
    .unwrap();
    let reply = receive();
    assert_eq!(reply.id, stale.id);
    stale.reply = Some(reply.result);
    let error = stale
        .advance(&files, true, Instant::now(), endpoints)
        .unwrap_err();
    assert!(error.contains("conflict"), "{error}");
    open(&mut files, endpoints);
    files.receive(1, receive());
    let reopened = files.editor.opened.take().unwrap();
    assert_eq!(reopened.version, version);
    assert_eq!(reopened.bytes, changed);
    println!(
        "edit verified by Result, stale save rejected, reopened {} bytes",
        changed.len()
    );
}
