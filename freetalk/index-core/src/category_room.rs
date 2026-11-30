//! Phase 5: the owner key of a restricted category's room.
//!
//! A River room's only parameter is its owner key, so each restricted
//! category's room gets its own, derived from the board owner's signing key
//! and the category id. The board owner can always derive it again; nobody
//! else can. Client side only (the `seal` feature): the contract never
//! derives anything.

use ed25519_dalek::SigningKey;
use river_core::room_state::message::MessageId;

/// BLAKE3 `derive_key` context. Changing it moves every category room.
pub const CATEGORY_ROOM_CONTEXT: &str = "freetalk category room v1";

/// The bytes a category id contributes: River's 64-bit message hash,
/// little-endian.
pub fn category_id_bytes(category: &MessageId) -> [u8; 8] {
    category.0 .0.to_le_bytes()
}

/// The signing key of `category`'s room on `board_owner`'s board:
/// `derive_key("freetalk category room v1", board_owner_sk || category_id)`
/// as an ed25519 seed. Derive it only on the board owner's client, and keep
/// it only where River keeps the owner keys of rooms the user owns.
pub fn category_room_key(board_owner: &SigningKey, category: &MessageId) -> SigningKey {
    let mut input = Vec::with_capacity(40);
    input.extend_from_slice(&board_owner.to_bytes());
    input.extend_from_slice(&category_id_bytes(category));
    let seed = blake3::derive_key(CATEGORY_ROOM_CONTEXT, &input);
    SigningKey::from_bytes(&seed)
}
