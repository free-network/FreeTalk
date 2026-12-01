//! The admin view's category editor (phase 1c): where each category sits
//! (its parent, its home-page group, its order among its siblings) and the
//! home-page groups themselves.
//!
//! All of it is board index data (`CategoryLayout`, the parent in the
//! category's content), so only the owner and admins (`ManageCategories`)
//! can write it, and private boards cannot use it: the index is a public
//! contract and their categories are sealed in the room. Records go through
//! `board_index::sync::queue_category_record`: written once the index has
//! answered, or at once to an example board's local index.

use super::{BoardGroup, BoardView, ForumMessage};
use crate::components::app::ROOMS;
use dioxus::prelude::*;
use freetalk_index_core::{CategoryLayout, IndexBody};
use river_core::room_state::content::CategoryContentV1;
use river_core::room_state::message::MessageId;

/// Every category in tree order, with its depth (0 at the top level).
pub fn category_tree(board: &BoardView) -> Vec<(ForumMessage, usize)> {
    fn walk(
        board: &BoardView,
        parent: Option<&MessageId>,
        depth: usize,
        out: &mut Vec<(ForumMessage, usize)>,
    ) {
        for c in board.categories_in(parent) {
            if out.iter().any(|(seen, _)| seen.id == c.id) {
                continue;
            }
            out.push((c.clone(), depth));
            walk(board, Some(&c.id), depth + 1, out);
        }
    }
    let mut out = Vec::new();
    walk(board, None, 0, &mut out);
    out
}

/// The categories `id` may move under: any but itself and those below it.
pub fn parent_choices(board: &BoardView, id: &MessageId) -> Vec<(MessageId, String)> {
    category_tree(board)
        .into_iter()
        .filter(|(c, _)| !board.category_path(&c.id).iter().any(|p| p.id == *id))
        .map(|(c, depth)| (c.id.clone(), format!("{}{}", "— ".repeat(depth), c.title)))
        .collect()
}

/// The record that puts category `category` (current content `content`)
/// under `parent`, in `group` (top level only) at `order`, and whether new
/// threads in it wait for approval (phase 3).
pub fn placement_record(
    category: MessageId,
    mut content: CategoryContentV1,
    parent: Option<MessageId>,
    group: Option<MessageId>,
    order: Option<i32>,
    moderated: bool,
) -> IndexBody {
    let group = if parent.is_none() { group } else { None };
    content.parent_category_id = parent;
    IndexBody::Category {
        category,
        content: Some(content),
        layout: Some(CategoryLayout {
            group,
            order,
            is_group: false,
            moderated,
        }),
        sealed: None,
    }
}

/// The record for a home-page group (`content: None` retires it).
pub fn group_record(
    id: MessageId,
    name: Option<(String, Option<String>)>,
    order: Option<i32>,
) -> IndexBody {
    match name {
        Some((name, description)) => IndexBody::Category {
            category: id,
            content: Some(CategoryContentV1::new(
                name,
                description,
                "#64748b".to_string(),
            )),
            layout: Some(CategoryLayout {
                order,
                is_group: true,
                ..Default::default()
            }),
            sealed: None,
        },
        None => IndexBody::category(id, None),
    }
}

/// `""` is no order; anything else must be a whole number.
fn parse_order(s: &str) -> Result<Option<i32>, String> {
    let s = s.trim();
    if s.is_empty() {
        return Ok(None);
    }
    s.parse()
        .map(Some)
        .map_err(|_| "Order must be a whole number".to_string())
}

/// Hands `body` to the board index for `board`, signed with this device's
/// key for the board. A synced board's write joins the feedback layer like
/// a category edit's.
pub(super) fn write(board: &BoardView, body: IndexBody) -> Result<(), String> {
    let (sk, sealer) = ROOMS
        .try_read()
        .ok()
        .and_then(|r| {
            r.map.get(&board.owner_vk).map(|room| {
                (
                    room.self_sk.clone(),
                    (!board.is_public).then(|| sealer_for(room)),
                )
            })
        })
        .unwrap_or((None, None));
    // Leftovers: on a private board no readable words reach the public
    // index (`forum::sealed`).
    let body = match (board.is_public, sealer) {
        (true, _) => body,
        (false, Some(s)) => s.seal_body(body)?,
        (false, None) => return Err("The board is busy; try again.".to_string()),
    };
    let local = crate::board_index::local_index(&board.owner_vk).is_some();
    if crate::board_index::sync::queue_category_record(board.owner_vk, body, sk.as_ref()) {
        // A synced board's write reports how it goes (forum::feedback).
        if !local {
            super::feedback::track_index_write(board.owner_vk);
        }
        Ok(())
    } else {
        Err("The board index did not take this change.".to_string())
    }
}

/// What this client seals a private board's index records with: the
/// moderators' epoch key it holds and the room's current secret.
pub(super) fn sealer_for(room: &crate::room_data::RoomData) -> super::sealed::Sealer {
    let ix = crate::board_index::index_for(&room.owner_vk);
    let keyring = match (&ix, room.signing_key()) {
        (Some(ix), Some(sk)) => Some(super::queue::keyring(ix, sk)),
        _ => None,
    };
    super::sealed::Sealer::new(
        keyring.as_deref(),
        ix.as_ref().and_then(|ix| super::sealed::sealable(&ix.view)),
        &room.secrets,
        room.current_secret_version,
    )
}

fn id_of(s: &str) -> Option<MessageId> {
    super::parse_id(s)
}

/// The editor: one row per category, then the groups.
#[component]
pub fn CategoryLayoutEditor() -> Element {
    let mut new_name = use_signal(String::new);
    let mut new_order = use_signal(String::new);
    let mut new_error = use_signal(|| None::<String>);
    let Some(board) = super::current_board() else {
        return rsx! {};
    };
    if !board.is_admin {
        return rsx! {};
    }
    let section = rsx! {
        h2 { class: "text-lg font-semibold text-text mb-1", "Categories and groups" }
        p { class: "text-sm text-text-muted mb-3",
            "Where each category shows: its parent, its group on the board's home page and its order among its neighbours (lower first; empty keeps it after the ordered ones)."
        }
    };
    let tree = category_tree(&board);
    let create = {
        let board = board.clone();
        move |_| {
            let name = new_name.peek().trim().to_string();
            if name.is_empty() {
                new_error.set(Some("A group needs a name".into()));
                return;
            }
            let order = match parse_order(&new_order.peek()) {
                Ok(o) => o,
                Err(e) => {
                    new_error.set(Some(e));
                    return;
                }
            };
            let id = MessageId(freenet_scaffold::util::FastHash(rand::random::<i64>()));
            match write(&board, group_record(id, Some((name, None)), order)) {
                Ok(()) => {
                    new_name.set(String::new());
                    new_order.set(String::new());
                    new_error.set(None);
                    crate::components::toast::show_toast("Group created", None);
                }
                Err(e) => new_error.set(Some(e)),
            }
        }
    };
    rsx! {
        section { "data-testid": "category-layout-editor",
            {section}
            // Leftovers: private boards seal the words (forum::sealed).
            if !board.is_public {
                p { "data-testid": "category-layout-private", class: "bg-surface rounded-lg p-4 text-sm text-text-muted mb-3",
                    "On a private board the names and descriptions written here are sealed to the board's members in the public board index; anyone can see that categories exist, their parents, groups and order."
                }
            }
            if tree.is_empty() {
                p { class: "bg-surface rounded-lg p-4 text-text-muted", "No categories yet." }
            }
            div { class: "space-y-2", "data-testid": "category-layout-list",
                for (cat, depth) in tree {
                    CategoryLayoutRow { key: "{cat.id_string()}", board: board.clone(), category: cat.clone(), depth }
                }
            }
            h3 { class: "font-semibold text-text mt-6 mb-2", "Home-page groups" }
            if board.groups.is_empty() {
                p { class: "text-sm text-text-muted mb-2", "No groups: the home page lists every top-level category together." }
            }
            div { class: "space-y-2", "data-testid": "group-editor-list",
                for g in board.groups.clone() {
                    GroupRow { key: "{super::id_string(&g.id)}", board: board.clone(), group: g.clone() }
                }
            }
            div { class: "flex flex-wrap items-center gap-2 mt-3 bg-surface rounded-lg p-3",
                input {
                    "data-testid": "group-new-name",
                    class: "flex-1 min-w-[10rem] px-2 py-1 bg-panel border border-border rounded text-text",
                    placeholder: "New group name",
                    maxlength: 50,
                    value: "{new_name}",
                    oninput: move |e| new_name.set(e.value()),
                }
                input {
                    "data-testid": "group-new-order",
                    class: "w-20 px-2 py-1 bg-panel border border-border rounded text-text",
                    placeholder: "Order",
                    r#type: "number",
                    value: "{new_order}",
                    oninput: move |e| new_order.set(e.value()),
                }
                button {
                    "data-testid": "group-new-create",
                    class: "px-3 py-1 rounded bg-accent text-text-inverse",
                    onclick: create,
                    "+ Add group"
                }
                if let Some(e) = new_error() {
                    p { "data-testid": "group-new-error", class: "w-full text-sm text-red-500", "{e}" }
                }
            }
        }
    }
}

/// One category's place: parent, group, order.
#[component]
fn CategoryLayoutRow(board: BoardView, category: ForumMessage, depth: usize) -> Element {
    let id = category.id.clone();
    let layout = board.layout_of(&id);
    let current_parent = category
        .category
        .as_ref()
        .and_then(|c| c.parent_category_id.clone())
        .filter(|p| board.find(p).is_some_and(|m| m.is_category()));
    let mut parent = use_signal(|| {
        current_parent
            .as_ref()
            .map(super::id_string)
            .unwrap_or_default()
    });
    let mut group = use_signal(|| {
        layout
            .group
            .as_ref()
            .map(super::id_string)
            .unwrap_or_default()
    });
    let mut order = use_signal(|| layout.order.map(|o| o.to_string()).unwrap_or_default());
    let mut moderated = use_signal(|| layout.moderated);
    let mut error = use_signal(|| None::<String>);
    let choices = parent_choices(&board, &id);
    let top_level = parent.read().is_empty();
    let save = {
        let (board, category) = (board.clone(), category.clone());
        move |_| {
            let order = match parse_order(&order.peek()) {
                Ok(o) => o,
                Err(e) => {
                    error.set(Some(e));
                    return;
                }
            };
            let Some(content) = category.category.clone() else {
                return;
            };
            let body = placement_record(
                category.id.clone(),
                content,
                id_of(&parent.peek()),
                id_of(&group.peek()),
                order,
                *moderated.peek(),
            );
            match write(&board, body) {
                Ok(()) => {
                    error.set(None);
                    crate::components::toast::show_toast(
                        format!("Saved where \u{201C}{}\u{201D} shows", category.title),
                        None,
                    );
                }
                Err(e) => error.set(Some(e)),
            }
        }
    };
    let indent = format!("padding-left: {}rem;", depth as f32 * 1.25 + 0.75);
    rsx! {
        div {
            "data-testid": "category-layout-row-{category.id_string()}",
            class: "flex flex-wrap items-center gap-2 bg-surface rounded-lg py-2 pr-3",
            style: "{indent}",
            span { "data-testid": "category-layout-name", class: "flex-1 min-w-[8rem] text-text font-medium truncate", "{category.title}" }
            label { class: "text-xs text-text-muted", "Parent" }
            select {
                "data-testid": "category-layout-parent",
                class: "px-2 py-1 bg-panel border border-border rounded text-text text-sm max-w-[12rem]",
                value: "{parent}",
                oninput: move |e| parent.set(e.value()),
                option { value: "", "(top level)" }
                for (cid, label) in choices {
                    option { key: "{super::id_string(&cid)}", value: "{super::id_string(&cid)}", "{label}" }
                }
            }
            label { class: "text-xs text-text-muted", "Group" }
            select {
                "data-testid": "category-layout-group",
                class: "px-2 py-1 bg-panel border border-border rounded text-text text-sm max-w-[10rem] disabled:opacity-50",
                disabled: !top_level,
                title: if top_level { "" } else { "Only top-level categories are grouped" },
                value: "{group}",
                oninput: move |e| group.set(e.value()),
                option { value: "", "(no group)" }
                for g in board.groups.clone() {
                    option { key: "{super::id_string(&g.id)}", value: "{super::id_string(&g.id)}", "{g.name}" }
                }
            }
            label { class: "text-xs text-text-muted", "Order" }
            input {
                "data-testid": "category-layout-order",
                class: "w-16 px-2 py-1 bg-panel border border-border rounded text-text text-sm",
                r#type: "number",
                value: "{order}",
                oninput: move |e| order.set(e.value()),
            }
            label {
                class: "flex items-center gap-1 text-xs text-text-muted",
                title: "New threads in this category stay hidden until a moderator approves them",
                input {
                    "data-testid": "category-layout-moderated",
                    r#type: "checkbox",
                    checked: moderated(),
                    onchange: move |e| moderated.set(e.checked()),
                }
                "Approval"
            }
            button {
                "data-testid": "category-layout-save",
                class: "px-3 py-1 rounded bg-accent text-text-inverse text-sm",
                onclick: save,
                "Save"
            }
            if let Some(e) = error() {
                p { "data-testid": "category-layout-error", class: "w-full text-sm text-red-500", "{e}" }
            }
        }
    }
}

/// One home-page group: rename, reorder or remove it.
#[component]
fn GroupRow(board: BoardView, group: BoardGroup) -> Element {
    let mut name = use_signal(|| group.name.clone());
    let mut order = use_signal(|| group.order.map(|o| o.to_string()).unwrap_or_default());
    let mut error = use_signal(|| None::<String>);
    let gid = super::id_string(&group.id);
    let members = board
        .categories_in(None)
        .iter()
        .filter(|c| board.layout_of(&c.id).group.as_ref() == Some(&group.id))
        .count();
    let save = {
        let (board, group) = (board.clone(), group.clone());
        move |_| {
            let n = name.peek().trim().to_string();
            if n.is_empty() {
                error.set(Some("A group needs a name".into()));
                return;
            }
            let order = match parse_order(&order.peek()) {
                Ok(o) => o,
                Err(e) => {
                    error.set(Some(e));
                    return;
                }
            };
            match write(
                &board,
                group_record(
                    group.id.clone(),
                    Some((n, group.description.clone())),
                    order,
                ),
            ) {
                Ok(()) => {
                    error.set(None);
                    crate::components::toast::show_toast("Group saved", None);
                }
                Err(e) => error.set(Some(e)),
            }
        }
    };
    let remove = {
        let (board, group) = (board.clone(), group.clone());
        move |_| match write(&board, group_record(group.id.clone(), None, None)) {
            Ok(()) => crate::components::toast::show_toast(
                format!("Removed the group \u{201C}{}\u{201D}", group.name),
                None,
            ),
            Err(e) => error.set(Some(e)),
        }
    };
    rsx! {
        div { "data-testid": "group-editor-row-{gid}", class: "flex flex-wrap items-center gap-2 bg-surface rounded-lg p-3",
            input {
                "data-testid": "group-name",
                class: "flex-1 min-w-[10rem] px-2 py-1 bg-panel border border-border rounded text-text",
                maxlength: 50,
                value: "{name}",
                oninput: move |e| name.set(e.value()),
            }
            input {
                "data-testid": "group-order",
                class: "w-20 px-2 py-1 bg-panel border border-border rounded text-text",
                r#type: "number",
                value: "{order}",
                oninput: move |e| order.set(e.value()),
            }
            span { class: "text-xs text-text-muted",
                if members == 1 { "1 category" } else { "{members} categories" }
            }
            button { "data-testid": "group-save", class: "px-3 py-1 rounded bg-accent text-text-inverse text-sm", onclick: save, "Save" }
            button { "data-testid": "group-delete", class: "px-3 py-1 rounded bg-panel text-text text-sm hover:text-red-500", onclick: remove, "Remove" }
            if let Some(e) = error() {
                p { class: "w-full text-sm text-red-500", "{e}" }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{board, msg};
    use super::*;

    fn id(h: i64) -> MessageId {
        MessageId(freenet_scaffold::util::FastHash(h))
    }

    #[test]
    fn the_tree_is_depth_first_and_a_category_cannot_move_under_itself() {
        // 1 > 2 > 3, and 4 at the top.
        let b = board(vec![
            msg(1, None, true),
            msg(2, Some(1), true),
            msg(3, Some(2), true),
            msg(4, None, true),
        ]);
        let tree: Vec<(i64, usize)> = category_tree(&b)
            .iter()
            .map(|(c, d)| (c.id.0 .0, *d))
            .collect();
        assert_eq!(tree, vec![(1, 0), (2, 1), (3, 2), (4, 0)]);
        let choices: Vec<i64> = parent_choices(&b, &id(2))
            .iter()
            .map(|(c, _)| c.0 .0)
            .collect();
        assert_eq!(choices, vec![1, 4], "not itself nor 3, below it");
    }

    #[test]
    fn a_subcategory_is_never_grouped_and_orders_parse() {
        let c = CategoryContentV1::new("C".into(), None, "#fff".into());
        let IndexBody::Category {
            content, layout, ..
        } = placement_record(id(1), c.clone(), Some(id(2)), Some(id(9)), Some(3), true)
        else {
            panic!()
        };
        assert_eq!(content.unwrap().parent_category_id, Some(id(2)));
        assert_eq!(
            layout,
            Some(CategoryLayout {
                group: None,
                order: Some(3),
                is_group: false,
                moderated: true,
            })
        );
        let IndexBody::Category { layout, .. } =
            placement_record(id(1), c, None, Some(id(9)), None, false)
        else {
            panic!()
        };
        assert_eq!(layout.unwrap().group, Some(id(9)));
        assert_eq!(parse_order(" -4 "), Ok(Some(-4)));
        assert_eq!(parse_order(""), Ok(None));
        assert!(parse_order("x").is_err());
        let IndexBody::Category {
            layout, content, ..
        } = group_record(id(5), Some(("G".into(), None)), Some(1))
        else {
            panic!()
        };
        assert!(layout.unwrap().is_group && content.is_some());
        assert_eq!(
            group_record(id(5), None, None),
            IndexBody::category(id(5), None)
        );
    }
}
