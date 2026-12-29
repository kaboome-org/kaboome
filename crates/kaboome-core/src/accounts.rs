//! The list of Kaboome calendars ("accounts"): id, display name and provider.
//!
//! Exactly one, `private`, always exists: it holds the encrypted data calendar.
//! Any number of others (work, a client, a second job …) can be added, each
//! backed by Google or Outlook. The list is synced between devices as one
//! encrypted record in the data calendar (see `sync.rs`); entries are merged one
//! by one, the newer HLC wins, removals stay as tombstones.
//!
//! What is per device (login, which real calendar is behind an account) is not
//! in here but in the provider's bookkeeping (`kaboome-google/device.rs`).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::model::Account;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    #[default]
    Google,
    Outlook,
}

impl Provider {
    pub fn as_str(self) -> &'static str {
        match self {
            Provider::Google => "google",
            Provider::Outlook => "outlook",
        }
    }

    pub fn parse(s: &str) -> Option<Provider> {
        match s.to_ascii_lowercase().as_str() {
            "google" => Some(Provider::Google),
            "outlook" | "microsoft" | "m365" => Some(Provider::Outlook),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountInfo {
    pub id: Account,
    pub name: String,
    pub provider: Provider,
    /// A tombstone: removed on some device. Kept so the removal syncs.
    #[serde(default)]
    pub removed: bool,
    /// A group: a calendar shared with others, whose task list is synced through
    /// that calendar, encrypted with a key shared among the members. This is that
    /// key, sealed with the user's own key (so it is never stored in the clear).
    /// See `group.rs`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group_key: Option<String>,
    /// In a group: the name the other members see (in the encrypted member record).
    /// Empty: only the address. Nothing sets it yet: versions that do not know it
    /// write the record without, so all devices have to read it first.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub member_name: String,
    /// When this entry last changed (hybrid logical clock, see `Vault::tick`).
    pub hlc: String,
}

/// All entries, tombstones included, keyed by id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct AccountList(pub BTreeMap<Account, AccountInfo>);

impl AccountList {
    /// What a new folder starts with: the private calendar at Google.
    pub fn initial(hlc: &str) -> AccountList {
        let mut l = AccountList::default();
        l.0.insert(
            Account::PRIVATE,
            AccountInfo {
                id: Account::PRIVATE,
                name: String::new(),
                provider: Provider::Google,
                removed: false,
                group_key: None,
                member_name: String::new(),
                hlc: hlc.to_owned(),
            },
        );
        l
    }

    /// Live entries, private first, then by name.
    pub fn live(&self) -> Vec<&AccountInfo> {
        let mut v: Vec<&AccountInfo> = self.0.values().filter(|a| !a.removed).collect();
        v.sort_by(|a, b| {
            (!a.id.is_private(), a.name.to_lowercase(), a.id).cmp(&(!b.id.is_private(), b.name.to_lowercase(), b.id))
        });
        v
    }

    pub fn get(&self, id: Account) -> Option<&AccountInfo> {
        self.0.get(&id).filter(|a| !a.removed)
    }

    /// Ids in use or used before (tombstones): a new account never reuses one,
    /// so stale items of a removed account cannot reappear under a new one.
    pub fn taken(&self) -> Vec<Account> {
        self.0.keys().copied().collect()
    }

    /// Entry by entry, the newer HLC wins. The private account cannot be removed.
    pub fn merge(&mut self, other: &AccountList) {
        for (id, theirs) in &other.0 {
            match self.0.get(id) {
                Some(mine) if mine.hlc >= theirs.hlc => {}
                _ => {
                    self.0.insert(*id, theirs.clone());
                }
            }
        }
        if let Some(p) = self.0.get_mut(&Account::PRIVATE) {
            p.removed = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(id: &str, name: &str, hlc: &str, removed: bool) -> AccountInfo {
        AccountInfo {
            id: Account::new(id).unwrap(),
            name: name.into(),
            provider: Provider::Outlook,
            removed,
            group_key: None,
            member_name: String::new(),
            hlc: hlc.into(),
        }
    }

    #[test]
    fn newer_entries_win_and_removals_sync() {
        let mut a = AccountList::initial("1");
        a.0.insert(Account::WORK, info("work", "Job", "2", false));
        let mut b = a.clone();
        b.0.insert(Account::WORK, info("work", "Job", "3", true));
        b.0.insert(Account::new("acme").unwrap(), info("acme", "ACME", "3", false));
        a.0.insert(Account::new("club").unwrap(), info("club", "Club", "4", false));
        a.merge(&b);
        let live: Vec<&str> = a.live().iter().map(|i| i.id.as_str()).collect();
        assert_eq!(live, ["private", "acme", "club"]);
        assert!(a.taken().contains(&Account::WORK), "tombstones stay taken");
    }

    #[test]
    fn slugs_are_free_and_valid() {
        let taken = [Account::PRIVATE, Account::WORK];
        assert_eq!(Account::slug("Work", &taken).as_str(), "work-2");
        assert_eq!(Account::slug("ACME GmbH & Co. KG", &taken).as_str(), "acme-gmbh-co-kg");
        assert_eq!(Account::slug("Büro", &taken).as_str(), "buro");
        assert_eq!(Account::slug("!!!", &taken).as_str(), "calendar");
        assert_eq!(Account::slug("Privat", &taken).as_str(), "calendar");
        assert!(Account::slug(&"x".repeat(80), &taken).as_str().len() <= Account::MAX_LEN);
    }

    #[test]
    fn legacy_names_are_understood() {
        assert_eq!(Account::parse("privat"), Some(Account::PRIVATE));
        assert_eq!(Account::parse("Beruflich"), Some(Account::WORK));
        assert_eq!(Account::parse("private"), Some(Account::PRIVATE));
        assert_eq!(Account::parse("a/b"), None);
        assert_eq!(Account::parse("-x"), None);
    }
}
