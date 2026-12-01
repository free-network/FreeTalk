//! FreeTalk's client logic, shared by the web UI (`ui/`) and riverctl's
//! headless archivist and sync job (`cli/src/freetalk/`).
//!
//! - [`records`]: FreeTalk's own room records (reports, thread authors'
//!   moderation, polls, votes, poll changes, reposts) and their wire format.
//! - [`reader`]: how the archivist reads a room ([`reader::RoomReader`]).
//! - [`protocol`]: the board index's and archives' contract keys and their
//!   legacy generations.

pub mod protocol;
pub mod reader;
pub mod records;
