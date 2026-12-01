//! The admin view's read-only "Board index" panel: what the board index
//! (`crate::board_index`) says now. Admins, groups, grants and categories
//! as they stand, the owner records still waiting for their parents, and the
//! records that are held but have no effect, each with its reason.

use std::collections::HashMap;

use crate::board_index::{BoardIndex, Source};
use crate::components::app::{CURRENT_ROOM, ROOMS};
use crate::util::display_name::display_nickname;
use dioxus::prelude::*;
use freetalk_index_core::{IndexBody, Key, Power, Principal, Reason, RecordId};
use river_core::room_state::member::MemberId;
use river_core::room_state::message::MessageId;

/// Hex of the first bytes of a record id (what `RecordId`'s `Debug` prints).
pub fn short(id: &RecordId) -> String {
    format!("{id:?}")
}

pub fn key_short(k: &Key) -> String {
    bs58::encode(k.0.as_bytes()).into_string()[..8].to_string()
}

pub fn reason_text(r: &Reason) -> String {
    match r {
        Reason::NotAuthorized => "Not authorized: the signer never held this authority".into(),
        Reason::MissingPower(p) => format!("Missing power {}", power_text(p)),
        Reason::Revoked => {
            "Revoked: written outside the frontier of the signer's revocation (backdated)".into()
        }
        Reason::UnknownTarget => {
            "Names a group, grant, post or category that is not there (or not in its past)".into()
        }
        Reason::BadFrontier => "Malformed revocation frontier".into(),
        Reason::BadEpoch => {
            "Key epoch wrapped to someone outside its scope, or chained or numbered wrongly".into()
        }
        Reason::SignerCap => format!(
            "Over the signer's bound: {} records by this key come before it",
            freetalk_index_core::state::MAX_SIGNER_RECORDS
        ),
    }
}

pub fn power_text(p: &Power) -> &'static str {
    match p {
        Power::EditPosts => "edit posts",
        Power::HidePosts => "hide posts",
        Power::ClosePosts => "close posts",
        Power::PinPosts => "pin posts",
        Power::MovePosts => "move posts",
        Power::ManageTrash => "manage trash",
        Power::AttachImages => "attach images",
        Power::RetireImages => "retire images",
        Power::ManageAccess => "manage access",
        Power::ManageCategories => "manage categories",
    }
}

/// Plain-text lines for the panel, computed from the index and the room's
/// member names (`names`: key bytes to nickname).
#[derive(Clone, PartialEq, Debug, Default)]
pub struct PanelRows {
    pub status: String,
    pub admins: Vec<(String, String)>,
    pub groups: Vec<(String, String)>,
    pub grants: Vec<(String, String)>,
    pub categories: Vec<(String, String)>,
    pub pending: Vec<(String, String)>,
    /// (record, what it is, reason)
    pub ignored: Vec<(String, String, String)>,
}

pub fn panel_rows(ix: &BoardIndex, names: &HashMap<[u8; 32], String>) -> PanelRows {
    let view = &ix.view;
    let who = |k: &Key| {
        names
            .get(k.0.as_bytes())
            .cloned()
            .unwrap_or_else(|| format!("key {}", key_short(k)))
    };
    let group_name = |g: &RecordId| {
        view.groups
            .get(g)
            .map(|v| format!("group {}", v.name))
            .unwrap_or_else(|| format!("group {}", short(g)))
    };
    let principal = |p: &Principal| match p {
        Principal::Key(k) => who(k),
        Principal::Group(g) => group_name(g),
    };
    let list = |set: &std::collections::BTreeSet<Principal>| {
        if set.is_empty() {
            "nobody".to_string()
        } else {
            set.iter().map(principal).collect::<Vec<_>>().join(", ")
        }
    };
    let category_name = |c: &MessageId| {
        view.categories
            .get(c)
            .and_then(|v| v.content.as_ref())
            .map(|c| c.name.clone())
            .unwrap_or_else(|| format!("category {}", crate::components::forum::id_string(c)))
    };
    let describe = |body: &IndexBody| {
        describe_record(ix, names, body, &|p: &MessageId| {
            format!("post {}", crate::components::forum::id_string(p))
        })
    };
    let record = |id: &RecordId| ix.state.records().get(id);
    PanelRows {
        status: match ix.source {
            Source::Local => "Local sample index: never synced".into(),
            Source::Network { on_network: None } => "Waiting for the network".into(),
            Source::Network {
                on_network: Some(false),
            } => "Not on the network yet: the owner or an admin publishes it".into(),
            Source::Network {
                on_network: Some(true),
            } => "Synced with the network".into(),
        },
        admins: view
            .admins
            .iter()
            .map(|k| (hex(k.0.as_bytes()), who(k)))
            .collect(),
        groups: view
            .groups
            .iter()
            .map(|(id, g)| {
                (
                    short(id),
                    format!(
                        "{}: owners {}; members {}",
                        g.name,
                        list(&g.owners),
                        list(&g.members)
                    ),
                )
            })
            .collect(),
        grants: view
            .grants
            .iter()
            .map(|(id, g)| {
                let scope = if g.categories.is_empty() {
                    "the whole board".to_string()
                } else {
                    g.categories
                        .iter()
                        .map(category_name)
                        .collect::<Vec<_>>()
                        .join(", ")
                };
                let powers = g
                    .powers
                    .iter()
                    .map(power_text)
                    .collect::<Vec<_>>()
                    .join(", ");
                (
                    short(id),
                    format!("{}: {powers} in {scope}", principal(&g.principal)),
                )
            })
            .collect(),
        categories: view
            .categories
            .iter()
            .map(|(id, v)| {
                (
                    crate::components::forum::id_string(id),
                    match &v.content {
                        Some(c) => c.name.clone(),
                        None => "(retired)".into(),
                    },
                )
            })
            .collect(),
        pending: view
            .pending
            .iter()
            .map(|id| {
                (
                    short(id),
                    record(id)
                        .map(|r| format!("{}, waiting for its parents", describe(&r.body)))
                        .unwrap_or_default(),
                )
            })
            .collect(),
        ignored: view
            .ignored
            .iter()
            .map(|(id, reason)| {
                let what = record(id)
                    .map(|r| format!("{} by {}", describe(&r.body), who(&r.signer)))
                    .unwrap_or_default();
                (short(id), what, reason_text(reason))
            })
            .collect(),
    }
}

/// One line saying what a record does, for the panel and the moderation log
/// (`audit.rs`). `post` names a room post.
pub fn describe_record(
    ix: &BoardIndex,
    names: &HashMap<[u8; 32], String>,
    body: &IndexBody,
    post: &dyn Fn(&MessageId) -> String,
) -> String {
    let view = &ix.view;
    let who = |k: &Key| {
        names
            .get(k.0.as_bytes())
            .cloned()
            .unwrap_or_else(|| format!("key {}", key_short(k)))
    };
    let group_name = |g: &RecordId| {
        view.groups
            .get(g)
            .map(|v| format!("group {}", v.name))
            .unwrap_or_else(|| format!("group {}", short(g)))
    };
    let principal = |p: &Principal| match p {
        Principal::Key(k) => who(k),
        Principal::Group(g) => group_name(g),
    };
    let category_name = |c: &MessageId| {
        view.categories
            .get(c)
            .and_then(|v| v.content.as_ref())
            .map(|c| c.name.clone())
            .unwrap_or_else(|| format!("category {}", crate::components::forum::id_string(c)))
    };
    match body {
        IndexBody::AdminAdd { key } => format!("Add admin {}", who(key)),
        IndexBody::AdminRemove { key, .. } => format!("Remove admin {}", who(key)),
        IndexBody::GroupCreate { name, .. } => format!("Create group {name}"),
        IndexBody::GroupAdd {
            group,
            principal: p,
            ..
        } => {
            format!("Add {} to {}", principal(p), group_name(group))
        }
        IndexBody::GroupRemove {
            group,
            principal: p,
            ..
        } => {
            format!("Remove {} from {}", principal(p), group_name(group))
        }
        IndexBody::Grant { principal: p, .. } => format!("Grant to {}", principal(p)),
        IndexBody::GrantRevoke { grant, .. } => format!("Revoke grant {}", short(grant)),
        // Leftovers: a private board's category, its words sealed.
        IndexBody::Category {
            category,
            content: Some(_),
            sealed: Some(_),
            layout,
        } => format!(
            "{} {} (its name sealed to the board's members)",
            if layout.as_ref().is_some_and(|l| l.is_group) {
                "Group"
            } else {
                "Category"
            },
            crate::components::forum::id_string(category)
        ),
        IndexBody::Category {
            content: Some(c),
            layout: Some(l),
            ..
        } if l.is_group => format!("Group \u{201C}{}\u{201D}", c.name),
        IndexBody::Category {
            content: Some(c),
            layout,
            ..
        } => match layout {
            Some(l) if !l.is_empty() => {
                format!("Category \u{201C}{}\u{201D} with its place", c.name)
            }
            _ => format!("Category \u{201C}{}\u{201D}", c.name),
        },
        IndexBody::Category {
            category,
            content: None,
            ..
        } => {
            format!("Retire {}", category_name(category))
        }
        IndexBody::FrontierPage { .. } => "Frontier page".to_string(),
        IndexBody::Fold => "Fold (joins the index's heads)".to_string(),
        IndexBody::ReplyPage { entries } => format!(
            "Close frontier page ({} {})",
            entries.len(),
            if entries.len() == 1 {
                "reply"
            } else {
                "replies"
            }
        ),
        IndexBody::Moderate { action, .. } => {
            super::audit::action_text(action, post, &|c: &Option<MessageId>| match c {
                Some(c) => category_name(c),
                None => "the board root".to_string(),
            })
        }
        IndexBody::KeyEpoch {
            scope,
            epoch,
            wraps,
            ..
        } => {
            let whose = match scope {
                freetalk_index_core::EpochScope::Moderators => "the moderators".to_string(),
                freetalk_index_core::EpochScope::Group(g) => group_name(g),
            };
            format!(
                "Key epoch {epoch} for {whose} ({} {})",
                wraps.len(),
                if wraps.len() == 1 { "key" } else { "keys" }
            )
        }
        IndexBody::Member { action, .. } => super::audit::member_action_text(action, &who),
        IndexBody::ArchivistGrant { key } => format!("Archivist {}", who(key)),
        IndexBody::ArchivistRevoke {
            grant, frontier, ..
        } => format!(
            "End archivist grant {} ({} {} kept)",
            short(grant),
            frontier.len(),
            if frontier.len() == 1 {
                "chain head"
            } else {
                "chain heads"
            }
        ),
        IndexBody::Resolve {
            report,
            resolved,
            action,
            ..
        } => {
            if *resolved {
                format!(
                    "Resolve report {} ({})",
                    crate::components::forum::id_string(report),
                    super::audit::report_action_text(action)
                )
            } else {
                format!(
                    "Reopen report {}",
                    crate::components::forum::id_string(report)
                )
            }
        }
        IndexBody::CategoryRoom {
            category,
            access,
            moderators,
            ..
        } => {
            let mods = moderators
                .as_ref()
                .map(|m| format!(", moderators {}", group_name(m)))
                .unwrap_or_default();
            // The board's room names a category the index does not.
            let name = view
                .categories
                .get(category)
                .and_then(|v| v.content.as_ref())
                .map(|c| c.name.clone())
                .unwrap_or_else(|| post(category));
            format!(
                "Restrict {name} to {}{mods} (its own room)",
                group_name(access)
            )
        }
    }
}

fn hex(b: &[u8]) -> String {
    b.iter().take(6).map(|b| format!("{b:02x}")).collect()
}

#[component]
pub fn IndexPanel() -> Element {
    crate::util::signal_guard::anchor();
    let key = match CURRENT_ROOM.try_read() {
        Ok(c) => c.owner_key,
        Err(_) => {
            crate::util::signal_guard::schedule_nudge();
            None
        }
    };
    let Some(key) = key else {
        return rsx! {};
    };
    let names: HashMap<[u8; 32], String> = match ROOMS.try_read() {
        Ok(rooms) => rooms
            .map
            .get(&key)
            .map(|room| {
                let state = &room.room_state;
                let name = |vk: &ed25519_dalek::VerifyingKey| {
                    state
                        .member_info
                        .canonical(MemberId::from(vk))
                        .map(|i| display_nickname(&i.member_info.preferred_nickname, &room.secrets))
                };
                state
                    .members
                    .members
                    .iter()
                    .map(|m| m.member.member_vk)
                    .chain(std::iter::once(room.owner_vk))
                    .filter_map(|vk| Some((vk.to_bytes(), name(&vk)?)))
                    .collect()
            })
            .unwrap_or_default(),
        Err(_) => {
            crate::util::signal_guard::schedule_nudge();
            HashMap::new()
        }
    };
    let Some(ix) = crate::board_index::index_for(&key) else {
        return rsx! {
            section { "data-testid": "index-panel",
                h2 { class: "text-lg font-semibold text-text mb-3", "Board index" }
                p { "data-testid": "index-panel-empty", class: "bg-surface rounded-lg p-4 text-text-muted",
                    "No board index for this board yet. The owner's or an admin's client publishes one while connected."
                }
            }
        };
    };
    let rows = panel_rows(&ix, &names);
    let row = "bg-surface rounded-lg p-3 mb-2";
    rsx! {
        section { "data-testid": "index-panel", class: "space-y-4",
            h2 { class: "text-lg font-semibold text-text", "Board index" }
            p { "data-testid": "index-panel-status", class: "text-sm text-text-muted", "{rows.status}" }
            div { "data-testid": "index-admin-list",
                h3 { class: "font-semibold text-text mb-2", "Admins" }
                if rows.admins.is_empty() { p { class: "text-text-muted text-sm", "None." } }
                for (id, name) in rows.admins {
                    p { key: "{id}", "data-testid": "index-admin-item-{id}", class: row, "{name}" }
                }
            }
            div { "data-testid": "index-group-list",
                h3 { class: "font-semibold text-text mb-2", "Groups" }
                if rows.groups.is_empty() { p { class: "text-text-muted text-sm", "None." } }
                for (id, text) in rows.groups {
                    p { key: "{id}", "data-testid": "index-group-item-{id}", class: row, "{text}" }
                }
            }
            div { "data-testid": "index-grant-list",
                h3 { class: "font-semibold text-text mb-2", "Grants" }
                if rows.grants.is_empty() { p { class: "text-text-muted text-sm", "None." } }
                for (id, text) in rows.grants {
                    p { key: "{id}", "data-testid": "index-grant-item-{id}", class: row, "{text}" }
                }
            }
            div { "data-testid": "index-category-list",
                h3 { class: "font-semibold text-text mb-2", "Categories" }
                if rows.categories.is_empty() { p { class: "text-text-muted text-sm", "None." } }
                for (id, name) in rows.categories {
                    p { key: "{id}", "data-testid": "index-category-item-{id}", class: row, "{name}" }
                }
            }
            div { "data-testid": "index-pending-list",
                h3 { class: "font-semibold text-text mb-2", "Pending" }
                if rows.pending.is_empty() { p { class: "text-text-muted text-sm", "None." } }
                for (id, text) in rows.pending {
                    p { key: "{id}", "data-testid": "index-pending-item-{id}", class: row, "{text}" }
                }
            }
            div { "data-testid": "index-ignored-list",
                h3 { class: "font-semibold text-text mb-2", "Ignored records" }
                p { class: "text-sm text-text-muted mb-2",
                    "Held by the index but without effect. Every client ignores them the same way."
                }
                if rows.ignored.is_empty() { p { class: "text-text-muted text-sm", "None." } }
                for (id, what, reason) in rows.ignored {
                    div { key: "{id}", "data-testid": "index-ignored-item-{id}", class: row,
                        p { class: "text-text", "{what}" }
                        p { "data-testid": "index-ignored-reason", class: "text-xs text-text-muted", "{reason}" }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use freetalk_index_core::fixtures::example_index;

    #[test]
    fn the_example_index_lists_every_state_with_reasons() {
        let ex = example_index();
        let ix = BoardIndex::new(ex.owner.verifying_key(), ex.state.clone(), Source::Local);
        let names: HashMap<[u8; 32], String> =
            [(ex.admin.verifying_key().to_bytes(), "Alice".to_string())].into();
        let rows = panel_rows(&ix, &names);
        assert_eq!(rows.admins.len(), 1);
        assert_eq!(rows.admins[0].1, "Alice");
        assert_eq!(rows.groups.len(), 2);
        assert!(rows
            .groups
            .iter()
            .any(|(_, t)| t.contains("Moderators") && t.contains("group Helpers")));
        assert_eq!(rows.grants.len(), 2);
        assert!(rows
            .grants
            .iter()
            .any(|(_, t)| t.contains("the whole board")));
        assert_eq!(rows.pending.len(), 1);
        let backdated = short(&ex.backdated_record);
        let (_, what, reason) = rows
            .ignored
            .iter()
            .find(|(id, _, _)| *id == backdated)
            .expect("the backdated record is listed");
        assert!(what.contains("Backdated spam"));
        assert!(reason.starts_with("Revoked"));
    }
}
