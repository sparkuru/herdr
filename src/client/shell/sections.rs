//! Desktop-only organization. Never project a hidden flag into a server snapshot.
use super::*;
use crate::api::schema::{AgentStatus, PoolMember};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};

mod drag;
mod input;
mod layout;
mod motion;
mod movement;
pub(super) use movement::DropTarget;
mod pool;

pub(super) use layout::{agent_title, draw};

pub(super) const SPACES: usize = 0;
pub(super) const AGENTS: usize = 1;
pub(super) const BACKGROUND: usize = 2;

#[derive(Clone, Default, Debug, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Preferences {
    folded: [bool; 3],
    expanded_hidden: [bool; 2],
    background_split: Option<f32>,
    pub(super) hidden: BTreeMap<String, [BTreeSet<String>; 2]>,
}

fn key(endpoint: &ClientEndpointId) -> &str {
    match endpoint {
        ClientEndpointId::Local => "local",
        ClientEndpointId::Ssh(id) => id.as_str(),
    }
}

impl Preferences {
    pub(super) fn hidden(&self, endpoint: &ClientEndpointId, section: usize, id: &str) -> bool {
        self.hidden
            .get(key(endpoint))
            .is_some_and(|sets| sets[section].contains(id))
    }

    pub(super) fn set_hidden(
        &mut self,
        endpoint: &ClientEndpointId,
        section: usize,
        id: &str,
        hide: bool,
    ) {
        if hide {
            self.hidden.entry(key(endpoint).to_owned()).or_default()[section].insert(id.to_owned());
        } else if let Some(sets) = self.hidden.get_mut(key(endpoint)) {
            sets[section].remove(id);
            self.hidden
                .retain(|_, sets| sets.iter().any(|set| !set.is_empty()));
        }
    }

    pub(super) fn visible_agent(
        &self,
        endpoint: &ClientEndpointId,
        workspace: &str,
        pane: &str,
    ) -> bool {
        !self.hidden(endpoint, SPACES, workspace) && !self.hidden(endpoint, AGENTS, pane)
    }

    pub(super) fn visible_id(
        &self,
        endpoint: &ClientEndpointId,
        snapshot: &ClientShellSnapshot,
        pane: &str,
    ) -> bool {
        !self.hidden.contains_key(key(endpoint))
            || snapshot
                .agents
                .iter()
                .any(|a| a.pane_id == pane && self.visible_agent(endpoint, &a.workspace_id, pane))
    }
}

#[derive(Default)]
pub(super) struct Sections {
    pub(super) prefs: Preferences,
    pub(super) pool: Vec<PoolMember>,
    pub(super) refresh: bool,
    pool_failed: bool,
    pool_was_empty: bool,
    empty_open: bool,
    slides: [Option<motion::Slide>; 3],
    hidden_click: Option<(Item, std::time::Instant)>,
    scroll: [usize; 3],
    last_click: Option<(usize, std::time::Instant)>,
    pub(super) recent: VecDeque<(ClientEndpointId, String)>,
    pub(super) press: Option<Press>,
    pub(super) pane_press: Option<movement::PanePress>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Item {
    pub(super) endpoint: ClientEndpointId,
    pub(super) section: usize,
    pub(super) id: String,
    pub(super) hidden: bool,
    boot: String,
    generation: Option<u64>,
}

pub(super) struct Press {
    pub(super) item: Item,
    start: (u16, u16),
    pub(super) bounds: Rect,
    dragged: bool,
    movement: Option<DropTarget>,
    pub(super) over: Option<Rect>,
}

#[derive(Default)]
pub(super) struct Hits {
    sort_label: &'static str,
    background_anchor: Rect,
    totals: [usize; 3],
    title_bounds: [Rect; 3],
    title_labels: [Cow<'static, str>; 3],
    pub(super) headings: [Rect; 3],
    pub(super) background_dividers: [Rect; 2],
    pub(super) hidden: [Rect; 2],
    pub(super) lists: [Rect; 3],
    pub(super) rows: Vec<(Rect, Item)>,
    max_scroll: [usize; 3],
    pub(super) refresh: Rect,
    drawers: [Rect; 3],
}
