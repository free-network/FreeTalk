//! What this client writes to a board index, as a pure function of the room
//! and the index (`docs/freetalk-plaza-port.md`, phase 0b): the owner's
//! admins following River's deputies, mirrored categories, the moderators'
//! key epoch. Shared with riverctl's `freetalk sync` (`freetalk-client`).

pub use freetalk_client::writer::{write_all, RoomFacts, WriteStop};
