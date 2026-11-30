//! FreeTalk categories: `riverctl category create`.
//!
//! A category is a `CONTENT_TYPE_CATEGORY` message. Posts and subcategories
//! name it as their parent. Readers (the UI and `message list`) honour only
//! categories authored by the room owner or one of the owner's deputies (the
//! board admins), so riverctl refuses to publish one for anybody else rather
//! than sending a message every reader would ignore.

use crate::api::ApiClient;
use crate::output::OutputFormat;
use anyhow::Result;
use clap::Subcommand;
use ed25519_dalek::VerifyingKey;
use river_core::room_state::content::{
    CategoryContentV1, CONTENT_TYPE_CATEGORY, DEFAULT_CATEGORY_COLOR,
};
use river_core::room_state::member::MemberId;
use river_core::room_state::message::MessageId;
use river_core::room_state::ChatRoomStateV1;

#[derive(Subcommand)]
pub enum CategoryCommands {
    /// Create a category (room owner or owner deputy only)
    Create {
        /// Room ID (base58-encoded room owner verifying key)
        room_id: String,
        /// Category name
        name: String,
        /// Category description
        #[arg(long)]
        description: Option<String>,
        /// A single emoji shown before the name (default 📁)
        #[arg(long)]
        icon: Option<String>,
        /// Display color as `#rrggbb`
        #[arg(long, default_value = DEFAULT_CATEGORY_COLOR)]
        color: String,
        /// Message ID of the parent category, for a subcategory
        #[arg(long, allow_hyphen_values = true)]
        parent: Option<String>,
    },
}

pub async fn execute(
    command: CategoryCommands,
    api: ApiClient,
    format: OutputFormat,
) -> Result<()> {
    match command {
        CategoryCommands::Create {
            room_id,
            name,
            description,
            icon,
            color,
            parent,
        } => {
            let room_owner_key = super::message::parse_room_id(&room_id)?;
            let parent = parent
                .as_deref()
                .map(super::message::parse_message_id)
                .transpose()?;
            let category = build_category(name, description, icon, color, parent)
                .map_err(|e| anyhow::anyhow!(e))?;

            let id = api.create_category(&room_owner_key, category).await?;

            match format {
                OutputFormat::Human => {
                    println!("Category created successfully (id: {})", id.0 .0)
                }
                OutputFormat::Json => println!(
                    "{}",
                    serde_json::json!({
                        "status": "success",
                        "action": "category_create",
                        "message_id": id.0 .0.to_string(),
                    })
                ),
            }
            Ok(())
        }
    }
}

/// Normalize and validate the user's input into the category to publish:
/// trimmed name (non-empty), empty description/icon dropped, the icon a
/// single emoji-like token, the color `#rrggbb`.
pub(crate) fn build_category(
    name: String,
    description: Option<String>,
    icon: Option<String>,
    color: String,
    parent: Option<MessageId>,
) -> Result<CategoryContentV1, String> {
    let name = name.trim().to_string();
    if name.is_empty() {
        return Err("category name cannot be empty".into());
    }
    let description = description
        .map(|d| d.trim().to_string())
        .filter(|d| !d.is_empty());
    let icon = icon.map(|i| i.trim().to_string()).filter(|i| !i.is_empty());
    if let Some(icon) = &icon {
        if !icon_is_plausible(icon) {
            return Err(format!(
                "icon must be a single emoji, got {}",
                crate::deputies::display_nickname(icon)
            ));
        }
    }
    let color = color.trim().to_string();
    if !is_hex_color(&color) {
        return Err(format!("color must be #rrggbb, got {color:?}"));
    }
    Ok(CategoryContentV1::new(name, description, color)
        .with_icon(icon)
        .with_parent(parent))
}

/// A single emoji, approximated without a grapheme segmenter: no whitespace
/// or control characters, at most one non-emoji-component "base" character
/// (variation selectors, ZWJ sequences, skin tones and keycaps attach to
/// it), and a bounded length.
fn icon_is_plausible(icon: &str) -> bool {
    let is_component = |c: char| {
        matches!(c,
            '\u{200d}'                  // zero-width joiner
            | '\u{fe0e}' | '\u{fe0f}'   // variation selectors
            | '\u{20e3}'                // combining keycap
            | '\u{1f3fb}'..='\u{1f3ff}' // skin tones
            | '\u{e0020}'..='\u{e007f}' // tag sequences (flags)
        )
    };
    let chars: Vec<char> = icon.chars().collect();
    if chars.is_empty()
        || chars.len() > 16
        || chars
            .iter()
            .any(|&c| c.is_whitespace() || c.is_control() || is_invisible_format(c))
    {
        return false;
    }
    // Regional-indicator pairs (flags) are one emoji.
    if chars.len() == 2
        && chars
            .iter()
            .all(|c| ('\u{1f1e6}'..='\u{1f1ff}').contains(c))
    {
        return true;
    }
    // Bases are separated by ZWJ in a ZWJ sequence.
    let mut bases = 0;
    let mut after_zwj = false;
    for &c in &chars {
        if c == '\u{200d}' {
            after_zwj = true;
        } else if !is_component(c) {
            if !after_zwj {
                bases += 1;
            }
            after_zwj = false;
        }
    }
    bases == 1
}

/// Invisible format characters (bidi overrides, zero-width spaces, BOM, soft
/// hyphen) that `char::is_control` misses. ZWJ is allowed: emoji sequences
/// need it.
fn is_invisible_format(c: char) -> bool {
    matches!(c,
        '\u{00ad}'
        | '\u{200b}'..='\u{200c}'
        | '\u{200e}'..='\u{200f}'
        | '\u{202a}'..='\u{202e}'
        | '\u{2060}'..='\u{206f}'
        | '\u{feff}'
    )
}

fn is_hex_color(color: &str) -> bool {
    color.len() == 7 && color.starts_with('#') && color[1..].chars().all(|c| c.is_ascii_hexdigit())
}

/// Refuse a category the room's readers would not honour: the author must be
/// the owner or an owner deputy, and a parent must be a live category by an
/// admin in this room.
pub(crate) fn check_category_create(
    state: &ChatRoomStateV1,
    owner_vk: &VerifyingKey,
    author: MemberId,
    category: &CategoryContentV1,
) -> Result<(), String> {
    let owner = MemberId::from(owner_vk);
    let admins = crate::api::board_admins(state, owner);
    let is_admin = |id: MemberId| id == owner || admins.contains(&id);
    if !is_admin(author) {
        return Err(
            "only the room owner or one of the owner's deputies can create categories; \
             readers ignore categories from anyone else. Ask the owner to deputize you \
             (`riverctl member deputize`)."
                .into(),
        );
    }
    if let Some(parent) = &category.parent_category_id {
        let found = state
            .recent_messages
            .display_messages()
            .find(|m| &m.id() == parent);
        match found {
            None => {
                return Err(format!(
                    "parent category {} not found in this room (deleted or never sent)",
                    parent.0 .0
                ))
            }
            Some(m) if m.message.content.content_type() != CONTENT_TYPE_CATEGORY => {
                return Err(format!("parent {} is not a category", parent.0 .0))
            }
            Some(m) if !is_admin(m.message.author) => {
                return Err(format!(
                    "parent {} is a category by a non-admin, which readers ignore",
                    parent.0 .0
                ))
            }
            Some(_) => {}
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;
    use ed25519_dalek::SigningKey;
    use river_core::room_state::message::{AuthorizedMessageV1, MessageV1, RoomMessageBody};
    use std::time::SystemTime;

    #[derive(Parser)]
    struct Harness {
        #[command(subcommand)]
        command: CategoryCommands,
    }

    #[test]
    fn create_parses_with_defaults_and_options() {
        let CategoryCommands::Create {
            name,
            description,
            icon,
            color,
            parent,
            ..
        } = Harness::try_parse_from(["category", "create", "ROOM", "General"])
            .unwrap()
            .command;
        assert_eq!(name, "General");
        assert_eq!((description, icon, parent), (None, None, None));
        assert_eq!(color, DEFAULT_CATEGORY_COLOR);

        let CategoryCommands::Create {
            description,
            icon,
            color,
            parent,
            ..
        } = Harness::try_parse_from([
            "category",
            "create",
            "ROOM",
            "Sub",
            "--description",
            "d",
            "--icon",
            "💬",
            "--color",
            "#22c55e",
            "--parent",
            "-12",
        ])
        .unwrap()
        .command;
        assert_eq!(description.as_deref(), Some("d"));
        assert_eq!(icon.as_deref(), Some("💬"));
        assert_eq!(color, "#22c55e");
        assert_eq!(parent.as_deref(), Some("-12"));
    }

    #[test]
    fn build_category_validates_input() {
        let cat = build_category(
            "  General ".into(),
            Some("  ".into()),
            Some("💬".into()),
            "#22C55e".into(),
            None,
        )
        .unwrap();
        assert_eq!(cat.name, "General");
        assert_eq!(cat.description, None);
        assert_eq!(cat.icon.as_deref(), Some("💬"));

        assert!(build_category(" ".into(), None, None, "#000000".into(), None).is_err());
        assert!(build_category("n".into(), None, None, "red".into(), None).is_err());
        assert!(build_category("n".into(), None, None, "#12345".into(), None).is_err());
        assert!(
            build_category("n".into(), None, Some("ab".into()), "#000000".into(), None).is_err()
        );
    }

    #[test]
    fn icon_accepts_single_emoji_only() {
        for ok in ["📁", "❤️", "👍🏽", "👩‍💻", "🇦🇹", "1️⃣", "x"] {
            assert!(icon_is_plausible(ok), "{ok} should be accepted");
        }
        for bad in ["📁📁", "ab", "a b", "\u{202e}", "🇦🇹🇦🇹"] {
            assert!(!icon_is_plausible(bad), "{bad:?} should be refused");
        }
    }

    fn sk(b: u8) -> SigningKey {
        SigningKey::from_bytes(&[b; 32])
    }

    fn category_by(author: &SigningKey, owner: &SigningKey) -> AuthorizedMessageV1 {
        AuthorizedMessageV1::new(
            MessageV1 {
                room_owner: MemberId::from(&owner.verifying_key()),
                author: MemberId::from(&author.verifying_key()),
                content: RoomMessageBody::category(CategoryContentV1::new(
                    "P".into(),
                    None,
                    DEFAULT_CATEGORY_COLOR.into(),
                )),
                time: SystemTime::UNIX_EPOCH.into(),
            },
            author,
        )
    }

    #[test]
    fn only_admins_may_create_and_parent_must_be_an_admin_category() {
        let owner = sk(31);
        let stranger = sk(32);
        let owner_vk = owner.verifying_key();
        let cat = |parent| {
            CategoryContentV1::new("C".into(), None, DEFAULT_CATEGORY_COLOR.into())
                .with_parent(parent)
        };
        let mut state = ChatRoomStateV1::default();

        assert!(
            check_category_create(&state, &owner_vk, MemberId::from(&owner_vk), &cat(None)).is_ok()
        );
        let err = check_category_create(
            &state,
            &owner_vk,
            MemberId::from(&stranger.verifying_key()),
            &cat(None),
        )
        .unwrap_err();
        assert!(err.contains("deputies"), "{err}");

        let good_parent = category_by(&owner, &owner);
        let bad_parent = category_by(&stranger, &owner);
        let post = AuthorizedMessageV1::new(
            MessageV1 {
                room_owner: MemberId::from(&owner_vk),
                author: MemberId::from(&owner_vk),
                content: RoomMessageBody::public("not a category".into()),
                time: SystemTime::UNIX_EPOCH.into(),
            },
            &owner,
        );
        state.recent_messages.messages =
            vec![good_parent.clone(), bad_parent.clone(), post.clone()];
        let me = MemberId::from(&owner_vk);
        assert!(check_category_create(&state, &owner_vk, me, &cat(Some(good_parent.id()))).is_ok());
        assert!(
            check_category_create(&state, &owner_vk, me, &cat(Some(bad_parent.id())))
                .unwrap_err()
                .contains("non-admin")
        );
        assert!(
            check_category_create(&state, &owner_vk, me, &cat(Some(post.id())))
                .unwrap_err()
                .contains("not a category")
        );
        assert!(check_category_create(
            &state,
            &owner_vk,
            me,
            &cat(Some(MessageId(freenet_scaffold::util::FastHash(1))))
        )
        .unwrap_err()
        .contains("not found"));
    }
}
