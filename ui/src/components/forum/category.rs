//! Category rows and the create-category modal. Only the board owner and
//! admins (the owner's deputies) can create or edit categories; readers
//! ignore categories from anyone else (`board_view`).

use super::{BoardView, ForumMessage, COLOR_PRESETS};
use dioxus::prelude::*;
use river_core::room_state::content::{CategoryEditPayload, DEFAULT_CATEGORY_COLOR};
use river_core::room_state::message::MessageId;

/// `Some(parent)` while the create-category modal is open.
pub static CREATE_CATEGORY: GlobalSignal<Option<Option<MessageId>>> = Global::new(|| None);

pub fn open_create_category(parent: Option<MessageId>) {
    crate::util::defer(move || *CREATE_CATEGORY.write() = Some(parent));
}

#[component]
fn ColorPicker(color: Signal<String>) -> Element {
    rsx! {
        div { class: "flex flex-wrap gap-2",
            for (hex, label) in COLOR_PRESETS.iter() {
                {
                    let hex = *hex;
                    let selected = *color.read() == hex;
                    rsx! {
                        button {
                            r#type: "button",
                            key: "{hex}",
                            "data-testid": "category-color-{label}",
                            class: if selected {
                                "w-8 h-8 rounded-full ring-2 ring-offset-2 ring-offset-panel ring-text flex items-center justify-center"
                            } else {
                                "w-8 h-8 rounded-full hover:scale-110 transition-transform"
                            },
                            style: "background-color: {hex};",
                            title: "{label}",
                            onclick: move |e| {
                                e.stop_propagation();
                                color.set(hex.to_string());
                            },
                            if selected {
                                span { class: "text-white text-sm font-bold", "✓" }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Longest category name accepted in create and edit (FreeTalk's limit).
const MAX_CATEGORY_NAME_CHARS: usize = 50;

/// Name, description, icon and color fields shared by create and edit.
/// Returns an error message for invalid input.
fn validate(name: &str, icon: &str) -> Result<(), &'static str> {
    if name.trim().is_empty() {
        return Err("Name cannot be empty");
    }
    if name.trim().chars().count() > MAX_CATEGORY_NAME_CHARS {
        return Err("Name must be at most 50 characters");
    }
    if !super::icon_is_valid(icon) {
        return Err("Icon must be a single emoji");
    }
    Ok(())
}

#[component]
pub fn CategoryCard(
    board: BoardView,
    category: ForumMessage,
    pending_delete: super::message_card::PendingDelete,
    /// Unread messages filed under it (forum::unread)
    #[props(default)]
    unread: usize,
    /// Posts filed directly under it, and those with their replies
    #[props(default)]
    threads: usize,
    #[props(default)] posts: usize,
) -> Element {
    let mut editing = use_signal(|| false);
    let mut name = use_signal(String::new);
    let mut description = use_signal(String::new);
    let mut icon = use_signal(String::new);
    let color = use_signal(String::new);
    let mut color_w = color;
    let mut error = use_signal(|| None::<String>);
    let nav = navigator();

    let Some(cat) = category.category.clone() else {
        return rsx! {};
    };
    let shown_icon = cat.icon.clone().unwrap_or_else(|| "📁".to_string());
    let can_edit = board.is_admin || category.is_self;
    let id = category.id.clone();
    let board_id = board.board_id();
    let category_id = category.id_string();
    let save = {
        let id = id.clone();
        move || {
            if let Err(e) = validate(&name.peek(), &icon.peek()) {
                error.set(Some(e.to_string()));
                return;
            }
            let desc = description.peek().trim().to_string();
            let edit = CategoryEditPayload {
                new_name: name.peek().trim().to_string(),
                new_description: (!desc.is_empty()).then_some(desc),
                new_icon: super::normalize_icon(&icon.peek()),
                new_color: color.peek().clone(),
            };
            match super::edit_category(id.clone(), edit) {
                Ok(()) => {
                    error.set(None);
                    editing.set(false);
                }
                Err(e) => error.set(Some(format!("Failed to edit category: {e}"))),
            }
        }
    };
    // Enter in the icon or name field saves.
    let on_enter_save = {
        let save = save.clone();
        move || {
            let mut save = save.clone();
            move |e: KeyboardEvent| {
                if e.key() == Key::Enter {
                    e.prevent_default();
                    save();
                }
            }
        }
    };
    let bar = if editing() {
        color.read().clone()
    } else {
        cat.color.clone()
    };
    // Its subcategories, linked inline under the description (Plaza's child
    // boards).
    let children: Vec<(String, String)> = board
        .categories_in(Some(&id))
        .into_iter()
        .map(|c| (c.id_string(), c.title))
        .collect();
    let counts = format!(
        "{threads} {} · {posts} {}",
        if threads == 1 { "thread" } else { "threads" },
        if posts == 1 { "post" } else { "posts" }
    );

    rsx! {
        div {
            "data-testid": "category-item-{category_id}",
            class: "bg-panel hover:bg-surface-hover border-b border-border last:border-b-0 cursor-pointer group relative flex items-stretch",
            onclick: {
                let (board_id, category_id) = (board_id.clone(), category_id.clone());
                move |_| {
                    if !editing() {
                        nav.push(super::routes::Route::Category {
                            board_id: board_id.clone(),
                            category_id: category_id.clone(),
                        });
                    }
                }
            },
            div { class: "w-1 shrink-0", style: "background-color: {bar};" }
            div { class: "flex-1 min-w-0 px-3 py-2.5",
                if let Some(err) = error() {
                    div { "data-testid": "category-edit-error", class: "mb-2 p-2 rounded text-xs text-red-500 border border-red-300", "{err}" }
                }
                if editing() {
                    div {
                        "data-testid": "category-edit-form",
                        class: "space-y-2",
                        onclick: move |e| e.stop_propagation(),
                        // Escape cancels the edit.
                        onkeydown: move |e: KeyboardEvent| {
                            if e.key() == Key::Escape {
                                error.set(None);
                                editing.set(false);
                            }
                        },
                        div { class: "flex gap-2",
                            input {
                                "data-testid": "category-edit-icon",
                                class: "w-12 px-2 py-1 bg-surface border border-border rounded text-2xl text-center",
                                placeholder: "📁",
                                value: "{icon}",
                                oninput: move |e| icon.set(e.value()),
                                onkeydown: on_enter_save(),
                            }
                            input {
                                "data-testid": "category-edit-name",
                                class: "flex-1 px-2 py-1 bg-surface border border-border rounded text-text font-semibold",
                                maxlength: MAX_CATEGORY_NAME_CHARS as i64,
                                value: "{name}",
                                oninput: move |e| name.set(e.value()),
                                onkeydown: on_enter_save(),
                            }
                        }
                        textarea {
                            "data-testid": "category-edit-description",
                            class: "w-full px-2 py-1 bg-surface border border-border rounded text-sm text-text resize-none",
                            rows: 2,
                            placeholder: "Description (optional)",
                            value: "{description}",
                            oninput: move |e| description.set(e.value()),
                        }
                        ColorPicker { color }
                        div { class: "flex gap-2",
                            button {
                                "data-testid": "category-edit-save",
                                class: "px-3 py-1 text-sm bg-accent text-text-inverse rounded",
                                onclick: {
                                    let mut save = save.clone();
                                    move |_| save()
                                },
                                "Save"
                            }
                            button {
                                "data-testid": "category-edit-cancel",
                                class: "px-3 py-1 text-sm bg-surface text-text rounded",
                                onclick: move |_| {
                                    error.set(None);
                                    editing.set(false);
                                },
                                "Cancel"
                            }
                        }
                    }
                } else {
                    div { class: "flex items-center gap-3",
                        span { class: "text-2xl shrink-0", "{shown_icon}" }
                        div { class: "flex-1 min-w-0",
                            div { class: "flex items-center gap-2 min-w-0",
                                h3 { class: "font-semibold text-text group-hover:text-accent truncate", "{cat.name}" }
                                if let Some(r) = board.restricted.get(&category.id) {
                                    span {
                                        "data-testid": "category-restricted-badge",
                                        "data-state": r.slug(),
                                        class: "text-xs px-2 py-0.5 rounded bg-surface text-text-muted whitespace-nowrap",
                                        title: r.notice(),
                                        if r.readable() { "🔒 Restricted" } else { "🔒 Restricted: no access" }
                                    }
                                }
                                super::unread::UnreadBadge { count: unread, testid: "category-unread-badge" }
                            }
                            if let Some(desc) = cat.description.clone() {
                                p { "data-testid": "category-description", class: "text-sm text-text-muted truncate", "{desc}" }
                            }
                            if !children.is_empty() {
                                p { "data-testid": "category-subcategories", class: "text-xs text-text-muted truncate",
                                    "Subcategories: "
                                    for (i, (child_id, child_name)) in children.into_iter().enumerate() {
                                        if i > 0 { ", " }
                                        button {
                                            key: "{child_id}",
                                            r#type: "button",
                                            "data-testid": "category-subcategory-link",
                                            class: "text-accent hover:underline",
                                            onclick: {
                                                let board_id = board_id.clone();
                                                move |e: MouseEvent| {
                                                    e.stop_propagation();
                                                    nav.push(super::routes::Route::Category {
                                                        board_id: board_id.clone(),
                                                        category_id: child_id.clone(),
                                                    });
                                                }
                                            },
                                            "{child_name}"
                                        }
                                    }
                                }
                            }
                        }
                        div { "data-testid": "category-counts", class: "hidden sm:block shrink-0 text-xs text-text-muted text-right", "{counts}" }
                    }
                }
            }
            if can_edit && !editing() {
                div {
                    class: "absolute right-2 top-2 flex md:hidden md:group-hover:flex gap-1 bg-panel rounded shadow border border-border px-1",
                    onclick: move |e| e.stop_propagation(),
                    button {
                        "data-testid": "category-edit-button",
                        class: "text-xs text-text-muted hover:text-text px-1",
                        onclick: {
                            let cat = cat.clone();
                            move |_| {
                                name.set(cat.name.clone());
                                description.set(cat.description.clone().unwrap_or_default());
                                icon.set(cat.icon.clone().unwrap_or_default());
                                color_w.set(cat.color.clone());
                                editing.set(true);
                            }
                        },
                        "edit"
                    }
                    if category.is_self {
                        button {
                            "data-testid": "category-delete-button",
                            class: "text-xs text-text-muted hover:text-red-500 px-1",
                            onclick: {
                                let id = id.clone();
                                move |_| pending_delete.set(Some((id.clone(), super::message_card::DeleteKind::Category)))
                            },
                            "delete"
                        }
                    }
                }
            }
        }
    }
}

#[component]
pub fn CreateCategoryModal() -> Element {
    let mut name = use_signal(String::new);
    let mut description = use_signal(String::new);
    let mut icon = use_signal(String::new);
    let mut color = use_signal(|| DEFAULT_CATEGORY_COLOR.to_string());
    let mut error = use_signal(|| None::<String>);

    crate::util::signal_guard::anchor();
    let parent = match CREATE_CATEGORY.try_read() {
        Ok(p) => p.clone(),
        Err(_) => {
            crate::util::signal_guard::schedule_nudge();
            return rsx! {};
        }
    };
    let Some(parent) = parent else {
        return rsx! {};
    };
    let Some(board) = super::current_board() else {
        return rsx! {};
    };
    let parent_name = parent
        .as_ref()
        .and_then(|p| board.find(p))
        .map(|m| m.title.clone());
    let close = move || crate::util::defer(|| *CREATE_CATEGORY.write() = None);
    let is_admin = board.is_admin;
    let create = {
        let parent = parent.clone();
        move || {
            if !is_admin {
                return;
            }
            if let Err(e) = validate(&name.peek(), &icon.peek()) {
                error.set(Some(e.to_string()));
                return;
            }
            let desc = description.peek().trim().to_string();
            let sent = super::send_category(
                name.peek().trim().to_string(),
                (!desc.is_empty()).then_some(desc),
                super::normalize_icon(&icon.peek()),
                color.peek().clone(),
                parent.clone(),
            );
            match sent {
                Ok(()) => {
                    name.set(String::new());
                    description.set(String::new());
                    icon.set(String::new());
                    color.set(DEFAULT_CATEGORY_COLOR.to_string());
                    error.set(None);
                    close();
                }
                Err(e) => error.set(Some(format!("Failed to create category: {e}"))),
            }
        }
    };
    // Enter in the icon or name field creates.
    let on_enter_create = {
        let create = create.clone();
        move || {
            let mut create = create.clone();
            move |e: KeyboardEvent| {
                if e.key() == Key::Enter {
                    e.prevent_default();
                    create();
                }
            }
        }
    };

    rsx! {
        div {
            class: "fixed inset-0 bg-black/50 flex items-center justify-center z-50",
            onclick: move |_| close(),
            // Escape closes the dialog.
            onkeydown: move |e: KeyboardEvent| {
                if e.key() == Key::Escape {
                    close();
                }
            },
            div {
                "data-testid": "create-category-modal",
                class: "bg-panel rounded-xl shadow-xl w-full max-w-md mx-4 p-6 space-y-4",
                onclick: move |e| e.stop_propagation(),
                h2 { class: "text-lg font-semibold text-text",
                    if let Some(p) = parent_name { "New subcategory in {p}" } else { "New category" }
                }
                if !board.is_admin {
                    p { class: "text-sm text-red-500", "Only board owners and admins can create categories." }
                }
                if let Some(err) = error() {
                    p { "data-testid": "create-category-error", class: "text-sm text-red-500", "{err}" }
                }
                div { class: "flex gap-2",
                    input {
                        "data-testid": "create-category-icon",
                        class: "w-14 px-2 py-2 bg-surface border border-border rounded-lg text-2xl text-center",
                        placeholder: "📁",
                        value: "{icon}",
                        oninput: move |e| icon.set(e.value()),
                        onkeydown: on_enter_create(),
                    }
                    input {
                        "data-testid": "create-category-name",
                        class: "flex-1 px-3 py-2 bg-surface border border-border rounded-lg text-text",
                        placeholder: "Category name",
                        maxlength: MAX_CATEGORY_NAME_CHARS as i64,
                        value: "{name}",
                        oninput: move |e| name.set(e.value()),
                        onkeydown: on_enter_create(),
                    }
                }
                textarea {
                    "data-testid": "create-category-description",
                    class: "w-full px-3 py-2 bg-surface border border-border rounded-lg text-text resize-none",
                    rows: 3,
                    placeholder: "Description (optional)",
                    value: "{description}",
                    oninput: move |e| description.set(e.value()),
                }
                ColorPicker { color }
                div { class: "flex gap-3 justify-end",
                    button {
                        "data-testid": "create-category-cancel",
                        class: "px-4 py-2 rounded-lg bg-surface text-text",
                        onclick: move |_| close(),
                        "Cancel"
                    }
                    button {
                        "data-testid": "create-category-submit",
                        class: "px-4 py-2 rounded-lg bg-accent text-text-inverse disabled:opacity-50",
                        disabled: !board.is_admin,
                        onclick: {
                            let mut create = create.clone();
                            move |_| create()
                        },
                        "Create"
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn category_names_are_capped_at_50_characters() {
        assert!(validate(&"é".repeat(50), "").is_ok());
        assert!(validate(&"é".repeat(51), "").is_err());
        assert!(validate("   ", "").is_err());
    }
}
