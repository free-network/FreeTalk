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
use freetalk_index_core::{AuthorityView, Key};
use river_core::room_state::ban::{AuthorizedUserBan, UserBan};
use river_core::room_state::member::{AuthorizedMember, Member, MemberId, MembersDelta};
use river_core::room_state::message::MessageId;
use river_core::room_state::secret::{
    AuthorizedEncryptedSecretForMember, EncryptedSecretForMemberV1, SecretsDelta,
};
use river_core::room_state::{ChatRoomParametersV1, ChatRoomStateV1, ChatRoomStateV1Delta};

use crate::room_data::RoomData;

/// One change the room needs.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum SyncAction {
    /// Invite this board key (it is in the access group, or an admin, or a
    /// category moderator).
    Invite(Key),
    /// Ban this member: no longer in the access group.
    Remove(Key),
    /// Ban this member id: the board room bans it.
    CopyBan(MemberId),
    /// Make this member a deputy of the room.
    AddDeputy(MemberId),
    /// This member is no longer an admin or a category moderator.
    RemoveDeputy(MemberId),
}

impl SyncAction {
    /// What it does, in words for the admin view.
    pub fn describe(&self, name: &dyn Fn(MemberId) -> String) -> String {
        match self {
            SyncAction::Invite(k) => format!("Invite {}", name(MemberId::from(&k.0))),
            SyncAction::Remove(k) => format!(
                "Remove {} (removed from access, waiting for sync)",
                name(MemberId::from(&k.0))
            ),
            SyncAction::CopyBan(id) => format!("Ban {} (banned on the board)", name(*id)),
            SyncAction::AddDeputy(id) => format!("Make {} a moderator of the room", name(*id)),
            SyncAction::RemoveDeputy(id) => {
                format!("{} is no longer a moderator of the room", name(*id))
            }
        }
    }

    /// Whether only the room owner can do it (the others: also a deputy).
    pub fn owner_only(&self) -> bool {
        matches!(
            self,
            SyncAction::Invite(_) | SyncAction::AddDeputy(_) | SyncAction::RemoveDeputy(_)
        )
    }
}

/// A change the room cannot take.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Blocked {
    pub key: Key,
    pub why: &'static str,
}

/// What the room needs, and what cannot be done.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Plan {
    pub actions: Vec<SyncAction>,
    pub blocked: Vec<Blocked>,
}

impl Plan {
    /// The actions `me` may apply: all for the room owner, the bans for a
    /// deputy, none otherwise.
    pub fn doable_by(
        &self,
        me: &VerifyingKey,
        room_owner: &VerifyingKey,
        deputy: bool,
    ) -> Vec<SyncAction> {
        let owner = me == room_owner;
        self.actions
            .iter()
            .filter(|a| owner || (deputy && !a.owner_only()))
            .cloned()
            .collect()
    }
}

/// The member ids the board room's bans remove (River's enforced bans).
pub fn board_bans(board: &RoomData) -> BTreeSet<MemberId> {
    let s = &board.room_state;
    s.members
        .banned_member_ids(
            &s.ban_evidence,
            &s.bans,
            &s.member_info,
            &board.parameters(),
        )
        .into_iter()
        .collect()
}

/// What `category`'s room (`state`, owned by `room_owner`) must change to
/// follow `view`. `board_bans`: the ids the board room bans.
pub fn plan(
    view: &AuthorityView,
    category: &MessageId,
    room_owner: &VerifyingKey,
    state: &ChatRoomStateV1,
    board_bans: &BTreeSet<MemberId>,
) -> Plan {
    let mut out = Plan::default();
    let owner_id = MemberId::from(room_owner);
    let wanted: BTreeSet<Key> = view
        .category_room_members(category)
        .into_iter()
        .filter(|k| !board_bans.contains(&MemberId::from(&k.0)) && k.0 != *room_owner)
        .collect();
    let members: BTreeSet<Key> = state
        .members
        .members
        .iter()
        .map(|m| Key(m.member.member_vk))
        .filter(|k| k.0 != *room_owner)
        .collect();
    let banned_here: BTreeSet<MemberId> = state.bans.0.iter().map(|b| b.ban.banned_user).collect();
    for k in &wanted {
        let id = MemberId::from(&k.0);
        if members.contains(k) {
            continue;
        }
        if banned_here.contains(&id) {
            out.blocked.push(Blocked {
                key: *k,
                why: "banned in the category's room earlier; River has no unban",
            });
        } else {
            out.actions.push(SyncAction::Invite(*k));
        }
    }
    for k in members.difference(&wanted) {
        let id = MemberId::from(&k.0);
        if banned_here.contains(&id) {
            continue; // already banned; River drops them
        }
        if board_bans.contains(&id) {
            out.actions.push(SyncAction::CopyBan(id));
        } else {
            out.actions.push(SyncAction::Remove(*k));
        }
    }
    for id in board_bans {
        let member = members.iter().any(|k| MemberId::from(&k.0) == *id);
        if !member && !banned_here.contains(id) && *id != owner_id {
            out.actions.push(SyncAction::CopyBan(*id));
        }
    }
    // Deputies: the wanted ones among the members the room keeps.
    let staying: BTreeSet<MemberId> = members
        .intersection(&wanted)
        .chain(wanted.iter())
        .map(|k| MemberId::from(&k.0))
        .collect();
    let want_deputies: BTreeSet<MemberId> = view
        .category_room_deputies(category)
        .iter()
        .map(|k| MemberId::from(&k.0))
        .filter(|id| staying.contains(id) && !banned_here.contains(id))
        .collect();
    let deputies: BTreeSet<MemberId> = state
        .member_info
        .deputies_of(owner_id)
        .iter()
        .copied()
        .collect();
    for id in want_deputies.difference(&deputies) {
        out.actions.push(SyncAction::AddDeputy(*id));
    }
    for id in deputies.difference(&want_deputies) {
        out.actions.push(SyncAction::RemoveDeputy(*id));
    }
    out.actions.sort();
    out.actions.dedup();
    out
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
    if !room.is_private() {
        return None;
    }
    let mut blobs = Vec::new();
    let mut versions: Vec<(&u32, &[u8; 32])> = room.secrets.iter().collect();
    versions.sort();
    for vk in invitees {
        let id = MemberId::from(vk);
        for (version, secret) in &versions {
            let held = room
                .room_state
                .secrets
                .encrypted_secrets
                .iter()
                .any(|s| s.secret.member_id == id && s.secret.secret_version == **version);
            if held {
                continue;
            }
            let (ciphertext, nonce, ephemeral) =
                crate::util::ecies::encrypt_secret_for_member(secret, vk);
            blobs.push(AuthorizedEncryptedSecretForMember::new(
                EncryptedSecretForMemberV1 {
                    member_id: id,
                    secret_version: **version,
                    ciphertext,
                    nonce,
                    sender_ephemeral_public_key: ephemeral.to_bytes(),
                    provider: MemberId::from(&room.owner_vk),
                },
                sk,
            ));
        }
    }
    (!blobs.is_empty()).then_some(SecretsDelta {
        current_version: None,
        new_versions: Vec::new(),
        new_encrypted_secrets: blobs,
    })
}
