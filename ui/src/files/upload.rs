//! The upload queue (phase 7).
//!
//! An image picked, pasted or dropped onto the composer becomes an
//! [`UploadItem`]: the uploader sees a preview, rotates and crops it, writes
//! its alt text, then Upload. Preparing re-encodes it through a canvas,
//! which strips EXIF (location, camera), XMP and comments; a GIF keeps its
//! frames and loses its comment and application extensions instead
//! (`freetalk_file_core::media::strip_gif`), and cannot be cropped or
//! rotated. HEIC is taken only where the browser itself decodes it (Safari),
//! and is re-encoded as JPEG; elsewhere the item says to export a JPEG:
//! there is no maintained browser-side HEIC decoder to ship instead.
//!
//! A thumbnail (at most [`THUMB_DIM`] px, WebP) is a file of its own, so
//! lists and posts fetch little; the lightbox fetches the full image.
//! Both are built (sealed to the post's room on a private board), held by
//! [`super::sync`] as uploads (PUT, confirmed, read again now and then), and
//! the reference is inserted into the composer at once: the post can be sent
//! while the upload runs. The queue shows each file's progress (chunks the
//! network has shown) and offers Retry.

use std::sync::{Arc, Mutex};

use dioxus::prelude::*;
use ed25519_dalek::VerifyingKey;
use freetalk_file_core::client::{build_public, build_sealed};
use freetalk_file_core::media::{is_heic, sniff, strip_gif, FileRef};
use freetalk_file_core::{FileId, FileState, MAX_FILE_BYTES};

use super::js::Edits;

/// The longest side of an uploaded image.
pub const MAX_DIM: u32 = 2048;
/// The longest side of a thumbnail.
pub const THUMB_DIM: u32 = 320;
/// The largest original the queue takes (it is scaled down before upload).
pub const MAX_ORIGINAL: usize = 32 * 1024 * 1024;
/// The longest alt text.
pub const MAX_ALT: usize = 300;

#[derive(Clone, PartialEq, Debug)]
pub enum Stage {
    /// Preview, rotate, crop, alt text.
    Editing,
    Preparing,
    /// Built and handed to sync; the reference is in the composer.
    Uploading {
        file: FileId,
        thumb: Option<FileId>,
    },
    Failed(String),
}

#[derive(Clone, PartialEq, Debug)]
pub struct UploadItem {
    pub id: u64,
    pub name: String,
    pub original: Arc<Vec<u8>>,
    /// The original's type, by its bytes (`image/heic` for HEIC).
    pub mime: &'static str,
    pub alt: String,
    pub edits: Edits,
    pub stage: Stage,
    pub target: Target,
}

impl UploadItem {
    pub fn is_gif(&self) -> bool {
        self.mime == "image/gif"
    }
}

/// Where the post goes: its board, the room it lands in, and that room's
/// current secret when the room is private.
#[derive(Clone, PartialEq, Debug)]
pub struct Target {
    pub board: VerifyingKey,
    pub room: VerifyingKey,
    pub seal: Option<(u32, [u8; 32])>,
    /// Never synced (no-sync builds, local boards).
    pub local: bool,
}

/// The queue (written only from `defer`).
pub static UPLOADS: GlobalSignal<Vec<UploadItem>> = Global::new(Vec::new);

/// The composer's current target, set while it renders (not a signal).
static TARGET: Mutex<Option<Target>> = Mutex::new(None);

pub fn set_target(t: Option<Target>) {
    *TARGET.lock().unwrap_or_else(|e| e.into_inner()) = t;
}

fn next_id() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(1);
    N.fetch_add(1, Ordering::Relaxed)
}

/// What a picked file becomes: an item to edit, or why not.
pub fn classify(bytes: &[u8]) -> Result<&'static str, String> {
    if bytes.len() > MAX_ORIGINAL {
        return Err(format!(
            "This file is {} MiB; images up to {} MiB can be prepared.",
            bytes.len() / (1024 * 1024),
            MAX_ORIGINAL / (1024 * 1024)
        ));
    }
    if is_heic(bytes) {
        return Ok("image/heic");
    }
    sniff(bytes).ok_or_else(|| "Not a PNG, JPEG, WebP or GIF image.".to_string())
}

/// Called (outside any signal) for every picked, pasted or dropped file.
pub fn picked(bytes: Vec<u8>, name: String) {
    let Some(target) = TARGET.lock().unwrap_or_else(|e| e.into_inner()).clone() else {
        return;
    };
    let id = next_id();
    let (mime, stage) = match classify(&bytes) {
        Ok(m) => (m, Stage::Editing),
        Err(e) => ("", Stage::Failed(e)),
    };
    let item = UploadItem {
        id,
        name,
        original: Arc::new(bytes),
        mime,
        alt: String::new(),
        edits: Edits::default(),
        stage,
        target,
    };
    let heic = mime == "image/heic";
    let bytes = item.original.clone();
    crate::util::defer(move || UPLOADS.write().push(item));
    if heic {
        crate::util::safe_spawn_local(async move {
            if !super::js::decodes(&bytes, "image/heic").await {
                set_stage(
                    id,
                    Stage::Failed(
                        "This browser cannot read HEIC photos. Export the photo as JPEG \
                         (or set the camera to \"Most compatible\") and add it again."
                            .into(),
                    ),
                );
            }
        });
    }
}

pub fn set_stage(id: u64, stage: Stage) {
    crate::util::defer(move || {
        if let Some(i) = UPLOADS.write().iter_mut().find(|i| i.id == id) {
            i.stage = stage;
        }
    });
}

pub fn edit(id: u64, f: impl FnOnce(&mut UploadItem) + 'static) {
    crate::util::defer(move || {
        if let Some(i) = UPLOADS.write().iter_mut().find(|i| i.id == id) {
            f(i);
        }
    });
}

/// Drops the items already handed to sync (the composer closed).
pub fn clear_started() {
    crate::util::defer(|| {
        UPLOADS
            .write()
            .retain(|i| !matches!(i.stage, Stage::Uploading { .. }))
    });
}

pub fn remove(id: u64) {
    crate::util::defer(move || UPLOADS.write().retain(|i| i.id != id));
}

/// The output type for an original's type.
fn out_type(mime: &str) -> &'static str {
    match mime {
        "image/png" => "image/png",
        "image/webp" => "image/webp",
        _ => "image/jpeg",
    }
}

/// The image's bytes ready to upload, and its thumbnail's: metadata
/// stripped, edits applied, under the size cap.
pub async fn prepare(item: &UploadItem) -> Result<(Vec<u8>, Option<Vec<u8>>), String> {
    let src = item.original.as_slice();
    let full = if item.is_gif() {
        let g = strip_gif(src).ok_or("This GIF could not be read.")?;
        if g.len() as u64 > MAX_FILE_BYTES {
            return Err(format!(
                "This GIF is {} KiB; the limit is {} KiB. GIFs are not re-encoded (that \
                 would lose the animation).",
                g.len() / 1024,
                MAX_FILE_BYTES / 1024
            ));
        }
        g
    } else {
        let mut dim = MAX_DIM;
        let mut ty = out_type(item.mime);
        let mut quality = 0.9;
        let mut tries = 0;
        loop {
            let b = super::js::reencode(src, item.mime, item.edits, dim, ty, quality)
                .await
                .map_err(|_| "This browser could not read the image.".to_string())?;
            if sniff(&b).is_none() {
                return Err("The browser produced an unsupported format.".into());
            }
            if (b.len() as u64) <= MAX_FILE_BYTES {
                break b;
            }
            tries += 1;
            if tries > 6 {
                return Err("The image stays over the size limit even when scaled down.".into());
            }
            // Smaller, and lossy: PNG becomes WebP (keeps transparency).
            dim = dim * 3 / 4;
            quality = 0.85;
            if ty == "image/png" {
                ty = "image/webp";
            }
        }
    };
    let thumb = super::js::reencode(src, item.mime, item.edits, THUMB_DIM, "image/webp", 0.8)
        .await
        .ok()
        .filter(|t| sniff(t).is_some() && t.len() < full.len());
    Ok((full, thumb))
}

/// Builds a prepared image's file for `target`.
pub fn build(bytes: &[u8], target: &Target) -> Result<FileState, String> {
    match &target.seal {
        None => build_public(bytes),
        Some((v, s)) => build_sealed(bytes, *v, s),
    }
    .map_err(|e| e.to_string())
}

/// Upload: prepare, build, hand to sync, insert the reference.
pub fn start(item: UploadItem) {
    let id = item.id;
    set_stage(id, Stage::Preparing);
    crate::util::safe_spawn_local(async move {
        let result = async {
            let (full, thumb) = prepare(&item).await?;
            let file = build(&full, &item.target)?;
            let thumb = thumb.map(|t| build(&t, &item.target)).transpose()?;
            Ok::<_, String>((file, thumb))
        }
        .await;
        match result {
            Ok((file, thumb)) => {
                let fid = file.genesis.as_ref().expect("built").id();
                let tid = thumb
                    .as_ref()
                    .map(|t| t.genesis.as_ref().expect("built").id());
                super::sync::hold(&file, item.target.local, true);
                if let Some(t) = &thumb {
                    super::sync::hold(t, item.target.local, true);
                }
                let md = FileRef {
                    alt: item.alt.trim().to_string(),
                    file: fid,
                    thumb: tid,
                }
                .to_markdown();
                set_stage(
                    id,
                    Stage::Uploading {
                        file: fid,
                        thumb: tid,
                    },
                );
                crate::util::defer(move || {
                    *crate::components::forum::quote::COMPOSE_INSERT.write() = Some(md);
                });
            }
            Err(e) => set_stage(id, Stage::Failed(e)),
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use freetalk_file_core::media::examples;

    fn target(seal: Option<(u32, [u8; 32])>) -> Target {
        let k = ed25519_dalek::SigningKey::from_bytes(&[1; 32]).verifying_key();
        Target {
            board: k,
            room: k,
            seal,
            local: true,
        }
    }

    #[test]
    fn formats_are_classified() {
        assert_eq!(classify(examples::PNG), Ok("image/png"));
        assert_eq!(classify(examples::JPEG), Ok("image/jpeg"));
        assert_eq!(classify(examples::WEBP), Ok("image/webp"));
        assert_eq!(classify(examples::GIF), Ok("image/gif"));
        assert_eq!(classify(b"\0\0\0\x18ftypheic\0\0\0\0"), Ok("image/heic"));
        assert!(classify(b"<svg/>").is_err());
        assert!(classify(&vec![0u8; MAX_ORIGINAL + 1]).is_err());
    }

    fn item(bytes: &[u8]) -> UploadItem {
        UploadItem {
            id: 1,
            name: "x".into(),
            original: Arc::new(bytes.to_vec()),
            mime: classify(bytes).unwrap(),
            alt: "alt".into(),
            edits: Edits::default(),
            stage: Stage::Editing,
            target: target(None),
        }
    }

    #[test]
    fn a_gif_keeps_its_frames_and_a_build_collapses() {
        let it = item(examples::GIF);
        let (full, _) = futures::executor::block_on(prepare(&it)).unwrap();
        assert_eq!(full, strip_gif(examples::GIF).unwrap());
        let a = build(&full, &it.target).unwrap();
        let b = build(&full, &it.target).unwrap();
        assert_eq!(a.genesis.unwrap().id(), b.genesis.unwrap().id());
        let sealed = build(&full, &target(Some((1, [5; 32])))).unwrap();
        assert!(sealed.genesis.unwrap().mime.is_empty());
    }

    #[test]
    fn out_types_keep_transparency() {
        assert_eq!(out_type("image/png"), "image/png");
        assert_eq!(out_type("image/webp"), "image/webp");
        assert_eq!(out_type("image/jpeg"), "image/jpeg");
        assert_eq!(out_type("image/heic"), "image/jpeg");
    }
}
