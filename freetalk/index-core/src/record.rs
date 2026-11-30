//! The signed records of a board index and the checks a record decides alone.

use std::collections::BTreeSet;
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

/// What a grant lets its principal do. Phase 0 enforces only
/// `ManageCategories`; the rest are data for later phases. Variant names are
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
    },
    /// One page of a large frontier; carries no authority of its own.
    FrontierPage { entries: BTreeSet<RecordId> },
}

impl IndexBody {
    /// A category record without a layout (phase 0's shape).
    pub fn category(category: MessageId, content: Option<CategoryContentV1>) -> Self {
        IndexBody::Category {
            category,
            content,
            layout: None,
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
            IndexBody::AdminAdd { .. } | IndexBody::GroupAdd { .. } => Ok(()),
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
            IndexBody::Category { content, .. } => {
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
}

impl Kind {
    pub const ALL: [Kind; 6] = [
        Kind::Admin,
        Kind::Group,
        Kind::GroupMembership,
        Kind::Grant,
        Kind::Category,
        Kind::FrontierPage,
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
    /// Signs a record. Refuses more than [`MAX_PARENTS`] parents (phase 0
    /// writes no folds; see "Phase 0 decisions" in docs/freetalk-plaza-port.md).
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
        let msg = signed_bytes(board_owner, &self.parents, &self.signer, &self.body);
        let sig = Signature::from_bytes(&self.signature.0);
        self.signer
            .0
            .verify_strict(&msg, &sig)
            .map_err(|_| IndexError::BadSignature(self.id()))
    }
}
