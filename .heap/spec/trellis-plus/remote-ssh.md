# Direct SSH identity and discovery

## 1. Scope and trigger

Apply these rules to direct SSH launches, bootstrap, transfers, bridges, reattachment and remote status. Local commands and arguments after `--` retain their own parsing.

## 2. Signatures

Both `herdr -i <file> --remote <target>` and `herdr --remote <target> -i <file>` accept `status [--json]`. Carry `RemoteLaunch.identity: Option<PathBuf>` through the invocation. Keep identity paths out of endpoint messages.

## 3. Contracts

Pass the file as a separate OpenSSH argument. Preserve agent and alias handling. Scope managed control sockets to the selected identity. With an explicit file and no scoped socket, use `ControlPath=none`. Status requires batch mode, strict host verification, disabled host-key updates and no new master. Maintain the status JSON schema and avoid installation and service startup.

## 4. Validation and errors

Reject duplicate, missing and control-character values. Check that an explicit file is regular and can be opened before connecting. OpenSSH handles key contents and passphrases. Classify exit 255 using available diagnostics and retain the stage. An unclassified failure stays a transport error.

## 5. Good, base and bad cases

A relative file containing spaces and Unicode remains one argument. Without a file, keep normal configured identities. A missing file must fail locally even when an agent could authenticate.

## 6. Required tests

Run `identity_is_passed_as_one_argument_to_ssh_scp_and_bridge` for argument boundaries and control isolation, `identity_file_validation_requires_an_openable_regular_file` for local failures and `ssh_check_message_is_visible_while_authentication_waits` for live prompts and contextual errors.

## 7. Wrong and correct handling

Retrying a login-shell lookup through /bin/sh after SSH exit 255 can repeat authentication and conceal the cause. Stop discovery on 255. Retain the fallback for ordinary shell lookup failures.

## Direct interactive attach

Direct interactive attach selects a single SSH process by default. Only an exact `HERDR_REMOTE_POSIX_SINGLE_SSH=0` selects the previous flow. Preserve saved-machine and status behavior. The bootstrap must fit cmd.exe's command length limit. Only fixed, encoded drivers belong in the command. Never interpolate host paths or user arguments into shell selection.

The POSIX driver must hand MSYS, MINGW and Cygwin to Windows PowerShell before the first request. Windows PowerShell signals readiness before receiving the driver. Read requests one at a time through the original binary pipe and let the native bridge inherit it. Restrict uploads to new installer and ZIP files under the verified temporary directory, reject reparse points and retain package verification. When a host does not support the driver, report the failure and allow an explicit legacy launch. Never silently retry authentication.

Keep OpenSSH in charge of authentication. Send setup requests over the same child that becomes the first bridge. Each request has a base64 command, an exact byte count for optional upload data and a response with exit code and separate stdout/stderr lengths. Bound the combined response to 16 MiB. No command may consume the next request. After a framing error or timeout, retire the channel. Never retry an ambiguous installation.

Only the installer receives upload bytes on fd 3. Keep confirmation, digest verification and managed path checks. The bridge switch transfers the original pipes without consuming the first frame. A later independent connection can require fresh authentication. Run the single_ssh tests and the password-only lab check described in scripts/server-lab/README.md. Compare prompt counts with successful sshd logins and require a command result from the target terminal.

## Windows client verification

Exercise direct attach in a real Windows console and run both identity argument orders for `status --json` with and without a console. Capture the exit code, parsed target version, compatibility and server state. On a password-only endpoint, batch status must fail with authentication diagnostics and leave host trust unchanged. Check the same host with native OpenSSH and compare successful authentications in the disposable server log. A successful login alone does not prove that status completed or that the bridge delivered a frame.

- Accept bridge streams in nonblocking mode before forwarding data. On Windows, retry only a busy pipe mode change within its deadline. Never replay setup, credentials or a write to retry a mode change.
- Windows OpenSSH 9.5p1 can stall at stdout shutdown after receiving the remote exit status in a console-less SSH session. Verify stdout redirection independently of stdin and stderr. Keep interactive and ordinary console streams on pipes. When both stdin and stdout are redirected, pass framed POSIX probes via the existing Base64 command with ssh -n. Capture stdout and stderr in separate exclusive delete-on-close files, enforce a 16 MiB result limit per stream, and preserve cancellation and timeout handling. A redirected POSIX probe needs a working base64 decoder on the target. Check that no capture remains after completion.
- With redirected stdin and stdout, Windows OpenSSH 9.5 and 10.4 can stop at the first separator of a changed-key warning. Never classify a separator or exit 255 alone as a changed key. For the noninteractive framed probe only, place `-E` before the destination. Pin a fresh private directory. While ssh writes, retain only a metadata handle to the original log. Use ReOpenFile on that handle to read and dispose of the original even if its name changes. Preserve raw stderr and charge the log to the same 16 MiB diagnostic budget, including after exit. Reap the child before discarding the log. Never emit raw logs in test reports or retry authentication to recover a diagnostic.
- Run `file_capture_rewinds_stdout_and_preserves_stderr`, `ssh_diagnostic_log_allows_exclusive_writer_and_cleans_up`, `ssh_diagnostic_log_never_reads_or_removes_a_replacement`, `bridge_cancellation_releases_stalled_preamble_upload_and_download` and `bridge_drains_final_output_while_descendant_retains_pipes`. Use `windows_client_status.py --quick` for redirected triage and the default matrix for console and argument-order coverage. Require remote shell evidence for password attach. A second prompt following a pipe error is a bridge failure until evidence establishes another cause.

## Two-factor and disconnect evidence

Use `python3 scripts/server-lab/single_ssh.py "$RUN" --mfa-reconnect` on a disposable full device. Require both OpenSSH public-key and password authentication on each independent connection. Match the partial public-key and accepted password log entries by source port. Enable verbose logging only on the disposable listener so the first factor is visible. Count abandoned first-factor attempts separately. After cutting the active client transport, require an explicit disconnect notice, a fresh login and a command that reads the original remote shell PID and a shell-only token. A surviving prompt or a replayed screen alone cannot establish continuity.

## Saved machines and live endpoint checks

When a direct connection matches an enabled saved target and session, the running server must satisfy the live endpoint requirements. A status report about the installed binary cannot establish that the running service supports the presentation fence.

With an authenticated single SSH child, inspect the selected executable's optional `remote_endpoint_probe_v1` client status field before choosing the probe. A true value enables `remote-client-bridge --probe-endpoint-v1` on that same child. The helper connects only to the existing session socket, performs an inactive handshake, and returns the session, generation, methods and capabilities. Validate the session and generation and use the negotiated lists. Never launch a service for this query. Missing or false advertisement keeps the existing batch bridge for older helpers. After choosing the inline path, a failed exchange, rejection or invalid reply ends setup without a second authentication or an install offer.

Use the disposable `single_ssh.py --saved-check` scenario. Require one login and one SSH transport, an inactive handshake before the active client, and a command executed by the target shell. Also check that probing a stopped server leaves it stopped. For `--timeout-check`, capture only whether the timeout diagnostic was emitted, the exit status, the elapsed time and process counts. Do not retain the PTY stream.

## Local Ports Manager

1. Scope. Local, named and SSH clients sharing the same Unix or Windows x86_64 user's Herdr runtime directory manage the same local IPv4 loopback listeners. The SSH destination only supplies a default for new rules. A Session handoff, sidebar close or client exit must leave saved forwards running. Never adopt existing external listeners.
2. Signature. `PortForward::start_managed(target, local, remote, identity, agent)` owns the listener and SSH children. The local manager samples `connections()` and `error()` outside rendering. Drop the selected handle to stop it. Keep SSH agent context per rule.
3. Contract. Direct launches pass `HERDR_PORTS_SSH_IDENTITY` to the local client only. An empty value selects normal SSH configuration. A path applies only to the original target. Overwrite inherited values on launch. Never send the path over the endpoint or persist it in a rule.
4. Validation. Reject option-shaped targets, invalid ports and occupied loopback addresses. A missing direct context must not silently lose an explicit key. SSH failure releases the listener before publishing a sanitized error.
5. Cases. Forward local 8080 to workbox 3000. A blank local field uses the remote port. Changing workbox to another alias drops the explicit identity. An external listener survives a conflict.
6. Tests. Cover selection and cancellation, port_forward_binds_loopback_and_drop_releases_only_its_listener and the ignored port_forward_real_ssh_smoke on an isolated device. Check bytes through a real SSH connection. On Windows run the ignored `ports_manager::windows_tests::real_manager` against a disposable SSH echo target. Assert the complete reply after upload FIN, including the trailing `PORTS-END` marker.
7. Avoid reporting end-to-end success on bind. Report local listening until an incoming connection invokes SSH to reach the remote loopback address.
8. CLI lifetime. `Lease::connect()` owns temporary mappings. Release only the matching lease on quit, EOF, interrupt or socket loss. Commit Keep before detaching a mapping from its lease. A second client stopping or keeping a mapping must never disrupt other leases. Verify simultaneous CLI sessions with distinct identities and real bytes through both listeners.
9. Recovery. Reopen saved rules stopped after a manager or system restart. Store rule identity, revision, destination, port numbers, `needs_identity` and `had_agent_context`. The last flag records availability of an agent for a rule without an explicit key. It cannot establish which key authenticated SSH. Never save agent or key paths. When the agent context is missing after a cold start, require an agent or explicit identity before listening. Stopping keeps the saved definition and removing deletes it.
10. Cross-window edits. On the same target a blank identity retains the rule's context, even in another direct SSH window. Reject Edit on temporary mappings until Keep succeeds. Exercise `same_target_without_new_identity_retains_original_ssh_context` and `provided_agent_context_requires_context_after_cold_recovery`.
11. Storage. Support an existing user-owned 0775 run directory without changing its permissions. Reject a foreign or world-writable run directory. Pin and recheck directory identities during reads and writes, keep the rules directory private (0700) and its file private (0600). Exercise offline listing, first write, recovery and path replacement with a group-writable parent.
