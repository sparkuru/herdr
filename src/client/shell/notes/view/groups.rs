use super::ScopeKind;

pub(super) type TabGroup = usize;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TabId {
    Note(ScopeKind),
    File(u64),
}

#[derive(Debug)]
pub(super) struct Groups {
    // File indexes are resolved at the view boundary; membership keeps their stable IDs.
    tabs: Vec<Vec<TabId>>,
    pub(super) selected: Vec<TabId>,
}

impl Default for Groups {
    fn default() -> Self {
        Self {
            selected: vec![TabId::Note(ScopeKind::default())],
            tabs: vec![vec![
                TabId::Note(ScopeKind::Global),
                TabId::Note(ScopeKind::Workspace),
                TabId::Note(ScopeKind::Tab),
            ]],
        }
    }
}

impl Groups {
    pub(super) fn members(&self, group: usize) -> &[TabId] {
        self.tabs.get(group).map_or(&[], Vec::as_slice)
    }

    pub(super) fn group_of(&self, id: TabId) -> Option<usize> {
        self.tabs.iter().position(|members| members.contains(&id))
    }

    #[cfg(test)]
    pub(super) fn contains(&self, group: usize, id: TabId) -> bool {
        self.members(group).contains(&id)
    }

    pub(super) fn is_empty(&self, group: usize) -> bool {
        self.members(group).is_empty()
    }

    pub(super) fn add(&mut self, group: usize, id: TabId) -> bool {
        if group >= self.tabs.len() {
            return false;
        }
        if self.tabs[group].contains(&id) {
            return false;
        }
        self.remove(id);
        self.tabs[group].push(id);
        if matches!(id, TabId::Note(_)) {
            Self::order_notes(&mut self.tabs[group]);
        }
        true
    }

    fn order_notes(members: &mut [TabId]) {
        // Refill only note slots so file positions and file order stay unchanged.
        let order = [ScopeKind::Global, ScopeKind::Workspace, ScopeKind::Tab];
        let present = order.map(|kind| members.contains(&TabId::Note(kind)));
        let mut notes = order
            .into_iter()
            .zip(present)
            .filter_map(|(kind, present)| present.then_some(kind));
        for member in members {
            if let TabId::Note(kind) = member {
                if let Some(next) = notes.next() {
                    *kind = next;
                }
            }
        }
    }

    fn remove(&mut self, id: TabId) {
        for members in &mut self.tabs {
            members.retain(|member| *member != id);
        }
    }

    pub(super) fn retain_files(&mut self, mut keep: impl FnMut(u64) -> bool) {
        for members in &mut self.tabs {
            members.retain(|member| match member {
                TabId::Note(_) => true,
                TabId::File(id) => keep(*id),
            });
        }
    }

    pub(super) fn merge_into(&mut self, source: usize, target: usize) {
        if source == target || source >= self.tabs.len() || target >= self.tabs.len() {
            return;
        }
        let moved = std::mem::take(&mut self.tabs[source]);
        for id in moved {
            if !self.tabs[target].contains(&id) {
                self.tabs[target].push(id);
            }
        }
        Self::order_notes(&mut self.tabs[target]);
    }

    pub(super) fn append(&mut self, id: TabId) {
        self.remove(id);
        self.tabs.push(vec![id]);
        self.selected.push(id);
    }

    pub(super) fn prune(&mut self, group: usize) {
        self.tabs.remove(group);
        self.selected.remove(group);
    }

    pub(super) fn repair_selection(&mut self, group: usize) {
        if !self.tabs[group].contains(&self.selected[group]) {
            self.selected[group] = self.tabs[group][0];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moving_a_tab_assigns_it_to_exactly_one_group() {
        let mut groups = Groups::default();
        let tab = TabId::Note(ScopeKind::Workspace);
        groups.append(tab);
        assert!(!groups.contains(0, tab));
        assert!(groups.contains(1, tab));
        assert_eq!(groups.group_of(tab), Some(1));
    }

    #[test]
    fn file_membership_uses_stable_ids_across_index_changes() {
        let mut groups = Groups::default();
        let first = TabId::File(41);
        let second = TabId::File(42);
        groups.add(0, first);
        groups.append(second);
        groups.retain_files(|id| id == 42);
        assert_eq!(groups.group_of(first), None);
        assert_eq!(groups.group_of(second), Some(1));
    }

    #[test]
    fn moving_notes_into_a_group_keeps_canonical_order_for_every_arrival_order() {
        let global = TabId::Note(ScopeKind::Global);
        let workspace = TabId::Note(ScopeKind::Workspace);
        let tab = TabId::Note(ScopeKind::Tab);
        for order in [
            [global, workspace, tab],
            [global, tab, workspace],
            [workspace, global, tab],
            [workspace, tab, global],
            [tab, global, workspace],
            [tab, workspace, global],
        ] {
            let mut groups = Groups {
                tabs: vec![vec![order[0]], vec![order[1]], vec![order[2]]],
                selected: order.to_vec(),
            };
            assert!(groups.add(0, order[1]));
            let expected: Vec<_> = [global, workspace, tab]
                .into_iter()
                .filter(|id| *id == order[0] || *id == order[1])
                .collect();
            assert_eq!(groups.members(0), expected.as_slice());
            assert!(groups.add(0, order[2]));
            assert_eq!(groups.members(0), &[global, workspace, tab]);
            assert_eq!(groups.selected[0], order[0]);
        }
    }

    #[test]
    fn moving_a_note_around_files_keeps_file_slots_and_cannot_reorder_its_own_group() {
        let global = TabId::Note(ScopeKind::Global);
        let tab = TabId::Note(ScopeKind::Tab);
        let first = TabId::File(11);
        let second = TabId::File(12);
        let mut groups = Groups {
            tabs: vec![vec![tab, first, second], vec![global]],
            selected: vec![first, global],
        };
        assert!(groups.add(0, global));
        assert_eq!(groups.members(0), &[global, first, second, tab]);
        assert_eq!(groups.selected[0], first);
        assert!(!groups.add(0, global));
        assert_eq!(groups.members(0), &[global, first, second, tab]);
    }

    #[test]
    fn merging_either_group_preserves_file_positions_and_selected_tab() {
        let global = TabId::Note(ScopeKind::Global);
        let workspace = TabId::Note(ScopeKind::Workspace);
        let tab = TabId::Note(ScopeKind::Tab);
        let first = TabId::File(11);
        let second = TabId::File(12);
        for (source, target, expected, selected) in [
            (1, 0, vec![global, first, workspace, tab, second], first),
            (0, 1, vec![global, second, workspace, first, tab], workspace),
        ] {
            let mut groups = Groups {
                tabs: vec![vec![global, first, tab], vec![workspace, second]],
                selected: vec![first, workspace],
            };
            groups.merge_into(source, target);
            assert_eq!(groups.members(target), expected.as_slice());
            assert_eq!(groups.selected[target], selected);
            assert!(groups.is_empty(source));
        }
    }

    #[test]
    fn closing_a_group_merges_its_tabs_without_replacing_the_survivor_order() {
        let mut groups = Groups::default();
        groups.append(TabId::Note(ScopeKind::Tab));
        groups.add(1, TabId::File(9));
        groups.merge_into(1, 0);
        assert_eq!(
            groups.members(0),
            &[
                TabId::Note(ScopeKind::Global),
                TabId::Note(ScopeKind::Workspace),
                TabId::Note(ScopeKind::Tab),
                TabId::File(9),
            ]
        );
        assert!(groups.is_empty(1));
    }
}
