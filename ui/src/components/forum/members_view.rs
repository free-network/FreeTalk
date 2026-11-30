//! The board's members as a forum page: your own card first, then the owner
//! and admins, then everyone else, as cards with their badges, inviter and post count.
//! Clicking a member opens River's member modal (ban, deputize, DM, ...).

use crate::components::app::{CURRENT_ROOM, MEMBER_INFO_MODAL, ROOMS};
use crate::components::conversation::avatar::avatar_style;
use crate::components::icons::{line_icon, EXPORT_ICON_PATH, INVITE_ICON_PATH};
use crate::components::members::board_roster::{
    board_roster, roster_marker, RosterModals, RosterRow,
};
use dioxus::prelude::*;
use river_core::room_state::member::MemberId;
use std::collections::HashMap;

const ROLE_PILL: &str = "flex-shrink-0 text-xs px-2 py-0.5 rounded-full bg-accent/15 text-accent";

#[component]
fn MemberCard(row: RosterRow, posts: usize) -> Element {
    let id = row.member_id;
    let avatar_class = format!(
        "msg-avatar w-12 h-12{}{}",
        if row.avatar_hue.is_some() {
            " msg-avatar-hued"
        } else {
            ""
        },
        if row.is_self { " msg-avatar-self" } else { "" },
    );
    let owner_tooltip = row
        .tags
        .iter()
        .find(|t| t.glyph == "👑")
        .map(|t| t.tooltip.clone())
        .unwrap_or_default();
    rsx! {
        li { "data-testid": "member-item-{id}",
            button {
                class: "w-full text-left bg-panel rounded-xl border border-border shadow-sm p-4 hover:border-accent/50 transition-colors flex items-center gap-4 min-w-0",
                title: "Member ID: {id}",
                onclick: move |_| crate::util::defer(move || MEMBER_INFO_MODAL.with_mut(|m| m.member = Some(id))),
                span {
                    "aria-hidden": "true",
                    class: "{avatar_class}",
                    style: "--avatar-size: 48px; {avatar_style(row.avatar_hue).unwrap_or_default()}",
                    "{row.initials}"
                }
                div { class: "flex-1 min-w-0",
                    div { class: "flex items-center gap-2 min-w-0",
                        // Plain text node: nicknames are attacker-controlled (freenet/river#227).
                        span { "data-testid": "member-name", class: "font-semibold text-text truncate min-w-0", "{row.nickname}" }
                        // The owner's pill is River's owner tag (`member-list-owner`).
                        if row.is_owner {
                            span {
                                "data-testid": "member-list-owner",
                                class: "{ROLE_PILL}",
                                title: "{owner_tooltip}",
                                "aria-label": "{owner_tooltip}",
                                "👑 Owner"
                            }
                        } else if row.is_admin {
                            span { class: "{ROLE_PILL}", "👑 Admin" }
                        }
                    }
                    div { class: "flex items-center gap-2 mt-1 text-sm text-text-muted",
                        span { class: "inline-flex items-center gap-1.5 flex-shrink-0",
                            for tag in row.tags.iter().filter(|t| t.glyph != "👑") {
                                span {
                                    "data-testid": "{tag.test_id}",
                                    class: "member-icon inline-flex items-center",
                                    title: "{tag.tooltip}",
                                    "aria-label": "{tag.tooltip}",
                                    {roster_marker(tag.glyph)}
                                }
                            }
                        }
                        if let Some(by) = row.invited_by.clone() {
                            span { class: "truncate", "Invited by {by}" }
                        }
                        span { class: "ml-auto flex-shrink-0 tabular-nums", "data-testid": "member-post-count",
                            if posts == 1 { "1 post" } else { "{posts} posts" }
                        }
                    }
                }
            }
        }
    }
}

#[component]
pub fn MembersView() -> Element {
    let invite = use_signal(|| false);
    let export = use_signal(|| false);
    let mut query = use_signal(String::new);

    crate::util::signal_guard::anchor();
    let key = match CURRENT_ROOM.try_read() {
        Ok(c) => c.owner_key,
        Err(_) => {
            crate::util::signal_guard::schedule_nudge();
            None
        }
    };
    let roster = match ROOMS.try_read() {
        Ok(rooms) => key.and_then(|k| rooms.map.get(&k)).map(board_roster),
        Err(_) => {
            crate::util::signal_guard::schedule_nudge();
            None
        }
    };
    let Some(roster) = roster else {
        return rsx! { p { class: "p-6 text-text-muted", "Loading members…" } };
    };
    let posts: HashMap<MemberId, usize> = super::current_board()
        .map(|b| {
            let mut n = HashMap::new();
            for m in b.messages.iter().filter(|m| !m.is_category()) {
                *n.entry(m.author_id).or_insert(0) += 1;
            }
            n
        })
        .unwrap_or_default();
    let total = roster.len();
    let needle = query.read().trim().to_lowercase();
    let (mine, rest): (Vec<RosterRow>, Vec<RosterRow>) = roster
        .into_iter()
        .filter(|r| needle.is_empty() || r.nickname.to_lowercase().contains(&needle))
        .partition(|r| r.is_self);
    let (staff, others): (Vec<RosterRow>, Vec<RosterRow>) =
        rest.into_iter().partition(|r| r.is_owner || r.is_admin);
    let no_match = mine.is_empty() && staff.is_empty() && others.is_empty();

    rsx! {
        div { class: "flex-1 overflow-y-auto", "data-testid": "forum-members-view",
            div { class: "max-w-4xl mx-auto px-4 py-6 space-y-6",
                div { class: "bg-panel rounded-xl border border-border shadow-sm p-6 flex flex-wrap items-center gap-4",
                    div { class: "flex-1 min-w-0",
                        h1 { class: "text-2xl font-bold text-text", "👥 Members" }
                        p { class: "text-text-muted", "{total} on this board" }
                    }
                    button {
                        "data-testid": "invite-member-button",
                        class: "px-4 py-2.5 bg-accent hover:bg-accent-hover text-text-inverse font-medium rounded-xl",
                        onclick: move |_| { let mut i = invite; i.set(true) },
                        span { class: "inline-flex items-center gap-2",
                            {line_icon(INVITE_ICON_PATH, 18)}
                            "Invite someone"
                        }
                    }
                    button {
                        "data-testid": "export-id-button",
                        class: "px-4 py-2.5 bg-surface hover:bg-surface-hover text-text font-medium rounded-xl",
                        onclick: move |_| { let mut e = export; e.set(true) },
                        span { class: "inline-flex items-center gap-2",
                            {line_icon(EXPORT_ICON_PATH, 16)}
                            "Export ID"
                        }
                    }
                    input {
                        "data-testid": "member-search-input",
                        class: "w-full px-4 py-2.5 bg-surface border border-border rounded-xl text-base text-text",
                        r#type: "search",
                        placeholder: "Search members",
                        "aria-label": "Search members by name",
                        value: "{query}",
                        oninput: move |e| query.set(e.value()),
                    }
                }
                div { "data-testid": "member-search-status", role: "status", class: "sr-only",
                    if no_match { "No matching members" }
                }
                if no_match {
                    p { class: "text-text-muted", "No matching members" }
                }
                div { "data-testid": "member-list", class: "space-y-6",
                // Your own card, first (freenet/river#584) and nowhere else.
                if !mine.is_empty() {
                    section {
                        h2 { class: "text-lg font-semibold text-text-muted mb-3", "You" }
                        ul { class: "grid grid-cols-1 md:grid-cols-2 gap-3", "data-testid": "member-list-you",
                            for row in mine {
                                MemberCard { key: "{row.member_id}", posts: posts.get(&row.member_id).copied().unwrap_or(0), row: row.clone() }
                            }
                        }
                    }
                }
                if !staff.is_empty() {
                    section {
                        h2 { class: "text-lg font-semibold text-text-muted mb-3", "Owner & admins" }
                        ul { class: "grid grid-cols-1 md:grid-cols-2 gap-3", "data-testid": "member-list-staff",
                            for row in staff {
                                MemberCard { key: "{row.member_id}", posts: posts.get(&row.member_id).copied().unwrap_or(0), row: row.clone() }
                            }
                        }
                    }
                }
                if !others.is_empty() {
                    section {
                        h2 { class: "text-lg font-semibold text-text-muted mb-3", "Members" }
                        ul { class: "grid grid-cols-1 md:grid-cols-2 gap-3", "data-testid": "member-list-members",
                            for row in others {
                                MemberCard { key: "{row.member_id}", posts: posts.get(&row.member_id).copied().unwrap_or(0), row: row.clone() }
                            }
                        }
                    }
                }
                }
            }
        }
        RosterModals { invite, export }
    }
}
