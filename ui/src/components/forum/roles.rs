//! Moderator roles (phase 2) in the admin view: a role is a board index
//! group (memvault §9), its powers are grants to that group, scoped to the
//! whole board or to one category (and its subcategories). The owner and
//! admins create roles, add and remove members, and grant and revoke
//! powers; a removal or revocation carries the heads of the affected keys'
//! records this client holds as its frontier, so what they wrote before
//! stays and anything they write after (or backdate) is ignored.
//!
//! Not on private boards (the index is public).

use std::collections::BTreeSet;

use dioxus::prelude::*;
use freetalk_index_core::{Frontier, GroupRole, IndexBody, Key, Power, Principal, RecordId};
use river_core::room_state::message::MessageId;

use super::index_panel::{key_short, power_text, short};

/// The powers a role can hold.
pub const MODERATION_POWERS: [Power; 6] = [
    Power::PinPosts,
    Power::ClosePosts,
    Power::MovePosts,
    Power::HidePosts,
    Power::ManageTrash,
    Power::EditPosts,
];

/// The powers the role editor grants: moderation, and phase 7's images
/// (attach, and retire, which denies files on the whole board).
pub const ROLE_POWERS: [Power; 8] = [
    Power::PinPosts,
    Power::ClosePosts,
    Power::MovePosts,
    Power::HidePosts,
    Power::ManageTrash,
    Power::EditPosts,
    Power::AttachImages,
    Power::RetireImages,
];

fn power_slug(p: &Power) -> String {
    format!("{p:?}").to_lowercase()
}

/// The keys a principal names directly (a group's member keys), for a
/// frontier.
fn keys_of(ix: &crate::board_index::BoardIndex, p: &Principal) -> BTreeSet<Key> {
    match p {
        Principal::Key(k) => [*k].into(),
        Principal::Group(g) => ix
            .view
            .groups
            .get(g)
            .map(|g| {
                g.members
                    .iter()
                    .filter_map(|m| match m {
                        Principal::Key(k) => Some(*k),
                        Principal::Group(_) => None,
                    })
                    .collect()
            })
            .unwrap_or_default(),
    }
}

fn frontier(ix: &crate::board_index::BoardIndex, keys: &BTreeSet<Key>) -> Frontier {
    Frontier {
        entries: ix.state.heads_by(keys),
        pages: BTreeSet::new(),
    }
}

#[component]
pub fn RolesEditor() -> Element {
    let mut new_name = use_signal(String::new);
    let mut add_member = use_signal(String::new);
    let mut grant_powers = use_signal(BTreeSet::<Power>::new);
    let mut grant_category = use_signal(String::new);
    let error = use_signal(|| None::<String>);
    let Some(board) = super::current_board() else {
        return rsx! {};
    };
    if !super::moderate::Powers::of(&board).privileged() {
        return rsx! {};
    }
    let Some(ix) = crate::board_index::index_for(&board.owner_vk) else {
        return rsx! {};
    };
    let names = super::audit::member_names(&board.owner_vk).unwrap_or_default();
    let who = |k: &Key| {
        names
            .get(k.0.as_bytes())
            .cloned()
            .unwrap_or_else(|| format!("key {}", key_short(k)))
    };
    let category_name = |c: &MessageId| {
        board
            .find(c)
            .map(|m| m.title.clone())
            .unwrap_or_else(|| format!("category {}", super::id_string(c)))
    };
    // Members of the board, by key, for "add member".
    let members: Vec<(String, String)> = names
        .iter()
        .filter(|(k, _)| **k != board.owner_vk.to_bytes())
        .map(|(k, n)| (bs58::encode(k).into_string(), n.clone()))
        .collect::<std::collections::BTreeMap<_, _>>()
        .into_iter()
        .collect();
    let categories: Vec<(MessageId, String)> = board
        .messages
        .iter()
        .filter(|m| m.is_category())
        .map(|m| (m.id.clone(), m.title.clone()))
        .collect();
    let write = {
        let board = board.clone();
        move |body: IndexBody| {
            let mut error = error;
            match super::category_admin::write(&board, body) {
                Ok(()) => error.set(None),
                Err(e) => error.set(Some(e)),
            }
        }
    };
    let roles: Vec<(RecordId, freetalk_index_core::GroupView)> = ix
        .view
        .groups
        .iter()
        .map(|(id, g)| (*id, g.clone()))
        .collect();

    rsx! {
        section { "data-testid": "roles-editor", class: "space-y-3",
            h2 { class: "text-lg font-semibold text-text", "Moderator roles" }
            p { class: "text-sm text-text-muted",
                "A role is a group with powers, on the whole board or in one category and its subcategories. Removing a member or revoking a power keeps what they did before; anything they sign after it, or backdate, is ignored."
            }
            div { class: "flex gap-2",
                input {
                    "data-testid": "role-new-name",
                    class: "flex-1 p-2 rounded bg-surface text-text",
                    placeholder: "New role name",
                    value: "{new_name}",
                    oninput: move |e| new_name.set(e.value()),
                }
                button {
                    "data-testid": "role-create",
                    class: "px-4 py-2 rounded-lg bg-accent hover:bg-accent-hover text-text-inverse",
                    onclick: {
                        let write = write.clone();
                        move |_| {
                            let name = new_name().trim().to_string();
                            if name.is_empty() {
                                return;
                            }
                            write(IndexBody::GroupCreate {
                                name,
                                owners: BTreeSet::new(),
                                members: BTreeSet::new(),
                            });
                            new_name.set(String::new());
                        }
                    },
                    "Create role"
                }
            }
            if let Some(e) = error() {
                p { "data-testid": "roles-error", class: "text-sm text-red-500", "{e}" }
            }
            for (gid, g) in roles {
                {
                    let sid = short(&gid);
                    let grants: Vec<(RecordId, String)> = ix
                        .view
                        .grants
                        .iter()
                        .filter(|(_, v)| v.principal == Principal::Group(gid))
                        .map(|(id, v)| {
                            let powers = v.powers.iter().map(power_text).collect::<Vec<_>>().join(", ");
                            let scope = if v.categories.is_empty() {
                                "the whole board".to_string()
                            } else {
                                v.categories.iter().map(category_name).collect::<Vec<_>>().join(", ")
                            };
                            (*id, format!("{powers} in {scope}"))
                        })
                        .collect();
                    let member_rows: Vec<(Principal, String)> = g
                        .members
                        .iter()
                        .map(|p| {
                            let label = match p {
                                Principal::Key(k) => who(k),
                                Principal::Group(x) => ix
                                    .view
                                    .groups
                                    .get(x)
                                    .map(|v| format!("group {}", v.name))
                                    .unwrap_or_else(|| format!("group {}", short(x))),
                            };
                            (*p, label)
                        })
                        .collect();
                    let ix = ix.clone();
                    let write = write.clone();
                    rsx! {
                        div { key: "{sid}", "data-testid": "role-item-{sid}", class: "bg-surface rounded-lg p-3 space-y-2",
                            p { "data-testid": "role-name", class: "font-medium text-text", "{g.name}" }
                            div { class: "space-y-1",
                                if member_rows.is_empty() {
                                    p { class: "text-xs text-text-muted", "No members." }
                                }
                                for (p, label) in member_rows {
                                    div { key: "{label}", "data-testid": "role-member-item", class: "flex items-center justify-between text-sm",
                                        span { class: "text-text", "{label}" }
                                        button {
                                            "data-testid": "role-member-remove",
                                            class: "text-xs text-text-muted hover:text-red-500",
                                            onclick: {
                                                let ix = ix.clone();
                                                let write = write.clone();
                                                move |_| write(IndexBody::GroupRemove {
                                                    group: gid,
                                                    principal: p,
                                                    role: GroupRole::Member,
                                                    frontier: frontier(&ix, &keys_of(&ix, &p)),
                                                })
                                            },
                                            "Remove"
                                        }
                                    }
                                }
                            }
                            div { class: "flex gap-2",
                                select {
                                    "data-testid": "role-add-member",
                                    class: "flex-1 p-1 rounded bg-panel text-text text-sm",
                                    value: "{add_member}",
                                    oninput: move |e| add_member.set(e.value()),
                                    option { value: "", "Choose a member" }
                                    for (k, n) in members.clone() {
                                        option { key: "{k}", value: "{k}", "{n}" }
                                    }
                                }
                                button {
                                    "data-testid": "role-add-member-button",
                                    class: "px-3 py-1 rounded bg-panel hover:bg-surface-hover text-text text-sm",
                                    onclick: {
                                        let write = write.clone();
                                        move |_| {
                                            let Some(k) = bs58::decode(add_member()).into_vec().ok()
                                                .and_then(|b| <[u8; 32]>::try_from(b).ok())
                                                .and_then(|b| ed25519_dalek::VerifyingKey::from_bytes(&b).ok())
                                            else {
                                                return;
                                            };
                                            write(IndexBody::GroupAdd {
                                                group: gid,
                                                principal: Principal::Key(Key(k)),
                                                role: GroupRole::Member,
                                            });
                                            add_member.set(String::new());
                                        }
                                    },
                                    "Add member"
                                }
                            }
                            div { class: "space-y-1",
                                for (grant, text) in grants {
                                    div { key: "{short(&grant)}", "data-testid": "role-grant-item-{short(&grant)}", class: "flex items-center justify-between text-sm",
                                        span { class: "text-text", "{text}" }
                                        button {
                                            "data-testid": "role-grant-revoke",
                                            class: "text-xs text-text-muted hover:text-red-500",
                                            onclick: {
                                                let ix = ix.clone();
                                                let write = write.clone();
                                                move |_| write(IndexBody::GrantRevoke {
                                                    grant,
                                                    frontier: frontier(&ix, &keys_of(&ix, &Principal::Group(gid))),
                                                })
                                            },
                                            "Revoke"
                                        }
                                    }
                                }
                            }
                            div { class: "flex flex-wrap items-center gap-2 text-sm",
                                for p in ROLE_POWERS {
                                    label { key: "{power_slug(&p)}", class: "flex items-center gap-1 text-text",
                                        input {
                                            r#type: "checkbox",
                                            "data-testid": "role-grant-power-{power_slug(&p)}",
                                            checked: grant_powers.read().contains(&p),
                                            onchange: move |e| grant_powers.with_mut(|s| {
                                                if e.checked() { s.insert(p); } else { s.remove(&p); }
                                            }),
                                        }
                                        "{power_text(&p)}"
                                    }
                                }
                                select {
                                    "data-testid": "role-grant-category",
                                    class: "p-1 rounded bg-panel text-text",
                                    value: "{grant_category}",
                                    oninput: move |e| grant_category.set(e.value()),
                                    option { value: "", "The whole board" }
                                    for (id, name) in categories.clone() {
                                        option { key: "{super::id_string(&id)}", value: "{super::id_string(&id)}", "{name}" }
                                    }
                                }
                                button {
                                    "data-testid": "role-grant-button",
                                    class: "px-3 py-1 rounded bg-accent hover:bg-accent-hover text-text-inverse",
                                    onclick: {
                                        let write = write.clone();
                                        move |_| {
                                            let powers = grant_powers();
                                            if powers.is_empty() {
                                                return;
                                            }
                                            write(IndexBody::Grant {
                                                principal: Principal::Group(gid),
                                                powers,
                                                categories: super::parse_id(&grant_category()).into_iter().collect(),
                                            });
                                            grant_powers.set(BTreeSet::new());
                                        }
                                    },
                                    "Grant"
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
