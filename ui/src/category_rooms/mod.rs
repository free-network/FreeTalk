//! FreeTalk phase 5: restricted categories as their own private River rooms
//! (`docs/freetalk-plaza-port.md`, "Restricted categories are their own
//! rooms").
//!
//! - **Where a room is.** The board index's owner-signed `CategoryRoom`
//!   record names the room's owner key (derived from the board owner's key
//!   and the category id, `freetalk_index_core::category_room`), its access
//!   group and its moderator group. [`note_index`] keeps a registry of the
//!   category rooms every known index names, so the board lists and the
//!   board index sync skip them ([`is_category_room`]).
//! - **Who holds what.** The board owner's client creates the room with the
//!   derived key through River's own private-room creation
//!   ([`create_room`]); the key then lives only where River keeps the owner
//!   keys of rooms the user owns (`RoomData::self_sk`). A member of the
//!   access group adds the room with their board key ([`import_room`]) and
//!   River's synchronizer fetches it; the owner's sync job invites that key.
//! - **The sync job** ([`reconcile`], driven by [`runner`]) follows the
//!   index: invites, removals, copied board bans and deputies.
//! - **Reading** is `forum::board_view_merged`: posts of the category rooms
//!   this client reads are filed under their category ([`Restricted`] says
//!   why a category is not readable here).

#[cfg(any(feature = "example-data", debug_assertions))]
pub mod example;
pub mod reconcile;
pub mod runner;

use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;

use ed25519_dalek::{SigningKey, VerifyingKey};
use freetalk_index_core::{AuthorityView, Key};
use river_core::room_state::member::MemberId;
use river_core::room_state::message::MessageId;

use crate::room_data::RoomData;

/// The start of a category room's (sealed) description: it names the board
/// and the category, so a client recognizes the room before any index
/// arrives.
pub const MARKER_PREFIX: &str = "FreeTalk restricted category ";

/// A category room's description.
pub fn marker(board: &VerifyingKey, category: &MessageId) -> String {
    format!(
        "{MARKER_PREFIX}{}/{}",
        bs58::encode(board.as_bytes()).into_string(),
        crate::components::forum::id_string(category)
    )
}

/// The board and category a description names.
pub fn parse_marker(text: &str) -> Option<(VerifyingKey, MessageId)> {
    let rest = text.strip_prefix(MARKER_PREFIX)?;
    let (board, category) = rest.split_once('/')?;
    let bytes: [u8; 32] = bs58::decode(board).into_vec().ok()?.try_into().ok()?;
    Some((
        VerifyingKey::from_bytes(&bytes).ok()?,
        crate::components::forum::parse_id(category)?,
    ))
}

/// The board and category `room`'s description names, if it opens.
pub fn marker_of(room: &RoomData) -> Option<(VerifyingKey, MessageId)> {
    let sealed = room
        .room_state
        .configuration
        .configuration
        .display
        .description
        .as_ref()?;
    let bytes = crate::util::ecies::unseal_bytes_with_secrets(sealed, &room.secrets).ok()?;
    parse_marker(&String::from_utf8_lossy(&bytes))
}

/// Category rooms by owner key, from every index this client has seen.
static REGISTRY: Mutex<BTreeMap<[u8; 32], (VerifyingKey, MessageId)>> = Mutex::new(BTreeMap::new());

fn registry<R>(f: impl FnOnce(&mut BTreeMap<[u8; 32], (VerifyingKey, MessageId)>) -> R) -> R {
    f(&mut REGISTRY.lock().unwrap_or_else(|e| e.into_inner()))
}

/// Records the category rooms `board`'s index names.
pub fn note_index(board: &VerifyingKey, view: &AuthorityView) {
    registry(|r| {
        for (category, c) in &view.category_rooms {
            r.insert(c.room_owner.0.to_bytes(), (*board, category.clone()));
        }
    });
}

/// The board and category of the category room `room_owner`, if a known
/// index names it.
pub fn placement(room_owner: &VerifyingKey) -> Option<(VerifyingKey, MessageId)> {
    registry(|r| r.get(&room_owner.to_bytes()).cloned())
}

/// Whether `room` is a category room rather than a board: a known index
/// names it, or its description says so. Board lists and the board index
/// sync skip these.
pub fn is_category_room(room: &RoomData) -> bool {
    placement(&room.owner_vk).is_some() || marker_of(room).is_some()
}

/// Why a restricted category's posts show or not, for this client.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Restricted {
    /// This client reads the room: its posts are on the board.
    Readable,
    /// You are not in its access group: only its name shows.
    NotMember,
    /// You are in the access group and the room is on this device, but the
    /// sync job has not invited you yet (or the secret has not arrived).
    WaitingForSync,
    /// You were removed from the access group; the room still holds you
    /// until the sync job removes you.
    RemovedPendingSync,
    /// You own the board, and this device does not hold the room yet.
    NotOnThisDevice,
    /// You are in the access group and the room is not on this device yet.
    NotJoined,
}

impl Restricted {
    pub fn readable(&self) -> bool {
        matches!(self, Restricted::Readable | Restricted::RemovedPendingSync)
    }

    /// For `data-state` attributes.
    pub fn slug(&self) -> &'static str {
        match self {
            Restricted::Readable => "readable",
            Restricted::NotMember => "not-member",
            Restricted::WaitingForSync => "waiting-for-sync",
            Restricted::RemovedPendingSync => "removed-pending-sync",
            Restricted::NotOnThisDevice => "not-on-this-device",
            Restricted::NotJoined => "not-joined",
        }
    }

    /// What the category shows instead of (or above) its posts.
    pub fn notice(&self) -> &'static str {
        match self {
            Restricted::Readable => "Restricted category: only members of its access group read it.",
            Restricted::NotMember => {
                "Restricted category: only members of its access group read it. Its posts are in a private room you are not in."
            }
            Restricted::WaitingForSync => {
                "You were given access. Waiting for the owner's sync to invite you into the category's room."
            }
            Restricted::RemovedPendingSync => {
                "You were removed from this category's access group, waiting for sync: you can read it until the owner's client removes you."
            }
            Restricted::NotOnThisDevice => {
                "This device does not hold the category's room yet; it is fetched from the network."
            }
            Restricted::NotJoined => "You have access. The category's room is being added on this device.",
        }
    }
}

/// How `category` (restricted, its room owned by `room_owner`) stands for
/// the viewer: `me` their board key, `room` the category room if this
/// client holds it.
pub fn restricted_state(
    view: &AuthorityView,
    category: &MessageId,
    me: Option<&VerifyingKey>,
    board_owner: &VerifyingKey,
    room: Option<&RoomData>,
) -> Restricted {
    let is_board_owner = me == Some(board_owner);
    let in_access = me.is_some_and(|k| view.category_room_members(category).contains(&Key(*k)));
    let Some(room) = room else {
        return if is_board_owner {
            Restricted::NotOnThisDevice
        } else if in_access {
            Restricted::NotJoined
        } else {
            Restricted::NotMember
        };
    };
    let member = room.self_verifying_key().is_some_and(|vk| {
        vk == room.owner_vk
            || room
                .room_state
                .members
                .members
                .iter()
                .any(|m| m.member.member_vk == vk)
    });
    let opens =
        !room.is_awaiting_initial_sync() && (!room.is_private() || room.current_secret().is_some());
    match (member && opens, in_access || is_board_owner) {
        (true, true) => Restricted::Readable,
        (true, false) => Restricted::RemovedPendingSync,
        (false, true) => Restricted::WaitingForSync,
        (false, false) => Restricted::NotMember,
    }
}

/// River's room for `category` on the board, created by the board owner's
/// client with the derived key: private, the forum caps, named after the
/// category, with the marker as its sealed description.
pub fn create_room(
    board_owner: &SigningKey,
    category: &MessageId,
    name: &str,
    nickname: &str,
) -> RoomData {
    use river_core::room_state::configuration::AuthorizedConfigurationV1;
    let sk = freetalk_index_core::category_room::category_room_key(board_owner, category);
    let mut scratch = crate::room_data::Rooms {
        map: Default::default(),
        current_room_key: None,
        removed_rooms: Default::default(),
        notification_modes: Default::default(),
        migrated_rooms: Vec::new(),
        room_order: Vec::new(),
    };
    let vk =
        scratch.create_new_room_with_name(sk.clone(), name.to_string(), nickname.to_string(), true);
    let mut room = scratch
        .map
        .remove(&vk)
        .expect("create_new_room_with_name inserts the room");
    if let Some((secret, version)) = room.get_secret().map(|(s, v)| (*s, v)) {
        let text = marker(&board_owner.verifying_key(), category);
        let mut config = room.room_state.configuration.configuration.clone();
        config.display.description = Some(crate::util::ecies::seal_bytes(
            text.as_bytes(),
            &secret,
            version,
        ));
        room.room_state.configuration = AuthorizedConfigurationV1::new(config, &sk);
    }
    room
}

/// A category room added with an existing key (a member's board key, or
/// the owner's derived key on another device), its state to come from the
/// network as for an imported room.
pub fn import_room(room_owner: VerifyingKey, sk: SigningKey) -> RoomData {
    use crate::constants::ROOM_CONTRACT_WASM;
    use freenet_stdlib::prelude::{ContractCode, ContractKey, Parameters};
    let params = river_core::room_state::ChatRoomParametersV1 { owner: room_owner };
    let contract_key = ContractKey::from_params_and_code(
        Parameters::from(crate::util::to_cbor_vec(&params)),
        &ContractCode::from(ROOM_CONTRACT_WASM),
    );
    RoomData {
        owner_vk: room_owner,
        room_state: Default::default(),
        self_sk: Some(sk),
        self_vk: None,
        contract_key,
        last_read_message_id: None,
        secrets: HashMap::new(),
        current_secret_version: None,
        last_secret_rotation: None,
        key_migrated_to_delegate: false,
        self_authorized_member: None,
        invite_chain: Vec::new(),
        self_member_info: None,
        self_nickname: None,
        previous_contract_key: None,
        rekey_merge: Default::default(),
        own_purges: Default::default(),
        invitation_secrets: BTreeMap::new(),
    }
}

/// The member ids a board key and the category room's owner stand for on
/// the board: the derived owner posts as the board owner.
pub fn board_author(
    author: MemberId,
    room_owner: &VerifyingKey,
    board_owner: &VerifyingKey,
) -> MemberId {
    if author == MemberId::from(room_owner) {
        MemberId::from(board_owner)
    } else {
        author
    }
}

#[cfg(test)]
mod tests;
