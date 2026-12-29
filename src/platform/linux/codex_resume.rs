//! Pane-scoped proof for Codex OSC 7577 resume reports.

use std::{
    collections::HashMap,
    fs::File,
    io::{BufRead, BufReader, Read},
    os::unix::ffi::OsStrExt,
    sync::{Mutex, OnceLock},
    time::{SystemTime, UNIX_EPOCH},
};

use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use base64::Engine as _;
use portable_pty::CommandBuilder;
use sha2::{Digest as _, Sha256};

use crate::platform::CODEX_RESUME_TOKEN_ENV;

const TOKEN_BYTES: usize = 32;
const TOKEN_LEN: usize = 43;
const MAX_ENV: u64 = 4 * 1024 * 1024;
const MAX_PAYLOAD: usize = 2048 - b"\x1b]7577;".len() - b"\x1b\\".len();
const MAX_AGE: u64 = 120;
const MAX_FUTURE: u64 = 30;
const KEEP_SEEN: u64 = MAX_AGE + MAX_FUTURE + 1;

type Seen = HashMap<(u32, [u8; 32]), u64>;

struct ParsedPayload<'a> {
    body: &'a str,
    mac: &'a str,
    pid: u32,
    time: u64,
    resume: Option<(String, String)>,
}

struct VerifiedReport {
    result: Option<String>,
    token_hash: [u8; 32],
    time: u64,
    now: u64,
}

pub(crate) fn apply_codex_resume_env(command: &mut CommandBuilder) {
    command.env_remove(CODEX_RESUME_TOKEN_ENV);
    let token = File::open("/dev/urandom").and_then(|mut file| {
        let mut bytes = [0_u8; TOKEN_BYTES];
        file.read_exact(&mut bytes)?;
        Ok(URL_SAFE_NO_PAD.encode(bytes))
    });
    if let Ok(token) = token {
        command.env(CODEX_RESUME_TOKEN_ENV, token);
    } else {
        tracing::warn!("failed to generate Codex terminal resume token");
    }
}

pub(crate) fn verified_codex_resume(shell_pid: u32, payload: &[u8]) -> Option<Option<String>> {
    let verified = verify_report(shell_pid, payload)?;
    let mut seen = seen()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    record_last(
        &mut seen,
        (shell_pid, verified.token_hash),
        verified.time,
        verified.now,
    )
    .then_some(verified.result)
}

fn seen() -> &'static Mutex<Seen> {
    static SEEN: OnceLock<Mutex<Seen>> = OnceLock::new();
    SEEN.get_or_init(|| Mutex::new(HashMap::new()))
}

fn record_last(seen: &mut Seen, key: (u32, [u8; 32]), time: u64, now: u64) -> bool {
    seen.retain(|_, last| now.saturating_sub(*last) <= KEEP_SEEN);
    if seen.get(&key).is_some_and(|last| time < *last) {
        return false;
    }
    seen.insert(key, time);
    true
}

fn valid_token(token: &str) -> bool {
    token.len() == TOKEN_LEN
        && token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        && URL_SAFE_NO_PAD.decode(token).is_ok_and(|bytes| {
            bytes.len() == TOKEN_BYTES && URL_SAFE_NO_PAD.encode(&bytes) == token
        })
}

fn parse_payload(payload: &[u8]) -> Option<ParsedPayload<'_>> {
    if payload.len() > MAX_PAYLOAD || payload.iter().any(|b| !b.is_ascii_graphic()) {
        return None;
    }
    let text = std::str::from_utf8(payload).ok()?;
    let (body, mac) = text.rsplit_once(":mac=")?;
    if mac.len() != 64 || !mac.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return None;
    }
    let mut fields = body.split(':');
    let pid = u32::try_from(number(fields.next()?, "pid=")?).ok()?;
    let time = number(fields.next()?, "time=")?;
    let kind = fields.next()?;
    let resume = if kind == "clear=1" {
        None
    } else {
        let (exe, uuid) = parse_argv(kind.strip_prefix("argv=")?)?;
        if fields.next().is_some_and(|cwd| !valid_cwd(cwd)) {
            return None;
        }
        Some((exe, uuid))
    };
    if fields.next().is_some() {
        return None;
    }
    Some(ParsedPayload {
        body,
        mac,
        pid,
        time,
        resume,
    })
}

fn number(text: &str, prefix: &str) -> Option<u64> {
    let digits = text.strip_prefix(prefix)?;
    if digits.is_empty()
        || (digits.len() > 1 && digits.starts_with('0'))
        || !digits.bytes().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    digits.parse().ok().filter(|value| *value > 0)
}

fn decode(text: &str) -> Option<Vec<u8>> {
    let bytes = STANDARD.decode(text).ok()?;
    (STANDARD.encode(&bytes).as_str() == text).then_some(bytes)
}

fn decode_str(text: &str) -> Option<String> {
    String::from_utf8(decode(text)?).ok()
}

fn valid_path(path: &str) -> bool {
    path.starts_with('/') && !path.chars().any(char::is_control)
}

fn valid_cwd(field: &str) -> bool {
    field
        .strip_prefix("cwd=")
        .and_then(decode_str)
        .is_some_and(|path| valid_path(&path))
}

fn parse_argv(field: &str) -> Option<(String, String)> {
    let mut args = field.split(',');
    let exe = decode_str(args.next()?)?;
    if !valid_path(&exe) || decode_str(args.next()?)? != "resume" {
        return None;
    }
    let uuid = canonical_uuid(&decode(args.next()?)?)?;
    let flag = match args.next() {
        Some(flag) => Some(decode_str(flag)?),
        None => None,
    };
    if flag.is_some_and(|flag| flag != "--no-daemon") || args.next().is_some() {
        return None;
    }
    Some((exe, uuid))
}

fn canonical_uuid(bytes: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(bytes).ok()?;
    let parts: Vec<&str> = text.split('-').collect();
    let ok = parts.len() == 5
        && parts.iter().map(|part| part.len()).eq([8, 4, 4, 4, 12])
        && parts.iter().all(|part| {
            part.bytes()
                .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
        });
    ok.then_some(text.to_owned())
}

fn mac_matches(body: &str, mac: &str, token: &str) -> bool {
    let digest = Sha256::new_with_prefix(body.as_bytes())
        .chain_update(b":")
        .chain_update(token.as_bytes())
        .finalize();
    let expected = format!("{digest:x}");
    expected.len() == mac.len()
        && expected
            .bytes()
            .zip(mac.bytes())
            .fold(0_u8, |diff, (left, right)| diff | (left ^ right))
            == 0
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Stat {
    state: char,
    pgrp: i32,
    session: i32,
    tty: i32,
    tpgid: i32,
    start: u64,
}

impl Stat {
    fn shell_ok(self) -> bool {
        !matches!(self.state, 'Z' | 'X' | 'x')
            && self.pgrp > 0
            && self.session > 0
            && self.tty != 0
            && self.tpgid > 0
    }

    fn report_ok(self, shell: Self) -> bool {
        !matches!(self.state, 'Z' | 'X' | 'x')
            && self.pgrp == shell.tpgid
            && self.session == shell.session
            && self.tty == shell.tty
    }
}

fn parse_stat(text: &str) -> Option<Stat> {
    let job = super::process_job_stat_from_stat(text)?;
    let mut fields = text.rsplit_once(')')?.1.split_ascii_whitespace();
    let tty = fields.nth(4)?.parse().ok()?;
    let tpgid = fields.next()?.parse().ok()?;
    Some(Stat {
        state: job.state,
        pgrp: job.pgrp,
        session: job.session,
        tty,
        tpgid,
        start: job.start_time,
    })
}

fn same_shell(first: Stat, second: Stat) -> bool {
    (second.start, second.pgrp, second.session, second.tty)
        == (first.start, first.pgrp, first.session, first.tty)
        && second.shell_ok()
}

fn environ_token(reader: impl Read) -> Option<String> {
    let mut token: Option<Vec<u8>> = None;
    for record in BufReader::new(reader).take(MAX_ENV).split(0) {
        let record = record.ok()?;
        let Some(value) = record.strip_prefix(b"OSC7577_TOKEN=") else {
            continue;
        };
        if token.replace(value.to_vec()).is_some() || value.len() > 64 {
            return None;
        }
    }
    String::from_utf8(token?).ok()
}

fn read_token(pid: u32) -> Option<String> {
    environ_token(File::open(format!("/proc/{pid}/environ")).ok()?)
}

fn strip_deleted(path: &[u8]) -> &[u8] {
    path.strip_suffix(b" (deleted)").unwrap_or(path)
}

fn is_codex_binary(path: &[u8]) -> bool {
    let path = strip_deleted(path);
    let Some(base) = path
        .rsplit(|&byte| byte == b'/')
        .next()
        .and_then(|base| std::str::from_utf8(base).ok())
    else {
        return false;
    };
    if matches!(base, "codex" | ".codex-wrapped") {
        return true;
    }
    let Some((arch, rest)) = base
        .strip_prefix("codex-")
        .and_then(|rest| rest.split_once('-'))
    else {
        return false;
    };
    matches!(
        arch,
        "x86_64" | "aarch64" | "arm64" | "x86" | "i686" | "armv7" | "arm" | "riscv64"
    ) && rest
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.'))
}

fn read_stat(pid: u32) -> Option<Stat> {
    parse_stat(&std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?)
}

fn read_exe(pid: u32) -> Option<Vec<u8>> {
    let target = std::fs::read_link(format!("/proc/{pid}/exe")).ok()?;
    Some(target.as_os_str().as_bytes().to_vec())
}

fn system_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs())
}

fn is_fresh(time: u64, now: u64) -> bool {
    time <= now.saturating_add(MAX_FUTURE) && now <= time.saturating_add(MAX_AGE)
}

fn binding_ok(executable: Option<&str>, exe: &[u8]) -> bool {
    is_codex_binary(exe)
        && executable
            .is_none_or(|expected| strip_deleted(exe) == strip_deleted(expected.as_bytes()))
}

fn verify_report(shell_pid: u32, payload: &[u8]) -> Option<VerifiedReport> {
    if shell_pid == 0 {
        return None;
    }
    let parsed = parse_payload(payload)?;
    let now = system_now();
    if !is_fresh(parsed.time, now) {
        return None;
    }
    let shell = read_stat(shell_pid).filter(|shell| (*shell).shell_ok())?;
    let token = read_token(shell_pid)
        .filter(|token| valid_token(token) && mac_matches(parsed.body, parsed.mac, token))?;
    let shell2 = read_stat(shell_pid).filter(|&shell2| same_shell(shell, shell2))?;
    let report = read_stat(parsed.pid)
        .filter(|report| report.start >= shell2.start && (*report).report_ok(shell2))?;
    let executable = parsed.resume.as_ref().map(|(exe, _)| exe.as_str());
    let _exe = read_exe(parsed.pid).filter(|exe| binding_ok(executable, exe))?;
    let report2 = read_stat(parsed.pid)
        .filter(|report2| report2.start == report.start && (*report2).report_ok(shell2))?;
    let _shell = read_stat(shell_pid)
        .filter(|&shell3| same_shell(shell2, shell3) && report2.report_ok(shell3))?;
    let token_hash: [u8; 32] = Sha256::digest(token.as_bytes()).into();
    Some(VerifiedReport {
        result: parsed.resume.map(|(_, uuid)| uuid),
        token_hash,
        time: parsed.time,
        now,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1_700_000_000;
    const SHELL: u32 = 100;
    const CODEX: u32 = 200;
    const UUID: &str = "123e4567-e89b-12d3-a456-426614174000";

    fn token(byte: u8) -> String {
        URL_SAFE_NO_PAD.encode([byte; TOKEN_BYTES])
    }

    fn enc(value: &str) -> String {
        STANDARD.encode(value)
    }

    fn signed(body: &str, token: &str) -> Vec<u8> {
        let mac = format!(
            "{:x}",
            Sha256::new_with_prefix(body.as_bytes())
                .chain_update(b":")
                .chain_update(token.as_bytes())
                .finalize()
        );
        format!("{body}:mac={mac}").into_bytes()
    }

    fn st(state: char, pgrp: i32, session: i32, tty: i32, tpgid: i32, start: u64) -> Stat {
        Stat {
            state,
            pgrp,
            session,
            tty,
            tpgid,
            start,
        }
    }

    #[test]
    fn apply_env_replaces_inherited_with_independent_valid_token() {
        let mut first = CommandBuilder::new("/bin/sh");
        first.env(CODEX_RESUME_TOKEN_ENV, "old");
        apply_codex_resume_env(&mut first);
        let a = first
            .get_env(CODEX_RESUME_TOKEN_ENV)
            .and_then(|value| value.to_str())
            .expect("token")
            .to_owned();
        assert!(valid_token(&a));
        assert_ne!(a, "old");
        let mut second = CommandBuilder::new("/bin/sh");
        apply_codex_resume_env(&mut second);
        let b = second
            .get_env(CODEX_RESUME_TOKEN_ENV)
            .and_then(|value| value.to_str())
            .expect("token")
            .to_owned();
        assert!(valid_token(&b));
        assert_ne!(a, b);
    }

    #[test]
    fn token_environ_stat_and_identity_checks_are_strict() {
        let valid = token(1);
        assert!(valid_token(&valid));
        assert!(!valid_token("short"));
        assert!(!valid_token(&format!("{valid}=")));
        let mut plus = valid.clone().into_bytes();
        plus[0] = b'+';
        assert!(!valid_token(std::str::from_utf8(&plus).expect("ascii")));
        let mut noncanonical = URL_SAFE_NO_PAD.encode([0_u8; TOKEN_BYTES]).into_bytes();
        noncanonical[TOKEN_LEN - 1] = b'B';
        assert!(!valid_token(
            std::str::from_utf8(&noncanonical).expect("ascii")
        ));
        let good = token(3);
        let env = format!("A=1\0FAKE_OSC7577_TOKEN=x\0OSC7577_TOKEN={good}\0B=2");
        assert_eq!(environ_token(env.as_bytes()), Some(good.clone()));
        let duplicate = format!("OSC7577_TOKEN={good}\0OSC7577_TOKEN={good}\0");
        assert_eq!(environ_token(duplicate.as_bytes()), None);
        assert_eq!(environ_token(b"PATH=/bin\0".as_slice()), None);
        assert_eq!(
            environ_token(format!("OSC7577_TOKEN={good}\0").as_bytes()),
            Some(good.clone())
        );
        let stat = concat!(
            "123 (name with ) paren) S 1 456 789 34816 456 ",
            "4194304 1 2 3 4 5 6 7 8 20 0 11 0 987654 0 0"
        );
        assert_eq!(
            parse_stat(stat),
            Some(st('S', 456, 789, 34816, 456, 987654))
        );
        assert_eq!(parse_stat("123 (short) S 1 456 789"), None);
        for path in [
            "/usr/bin/codex",
            "/n/@openai/codex-linux-x64/vendor/x86_64-unknown-linux-musl/codex/codex",
            "/nix/store/x/libexec/codex/.codex-wrapped",
            "/usr/bin/codex-x86_64-unknown-linux-musl",
            "/usr/bin/codex (deleted)",
        ] {
            assert!(is_codex_binary(path.as_bytes()), "{path}");
        }
        for path in ["/usr/bin/node", "/usr/bin/codex.js", "/tmp/my-codex", ""] {
            assert!(!is_codex_binary(path.as_bytes()), "{path}");
        }
    }

    #[test]
    fn payload_parser_is_strict() {
        let body = format!(
            "pid=200:time={NOW}:argv={},{},{},{}:cwd={}",
            enc("/opt/codex"),
            enc("resume"),
            enc(UUID),
            enc("--no-daemon"),
            enc("/work")
        );
        let binding = signed(&body, &token(7));
        let parsed = parse_payload(&binding).expect("valid");
        assert_eq!(
            (parsed.pid, parsed.time, parsed.body),
            (200, NOW, body.as_str())
        );
        assert_eq!(
            parsed.resume,
            Some(("/opt/codex".to_string(), UUID.to_string()))
        );
        let clear_binding = signed(&format!("pid=200:time={NOW}:clear=1"), &token(7));
        assert!(parse_payload(&clear_binding)
            .expect("clear")
            .resume
            .is_none());
        let mac = "0".repeat(64);
        let raw = |body: &str| format!("{body}:mac={mac}").into_bytes();
        let argv_prefix = format!("pid=200:time={NOW}:argv=");
        let invalid = [
            raw("pid=0200:time=1700000000:clear=1"),
            raw("pid=0:time=1700000000:clear=1"),
            raw("pid=200:time=0:clear=1"),
            raw("pid=200:time=1700000000:clear=1:extra=1"),
            raw("pid=200:time=1700000000:clear=1\n"),
            raw(&format!(
                "{argv_prefix}{},{},{}",
                enc("/opt/codex"),
                enc("exec"),
                enc(UUID)
            )),
            raw(&format!(
                "{argv_prefix}{},{},{},{}",
                enc("/opt/codex"),
                enc("resume"),
                enc(UUID),
                enc("--daemon")
            )),
            raw(&format!(
                "{argv_prefix}{},{},{}",
                enc("relative/codex"),
                enc("resume"),
                enc(UUID)
            )),
            raw(&format!(
                "{argv_prefix}{},{},{}",
                enc("/opt/codex"),
                enc("resume"),
                enc("123E4567-e89b-12d3-a456-426614174000")
            )),
            raw(&format!(
                "{argv_prefix}{},{},{}",
                enc("/opt/codex"),
                enc("resume"),
                enc("123e4567e89b12d3a456426614174000")
            )),
            raw(&format!(
                "{argv_prefix}{},{},{}:cwd={}",
                enc("/opt/codex"),
                enc("resume"),
                enc(UUID),
                enc("relative")
            )),
            raw(&format!(
                "{argv_prefix}{},{},{}:cwd=not-base64",
                enc("/opt/codex"),
                enc("resume"),
                enc(UUID)
            )),
            vec![b'a'; MAX_PAYLOAD + 1],
        ];
        for payload in invalid {
            assert!(parse_payload(&payload).is_none());
        }
        assert!(parse_payload(b"7577;pid=200").is_none());
        assert!(parse_payload(format!("{body}:mac={}", "A".repeat(64)).as_bytes()).is_none());
    }

    #[test]
    fn binding_accepts_foreground_codex_and_npm_child_only() {
        let shell = st('S', 100, 100, 34816, 200, 10);
        let report = st('S', 200, 100, 34816, 200, 20);
        let npm = "/n/@openai/codex-linux-x64/vendor/x86_64-unknown-linux-musl/codex/codex";
        assert!(report.report_ok(shell));
        assert!(binding_ok(Some("/usr/bin/codex"), b"/usr/bin/codex"));
        assert!(binding_ok(Some(npm), npm.as_bytes()));
        assert!(binding_ok(None, b"/usr/bin/codex"));
        assert!(!binding_ok(Some("/usr/bin/codex"), b"/opt/other/codex"));
        assert!(!binding_ok(Some("/usr/bin/codex"), b"/usr/bin/node"));
        for bad in [
            st('S', 201, 100, 34816, 200, 20),
            st('S', 200, 101, 34816, 200, 20),
            st('S', 200, 100, 34817, 200, 20),
            st('Z', 200, 100, 34816, 200, 20),
        ] {
            assert!(!bad.report_ok(shell));
        }
        for bad in [
            st('Z', 100, 100, 34816, 200, 10),
            st('S', 100, 0, 34816, 200, 10),
            st('S', 100, 100, 0, 200, 10),
            st('S', 100, 100, 34816, 0, 10),
        ] {
            assert!(!bad.shell_ok());
        }
        assert!(!same_shell(shell, st('S', 100, 100, 34816, 200, 11)));
    }

    #[test]
    fn freshness_mac_and_replay_checks() {
        let body = format!(
            "pid={CODEX}:time={NOW}:argv={},{},{}",
            enc("/usr/bin/codex"),
            enc("resume"),
            enc(UUID)
        );
        let payload = signed(&body, &token(7));
        let parsed = parse_payload(&payload).expect("valid");
        assert!(mac_matches(parsed.body, parsed.mac, &token(7)));
        assert!(!mac_matches(parsed.body, parsed.mac, &token(9)));
        assert!(!mac_matches(
            parsed.body,
            &parsed.mac.to_ascii_uppercase(),
            &token(7)
        ));
        assert!(is_fresh(NOW, NOW));
        assert!(is_fresh(NOW - 1, NOW));
        assert!(is_fresh(NOW + 1, NOW));
        assert!(is_fresh(NOW - MAX_AGE, NOW));
        assert!(!is_fresh(NOW - MAX_AGE - 1, NOW));
        assert!(is_fresh(NOW + MAX_FUTURE, NOW));
        assert!(!is_fresh(NOW + MAX_FUTURE + 1, NOW));
        let mut seen = HashMap::new();
        let key = (SHELL, [7; 32]);
        let other = (SHELL + 1, [7; 32]);
        assert!(record_last(&mut seen, key, NOW, NOW));
        assert!(record_last(&mut seen, key, NOW, NOW));
        assert!(record_last(&mut seen, key, NOW + 1, NOW));
        assert!(!record_last(&mut seen, key, NOW, NOW));
        assert!(record_last(&mut seen, other, NOW, NOW));
        let cleanup_now = NOW + KEEP_SEEN + 2;
        assert!(record_last(&mut seen, key, cleanup_now, cleanup_now));
        assert!(record_last(&mut seen, other, NOW - 1, NOW));
    }
}
