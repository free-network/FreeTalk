//! FreeTalk's client logic, shared by the web UI (`ui/`) and riverctl's
//! headless archivist and sync job (`cli/src/freetalk/`).
//!
//! - [`records`]: FreeTalk's own room records (reports, thread authors'
//!   moderation, polls, votes, poll changes, reposts) and their wire format.

pub mod records;
