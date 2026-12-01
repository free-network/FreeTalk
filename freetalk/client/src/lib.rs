//! FreeTalk's client logic, shared by the web UI (`ui/`) and riverctl's
//! headless archivist and sync job (`cli/src/freetalk/`).
//!
//! - [`records`]: FreeTalk's own room records (reports, thread authors'
//!   moderation, polls, votes, poll changes, reposts) and their wire format.
//! - [`reconcile`]: the category room sync job's plan and the River
//!   deltas that carry it out.
//! - [`reader`]: how the archivist reads a room ([`reader::RoomReader`]).
//! - `fixtures` (feature `fixtures`): a board for the headless archivist's
//!   tests, with grants, a revoked archivist and a pending invite.
//! - [`job`]: one archivist run over a board ([`job::build_job`],
//!   [`job::plan`]) and the owner's archivist grants.
//! - [`writer`]: what the owner or an admin writes to the board index
//!   (admins following River's deputies, mirrored categories, the
//!   moderators' key epoch).
//! - [`protocol`]: the board index's and archives' contract keys and their
//!   legacy generations.

#[cfg(any(test, feature = "fixtures"))]
pub mod fixtures;
pub mod job;
pub mod protocol;
pub mod reader;
pub mod reconcile;
pub mod records;
pub mod writer;
