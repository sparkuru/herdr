//! Client-side view of the local port manager. IPC and filesystem work stay off
//! the input and render paths; the sidebar only paints the last received snapshot.
mod form;
#[cfg(test)]
mod tests;
mod view;

pub(super) use view::{render_sidebar, Rendered};

use super::*;
use crate::ports_manager::{Action, Rule, Spec};
use crossterm::event::{KeyCode, MouseButton, MouseEvent, MouseEventKind};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};

const IDENTITY_ENV: &str = "HERDR_PORTS_SSH_IDENTITY";
const REFRESH_INTERVAL: Duration = Duration::from_secs(1);
const DOUBLE_CLICK: Duration = Duration::from_millis(450);

pub(super) fn render(
    buffer: &mut Buffer,
    ports: &Ports,
    palette: &Palette,
    sidebar: Rect,
) -> Option<Rendered> {
    view::render(buffer, ports, palette, sidebar)
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum SidebarHit {
    Add,
    Menu,
    Close,
    Group(String),
    GroupAdd(String),
    GroupMenu(String),
    Rule(u64, u64),
    RuleMenu(u64, u64),
    LoadError,
}

#[derive(Clone, Default)]
pub(super) struct Hits {
    pub(super) area: Rect,
    form_screen: Rect,
    fields: [Rect; 4],
    start: Rect,
    close: Rect,
    dismiss: Rect,
    field_rows: [Rect; 4],
    form_ready: bool,
    form_serial: Option<u64>,
    form_snapshot: Option<FormSnapshot>,
    entries: Vec<(Rect, SidebarHit)>,
    choices: Vec<(Rect, usize)>,
    menu_first: usize,
    confirm_review: Option<(u64, usize)>,
    advanced: Rect,
    host_picker: Rect,
    host_choices: Vec<(Rect, String)>,
}

#[derive(Clone, PartialEq, Eq)]
struct FormSnapshot {
    target: String,
    remote: String,
    local: String,
    identity: String,
    focus: usize,
    advanced: bool,
    host_picker: bool,
    host_choice: usize,
    message: Option<String>,
    error_field: Option<usize>,
}

#[derive(Clone)]
enum FormMode {
    Add,
    Edit(Rule),
    Start(Rule, bool),
    BatchIdentity(Rule),
}

#[derive(Clone)]
enum MenuTarget {
    All,
    Group(String),
    Rule(u64, u64),
}

#[derive(Clone)]
enum Popup {
    Form(FormMode),
    Menu {
        target: MenuTarget,
        selected: usize,
        first: usize,
        anchor: (u16, u16),
        items: Vec<MenuAction>,
        scope: Vec<(u64, u64, bool)>,
        failed: bool,
    },
    Confirm {
        title: String,
        actions: Vec<Action>,
        selected: usize,
        scroll: usize,
        token: u64,
    },
    Details {
        title: String,
        text: String,
        scroll: usize,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MenuAction {
    Add,
    StartAll,
    StopAll,
    Edit,
    Details,
    CopyAddress,
    CopyUrl,
    OpenUrl,
    Start,
    Restart,
    Stop,
    Keep,
    Remove,
}

impl MenuAction {
    fn group(self) -> u8 {
        match self {
            Self::Add | Self::Edit => 0,
            Self::Details | Self::CopyAddress | Self::CopyUrl | Self::OpenUrl => 1,
            Self::StartAll | Self::StopAll | Self::Start | Self::Restart | Self::Stop => 2,
            Self::Keep => 3,
            Self::Remove => 4,
        }
    }

    fn label(self, failed: bool) -> &'static str {
        match self {
            Self::Add => "New forward",
            Self::StartAll => "Start stopped forwards",
            Self::StopAll => "Stop listening forwards…",
            Self::Edit => "Edit…",
            Self::Details => "Error details…",
            Self::CopyAddress => "Copy address",
            Self::CopyUrl => "Copy HTTP URL",
            Self::OpenUrl => "Open HTTP URL",
            Self::Start if failed => "Retry",
            Self::Start => "Start",
            Self::Restart => "Restart…",
            Self::Stop => "Stop…",
            Self::Keep => "Keep after CLI exits",
            Self::Remove => "Delete…",
        }
    }
}

struct Batch {
    remaining: VecDeque<Rule>,
    actions: Vec<Action>,
}

enum Job {
    Refresh,
    Apply(Vec<Action>),
}

struct Reply {
    rules: Option<Vec<Rule>>,
    error: Option<String>,
    action: bool,
}

struct Pending {
    receiver: Receiver<Reply>,
    action: bool,
    affected: Vec<u64>,
}

#[derive(Default)]
pub(super) struct Ports {
    pub(super) open: bool,
    pub(super) focused: bool,
    rules: Vec<Rule>,
    profiles: HashMap<ClientEndpointId, String>,
    direct_target: Option<String>,
    direct_identity: Option<PathBuf>,
    direct_context_known: bool,
    default_target: String,
    target: TextEditor,
    remote: TextEditor,
    local: TextEditor,
    identity: TextEditor,
    focus: usize,
    advanced: bool,
    host_picker: bool,
    host_choice: usize,
    form_message: Option<String>,
    form_error_field: Option<usize>,
    form_serial: u64,
    return_form: Option<FormMode>,
    submitted_form: Option<(u64, FormMode)>,
    form_completed: bool,
    popup: Option<Popup>,
    confirm_serial: u64,
    batch: Option<Batch>,
    selected: Option<u64>,
    selected_group: Option<String>,
    collapsed: HashSet<String>,
    scroll: usize,
    message: Option<String>,
    load_error: Option<String>,
    uncertain: bool,
    pending: Option<Pending>,
    next_poll: Option<Instant>,
    capture_release: Option<MouseButton>,
    pointer: Option<(u16, u16)>,
    last_click: Option<(u64, u64, Instant)>,
    // UI tests exercise commands with injected snapshots and never touch the
    // actual manager, its socket, its state files, or a real listener.
    #[cfg(test)]
    jobs: Vec<Job>,
    // None captures requests. A test may inject a side-effect-free runner;
    // the normal worker path remains compiled in test builds.
    #[cfg(test)]
    test_runner: Option<fn(Job) -> Reply>,
}

impl Ports {
    fn form_snapshot(&self) -> FormSnapshot {
        FormSnapshot {
            target: self.target.as_str().to_owned(),
            remote: self.remote.as_str().to_owned(),
            local: self.local.as_str().to_owned(),
            identity: self.identity.as_str().to_owned(),
            focus: self.focus,
            advanced: self.advanced,
            host_picker: self.host_picker,
            host_choice: self.host_choice,
            message: self.form_message.clone(),
            error_field: self.form_error_field,
        }
    }

    pub(super) fn form_active(&self) -> bool {
        matches!(self.popup, Some(Popup::Form(_)))
    }

    pub(super) fn clear_pointer(&mut self) -> bool {
        self.pointer.take().is_some()
    }

    fn form_submitting(&self) -> bool {
        self.submitted_form
            .as_ref()
            .is_some_and(|(serial, _)| *serial == self.form_serial)
    }

    pub(super) fn from_process() -> Self {
        let direct_target = std::env::var(crate::remote::REMOTE_PREFERENCES_ENV_VAR)
            .ok()
            .and_then(|s| serde_json::from_str::<(String, String)>(&s).ok())
            .map(|(target, _)| target);
        let identity = direct_target
            .as_ref()
            .and_then(|_| std::env::var_os(IDENTITY_ENV));
        let direct_context_known = identity.is_some();
        let direct_identity = identity
            .filter(|value| !value.is_empty())
            .map(PathBuf::from);
        Self {
            direct_target,
            direct_identity,
            direct_context_known,
            ..Self::default()
        }
    }

    pub(super) fn set_profiles(&mut self, profiles: &[SavedSshEndpoint]) {
        self.profiles = profiles
            .iter()
            .map(|profile| {
                (
                    ClientEndpointId::Ssh(profile.id.clone()),
                    profile.target.clone(),
                )
            })
            .collect();
    }

    fn update_default_target(&mut self, endpoint: &ClientEndpointId) {
        self.default_target = self
            .profiles
            .get(endpoint)
            .or_else(|| {
                endpoint
                    .is_local()
                    .then_some(self.direct_target.as_ref())
                    .flatten()
            })
            .cloned()
            .unwrap_or_default();
    }

    fn identity_for(&self, target: &str) -> Option<PathBuf> {
        (self.direct_target.as_deref() == Some(target))
            .then(|| self.direct_identity.clone())
            .flatten()
    }

    fn identity_required(&self, rule: &Rule) -> bool {
        rule.needs_identity
    }

    fn rule(&self, id: u64, revision: u64) -> Option<&Rule> {
        self.rules
            .iter()
            .find(|rule| rule.id == id && rule.revision == revision)
    }

    fn selected_rule(&self) -> Option<&Rule> {
        self.selected
            .and_then(|id| self.rules.iter().find(|rule| rule.id == id))
    }

    fn max_scroll(&self, height: u16) -> usize {
        let mut groups = HashMap::<&str, usize>::new();
        for rule in &self.rules {
            *groups.entry(&rule.target).or_default() += 1;
        }
        let lines: usize = groups
            .into_iter()
            .map(|(group, count)| {
                1 + if self.collapsed.contains(group) {
                    0
                } else {
                    count
                }
            })
            .sum();
        let footer = if height >= 6 {
            2
        } else {
            u16::from(height >= 3)
        };
        lines.saturating_sub(usize::from(height.saturating_sub(1 + footer)))
    }

    fn begin_form(&mut self, mode: FormMode, target: Option<&str>) {
        let (host, remote, local, focus) = match &mode {
            FormMode::Add => (
                target.unwrap_or(&self.default_target).to_owned(),
                String::new(),
                String::new(),
                usize::from(!target.unwrap_or(&self.default_target).trim().is_empty()),
            ),
            FormMode::Edit(rule) => (
                rule.target.clone(),
                rule.remote.to_string(),
                rule.local.to_string(),
                1,
            ),
            FormMode::Start(rule, _) | FormMode::BatchIdentity(rule) => (
                rule.target.clone(),
                rule.remote.to_string(),
                rule.local.to_string(),
                3,
            ),
        };
        self.target = TextEditor::new(&host, false);
        self.remote = TextEditor::new(&remote, false);
        self.local = TextEditor::new(&local, false);
        self.identity.clear();
        self.focus = focus;
        self.advanced = focus == 3;
        self.host_picker = false;
        self.host_choice = 0;
        self.form_serial = self.form_serial.wrapping_add(1);
        self.form_completed = false;
        self.return_form = None;
        self.form_message = None;
        self.form_error_field = None;
        self.message = None;
        self.popup = Some(Popup::Form(mode));
    }

    fn host_candidates(&self) -> Vec<String> {
        let mut hosts = Vec::new();
        for host in std::iter::once(&self.default_target)
            .chain(self.direct_target.iter())
            .chain(self.rules.iter().map(|rule| &rule.target))
        {
            if !host.is_empty() && !hosts.contains(host) {
                hosts.push(host.clone());
            }
        }
        let mut saved: Vec<_> = self.profiles.values().collect();
        saved.sort_unstable();
        for host in saved {
            if !host.is_empty() && !hosts.contains(host) {
                hosts.push(host.clone());
            }
        }
        hosts
    }

    fn choose_host(&mut self, host: &str) {
        if self.target.as_str() != host {
            self.target = TextEditor::new(host, false);
            if !self.identity.is_empty() {
                self.identity.clear();
                self.form_field_error(0, "SSH identity cleared for the changed target.");
            } else {
                self.form_message = None;
                self.form_error_field = None;
            }
        }
        self.host_picker = false;
        self.focus = 1;
    }

    fn form_error(&mut self, message: impl Into<String>) {
        self.form_message = Some(message.into());
        self.form_error_field = None;
    }

    fn form_field_error(&mut self, field: usize, message: impl Into<String>) {
        self.form_message = Some(message.into());
        self.form_error_field = Some(field);
        self.focus = field;
    }

    fn begin_menu(&mut self, target: MenuTarget, anchor: (u16, u16)) {
        let items = self.menu_items(&target);
        let scope = self.menu_scope(&target);
        let failed = match &target {
            MenuTarget::Rule(id, revision) => self
                .rule(*id, *revision)
                .is_some_and(|rule| rule.error.is_some()),
            _ => false,
        };
        self.popup = Some(Popup::Menu {
            target,
            selected: 0,
            first: 0,
            anchor,
            items,
            scope,
            failed,
        });
        self.message = None;
    }

    fn menu_scope(&self, target: &MenuTarget) -> Vec<(u64, u64, bool)> {
        let mut scope: Vec<_> = self
            .rules
            .iter()
            .filter(|rule| match target {
                MenuTarget::All => true,
                MenuTarget::Group(group) => rule.target == *group,
                MenuTarget::Rule(id, revision) => rule.id == *id && rule.revision == *revision,
            })
            .map(|rule| (rule.id, rule.revision, rule.listening))
            .collect();
        scope.sort_unstable();
        scope
    }

    fn move_menu_selection(&mut self, delta: isize, visible: usize) {
        if let Some(Popup::Menu {
            selected,
            first,
            items,
            ..
        }) = self.popup.as_mut()
        {
            *selected = selected
                .saturating_add_signed(delta)
                .min(items.len().saturating_sub(1));
            let lines = view::menu_lines(items);
            let row = lines
                .iter()
                .position(|line| line.is_some_and(|(index, _)| index == *selected))
                .unwrap_or(0);
            let visible = visible.max(1);
            *first = (*first).min(lines.len().saturating_sub(visible));
            if row < *first {
                *first = row;
            } else if row >= first.saturating_add(visible) {
                *first = row + 1 - visible;
            }
        }
    }

    fn scroll_menu(&mut self, down: bool, visible_first: usize, visible: usize) {
        if let Some(Popup::Menu {
            selected,
            first,
            items,
            ..
        }) = self.popup.as_mut()
        {
            let lines = view::menu_lines(items);
            if visible == 0 || lines.len() <= visible {
                return;
            }
            let current = lines
                .iter()
                .position(|line| line.is_some_and(|(index, _)| index == *selected))
                .unwrap_or(0);
            let old_first = visible_first.min(lines.len() - visible);
            let next = if down {
                old_first.saturating_add(3).min(lines.len() - visible)
            } else {
                old_first.saturating_sub(3)
            };
            let offset = current
                .saturating_sub(old_first)
                .min(visible.saturating_sub(1));
            let desired = next + offset;
            if let Some((_, index)) = lines
                .iter()
                .enumerate()
                .skip(next)
                .take(visible)
                .filter_map(|(row, line)| line.map(|(index, _)| (row, index)))
                .min_by_key(|(row, _)| (row.abs_diff(desired), *row))
            {
                *selected = index;
                *first = next;
            }
        }
    }

    fn begin_confirmation(&mut self, title: String, actions: Vec<Action>) {
        self.message = None;
        self.confirm_serial = self.confirm_serial.wrapping_add(1);
        self.popup = Some(Popup::Confirm {
            title,
            actions,
            selected: 0,
            scroll: 0,
            token: self.confirm_serial,
        });
    }

    fn menu_items(&self, target: &MenuTarget) -> Vec<MenuAction> {
        match target {
            MenuTarget::All | MenuTarget::Group(_) => {
                let mut items = vec![MenuAction::Add];
                let rules = self.rules.iter().filter(|rule| match target {
                    MenuTarget::Group(group) => rule.target == *group,
                    _ => true,
                });
                if rules.clone().any(|rule| !rule.listening) {
                    items.push(MenuAction::StartAll);
                }
                if rules.clone().any(|rule| rule.listening) {
                    items.push(MenuAction::StopAll);
                }
                items
            }
            MenuTarget::Rule(id, revision) => {
                let Some(rule) = self.rule(*id, *revision) else {
                    return Vec::new();
                };
                let mut items = Vec::new();
                if !rule.temporary {
                    items.push(MenuAction::Edit);
                }
                if rule.error.is_some() {
                    items.push(MenuAction::Details);
                }
                items.extend([
                    MenuAction::CopyAddress,
                    MenuAction::CopyUrl,
                    MenuAction::OpenUrl,
                ]);
                if rule.listening {
                    items.extend([MenuAction::Restart, MenuAction::Stop]);
                } else {
                    items.push(MenuAction::Start);
                }
                if rule.temporary {
                    items.push(MenuAction::Keep);
                }
                items.push(MenuAction::Remove);
                items
            }
        }
    }

    fn port(text: &str) -> Option<u16> {
        (!text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()))
            .then(|| text.parse::<u16>().ok().filter(|port| *port != 0))
            .flatten()
    }

    fn entered_identity(&self) -> Option<PathBuf> {
        (!self.identity.is_empty()).then(|| PathBuf::from(self.identity.as_str()))
    }

    fn form_spec(&mut self, new_rule: bool) -> Option<Spec> {
        let target = self.target.as_str().trim().to_owned();
        if target.is_empty() || !form::safe_target(&target) {
            self.form_field_error(0, "Enter a valid SSH host alias.");
            return None;
        }
        if new_rule
            && self.direct_target.as_deref() == Some(target.as_str())
            && !self.direct_context_known
            && self.identity.is_empty()
        {
            self.form_field_error(
                3,
                "Direct SSH identity context is unavailable; enter an identity file.",
            );
            self.advanced = true;
            return None;
        }
        let Some(remote) = Self::port(self.remote.as_str()) else {
            self.form_field_error(1, "Remote port must be 1–65535.");
            return None;
        };
        let local = if self.local.is_empty() {
            Some(remote)
        } else {
            Self::port(self.local.as_str())
        };
        let Some(local) = local else {
            self.form_field_error(2, "Local port must be 1–65535.");
            return None;
        };
        let identity = self.entered_identity().or_else(|| {
            if new_rule {
                self.identity_for(&target)
            } else {
                None
            }
        });
        Some(Spec {
            identity,
            target,
            local,
            remote,
        })
    }

    pub(super) fn insert(&mut self, text: &str) -> bool {
        if !self.form_active() || self.form_submitting() {
            return false;
        }
        self.host_picker = false;
        let editor = match self.focus {
            0 => &mut self.target,
            1 => &mut self.remote,
            2 => &mut self.local,
            3 => &mut self.identity,
            _ => return false,
        };
        let changed = editor.insert(text);
        if changed && self.focus == 0 && !self.identity.is_empty() {
            self.identity.clear();
            self.form_field_error(0, "SSH identity cleared for the changed target.");
        } else if changed {
            self.form_message = None;
            self.form_error_field = None;
        }
        changed
    }

    fn request(&mut self, job: Job) -> bool {
        if self.uncertain && matches!(&job, Job::Apply(_)) {
            self.request_error("The previous result is unknown; wait for a fresh Ports snapshot.");
            return false;
        }
        if self.pending.is_some() {
            self.request_error("Ports is busy; try again when the current request finishes.");
            return false;
        }
        #[cfg(test)]
        if self.test_runner.is_none() {
            self.jobs.push(job);
            return true;
        }
        let action = matches!(&job, Job::Apply(_));
        let affected = match &job {
            Job::Apply(actions) => actions
                .iter()
                .filter_map(|action| match action {
                    Action::Add(_) => None,
                    Action::Edit(id, _, _)
                    | Action::Start(id, _, _)
                    | Action::Restart(id, _, _)
                    | Action::Stop(id, _)
                    | Action::Remove(id, _)
                    | Action::Keep(id, _) => Some(*id),
                })
                .collect(),
            Job::Refresh => Vec::new(),
        };
        let (sender, receiver) = std::sync::mpsc::sync_channel(1);
        #[cfg(test)]
        let runner = self.test_runner.unwrap_or(run_job);
        #[cfg(not(test))]
        let runner = run_job;
        match std::thread::Builder::new()
            .name("herdr-ports".into())
            .spawn(move || {
                let _ = sender.send(runner(job));
            }) {
            Ok(_) => {
                self.pending = Some(Pending {
                    receiver,
                    action,
                    affected,
                });
                if action {
                    if matches!(self.popup, Some(Popup::Form(_))) {
                        self.form_message = Some("Updating forward…".into());
                    } else {
                        self.message = Some("Updating forwards…".into());
                    }
                }
                true
            }
            Err(_) => {
                self.request_error("Ports worker failed to start.");
                false
            }
        }
    }

    fn request_error(&mut self, message: &str) {
        if matches!(self.popup, Some(Popup::Form(_))) {
            self.form_error(message);
        } else {
            self.message = Some(message.into());
        }
    }

    fn refresh(&mut self) {
        if self.pending.is_none() {
            self.next_poll = Some(Instant::now() + REFRESH_INTERVAL);
            self.request(Job::Refresh);
        }
    }

    fn accept_reply(&mut self, reply: Reply) -> bool {
        let mut changed = false;
        if !reply.action {
            let previous = self.load_error.clone();
            self.load_error = reply.error.clone();
            changed |= previous != self.load_error;
        } else if reply.error.is_none() && reply.rules.is_some() {
            changed |= self.load_error.take().is_some();
        }
        let submitted = reply.action.then(|| self.submitted_form.take()).flatten();
        let mut handled_form_error = false;
        if let Some((serial, mode)) = submitted {
            if serial == self.form_serial {
                if let Some(error) = &reply.error {
                    self.form_error(error.clone());
                    self.popup = Some(Popup::Form(mode));
                    self.return_form = None;
                    handled_form_error = true;
                } else {
                    self.form_completed = true;
                }
                changed = true;
            }
        }
        if reply.action && reply.error.is_some() && reply.rules.is_none() {
            self.uncertain = true;
        }
        if let Some(rules) = reply.rules {
            let recovered = self.uncertain;
            self.uncertain = false;
            changed |= recovered || !same_rules(&self.rules, &rules);
            self.rules = rules;
            if recovered && !reply.action && reply.error.is_none() {
                self.message = Some("State refreshed; review it before another action.".into());
            }
            if self
                .selected
                .is_some_and(|id| !self.rules.iter().any(|rule| rule.id == id))
            {
                self.selected = None;
                changed = true;
            }
            if self
                .selected_group
                .as_ref()
                .is_some_and(|group| !self.rules.iter().any(|rule| &rule.target == group))
            {
                self.selected_group = None;
                changed = true;
            }
        }
        if let Some(error) = reply.error {
            if reply.action && !handled_form_error {
                self.message = Some(error);
            }
            changed = true;
        } else if reply.action {
            self.message = None;
            changed = true;
        }
        changed
    }

    pub(super) fn poll(&mut self, now: Instant) -> bool {
        let mut changed = false;
        if let Some(pending) = self.pending.as_ref() {
            match pending.receiver.try_recv() {
                Ok(reply) => {
                    self.pending = None;
                    changed |= self.accept_reply(reply);
                    self.next_poll = Some(now + REFRESH_INTERVAL);
                }
                Err(TryRecvError::Disconnected) => {
                    let action = pending.action;
                    self.pending = None;
                    self.uncertain |= action;
                    let error = if action {
                        "Ports worker stopped; the result is unknown. Refresh before retrying."
                    } else {
                        "Ports worker stopped; refresh to retry."
                    };
                    if action {
                        if let Some((serial, mode)) = self.submitted_form.take() {
                            if serial == self.form_serial {
                                self.popup = Some(Popup::Form(mode));
                                self.return_form = None;
                                self.form_error(error);
                            }
                        } else {
                            self.message = Some(error.into());
                        }
                    } else {
                        self.load_error = Some(error.into());
                    }
                    self.next_poll = Some(now + REFRESH_INTERVAL);
                    changed = true;
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        if self.open && self.pending.is_none() && self.next_poll.is_none_or(|next| now >= next) {
            self.next_poll = Some(now + REFRESH_INTERVAL);
            self.request(Job::Refresh);
        }
        changed && self.open
    }
}

fn same_rules(a: &[Rule], b: &[Rule]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|(a, b)| {
            a.id == b.id
                && a.revision == b.revision
                && a.target == b.target
                && a.local == b.local
                && a.remote == b.remote
                && a.temporary == b.temporary
                && a.needs_identity == b.needs_identity
                && a.listening == b.listening
                && a.connections == b.connections
                && a.error == b.error
        })
}

fn resolve_identity(path: &mut Option<PathBuf>) -> std::io::Result<()> {
    if let Some(identity) = path.as_mut() {
        if identity.is_relative() {
            *identity = std::env::current_dir()?.join(&*identity);
        }
    }
    Ok(())
}

fn run_job(job: Job) -> Reply {
    use std::io::ErrorKind;
    let action = matches!(&job, Job::Apply(_));
    let total = match &job {
        Job::Apply(actions) => actions.len(),
        Job::Refresh => 0,
    };
    let mut completed = 0usize;
    let result = match job {
        Job::Refresh => crate::ports_manager::list(),
        Job::Apply(actions) => {
            let mut latest = None;
            let mut failure = None;
            for mut action in actions {
                let identity = match &mut action {
                    Action::Add(spec) | Action::Edit(_, _, spec) => Some(&mut spec.identity),
                    Action::Start(_, _, identity) | Action::Restart(_, _, identity) => {
                        Some(identity)
                    }
                    _ => None,
                };
                if let Some(identity) = identity {
                    if let Err(error) = resolve_identity(identity) {
                        failure = Some(error);
                        break;
                    }
                }
                match crate::ports_manager::apply(action) {
                    Ok(rules) => {
                        completed += 1;
                        latest = Some(rules);
                    }
                    Err(error) => {
                        failure = Some(error);
                        break;
                    }
                }
            }
            match failure {
                Some(error) => Err(error),
                None => match latest {
                    Some(rules) => Ok(rules),
                    None => crate::ports_manager::list(),
                },
            }
        }
    };
    match result {
        Ok(rules) => Reply {
            rules: Some(rules),
            error: None,
            action,
        },
        Err(error) => {
            let detail = match error.kind() {
                ErrorKind::AddrInUse => "Local port is already in use.",
                ErrorKind::PermissionDenied if !action => {
                    "Could not read Ports state: permission denied. Check the local runtime and saved rules permissions."
                }
                ErrorKind::PermissionDenied => "Permission denied by the Ports manager.",
                ErrorKind::NotFound if !action => "Ports state or manager was not found.",
                ErrorKind::NotFound => "Manager, rule, or identity file was not found.",
                ErrorKind::TimedOut | ErrorKind::WouldBlock => {
                    "Request timed out; its result may be unknown."
                }
                ErrorKind::Unsupported => "Ports is unavailable on this platform.",
                ErrorKind::InvalidInput | ErrorKind::InvalidData if !action => {
                    "Ports state or manager response is invalid or unsupported."
                }
                ErrorKind::InvalidInput | ErrorKind::InvalidData => {
                    "Ports manager rejected invalid or stale data."
                }
                _ => {
                    "Ports manager rejected the request or disconnected; its result may be unknown."
                }
            };
            let detail = if total > 1 {
                format!(
                    "{detail} {completed}/{total} operations confirmed; refresh before retrying."
                )
            } else {
                detail.to_owned()
            };
            Reply {
                // A failed mutation is never replayed. Obtain a fresh view when possible.
                rules: if action {
                    crate::ports_manager::list().ok()
                } else {
                    None
                },
                error: Some(detail),
                action,
            }
        }
    }
}

impl ClientShellState {
    pub(super) fn poll_ports(&mut self, now: Instant) -> bool {
        let changed = self.ports.poll(now);
        if self.ports.form_completed {
            self.ports.form_completed = false;
            self.close_ports_popup();
        }
        changed
    }

    pub(super) fn open_ports(&mut self, outcome: &mut ClientShellInput) {
        if matches!(self.overlay, Some(ClientShellOverlay::Ports)) {
            self.close_ports_popup();
        }
        self.ports.update_default_target(&self.active_endpoint_id);
        self.toggle_ports_sidebar(outcome);
        if self.ports.open {
            self.ports.next_poll = None;
            self.ports.refresh();
        } else {
            self.ports.pointer = None;
        }
        outcome.repaint = true;
    }

    fn show_ports_popup(&mut self) {
        self.overlay = Some(ClientShellOverlay::Ports);
    }

    fn close_ports_popup(&mut self) {
        self.ports.form_serial = self.ports.form_serial.wrapping_add(1);
        self.ports.return_form = None;
        self.ports.host_picker = false;
        self.ports.popup = None;
        self.ports.batch = None;
        if matches!(self.overlay, Some(ClientShellOverlay::Ports)) {
            self.overlay = None;
        }
    }

    fn ports_cancel_popup(&mut self) {
        if let Some(mode) = self.ports.return_form.take() {
            self.ports.popup = Some(Popup::Form(mode));
            self.ports.form_message = None;
        } else {
            self.close_ports_popup();
        }
    }

    fn ports_form(&mut self, mode: FormMode, target: Option<&str>) {
        let temporary = matches!(&mode, FormMode::Edit(rule)
            if rule.temporary || self.ports.rule(rule.id, rule.revision).is_some_and(|current| current.temporary));
        if temporary {
            self.ports.message = Some("Keep this CLI forward before editing it.".into());
            return;
        }
        self.ports.update_default_target(&self.active_endpoint_id);
        self.ports.begin_form(mode, target);
        self.hits.ports = Hits::default();
        self.show_ports_popup();
    }

    fn ports_menu(&mut self, target: MenuTarget) {
        let anchor = self
            .hits
            .ports_sidebar
            .entries
            .iter()
            .find_map(|(rect, hit)| {
                let matches_target = match (&target, hit) {
                    (MenuTarget::All, SidebarHit::Menu) => true,
                    (MenuTarget::Group(group), SidebarHit::Group(name)) => group == name,
                    (MenuTarget::Rule(id, revision), SidebarHit::Rule(row_id, row_revision)) => {
                        id == row_id && revision == row_revision
                    }
                    _ => false,
                };
                matches_target.then_some((rect.x, rect.y))
            })
            .unwrap_or((
                self.hits.ports_sidebar.area.x,
                self.hits.ports_sidebar.area.y,
            ));
        self.ports_menu_at(target, anchor);
    }

    fn ports_menu_at(&mut self, target: MenuTarget, anchor: (u16, u16)) {
        self.ports.begin_menu(target, anchor);
        self.hits.ports = Hits::default();
        self.show_ports_popup();
    }

    fn move_ports_menu_selection(&mut self, delta: isize) {
        let visible = usize::from(self.hits.ports.area.height.saturating_sub(2));
        self.ports.move_menu_selection(delta, visible);
    }

    fn ports_load_details(&mut self) {
        if let Some(error) = self.ports.load_error.clone() {
            self.ports.popup = Some(Popup::Details {
                title: "Ports could not be loaded".into(),
                text: error,
                scroll: 0,
            });
            self.hits.ports = Hits::default();
            self.show_ports_popup();
        }
    }

    pub(super) fn ports_text(&mut self, text: &str) -> bool {
        self.ports.insert(text)
    }

    fn ports_try_submit_form(&mut self, mode: FormMode, mouse: bool) {
        let hits = &self.hits.ports;
        let geometry_current = self
            .dock_layout_size
            .or(self.last_composed_size)
            .is_none_or(|(cols, rows)| {
                hits.form_screen.width == cols && hits.form_screen.height == rows
            });
        if hits.form_serial != Some(self.ports.form_serial)
            || !geometry_current
            || (mouse && hits.form_snapshot.as_ref() != Some(&self.ports.form_snapshot()))
        {
            self.ports
                .form_error("Review the full forward before submitting.");
            return;
        }
        if !form::reviewable(&self.ports, hits.area) {
            // Validation has no side effects and can still explain a missing
            // field when the terminal is too short to show the whole route.
            match &mode {
                FormMode::Add | FormMode::Edit(_) => {
                    if self
                        .ports
                        .form_spec(matches!(&mode, FormMode::Add))
                        .is_none()
                    {
                        return;
                    }
                }
                FormMode::Start(rule, _)
                    if rule.needs_identity && self.ports.identity.is_empty() =>
                {
                    self.ports_submit_form(mode);
                    return;
                }
                FormMode::BatchIdentity(_) if self.ports.identity.is_empty() => {
                    self.ports_submit_form(mode);
                    return;
                }
                _ => {}
            }
            self.ports.form_error("Resize to review the full forward.");
            return;
        }
        self.ports.host_picker = false;
        self.ports_submit_form(mode);
    }

    fn ports_submit_form(&mut self, mode: FormMode) {
        if self.ports.submitted_form.is_some() {
            self.ports.form_error("Updating forward…");
            return;
        }
        match mode {
            FormMode::Add => {
                if let Some(spec) = self.ports.form_spec(true) {
                    if self.ports.request(Job::Apply(vec![Action::Add(spec)])) {
                        self.ports.submitted_form = Some((self.ports.form_serial, FormMode::Add));
                    }
                }
            }
            FormMode::Edit(rule) => {
                let Some(current) = self.ports.rule(rule.id, rule.revision) else {
                    self.ports
                        .form_error("Rule changed; close and reopen Edit.");
                    return;
                };
                if rule.temporary || current.temporary {
                    self.ports
                        .form_error("Keep this CLI forward before editing it.");
                    return;
                }
                let Some(spec) = self.ports.form_spec(false) else {
                    return;
                };
                let description = format!(
                    "Edit {}:{} to {}:{}? Existing connections may be interrupted.",
                    rule.target, rule.local, spec.target, spec.local
                );
                let action = Action::Edit(rule.id, rule.revision, spec);
                if rule.listening {
                    self.ports.return_form = Some(FormMode::Edit(rule));
                    self.ports.begin_confirmation(description, vec![action]);
                } else if self.ports.request(Job::Apply(vec![action])) {
                    self.ports.submitted_form =
                        Some((self.ports.form_serial, FormMode::Edit(rule)));
                }
            }
            FormMode::Start(rule, restart) => {
                if self.ports.rule(rule.id, rule.revision).is_none() {
                    self.ports
                        .form_error("Rule changed; close and reopen the action.");
                    return;
                }
                let identity = self.ports.entered_identity();
                if self.ports.identity_required(&rule) && identity.is_none() {
                    self.ports
                        .form_field_error(3, "Enter required identity file.");
                    return;
                }
                let action = if restart {
                    Action::Restart(rule.id, rule.revision, identity)
                } else {
                    Action::Start(rule.id, rule.revision, identity)
                };
                self.ports.return_form = Some(FormMode::Start(rule.clone(), restart));
                if restart {
                    self.ports.begin_confirmation(
                        format!(
                            "Restart {}:{}? Active connections will close.",
                            rule.target, rule.local
                        ),
                        vec![action],
                    );
                } else {
                    self.ports.begin_confirmation(
                        format!(
                            "Start {}:{} with the specified identity?",
                            rule.target, rule.local
                        ),
                        vec![action],
                    );
                }
            }
            FormMode::BatchIdentity(rule) => {
                if self.ports.rule(rule.id, rule.revision).is_none() {
                    self.ports
                        .form_error("Rule changed; cancel and start the group again.");
                    return;
                }
                let Some(identity) = self.ports.entered_identity() else {
                    self.ports
                        .form_field_error(3, "Enter required identity file.");
                    return;
                };
                if let Some(batch) = self.ports.batch.as_mut() {
                    batch
                        .actions
                        .push(Action::Start(rule.id, rule.revision, Some(identity)));
                }
                self.ports_advance_batch();
            }
        }
    }

    fn ports_advance_batch(&mut self) {
        loop {
            let next = self
                .ports
                .batch
                .as_mut()
                .and_then(|batch| batch.remaining.pop_front());
            let Some(rule) = next else {
                let actions = self
                    .ports
                    .batch
                    .take()
                    .map_or_else(Vec::new, |batch| batch.actions);
                if actions.is_empty() {
                    self.ports.message = Some("No stopped forwards to start.".into());
                    self.close_ports_popup();
                } else {
                    let mut targets: Vec<&str> = actions
                        .iter()
                        .filter_map(|action| match action {
                            Action::Start(id, revision, _) => self
                                .ports
                                .rule(*id, *revision)
                                .map(|rule| rule.target.as_str()),
                            _ => None,
                        })
                        .collect();
                    targets.sort_unstable();
                    targets.dedup();
                    let description = format!(
                        "Start {} forwards for {}?",
                        actions.len(),
                        targets.join(", ")
                    );
                    self.ports.begin_confirmation(description, actions);
                    self.show_ports_popup();
                }
                return;
            };
            if self.ports.identity_required(&rule) {
                self.ports_form(FormMode::BatchIdentity(rule), None);
                return;
            }
            if let Some(batch) = self.ports.batch.as_mut() {
                batch
                    .actions
                    .push(Action::Start(rule.id, rule.revision, None));
            }
        }
    }

    fn ports_activate_menu(
        &mut self,
        target: MenuTarget,
        action: MenuAction,
        outcome: &mut ClientShellInput,
    ) {
        match action {
            MenuAction::Add => {
                let group = match &target {
                    MenuTarget::Group(group) => Some(group.as_str()),
                    _ => None,
                };
                self.ports_form(FormMode::Add, group);
            }
            MenuAction::StartAll | MenuAction::StopAll => {
                let rules: Vec<Rule> = self
                    .ports
                    .rules
                    .iter()
                    .filter(|rule| {
                        let in_group = match &target {
                            MenuTarget::Group(group) => rule.target == *group,
                            _ => true,
                        };
                        in_group
                            && if action == MenuAction::StartAll {
                                !rule.listening
                            } else {
                                rule.listening
                            }
                    })
                    .cloned()
                    .collect();
                if action == MenuAction::StartAll {
                    self.ports.batch = Some(Batch {
                        remaining: rules.into(),
                        actions: Vec::new(),
                    });
                    self.ports_advance_batch();
                } else {
                    let scope = match &target {
                        MenuTarget::Group(group) => group.as_str(),
                        _ => "all SSH targets",
                    };
                    let description = format!(
                        "Stop {} listening forwards for {}? Active connections will close.",
                        rules.len(),
                        scope
                    );
                    let actions = rules
                        .into_iter()
                        .map(|rule| Action::Stop(rule.id, rule.revision))
                        .collect();
                    self.ports.begin_confirmation(description, actions);
                }
            }
            _ => {
                let MenuTarget::Rule(id, revision) = target else {
                    return;
                };
                let Some(rule) = self.ports.rule(id, revision).cloned() else {
                    self.ports.message = Some("Rule changed; reopen its menu.".into());
                    return;
                };
                match action {
                    MenuAction::Edit if rule.temporary => {
                        self.ports.message =
                            Some("Keep this CLI forward before editing it.".into());
                    }
                    MenuAction::Edit => self.ports_form(FormMode::Edit(rule), None),
                    MenuAction::Details => {
                        let Some(error) = rule.error else {
                            return;
                        };
                        self.ports.popup = Some(Popup::Details {
                            title: "Forward error".into(),
                            text: format!("{}:{}\n\n{}", rule.target, rule.local, error),
                            scroll: 0,
                        });
                        self.hits.ports = Hits::default();
                        self.show_ports_popup();
                    }
                    MenuAction::CopyAddress | MenuAction::CopyUrl | MenuAction::OpenUrl => {
                        let address = format!("127.0.0.1:{}", rule.local);
                        match action {
                            MenuAction::CopyAddress => outcome
                                .actions
                                .push(ClientShellAction::ClipboardWrite(address.into_bytes())),
                            MenuAction::CopyUrl => {
                                outcome.actions.push(ClientShellAction::ClipboardWrite(
                                    format!("http://{address}").into_bytes(),
                                ))
                            }
                            MenuAction::OpenUrl => {
                                outcome
                                    .actions
                                    .push(ClientShellAction::OpenSafeWebUrl(format!(
                                        "http://{address}"
                                    )))
                            }
                            _ => {}
                        }
                        self.close_ports_popup();
                    }
                    MenuAction::Start | MenuAction::Restart => {
                        let restart = action == MenuAction::Restart;
                        if self.ports.identity_required(&rule) {
                            self.ports_form(FormMode::Start(rule, restart), None);
                        } else {
                            let request = if restart {
                                Action::Restart(id, revision, None)
                            } else {
                                Action::Start(id, revision, None)
                            };
                            if restart {
                                self.ports.begin_confirmation(
                                    format!(
                                        "Restart {}:{}? Active connections will close.",
                                        rule.target, rule.local
                                    ),
                                    vec![request],
                                );
                            } else if self.ports.request(Job::Apply(vec![request])) {
                                self.close_ports_popup();
                            }
                        }
                    }
                    MenuAction::Stop => self.ports.begin_confirmation(
                        format!(
                            "Stop {}:{}? Active connections will close.",
                            rule.target, rule.local
                        ),
                        vec![Action::Stop(id, revision)],
                    ),
                    MenuAction::Remove => self.ports.begin_confirmation(
                        format!("Delete {}:{} and its saved rule?", rule.target, rule.local),
                        vec![Action::Remove(id, revision)],
                    ),
                    MenuAction::Keep
                        if self
                            .ports
                            .request(Job::Apply(vec![Action::Keep(id, revision)])) =>
                    {
                        self.close_ports_popup();
                    }
                    _ => {}
                }
            }
        }
        outcome.repaint = true;
    }

    fn ports_activate_choice(&mut self, choice: usize, outcome: &mut ClientShellInput) {
        match self.ports.popup.clone() {
            Some(Popup::Menu {
                target,
                items,
                scope,
                ..
            }) => {
                if let Some(action) = items.get(choice).copied() {
                    if !self
                        .hits
                        .ports
                        .choices
                        .iter()
                        .any(|(_, visible)| *visible == choice)
                    {
                        return;
                    }
                    let group_exists = !matches!(&target, MenuTarget::Group(_))
                        || !self.ports.menu_scope(&target).is_empty();
                    let same_batch = !matches!(action, MenuAction::StartAll | MenuAction::StopAll)
                        || self.ports.menu_scope(&target) == scope;
                    if group_exists
                        && same_batch
                        && self.ports.menu_items(&target).contains(&action)
                    {
                        self.ports_activate_menu(target, action, outcome);
                    } else {
                        self.ports.message = Some("Forwards changed; reopen the menu.".into());
                        self.close_ports_popup();
                        outcome.repaint = true;
                    }
                }
            }
            Some(Popup::Confirm {
                title,
                actions,
                selected,
                scroll,
                token,
            }) => {
                if choice == 1 {
                    if self.ports.form_submitting() {
                        return;
                    }
                    if self.hits.ports.confirm_review == Some((token, scroll)) {
                        if self.ports.request(Job::Apply(actions)) {
                            if let Some(mode) = self.ports.return_form.take() {
                                self.ports.submitted_form = Some((self.ports.form_serial, mode));
                            } else {
                                self.close_ports_popup();
                            }
                        }
                    } else {
                        self.ports.message =
                            Some("Scroll to review the full target before confirming.".into());
                    }
                } else if choice == 2 {
                    let step = usize::from(self.hits.ports.area.height.saturating_sub(4)).max(1);
                    self.ports.popup = Some(Popup::Confirm {
                        title,
                        actions,
                        selected,
                        scroll: scroll.saturating_add(step),
                        token,
                    });
                } else {
                    self.ports_cancel_popup();
                }
            }
            _ => {}
        }
    }

    pub(super) fn ports_key(
        &mut self,
        key: &crate::input::TerminalKey,
        outcome: &mut ClientShellInput,
    ) {
        if key.kind == crossterm::event::KeyEventKind::Release {
            return;
        }
        if !matches!(self.overlay, Some(ClientShellOverlay::Ports)) {
            match key.code {
                KeyCode::Esc => self.ports.focused = false,
                KeyCode::Char('n') | KeyCode::Char('+') => {
                    let group = self.ports.selected_group.clone();
                    self.ports_form(FormMode::Add, group.as_deref());
                }
                KeyCode::Up | KeyCode::Down => {
                    let mut ordered: Vec<(Option<String>, Option<u64>)> = Vec::new();
                    let mut groups = BTreeMap::<&str, Vec<u64>>::new();
                    for rule in &self.ports.rules {
                        groups.entry(&rule.target).or_default().push(rule.id);
                    }
                    for (group, ids) in groups {
                        ordered.push((Some(group.to_owned()), None));
                        if !self.ports.collapsed.contains(group) {
                            for id in ids {
                                ordered.push((None, Some(id)));
                            }
                        }
                    }
                    if !ordered.is_empty() {
                        let index = ordered.iter().position(|(group, id)| {
                            (id.is_some() && *id == self.ports.selected)
                                || (group.is_some() && group == &self.ports.selected_group)
                        });
                        let next = match (key.code, index) {
                            (KeyCode::Up, Some(index)) => index.saturating_sub(1),
                            (KeyCode::Down, Some(index)) => (index + 1).min(ordered.len() - 1),
                            (KeyCode::Up, None) => ordered.len() - 1,
                            _ => 0,
                        };
                        let (group, id) = &ordered[next];
                        self.ports.selected_group = group.clone();
                        self.ports.selected = *id;
                        let row = next;
                        let height = self.hits.ports_sidebar.area.height;
                        let footer = if height >= 6 {
                            2
                        } else {
                            u16::from(height >= 3)
                        };
                        let visible = usize::from(height.saturating_sub(1 + footer)).max(1);
                        if row < self.ports.scroll {
                            self.ports.scroll = row;
                        } else if row >= self.ports.scroll.saturating_add(visible) {
                            self.ports.scroll = row + 1 - visible;
                        }
                    }
                }
                KeyCode::Enter => {
                    if let Some(group) = self.ports.selected_group.clone() {
                        self.ports_menu(MenuTarget::Group(group));
                    } else if let Some(rule) = self.ports.selected_rule() {
                        self.ports_menu(MenuTarget::Rule(rule.id, rule.revision));
                    } else if self.ports.rules.is_empty() && self.ports.load_error.is_some() {
                        self.ports_load_details();
                    } else if self.ports.rules.is_empty() {
                        self.ports_form(FormMode::Add, None);
                    } else {
                        self.ports_menu(MenuTarget::All);
                    }
                }
                KeyCode::Left => {
                    if let Some(group) = self.ports.selected_group.clone() {
                        self.ports.collapsed.insert(group);
                    }
                }
                KeyCode::Right => {
                    if let Some(group) = self.ports.selected_group.clone() {
                        self.ports.collapsed.remove(&group);
                    }
                }
                KeyCode::Char('m') => {
                    if let Some(group) = self.ports.selected_group.clone() {
                        self.ports_menu(MenuTarget::Group(group));
                    } else if let Some(rule) = self.ports.selected_rule() {
                        self.ports_menu(MenuTarget::Rule(rule.id, rule.revision));
                    } else {
                        self.ports_menu(MenuTarget::All);
                    }
                }
                _ => {}
            }
            outcome.repaint = true;
            return;
        }
        if self.ports.form_active() && self.ports.form_submitting() {
            if key.code == KeyCode::Esc {
                self.close_ports_popup();
                outcome.repaint = true;
            }
            return;
        }
        match self.ports.popup.clone() {
            Some(Popup::Form(mode)) => match key.code {
                KeyCode::Esc if self.ports.host_picker => self.ports.host_picker = false,
                KeyCode::Esc => self.ports_cancel_popup(),
                KeyCode::Up | KeyCode::Down if self.ports.host_picker => {
                    let count = self.ports.host_candidates().len();
                    if count > 0 {
                        self.ports.host_choice = if key.code == KeyCode::Down {
                            (self.ports.host_choice + 1).min(count - 1)
                        } else {
                            self.ports.host_choice.saturating_sub(1)
                        };
                    }
                }
                KeyCode::Enter if self.ports.host_picker => {
                    if let Some(host) = self
                        .ports
                        .host_candidates()
                        .get(self.ports.host_choice)
                        .cloned()
                    {
                        self.ports.choose_host(&host);
                    } else {
                        self.ports.host_picker = false;
                    }
                }
                KeyCode::F(4) | KeyCode::Down if self.ports.focus == 0 => {
                    self.ports.host_picker = true;
                    self.ports.host_choice = 0;
                }
                KeyCode::Tab | KeyCode::Down | KeyCode::BackTab | KeyCode::Up => {
                    self.ports.host_picker = false;
                    let identity_only =
                        matches!(mode, FormMode::Start(_, _) | FormMode::BatchIdentity(_));
                    let order: &[usize] = if identity_only {
                        &[3, 6, 4]
                    } else if self.ports.advanced {
                        &[0, 1, 2, 5, 3, 6, 4]
                    } else {
                        &[0, 1, 2, 5, 6, 4]
                    };
                    let index = order
                        .iter()
                        .position(|item| *item == self.ports.focus)
                        .unwrap_or(0);
                    let next = if matches!(key.code, KeyCode::BackTab | KeyCode::Up) {
                        (index + order.len() - 1) % order.len()
                    } else {
                        (index + 1) % order.len()
                    };
                    self.ports.focus = order[next];
                }
                KeyCode::Enter if self.ports.focus == 4 => self.close_ports_popup(),
                KeyCode::Enter if self.ports.focus == 5 => {
                    self.ports.advanced = !self.ports.advanced;
                }
                KeyCode::Enter => self.ports_try_submit_form(mode, false),
                _ => {
                    let editor = match self.ports.focus {
                        0 => Some(&mut self.ports.target),
                        1 => Some(&mut self.ports.remote),
                        2 => Some(&mut self.ports.local),
                        3 => Some(&mut self.ports.identity),
                        _ => None,
                    };
                    if let Some(editor) = editor {
                        match editor.handle_key(key) {
                            Some(true)
                                if self.ports.focus == 0 && !self.ports.identity.is_empty() =>
                            {
                                self.ports.identity.clear();
                                self.ports.form_field_error(
                                    0,
                                    "SSH identity cleared for the changed target.",
                                );
                            }
                            Some(_) => {
                                self.ports.form_message = None;
                                self.ports.form_error_field = None;
                            }
                            None => {}
                        }
                    }
                }
            },
            Some(Popup::Menu { selected, .. }) => match key.code {
                KeyCode::Esc => self.ports_cancel_popup(),
                KeyCode::Up | KeyCode::BackTab => self.move_ports_menu_selection(-1),
                KeyCode::Down | KeyCode::Tab => self.move_ports_menu_selection(1),
                KeyCode::PageUp | KeyCode::PageDown => {
                    let page = self.hits.ports.area.height.saturating_sub(3).max(1) as isize;
                    self.move_ports_menu_selection(if key.code == KeyCode::PageUp {
                        -page
                    } else {
                        page
                    });
                }
                KeyCode::Home => self.move_ports_menu_selection(isize::MIN),
                KeyCode::End => self.move_ports_menu_selection(isize::MAX),
                KeyCode::Enter => self.ports_activate_choice(selected, outcome),
                _ => {}
            },
            Some(Popup::Confirm {
                title,
                actions,
                selected,
                scroll,
                token,
            }) => match key.code {
                KeyCode::Esc => self.ports_cancel_popup(),
                KeyCode::Left | KeyCode::Right | KeyCode::Tab | KeyCode::BackTab => {
                    self.ports.popup = Some(Popup::Confirm {
                        title,
                        actions,
                        selected: 1 - selected,
                        scroll,
                        token,
                    });
                }
                KeyCode::Down | KeyCode::PageDown => {
                    let step = if key.code == KeyCode::PageDown {
                        usize::from(self.hits.ports.area.height.saturating_sub(4)).max(1)
                    } else {
                        1
                    };
                    self.ports.popup = Some(Popup::Confirm {
                        title,
                        actions,
                        selected,
                        scroll: scroll.saturating_add(step),
                        token,
                    });
                }
                KeyCode::Up | KeyCode::PageUp => {
                    let step = if key.code == KeyCode::PageUp {
                        usize::from(self.hits.ports.area.height.saturating_sub(4)).max(1)
                    } else {
                        1
                    };
                    self.ports.popup = Some(Popup::Confirm {
                        title,
                        actions,
                        selected,
                        scroll: scroll.saturating_sub(step),
                        token,
                    });
                }
                KeyCode::Enter => self.ports_activate_choice(selected, outcome),
                _ => {}
            },
            Some(Popup::Details {
                title,
                text,
                scroll,
            }) => match key.code {
                KeyCode::Esc | KeyCode::Enter => self.close_ports_popup(),
                KeyCode::Down | KeyCode::PageDown => {
                    let step = if key.code == KeyCode::PageDown {
                        usize::from(self.hits.ports.area.height.saturating_sub(4)).max(1)
                    } else {
                        1
                    };
                    self.ports.popup = Some(Popup::Details {
                        title,
                        text,
                        scroll: scroll.saturating_add(step),
                    });
                }
                KeyCode::Up | KeyCode::PageUp => {
                    let step = if key.code == KeyCode::PageUp {
                        usize::from(self.hits.ports.area.height.saturating_sub(4)).max(1)
                    } else {
                        1
                    };
                    self.ports.popup = Some(Popup::Details {
                        title,
                        text,
                        scroll: scroll.saturating_sub(step),
                    });
                }
                _ => {}
            },
            None => self.close_ports_popup(),
        }
        outcome.repaint = true;
    }

    pub(super) fn ports_mouse(&mut self, mouse: MouseEvent, outcome: &mut ClientShellInput) {
        let point = (mouse.column, mouse.row);
        if contains(self.hits.ports.area, point)
            && matches!(
                mouse.kind,
                MouseEventKind::ScrollDown | MouseEventKind::ScrollUp
            )
        {
            match self.ports.popup.clone() {
                Some(Popup::Confirm {
                    title,
                    actions,
                    selected,
                    scroll,
                    token,
                }) => {
                    let scroll = if mouse.kind == MouseEventKind::ScrollDown {
                        scroll.saturating_add(3)
                    } else {
                        scroll.saturating_sub(3)
                    };
                    self.ports.popup = Some(Popup::Confirm {
                        title,
                        actions,
                        selected,
                        scroll,
                        token,
                    });
                    outcome.repaint = true;
                }
                Some(Popup::Menu { .. }) => {
                    let visible = usize::from(self.hits.ports.area.height.saturating_sub(2));
                    self.ports.scroll_menu(
                        mouse.kind == MouseEventKind::ScrollDown,
                        self.hits.ports.menu_first,
                        visible,
                    );
                    outcome.repaint = true;
                }
                Some(Popup::Details {
                    title,
                    text,
                    scroll,
                }) => {
                    let scroll = if mouse.kind == MouseEventKind::ScrollDown {
                        scroll.saturating_add(3)
                    } else {
                        scroll.saturating_sub(3)
                    };
                    self.ports.popup = Some(Popup::Details {
                        title,
                        text,
                        scroll,
                    });
                    outcome.repaint = true;
                }
                _ => {}
            }
            return;
        }
        if mouse.kind == MouseEventKind::Moved {
            let pointer = contains(self.hits.ports.area, point).then_some(point);
            if pointer != self.ports.pointer {
                self.ports.pointer = pointer;
                outcome.repaint = true;
            }
            let Some(index) = self
                .hits
                .ports
                .choices
                .iter()
                .find_map(|(rect, index)| contains(*rect, point).then_some(*index))
            else {
                return;
            };
            let Some(Popup::Menu {
                selected, first, ..
            }) = self.ports.popup.as_mut()
            else {
                return;
            };
            if *selected != index || *first != self.hits.ports.menu_first {
                *selected = index;
                *first = self.hits.ports.menu_first;
                outcome.repaint = true;
            }
            return;
        }
        let MouseEventKind::Down(button) = mouse.kind else {
            return;
        };
        if button != MouseButton::Left && contains(self.hits.ports.area, point) {
            return;
        }
        self.ports.capture_release = Some(button);
        if !contains(self.hits.ports.area, point) {
            self.ports_cancel_popup();
        } else if self.ports.form_active()
            && self.ports.form_submitting()
            && !contains(self.hits.ports.close, point)
            && !contains(self.hits.ports.dismiss, point)
        {
            return;
        } else if let Some(host) = self
            .hits
            .ports
            .host_choices
            .iter()
            .find_map(|(rect, host)| contains(*rect, point).then_some(host.clone()))
        {
            self.ports.choose_host(&host);
        } else if contains(self.hits.ports.host_picker, point) {
            self.ports.host_picker = !self.ports.host_picker;
            self.ports.host_choice = 0;
            self.ports.focus = 0;
        } else if contains(self.hits.ports.advanced, point) {
            self.ports.host_picker = false;
            self.ports.advanced = !self.ports.advanced;
            self.ports.focus = 5;
        } else if let Some(index) = self
            .hits
            .ports
            .field_rows
            .iter()
            .position(|rect| contains(*rect, point))
        {
            self.ports.host_picker = false;
            self.ports.focus = index;
            let rect = self.hits.ports.fields[index];
            let editor = match index {
                0 => &mut self.ports.target,
                1 => &mut self.ports.remote,
                2 => &mut self.ports.local,
                _ => &mut self.ports.identity,
            };
            editor.place_cursor(rect.width, point.0.saturating_sub(rect.x));
        } else if contains(self.hits.ports.start, point) {
            if let Some(Popup::Form(mode)) = self.ports.popup.clone() {
                self.ports_try_submit_form(mode, true);
            }
        } else if contains(self.hits.ports.close, point) || contains(self.hits.ports.dismiss, point)
        {
            self.ports_cancel_popup();
        } else if let Some((_, index)) = self
            .hits
            .ports
            .choices
            .iter()
            .find(|(rect, _)| contains(*rect, point))
        {
            self.ports_activate_choice(*index, outcome);
        }
        outcome.repaint = true;
    }

    pub(super) fn ports_sidebar_mouse(
        &mut self,
        mouse: MouseEvent,
        outcome: &mut ClientShellInput,
    ) {
        let point = (mouse.column, mouse.row);
        let hits = self.hits.ports_sidebar.clone();
        if mouse.kind == MouseEventKind::Moved {
            let before = self
                .ports
                .pointer
                .and_then(|p| hits.entries.iter().find(|(r, _)| contains(*r, p)));
            let pointer = contains(hits.area, point).then_some(point);
            let after = pointer.and_then(|p| hits.entries.iter().find(|(r, _)| contains(*r, p)));
            self.ports.pointer = pointer;
            outcome.repaint |= before != after;
            return;
        }
        if !contains(hits.area, point) {
            return;
        }
        match mouse.kind {
            MouseEventKind::ScrollUp => {
                self.ports.scroll = self
                    .ports
                    .scroll
                    .min(self.ports.max_scroll(hits.area.height))
                    .saturating_sub(3);
                outcome.repaint = true;
            }
            MouseEventKind::ScrollDown => {
                self.ports.scroll = self
                    .ports
                    .scroll
                    .saturating_add(3)
                    .min(self.ports.max_scroll(hits.area.height));
                outcome.repaint = true;
            }
            MouseEventKind::Down(button @ (MouseButton::Left | MouseButton::Right)) => {
                self.ports.focused = true;
                self.ports.capture_release = Some(button);
                let hit = hits
                    .entries
                    .iter()
                    .find(|(rect, _)| contains(*rect, point))
                    .map(|(_, hit)| hit.clone());
                if button == MouseButton::Right {
                    match hit {
                        Some(SidebarHit::Group(group))
                        | Some(SidebarHit::GroupMenu(group))
                        | Some(SidebarHit::GroupAdd(group)) => {
                            self.ports.selected = None;
                            self.ports.selected_group = Some(group.clone());
                            self.ports_menu_at(MenuTarget::Group(group), point);
                        }
                        Some(SidebarHit::Rule(id, revision))
                        | Some(SidebarHit::RuleMenu(id, revision)) => {
                            self.ports_rule_click(id, revision, true, Some(point), outcome);
                        }
                        _ => self.ports_menu_at(MenuTarget::All, point),
                    }
                    outcome.repaint = true;
                    return;
                }
                match hit {
                    Some(SidebarHit::Add) => self.ports_form(FormMode::Add, None),
                    Some(SidebarHit::Menu) => self.ports_menu_at(MenuTarget::All, point),
                    Some(SidebarHit::Close) => self.open_ports(outcome),
                    Some(SidebarHit::Group(group)) => {
                        self.ports.selected = None;
                        self.ports.selected_group = Some(group.clone());
                        if !self.ports.collapsed.remove(&group) {
                            self.ports.collapsed.insert(group);
                        }
                    }
                    Some(SidebarHit::GroupMenu(group)) => {
                        self.ports.selected = None;
                        self.ports.selected_group = Some(group.clone());
                        self.ports_menu_at(MenuTarget::Group(group), point);
                    }
                    Some(SidebarHit::GroupAdd(group)) => {
                        self.ports.selected = None;
                        self.ports.selected_group = Some(group.clone());
                        self.ports_form(FormMode::Add, Some(&group));
                    }
                    Some(SidebarHit::Rule(id, revision)) => {
                        self.ports_rule_click(id, revision, false, None, outcome)
                    }
                    Some(SidebarHit::RuleMenu(id, revision)) => {
                        self.ports_rule_click(id, revision, true, Some(point), outcome)
                    }
                    Some(SidebarHit::LoadError) => {
                        self.ports_load_details();
                    }
                    None => {}
                }
                outcome.repaint = true;
            }
            _ => {}
        }
    }

    fn ports_rule_click(
        &mut self,
        id: u64,
        revision: u64,
        menu: bool,
        anchor: Option<(u16, u16)>,
        outcome: &mut ClientShellInput,
    ) {
        let Some(rule) = self.ports.rule(id, revision).cloned() else {
            self.ports.message = Some("Rule changed; select it again after refresh.".into());
            return;
        };
        self.ports.selected = Some(id);
        self.ports.selected_group = None;
        self.ports.message = None;
        if menu {
            self.ports.last_click = None;
            let target = MenuTarget::Rule(rule.id, rule.revision);
            if let Some(anchor) = anchor {
                self.ports_menu_at(target, anchor);
            } else {
                self.ports_menu(target);
            }
        } else {
            let now = Instant::now();
            let double = self
                .ports
                .last_click
                .is_some_and(|(old, old_revision, when)| {
                    old == id
                        && old_revision == revision
                        && now.saturating_duration_since(when) <= DOUBLE_CLICK
                });
            self.ports.last_click = if double {
                None
            } else {
                Some((id, revision, now))
            };
            if double {
                outcome
                    .actions
                    .push(ClientShellAction::OpenSafeWebUrl(format!(
                        "http://127.0.0.1:{}",
                        rule.local
                    )));
            }
        }
    }

    pub(super) fn ports_mouse_release(&mut self, mouse: MouseEvent) -> bool {
        if let Some(captured) = self.ports.capture_release {
            match mouse.kind {
                MouseEventKind::Up(button) if button == captured => {
                    self.ports.capture_release = None;
                    return true;
                }
                MouseEventKind::Drag(button) if button == captured => return true,
                _ => {}
            }
        }
        false
    }
}
