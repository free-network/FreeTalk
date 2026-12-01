//! Example images (phase 7) for the sample board and the example data's
//! boards: every state a post's image can be in, without a network.
//!
//! - one image in each format (PNG, JPEG, WebP, GIF), by the owner;
//! - a duplicate upload: another member's post of the same PNG, which
//!   builds the same genesis and so the same key (one file, two posts);
//! - a denied file (placeholder; never fetched);
//! - a post by a member without the attach images power (placeholder);
//! - a partially available file (one of its two chunks missing);
//! - a file of exactly the size cap, shown through its thumbnail;
//! - on a private example board, an image sealed to the room's secret.
//!
//! The files are held locally ([`super::sync::hold`] with `local`): never
//! synced.

use ed25519_dalek::SigningKey;
use freetalk_file_core::client::{build_public, build_sealed};
use freetalk_file_core::media::{examples, FileRef};
use freetalk_file_core::{FileId, FileState, Hash32};
use river_core::room_state::message::{MessageId, RoomMessageBody};

use crate::forum_fixture::ForumWriter;

fn id_of(s: &FileState) -> FileId {
    s.genesis.as_ref().expect("an example file").id()
}

fn public(bytes: &[u8]) -> FileState {
    build_public(bytes).expect("an example image")
}

/// The denied example file's id. Nobody holds it: a denied file is never
/// fetched, so its bytes do not matter.
pub fn denied_file() -> FileId {
    Hash32::of(b"FreeTalk example: a denied image")
}

/// The partially available example: the noise PNG without its second chunk.
pub fn partial_file() -> FileState {
    let mut s = public(examples::NOISE_PNG);
    s.chunks.remove(&1);
    s
}

/// Holds every public example file locally.
pub fn register_files() {
    let max = public(&examples::max_size_png());
    for s in [
        public(examples::PNG),
        public(examples::JPEG),
        public(examples::WEBP),
        public(examples::GIF),
        max,
        partial_file(),
    ] {
        super::sync::hold(&s, true, false);
    }
}

fn md(alt: &str, file: FileId, thumb: Option<FileId>) -> String {
    FileRef {
        alt: alt.into(),
        file,
        thumb,
    }
    .to_markdown()
}

/// Who writes the example image posts.
pub struct People<'a> {
    pub owner: &'a SigningKey,
    /// Holds `AttachImages` (`fixtures::add_example_files`).
    pub attacher: &'a SigningKey,
    /// A member without it.
    pub plain: &'a SigningKey,
}

/// The example image posts, by what they show.
#[allow(dead_code)]
pub struct ExamplePosts {
    pub formats: MessageId,
    pub duplicate: MessageId,
    pub denied: MessageId,
    pub not_allowed: MessageId,
    pub partial: MessageId,
    pub max_size: MessageId,
}

fn post(category: &MessageId, title: &str, text: String) -> RoomMessageBody {
    crate::forum_fixture::titled_reply(category, title, &text)
}

/// Adds the example image threads to `category`.
pub fn add_posts(w: &mut ForumWriter<'_>, p: &People<'_>, category: &MessageId) -> ExamplePosts {
    let png = id_of(&public(examples::PNG));
    let formats = w.add(
        p.owner,
        post(
            category,
            "Images in every format",
            format!(
                "PNG, JPEG, WebP and an animated GIF. Click one to open it.\n\n{}\n{}\n{}\n{}",
                md("A sunset gradient (PNG)", png, None),
                md(
                    "A green gradient (JPEG)",
                    id_of(&public(examples::JPEG)),
                    None
                ),
                md(
                    "A red and violet circle (WebP)",
                    id_of(&public(examples::WEBP)),
                    None
                ),
                md(
                    "A blinking circle (animated GIF)",
                    id_of(&public(examples::GIF)),
                    None
                ),
            ),
        ),
    );
    // Built again from the same bytes: the same genesis, so the same key.
    let again = id_of(&public(examples::PNG));
    debug_assert_eq!(again, png);
    let duplicate = w.add(
        p.attacher,
        post(
            category,
            "The same sunset, uploaded again",
            format!(
                "I uploaded the PNG from the thread above again. Identical bytes make an \
                 identical file, so this post and that one share one file contract.\n\n{}",
                md("The same sunset gradient", again, None)
            ),
        ),
    );
    let denied = w.add(
        p.attacher,
        post(
            category,
            "An image the moderators took down",
            format!(
                "The board's moderators denied the image below; readers never fetch it.\n\n{}",
                md("A denied image", denied_file(), None)
            ),
        ),
    );
    let not_allowed = w.add(
        p.plain,
        post(
            category,
            "My holiday photo",
            format!(
                "I don't hold the attach images power here, so my image is not shown.\n\n{}",
                md("A holiday photo", id_of(&public(examples::JPEG)), None)
            ),
        ),
    );
    let partial = w.add(
        p.attacher,
        post(
            category,
            "Static noise, half arrived",
            format!(
                "Only one of this file's two parts is available.\n\n{}",
                md("Grey static noise", id_of(&partial_file()), None)
            ),
        ),
    );
    let max = public(&examples::max_size_png());
    let max_size = w.add(
        p.owner,
        post(
            category,
            "The largest image a post can carry",
            format!(
                "Exactly 4 MiB, shown through its thumbnail; the lightbox opens the full file.\n\n{}",
                md("Grey and dark stripes, 1024 by 4000 pixels", id_of(&max), Some(png))
            ),
        ),
    );
    ExamplePosts {
        formats,
        duplicate,
        denied,
        not_allowed,
        partial,
        max_size,
    }
}

/// A private board's example: an image sealed to its room secret
/// `(version, secret)`, held locally. Returns the post.
pub fn add_sealed_post(
    w: &mut ForumWriter<'_>,
    author: &SigningKey,
    category: &MessageId,
    version: u32,
    secret: &[u8; 32],
    seal: &dyn Fn(RoomMessageBody) -> RoomMessageBody,
) -> MessageId {
    let sealed = build_sealed(examples::WEBP, version, secret).expect("an example image");
    super::sync::hold(&sealed, true, false);
    w.add(
        author,
        seal(post(
            category,
            "A sealed image",
            format!(
                "Sealed to this private board's secret: its file id is a keyed hash, so it \
                 says nothing about the image to anyone outside.\n\n{}",
                md("A red and violet circle, sealed", id_of(&sealed), None)
            ),
        )),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_example_files_are_what_their_posts_say() {
        assert_eq!(id_of(&public(examples::PNG)), id_of(&public(examples::PNG)));
        let p = partial_file();
        assert_eq!(p.progress(), Some((1, 2)));
        let max = public(&examples::max_size_png());
        assert_eq!(
            max.genesis.unwrap().size,
            freetalk_file_core::MAX_FILE_BYTES
        );
    }
}
