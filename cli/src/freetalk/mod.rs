//! FreeTalk: `riverctl freetalk sync <BOARD>`, a board's background jobs
//! without the app (docs/freetalk-plaza-port.md, "Headless archivist
//! decisions"; FREETALK.md, "Running the archivist headless").
//!
//! For a board whose owner key, or an admin's, riverctl holds:
//!
//! - the **archivist** (phase 6): archives threads into the board's archive
//!   contracts before River prunes them, with the app's planner, under the
//!   owner's key or an admin's archivist grant; on the owner's key it also
//!   keeps the index's archivist grants in step with the admins;
//! - the **category room sync** (phase 5): invites, removals, copied board
//!   bans and deputies in each restricted category's room. Invites and
//!   deputies need the owner's key; an admin only bans (as the room's
//!   deputy) and is told what waits for the owner;
//! - the **index writer** (phase 0b): on the owner's key the index's admins
//!   follow River's deputies; on the owner's or an admin's key the room's
//!   categories are mirrored and the moderators' key epoch rotates.
//!
//! `--once` runs one pass; otherwise it runs a pass every `--interval`
//! seconds until interrupted, keeping what it read, so an archive the
//! network lost is PUT again from its copy. Every write is a signed record
//! the contracts merge: it is safe beside the app or a second riverctl
//! running the same jobs.

pub mod node;
pub mod sync;

use std::time::Duration;

use anyhow::{anyhow, Result};
use clap::Subcommand;
use ed25519_dalek::VerifyingKey;
use river_core::room_state::{ChatRoomStateV1, ChatRoomStateV1Delta};

use crate::api::ApiClient;
use crate::output::OutputFormat;
use sync::{Options, Report, Rooms, Syncer};

#[derive(Subcommand)]
pub enum FreetalkCommands {
    /// Run a board's background jobs headless: the archivist and the
    /// restricted categories' room sync (owner's or an admin's key)
    Sync {
        /// Board ID (base58-encoded board owner verifying key)
        board: String,
        /// Run one pass and exit (for cron or a systemd timer)
        #[arg(long)]
        once: bool,
        /// Seconds between passes when not --once
        #[arg(long, default_value_t = 120)]
        interval: u64,
        /// Do not run the archivist
        #[arg(long)]
        no_archive: bool,
        /// Do not sync the restricted categories' rooms
        #[arg(long)]
        no_category_rooms: bool,
        /// Do not run the index writer (admins following River's deputies,
        /// mirrored categories, the moderators' key epoch)
        #[arg(long)]
        no_index: bool,
        /// Archive every thread now, not only those River is about to prune
        #[arg(long)]
        archive_now: bool,
    },
}

/// River's rooms through riverctl's client.
struct ApiRooms<'a>(&'a ApiClient);

impl Rooms for ApiRooms<'_> {
    async fn room(&mut self, owner: &VerifyingKey) -> Result<Option<ChatRoomStateV1>> {
        match self.0.get_room(owner, false).await {
            Ok(s) => Ok(Some(s)),
            Err(e) => {
                let text = format!("{e:#}");
                if text.contains("could not find") || text.contains("missing contract") {
                    Ok(None)
                } else {
                    Err(e)
                }
            }
        }
    }

    async fn send(&mut self, owner: &VerifyingKey, delta: &ChatRoomStateV1Delta) -> Result<()> {
        self.0.send_state_delta(owner, delta).await
    }
}

fn print(report: &Report, format: OutputFormat) {
    match format {
        OutputFormat::Json => match serde_json::to_string(report) {
            Ok(line) => println!("{line}"),
            Err(e) => eprintln!("report not encoded: {e}"),
        },
        OutputFormat::Human => {
            println!(
                "Board {} ({}): index {} record(s){}{}",
                report.board,
                report.role,
                report.index_records,
                if report.index_on_network {
                    ""
                } else {
                    " (not on the network)"
                },
                if report.grants_written > 0 {
                    format!(
                        ", {} archivist grant record(s) written",
                        report.grants_written
                    )
                } else {
                    String::new()
                }
            );
            if let Some(a) = &report.archive {
                println!(
                    "  archive: {} thread(s), {} message(s), {} tombstone(s), {} segment(s) sealed; \
                     {} archive(s) pushed, {} re-put after a miss",
                    a.threads, a.messages, a.tombstones, a.sealed, a.pushed, a.re_put
                );
            }
            for c in &report.category_rooms {
                if c.applied.is_empty() && c.waiting_for_owner == 0 && c.blocked == 0 {
                    println!("  category {}: in step", c.category);
                    continue;
                }
                for a in &c.applied {
                    println!("  category {}: {a}", c.category);
                }
                if c.blocked > 0 {
                    println!(
                        "  category {}: {} key(s) blocked (banned earlier; River has no unban)",
                        c.category, c.blocked
                    );
                }
            }
            for n in &report.notes {
                println!("  note: {n}");
            }
        }
    }
}

pub async fn execute(
    command: FreetalkCommands,
    api: ApiClient,
    node_url: &str,
    format: OutputFormat,
) -> Result<()> {
    match command {
        FreetalkCommands::Sync {
            board,
            once,
            interval,
            no_archive,
            no_category_rooms,
            no_index,
            archive_now,
        } => {
            let board = crate::commands::message::parse_room_id(&board)?;
            let (sk, _, _) = api.storage().get_room(&board)?.ok_or_else(|| {
                anyhow!(
                    "riverctl holds no identity for this board: import the owner's or an \
                     admin's identity first (riverctl identity import)"
                )
            })?;
            let invitation_secrets = api.storage().get_invitation_secrets(&board)?;
            let mut net = node::Node::connect(node_url).await?;
            let mut syncer = Syncer::new(board, sk, invitation_secrets);
            let opts = Options {
                archive: !no_archive,
                category_rooms: !no_category_rooms,
                index: !no_index,
                force: archive_now,
            };
            let mut rooms = ApiRooms(&api);
            loop {
                match syncer.pass(&mut net, &mut rooms, opts).await {
                    Ok(report) => print(&report, format),
                    Err(e) if once => return Err(e),
                    Err(e) => eprintln!("freetalk sync: pass failed: {e:#}"),
                }
                if once {
                    return Ok(());
                }
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(interval.max(1))) => {}
                    _ = tokio::signal::ctrl_c() => return Ok(()),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
