use super::*;

#[cfg(unix)]
mod mixed;

/// Run the headless server. This is the entry point called from main.rs.
pub fn run_server() -> io::Result<()> {
    let launcher_warning = crate::platform::leave_launcher_job();
    crate::platform::ignore_server_hangup();
    let args: Vec<String> = std::env::args().collect();
    let handoff_import = args.get(2).map(String::as_str) == Some("--handoff-import");
    let process_context = crate::platform::prepare_server_process(handoff_import);
    init_logging();
    if let Some(warning) = launcher_warning {
        warn!("{warning}");
    }
    match process_context {
        Ok(true) => info!("server using persistent user service context"),
        Ok(false) => {}
        Err(err) => {
            warn!(%err, "could not select persistent user service context; retaining inherited context")
        }
    }
    crate::platform::raise_server_nofile_limit();

    if handoff_import {
        let socket_path = args
            .get(3)
            .map(PathBuf::from)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "missing handoff socket"))?;
        let token = args
            .get(4)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "missing handoff token"))?;
        return run_handoff_import_server(&socket_path, token);
    }

    let loaded_config = config::Config::load();
    #[cfg(windows)]
    if loaded_config.config.server.allow_unelevated_clients {
        crate::platform::allow_unelevated_clients();
    }
    let (api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
    let event_hub = api::EventHub::default();
    let server_stop = crate::server::shutdown::ServerStop::default();

    #[cfg(herdr_pty_supervisor)]
    let startup = crate::server::batch::Startup::begin(match args.get(2).map(String::as_str) {
        Some("--recover-batch") => args.get(3).map(String::as_str),
        _ => None,
    })?;

    // Start the JSON API socket server.
    let _api_server = match api::start_server_with_stop_control(
        api_tx.clone(),
        event_hub.clone(),
        server_stop.clone(),
    ) {
        Ok(server) => server,
        Err(err) if err.kind() == io::ErrorKind::AddrInUse => {
            eprintln!("error: herdr server is already running");
            eprintln!("api socket: {}", api::socket_path().display());
            std::process::exit(1);
        }
        Err(err) => return Err(err),
    };

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(io::Error::other)?;

    let result = rt.block_on(async {
        // Create the App (with AppState, event channels, etc.).
        #[cfg(herdr_pty_supervisor)]
        let mut recovery = startup
            .recovery()
            .inspect_err(|err| warn!(%err, "failed to load supervised session"))?;
        #[cfg(herdr_pty_supervisor)]
        let mut app = if let Some(manifest) = recovery.as_mut() {
            let fds = reattach::prepare(manifest, true)
                .inspect_err(|err| warn!(%err, "failed to reclaim supervised PTYs"))?;
            let mut imports = manifest
                .panes
                .drain(..)
                .zip(fds)
                .map(|(state, master_fd)| {
                    (
                        state.pane_id,
                        crate::handoff_runtime::ImportedHandoffRuntime { master_fd, state },
                    )
                })
                .collect::<HashMap<_, _>>();
            let mut detached = HashMap::new();
            if let Some(identity) = &manifest.recovery {
                for slot in identity.detached.keys() {
                    detached.insert(
                        *slot,
                        imports.remove(slot).ok_or(io::ErrorKind::InvalidData)?,
                    );
                }
            }
            let mut restored = app::App::new_from_handoff(
                &loaded_config.config,
                config::config_diagnostic_summary(&loaded_config.diagnostics),
                api_rx,
                event_hub,
                &manifest.snapshot,
                &mut imports,
            )
            .inspect_err(|err| warn!(%err, "failed to restore supervised pane runtimes"))?;
            if let Some(identity) = &manifest.recovery {
                reattach::restore_bindings(&mut restored, identity, &manifest.snapshot, detached)?;
                for (id, _) in identity.detached.values() {
                    restored.register_pool_runtime(id, manifest.snapshot.pool.get(id))?;
                }
                for route in restored.state.pool_routes.values_mut() {
                    if let Some(saved) = manifest.snapshot.pool.get(&route.terminal_id) {
                        route.aliases.clone_from(&saved.aliases);
                    }
                }
            }
            restored
        } else {
            app::App::try_new(
                &loaded_config.config,
                app::AppPolicy {
                    reboot: startup.reboot()?,
                    ..app::AppPolicy::PRODUCTION
                },
                config::config_diagnostic_summary(&loaded_config.diagnostics),
                api_rx,
                event_hub,
            )?
        };
        #[cfg(not(herdr_pty_supervisor))]
        let mut app = app::App::try_new(
            &loaded_config.config,
            app::AppPolicy::PRODUCTION,
            config::config_diagnostic_summary(&loaded_config.diagnostics),
            api_rx,
            event_hub,
        )?;
        seed_startup_workspace_if_empty(&mut app);

        // Create the headless server.
        let mut server = match HeadlessServer::new(
            app,
            &loaded_config.diagnostics,
            Some(api_tx.clone()),
            Some(_api_server),
            server_stop,
        ) {
            Ok(server) => server,
            Err(err) if err.kind() == io::ErrorKind::AddrInUse => {
                eprintln!("error: herdr server is already running");
                eprintln!("client socket: {}", client_socket_path().display());
                std::process::exit(1);
            }
            Err(err) => {
                warn!(%err, "failed to initialize headless server and client listener");
                return Err(err);
            }
        };

        #[cfg(herdr_pty_supervisor)]
        {
            server.recovered_batch = startup.complete()?;
        }
        #[cfg(herdr_pty_supervisor)]
        if let Some(manifest) = recovery {
            server.api_window_title = manifest.api_window_title;
            server.app.assume_handoff_ownership();
            server.app.unpause_handoff_readers();
            server.pending_handoff_repaint_nudge = true;
        }
        info!(
            api_socket = %api::socket_path().display(),
            client_socket = %client_socket_path().display(),
            "herdr server started"
        );
        print_ready_message(&api::socket_path(), &client_socket_path());
        server.app.run_plugin_startup_hooks();

        server.run().await
    });

    rt.shutdown_timeout(Duration::from_millis(100));
    crate::logging::shutdown("server");
    result
}

fn seed_startup_workspace_if_empty(app: &mut app::App) {
    let Some(cwd) = take_startup_cwd() else {
        return;
    };

    if !app.state.workspaces.is_empty() || app.terminal_runtimes.len() != 0 {
        info!(
            cwd = %cwd.display(),
            "restored session already has terminals; ignoring startup cwd"
        );
        return;
    }

    match app.create_workspace_with_options(cwd.clone(), true) {
        Ok(_) => {
            info!(cwd = %cwd.display(), "created startup workspace");
        }
        Err(err) => {
            warn!(cwd = %cwd.display(), err = %err, "failed to create startup workspace");
            app.state.mode = app::Mode::Navigate;
        }
    }
}

fn take_startup_cwd() -> Option<PathBuf> {
    let cwd = std::env::var_os(crate::server::autodetect::STARTUP_CWD_ENV_VAR)?;
    std::env::remove_var(crate::server::autodetect::STARTUP_CWD_ENV_VAR);
    (!cwd.is_empty()).then(|| PathBuf::from(cwd))
}

#[cfg(unix)]
fn run_handoff_import_server(socket_path: &Path, token: &str) -> io::Result<()> {
    let loaded_config = config::Config::load();
    let mut received = crate::server::handoff::receive(socket_path, token)?;
    crate::server::handoff::log_import_result(received.manifest.panes.len());

    let (api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
    let event_hub = api::EventHub::default();
    let server_stop = crate::server::shutdown::ServerStop::default();
    let handoff_version = received.manifest.version;
    #[cfg(all(unix, herdr_pty_supervisor))]
    let mixed_v3 = handoff_version == reattach::MIXED_VERSION;
    #[cfg(not(all(unix, herdr_pty_supervisor)))]
    let mixed_v3 = false;
    #[cfg(not(all(unix, herdr_pty_supervisor)))]
    let _ = (handoff_version, mixed_v3);

    #[cfg(all(unix, herdr_pty_supervisor))]
    if mixed_v3 {
        let direct_fds = std::mem::take(&mut received.fds);
        received.fds = reattach::prepare_mixed(&mut received.manifest, direct_fds)?;
    } else if handoff_version == reattach::VERSION {
        received.fds = reattach::prepare(&mut received.manifest, false)?;
    }
    #[cfg(all(unix, herdr_pty_supervisor))]
    let mixed_panes = if mixed_v3 {
        Some(crate::server::handoff::manifest_pane_identities(
            &received.manifest,
        ))
    } else {
        None
    };
    let received_fds = std::mem::take(&mut received.fds);
    let mut imports = mixed::build_imports(&mut received.manifest, received_fds)?;

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(io::Error::other)?;

    let result = rt.block_on(async {
        let app = app::App::new_from_handoff(
            &loaded_config.config,
            config::config_diagnostic_summary(&loaded_config.diagnostics),
            api_rx,
            event_hub.clone(),
            &received.manifest.snapshot,
            &mut imports,
        )?;
        mixed::ensure_imports_consumed(&imports)?;
        crate::server::handoff::report_restored(&mut received.stream)?;
        if std::env::var("HERDR_TEST_HANDOFF_IMPORT_FAIL").as_deref() == Ok("after_restored") {
            return Err(io::Error::other(
                "test handoff import failure after restored",
            ));
        }
        wait_for_old_public_sockets_to_close(Duration::from_secs(5))?;

        let api_server = api::start_server_with_stop_control(
            api_tx.clone(),
            event_hub.clone(),
            server_stop.clone(),
        )?;
        let mut server = HeadlessServer::new(
            app,
            &loaded_config.diagnostics,
            Some(api_tx.clone()),
            Some(api_server),
            server_stop,
        )?;
        // Carried across before any client attaches, so the first title sent is
        // the override rather than the configured one it replaced.
        server.api_window_title = received.manifest.api_window_title.take();
        // A restart announced before the handoff still commits after it.
        server
            .host_shutdown_intent
            .set(received.manifest.host_shutdown_intent);
        crate::server::handoff::report_ready(&mut received.stream)?;
        #[cfg(herdr_pty_supervisor)]
        let mut mixed_targets = HashMap::new();
        #[cfg(herdr_pty_supervisor)]
        if handoff_version == reattach::VERSION || mixed_v3 {
            use std::io::Write;
            let targets = server
                .app
                .terminal_runtimes
                .values()
                .filter_map(|r| r.supervisor())
                .map(|link| link.standby())
                .collect::<io::Result<HashMap<_, _>>>()?;
            if mixed_v3 {
                mixed_targets = targets.clone();
            }
            serde_json::to_writer(&mut received.stream, &targets).map_err(io::Error::other)?;
            received.stream.write_all(b"\n")?;
        }
        crate::server::handoff::wait_committed(&mut received.stream)?;
        #[cfg(herdr_pty_supervisor)]
        if mixed_v3 {
            #[cfg(unix)]
            mixed::claim_supervisors(&server, &received.manifest, &mixed_targets)?;
        } else {
            for runtime in server.app.terminal_runtimes.values() {
                if let Some(link) = runtime.supervisor() {
                    link.claim()?;
                }
            }
        }
        server.app.assume_handoff_ownership();
        server.app.unpause_handoff_readers();
        server.pending_handoff_repaint_nudge = true;
        #[cfg(all(unix, herdr_pty_supervisor))]
        if mixed_v3 {
            let panes = mixed_panes
                .clone()
                .ok_or_else(|| io::Error::other("missing mixed handoff pane identities"))?;
            let record = crate::server::handoff::MixedCommitRecord {
                handoff: token.to_owned(),
                destination_pid: std::process::id(),
                ready: true,
                panes: panes.clone(),
            };
            let fault = std::env::var("HERDR_TEST_HANDOFF_IMPORT_FAIL").ok();
            if fault.as_deref() == Some("late_owned") {
                let _ = received.stream.shutdown(std::net::Shutdown::Both);
                let late = record;
                if let Err(err) = std::thread::Builder::new()
                    .name("herdr-handoff-late-record".into())
                    .spawn(move || {
                        std::thread::sleep(Duration::from_secs(8));
                        if let Err(err) =
                            crate::server::handoff::write_mixed_commit_record(&late)
                        {
                            tracing::warn!(
                                %err,
                                "failed to write delayed mixed handoff commit evidence"
                            );
                        }
                    })
                {
                    warn!(%err, "could not start delayed mixed handoff evidence writer");
                }
            } else {
                if let Err(err) = crate::server::handoff::write_mixed_commit_record(&record) {
                    warn!(%err, "failed to persist mixed handoff commit evidence");
                }
                if fault.as_deref() == Some("lost_owned") {
                    let _ = received.stream.shutdown(std::net::Shutdown::Both);
                } else {
                    let ack = crate::server::handoff::MixedOwnedAck {
                        handoff: token.to_owned(),
                        panes,
                    };
                    if let Err(err) =
                        crate::server::handoff::report_mixed_owned(&mut received.stream, &ack)
                    {
                        warn!(err = %err, "failed to report mixed handoff ownership; continuing as owner");
                    }
                }
            }
        } else if std::env::var("HERDR_TEST_HANDOFF_IMPORT_FAIL").as_deref() == Ok("lost_owned") {
            let _ = received.stream.shutdown(std::net::Shutdown::Both);
        } else if let Err(err) = crate::server::handoff::report_owned(&mut received.stream) {
            warn!(err = %err, "failed to report handoff ownership; continuing as owner");
        }
        #[cfg(not(all(unix, herdr_pty_supervisor)))]
        {
            if std::env::var("HERDR_TEST_HANDOFF_IMPORT_FAIL").as_deref() == Ok("lost_owned") {
                let _ = received.stream.shutdown(std::net::Shutdown::Both);
            } else if let Err(err) = crate::server::handoff::report_owned(&mut received.stream) {
                warn!(err = %err, "failed to report handoff ownership; continuing as owner");
            }
        }
        #[cfg(herdr_pty_supervisor)]
        if let Err(err) = crate::server::batch::active::register() {
            warn!(%err, "could not register live handoff for reboot");
        }
        info!("handoff import server started");
        print_ready_message(&api::socket_path(), &client_socket_path());
        server.app.run_plugin_startup_hooks();
        server.run().await
    });

    rt.shutdown_timeout(Duration::from_millis(100));
    crate::logging::shutdown("server");
    result
}

#[cfg(not(unix))]
fn run_handoff_import_server(_socket_path: &Path, _token: &str) -> io::Result<()> {
    Err(io::Error::other("live handoff is only supported on Unix"))
}

fn print_ready_message(api_socket: &Path, client_socket: &Path) {
    let message = format!(
        "herdr server running; you can use any herdr CLI command in another terminal.\n\
         api socket: {}\n\
         client socket: {}\n\
         logs: {}\n\
         did you mean to open the Herdr TUI? run `herdr`; you do not need `herdr server`.\n",
        api_socket.display(),
        client_socket.display(),
        crate::session::active_logs_dir()
            .join("herdr-server.log")
            .display()
    );
    // The launching terminal may already be gone; the server keeps running.
    let _ = io::Write::write_all(&mut io::stderr(), message.as_bytes());
}

/// Initialize logging for the server process.
fn init_logging() {
    crate::logging::init_file_logging("herdr-server.log");
}
