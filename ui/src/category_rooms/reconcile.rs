//! The category room sync job (phase 5): what a restricted category's room
//! must change to follow the board index, as a pure function of the index's
//! authority view, the category room's state and the board room's bans
//! ([`plan`]), and how this client applies its part ([`apply`]).
//!
//! - **Invite**: a key in the category's access group (or an admin, or in
//!   its moderator group) that is not a member of the room gets a member
//!   record signed by the room owner, invited with its own board key, so
//!   the identity is the same in both rooms, and the room secret wrapped to
//!   it for every version this client holds (River's inactivity prune keeps
//!   a member who holds the current version's blob). Owner only: only the
//!   owner can wrap the secret, and a member without it would be pruned.
//! - **Remove**: a member who is no longer in the group is banned in the
//!   room (River has no plain removal), and the owner rotates the room
//!   secret. River then drops their messages. River has no unban, so a key
//!   removed this way cannot be invited again (shown as blocked).
//! - **Copy ban**: a member the board room bans is banned in the category
//!   room too.
//! - **Deputies**: the board's admins and the moderator group's members
//!   who are in the room are the room owner's deputies, nobody else. Owner
//!   only: the deputies are the owner's own member record.
//!
//! Admins who are deputies of the room may remove and copy bans (River lets
//! deputies ban); everything else waits for the owner's client. Every rule
//! compares with the room first, so running it again changes nothing, and
//! two clients running it at once write records River merges (the member
//! and secret records are deterministic; two bans of one member are one
//! effective ban).

use std::collections::BTreeSet;

use ed25519_dalek::{SigningKey, VerifyingKey};
use freenet_scaffold::ComposableState;
use river_core::room_state::ban::{AuthorizedUserBan, UserBan};
use river_core::room_state::member::{AuthorizedMember, Member, MemberId, MembersDelta};
use river_core::room_state::secret::SecretsDelta;
use river_core::room_state::{ChatRoomParametersV1, ChatRoomStateV1Delta};

use crate::room_data::RoomData;

// The plan is shared with riverctl's headless sync job (`freetalk-client`);
// this module applies it to the app's `RoomData`.
pub use freetalk_client::reconcile::{plan, Blocked, Plan, SyncAction};

/// The member ids the board room's bans remove (River's enforced bans).
pub fn board_bans(board: &RoomData) -> BTreeSet<MemberId> {
    freetalk_client::reconcile::board_bans(&board.room_state, &board.owner_vk)
}

/// Applies `actions` to the category room `room` with `sk` (the room
/// owner's derived key, or a deputy's board key). Returns how many took
/// effect. The caller marks the room for sync.
pub fn apply(
    room: &mut RoomData,
    sk: &SigningKey,
    actions: &[SyncAction],
) -> Result<usize, String> {
    let params = ChatRoomParametersV1 {
        owner: room.owner_vk,
    };
    let owner_id = MemberId::from(&room.owner_vk);
    let me = MemberId::from(&sk.verifying_key());
    let is_owner = sk.verifying_key() == room.owner_vk;
    let mut done = 0;

    // Bans first, so a rotation below leaves the banned out.
    let now = crate::util::get_current_system_time();
    let mut bans = Vec::new();
    let mut removed = false;
    for a in actions {
        let target = match a {
            SyncAction::Remove(k) => {
                removed = true;
                MemberId::from(&k.0)
            }
            SyncAction::CopyBan(id) => *id,
            _ => continue,
        };
        bans.push(AuthorizedUserBan::new(
            UserBan {
                owner_member_id: owner_id,
                banned_at: now.into(),
                banned_user: target,
            },
            me,
            sk,
        ));
    }
    if !bans.is_empty() {
        let n = bans.len();
        apply_delta(
            room,
            &params,
            ChatRoomStateV1Delta {
                bans: Some(bans),
                ..Default::default()
            },
        )?;
        done += n;
        if removed && is_owner && room.is_private() {
            let captured = room.room_state.clone();
            if let Ok(secrets) = room.rotate_secret() {
                room.room_state
                    .apply_delta(
                        &captured,
                        &params,
                        &Some(ChatRoomStateV1Delta {
                            secrets: Some(secrets),
                            ..Default::default()
                        }),
                    )
                    .map_err(|e| format!("rotation not applied: {e:?}"))?;
            }
        }
    }

    if is_owner {
        let invites: Vec<VerifyingKey> = actions
            .iter()
            .filter_map(|a| match a {
                SyncAction::Invite(k) => Some(k.0),
                _ => None,
            })
            .collect();
        if !invites.is_empty() {
            let members: Vec<AuthorizedMember> = invites
                .iter()
                .map(|vk| {
                    AuthorizedMember::new(
                        Member {
                            owner_member_id: owner_id,
                            invited_by: owner_id,
                            member_vk: *vk,
                        },
                        sk,
                    )
                })
                .collect();
            let secrets = wrapped_secrets(room, sk, &invites);
            apply_delta(
                room,
                &params,
                ChatRoomStateV1Delta {
                    members: Some(MembersDelta::new(members)),
                    secrets,
                    ..Default::default()
                },
            )?;
            done += invites.len();
        }
        for a in actions {
            let (target, add) = match a {
                SyncAction::AddDeputy(id) => (*id, true),
                SyncAction::RemoveDeputy(id) => (*id, false),
                _ => continue,
            };
            if room.apply_deputy_change(target, add) {
                done += 1;
            }
        }
    }
    room.rebuild_private_actions_state();
    Ok(done)
}

fn apply_delta(
    room: &mut RoomData,
    params: &ChatRoomParametersV1,
    delta: ChatRoomStateV1Delta,
) -> Result<(), String> {
    let parent = room.room_state.clone();
    room.room_state
        .apply_delta(&parent, params, &Some(delta))
        .map_err(|e| format!("{e:?}"))
}

/// The room secret of every version this client holds, wrapped to each of
/// `invitees` (owner-signed blobs). `None` for a public room.
fn wrapped_secrets(
    room: &RoomData,
    sk: &SigningKey,
    invitees: &[VerifyingKey],
) -> Option<SecretsDelta> {
    freetalk_client::reconcile::wrapped_secrets(
        &room.room_state,
        &room.owner_vk,
        &room.secrets,
        sk,
        invitees,
    )
}
