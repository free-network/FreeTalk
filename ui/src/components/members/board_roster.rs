//! FreeTalk: the member roster as data, for the forum's members page.
//!
//! A child of `members` so it builds rows with exactly the helpers the
//! sidebar `MemberList` uses (invite-tree / deputy ordering, the viewer-
//! relative 🛡 badge, the ⚠ impersonation warning, own row first) without
//! making them public or duplicating them.

use super::{
    build_deputizers_of, deputy_badges_for_viewer, deputy_display_order, did_you_invite_member,
    impersonation_checker_for_viewer, impersonation_warning_for_display, is_in_your_network,
    is_member_sponsor, member_display_parts, member_marker, pin_self_to_top, privilege_in_view,
    viewer_relevant_deputizer_set, MemberDisplay,
};
use crate::room_data::RoomData;
use crate::util::display_name::{display_nickname, UNKNOWN_MEMBER};
use dioxus::prelude::*;
use river_core::room_state::member::MemberId;
use river_core::room_state::ChatRoomParametersV1;
use std::collections::HashSet;

/// One badge on a roster row: the same glyph, tooltip and test id as the
/// sidebar's.
#[derive(Clone, PartialEq)]
pub(crate) struct RosterTag {
    pub glyph: &'static str,
    pub tooltip: String,
    pub test_id: &'static str,
}

#[derive(Clone, PartialEq)]
pub(crate) struct RosterRow {
    pub member_id: MemberId,
    pub nickname: String,
    pub initials: String,
    pub avatar_hue: Option<u16>,
    pub is_self: bool,
    pub is_owner: bool,
    /// One of the owner's deputies (a FreeTalk admin)
    pub is_admin: bool,
    pub invited_by: Option<String>,
    pub tags: Vec<RosterTag>,
}

/// The roster of `room`, in the sidebar's order, own row first.
pub(crate) fn board_roster(room: &RoomData) -> Vec<RosterRow> {
    let state = &room.room_state;
    let owner_vk = room.owner_vk;
    let owner_id: MemberId = owner_vk.into();
    let self_id = room.self_member_id();
    let members = &state.members;
    let member_info = &state.member_info;
    let secrets = &room.secrets;
    let params = ChatRoomParametersV1 { owner: owner_vk };
    crate::avatar_salt::ensure_avatar_salt(owner_vk.to_bytes());
    let salt = crate::avatar_salt::salt_for_render(&owner_vk.to_bytes());

    let name_of = |id: MemberId| {
        member_info
            .canonical(id)
            .map(|mi| display_nickname(&mi.member_info.preferred_nickname, secrets))
            .unwrap_or_else(|| UNKNOWN_MEMBER.to_string())
    };
    let deputizers_of = build_deputizers_of(member_info);
    let viewer_relevant = match self_id {
        Some(me) => viewer_relevant_deputizer_set(members, owner_id, me),
        None => HashSet::new(),
    };
    let deputy_badges = match self_id {
        Some(me) => deputy_badges_for_viewer(members, member_info, secrets, owner_id, me),
        None => Default::default(),
    };
    let impersonation =
        impersonation_checker_for_viewer(member_info, secrets, owner_id, &deputy_badges);
    let admins = member_info.deputies_of(owner_id);

    let mut rows: Vec<(RosterRow, MemberId)> =
        deputy_display_order(owner_id, members, &deputizers_of, &viewer_relevant)
            .into_iter()
            .map(|member_id| {
                let is_owner = member_id == owner_id;
                let nickname = name_of(member_id);
                let display = MemberDisplay {
                    impersonation: impersonation_warning_for_display(
                        &impersonation,
                        member_id,
                        &nickname,
                        privilege_in_view(member_id, owner_id, &deputy_badges),
                    ),
                    nickname,
                    _member_id: member_id,
                    is_owner,
                    is_self: Some(member_id) == self_id,
                    invited_you: self_id
                        .is_some_and(|me| members.is_inviter_of(member_id, me, &params)),
                    sponsored_you: !is_owner
                        && self_id
                            .is_some_and(|me| is_member_sponsor(member_id, members, me, &params)),
                    invited_by_you: !is_owner
                        && self_id.is_some_and(|me| did_you_invite_member(member_id, members, me)),
                    in_your_network: !is_owner
                        && self_id.is_some_and(|me| is_in_your_network(member_id, members, me)),
                    deputy_badge: deputy_badges.get(&member_id).cloned(),
                };
                let parts = member_display_parts(&display);
                let invited_by = members
                    .members
                    .iter()
                    .find(|m| m.member.id() == member_id)
                    .map(|m| name_of(m.member.invited_by));
                let avatar_hue = salt.as_ref().and_then(|salt| {
                    crate::components::conversation::avatar::member_vk_bytes(
                        state, &owner_vk, member_id,
                    )
                    .map(|vk| crate::components::conversation::avatar::display_hue(salt, &vk))
                });
                let row = RosterRow {
                    member_id,
                    nickname: parts.nickname,
                    initials: parts.initials,
                    avatar_hue,
                    is_self: parts.is_self,
                    is_owner,
                    is_admin: admins.contains(&member_id),
                    invited_by: if is_owner { None } else { invited_by },
                    tags: parts
                        .tags
                        .into_iter()
                        .map(|t| RosterTag {
                            glyph: t.glyph,
                            tooltip: t.tooltip,
                            test_id: t.test_id,
                        })
                        .collect(),
                };
                (row, member_id)
            })
            .collect();
    if let Some(me) = self_id {
        pin_self_to_top(&mut rows, me);
    }
    rows.into_iter().map(|(row, _)| row).collect()
}

/// A roster badge's icon, as the sidebar draws it.
pub(crate) fn roster_marker(glyph: &str) -> Element {
    member_marker(glyph)
}

/// River's invite and export-identity modals, for the members page.
#[component]
pub(crate) fn RosterModals(invite: Signal<bool>, export: Signal<bool>) -> Element {
    rsx! {
        super::InviteMemberModal { is_active: invite }
        super::ExportIdentityModal { is_active: export }
    }
}
