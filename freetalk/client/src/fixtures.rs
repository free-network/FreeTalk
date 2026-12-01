//! A fixture board for the headless archivist and sync job (tests of this
//! crate and riverctl's `freetalk sync`): a public board room at its message
//! cap, its board index with archivist grants (one standing, one revoked),
//! and a restricted category whose private room has a pending invite and a
//! member who was removed from its access group. Keys come from fixed bytes,
//! so it is the same on every build.

use std::collections::{BTreeSet, HashMap};

use ed25519_dalek::SigningKey;
use freetalk_archive_core::fixtures::{post, Board};
use freetalk_index_core::{
    IndexBody, IndexDelta, IndexRecord, IndexState, Key, Principal, RecordId,
};
use river_core::room_state::configuration::{AuthorizedConfigurationV1, Configuration};
use river_core::room_state::content::{
    CategoryContentV1, CATEGORY_CONTENT_VERSION, CONTENT_TYPE_CATEGORY, DEFAULT_CATEGORY_COLOR,
};
use river_core::room_state::member::MemberId;
use river_core::room_state::member_info::{AuthorizedMemberInfo, MemberInfo};
use river_core::room_state::message::{MessageId, RoomMessageBody};
use river_core::room_state::privacy::{
    PrivacyMode, RoomCipherSpec, RoomDisplayMetadata, SealedBytes,
};
use river_core::room_state::secret::{
    AuthorizedEncryptedSecretForMember, AuthorizedSecretVersionRecord, EncryptedSecretForMemberV1,
    SecretVersionRecordV1,
};
use river_core::room_state::{ChatRoomParametersV1, ChatRoomStateV1};
use river_core::SignedTime;

use crate::job::RoomInput;

pub fn sk(n: u8) -> SigningKey {
    SigningKey::from_bytes(&[n; 32])
}

/// The board room's message cap: small, so the fixture is past the
/// archivist's trigger (80%).
pub const BOARD_CAP: usize = 10;

/// The fixture board, its index and its restricted category's room.
pub struct HeadlessBoard {
    /// Board owner (riverctl holds this key in the owner's tests).
    pub owner: SigningKey,
    /// Board admin: the owner's deputy, an index admin, with a standing
    /// archivist grant.
    pub admin: SigningKey,
    /// Bob: a member who posts.
    pub bob: SigningKey,
    /// Alice: in the restricted category's access group, not yet in its
    /// room (a pending invite).
    pub alice: SigningKey,
    /// Dave: in the restricted category's room, not in its access group
    /// (removed, waiting for sync).
    pub dave: SigningKey,
    /// Rita: an archivist whose grant the owner revoked.
    pub rita: SigningKey,
    pub general: MessageId,
    /// The restricted category.
    pub staff: MessageId,
    pub board_room: ChatRoomStateV1,
    pub index: IndexState,
    pub admin_grant: RecordId,
    pub rita_grant: RecordId,
    pub rita_revocation: RecordId,
    pub staff_room_key: SigningKey,
    pub staff_room: ChatRoomStateV1,
    pub staff_secret: [u8; 32],
}

fn at(secs: u64) -> SignedTime {
    SignedTime::UNIX_EPOCH
        .checked_add(std::time::Duration::from_secs(secs))
        .expect("in range")
}

fn info(who: &SigningKey, nickname: SealedBytes, deputies: Vec<MemberId>) -> AuthorizedMemberInfo {
    AuthorizedMemberInfo::new_with_member_key(
        MemberInfo {
            member_id: MemberId::from(&who.verifying_key()),
            version: 0,
            preferred_nickname: nickname,
            deputies,
        },
        who,
    )
}

fn write(
    index: &mut IndexState,
    owner: &SigningKey,
    signer: &SigningKey,
    body: IndexBody,
) -> RecordId {
    let ov = owner.verifying_key();
    let r = IndexRecord::sign(&ov, index.heads(), body, signer).expect("a fixture record signs");
    let id = r.id();
    index
        .apply_delta(&ov, &IndexDelta { records: vec![r] })
        .expect("a fixture record applies");
    id
}

impl HeadlessBoard {
    pub fn new() -> Self {
        let (owner, admin, alice, dave, bob, rita) = (sk(1), sk(2), sk(3), sk(4), sk(5), sk(6));
        let owner_vk = owner.verifying_key();

        // The board room: public, capped at BOARD_CAP messages.
        let mut b = Board::new(owner.clone());
        for who in [&admin, &alice, &dave, &bob] {
            b.invite(&owner, who.clone());
        }
        let mut room = ChatRoomStateV1 {
            configuration: AuthorizedConfigurationV1::new(
                Configuration {
                    owner_member_id: b.owner_id(),
                    max_recent_messages: BOARD_CAP,
                    display: RoomDisplayMetadata::public("Headless board".into(), None),
                    ..Configuration::forum()
                },
                &owner,
            ),
            ..Default::default()
        };
        room.members.members = b.members.iter().map(|(_, m)| m.clone()).collect();
        let admin_id = MemberId::from(&admin.verifying_key());
        room.member_info.member_info = vec![
            info(
                &owner,
                SealedBytes::public(b"Owner".to_vec()),
                vec![admin_id],
            ),
            b.member_info(&admin, "Admin"),
            b.member_info(&alice, "Alice"),
            b.member_info(&dave, "Dave"),
            b.member_info(&bob, "Bob"),
        ];
        let category =
            CategoryContentV1::new("General".into(), None, DEFAULT_CATEGORY_COLOR.into());
        let general_msg = b.sign(
            &owner,
            1,
            RoomMessageBody::public_raw(
                CONTENT_TYPE_CATEGORY,
                CATEGORY_CONTENT_VERSION,
                category.encode(),
            ),
        );
        let general = general_msg.id();
        let mut msgs = vec![general_msg];
        // Four threads and a lone post, oldest first: with the category, at the cap.
        let threads: [(&SigningKey, &str, Option<&SigningKey>); 4] = [
            (&bob, "Oldest thread", Some(&admin)),
            (&alice, "Second thread", Some(&dave)),
            (&bob, "Third thread", Some(&alice)),
            (&admin, "Newest thread", Some(&bob)),
        ];
        let mut t = 10;
        for (author, title, replier) in threads {
            let root = b.sign(author, t, post(title, "text", &general));
            let root_id = root.id();
            msgs.push(root);
            t += 10;
            if let Some(r) = replier {
                msgs.push(b.sign(r, t, post("", "a reply", &root_id)));
                t += 10;
            }
        }
        msgs.push(b.sign(&dave, t, post("Dave's thread", "text", &general)));
        room.recent_messages.messages = msgs;
        let board_room = room
            .normalized(&ChatRoomParametersV1 { owner: owner_vk })
            .expect("the fixture board room is valid");
        assert_eq!(board_room.recent_messages.messages.len(), BOARD_CAP);

        // The restricted category and its private room, owned by the key
        // derived from the board owner's.
        let staff = MessageId(freenet_scaffold::util::FastHash(4242));
        let staff_room_key = freetalk_index_core::category_room::category_room_key(&owner, &staff);
        let staff_secret = [7u8; 32];
        let staff_room = private_room(&staff_room_key, &staff_secret, &[&dave]);

        // The board index.
        let mut index = IndexState::default();
        write(
            &mut index,
            &owner,
            &owner,
            IndexBody::AdminAdd {
                key: Key(admin.verifying_key()),
            },
        );
        let admin_grant = write(
            &mut index,
            &owner,
            &owner,
            IndexBody::ArchivistGrant {
                key: Key(admin.verifying_key()),
            },
        );
        let rita_grant = write(
            &mut index,
            &owner,
            &owner,
            IndexBody::ArchivistGrant {
                key: Key(rita.verifying_key()),
            },
        );
        let rita_revocation = write(
            &mut index,
            &owner,
            &owner,
            IndexBody::ArchivistRevoke {
                grant: rita_grant,
                frontier: BTreeSet::new(),
            },
        );
        let access = write(
            &mut index,
            &owner,
            &owner,
            IndexBody::GroupCreate {
                name: "Restricted category: access".into(),
                owners: BTreeSet::new(),
                members: [Principal::Key(Key(alice.verifying_key()))].into(),
            },
        );
        write(
            &mut index,
            &owner,
            &owner,
            IndexBody::CategoryRoom {
                category: staff.clone(),
                room_owner_vk: Key(staff_room_key.verifying_key()),
                access,
                moderators: None,
            },
        );

        HeadlessBoard {
            owner,
            admin,
            bob,
            alice,
            dave,
            rita,
            general,
            staff,
            board_room,
            index,
            admin_grant,
            rita_grant,
            rita_revocation,
            staff_room_key,
            staff_room,
            staff_secret,
        }
    }

    /// Leftovers: the admin's client wrote `n` records at once (reply
    /// pages, which do nothing), all on the same heads, so the index has `n`
    /// heads, more than one record lists: a writer folds them first.
    pub fn widen(&mut self, n: usize) {
        let ov = self.owner.verifying_key();
        let base = self.index.heads();
        let records: Vec<IndexRecord> = (0..n)
            .map(|i| {
                IndexRecord::sign(
                    &ov,
                    base.clone(),
                    IndexBody::ReplyPage {
                        entries: [MessageId(freenet_scaffold::util::FastHash(
                            900_000 + i as i64,
                        ))]
                        .into(),
                    },
                    &self.admin,
                )
                .expect("a fixture record signs")
            })
            .collect();
        self.index
            .apply_delta(&ov, &IndexDelta { records })
            .expect("the burst applies");
    }

    pub fn board_input(&self) -> RoomInput {
        RoomInput {
            owner_vk: self.owner.verifying_key(),
            state: self.board_room.clone(),
            secrets: HashMap::new(),
            current_version: None,
        }
    }

    pub fn staff_input(&self) -> RoomInput {
        RoomInput {
            owner_vk: self.staff_room_key.verifying_key(),
            state: self.staff_room.clone(),
            secrets: HashMap::from([(0, self.staff_secret)]),
            current_version: Some(0),
        }
    }
}

impl Default for HeadlessBoard {
    fn default() -> Self {
        Self::new()
    }
}

fn seal(secret: &[u8; 32], text: &str) -> SealedBytes {
    let (ciphertext, nonce) =
        river_core::ecies::encrypt_with_symmetric_key(secret, text.as_bytes());
    SealedBytes::Private {
        ciphertext,
        nonce,
        secret_version: 0,
        declared_len_bytes: text.len() as u32,
    }
}

/// A private room as River creates one (secret v0 wrapped to the owner,
/// sealed name and nickname, forum caps) with `members` invited by the owner
/// and holding the secret.
pub fn private_room(
    owner: &SigningKey,
    secret: &[u8; 32],
    members: &[&SigningKey],
) -> ChatRoomStateV1 {
    let owner_vk = owner.verifying_key();
    let owner_id = MemberId::from(&owner_vk);
    let mut b = Board::new(owner.clone());
    let mut state = ChatRoomStateV1::default();
    state
        .secrets
        .versions
        .push(AuthorizedSecretVersionRecord::new(
            SecretVersionRecordV1 {
                version: 0,
                cipher_spec: RoomCipherSpec::Aes256Gcm,
                created_at: at(1),
            },
            owner,
        ));
    let wrap = |vk: &ed25519_dalek::VerifyingKey| {
        let (ciphertext, nonce, ephemeral) =
            river_core::ecies::encrypt_secret_for_member(secret, vk);
        AuthorizedEncryptedSecretForMember::new(
            EncryptedSecretForMemberV1 {
                member_id: MemberId::from(vk),
                secret_version: 0,
                ciphertext,
                nonce,
                sender_ephemeral_public_key: ephemeral.to_bytes(),
                provider: owner_id,
            },
            owner,
        )
    };
    state.secrets.encrypted_secrets.push(wrap(&owner_vk));
    for m in members {
        state
            .secrets
            .encrypted_secrets
            .push(wrap(&m.verifying_key()));
        b.invite(owner, (*m).clone());
    }
    state.secrets.current_version = 0;
    state.configuration = AuthorizedConfigurationV1::new(
        Configuration {
            owner_member_id: owner_id,
            privacy_mode: PrivacyMode::Private,
            display: RoomDisplayMetadata {
                name: seal(secret, "Staff room"),
                description: None,
            },
            ..Configuration::forum()
        },
        owner,
    );
    state.members.members = b.members.iter().map(|(_, m)| m.clone()).collect();
    state.member_info.member_info = std::iter::once(info(owner, seal(secret, "Owner"), Vec::new()))
        .chain(
            members
                .iter()
                .map(|m| info(m, seal(secret, "Member"), Vec::new())),
        )
        .collect();
    state
        .normalized(&ChatRoomParametersV1 { owner: owner_vk })
        .expect("the fixture private room is valid")
}
