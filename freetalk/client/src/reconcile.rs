//! The category room sync job (phase 5): what a restricted category's room
//! must change to follow the board index, as a pure function of the index's
//! authority view, the category room's state and the board room's bans
//! ([`plan`]), and the River deltas that carry it out ([`deltas`]).
//! Shared by the UI (`ui/src/category_rooms/reconcile.rs`, which applies
//! the plan to its `RoomData`) and riverctl's headless sync job.
//!
//! - **Invite**: a key in the category's access group (or an admin, or in
//!   its moderator group) that is not a member of the room gets a member
//!   record signed by the room owner, invited with its own board key, so
//!   the identity is the same in both rooms, and the room secret wrapped to
//!   it for every version the client holds (River's inactivity prune keeps
//!   a member who holds the current version's blob). Owner only.
//! - **Remove**: a member who is no longer in the group is banned in the
//!   room (River has no plain removal), and the owner rotates the room
//!   secret. River has no unban, so a key removed this way cannot be
//!   invited again (shown as blocked).
//! - **Copy ban**: a member the board room bans is banned in the category
//!   room too.
//! - **Deputies**: the board's admins and the moderator group's members
//!   who are in the room are the room owner's deputies, nobody else. Owner
//!   only.
//!
//! Admins who are deputies of the room may remove and copy bans; everything
//! else waits for the owner's client. Every rule compares with the room
//! first, so running it again changes nothing, and two clients running it
//! at once write records River merges (member and secret records are
//! deterministic; two bans of one member are one effective ban).

use std::collections::{BTreeSet, HashMap};
use std::time::SystemTime;

use ed25519_dalek::{SigningKey, VerifyingKey};
use freenet_scaffold::ComposableState;
use freetalk_index_core::{AuthorityView, Key};
use river_core::room_state::ban::{AuthorizedUserBan, UserBan};
use river_core::room_state::member::{AuthorizedMember, Member, MemberId, MembersDelta};
use river_core::room_state::member_info::{AuthorizedMemberInfo, MemberInfo, MAX_DEPUTIES};
use river_core::room_state::message::MessageId;
use river_core::room_state::privacy::{PrivacyMode, RoomCipherSpec};
use river_core::room_state::secret::{
    AuthorizedEncryptedSecretForMember, AuthorizedSecretVersionRecord, EncryptedSecretForMemberV1,
    SecretVersionRecordV1, SecretsDelta,
};
use river_core::room_state::{ChatRoomParametersV1, ChatRoomStateV1, ChatRoomStateV1Delta};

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

/// The member ids a board room's bans remove (River's enforced bans).
pub fn board_bans(state: &ChatRoomStateV1, owner: &VerifyingKey) -> BTreeSet<MemberId> {
    state
        .members
        .banned_member_ids(
            &state.ban_evidence,
            &state.bans,
            &state.member_info,
            &ChatRoomParametersV1 { owner: *owner },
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

/// The room secret of every version in `secrets`, wrapped to each of
/// `invitees` that does not hold that version yet (blobs signed by `sk`,
/// the room owner's key). `None` for a public room or when nothing is
/// missing.
pub fn wrapped_secrets(
    state: &ChatRoomStateV1,
    owner_vk: &VerifyingKey,
    secrets: &HashMap<u32, [u8; 32]>,
    sk: &SigningKey,
    invitees: &[VerifyingKey],
) -> Option<SecretsDelta> {
    if state.configuration.configuration.privacy_mode != PrivacyMode::Private {
        return None;
    }
    let mut blobs = Vec::new();
    let mut versions: Vec<(&u32, &[u8; 32])> = secrets.iter().collect();
    versions.sort();
    for vk in invitees {
        let id = MemberId::from(vk);
        for (version, secret) in &versions {
            let held = state
                .secrets
                .encrypted_secrets
                .iter()
                .any(|s| s.secret.member_id == id && s.secret.secret_version == **version);
            if held {
                continue;
            }
            let (ciphertext, nonce, ephemeral) =
                river_core::ecies::encrypt_secret_for_member(secret, vk);
            blobs.push(AuthorizedEncryptedSecretForMember::new(
                EncryptedSecretForMemberV1 {
                    member_id: id,
                    secret_version: **version,
                    ciphertext,
                    nonce,
                    sender_ephemeral_public_key: ephemeral.to_bytes(),
                    provider: MemberId::from(owner_vk),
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

/// The room owner's rotation to the next secret version, as River's own
/// rotations do it: the secret derived from the owner's key
/// (`derive_room_secret`, so the owner's devices and the chat delegate
/// converge on the same bytes) and wrapped to every member the room keeps
/// (`build_rotation_encrypted_secrets`, which back-fills older versions).
/// Returns the delta and the new secret.
pub fn rotation(
    state: &ChatRoomStateV1,
    owner_sk: &SigningKey,
    now: SystemTime,
) -> Result<(SecretsDelta, u32, [u8; 32]), String> {
    let owner_vk = owner_sk.verifying_key();
    if state.configuration.configuration.privacy_mode != PrivacyMode::Private {
        return Err("a public room has no secret to rotate".into());
    }
    let current = state.secrets.current_version;
    let new_version = current
        .checked_add(1)
        .ok_or("the secret version is at its maximum")?;
    let new_secret = river_core::key_derivation::derive_room_secret(
        &owner_sk.to_bytes(),
        &owner_vk,
        new_version,
    );
    let record = AuthorizedSecretVersionRecord::new(
        SecretVersionRecordV1 {
            version: new_version,
            cipher_spec: RoomCipherSpec::Aes256Gcm,
            created_at: now.into(),
        },
        owner_sk,
    );
    let owner_id = MemberId::from(&owner_vk);
    let banned = board_bans(state, &owner_vk);
    let members: Vec<(MemberId, VerifyingKey)> = state
        .members
        .members
        .iter()
        .map(|m| (m.member.id(), m.member.member_vk))
        .filter(|(id, _)| !banned.contains(id) && *id != owner_id)
        .collect();
    let blobs = river_core::room_state::secret::build_rotation_encrypted_secrets(
        owner_sk,
        &owner_vk,
        owner_id,
        new_version,
        &new_secret,
        &members,
        &state.secrets.encrypted_secrets,
    )?;
    Ok((
        SecretsDelta {
            current_version: Some(new_version),
            new_versions: vec![record],
            new_encrypted_secrets: blobs,
        },
        new_version,
        new_secret,
    ))
}

/// The owner's own member info with `add` made deputies and `remove` no
/// longer, at the next version; `None` when nothing changes or the room
/// holds no member info for the owner.
pub fn deputies_update(
    state: &ChatRoomStateV1,
    owner_sk: &SigningKey,
    add: &[MemberId],
    remove: &[MemberId],
) -> Option<AuthorizedMemberInfo> {
    let owner_id = MemberId::from(&owner_sk.verifying_key());
    let current = state.member_info.canonical(owner_id)?;
    let mut deputies = current.member_info.deputies.clone();
    let before = deputies.clone();
    deputies.retain(|d| !remove.contains(d));
    for id in add {
        if !deputies.contains(id) && deputies.len() < MAX_DEPUTIES {
            deputies.push(*id);
        }
    }
    if deputies == before {
        return None;
    }
    Some(AuthorizedMemberInfo::new_with_member_key(
        MemberInfo {
            member_id: owner_id,
            version: current.member_info.version + 1,
            preferred_nickname: current.member_info.preferred_nickname.clone(),
            deputies,
        },
        owner_sk,
    ))
}

/// The River deltas that apply `actions` to a category room, in order:
/// bans; the owner's rotation when a member was removed from a private
/// room; invites with their wrapped secrets; the owner's deputies. `sk` is
/// the room owner's (derived) key, or a deputy's board key (bans only:
/// [`Plan::doable_by`]). `secrets`: the room secrets `sk` holds, updated
/// with a rotation's new one. Each delta is checked against a local copy
/// first, so an `Err` means River would refuse it.
pub fn deltas(
    state: &ChatRoomStateV1,
    owner_vk: &VerifyingKey,
    secrets: &mut HashMap<u32, [u8; 32]>,
    sk: &SigningKey,
    actions: &[SyncAction],
    now: SystemTime,
) -> Result<Vec<ChatRoomStateV1Delta>, String> {
    let params = ChatRoomParametersV1 { owner: *owner_vk };
    let owner_id = MemberId::from(owner_vk);
    let me = MemberId::from(&sk.verifying_key());
    let is_owner = sk.verifying_key() == *owner_vk;
    let mut work = state.clone();
    let mut out = Vec::new();
    let mut push = |work: &mut ChatRoomStateV1, d: ChatRoomStateV1Delta| -> Result<(), String> {
        let parent = work.clone();
        work.apply_delta(&parent, &params, &Some(d.clone()))
            .map_err(|e| format!("{e:?}"))?;
        out.push(d);
        Ok(())
    };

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
        push(
            &mut work,
            ChatRoomStateV1Delta {
                bans: Some(bans),
                ..Default::default()
            },
        )?;
        if removed && is_owner {
            if let Ok((rot, version, secret)) = rotation(&work, sk, now) {
                push(
                    &mut work,
                    ChatRoomStateV1Delta {
                        secrets: Some(rot),
                        ..Default::default()
                    },
                )?;
                secrets.insert(version, secret);
            }
        }
    }
    if !is_owner {
        return Ok(out);
    }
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
        let wrapped = wrapped_secrets(&work, owner_vk, secrets, sk, &invites);
        push(
            &mut work,
            ChatRoomStateV1Delta {
                members: Some(MembersDelta::new(members)),
                secrets: wrapped,
                ..Default::default()
            },
        )?;
    }
    let add: Vec<MemberId> = actions
        .iter()
        .filter_map(|a| match a {
            SyncAction::AddDeputy(id) => Some(*id),
            _ => None,
        })
        .collect();
    let remove: Vec<MemberId> = actions
        .iter()
        .filter_map(|a| match a {
            SyncAction::RemoveDeputy(id) => Some(*id),
            _ => None,
        })
        .collect();
    if let Some(info) = deputies_update(&work, sk, &add, &remove) {
        push(
            &mut work,
            ChatRoomStateV1Delta {
                member_info: Some(vec![info]),
                ..Default::default()
            },
        )?;
    }
    Ok(out)
}
