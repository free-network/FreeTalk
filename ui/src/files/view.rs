//! Images in posts, the lightbox, the composer's upload panel and the admin
//! view's Images section (phase 7).
//!
//! An image is drawn only from bytes this client holds and has checked
//! against its file contract's hashes (an object URL, or a canvas where the
//! page's content security policy refuses those): never from a remote URL.

use dioxus::prelude::*;
use ed25519_dalek::VerifyingKey;
use freetalk_file_core::media::FileRef;
use freetalk_file_core::FileId;
use river_core::room_state::message::MessageId;

use super::upload::{Stage, UploadItem, UPLOADS};
use super::{Shown, FILES};

/// A reference as a card shows it: the board's verdict travels with it.
#[derive(Clone, PartialEq, Debug)]
pub struct RefView {
    pub r: FileRef,
    /// Why it was taken down, if it was (the file or its thumbnail).
    pub denied: Option<String>,
}

/// What the lightbox shows.
#[derive(Clone, PartialEq, Debug)]
pub struct Lightboxed {
    pub file: FileId,
    pub alt: String,
    pub room: VerifyingKey,
    pub post: MessageId,
}

pub static LIGHTBOX: GlobalSignal<Option<Lightboxed>> = Global::new(|| None);

fn id8(f: &FileId) -> String {
    f.to_base58().chars().take(8).collect()
}

/// The references of a post, as its card shows them.
pub fn ref_views(images: &super::BoardImages, refs: Vec<FileRef>) -> Vec<RefView> {
    refs.into_iter()
        .map(|r| {
            let denied = images
                .denied
                .get(&r.file)
                .or_else(|| r.thumb.as_ref().and_then(|t| images.denied.get(t)))
                .cloned();
            RefView { r, denied }
        })
        .collect()
}

/// A post's images, under its text. `compact` (list rows): a count only,
/// nothing fetched.
#[component]
pub fn PostImages(
    post: MessageId,
    room: VerifyingKey,
    refs: Vec<RefView>,
    allowed: bool,
    author: String,
    compact: bool,
) -> Element {
    if compact {
        let n = refs.len();
        return rsx! {
            span {
                "data-testid": "post-image-count",
                class: "text-xs text-text-muted",
                if n == 1 { "🖼 1 image" } else { "🖼 {n} images" }
            }
        };
    }
    rsx! {
        div { "data-testid": "post-images", class: "flex flex-wrap gap-2 mt-2",
            for (i, rv) in refs.into_iter().enumerate() {
                FileImage {
                    key: "{i}-{rv.r.file.to_base58()}",
                    post: post.clone(),
                    room,
                    rv,
                    allowed,
                    author: author.clone(),
                }
            }
        }
    }
}

fn placeholder(testid: &'static str, text: String) -> Element {
    rsx! {
        div {
            "data-testid": testid,
            role: "img",
            "aria-label": "{text}",
            class: "flex items-center justify-center w-40 h-28 p-2 rounded-lg border border-dashed border-border bg-surface text-xs text-text-muted text-center",
            "{text}"
        }
    }
}

/// What a file shows in post `post` of room `room`, reading the snapshot.
fn shown_for(
    post: &MessageId,
    room: &VerifyingKey,
    file: &FileId,
    allowed: bool,
    denied: Option<&String>,
) -> Shown {
    if let Some(d) = denied {
        return Shown::Denied(d.clone());
    }
    if !allowed {
        return Shown::NotAllowed;
    }
    super::want(*file);
    crate::util::signal_guard::anchor();
    let snap = match FILES.try_read() {
        Ok(m) => m.get(file).cloned(),
        Err(_) => {
            crate::util::signal_guard::schedule_nudge();
            None
        }
    };
    let secrets = super::room_secrets(room);
    let images = super::BoardImages {
        allowed: [post.clone()].into(),
        ..Default::default()
    };
    super::shown(&images, post, file, snap.as_deref(), &|v| {
        secrets.get(&v).copied()
    })
}

#[component]
fn FileImage(
    post: MessageId,
    room: VerifyingKey,
    rv: RefView,
    allowed: bool,
    author: String,
) -> Element {
    let mut canvas = use_signal(|| false);
    let RefView { r, denied } = rv;
    let alt = if r.alt.is_empty() {
        "Image without a description".to_string()
    } else {
        r.alt.clone()
    };
    // The thumbnail if there is one; the lightbox opens the full file.
    let shown_file = r.thumb.unwrap_or(r.file);
    let shown = shown_for(&post, &room, &shown_file, allowed, denied.as_ref());
    // A thumbnail that will not come: fall back to the full file.
    let shown = match (shown, r.thumb) {
        (Shown::Blocked(_) | Shown::Partial { .. }, Some(_)) => {
            shown_for(&post, &room, &r.file, allowed, denied.as_ref())
        }
        (s, _) => s,
    };
    let file = r.file;
    match shown {
        Shown::Denied(reason) => placeholder(
            "post-image-denied",
            format!("Image removed by the board's moderators ({reason})"),
        ),
        Shown::NotAllowed => placeholder(
            "post-image-not-allowed",
            format!("Image not shown: {author} can't attach images here"),
        ),
        Shown::Loading(p) => placeholder(
            "post-image-loading",
            match p {
                Some((have, need)) => format!("Loading image… ({have} of {need} parts)"),
                None => "Loading image…".to_string(),
            },
        ),
        Shown::Partial { have, need } => placeholder(
            "post-image-partial",
            format!("Image partially available ({have} of {need} parts)"),
        ),
        Shown::Blocked(why) => placeholder("post-image-blocked", format!("Image blocked: {why}")),
        Shown::Ready(bytes, mime) => {
            let url = super::url_for(&shown_file, &bytes, mime);
            let canvas_id = format!("ft-img-{}-{}", id8(&shown_file), post.0 .0);
            let open = {
                let alt = r.alt.clone();
                let post = post.clone();
                move |_| {
                    let item = Lightboxed {
                        file,
                        alt: alt.clone(),
                        room,
                        post: post.clone(),
                    };
                    crate::util::defer(move || *LIGHTBOX.write() = Some(item));
                }
            };
            if canvas() {
                let (id, b) = (canvas_id.clone(), bytes.clone());
                crate::util::safe_spawn_local(async move {
                    super::js::draw_into(&id, &b, mime).await;
                });
            }
            rsx! {
                button {
                    "data-testid": "post-image-open",
                    r#type: "button",
                    class: "block rounded-lg overflow-hidden border border-border hover:ring-2 hover:ring-accent",
                    title: "{alt}",
                    onclick: open,
                    if canvas() {
                        canvas {
                            "data-testid": "post-image",
                            id: "{canvas_id}",
                            role: "img",
                            "aria-label": "{alt}",
                            class: "max-h-60 max-w-full",
                        }
                    } else {
                        img {
                            "data-testid": "post-image",
                            src: "{url}",
                            alt: "{alt}",
                            "data-file": "{file.to_base58()}",
                            class: "max-h-60 max-w-full object-contain",
                            onerror: move |_| canvas.set(true),
                        }
                    }
                }
            }
        }
    }
}

/// The lightbox: the full image, its alt text, and for moderators who hold
/// `RetireImages`, Deny.
#[component]
pub fn Lightbox() -> Element {
    let mut canvas = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    crate::util::signal_guard::anchor();
    let item = match LIGHTBOX.try_read() {
        Ok(l) => l.clone(),
        Err(_) => {
            crate::util::signal_guard::schedule_nudge();
            None
        }
    };
    let Some(item) = item else {
        return rsx! {};
    };
    let close = move || crate::util::defer(|| *LIGHTBOX.write() = None);
    let shown = shown_for(&item.post, &item.room, &item.file, true, None);
    let board = crate::components::forum::current_board();
    let can_deny = board.as_ref().is_some_and(|b| {
        b.self_vk.is_some_and(|me| {
            crate::board_index::index_for(&b.owner_vk).is_some_and(|ix| {
                ix.view.has_power(
                    &freetalk_index_core::Key(me),
                    freetalk_index_core::Power::RetireImages,
                    None,
                )
            })
        })
    });
    let alt = if item.alt.is_empty() {
        "Image without a description".to_string()
    } else {
        item.alt.clone()
    };
    let file = item.file;
    let body = match shown {
        Shown::Ready(bytes, mime) => {
            let url = super::url_for(&file, &bytes, mime);
            if canvas() {
                let b = bytes.clone();
                crate::util::safe_spawn_local(async move {
                    super::js::draw_into("ft-lightbox-canvas", &b, mime).await;
                });
                rsx! { canvas { id: "ft-lightbox-canvas", "data-testid": "lightbox-image", role: "img", "aria-label": "{alt}", class: "max-h-[80vh] max-w-full" } }
            } else {
                rsx! {
                    img {
                        "data-testid": "lightbox-image",
                        src: "{url}",
                        alt: "{alt}",
                        class: "max-h-[80vh] max-w-full object-contain",
                        onerror: move |_| canvas.set(true),
                    }
                }
            }
        }
        Shown::Partial { have, need } => {
            rsx! { p { "data-testid": "lightbox-partial", class: "text-text-muted", "Image partially available ({have} of {need} parts)" } }
        }
        Shown::Blocked(why) => {
            rsx! { p { "data-testid": "lightbox-blocked", class: "text-text-muted", "Image blocked: {why}" } }
        }
        _ => {
            rsx! { p { "data-testid": "lightbox-loading", class: "text-text-muted", "Loading image…" } }
        }
    };
    rsx! {
        div {
            "data-testid": "lightbox",
            role: "dialog",
            "aria-modal": "true",
            "aria-label": "Image",
            tabindex: "-1",
            class: "fixed inset-0 z-50 flex items-center justify-center bg-black/80 p-4",
            onclick: move |_| close(),
            onkeydown: move |e| if e.key() == Key::Escape { close() },
            onmounted: move |cx| { let _ = cx.data().set_focus(true); },
            div {
                class: "flex flex-col items-center gap-2 max-w-full",
                onclick: move |e| e.stop_propagation(),
                {body}
                p { "data-testid": "lightbox-alt", class: "text-sm text-white text-center max-w-prose", "{alt}" }
                if let Some(e) = error() {
                    p { "data-testid": "lightbox-error", class: "text-sm text-red-300", "{e}" }
                }
                div { class: "flex gap-2",
                    if can_deny {
                        button {
                            "data-testid": "lightbox-deny",
                            r#type: "button",
                            class: "px-3 py-1 rounded-lg bg-red-600 text-white text-sm",
                            onclick: move |_| {
                                let Some(b) = crate::components::forum::current_board() else { return };
                                match deny(&b, &file, true, String::new()) {
                                    Ok(()) => close(),
                                    Err(e) => error.set(Some(e)),
                                }
                            },
                            "Deny this image"
                        }
                    }
                    button {
                        "data-testid": "lightbox-close",
                        r#type: "button",
                        class: "px-3 py-1 rounded-lg bg-surface text-text text-sm",
                        onclick: move |_| close(),
                        "Close"
                    }
                }
            }
        }
    }
}

/// Writes a denial (or its retirement) to the board index.
pub fn deny(
    board: &crate::components::forum::BoardView,
    file: &FileId,
    denied: bool,
    text: String,
) -> Result<(), String> {
    crate::components::forum::category_admin::write(
        board,
        freetalk_index_core::IndexBody::FileDeny {
            file: freetalk_index_core::RecordId(file.0),
            denied,
            reason: freetalk_index_core::ModReason::new(
                freetalk_index_core::ReasonCode::Abuse,
                text,
            ),
        },
    )
}

const ACCEPT: &str = "image/png,image/jpeg,image/webp,image/gif,image/heic,image/heif,.heic,.heif";

/// The composer's images: Add image (picker), paste and drop onto the text,
/// and the queue. Shown only when this client may attach images here.
#[component]
pub fn UploadPanel(zone_id: String) -> Element {
    use_hook(|| {
        super::js::set_picked_callback(|bytes, name, _ty| super::upload::picked(bytes, name));
    });
    let zone = zone_id.clone();
    use_effect(move || super::js::wire_inputs(&zone, "compose-image-input"));
    crate::util::signal_guard::anchor();
    let items = match UPLOADS.try_read() {
        Ok(u) => u.clone(),
        Err(_) => {
            crate::util::signal_guard::schedule_nudge();
            Vec::new()
        }
    };
    rsx! {
        div { "data-testid": "compose-images", class: "space-y-2",
            div { class: "flex items-center gap-2",
                input {
                    id: "compose-image-input",
                    "data-testid": "compose-image-input",
                    r#type: "file",
                    accept: ACCEPT,
                    multiple: true,
                    class: "hidden",
                }
                button {
                    "data-testid": "compose-image-button",
                    r#type: "button",
                    class: "px-3 py-1 rounded-lg text-sm bg-surface border border-border text-text hover:bg-panel",
                    onclick: move |_| super::js::open_picker("compose-image-input"),
                    "🖼 Add image"
                }
                span { class: "text-xs text-text-muted",
                    "or paste or drop one onto the text. PNG, JPEG, WebP or GIF; location and camera data are removed."
                }
            }
            for it in items {
                UploadRow { key: "{it.id}", item: it }
            }
        }
    }
}

#[component]
fn UploadRow(item: UploadItem) -> Element {
    let id = item.id;
    let canvas_id = format!("ft-upload-preview-{id}");
    {
        let (cid, bytes, mime, edits) = (
            canvas_id.clone(),
            item.original.clone(),
            item.mime,
            item.edits,
        );
        let editing = item.stage == Stage::Editing;
        use_effect(use_reactive!(|(edits, editing)| {
            if editing {
                let (cid, bytes) = (cid.clone(), bytes.clone());
                crate::util::safe_spawn_local(async move {
                    super::js::preview(&cid, &bytes, mime, edits).await;
                });
            }
        }));
    }
    let mut alt = use_signal(|| item.alt.clone());
    // The sliders track the DOM synchronously; the queue follows (deferred).
    let mut crop = use_signal(|| item.edits.crop);
    crate::util::signal_guard::anchor();
    let status = match &item.stage {
        Stage::Uploading { file, thumb } => {
            let files = match FILES.try_read() {
                Ok(f) => f.clone(),
                Err(_) => {
                    crate::util::signal_guard::schedule_nudge();
                    Default::default()
                }
            };
            let progress = |f: &FileId| {
                files.get(f).map(|s| {
                    let need = s.state.genesis.as_ref().map_or(0, |g| g.chunk_count);
                    (s.status, need)
                })
            };
            let main = progress(file);
            let failures = main.map_or(0, |(s, _)| s.push_failures)
                + thumb
                    .as_ref()
                    .and_then(progress)
                    .map_or(0, |(s, _)| s.push_failures);
            match main {
                Some((s, _)) if s.local => (
                    "Kept on this device only (this board is not synced)".to_string(),
                    false,
                ),
                Some((s, need)) if s.remote_chunks >= need && need > 0 => {
                    ("Uploaded".to_string(), false)
                }
                Some((s, need)) => (
                    format!(
                        "Uploading… {} of {need} parts confirmed{}",
                        s.remote_chunks,
                        if failures > 0 {
                            format!(", retried {failures} times")
                        } else {
                            String::new()
                        }
                    ),
                    failures > 0,
                ),
                None => ("Uploading…".to_string(), false),
            }
        }
        Stage::Preparing => ("Preparing (removing metadata)…".to_string(), false),
        Stage::Failed(e) => (e.clone(), true),
        Stage::Editing => (String::new(), false),
    };
    let (status_text, retryable) = status;
    let editing = item.stage == Stage::Editing;
    let gif = item.is_gif();
    let crop_labels = ["left", "top", "right", "bottom"];
    rsx! {
        div {
            "data-testid": "upload-item",
            "data-stage": match &item.stage { Stage::Editing => "editing", Stage::Preparing => "preparing", Stage::Uploading { .. } => "uploading", Stage::Failed(_) => "failed" },
            class: "rounded-lg border border-border p-2 space-y-2",
            div { class: "flex items-center gap-2 text-sm text-text",
                span { class: "truncate", "{item.name}" }
                span { class: "text-xs text-text-muted", "({item.original.len() / 1024} KiB)" }
            }
            if editing {
                canvas { id: "{canvas_id}", "data-testid": "upload-preview", class: "max-h-48 max-w-full rounded border border-border", "aria-hidden": "true" }
                if gif {
                    p { class: "text-xs text-text-muted", "GIFs keep their animation, so they can't be cropped or rotated." }
                } else {
                    div { class: "flex flex-wrap items-center gap-2 text-sm",
                        button {
                            "data-testid": "upload-rotate-left", r#type: "button",
                            class: "px-2 py-1 rounded bg-surface border border-border", title: "Rotate left",
                            onclick: move |_| super::upload::edit(id, |i| i.edits.turns = (i.edits.turns + 3) % 4),
                            "⟲"
                        }
                        button {
                            "data-testid": "upload-rotate-right", r#type: "button",
                            class: "px-2 py-1 rounded bg-surface border border-border", title: "Rotate right",
                            onclick: move |_| super::upload::edit(id, |i| i.edits.turns = (i.edits.turns + 1) % 4),
                            "⟳"
                        }
                        for (k, label) in crop_labels.into_iter().enumerate() {
                            label { key: "{label}", class: "flex items-center gap-1 text-xs text-text-muted",
                                "Crop {label}"
                                input {
                                    "data-testid": "upload-crop-{label}",
                                    r#type: "range", min: "0", max: "45", step: "1",
                                    value: "{(crop.read()[k] * 100.0).round()}",
                                    oninput: move |e| {
                                        let v = e.value().parse::<f32>().unwrap_or(0.0) / 100.0;
                                        crop.write()[k] = v;
                                        super::upload::edit(id, move |i| i.edits.crop[k] = v);
                                    },
                                }
                            }
                        }
                    }
                }
                label { class: "block text-sm text-text",
                    "Description for people who can't see the image (alt text)"
                    input {
                        "data-testid": "upload-alt-input",
                        r#type: "text",
                        maxlength: "{super::upload::MAX_ALT}",
                        class: "w-full mt-1 px-2 py-1 rounded bg-surface border border-border text-text",
                        placeholder: "What the image shows",
                        value: "{alt}",
                        oninput: move |e| alt.set(e.value()),
                    }
                }
            }
            if !status_text.is_empty() {
                p { "data-testid": "upload-status", class: "text-xs text-text-muted", "{status_text}" }
            }
            div { class: "flex gap-2",
                if editing {
                    button {
                        "data-testid": "upload-start", r#type: "button",
                        class: "px-3 py-1 rounded-lg bg-accent text-white text-sm",
                        onclick: {
                            let item = item.clone();
                            move |_| {
                                let mut it = item.clone();
                                it.alt = alt.peek().chars().take(super::upload::MAX_ALT).collect();
                                super::upload::start(it);
                            }
                        },
                        "Upload"
                    }
                }
                if retryable {
                    button {
                        "data-testid": "upload-retry", r#type: "button",
                        class: "px-3 py-1 rounded-lg bg-surface border border-border text-sm",
                        onclick: {
                            let item = item.clone();
                            move |_| match &item.stage {
                                Stage::Uploading { file, thumb } => {
                                    super::sync::retry(file);
                                    if let Some(t) = thumb { super::sync::retry(t); }
                                }
                                Stage::Failed(_) if !item.mime.is_empty() && item.mime != "image/heic" => {
                                    super::upload::set_stage(id, Stage::Editing)
                                }
                                _ => {}
                            }
                        },
                        "Retry"
                    }
                }
                button {
                    "data-testid": "upload-remove", r#type: "button",
                    class: "px-3 py-1 rounded-lg bg-surface border border-border text-sm",
                    onclick: move |_| super::upload::remove(id),
                    if matches!(item.stage, Stage::Uploading { .. }) { "Dismiss" } else { "Remove" }
                }
            }
        }
    }
}

/// The admin view's Images section: the owner's public-uploads switch and
/// the denylist (deny by id, allow again).
#[component]
pub fn ImagesAdmin() -> Element {
    let mut deny_input = use_signal(String::new);
    let mut error = use_signal(|| None::<String>);
    let Some(board) = crate::components::forum::current_board() else {
        return rsx! {};
    };
    let me = board.self_vk.map(freetalk_index_core::Key);
    let ix = crate::board_index::index_for(&board.owner_vk);
    let can_retire = me.is_some_and(|k| {
        ix.as_ref().is_some_and(|ix| {
            ix.view
                .has_power(&k, freetalk_index_core::Power::RetireImages, None)
        })
    });
    if !board.is_owner && !can_retire {
        return rsx! {};
    }
    let public = board.images.public_uploads;
    let denied: Vec<(FileId, String)> = board
        .images
        .denied
        .iter()
        .map(|(k, v)| (*k, v.clone()))
        .collect();
    rsx! {
        section { "data-testid": "images-admin", class: "space-y-2",
            h3 { class: "text-lg font-semibold text-text", "Images" }
            p { class: "text-sm text-text-muted",
                "Images show when their author holds the attach images power for the post's category, or for every member when public uploads are on. Denied images are never fetched."
            }
            if board.is_owner {
                label { class: "flex items-center gap-2 text-sm text-text",
                    input {
                        "data-testid": "images-public-uploads",
                        r#type: "checkbox",
                        checked: public,
                        onchange: {
                            let board = board.clone();
                            move |e: Event<FormData>| {
                                let body = freetalk_index_core::IndexBody::FilePolicy { public_uploads: e.checked() };
                                if let Err(err) = crate::components::forum::category_admin::write(&board, body) {
                                    error.set(Some(err));
                                }
                            }
                        },
                    }
                    "Public uploads: every member's images show"
                }
            }
            if can_retire {
                div { class: "flex gap-2 items-center",
                    input {
                        "data-testid": "images-deny-input",
                        r#type: "text",
                        class: "flex-1 px-2 py-1 rounded bg-surface border border-border text-text text-sm",
                        placeholder: "Image id (from its freetalk-file: reference)",
                        value: "{deny_input}",
                        oninput: move |e| deny_input.set(e.value()),
                    }
                    button {
                        "data-testid": "images-deny-button",
                        r#type: "button",
                        class: "px-3 py-1 rounded-lg bg-red-600 text-white text-sm",
                        onclick: {
                            let board = board.clone();
                            move |_| {
                                let text = deny_input.peek().trim().trim_start_matches(freetalk_file_core::media::SCHEME).to_string();
                                let id = text.split('?').next().and_then(FileId::from_base58);
                                match id {
                                    Some(f) => match deny(&board, &f, true, String::new()) {
                                        Ok(()) => { deny_input.set(String::new()); error.set(None); }
                                        Err(e) => error.set(Some(e)),
                                    },
                                    None => error.set(Some("Not an image id.".into())),
                                }
                            }
                        },
                        "Deny"
                    }
                }
                if denied.is_empty() {
                    p { "data-testid": "images-denied-empty", class: "text-sm text-text-muted", "No images are denied." }
                }
                ul { "data-testid": "images-denied", class: "space-y-1",
                    for (f, reason) in denied {
                        li { key: "{f.to_base58()}", "data-testid": "images-denied-item", class: "flex items-center gap-2 text-sm text-text",
                            code { "{id8(&f)}" }
                            span { class: "text-text-muted", "{reason}" }
                            button {
                                "data-testid": "images-allow-{id8(&f)}",
                                r#type: "button",
                                class: "px-2 py-0.5 rounded bg-surface border border-border text-xs",
                                onclick: {
                                    let board = board.clone();
                                    move |_| if let Err(e) = deny(&board, &f, false, String::new()) { error.set(Some(e)) }
                                },
                                "Allow again"
                            }
                        }
                    }
                }
            }
            if let Some(e) = error() {
                p { "data-testid": "images-error", class: "text-sm text-red-500", "{e}" }
            }
        }
    }
}
