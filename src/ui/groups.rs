use super::{Catalog, Id, Score};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Row {
    Group {
        id: Id,
        count: usize,
        collapsed: bool,
    },
    Node {
        index: usize,
        standalone: bool,
    },
}

struct Group {
    id: Id,
    subscription: bool,
    size: usize,
    matches: Vec<usize>,
}

impl Group {
    fn standalone(&self) -> bool {
        !self.subscription && self.size == 1
    }
}

#[derive(Default)]
pub(super) struct NodeList {
    // Search and measurements operate on nodes, scrolling operates on rows.
    pub matches: Vec<usize>,
    pub rows: Vec<Row>,
    collapsed: HashSet<Id>,
    search_collapsed: HashSet<Id>,
}

impl NodeList {
    pub fn toggle(&mut self, id: Id, searching: bool) {
        let set = if searching {
            &mut self.search_collapsed
        } else {
            &mut self.collapsed
        };
        if !set.remove(&id) {
            set.insert(id);
        }
    }

    pub fn reset_search(&mut self) {
        self.search_collapsed.clear();
    }

    pub fn selected_row(&self, db: &Catalog) -> usize {
        let Some(selected) = db.current() else {
            return 0;
        };
        self.rows
            .iter()
            .position(|row| match *row {
                Row::Group { id, collapsed, .. } => collapsed && selected.group() == id,
                Row::Node { index, .. } => db.nodes[index].id == selected.id,
            })
            .unwrap_or(0)
    }

    pub fn rebuild(&mut self, db: &Catalog, query: &str, sort: usize, scores: &HashMap<Id, Score>) {
        let query = query.trim().to_lowercase();
        let mut positions = HashMap::new();
        let mut groups = Vec::new();
        // Keep first appearance order even if a group's entries are interleaved.
        for (i, entry) in db.nodes.iter().enumerate() {
            let id = entry.group();
            let pos = *positions.entry(id).or_insert_with(|| {
                groups.push(Group {
                    id,
                    subscription: entry.feed.is_some(),
                    size: 0,
                    matches: Vec::new(),
                });
                groups.len() - 1
            });
            groups[pos].size += 1;
            if !query.is_empty() {
                let node = entry.node();
                let feed = entry
                    .feed
                    .and_then(|id| db.feed(id))
                    .map(|s| s.name())
                    .unwrap_or_default();
                if !format!(
                    "{} {} {} {} {feed}",
                    node.name,
                    node.address,
                    node.protocol(),
                    crate::engine::Core::for_node(&node).name()
                )
                .to_lowercase()
                .contains(&query)
                {
                    continue;
                }
            }
            groups[pos].matches.push(i);
        }
        // Removing a subscription's last node must not remove its refresh action.
        for feed in &db.feeds {
            if !positions.contains_key(&feed.id)
                && (query.is_empty() || feed.name().to_lowercase().contains(&query))
            {
                groups.push(Group {
                    id: feed.id,
                    subscription: true,
                    size: 0,
                    matches: Vec::new(),
                });
            }
        }
        self.collapsed
            .retain(|id| positions.contains_key(id) || db.feed(*id).is_some());
        let folded = if query.is_empty() {
            &self.collapsed
        } else {
            &self.search_collapsed
        };
        let score = |i: &usize| scores.get(&db.nodes[*i].id).copied().unwrap_or_default();
        let sort_nodes = |nodes: &mut [usize]| match sort {
            1 => nodes.sort_by_cached_key(|&i| db.nodes[i].node().name.to_lowercase()),
            2 => nodes.sort_by_key(|i| score(i).latency.value().unwrap_or(u64::MAX)),
            3 => nodes.sort_by_key(|i| std::cmp::Reverse(score(i).speed.value())),
            _ => {}
        };
        self.rows.clear();
        self.matches.clear();
        // Adjacent standalone nodes share the existing sortable list, without a header.
        let mut groups = groups
            .into_iter()
            .filter(|group| group.size == 0 || !group.matches.is_empty())
            .peekable();
        while let Some(group) = groups.next() {
            let standalone = group.standalone();
            let id = group.id;
            let mut nodes = group.matches;
            if standalone {
                while let Some(more) = groups.next_if(Group::standalone) {
                    nodes.extend(more.matches);
                }
            }
            sort_nodes(&mut nodes);
            let collapsed = !standalone && folded.contains(&id);
            if !standalone {
                self.rows.push(Row::Group {
                    id,
                    count: nodes.len(),
                    collapsed,
                });
            }
            if !collapsed {
                self.rows
                    .extend(nodes.iter().map(|&index| Row::Node { index, standalone }));
            }
            self.matches.extend(nodes);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sorting_and_search_respect_group_boundaries_and_restore_folds() {
        let mut db = Catalog::default();
        let link = |name: &str| format!("trojan://pass@{name}.example:443#{name}");
        db.manual(vec![link("c"), link("b")]);
        db.replace_feed("https://feed.example/".into(), vec![link("a")])
            .unwrap();
        let mut list = NodeList::default();
        let scores = HashMap::new();
        let first = db.nodes[0].group();
        list.rebuild(&db, "", 1, &scores);
        assert_eq!(list.matches, [1, 0, 2]);
        assert_eq!(list.selected_row(&db), 2);
        list.toggle(first, false);
        list.rebuild(&db, "", 1, &scores);
        assert_eq!(list.rows.len(), 3);
        assert_eq!(list.selected_row(&db), 0);
        assert_eq!(list.matches, [1, 0, 2]);
        list.rebuild(&db, "C.example", 1, &scores);
        assert_eq!(list.matches, [0]);
        assert_eq!(
            list.rows[1],
            Row::Node {
                index: 0,
                standalone: false
            }
        );
        list.rebuild(&db, "", 0, &scores);
        assert_eq!(
            list.rows[0],
            Row::Group {
                id: first,
                count: 2,
                collapsed: true
            }
        );
        assert_eq!(
            list.rows[2],
            Row::Node {
                index: 2,
                standalone: false
            }
        );
    }

    #[test]
    fn subscription_header_survives_a_single_node_and_removal_of_the_last_node() {
        let mut db = Catalog::default();
        let url = "https://feed.example/a".to_string();
        db.replace_feed(url.clone(), vec!["first".into()]).unwrap();
        let id = db.feeds[0].id;
        let mut list = NodeList::default();
        let scores = HashMap::new();
        let header = |count| Row::Group {
            id,
            count,
            collapsed: false,
        };
        list.rebuild(&db, "", 0, &scores);
        assert_eq!(
            list.rows,
            [
                header(1),
                Row::Node {
                    index: 0,
                    standalone: false
                }
            ]
        );
        db.remove(db.nodes[0].id);
        list.rebuild(&db, "", 0, &scores);
        assert_eq!(list.rows, [header(0)]);
        assert!(list.matches.is_empty());
        db.replace_feed(url, vec!["new".into(), "second".into()])
            .unwrap();
        list.rebuild(&db, "", 0, &scores);
        assert_eq!(list.rows[0], header(2));
        db.remove(id);
        list.rebuild(&db, "", 0, &scores);
        assert!(list.rows.is_empty());
    }

    #[test]
    fn single_additions_and_groups_reduced_to_one_have_no_header() {
        let mut db = Catalog::default();
        db.manual(vec!["one".into()]);
        db.manual(vec!["one".into(), "two".into()]);
        db.manual(vec!["three".into(), "four".into()]);
        let mut list = NodeList::default();
        list.toggle(db.nodes[2].group(), false);
        list.rebuild(&db, "", 0, &HashMap::new());
        assert_eq!(list.rows.len(), 3);
        assert!(matches!(
            list.rows[2],
            Row::Group {
                count: 2,
                collapsed: true,
                ..
            }
        ));
        db.remove(db.nodes[2].id);
        list.rebuild(&db, "", 0, &HashMap::new());
        assert_eq!(list.rows.len(), 3);
        assert!(list.rows.iter().all(|row| matches!(
            row,
            Row::Node {
                standalone: true,
                ..
            }
        )));
    }
}
