//! One pass of `riverctl freetalk sync` over a board: read the board index
//! (with its legacy generations), run phase 5's category room sync job, run
//! the archivist (phase 6) against the archives read from the network, and
//! push what changed. A [`Syncer`] keeps what it read between passes, so in
//! loop mode an archive the network lost (evicted under storage pressure)
//! is PUT again from the copy held here.
//!
//! The logic is the UI's (`freetalk-client`: the same planner, reader,
//! grants and sync plan); only the transport differs. Every write is a
//! signed record the contracts merge, so running beside the app (or a
//! second riverctl) converges instead of conflicting.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use anyhow::{anyhow, Result};
use ed25519_dalek::{SigningKey, VerifyingKey};
use freenet_stdlib::prelude::{ContractInstanceId, ContractKey};
use freetalk_archive_core::archivist::Slot;
use freetalk_archive_core::ArchiveState;
use freetalk_client::job::{self, RoomInput};
use freetalk_client::protocol::{archive, index};
use freetalk_client::reconcile;
use freetalk_index_core::{AuthorityView, IndexDelta, IndexRecord, IndexState, Key};
use river_core::room_state::member::MemberId;
use river_core::room_state::message::MessageId;
use river_core::room_state::{ChatRoomStateV1, ChatRoomStateV1Delta};
use serde::Serialize;

pub use super::node::Got;

/// FreeTalk's contracts on the node.
#[allow(async_fn_in_trait)]
pub trait Net {
    async fn get(&mut self, id: ContractInstanceId) -> Result<Got>;
    async fn put(&mut self, code: &[u8], params: Vec<u8>, state: Vec<u8>) -> Result<()>;
    async fn update(&mut self, key: ContractKey, delta: Vec<u8>) -> Result<()>;
}

impl Net for super::node::Node {
    async fn get(&mut self, id: ContractInstanceId) -> Result<Got> {
        super::node::Node::get(self, id).await
    }
    async fn put(&mut self, code: &[u8], params: Vec<u8>, state: Vec<u8>) -> Result<()> {
        super::node::Node::put(self, code, params, state).await
    }
    async fn update(&mut self, key: ContractKey, delta: Vec<u8>) -> Result<()> {
        super::node::Node::update(self, key, delta).await
    }
}

/// River's rooms (riverctl's `ApiClient` in the command).
#[allow(async_fn_in_trait)]
pub trait Rooms {
    /// The room's state, `None` when the network has none.
    async fn room(&mut self, owner: &VerifyingKey) -> Result<Option<ChatRoomStateV1>>;
    async fn send(&mut self, owner: &VerifyingKey, delta: &ChatRoomStateV1Delta) -> Result<()>;
}

/// What a pass does.
#[derive(Clone, Copy, Debug)]
pub struct Options {
    pub archive: bool,
    pub category_rooms: bool,
    /// The owner's or an admin's index writer: admins following River's
    /// deputies (owner), mirrored categories, the moderators' key epoch.
    pub index: bool,
    /// Archive every thread now (the app's Archive now), not only those
    /// River is about to prune.
    pub force: bool,
}

/// What a pass did.
#[derive(Clone, Debug, Default, Serialize, PartialEq)]
pub struct Report {
    pub board: String,
    pub role: &'static str,
    pub index_records: usize,
    pub index_on_network: bool,
    pub grants_written: usize,
    /// Records the index writer wrote (admins, categories, key epochs).
    pub index_written: usize,
    pub archive: Option<ArchiveReport>,
    pub category_rooms: Vec<CategoryReport>,
    pub notes: Vec<String>,
}

#[derive(Clone, Debug, Default, Serialize, PartialEq)]
pub struct ArchiveReport {
    pub threads: usize,
    pub messages: usize,
    pub tombstones: usize,
    pub sealed: usize,
    /// Archives written to the network this pass.
    pub pushed: usize,
    /// Of those, archives the network had lost and got back from this copy.
    pub re_put: usize,
}

#[derive(Clone, Debug, Default, Serialize, PartialEq)]
pub struct CategoryReport {
    pub category: String,
    /// The actions applied, in words.
    pub applied: Vec<String>,
    /// Actions only the board owner's key can do (invites, deputies).
    pub waiting_for_owner: usize,
    /// Keys that cannot be invited (banned earlier; River has no unban).
    pub blocked: usize,
}

#[derive(Clone, Debug, Default)]
struct Held {
    state: ArchiveState,
    /// What the network showed of it.
    remote: ArchiveState,
    on_network: bool,
    /// The network held it once (read or written by this client).
    seen_on_network: bool,
    legacy_asked: bool,
}

/// A board's sync job across passes.
pub struct Syncer {
    pub board: VerifyingKey,
    me: SigningKey,
    /// Secrets the board room's invitation carried (`rooms.json`).
    invitation_secrets: HashMap<u32, [u8; 32]>,
    index: IndexState,
    index_on_network: bool,
    index_remote: IndexState,
    slots: BTreeMap<Slot, Held>,
}

fn id_text(id: &MessageId) -> String {
    id.0 .0.to_string()
}

fn now_ms() -> f64 {
    crate::signed_time::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as f64
}

/// A room as the planner reads it, with the secrets `sk` opens.
fn input(
    owner: VerifyingKey,
    state: ChatRoomStateV1,
    sk: &SigningKey,
    invitation_secrets: &HashMap<u32, [u8; 32]>,
) -> RoomInput {
    let secrets = crate::private_room::collect_secrets_for_room(&state, sk, invitation_secrets);
    let v = state.secrets.current_version;
    RoomInput {
        owner_vk: owner,
        current_version: secrets.contains_key(&v).then_some(v),
        state,
        secrets,
    }
}

impl Syncer {
    pub fn new(
        board: VerifyingKey,
        me: SigningKey,
        invitation_secrets: HashMap<u32, [u8; 32]>,
    ) -> Self {
        Syncer {
            board,
            me,
            invitation_secrets,
            index: IndexState::default(),
            index_on_network: false,
            index_remote: IndexState::default(),
            slots: BTreeMap::new(),
        }
    }

    fn is_owner(&self) -> bool {
        self.me.verifying_key() == self.board
    }

    /// Reads the board index, merging every earlier generation's copy when
    /// the current one is missing.
    async fn read_index(&mut self, net: &mut impl Net) -> Result<()> {
        let owner = self.board;
        let decode = |bytes: &[u8]| -> Result<IndexState> {
            if bytes.is_empty() {
                return Ok(IndexState::default());
            }
            ciborium::de::from_reader(bytes).map_err(|e| anyhow!("undecodable board index: {e}"))
        };
        match net.get(*index::board_index_key(&owner).id()).await? {
            Got::State(bytes) => {
                let s = decode(&bytes)?;
                self.index
                    .merge(&owner, &s)
                    .map_err(|e| anyhow!("board index not merged: {e}"))?;
                self.index_remote = s;
                self.index_on_network = true;
            }
            Got::Missing => {
                self.index_on_network = false;
                self.index_remote = IndexState::default();
                for k in index::legacy_board_index_keys(&owner) {
                    if let Ok(Got::State(bytes)) = net.get(*k.id()).await {
                        if let Ok(s) = decode(&bytes) {
                            let _ = self.index.merge(&owner, &s);
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// Reads archive `slot`; on a miss, asks the earlier generations once.
    async fn read_slot(&mut self, net: &mut impl Net, slot: &Slot) -> Result<()> {
        let owner = self.board;
        let params = archive::current_params(&owner, slot);
        let decode = |bytes: &[u8]| -> Option<ArchiveState> {
            if bytes.is_empty() {
                return Some(ArchiveState::default());
            }
            ciborium::de::from_reader(bytes).ok()
        };
        let got = net.get(*archive::archive_key(&owner, slot).id()).await?;
        let held = self.slots.entry(slot.clone()).or_default();
        match got {
            Got::State(bytes) => {
                let s = decode(&bytes).ok_or_else(|| anyhow!("undecodable archive {slot:?}"))?;
                held.state
                    .merge(&params, &s)
                    .map_err(|e| anyhow!("archive {slot:?} not merged: {e}"))?;
                held.remote = s;
                held.on_network = true;
                held.seen_on_network = true;
            }
            Got::Missing => {
                held.on_network = false;
                held.remote = ArchiveState::default();
                if !held.legacy_asked {
                    held.legacy_asked = true;
                    for k in archive::legacy_archive_keys(&owner, slot) {
                        if let Ok(Got::State(bytes)) = net.get(*k.id()).await {
                            if let Some(s) = decode(&bytes) {
                                let held = self.slots.entry(slot.clone()).or_default();
                                let _ = held.state.merge(&params, &s);
                            }
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// Reads every archive the archivist may write to: each category's
    /// index, the segments its headers list, and the chain of seals from
    /// segment 1 to the newest.
    async fn read_archives(
        &mut self,
        net: &mut impl Net,
        categories: &BTreeSet<Option<MessageId>>,
    ) -> Result<()> {
        for c in categories {
            self.read_slot(net, &(c.clone(), 0)).await?;
            let mut segments: BTreeSet<u32> = self.slots[&(c.clone(), 0)]
                .state
                .view()
                .headers
                .values()
                .flat_map(|h| h.segments.iter().copied())
                .collect();
            let mut s = 1;
            loop {
                self.read_slot(net, &(c.clone(), s)).await?;
                segments.remove(&s);
                match self.slots[&(c.clone(), s)].state.view().sealed {
                    Some(next) if next > s && next < s + 1000 => s = next,
                    _ => break,
                }
            }
            for s in segments {
                self.read_slot(net, &(c.clone(), s)).await?;
            }
        }
        Ok(())
    }

    /// Pushes what each held archive has beyond what the network showed:
    /// UPDATEs (a delta carries a bounded number of messages, so as many as
    /// it takes), or a PUT when the network holds nothing (a new archive, or
    /// one it lost: re-PUT on a miss). Returns (pushed, re-put).
    async fn push_archives(&mut self, net: &mut impl Net) -> Result<(usize, usize)> {
        let owner = self.board;
        let (mut pushed, mut re_put) = (0, 0);
        for (slot, held) in self.slots.iter_mut() {
            if held.state.is_empty() || held.state.delta(&held.remote.summarize()).is_none() {
                continue;
            }
            let params = archive::current_params(&owner, slot);
            if !held.on_network {
                if held.seen_on_network {
                    re_put += 1;
                }
                net.put(
                    archive::ARCHIVE_CONTRACT_WASM,
                    params.encode(),
                    held.state.encode(),
                )
                .await?;
                held.remote = held.state.clone();
            } else {
                for _ in 0..64 {
                    let Some(delta) = held.state.delta(&held.remote.summarize()) else {
                        break;
                    };
                    net.update(
                        archive::archive_key(&owner, slot),
                        freetalk_archive_core::encode(&delta),
                    )
                    .await?;
                    if held.remote.apply_delta(&params, &delta).is_err() {
                        break;
                    }
                }
            }
            held.on_network = true;
            held.seen_on_network = true;
            pushed += 1;
        }
        Ok((pushed, re_put))
    }

    async fn push_index(&mut self, net: &mut impl Net) -> Result<()> {
        let owner = self.board;
        if self.index.is_empty() {
            return Ok(());
        }
        if self.index.delta(&self.index_remote.summarize()).is_none() {
            return Ok(());
        }
        if self.index_on_network {
            for _ in 0..64 {
                let Some(delta) = self.index.delta(&self.index_remote.summarize()) else {
                    break;
                };
                let mut bytes = Vec::new();
                ciborium::ser::into_writer(&delta, &mut bytes)?;
                net.update(index::board_index_key(&owner), bytes).await?;
                if self.index_remote.apply_delta(&owner, &delta).is_err() {
                    break;
                }
            }
        } else {
            net.put(
                index::INDEX_CONTRACT_WASM,
                index::board_params(&owner, index::CURRENT_PROTOCOL).encode(),
                self.index.encode(),
            )
            .await?;
            self.index_remote = self.index.clone();
        }
        self.index_on_network = true;
        Ok(())
    }

    /// Signs `bodies` into the held index (the owner's grants).
    fn write_index(&mut self, bodies: Vec<freetalk_index_core::IndexBody>) -> Result<usize> {
        let owner = self.board;
        let mut n = 0;
        for body in bodies {
            let r = IndexRecord::sign(&owner, self.index.heads(), body, &self.me)
                .map_err(|e| anyhow!("index record not signed: {e}"))?;
            let id = r.id();
            self.index
                .apply_delta(&owner, &IndexDelta { records: vec![r] })
                .map_err(|e| anyhow!("index record not applied: {e}"))?;
            if self.index.records().contains_key(&id) {
                n += 1;
            }
        }
        Ok(n)
    }

    /// The category rooms this key reads: their owner key, the key that
    /// signs there (the derived owner key, or this board key as a member),
    /// and the room as the planner reads it.
    async fn category_rooms(
        &self,
        rooms: &mut impl Rooms,
        view: &AuthorityView,
        notes: &mut Vec<String>,
    ) -> Result<BTreeMap<MessageId, (SigningKey, RoomInput)>> {
        let mut out = BTreeMap::new();
        for (cat, c) in &view.category_rooms {
            let room_vk = c.room_owner.0;
            let signer = if self.is_owner() {
                let derived = freetalk_index_core::category_room::category_room_key(&self.me, cat);
                if derived.verifying_key() != room_vk {
                    notes.push(format!(
                        "category {}: its room key is not the one this owner key derives; skipped",
                        id_text(cat)
                    ));
                    continue;
                }
                derived
            } else {
                self.me.clone()
            };
            let state = match rooms.room(&room_vk).await {
                Ok(Some(s)) => s,
                Ok(None) | Err(_) => {
                    notes.push(format!(
                        "category {}: its room is not on the network yet (the owner's app creates it); skipped",
                        id_text(cat)
                    ));
                    continue;
                }
            };
            let me_id = MemberId::from(&self.me.verifying_key());
            if !self.is_owner() && !state.members.members.iter().any(|m| m.member.id() == me_id) {
                notes.push(format!(
                    "category {}: this key is not a member of its room yet; skipped",
                    id_text(cat)
                ));
                continue;
            }
            let ri = input(room_vk, state, &signer, &HashMap::new());
            out.insert(cat.clone(), (signer, ri));
        }
        Ok(out)
    }

    /// One pass.
    pub async fn pass(
        &mut self,
        net: &mut impl Net,
        rooms: &mut impl Rooms,
        opts: Options,
    ) -> Result<Report> {
        let board = self.board;
        let mut report = Report {
            board: bs58::encode(board.as_bytes()).into_string(),
            ..Default::default()
        };
        let board_state = rooms
            .room(&board)
            .await?
            .ok_or_else(|| anyhow!("the board's room is not on the network"))?;
        self.read_index(net).await?;
        let me = Key(self.me.verifying_key());
        let owner = self.is_owner();
        // The index writer first, so the grants below follow this pass's
        // admins (a deputy added in River gets its grant in the same pass).
        if opts.index {
            let before = self.index.materialize(&board);
            if owner || before.admins.contains(&me) {
                let private = board_state.configuration.configuration.privacy_mode
                    == river_core::room_state::privacy::PrivacyMode::Private;
                let facts = freetalk_client::writer::room_facts(&board, &board_state, private);
                let (written, stop) =
                    freetalk_client::writer::write_all(&facts, &self.me, &mut self.index);
                report.index_written = written.len();
                if let Some(stop) = stop {
                    report
                        .notes
                        .push(format!("index writer stopped early: {stop:?}"));
                }
            }
        }
        let view = self.index.materialize(&board);
        let admin = view.admins.contains(&me);
        let archivist = job::may_archive(&me.0, &board, Some(&view));
        report.role = if owner {
            "owner"
        } else if admin {
            "admin"
        } else if archivist {
            "archivist"
        } else {
            "none"
        };
        if !owner && !admin && !archivist {
            return Err(anyhow!(
                "this key is neither the board's owner, an admin, nor a granted archivist: \
                 nothing to sync (use the owner's or an admin's identity)"
            ));
        }

        let mut cats = self.category_rooms(rooms, &view, &mut report.notes).await?;

        // Phase 5: the category rooms follow the index.
        if opts.category_rooms {
            let bans = reconcile::board_bans(&board_state, &board);
            for (cat, (signer, room)) in cats.iter_mut() {
                let room_vk = room.owner_vk;
                let plan = reconcile::plan(&view, cat, &room_vk, &room.state, &bans);
                let deputy = room
                    .state
                    .member_info
                    .deputies_of(MemberId::from(&room_vk))
                    .contains(&MemberId::from(&signer.verifying_key()));
                let doable = plan.doable_by(&signer.verifying_key(), &room_vk, deputy);
                let mut r = CategoryReport {
                    category: id_text(cat),
                    waiting_for_owner: plan.actions.len() - doable.len(),
                    blocked: plan.blocked.len(),
                    ..Default::default()
                };
                if r.waiting_for_owner > 0 {
                    report.notes.push(format!(
                        "category {}: {} change(s) wait for the board owner's key (invites and \
                         deputies need it; an admin can only ban, as the room's deputy)",
                        id_text(cat),
                        r.waiting_for_owner
                    ));
                }
                if !doable.is_empty() {
                    let deltas = reconcile::deltas(
                        &room.state,
                        &room_vk,
                        &mut room.secrets,
                        signer,
                        &doable,
                        crate::signed_time::now(),
                    )
                    .map_err(|e| anyhow!("category {}: {e}", id_text(cat)))?;
                    for d in &deltas {
                        rooms.send(&room_vk, d).await?;
                    }
                    let name = |id: MemberId| id.to_string();
                    r.applied = doable.iter().map(|a| a.describe(&name)).collect();
                }
                report.category_rooms.push(r);
            }
        }

        // Phase 6: the archivist.
        if opts.archive {
            if !archivist {
                report.notes.push(
                    "archive: this key holds no archivist grant (the owner's client grants \
                     every admin one); skipped"
                        .into(),
                );
            } else {
                let mut categories: BTreeSet<Option<MessageId>> =
                    job::room_categories(&board_state)
                        .into_iter()
                        .map(Some)
                        .collect();
                categories.extend(view.categories.keys().cloned().map(Some));
                categories.extend(view.category_rooms.keys().cloned().map(Some));
                categories.insert(None);
                self.read_archives(net, &categories).await?;
                let board_input = input(board, board_state, &self.me, &self.invitation_secrets);
                let by_vk: HashMap<VerifyingKey, RoomInput> = cats
                    .values()
                    .map(|(_, r)| (r.owner_vk, r.clone()))
                    .collect();
                let category_room = |vk: &VerifyingKey| by_vk.get(vk).cloned();
                let job = job::build_job(
                    board,
                    self.me.clone(),
                    board_input,
                    &category_room,
                    Some((&self.index, &view)),
                    opts.force,
                );
                let states: BTreeMap<Slot, ArchiveState> = self
                    .slots
                    .iter()
                    .map(|(s, h)| (s.clone(), h.state.clone()))
                    .collect();
                let (writes, status) = job::plan(&job, &states, now_ms());
                for (slot, d) in &writes {
                    let params = archive::current_params(&board, slot);
                    let held = self.slots.entry(slot.clone()).or_default();
                    held.state
                        .apply_delta(&params, d)
                        .map_err(|e| anyhow!("own archive write refused: {e}"))?;
                }
                if let Some(view) = &job.owner_view {
                    let bodies = job::grant_records(view, &job::chain_heads(&states));
                    report.grants_written = self.write_index(bodies)?;
                }
                let (pushed, re_put) = self.push_archives(net).await?;
                report.archive = Some(ArchiveReport {
                    threads: status.threads,
                    messages: status.messages,
                    tombstones: status.tombstones,
                    sealed: status.sealed,
                    pushed,
                    re_put,
                });
            }
        }

        self.push_index(net).await?;
        report.index_records = self.index.len();
        report.index_on_network = self.index_on_network;
        Ok(report)
    }
}
