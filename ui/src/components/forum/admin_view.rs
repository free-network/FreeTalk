//! Board administration: admins are the owner's deputies (ban authority over
//! the whole board, category editing). The owner adds and removes them here;
//! the same change is available per member as Deputize in the member modal.

use crate::components::app::{CURRENT_ROOM, EDIT_ROOM_MODAL, MEMBER_INFO_MODAL, ROOMS};
use crate::util::display_name::{display_nickname, UNKNOWN_MEMBER};
use dioxus::prelude::*;
use river_core::room_state::member::MemberId;

fn set_admin(member: MemberId, add: bool) {
    let Ok(Some(room)) = CURRENT_ROOM.try_read().map(|c| c.owner_key) else {
        return;
    };
    crate::util::defer(move || {
        let applied = ROOMS.with_mut(|rooms| {
            rooms
                .map
                .get_mut(&room)
                .is_some_and(|r| r.apply_deputy_change(member, add))
        });
        if applied {
            crate::components::app::mark_needs_sync(room);
        }
    });
}

#[component]
pub fn AdminView() -> Element {
    let mut adding = use_signal(|| false);

    crate::util::signal_guard::anchor();
    let key = match CURRENT_ROOM.try_read() {
        Ok(c) => c.owner_key,
        Err(_) => {
            crate::util::signal_guard::schedule_nudge();
            None
        }
    };
    let Some(key) = key else {
        return rsx! { p { class: "p-6 text-text-muted", "Select a board to manage admins" } };
    };
    let snapshot = match ROOMS.try_read() {
        Ok(rooms) => rooms.map.get(&key).map(|room| {
            let state = &room.room_state;
            let owner = MemberId::from(&room.owner_vk);
            let name = |id: MemberId| {
                state
                    .member_info
                    .canonical(id)
                    .map(|i| display_nickname(&i.member_info.preferred_nickname, &room.secrets))
                    .unwrap_or_else(|| UNKNOWN_MEMBER.to_string())
            };
            let admins: Vec<(MemberId, String)> = state
                .member_info
                .deputies_of(owner)
                .iter()
                .map(|id| (*id, name(*id)))
                .collect();
            let candidates: Vec<(MemberId, String)> = state
                .members
                .members
                .iter()
                .map(|m| m.member.id())
                .filter(|id| *id != owner && !admins.iter().any(|(a, _)| a == id))
                .map(|id| (id, name(id)))
                .collect();
            let bans: Vec<(MemberId, String, String)> = state
                .bans
                .0
                .iter()
                .map(|b| {
                    (
                        b.ban.banned_user,
                        name(b.ban.banned_user),
                        name(b.banned_by),
                    )
                })
                .collect();
            (room.is_self_owner(), admins, candidates, bans)
        }),
        Err(_) => {
            crate::util::signal_guard::schedule_nudge();
            None
        }
    };
    let Some((is_owner, admins, candidates, bans)) = snapshot else {
        return rsx! { p { class: "p-6 text-text-muted", "Board not loaded" } };
    };
    let open_member = |id: MemberId| {
        move |_| crate::util::defer(move || MEMBER_INFO_MODAL.with_mut(|m| m.member = Some(id)))
    };

    rsx! {
        div { class: "flex-1 overflow-y-auto", "data-testid": "admin-view",
            div { class: "max-w-3xl mx-auto p-6 space-y-8",
                h1 { class: "text-2xl font-bold text-text", "Board administration" }
                if is_owner {
                    div { class: "flex gap-3",
                        button {
                            "data-testid": "admin-board-settings",
                            class: "px-4 py-2 bg-surface hover:bg-surface-hover text-text rounded-lg",
                            onclick: move |_| crate::util::defer(move || EDIT_ROOM_MODAL.write().room = Some(key)),
                            "⚙ Board settings"
                        }
                        button {
                            "data-testid": "admin-add-button",
                            class: "px-4 py-2 bg-accent hover:bg-accent-hover text-text-inverse rounded-lg",
                            onclick: move |_| adding.set(!adding()),
                            "+ Add admin"
                        }
                    }
                }
                if adding() {
                    div { class: "bg-surface rounded-lg p-4 space-y-2", "data-testid": "admin-candidates",
                        if candidates.is_empty() {
                            p { class: "text-text-muted", "No members available to add." }
                        }
                        for (id, name) in candidates {
                            button {
                                key: "{id}",
                                "data-testid": "admin-candidate-item-{id}",
                                class: "w-full text-left px-3 py-2 rounded hover:bg-surface-hover text-text",
                                onclick: move |_| {
                                    set_admin(id, true);
                                    adding.set(false);
                                },
                                "{name}"
                            }
                        }
                    }
                }
                section {
                    h2 { class: "text-lg font-semibold text-text mb-3", "Admins" }
                    p { class: "text-sm text-text-muted mb-3",
                        "Admins can ban members anywhere on the board and edit categories. The owner always has these rights."
                    }
                    if admins.is_empty() {
                        p { class: "bg-surface rounded-lg p-4 text-text-muted", "No admins yet." }
                    }
                    for (id, name) in admins {
                        div { key: "{id}", "data-testid": "admin-item-{id}", class: "bg-surface rounded-lg p-3 mb-2 flex items-center justify-between",
                            div { class: "cursor-pointer min-w-0", onclick: open_member(id),
                                p { class: "text-text font-medium", "👑 {name}" }
                                p { class: "text-text-muted text-xs font-mono", "{id}" }
                            }
                            if is_owner {
                                button {
                                    "data-testid": "admin-remove-button",
                                    class: "text-sm text-text-muted hover:text-red-500",
                                    onclick: move |_| set_admin(id, false),
                                    "Remove"
                                }
                            }
                        }
                    }
                }
                section {
                    h2 { class: "text-lg font-semibold text-text mb-3", "Banned members" }
                    if bans.is_empty() {
                        p { class: "bg-surface rounded-lg p-4 text-text-muted", "No members have been banned." }
                    }
                    for (id, name, banned_by) in bans {
                        div { key: "{id}", "data-testid": "admin-ban-item-{id}", class: "bg-surface rounded-lg p-3 mb-2 flex items-center justify-between gap-3",
                            div { class: "cursor-pointer min-w-0", onclick: open_member(id),
                                p { class: "text-text font-medium", "{name}" }
                                p { class: "text-text-muted text-xs font-mono", "{id}" }
                            }
                            p { class: "text-right text-xs text-text-muted", "Banned by: {banned_by}" }
                        }
                    }
                }
                if !is_owner {
                    p { class: "bg-surface rounded-lg p-4 text-sm text-text-muted", "data-testid": "admin-owner-only-notice",
                        "Only the board owner can add or remove admins."
                    }
                }
                super::category_admin::CategoryLayoutEditor {}
                super::restricted_admin::RestrictedCategories {}
                super::archive_view::ArchiveAdmin {}
                crate::files::view::ImagesAdmin {}
                super::roles::RolesEditor {}
                super::reports::ReportQueue {}
                super::reports::ApprovalQueue {}
                super::reports::MemberNotes {}
                super::audit::RemovedPosts {}
                super::audit::ModerationLog {}
                super::index_panel::IndexPanel {}
            }
        }
    }
}
