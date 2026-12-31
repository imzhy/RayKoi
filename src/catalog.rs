//! A feed owns its nodes. Refresh never discards nodes from another source.
use crate::{i18n::LanguageChoice, node, subscription};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    time::{SystemTime, UNIX_EPOCH},
};

pub type Id = u64;
pub const PERIOD: u64 = 6 * 3600;

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[derive(Serialize, Deserialize, Clone)]
pub struct Entry {
    pub id: Id,
    pub feed: Option<Id>,
    pub link: String,
}
impl Entry {
    pub fn node(&self) -> node::Node {
        // All disk and network inputs are validated before entering a live catalog.
        node::parse(&self.link).expect("validated entry")
    }
}

#[derive(Serialize, Deserialize, Clone)]
pub struct Feed {
    pub id: Id,
    pub url: String,
    pub updated: u64,
}
impl Feed {
    pub fn name(&self) -> String {
        url::Url::parse(&self.url)
            .ok()
            .and_then(|s| s.host_str().map(str::to_owned))
            .unwrap_or_else(|| crate::i18n::tr("订阅", "Subscription", "購読", "구독").to_owned())
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeChoice {
    #[default]
    System,
    Light,
    Dark,
}

fn default_auto_check_updates() -> bool {
    true
}

#[derive(Serialize, Deserialize, Clone)]
pub struct Catalog {
    next: Id,
    pub selected: Option<Id>,
    pub nodes: Vec<Entry>,
    pub feeds: Vec<Feed>,
    // Older clients require this field in profiles. Always write
    // false and never import a previous session's system proxy choice.
    #[serde(rename = "auto_proxy", skip_deserializing)]
    legacy_auto_proxy: bool,
    pub auto_refresh: bool,
    #[serde(default = "default_auto_check_updates")]
    pub auto_check_updates: bool,
    // Preserve existing labels for older clients that read the same profile.
    #[serde(rename = "groups")]
    legacy_groups: HashMap<Id, String>,
    pub rules: crate::routing::Rules,
    #[serde(default)]
    pub language: LanguageChoice,
    #[serde(default)]
    pub theme: ThemeChoice,
    pub minimize: bool,
}

impl Default for Catalog {
    fn default() -> Self {
        Self {
            next: 0,
            selected: None,
            nodes: Vec::new(),
            feeds: Vec::new(),
            legacy_auto_proxy: false,
            auto_refresh: false,
            auto_check_updates: default_auto_check_updates(),
            legacy_groups: HashMap::new(),
            rules: Default::default(),
            language: Default::default(),
            theme: Default::default(),
            minimize: false,
        }
    }
}

pub(crate) fn identity(link: &str) -> &str {
    link.split_once('#').map_or(link, |(key, _)| key)
}

impl Catalog {
    pub fn verify(&self) -> Result<()> {
        ensure!(
            self.nodes.len() <= 16384 && self.feeds.len() <= 128,
            "本地节点或订阅数量超出上限"
        );
        let mut ids = HashSet::new();
        let mut urls = HashSet::new();
        self.rules.verify()?;
        for f in &self.feeds {
            ensure!(ids.insert(f.id) && urls.insert(&f.url), "订阅记录重复");
            subscription::validate(&f.url)?;
        }
        if !self.legacy_groups.is_empty() {
            let node_ids: HashSet<_> = self.nodes.iter().map(|n| n.id).collect();
            ensure!(
                self.legacy_groups.iter().all(|(id, name)| {
                    node_ids.contains(id)
                        && name.chars().count() <= 48
                        && !name.chars().any(char::is_control)
                }),
                "旧版节点标签无效"
            );
        }
        let mut keys = HashSet::new();
        for n in &self.nodes {
            ensure!(
                ids.insert(n.id) && keys.insert((n.feed, identity(&n.link))),
                "节点记录重复"
            );
            ensure!(
                n.feed
                    .is_none_or(|id| self.feeds.iter().any(|f| f.id == id)),
                "节点所属订阅不存在"
            );
            node::parse(&n.link)?;
        }
        ensure!(
            self.next < Id::MAX - 65536 && ids.iter().all(|&id| id > 0 && id <= self.next),
            "本地编号异常"
        );
        ensure!(
            self.nodes.is_empty() == self.selected.is_none()
                && (self.selected.is_none() || self.current().is_some()),
            "选中的节点不存在"
        );
        Ok(())
    }

    pub fn current(&self) -> Option<&Entry> {
        self.nodes.iter().find(|n| Some(n.id) == self.selected)
    }

    pub fn feed(&self, id: Id) -> Option<&Feed> {
        self.feeds.iter().find(|f| f.id == id)
    }

    pub fn manual(&mut self, links: Vec<String>) -> usize {
        let mut seen: HashSet<String> = self
            .nodes
            .iter()
            .filter(|n| n.feed.is_none())
            .map(|n| identity(&n.link).to_owned())
            .collect();
        let count = self.nodes.len();
        for link in links {
            if !seen.insert(identity(&link).to_owned()) {
                continue;
            }
            self.next += 1;
            self.nodes.push(Entry {
                id: self.next,
                feed: None,
                link,
            });
        }
        if self.selected.is_none() {
            self.selected = self.nodes.first().map(|n| n.id);
        }
        self.nodes.len() - count
    }

    /// Retain the identity of unchanged endpoints, even when reordered or renamed.
    pub fn replace_feed(&mut self, url: String, links: Vec<String>) -> Result<()> {
        ensure!(!links.is_empty(), "订阅没有可用的节点");
        let id = if let Some(f) = self.feeds.iter_mut().find(|f| f.url == url) {
            f.updated = now();
            f.id
        } else {
            self.next += 1;
            self.feeds.push(Feed {
                id: self.next,
                url,
                updated: now(),
            });
            self.next
        };
        let old: HashMap<String, Id> = self
            .nodes
            .iter()
            .filter(|n| n.feed == Some(id))
            .map(|n| (identity(&n.link).to_owned(), n.id))
            .collect();
        let pos = self
            .nodes
            .iter()
            .position(|n| n.feed == Some(id))
            .unwrap_or(self.nodes.len());
        self.nodes.retain(|n| n.feed != Some(id));
        let fresh = links.into_iter().map(|link| {
            let nid = old.get(identity(&link)).copied().unwrap_or_else(|| {
                self.next += 1;
                self.next
            });
            Entry {
                id: nid,
                feed: Some(id),
                link,
            }
        });
        self.nodes.splice(pos..pos, fresh);
        self.trim_legacy_groups();
        if self.current().is_none() {
            self.selected = Some(self.nodes[pos].id);
        }
        Ok(())
    }

    fn trim_legacy_groups(&mut self) {
        if self.legacy_groups.is_empty() {
            return;
        }
        let keep: HashSet<_> = self.nodes.iter().map(|n| n.id).collect();
        self.legacy_groups.retain(|id, _| keep.contains(id));
    }
    pub fn remove(&mut self, id: Id) {
        self.nodes.retain(|n| n.id != id && n.feed != Some(id));
        self.feeds.retain(|f| f.id != id);
        self.trim_legacy_groups();
        if self.current().is_none() {
            self.selected = self.nodes.first().map(|n| n.id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn link(n: u8) -> String {
        format!(
            "vless://00112233-4455-4677-8899-aabbccddeeff@n{n}.example:443?type=ws&security=tls#{n}"
        )
    }
    #[test]
    fn legacy_selection_keeps_the_node_only() -> Result<()> {
        let mut db = Catalog::default();
        db.manual(vec![link(1)]);
        let mut saved = serde_json::to_value(&db)?;
        saved["auto_proxy"] = true.into();
        let restored: Catalog = serde_json::from_value(saved)?;
        assert_eq!(restored.selected, db.selected);
        assert_eq!(serde_json::to_value(&restored)?["auto_proxy"], false);
        Ok(())
    }

    #[test]
    fn old_profiles_enable_update_checks() -> Result<()> {
        let mut saved = serde_json::to_value(Catalog::default())?;
        saved.as_object_mut().unwrap().remove("auto_check_updates");
        let mut restored: Catalog = serde_json::from_value(saved)?;
        assert!(restored.auto_check_updates);
        restored.auto_check_updates = false;
        let saved = serde_json::to_value(restored)?;
        assert!(!serde_json::from_value::<Catalog>(saved)?.auto_check_updates);
        Ok(())
    }

    #[test]
    fn incomplete_saved_settings_are_rejected() -> Result<()> {
        let saved = serde_json::to_value(Catalog::default())?;
        for field in ["groups", "rules", "minimize"] {
            let mut partial = saved.clone();
            partial.as_object_mut().unwrap().remove(field);
            assert!(
                serde_json::from_value::<Catalog>(partial).is_err(),
                "{field}"
            );
        }
        let mut partial = saved;
        partial["rules"].as_object_mut().unwrap().remove("mode");
        assert!(serde_json::from_value::<Catalog>(partial).is_err());
        Ok(())
    }

    #[test]
    fn old_profile_labels_round_trip_for_retained_nodes() -> Result<()> {
        let mut data = Catalog::default();
        let url = "https://feed.example/test".to_string();
        data.replace_feed(url.clone(), vec![link(1), link(2)])?;
        let id = data.selected.unwrap();
        let mut saved = serde_json::to_value(&data)?;
        saved["groups"][id.to_string()] = "work".into();
        let mut data: Catalog = serde_json::from_value(saved)?;
        data.replace_feed(url.clone(), vec![link(2), link(1) + "new"])?;
        assert_eq!(
            serde_json::to_value(&data)?["groups"][id.to_string()],
            "work"
        );
        data.replace_feed(url, vec![link(2)])?;
        assert!(data.legacy_groups.is_empty());
        data.verify()
    }
    #[test]
    fn update_preserves_selection_and_manual_nodes() -> Result<()> {
        let mut db = Catalog::default();
        let url = "https://feed.example/a".to_owned();
        assert_eq!(db.manual(vec![link(1), link(1)]), 1);
        db.replace_feed(url.clone(), vec![link(2), link(3)])?;
        db.selected = Some(db.nodes[2].id);
        let sel = db.selected;
        db.replace_feed(url.clone(), vec![link(3) + "new", link(4)])?;
        assert_eq!(db.current().unwrap().node().name, "3new");
        assert_eq!(db.selected, sel);
        assert!(db.replace_feed(url.clone(), vec![]).is_err());
        assert_eq!(db.nodes.len(), 3);
        db.replace_feed(url, vec![link(5)])?;
        assert_eq!(db.current().unwrap().node().name, "5");
        db.remove(db.feeds[0].id);
        assert_eq!(db.current().unwrap().node().name, "1");
        db.verify()
    }
}
