//! Images (phase 7; `docs/freetalk-plaza-port.md`, "Images" and "Phase 7
//! decisions").
//!
//! A post references a file by Markdown image syntax with the
//! `freetalk-file:` scheme (`freetalk_file_core::media::FileRef`); the file
//! lives in its own file contract (`freetalk/file-core`), keyed by the hash
//! of its genesis. Readers show a post's images only when the board index
//! allows them ([`BoardImages`]): the post's author holds `AttachImages` for
//! the post's category now, or the owner switched public uploads on; and
//! never a denied file (readers do not even fetch one).
//!
//! - [`sync`]: GET, PUT on a miss, UPDATE deltas.
//! - [`upload`]: the upload queue (picker, paste, drop, canvas re-encode,
//!   crop and rotate, thumbnails, alt text).
//! - [`view`]: the components (post images, placeholders, lightbox, the
//!   upload panel, the admin view's Images section).
//! - [`example`]: the example files and index records.
//! - [`js`]: the browser side.

#[cfg(any(feature = "example-data", debug_assertions))]
pub mod example;
pub mod js;
pub mod sync;
pub mod upload;
pub mod view;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Mutex};

use dioxus::prelude::*;
use ed25519_dalek::VerifyingKey;
use freetalk_file_core::client::{assemble, OpenError};
use freetalk_file_core::media::{split_refs, FileRef, SCHEME};
use freetalk_file_core::{FileId, FileState};
use freetalk_index_core::{Key, Power};
use river_core::room_state::message::MessageId;

/// How a file stands with the network, for the views.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct NetStatus {
    pub local: bool,
    pub on_network: Option<bool>,
    pub remote_chunks: u32,
    pub push_failures: u32,
}

/// What this client holds of a file.
#[derive(Clone, PartialEq, Debug)]
pub struct FileSnapshot {
    pub state: FileState,
    pub status: NetStatus,
}

/// Every file this client holds or tracks, by id (written only from
/// `defer`, by [`sync::publish`]).
pub static FILES: GlobalSignal<BTreeMap<FileId, Arc<FileSnapshot>>> = Global::new(BTreeMap::new);

/// Files views asked for since the last tick (not a signal: written from
/// render, read by the sync timer).
static WANTED: Mutex<BTreeSet<FileId>> = Mutex::new(BTreeSet::new());
/// Files wanted on the previous tick, kept so a file stays tracked while
/// its post stays on screen.
static LAST_WANTED: Mutex<BTreeSet<FileId>> = Mutex::new(BTreeSet::new());

/// A view shows (or will show) `file`: track it.
pub fn want(file: FileId) {
    WANTED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(file);
}

#[cfg_attr(feature = "no-sync", allow(dead_code))]
pub(crate) fn take_wanted() -> BTreeSet<FileId> {
    let now = std::mem::take(&mut *WANTED.lock().unwrap_or_else(|e| e.into_inner()));
    let mut last = LAST_WANTED.lock().unwrap_or_else(|e| e.into_inner());
    let out = now.union(&last).copied().collect();
    *last = now;
    out
}

/// Whether `text` references any file (cheap, before splitting).
pub fn has_refs(text: &str) -> bool {
    text.contains(SCHEME)
}

/// A post's text without its file references, and the references.
pub fn refs_of(text: &str) -> (String, Vec<FileRef>) {
    if has_refs(text) {
        split_refs(text)
    } else {
        (text.to_string(), Vec::new())
    }
}

/// What the board index says about a board's images, computed with the
/// board view (`forum::board_view_merged`).
#[derive(Clone, PartialEq, Debug, Default)]
pub struct BoardImages {
    /// The owner's public-uploads switch.
    pub public_uploads: bool,
    /// Denied files: id -> reason (code and readable text, if any).
    pub denied: BTreeMap<FileId, String>,
    /// Posts with file references whose images may show (author's power,
    /// or public uploads).
    pub allowed: HashSet<MessageId>,
    /// Posts with file references, by the category their thread is in.
    pub category_of: HashMap<MessageId, Option<MessageId>>,
}

/// Why a reference shows what it shows.
#[derive(Clone, PartialEq, Debug)]
pub enum Shown {
    /// A moderator took the file down. Never fetched.
    Denied(String),
    /// The author may not attach images here. Never fetched.
    NotAllowed,
    /// Waiting for the network (or never seen): `(have, need)` chunks.
    Loading(Option<(u32, u32)>),
    /// Some chunks are missing.
    Partial { have: u32, need: u32 },
    /// The bytes are not a supported image, do not match the hash, or a
    /// private board's key this device lacks.
    Blocked(String),
    /// Ready: bytes and their (sniffed) MIME type.
    Ready(Arc<Vec<u8>>, &'static str),
}

/// What `r` in post `post` shows, given the board's rules and what this
/// client holds. `secret` opens files sealed to the post's room.
pub fn shown(
    images: &BoardImages,
    post: &MessageId,
    file: &FileId,
    snapshot: Option<&FileSnapshot>,
    secret: &dyn Fn(u32) -> Option<[u8; 32]>,
) -> Shown {
    if let Some(reason) = images.denied.get(file) {
        return Shown::Denied(reason.clone());
    }
    if !images.allowed.contains(post) {
        return Shown::NotAllowed;
    }
    let Some(s) = snapshot else {
        return Shown::Loading(None);
    };
    match open_cached(file, &s.state, secret) {
        Ok((bytes, mime)) => Shown::Ready(bytes, mime),
        Err(OpenError::NoGenesis) => Shown::Loading(None),
        Err(OpenError::Missing { have, need }) => {
            if s.status.local || s.status.on_network == Some(true) && s.status.remote_chunks >= have
            {
                // Everything the network (or this device) has is here.
                Shown::Partial { have, need }
            } else {
                Shown::Loading(Some((have, need)))
            }
        }
        Err(e) => Shown::Blocked(e.to_string()),
    }
}

type Opened = Result<(Arc<Vec<u8>>, &'static str), OpenError>;

thread_local! {
    /// Assembled files by (id, chunks held, sealed version opened): joining
    /// and hashing 4 MiB on every render would be slow.
    static OPENED: std::cell::RefCell<HashMap<(FileId, u32), Opened>> =
        std::cell::RefCell::new(HashMap::new());
    /// Object URLs of ready files.
    static URLS: std::cell::RefCell<HashMap<FileId, String>> =
        std::cell::RefCell::new(HashMap::new());
}

fn open_cached(
    file: &FileId,
    state: &FileState,
    secret: &dyn Fn(u32) -> Option<[u8; 32]>,
) -> Opened {
    let held = state.chunks.len() as u32;
    let key = (*file, held);
    if let Some(v) = OPENED.with(|c| c.borrow().get(&key).cloned()) {
        // A missing secret may arrive later: never cache that answer.
        return v;
    }
    let v = assemble(state, secret).map(|(b, m)| (Arc::new(b), m));
    if !matches!(
        v,
        Err(OpenError::NoSecret { .. })
            | Err(OpenError::NoGenesis)
            | Err(OpenError::Missing { .. })
    ) {
        OPENED.with(|c| c.borrow_mut().insert(key, v.clone()));
    }
    v
}

/// An object URL for a ready file (made once per file).
pub fn url_for(file: &FileId, bytes: &[u8], mime: &str) -> String {
    URLS.with(|u| {
        u.borrow_mut()
            .entry(*file)
            .or_insert_with(|| js::object_url(bytes, mime))
            .clone()
    })
}

/// The category a message's thread is in: walk parents to a category.
fn category_of(
    parents: &HashMap<MessageId, (Option<MessageId>, bool)>,
    id: &MessageId,
) -> Option<MessageId> {
    let mut cur = parents.get(id)?.0.clone();
    for _ in 0..256 {
        let c = cur?;
        match parents.get(&c) {
            Some((_, true)) => return Some(c),
            Some((p, false)) => cur = p.clone(),
            None => return None,
        }
    }
    None
}

/// Inputs of [`board_images`] from the board view.
pub struct ImageInputs<'a> {
    pub owner: VerifyingKey,
    /// River's deputies (admins without an index).
    pub admins: &'a [river_core::room_state::member::MemberId],
    pub index: Option<&'a freetalk_index_core::AuthorityView>,
    pub member_key: &'a dyn Fn(river_core::room_state::member::MemberId) -> Option<Key>,
}

/// The board's image rules for its messages.
pub fn board_images(
    messages: &[crate::components::forum::ForumMessage],
    inputs: ImageInputs,
) -> BoardImages {
    use river_core::room_state::member::MemberId;
    let mut out = BoardImages {
        public_uploads: inputs.index.is_some_and(|v| v.public_uploads),
        denied: inputs
            .index
            .map(|v| {
                v.denied_files
                    .iter()
                    .map(|(id, d)| {
                        let code = format!("{:?}", d.reason.code);
                        let text = if d.reason.text.is_empty() {
                            code
                        } else {
                            format!("{code}: {}", d.reason.text)
                        };
                        (FileId::from(freetalk_file_core::Hash32(id.0)), text)
                    })
                    .collect()
            })
            .unwrap_or_default(),
        ..Default::default()
    };
    if !messages.iter().any(|m| has_refs(&m.text)) {
        return out;
    }
    let parents: HashMap<MessageId, (Option<MessageId>, bool)> = messages
        .iter()
        .map(|m| (m.id.clone(), (m.parent.clone(), m.is_category())))
        .collect();
    let owner_id = MemberId::from(&inputs.owner);
    for m in messages.iter().filter(|m| has_refs(&m.text)) {
        let category = category_of(&parents, &m.id);
        let may = out.public_uploads
            || m.author_id == owner_id
            || match inputs.index {
                Some(view) => (inputs.member_key)(m.author_id)
                    .is_some_and(|k| view.has_power(&k, Power::AttachImages, category.as_ref())),
                None => inputs.admins.contains(&m.author_id),
            };
        if may {
            out.allowed.insert(m.id.clone());
        }
        out.category_of.insert(m.id.clone(), category);
    }
    out
}

/// Whether this client's key may attach images in `category` of the board
/// `owner` (the composer offers upload only then).
pub fn self_may_attach(
    owner: &VerifyingKey,
    me: Option<&VerifyingKey>,
    is_admin: bool,
    category: Option<&MessageId>,
) -> bool {
    let Some(me) = me else { return false };
    if me == owner {
        return true;
    }
    match crate::board_index::index_for(owner) {
        Some(ix) => {
            ix.view.public_uploads || ix.view.has_power(&Key(*me), Power::AttachImages, category)
        }
        None => is_admin,
    }
}

/// The category a post sent to `target` lands in (`None`: `fallback`, the
/// category being viewed).
pub fn category_for(
    board: &crate::components::forum::BoardView,
    target: Option<&MessageId>,
    fallback: Option<MessageId>,
) -> Option<MessageId> {
    let Some(t) = target else { return fallback };
    let mut cur = board.find(t);
    for _ in 0..256 {
        let m = cur?;
        if m.is_category() {
            return Some(m.id.clone());
        }
        cur = m.parent.as_ref().and_then(|p| board.find(p));
    }
    None
}

/// The upload target for a post sent to `target` on `board`, if this
/// client may attach images there.
pub fn upload_target(
    board: &crate::components::forum::BoardView,
    target: Option<&MessageId>,
    fallback: Option<MessageId>,
) -> Option<upload::Target> {
    use dioxus::prelude::ReadableExt;
    let category = category_for(board, target, fallback);
    if !self_may_attach(
        &board.owner_vk,
        board.self_vk.as_ref(),
        board.is_admin,
        category.as_ref(),
    ) {
        return None;
    }
    let room = board.room_for(target.or(category.as_ref()));
    let private = !board.is_public || room != board.owner_vk;
    let rooms = crate::components::app::ROOMS.try_peek().ok()?;
    let data = rooms.map.get(&room)?;
    let seal = if private {
        Some(data.get_secret().map(|(s, v)| (v, *s))?)
    } else {
        None
    };
    let local = cfg!(feature = "no-sync")
        || crate::local_only::is_local_only(&board.owner_vk)
        || crate::board_index::local_index(&board.owner_vk).is_some();
    Some(upload::Target {
        board: board.owner_vk,
        room,
        seal,
        local,
    })
}

/// The room secrets of room `room` this client holds, by version.
pub fn room_secrets(room: &VerifyingKey) -> HashMap<u32, [u8; 32]> {
    use dioxus::prelude::ReadableExt;
    crate::components::app::ROOMS
        .try_peek()
        .ok()
        .and_then(|r| r.map.get(room).map(|d| d.secrets.clone()))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests;
