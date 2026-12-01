//! Building blocks for tests and example data (client side): a board with
//! members, its posts, and a [`Reader`] for River's public content types.

use std::collections::BTreeSet;
use std::time::Duration;

use ed25519_dalek::SigningKey;
use freetalk_index_core::{IndexBody, IndexRecord, RecordId};
use river_core::room_state::content::{
    DecodedContent, ReplyContentV1, CONTENT_TYPE_REPLY, REPLY_CONTENT_VERSION,
};
use river_core::room_state::member::{AuthorizedMember, Member, MemberId};
use river_core::room_state::member_info::{AuthorizedMemberInfo, MemberInfo};
use river_core::room_state::message::{AuthorizedMessageV1, MessageId, MessageV1, RoomMessageBody};
use river_core::room_state::privacy::SealedBytes;
use river_core::SignedTime;

use crate::archivist::Reader;

pub fn sk(n: u8) -> SigningKey {
    SigningKey::from_bytes(&[n; 32])
}

/// A room's owner and the members it invited (all invited by the owner).
pub struct Board {
    pub owner: SigningKey,
    pub members: Vec<(SigningKey, AuthorizedMember)>,
}

impl Board {
    pub fn new(owner: SigningKey) -> Self {
        Board {
            owner,
            members: Vec::new(),
        }
    }

    pub fn owner_id(&self) -> MemberId {
        MemberId::from(&self.owner.verifying_key())
    }

    /// `who` is invited by `by` (the owner or a member already invited).
    pub fn invite(&mut self, by: &SigningKey, who: SigningKey) -> AuthorizedMember {
        let m = AuthorizedMember::new(
            Member {
                owner_member_id: self.owner_id(),
                invited_by: MemberId::from(&by.verifying_key()),
                member_vk: who.verifying_key(),
            },
            by,
        );
        self.members.push((who, m.clone()));
        m
    }

    pub fn member_info(&self, who: &SigningKey, nickname: &str) -> AuthorizedMemberInfo {
        AuthorizedMemberInfo::new_with_member_key(
            MemberInfo {
                member_id: MemberId::from(&who.verifying_key()),
                version: 0,
                preferred_nickname: SealedBytes::public(nickname.as_bytes().to_vec()),
                deputies: Vec::new(),
            },
            who,
        )
    }

    pub fn sign(
        &self,
        author: &SigningKey,
        secs: u64,
        content: RoomMessageBody,
    ) -> AuthorizedMessageV1 {
        AuthorizedMessageV1::new(
            MessageV1 {
                room_owner: self.owner_id(),
                author: MemberId::from(&author.verifying_key()),
                time: SignedTime::UNIX_EPOCH
                    .checked_add(Duration::from_secs(secs))
                    .expect("in range"),
                content,
            },
            author,
        )
    }
}

/// A titled post filed under `parent` (a category or a post), as FreeTalk
/// sends threads and replies.
pub fn post(title: &str, text: &str, parent: &MessageId) -> RoomMessageBody {
    let reply = ReplyContentV1::new(text.into(), parent.clone(), String::new(), String::new())
        .with_title(title.into());
    RoomMessageBody::Public {
        content_type: CONTENT_TYPE_REPLY,
        content_version: REPLY_CONTENT_VERSION,
        data: reply.encode(),
    }
}

/// River's public content: replies and actions have parents, categories
/// are categories, events are not archived.
pub struct PublicReader;

impl Reader for PublicReader {
    fn parent(&self, m: &AuthorizedMessageV1) -> Option<MessageId> {
        match m.message.content.decode_content()? {
            DecodedContent::Reply(r) => Some(r.target_message_id),
            DecodedContent::Action(a) => Some(a.target),
            _ => None,
        }
    }
    fn is_category(&self, m: &AuthorizedMessageV1) -> bool {
        matches!(
            m.message.content.decode_content(),
            Some(DecodedContent::Category(_))
        )
    }
    fn archivable(&self, m: &AuthorizedMessageV1) -> bool {
        !m.message.content.is_event()
    }
    fn title(&self, root: &AuthorizedMessageV1, _previous: Option<&SealedBytes>) -> SealedBytes {
        let t = match root.message.content.decode_content() {
            Some(DecodedContent::Reply(r)) => r.title,
            Some(DecodedContent::Text(t)) => t.title,
            _ => String::new(),
        };
        SealedBytes::public(t.into_bytes())
    }
    fn is_reply(&self, m: &AuthorizedMessageV1) -> bool {
        matches!(
            m.message.content.decode_content(),
            Some(DecodedContent::Reply(_))
        )
    }
}

/// An owner-signed archivist grant on an empty index (no parents).
pub fn grant(owner: &SigningKey, key: &SigningKey) -> IndexRecord {
    IndexRecord::sign(
        &owner.verifying_key(),
        BTreeSet::new(),
        IndexBody::ArchivistGrant {
            key: freetalk_index_core::Key(key.verifying_key()),
        },
        owner,
    )
    .expect("a grant signs")
}

/// An owner-signed revocation of `grant` keeping `frontier`.
pub fn revoke(
    owner: &SigningKey,
    grant: RecordId,
    frontier: BTreeSet<freetalk_index_core::ArchiveHead>,
) -> IndexRecord {
    IndexRecord::sign(
        &owner.verifying_key(),
        [grant].into(),
        IndexBody::ArchivistRevoke { grant, frontier },
        owner,
    )
    .expect("a revocation signs")
}
