//! The signed records of a board index and the checks a record decides alone.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use river_core::room_state::content::CategoryContentV1;
use river_core::room_state::direct_messages::SignatureBytes;
use river_core::room_state::message::MessageId;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::IndexError;

/// Domain tag of the signed bytes, so an index signature can never be
/// replayed as any other River or FreeTalk signature.
pub const SIGNING_DOMAIN: &str = "freetalk-index/v1";

/// A record lists every head its writer held, at most this many (memvault §3).
pub const MAX_PARENTS: usize = 64;
/// Ids in one frontier, inline or on one [`IndexBody::FrontierPage`].
pub const MAX_FRONTIER_ENTRIES: usize = 1024;
/// Pages one revocation may name; each must also be a parent.
pub const MAX_FRONTIER_PAGES: usize = 32;
/// Owners plus members named by one `GroupCreate`.
pub const MAX_GROUP_PRINCIPALS: usize = 64;
/// Categories one grant may be scoped to.
pub const MAX_GRANT_CATEGORIES: usize = 64;
/// Bytes of a group name.
pub const MAX_NAME_BYTES: usize = 128;
/// Bytes of a category's description; the other category strings take
/// [`MAX_NAME_BYTES`].
pub const MAX_DESCRIPTION_BYTES: usize = 2048;
/// Bytes of a moderation reason's free text (phase 2).
pub const MAX_REASON_BYTES: usize = 512;
/// Bytes of a title a moderation record sets (retitle, split).
pub const MAX_TITLE_BYTES: usize = 256;
/// Members one key epoch is wrapped to (phase 3).
pub const MAX_EPOCH_RECIPIENTS: usize = 256;
/// Earlier epochs one key epoch chains back to (phase 3).
pub const MAX_EPOCH_CHAIN: usize = 64;
/// Records a report resolution may link to (phase 3).
pub const MAX_RESOLUTION_LINKS: usize = 16;
/// Bytes of an epoch key wrapped to one member: the 32-byte key and the
/// AES-GCM tag (`river_core::ecies::encrypt_secret_for_member`).
pub const WRAPPED_KEY_BYTES: usize = 48;
/// AES-GCM's tag: a [`Sealed`] text's ciphertext is its plaintext plus this.
pub const SEAL_TAG_BYTES: usize = 16;

/// `blake3` of a record's canonical CBOR encoding (signature included).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RecordId(pub [u8; 32]);

impl fmt::Debug for RecordId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for b in &self.0[..6] {
            write!(f, "{b:02x}")?;
        }
        Ok(())
    }
}

// A CBOR byte string (34 bytes), not a 32-element array.
impl Serialize for RecordId {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_bytes(&self.0)
    }
}

impl<'de> Deserialize<'de> for RecordId {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let bytes = <Vec<u8>>::deserialize(d)?;
        let arr: [u8; 32] = bytes
            .as_slice()
            .try_into()
            .map_err(|_| serde::de::Error::custom("expected a 32-byte record id"))?;
        Ok(RecordId(arr))
    }
}

/// An ed25519 public key, ordered by its bytes so it can key a `BTree*`.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Key(pub VerifyingKey);

impl Ord for Key {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.0.as_bytes().cmp(other.0.as_bytes())
    }
}

impl PartialOrd for Key {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl From<VerifyingKey> for Key {
    fn from(k: VerifyingKey) -> Self {
        Key(k)
    }
}

/// Who a group entry or a grant names: a key, or a group (by the id of its
/// `GroupCreate`), so groups nest (memvault §9).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Serialize, Deserialize)]
pub enum Principal {
    Key(Key),
    Group(RecordId),
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Serialize, Deserialize)]
pub enum GroupRole {
    /// Owners add and remove members.
    Owner,
    Member,
}

/// What a grant lets its principal do. Phase 0 enforces `ManageCategories`,
/// phase 2 the moderation powers (`EditPosts` to `ManageTrash`, see
/// [`ModAction`]); the rest are data for later phases. Variant names are
/// wire format: never rename one.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Serialize, Deserialize)]
pub enum Power {
    EditPosts,
    /// Delete and hide.
    HidePosts,
    ClosePosts,
    PinPosts,
    MovePosts,
    /// Manage the trash and approve posts in moderated categories.
    ManageTrash,
    AttachImages,
    RetireImages,
    /// Reserved: in phase 0 only the owner and admins grant, and only group
    /// owners manage members.
    ManageAccess,
    ManageCategories,
}

/// Where a category shows, beside its content (phase 1c). The parent stays
/// in [`CategoryContentV1::parent_category_id`].
///
/// Every field is optional and left out when empty, so later fields can be
/// appended the same way. Readers ignore what they cannot use (a group that
/// does not exist, a group on a subcategory) rather than rejecting the
/// record: authority is all the record needs to be applied.
#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub struct CategoryLayout {
    /// The home-page group a top-level category is listed under: the
    /// category id of a record whose layout has `is_group`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<MessageId>,
    /// Its place among its siblings (or a group's among the groups),
    /// ascending; categories without one keep their natural order after
    /// those with one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order: Option<i32>,
    /// This record is a home-page group, not a category: an index-only
    /// heading that lists the top-level categories naming it. Its content's
    /// name and description are the heading's.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_group: bool,
    /// Phase 3: threads started in this category stay hidden until an
    /// approval record (`ModAction::Approve`) names them. Appended last and
    /// left out when false, so earlier layouts encode as before.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub moderated: bool,
}

impl CategoryLayout {
    pub fn is_empty(&self) -> bool {
        *self == CategoryLayout::default()
    }
}

/// The heads of the revoked principal's records the revoker held, inline
/// and on [`IndexBody::FrontierPage`] records named in `pages`.
#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub struct Frontier {
    pub entries: BTreeSet<RecordId>,
    pub pages: BTreeSet<RecordId>,
}

/// Bytes encoded as one CBOR byte string (a bare `Vec<u8>` would be an
/// array of integers).
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Debug, Default)]
pub struct Bytes(pub Vec<u8>);

impl Serialize for Bytes {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_bytes(&self.0)
    }
}

impl<'de> Deserialize<'de> for Bytes {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> serde::de::Visitor<'de> for V {
            type Value = Bytes;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a byte string")
            }
            fn visit_bytes<E: serde::de::Error>(self, v: &[u8]) -> Result<Bytes, E> {
                Ok(Bytes(v.to_vec()))
            }
            fn visit_byte_buf<E: serde::de::Error>(self, v: Vec<u8>) -> Result<Bytes, E> {
                Ok(Bytes(v))
            }
        }
        d.deserialize_bytes(V)
    }
}

/// An epoch key wrapped to one member's key (phase 3): River's ECIES
/// construction (`river_core::ecies::encrypt_secret_for_member`, X25519 from
/// the member's ed25519 key, AES-256-GCM, zero nonce, deterministic).
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct WrappedKey {
    /// [`WRAPPED_KEY_BYTES`] bytes.
    pub ciphertext: Bytes,
    /// The sender's ephemeral X25519 public key, 32 bytes.
    pub ephemeral: Bytes,
}

/// Bytes sealed with a symmetric key (AES-256-GCM): an earlier epoch's key
/// under a later one, or a report under an epoch key.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct SealedBox {
    /// 12 bytes.
    pub nonce: Bytes,
    pub ciphertext: Bytes,
}

/// Text sealed on a private board (leftovers: moderation on private
/// boards), so the public index carries no readable words. Variant names
/// are wire format.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Sealed {
    /// Under the key of a key epoch (`epoch`: its record id), so only the
    /// epoch's holders open it: a moderation reason, readable by the
    /// board's moderators.
    Epoch { epoch: RecordId, sealed: SealedBox },
    /// Under the board room's River secret of `version`, so every member
    /// of the board opens it and nobody else: a title, a notice, a
    /// category's content, a warning.
    Room { version: u32, sealed: SealedBox },
}

impl Sealed {
    pub fn sealed_box(&self) -> &SealedBox {
        match self {
            Sealed::Epoch { sealed, .. } | Sealed::Room { sealed, .. } => sealed,
        }
    }

    /// The text's plaintext length is at most `max` bytes and the box is
    /// well formed.
    fn check(&self, max: usize, what: &str) -> Result<(), String> {
        let b = self.sealed_box();
        if b.nonce.0.len() != 12 || b.ciphertext.0.len() > max + SEAL_TAG_BYTES {
            return Err(format!(
                "sealed {what} malformed or longer than {max} bytes"
            ));
        }
        Ok(())
    }
}

fn check_sealed(s: &Option<Sealed>, max: usize, what: &str) -> Result<(), String> {
    s.as_ref().map_or(Ok(()), |s| s.check(max, what))
}

/// Who a key epoch is for. Variant names are wire format.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Serialize, Deserialize)]
pub enum EpochScope {
    /// The board's moderators: the owner, the admins and every key holding
    /// `HidePosts` anywhere. Reports are sealed to this scope.
    Moderators,
    /// The members of a group (by its `GroupCreate` id).
    Group(RecordId),
}

/// What a moderator did about a report (phase 3). Variant names are wire
/// format.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Default, Serialize, Deserialize)]
pub enum ReportAction {
    #[default]
    NoAction,
    Hidden,
    Trashed,
    Warned,
    Suspended,
    Banned,
    Other,
}

impl ReportAction {
    pub const ALL: [ReportAction; 7] = [
        ReportAction::NoAction,
        ReportAction::Hidden,
        ReportAction::Trashed,
        ReportAction::Warned,
        ReportAction::Suspended,
        ReportAction::Banned,
        ReportAction::Other,
    ];
}

/// A moderation record about a member rather than a post (phase 3).
/// Variant names are wire format.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum MemberAction {
    /// A warning shown to `member`; the reason's text is the message.
    /// A moderator (`HidePosts` anywhere).
    Warn { member: Key },
    /// A note beside a River ban: the member is suspended until `until`
    /// (unix seconds, the signer's claimed intent). Nothing lifts it by
    /// time: an owner's or admin's client shows it as due once the date
    /// has passed and offers River's unban. Owner or admin.
    Suspend { member: Key, until: u64 },
    /// Ends a suspension (after River's unban). Owner or admin.
    Lift { member: Key },
}

impl MemberAction {
    pub fn member(&self) -> &Key {
        match self {
            MemberAction::Warn { member }
            | MemberAction::Suspend { member, .. }
            | MemberAction::Lift { member } => member,
        }
    }
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub enum IndexBody {
    /// Owner only: `key` becomes an admin (all powers).
    AdminAdd { key: Key },
    /// Owner or an admin.
    AdminRemove { key: Key, frontier: Frontier },
    /// Owner or an admin. The group's id is this record's id.
    GroupCreate {
        name: String,
        owners: BTreeSet<Principal>,
        members: BTreeSet<Principal>,
    },
    /// `Owner` entries: owner or admin. `Member` entries: also the group's owners.
    GroupAdd {
        group: RecordId,
        principal: Principal,
        role: GroupRole,
    },
    /// As `GroupAdd`, with a frontier.
    GroupRemove {
        group: RecordId,
        principal: Principal,
        role: GroupRole,
        frontier: Frontier,
    },
    /// Owner or an admin. Empty `categories` means the whole board.
    Grant {
        principal: Principal,
        powers: BTreeSet<Power>,
        categories: BTreeSet<MessageId>,
    },
    /// Owner or an admin.
    GrantRevoke { grant: RecordId, frontier: Frontier },
    /// The current version of the room category `category` (the id of its
    /// `CONTENT_TYPE_CATEGORY` message); `None` retires it. Needs
    /// `ManageCategories` for the category or its parent.
    Category {
        category: MessageId,
        content: Option<CategoryContentV1>,
        /// Where the category shows (phase 1c): its home-page group and its
        /// place among its siblings, or that it is a group itself. Appended
        /// last and left out when `None`, so a record without it encodes
        /// byte-identically to a phase 0 record (and keeps its id).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        layout: Option<CategoryLayout>,
        /// Leftovers: on a private board the category's real content (its
        /// CBOR `CategoryContentV1`) sealed to the board room's secret;
        /// `content` then carries only the parent (authority reads it) and
        /// empty strings. Appended last and left out when `None`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sealed: Option<Sealed>,
    },
    /// One page of a large frontier; carries no authority of its own.
    FrontierPage { entries: BTreeSet<RecordId> },
    /// A moderation action on a room post (phase 2): pin, close, move, hide
    /// and the rest, with its reason. Judged by `moderation.rs` against the
    /// signer's powers for the post's category at this record's position;
    /// an unauthorized one is held and ignored. Appended last: the earlier
    /// variants encode as before.
    Moderate {
        action: ModAction,
        reason: ModReason,
    },
    /// Phase 3: a fresh key for `scope`, wrapped to each of its members at
    /// this record's position (memvault §6 key epochs). `chain`
    /// holds earlier epochs' keys (by their record ids) sealed under this
    /// one, so a holder of this epoch can open everything sealed before
    /// it, and nobody left out of it can open anything after. The basis
    /// is the record's position: the wraps must name members of `scope`
    /// there. `epoch` is one more than the highest epoch it chains to.
    /// Owner or admin; for a group also its owners. Appended last.
    KeyEpoch {
        scope: EpochScope,
        epoch: u32,
        /// The epoch's X25519 public key (32 bytes, derived from its key),
        /// so anyone can seal to the epoch (a report) without holding it.
        public: Bytes,
        wraps: BTreeMap<Key, WrappedKey>,
        chain: BTreeMap<RecordId, SealedBox>,
    },
    /// Phase 3: a warning or a suspension note about a member.
    Member {
        action: MemberAction,
        reason: ModReason,
    },
    /// Phase 3: what became of a report (a room message sealed to the
    /// moderators' epoch). `resolved: false` reopens it. `links` name the
    /// moderation records it led to. A moderator (`HidePosts` anywhere).
    Resolve {
        report: MessageId,
        resolved: bool,
        action: ReportAction,
        links: BTreeSet<RecordId>,
        reason: ModReason,
    },
    /// Phase 5: restricted category `category` lives in its own private
    /// River room, whose owner key is `room_owner_vk` (derived from the
    /// board owner's key and the category id: `category_room` with the
    /// `seal` feature). Members of `access` (a group in this record's causal
    /// past) belong to the room; members of `moderators` (another group, if
    /// any) become its River deputies, with the board's admins. Only the
    /// owner's records count (the owner alone holds the derived key); a
    /// record by anyone else is held and ignored. Records on one category
    /// supersede those in their causal past; of the concurrent ones left,
    /// the highest id wins. Appended last: the earlier variants encode as
    /// before.
    CategoryRoom {
        category: MessageId,
        room_owner_vk: Key,
        access: RecordId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        moderators: Option<RecordId>,
    },
    /// Phase 6: `key` may write batches into the board's archive segments
    /// (`freetalk/archive-core`). Owner only. The archive carries a copy of
    /// this record and checks it alone (its signer is the board owner), so
    /// archives never read the index. Appended last.
    ArchivistGrant { key: Key },
    /// Phase 6: ends `grant` (an `ArchivistGrant`). Owner only. The archivist's
    /// batches still count where they are at or below `frontier`: the heads
    /// of its batch chains the owner held, per archive segment. Batches it
    /// wrote that the owner had not seen are ignored in every archive that
    /// holds this record. Appended last.
    ArchivistRevoke {
        grant: RecordId,
        frontier: BTreeSet<ArchiveHead>,
    },
    /// Leftovers: a fold. Carries nothing but its parents (2 to
    /// [`MAX_PARENTS`] heads), so an index whose heads outgrow one record's
    /// parents converges again: a writer that holds more than
    /// [`MAX_PARENTS`] heads folds them first ([`IndexState::sign_next`]).
    /// Any key with standing may write one. Appended last.
    ///
    /// [`IndexState::sign_next`]: crate::state::IndexState::sign_next
    Fold,
    /// Leftovers: one page of a large close frontier (reply ids), named by
    /// a `ModAction::Close`'s `pages`, which must list it as a parent and be
    /// signed by the same key. Carries no authority of its own. Appended
    /// last.
    ReplyPage { entries: BTreeSet<MessageId> },
    /// Phase 7: the owner's switch for images. With `public_uploads`, every
    /// member's posts show their images (`freetalk-file-core` files);
    /// without it only posts by keys holding [`Power::AttachImages`] for
    /// the post's category do. Owner only; anyone else's is held and
    /// ignored. Records supersede those in their causal past; of the
    /// concurrent ones left, the highest id wins. Appended last.
    FilePolicy { public_uploads: bool },
    /// Phase 7: the denylist. `file` (a file contract's id, the BLAKE3 hash
    /// of its genesis; on a private board a keyed hash, so it names no
    /// plaintext) is taken down, or with `denied: false` allowed again.
    /// Readers never fetch a denied file. Needs
    /// [`Power::RetireImages`] for the whole board. Records on one file
    /// supersede those in their causal past; of the concurrent ones left,
    /// the highest id wins. Appended last.
    FileDeny {
        file: RecordId,
        denied: bool,
        reason: ModReason,
    },
}

/// Phase 6: the head of an archivist's batch chain in one archive segment
/// (`ArchiveParamsV1 { category, segment }` of `freetalk/archive-core`).
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Debug, Serialize, Deserialize)]
pub struct ArchiveHead {
    pub category: Option<MessageId>,
    pub segment: u32,
    /// The batch id (`blake3` of the batch's encoding, as record ids are).
    pub batch: RecordId,
}

/// Why a moderator acted. Variant names are wire format: never rename one.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Default, Serialize, Deserialize)]
pub enum ReasonCode {
    #[default]
    Other,
    Spam,
    OffTopic,
    Duplicate,
    Abuse,
    Illegal,
    /// The question is answered, the matter settled.
    Resolved,
    /// Tidying up: filing, merging, splitting.
    Housekeeping,
}

impl ReasonCode {
    pub const ALL: [ReasonCode; 8] = [
        ReasonCode::Other,
        ReasonCode::Spam,
        ReasonCode::OffTopic,
        ReasonCode::Duplicate,
        ReasonCode::Abuse,
        ReasonCode::Illegal,
        ReasonCode::Resolved,
        ReasonCode::Housekeeping,
    ];
}

/// The reason every moderation record carries: a code, and optional text
/// (left out when empty).
#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub struct ModReason {
    pub code: ReasonCode,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
    /// Leftovers: on a private board `text` is empty and this holds it,
    /// sealed to the moderators' key epoch ([`Sealed::Epoch`]; a warning's
    /// to the board room, so the warned member reads it). The code stays
    /// readable. Appended last and left out when `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sealed: Option<Sealed>,
}

impl ModReason {
    pub fn new(code: ReasonCode, text: impl Into<String>) -> Self {
        ModReason {
            code,
            text: text.into(),
            sealed: None,
        }
    }

    /// A reason whose text is sealed (private boards).
    pub fn sealed(code: ReasonCode, sealed: Sealed) -> Self {
        ModReason {
            code,
            text: String::new(),
            sealed: Some(sealed),
        }
    }

    fn check(&self, max: usize) -> Result<(), String> {
        if self.text.len() > max {
            return Err(format!("reason longer than {max} bytes"));
        }
        check_sealed(&self.sealed, max, "reason")
    }
}

/// What a moderation record does to a room post (`post`: a `MessageId` of
/// the board's room). Records on the same subject (see [`ModAction::subjects`])
/// supersede those in their causal past; concurrent ones resolve by the
/// highest record id. Variant names are wire format.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum ModAction {
    /// Pin a thread at the top of its category. `PinPosts`.
    Pin {
        post: MessageId,
    },
    Unpin {
        post: MessageId,
    },
    /// Show a thread at the top of every list of the board. `PinPosts` for
    /// the whole board.
    Announce {
        post: MessageId,
    },
    Unannounce {
        post: MessageId,
    },
    /// Close a thread: only the replies in `frontier` (the ones the closer
    /// held) still show, so a reply sent or backdated after the close does
    /// not enter it. `ClosePosts`.
    Close {
        post: MessageId,
        frontier: BTreeSet<MessageId>,
        /// Leftovers: more of the frontier, on [`IndexBody::ReplyPage`]
        /// records that are parents of this one by the same signer, so a
        /// thread with more than [`MAX_FRONTIER_ENTRIES`] replies can be
        /// closed. Left out when empty.
        #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
        pages: BTreeSet<RecordId>,
    },
    /// Supersedes a close. `ClosePosts`.
    Reopen {
        post: MessageId,
    },
    /// File a thread under `to` (`None`: the board root). `MovePosts` for
    /// where it is and for `to`.
    Move {
        post: MessageId,
        to: Option<MessageId>,
    },
    /// Make thread `post` (and its replies) a reply to thread `into`.
    /// `MovePosts` for both threads' categories.
    Merge {
        post: MessageId,
        into: MessageId,
    },
    /// Make reply `post` (and its replies) a thread of its own under `to`,
    /// titled `title`. `MovePosts` for where it is and for `to`.
    Split {
        post: MessageId,
        to: Option<MessageId>,
        title: String,
        /// Leftovers: on a private board `title` is empty and this holds
        /// it, sealed to the board room ([`Sealed::Room`]).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sealed_title: Option<Sealed>,
    },
    /// Hide a post from readers; it stays in the room. `HidePosts`.
    Hide {
        post: MessageId,
    },
    /// Move a post to the board's trash. `ManageTrash`.
    Trash {
        post: MessageId,
    },
    /// Undo a hide (`HidePosts`) or a trash (`ManageTrash`), whichever it
    /// supersedes.
    Restore {
        post: MessageId,
    },
    /// Give a thread a new title. `EditPosts`.
    Retitle {
        post: MessageId,
        title: String,
        /// As `Split`'s.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sealed_title: Option<Sealed>,
    },
    /// A replacement notice for a purged post (its author banned through
    /// River, so the room no longer holds it), shown under `category`.
    /// Empty `text` withdraws it. `HidePosts` for `category`.
    Notice {
        post: MessageId,
        category: Option<MessageId>,
        text: String,
        /// Leftovers: on a private board `text` is empty and this holds
        /// it, sealed to the board room. A notice is withdrawn when both
        /// are empty.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sealed_text: Option<Sealed>,
    },
    /// Phase 3: let a thread in a moderated category show. `ManageTrash`.
    Approve {
        post: MessageId,
    },
    /// Phase 3: keep a thread in a moderated category hidden (supersedes an
    /// approval). `ManageTrash`.
    Reject {
        post: MessageId,
    },
}

/// The kinds of state a moderation record sets on a post; records on the
/// same (subject, post) supersede each other.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Subject {
    Pin,
    Announce,
    Close,
    /// Hide, trash, restore.
    Visibility,
    /// Move, merge, split.
    Place,
    /// Retitle, split.
    Title,
    Notice,
    /// Approve, reject (phase 3).
    Approval,
}

impl ModAction {
    /// The post the action is about.
    pub fn post(&self) -> &MessageId {
        match self {
            ModAction::Pin { post }
            | ModAction::Unpin { post }
            | ModAction::Announce { post }
            | ModAction::Unannounce { post }
            | ModAction::Close { post, .. }
            | ModAction::Reopen { post }
            | ModAction::Move { post, .. }
            | ModAction::Merge { post, .. }
            | ModAction::Split { post, .. }
            | ModAction::Hide { post }
            | ModAction::Trash { post }
            | ModAction::Restore { post }
            | ModAction::Retitle { post, .. }
            | ModAction::Notice { post, .. }
            | ModAction::Approve { post }
            | ModAction::Reject { post } => post,
        }
    }

    /// The subjects this action sets (a split sets the place and the title).
    pub fn subjects(&self) -> &'static [Subject] {
        match self {
            ModAction::Pin { .. } | ModAction::Unpin { .. } => &[Subject::Pin],
            ModAction::Announce { .. } | ModAction::Unannounce { .. } => &[Subject::Announce],
            ModAction::Close { .. } | ModAction::Reopen { .. } => &[Subject::Close],
            ModAction::Move { .. } | ModAction::Merge { .. } => &[Subject::Place],
            ModAction::Split { .. } => &[Subject::Place, Subject::Title],
            ModAction::Hide { .. } | ModAction::Trash { .. } | ModAction::Restore { .. } => {
                &[Subject::Visibility]
            }
            ModAction::Retitle { .. } => &[Subject::Title],
            ModAction::Notice { .. } => &[Subject::Notice],
            ModAction::Approve { .. } | ModAction::Reject { .. } => &[Subject::Approval],
        }
    }

    fn check_limits(&self) -> Result<(), String> {
        match self {
            ModAction::Close {
                frontier, pages, ..
            } if frontier.len() > MAX_FRONTIER_ENTRIES || pages.len() > MAX_FRONTIER_PAGES => {
                Err("close frontier too large".into())
            }
            ModAction::Split {
                title,
                sealed_title,
                ..
            }
            | ModAction::Retitle {
                title,
                sealed_title,
                ..
            } => {
                if title.len() > MAX_TITLE_BYTES || title.contains(['\n', '\r']) {
                    return Err(format!(
                        "title longer than {MAX_TITLE_BYTES} bytes or on several lines"
                    ));
                }
                check_sealed(sealed_title, MAX_TITLE_BYTES, "title")
            }
            ModAction::Notice {
                text, sealed_text, ..
            } => {
                if text.len() > MAX_DESCRIPTION_BYTES {
                    return Err(format!("notice longer than {MAX_DESCRIPTION_BYTES} bytes"));
                }
                check_sealed(sealed_text, MAX_DESCRIPTION_BYTES, "notice")
            }
            _ => Ok(()),
        }
    }
}

impl IndexBody {
    /// A category record without a layout (phase 0's shape).
    pub fn category(category: MessageId, content: Option<CategoryContentV1>) -> Self {
        IndexBody::Category {
            category,
            content,
            layout: None,
            sealed: None,
        }
    }

    /// A category record with a layout (phase 1c's shape).
    pub fn category_with_layout(
        category: MessageId,
        content: Option<CategoryContentV1>,
        layout: Option<CategoryLayout>,
    ) -> Self {
        IndexBody::Category {
            category,
            content,
            layout,
            sealed: None,
        }
    }

    pub fn kind(&self) -> Kind {
        match self {
            IndexBody::AdminAdd { .. } | IndexBody::AdminRemove { .. } => Kind::Admin,
            IndexBody::GroupCreate { .. } => Kind::Group,
            IndexBody::GroupAdd { .. } | IndexBody::GroupRemove { .. } => Kind::GroupMembership,
            IndexBody::Grant { .. } | IndexBody::GrantRevoke { .. } => Kind::Grant,
            IndexBody::Category { .. } => Kind::Category,
            IndexBody::FrontierPage { .. } => Kind::FrontierPage,
            IndexBody::Moderate { .. } | IndexBody::Member { .. } | IndexBody::Resolve { .. } => {
                Kind::Moderation
            }
            IndexBody::KeyEpoch { .. } => Kind::KeyEpoch,
            IndexBody::CategoryRoom { .. } => Kind::CategoryRoom,
            IndexBody::ArchivistGrant { .. } | IndexBody::ArchivistRevoke { .. } => Kind::Archivist,
            IndexBody::Fold => Kind::Fold,
            // Shares the frontier pages' cap: both are pages of a frontier.
            IndexBody::ReplyPage { .. } => Kind::FrontierPage,
            IndexBody::FilePolicy { .. } | IndexBody::FileDeny { .. } => Kind::Files,
        }
    }

    /// Records judged only by their own causal past (memvault §6).
    pub fn is_revocation(&self) -> bool {
        matches!(
            self,
            IndexBody::AdminRemove { .. }
                | IndexBody::GroupRemove { .. }
                | IndexBody::GrantRevoke { .. }
        )
    }

    pub fn frontier(&self) -> Option<&Frontier> {
        match self {
            IndexBody::AdminRemove { frontier, .. }
            | IndexBody::GroupRemove { frontier, .. }
            | IndexBody::GrantRevoke { frontier, .. } => Some(frontier),
            _ => None,
        }
    }

    /// Keys this record names in a group or grant, which gives them standing
    /// to write records (see `state.rs`, "Storage").
    pub(crate) fn named_keys(&self) -> Vec<Key> {
        let key = |p: &Principal| match p {
            Principal::Key(k) => Some(*k),
            Principal::Group(_) => None,
        };
        match self {
            IndexBody::AdminAdd { key } => vec![*key],
            IndexBody::GroupCreate {
                owners, members, ..
            } => owners.iter().chain(members).filter_map(key).collect(),
            IndexBody::GroupAdd { principal, .. } | IndexBody::Grant { principal, .. } => {
                key(principal).into_iter().collect()
            }
            _ => Vec::new(),
        }
    }

    fn check_limits(&self) -> Result<(), String> {
        let frontier_ok = |f: &Frontier| {
            if f.entries.len() > MAX_FRONTIER_ENTRIES || f.pages.len() > MAX_FRONTIER_PAGES {
                Err("frontier too large".to_string())
            } else {
                Ok(())
            }
        };
        let str_ok = |s: &str, max: usize, what: &str| {
            if s.len() > max {
                Err(format!("{what} longer than {max} bytes"))
            } else {
                Ok(())
            }
        };
        match self {
            IndexBody::AdminAdd { .. }
            | IndexBody::GroupAdd { .. }
            | IndexBody::CategoryRoom { .. }
            | IndexBody::ArchivistGrant { .. }
            | IndexBody::FilePolicy { .. }
            | IndexBody::Fold => Ok(()),
            IndexBody::FileDeny { reason, .. } => reason.check(MAX_REASON_BYTES),
            IndexBody::ReplyPage { entries } => {
                if entries.is_empty() || entries.len() > MAX_FRONTIER_ENTRIES {
                    Err("reply page empty or too large".into())
                } else {
                    Ok(())
                }
            }
            IndexBody::ArchivistRevoke { frontier, .. } => {
                if frontier.len() > MAX_FRONTIER_ENTRIES {
                    Err("archive frontier too large".into())
                } else {
                    Ok(())
                }
            }
            IndexBody::AdminRemove { frontier, .. }
            | IndexBody::GroupRemove { frontier, .. }
            | IndexBody::GrantRevoke { frontier, .. } => frontier_ok(frontier),
            IndexBody::GroupCreate {
                name,
                owners,
                members,
            } => {
                str_ok(name, MAX_NAME_BYTES, "group name")?;
                if owners.len() + members.len() > MAX_GROUP_PRINCIPALS {
                    return Err("group names too many principals".into());
                }
                Ok(())
            }
            IndexBody::Grant {
                powers, categories, ..
            } => {
                if powers.is_empty() {
                    return Err("grant without powers".into());
                }
                if categories.len() > MAX_GRANT_CATEGORIES {
                    return Err("grant scoped to too many categories".into());
                }
                Ok(())
            }
            IndexBody::Category {
                content, sealed, ..
            } => {
                // The sealed content is a CBOR `CategoryContentV1` within
                // the plain one's limits; generously bounded.
                check_sealed(sealed, 4 * MAX_DESCRIPTION_BYTES, "category")?;
                if let Some(c) = content {
                    str_ok(&c.name, MAX_NAME_BYTES, "category name")?;
                    str_ok(&c.color, MAX_NAME_BYTES, "category color")?;
                    if let Some(d) = &c.description {
                        str_ok(d, MAX_DESCRIPTION_BYTES, "category description")?;
                    }
                    if let Some(i) = &c.icon {
                        str_ok(i, MAX_NAME_BYTES, "category icon")?;
                    }
                }
                Ok(())
            }
            IndexBody::FrontierPage { entries } => {
                if entries.is_empty() || entries.len() > MAX_FRONTIER_ENTRIES {
                    Err("frontier page empty or too large".into())
                } else {
                    Ok(())
                }
            }
            IndexBody::Moderate { action, reason } => {
                reason.check(MAX_REASON_BYTES)?;
                action.check_limits()
            }
            IndexBody::KeyEpoch {
                public,
                wraps,
                chain,
                ..
            } => {
                if public.0.len() != 32 {
                    return Err("key epoch public key is not 32 bytes".into());
                }
                if wraps.is_empty() || wraps.len() > MAX_EPOCH_RECIPIENTS {
                    return Err("key epoch wrapped to no one or too many".into());
                }
                if chain.len() > MAX_EPOCH_CHAIN {
                    return Err("key epoch chains to too many epochs".into());
                }
                if wraps
                    .values()
                    .any(|w| w.ciphertext.0.len() != WRAPPED_KEY_BYTES || w.ephemeral.0.len() != 32)
                {
                    return Err("malformed wrapped key".into());
                }
                if chain
                    .values()
                    .any(|c| c.nonce.0.len() != 12 || c.ciphertext.0.len() != WRAPPED_KEY_BYTES)
                {
                    return Err("malformed chained key".into());
                }
                Ok(())
            }
            IndexBody::Member { reason, .. } => reason.check(MAX_DESCRIPTION_BYTES),
            IndexBody::Resolve { links, reason, .. } => {
                if links.len() > MAX_RESOLUTION_LINKS {
                    return Err("resolution links too many records".into());
                }
                reason.check(MAX_REASON_BYTES)
            }
        }
    }
}

/// Record kinds, for the per-kind caps (`state.rs`).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Kind {
    Admin,
    Group,
    GroupMembership,
    Grant,
    Category,
    FrontierPage,
    /// Moderation, member notes and report resolutions.
    Moderation,
    KeyEpoch,
    /// Phase 5: where a restricted category's room is.
    CategoryRoom,
    /// Phase 6: archivist grants and revocations.
    Archivist,
    /// Leftovers: folds.
    Fold,
    /// Phase 7: the public-uploads switch and the denylist.
    Files,
}

impl Kind {
    pub const ALL: [Kind; 12] = [
        Kind::Admin,
        Kind::Group,
        Kind::GroupMembership,
        Kind::Grant,
        Kind::Category,
        Kind::FrontierPage,
        Kind::Moderation,
        Kind::KeyEpoch,
        Kind::CategoryRoom,
        Kind::Archivist,
        Kind::Fold,
        Kind::Files,
    ];

    /// A record not signed by the owner is dropped when its causal past
    /// already holds this many records of its kind. With parents = all heads
    /// the causal past is nearly the whole index, so this is a cap on the
    /// index that no arrival order can change.
    pub const fn cap(self) -> usize {
        match self {
            Kind::Admin => 128,
            Kind::Group => 256,
            Kind::GroupMembership => 2048,
            Kind::Grant => 512,
            Kind::Category => 1024,
            Kind::FrontierPage => 256,
            // Phase 2. The index is never pruned and holds at most 4096
            // records (`MAX_RECORDS`), so moderation shares that bound.
            Kind::Moderation => 2048,
            // Phase 3: one per rotation (a moderator added or removed).
            Kind::KeyEpoch => 256,
            // Phase 5: only the owner's count, and the owner is not capped;
            // this bounds what a named key can store to be ignored.
            Kind::CategoryRoom => 64,
            // Phase 6: only the owner's count, as for `CategoryRoom`.
            Kind::Archivist => 64,
            // Leftovers: a fold joins up to 64 heads into one, so this many
            // fold a width far past what the index can hold.
            Kind::Fold => 256,
            // Phase 7: denials and the owner's switch (the owner is not
            // capped).
            Kind::Files => 1024,
        }
    }
}

/// One record of the index DAG.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct IndexRecord {
    /// Strictly ascending, at most [`MAX_PARENTS`].
    pub parents: Vec<RecordId>,
    pub signer: Key,
    pub body: IndexBody,
    /// Over [`signed_bytes`].
    pub signature: SignatureBytes,
}

/// What a record's signature covers: the domain, the board owner (so a record
/// cannot be replayed into another board's index), parents, signer and body.
pub fn signed_bytes(
    board_owner: &VerifyingKey,
    parents: &[RecordId],
    signer: &Key,
    body: &IndexBody,
) -> Vec<u8> {
    let mut out = Vec::new();
    ciborium::ser::into_writer(
        &(SIGNING_DOMAIN, Key(*board_owner), parents, signer, body),
        &mut out,
    )
    .expect("CBOR encoding into a Vec cannot fail");
    out
}

impl IndexRecord {
    /// Signs a record. Refuses more than [`MAX_PARENTS`] parents: a writer
    /// holding more heads folds them first (`IndexState::sign_next`).
    pub fn sign(
        board_owner: &VerifyingKey,
        parents: BTreeSet<RecordId>,
        body: IndexBody,
        key: &SigningKey,
    ) -> Result<Self, IndexError> {
        if parents.len() > MAX_PARENTS {
            return Err(IndexError::TooManyParents(parents.len()));
        }
        body.check_limits().map_err(IndexError::Malformed)?;
        check_fold(&body, parents.len()).map_err(IndexError::Malformed)?;
        let parents: Vec<RecordId> = parents.into_iter().collect();
        let signer = Key(key.verifying_key());
        let sig: Signature = key.sign(&signed_bytes(board_owner, &parents, &signer, &body));
        Ok(IndexRecord {
            parents,
            signer,
            body,
            signature: SignatureBytes(sig.to_bytes()),
        })
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        ciborium::ser::into_writer(self, &mut out).expect("CBOR encoding into a Vec cannot fail");
        out
    }

    pub fn id(&self) -> RecordId {
        RecordId(*blake3::hash(&self.encode()).as_bytes())
    }

    /// Everything a record decides alone: its shape, its limits and its
    /// signature. Failing this is the only reason a merge returns `Err`.
    pub fn check(&self, board_owner: &VerifyingKey) -> Result<(), IndexError> {
        if self.parents.len() > MAX_PARENTS {
            return Err(IndexError::TooManyParents(self.parents.len()));
        }
        if !self.parents.windows(2).all(|w| w[0] < w[1]) {
            return Err(IndexError::Malformed(
                "parents not strictly ascending".into(),
            ));
        }
        self.body.check_limits().map_err(IndexError::Malformed)?;
        check_fold(&self.body, self.parents.len()).map_err(IndexError::Malformed)?;
        let msg = signed_bytes(board_owner, &self.parents, &self.signer, &self.body);
        let sig = Signature::from_bytes(&self.signature.0);
        self.signer
            .0
            .verify_strict(&msg, &sig)
            .map_err(|_| IndexError::BadSignature(self.id()))
    }
}

/// A fold joins at least two heads; one with fewer would only add a record.
fn check_fold(body: &IndexBody, parents: usize) -> Result<(), String> {
    if matches!(body, IndexBody::Fold) && parents < 2 {
        return Err("a fold joins fewer than two heads".into());
    }
    Ok(())
}
