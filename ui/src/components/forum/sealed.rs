//! Moderation on private boards (leftovers of phase 3): the board index is
//! a public contract, so on a private board no readable words go into it.
//!
//! - **Reasons** (moderation, suspensions, lifts, report resolutions) are
//!   sealed to the moderators' current key epoch ([`Sealed::Epoch`]): only
//!   moderators read why. The reason's code stays readable.
//! - **Titles** (retitle, split), **purge notices**, **warnings** and
//!   **category content** (the layout editor's records) are sealed to the
//!   board room's River secret ([`Sealed::Room`]): every member reads them,
//!   as they read the room, and nobody else does.
//!
//! Everyone else sees what the records do (a hidden post is hidden, a
//! closed thread closed) without the words. Sealing uses the index core's
//! AES-256-GCM `seal` with a nonce derived from the key and the plaintext,
//! so it needs no randomness.

use std::collections::HashMap;

use freetalk_index_core::seal::{open, seal, EpochKey, Keyring};
use freetalk_index_core::{
    EpochScope, IndexBody, MemberAction, ModAction, ModReason, RecordId, Sealed,
};
use river_core::room_state::content::CategoryContentV1;

/// What this client seals with on a private board.
#[derive(Clone, Default)]
pub struct Sealer {
    /// The moderators' sealable epoch and its key, when this client holds it.
    pub epoch: Option<(RecordId, EpochKey)>,
    /// The board room's current secret: (version, key).
    pub room: Option<(u32, [u8; 32])>,
}

/// Said instead of a reason this client cannot open.
pub const SEALED_REASON: &str = "Reason sealed to the moderators";
/// Said instead of a title or notice this client cannot open.
pub const SEALED_TEXT: &str = "Sealed to the board's members";

impl Sealer {
    /// For `board` (a private board's room data) as this client holds it.
    pub fn new(
        keyring: Option<&Keyring>,
        sealable: Option<RecordId>,
        secrets: &HashMap<u32, [u8; 32]>,
        current_version: Option<u32>,
    ) -> Self {
        Sealer {
            epoch: sealable.and_then(|id| keyring?.keys.get(&id).map(|k| (id, *k))),
            room: current_version.and_then(|v| secrets.get(&v).map(|k| (v, *k))),
        }
    }

    fn to_room(&self, text: &str) -> Result<Sealed, String> {
        let (version, key) = self
            .room
            .ok_or("This private board's key hasn't reached this device yet.")?;
        Ok(Sealed::Room {
            version,
            sealed: seal(&key, text.as_bytes()),
        })
    }

    fn to_epoch(&self, text: &str) -> Result<Sealed, String> {
        let (epoch, key) = self.epoch.ok_or(
            "The moderators' key has not reached this device yet: choose a reason code \
             without text, or try again after the next sync.",
        )?;
        Ok(Sealed::Epoch {
            epoch,
            sealed: seal(&key, text.as_bytes()),
        })
    }

    fn reason(&self, r: ModReason, to_room: bool) -> Result<ModReason, String> {
        if r.text.is_empty() || r.sealed.is_some() {
            return Ok(r);
        }
        let sealed = if to_room {
            self.to_room(&r.text)?
        } else {
            self.to_epoch(&r.text)?
        };
        Ok(ModReason::sealed(r.code, sealed))
    }

    /// `body` with every readable word sealed (see the module docs).
    pub fn seal_body(&self, body: IndexBody) -> Result<IndexBody, String> {
        Ok(match body {
            IndexBody::Moderate { action, reason } => {
                let action = match action {
                    ModAction::Retitle { post, title, .. } if !title.is_empty() => {
                        ModAction::Retitle {
                            post,
                            sealed_title: Some(self.to_room(&title)?),
                            title: String::new(),
                        }
                    }
                    ModAction::Split {
                        post, to, title, ..
                    } if !title.is_empty() => ModAction::Split {
                        post,
                        to,
                        sealed_title: Some(self.to_room(&title)?),
                        title: String::new(),
                    },
                    ModAction::Notice {
                        post,
                        category,
                        text,
                        ..
                    } if !text.is_empty() => ModAction::Notice {
                        post,
                        category,
                        sealed_text: Some(self.to_room(&text)?),
                        text: String::new(),
                    },
                    a => a,
                };
                IndexBody::Moderate {
                    action,
                    reason: self.reason(reason, false)?,
                }
            }
            // A warning is for the warned member: sealed to the room.
            IndexBody::Member { action, reason } => {
                let to_room = matches!(action, MemberAction::Warn { .. });
                IndexBody::Member {
                    reason: self.reason(reason, to_room)?,
                    action,
                }
            }
            IndexBody::Resolve {
                report,
                resolved,
                action,
                links,
                reason,
            } => IndexBody::Resolve {
                report,
                resolved,
                action,
                links,
                reason: self.reason(reason, false)?,
            },
            // Phase 7: a denial's reason, to the moderators.
            IndexBody::FileDeny {
                file,
                denied,
                reason,
            } => IndexBody::FileDeny {
                file,
                denied,
                reason: self.reason(reason, false)?,
            },
            // The parent stays readable (authority reads it); the rest is
            // sealed whole.
            IndexBody::Category {
                category,
                content: Some(c),
                layout,
                sealed: None,
            } => {
                let mut bytes = Vec::new();
                ciborium::ser::into_writer(&c, &mut bytes).map_err(|e| e.to_string())?;
                let (version, key) = self
                    .room
                    .ok_or("This private board's key hasn't reached this device yet.")?;
                IndexBody::Category {
                    category,
                    content: Some(placeholder(&c)),
                    layout,
                    sealed: Some(Sealed::Room {
                        version,
                        sealed: seal(&key, &bytes),
                    }),
                }
            }
            b => b,
        })
    }
}

/// A sealed category's readable part: its parent only.
pub fn placeholder(c: &CategoryContentV1) -> CategoryContentV1 {
    CategoryContentV1 {
        name: String::new(),
        description: None,
        icon: None,
        color: String::new(),
        parent_category_id: c.parent_category_id.clone(),
    }
}

/// Opens `s` with the epoch keys in `keyring` or the room's `secrets`.
pub fn open_bytes(
    s: &Sealed,
    keyring: Option<&Keyring>,
    secrets: &HashMap<u32, [u8; 32]>,
) -> Option<Vec<u8>> {
    match s {
        Sealed::Epoch { epoch, sealed } => open(keyring?.keys.get(epoch)?, sealed),
        Sealed::Room { version, sealed } => open(secrets.get(version)?, sealed),
    }
}

/// [`open_bytes`] as text.
pub fn open_text(
    s: &Sealed,
    keyring: Option<&Keyring>,
    secrets: &HashMap<u32, [u8; 32]>,
) -> Option<String> {
    String::from_utf8(open_bytes(s, keyring, secrets)?).ok()
}

/// A reason's text as this client reads it: the plain text, the opened
/// sealed text, or `None` (sealed and not for this client).
pub fn reason_text(
    r: &ModReason,
    keyring: Option<&Keyring>,
    secrets: &HashMap<u32, [u8; 32]>,
) -> Option<String> {
    match &r.sealed {
        None => Some(r.text.clone()),
        Some(s) => open_text(s, keyring, secrets),
    }
}

/// A sealed category record's content, opened.
pub fn open_category(s: &Sealed, secrets: &HashMap<u32, [u8; 32]>) -> Option<CategoryContentV1> {
    let bytes = open_bytes(s, None, secrets)?;
    ciborium::de::from_reader(bytes.as_slice()).ok()
}

/// `view` with the sealed titles and notices of its winning records opened
/// with the room's `secrets` (a member's view of a private board); one this
/// client cannot open shows [`SEALED_TEXT`].
pub fn open_view(
    view: &freetalk_index_core::ModerationView,
    index: &crate::board_index::BoardIndex,
    secrets: &HashMap<u32, [u8; 32]>,
) -> freetalk_index_core::ModerationView {
    let mut v = view.clone();
    let action = |id: &RecordId| match index.state.records().get(id).map(|r| &r.body) {
        Some(IndexBody::Moderate { action, .. }) => Some(action.clone()),
        _ => None,
    };
    for (id, title) in v.titles.values_mut() {
        if let Some(ModAction::Retitle {
            sealed_title: Some(s),
            ..
        })
        | Some(ModAction::Split {
            sealed_title: Some(s),
            ..
        }) = action(id)
        {
            *title = open_text(&s, None, secrets)
                .filter(|t| !t.contains(['\n', '\r']))
                .unwrap_or_else(|| SEALED_TEXT.to_string());
        }
    }
    for (id, _, text) in v.notices.values_mut() {
        if let Some(ModAction::Notice {
            sealed_text: Some(s),
            ..
        }) = action(id)
        {
            *text = open_text(&s, None, secrets).unwrap_or_else(|| SEALED_TEXT.to_string());
        }
    }
    v
}

/// `index`'s categories with every sealed winning record's content opened
/// with the room's `secrets` (one this client cannot open shows as
/// "Sealed category", in place); `None` when nothing is sealed.
pub fn open_categories(
    index: &crate::board_index::BoardIndex,
    secrets: &HashMap<u32, [u8; 32]>,
) -> Option<
    std::collections::BTreeMap<
        river_core::room_state::message::MessageId,
        freetalk_index_core::CategoryView,
    >,
> {
    let sealed_of = |id: &RecordId| match index.state.records().get(id).map(|r| &r.body) {
        Some(IndexBody::Category {
            sealed: Some(s), ..
        }) => Some(s.clone()),
        _ => None,
    };
    if !index
        .view
        .categories
        .values()
        .any(|v| v.content.is_some() && sealed_of(&v.record).is_some())
    {
        return None;
    }
    let mut out = index.view.categories.clone();
    for v in out.values_mut() {
        let (Some(shown), Some(s)) = (v.content.as_ref(), sealed_of(&v.record)) else {
            continue;
        };
        // The readable parent is the one authority checked: it wins.
        let parent = shown.parent_category_id.clone();
        v.content = Some(match open_category(&s, secrets) {
            Some(c) => CategoryContentV1 {
                parent_category_id: parent,
                ..c
            },
            None => CategoryContentV1 {
                name: "Sealed category".to_string(),
                parent_category_id: parent,
                ..placeholder(shown)
            },
        });
    }
    Some(out)
}

/// The moderators' epoch this client may seal to.
pub fn sealable(view: &freetalk_index_core::AuthorityView) -> Option<RecordId> {
    view.sealable_epoch(&EpochScope::Moderators)
}

#[cfg(test)]
mod tests {
    use super::*;
    use freenet_scaffold::util::FastHash;
    use freetalk_index_core::ReasonCode;
    use river_core::room_state::message::MessageId;

    fn sealer() -> (Sealer, Keyring, HashMap<u32, [u8; 32]>) {
        let epoch = RecordId([4; 32]);
        let mut keyring = Keyring {
            keys: Default::default(),
        };
        keyring.keys.insert(epoch, [9; 32]);
        let secrets: HashMap<u32, [u8; 32]> = [(2, [7; 32])].into();
        let s = Sealer::new(Some(&keyring), Some(epoch), &secrets, Some(2));
        (s, keyring, secrets)
    }

    #[test]
    fn reasons_go_to_the_moderators_and_words_to_the_room() {
        let (s, keyring, secrets) = sealer();
        let post = MessageId(FastHash(1));
        let body = s
            .seal_body(IndexBody::Moderate {
                action: ModAction::Retitle {
                    post: post.clone(),
                    title: "New title".into(),
                    sealed_title: None,
                },
                reason: ModReason::new(ReasonCode::Spam, "the old one was spam"),
            })
            .unwrap();
        let IndexBody::Moderate {
            action:
                ModAction::Retitle {
                    title,
                    sealed_title: Some(t),
                    ..
                },
            reason,
        } = &body
        else {
            panic!("sealed retitle");
        };
        assert!(title.is_empty() && reason.text.is_empty());
        assert_eq!(reason.code, ReasonCode::Spam);
        // A member opens the title, not the reason.
        assert_eq!(open_text(t, None, &secrets).as_deref(), Some("New title"));
        assert_eq!(reason_text(reason, None, &secrets), None);
        // A moderator opens both.
        assert_eq!(
            reason_text(reason, Some(&keyring), &secrets).as_deref(),
            Some("the old one was spam")
        );
        // Nothing readable is left in the record's bytes.
        let bytes = freetalk_index_core::IndexRecord::sign(
            &ed25519_dalek::SigningKey::from_bytes(&[1; 32]).verifying_key(),
            Default::default(),
            body,
            &ed25519_dalek::SigningKey::from_bytes(&[1; 32]),
        )
        .unwrap()
        .encode();
        let hay = String::from_utf8_lossy(&bytes);
        assert!(!hay.contains("New title") && !hay.contains("spam"));
    }

    #[test]
    fn a_warning_is_sealed_to_the_room_and_a_category_whole() {
        let (s, _, secrets) = sealer();
        let warned = freetalk_index_core::Key(
            ed25519_dalek::SigningKey::from_bytes(&[3; 32]).verifying_key(),
        );
        let IndexBody::Member { reason, .. } = s
            .seal_body(IndexBody::Member {
                action: MemberAction::Warn { member: warned },
                reason: ModReason::new(ReasonCode::Abuse, "Mind your tone"),
            })
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(
            reason_text(&reason, None, &secrets).as_deref(),
            Some("Mind your tone")
        );
        let parent = MessageId(FastHash(5));
        let c = CategoryContentV1 {
            name: "Secret plans".into(),
            description: Some("Only for us".into()),
            icon: None,
            color: "#123456".into(),
            parent_category_id: Some(parent.clone()),
        };
        let IndexBody::Category {
            content: Some(shown),
            sealed: Some(sealed),
            ..
        } = s
            .seal_body(IndexBody::category(MessageId(FastHash(6)), Some(c.clone())))
            .unwrap()
        else {
            panic!()
        };
        assert!(shown.name.is_empty() && shown.description.is_none());
        assert_eq!(shown.parent_category_id, Some(parent));
        assert_eq!(open_category(&sealed, &secrets), Some(c));
    }

    #[test]
    fn without_the_moderators_key_only_a_code_can_be_given() {
        let secrets: HashMap<u32, [u8; 32]> = [(2, [7; 32])].into();
        let s = Sealer::new(None, None, &secrets, Some(2));
        let hide = |text: &str| IndexBody::Moderate {
            action: ModAction::Hide {
                post: MessageId(FastHash(1)),
            },
            reason: ModReason::new(ReasonCode::Spam, text),
        };
        assert!(s.seal_body(hide("why")).is_err());
        assert!(s.seal_body(hide("")).is_ok());
    }
}
