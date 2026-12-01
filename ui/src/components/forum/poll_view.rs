//! A poll in its post or reply card (phase 4): the options with result bars,
//! voting and changing a vote, and its author's close and edit.

use super::polls::{PollChange, PollSpec, PollState, MAX_OPTION_BYTES, MAX_POLL_OPTIONS};
use super::BoardView;
use dioxus::prelude::*;
use river_core::room_state::message::MessageId;

/// What every poll says about its votes: they are not secret.
pub const VOTES_ARE_PUBLIC: &str =
    "Votes are readable by everyone who can read this board, with who cast them.";

/// A count with its noun: "1 vote", "2 votes".
fn plural(n: usize, one: &str, many: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{n} {many}")
    }
}

/// The share of `total` that `n` is, in whole percent.
pub fn percent(n: usize, total: usize) -> usize {
    if total == 0 {
        0
    } else {
        (n * 100 + total / 2) / total
    }
}

/// Toggles option `i` in a selection: one only on a single-choice poll.
pub fn toggle_choice(selected: &[u32], i: u32, multi: bool) -> Vec<u32> {
    let mut out: Vec<u32> = if multi { selected.to_vec() } else { Vec::new() };
    if multi && out.contains(&i) {
        out.retain(|c| *c != i);
    } else if !out.contains(&i) {
        out.push(i);
    }
    out.sort_unstable();
    out
}

/// The options a composer or editor holds, trimmed, as a spec's.
pub fn clean_options(options: &[String]) -> Vec<String> {
    options.iter().map(|o| o.trim().to_string()).collect()
}

/// The poll's badge for lists: "📊" and whether it is closed.
#[component]
pub fn PollBadge(board: BoardView, id: MessageId) -> Element {
    let Some(poll) = board.polls.get(&id) else {
        return rsx! {};
    };
    let (title, text) = if poll.closed {
        ("Closed poll", "📊 Closed poll")
    } else {
        ("Poll", "📊 Poll")
    };
    rsx! {
        span {
            "data-testid": "forum-thread-poll-badge",
            "data-closed": "{poll.closed}",
            class: "text-xs px-1.5 py-0.5 rounded bg-surface text-text whitespace-nowrap",
            title: "{title}",
            "{text}"
        }
    }
}

/// The poll of the post or reply `id`, if it is one. `summary`: a list card,
/// which only names it.
#[component]
pub fn PollBlock(board: BoardView, id: MessageId, #[props(default)] summary: bool) -> Element {
    let poll = board.polls.get(&id).cloned();
    let mine = poll.as_ref().and_then(|p| p.mine.clone());
    // The choices ticked but not sent yet; `None` follows your vote, so a
    // vote sent here or from another device shows once it is counted.
    let mut picked = use_signal(|| None::<Vec<u32>>);
    let mut editing = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    let mut confirm_close = use_signal(|| false);
    let Some(poll) = poll else {
        return rsx! {};
    };
    let selected: Vec<u32> = picked
        .read()
        .clone()
        .or_else(|| mine.clone())
        .unwrap_or_default();
    let total = poll.total_voters;
    if summary {
        let state = if poll.closed { "closed" } else { "open" };
        return rsx! {
            p {
                "data-testid": "poll-summary",
                class: "text-sm text-text-muted mt-2",
                "📊 Poll, {state}: {plural(poll.spec.options.len(), \"option\", \"options\")}, {plural(total, \"voter\", \"voters\")}"
            }
        };
    }
    let can_vote = board.can_act() && !poll.closed;
    let is_author = board.self_id == Some(poll.author);
    let visible = poll.results_visible(board.self_id);
    let multi = poll.spec.multi;
    let (poll_id, version) = (id.clone(), poll.version.clone());
    let changed = Some(selected.clone()) != mine && !selected.is_empty();
    let vote = {
        let (poll_id, version) = (poll_id.clone(), version.clone());
        move |choices: Vec<u32>| match super::send_vote(poll_id.clone(), version.clone(), choices) {
            Ok(()) => {
                error.set(None);
                picked.set(None);
            }
            Err(e) => error.set(Some(format!("Failed to vote: {e}"))),
        }
    };
    let names = |who: &[river_core::room_state::member::MemberId]| {
        who.iter()
            .map(|w| {
                if Some(*w) == board.self_id {
                    "You".to_string()
                } else {
                    board.member_name(w)
                }
            })
            .collect::<Vec<_>>()
            .join(", ")
    };

    if editing() {
        return rsx! {
            PollEditor {
                poll: poll.clone(),
                poll_id: poll_id.clone(),
                max_title: board.max_title_size,
                on_done: move |_| editing.set(false),
            }
        };
    }

    rsx! {
        div {
            "data-testid": "poll",
            "data-closed": "{poll.closed}",
            "data-multi": "{multi}",
            "data-results-visible": "{visible}",
            class: "mt-3 rounded-xl border border-border bg-surface/50 p-4 space-y-3",
            onclick: move |e| e.stop_propagation(),
            div { class: "flex flex-wrap items-center gap-2 text-xs",
                span { class: "font-semibold text-text", "📊 Poll" }
                span {
                    "data-testid": "poll-kind",
                    class: "px-1.5 py-0.5 rounded bg-surface text-text-muted",
                    if multi {
                        "Choose any"
                    } else {
                        "Choose one"
                    }
                }
                if poll.closed {
                    span {
                        "data-testid": "poll-closed-badge",
                        class: "px-1.5 py-0.5 rounded bg-surface text-text",
                        "🔒 Closed"
                    }
                }
                if poll.edited {
                    span {
                        "data-testid": "poll-edited-badge",
                        class: "px-1.5 py-0.5 rounded bg-surface text-text-muted",
                        "Edited before any vote"
                    }
                }
                if poll.spec.hide_results {
                    span {
                        "data-testid": "poll-hide-badge",
                        class: "px-1.5 py-0.5 rounded bg-surface text-text-muted",
                        "Results after voting"
                    }
                }
            }
            ul { class: "space-y-2", "data-testid": "poll-options",
                for (i, option) in poll.spec.options.iter().enumerate() {
                    {
                        let i32 = i as u32;
                        let n = poll.counts.get(i).copied().unwrap_or(0);
                        let pct = percent(n, total);
                        let ticked = selected.contains(&i32);
                        let from = selected.clone();
                        let counted = mine.as_ref().is_some_and(|m| m.contains(&i32));
                        let who = names(poll.voters.get(i).map(Vec::as_slice).unwrap_or_default());
                        rsx! {
                            li {
                                key: "{i}",
                                "data-testid": "poll-option-{i}",
                                "data-mine": "{counted}",
                                class: "relative rounded-lg border border-border overflow-hidden",
                                if visible {
                                    div {
                                        "data-testid": "poll-bar-{i}",
                                        class: if counted { "absolute inset-y-0 left-0 bg-accent/30" } else { "absolute inset-y-0 left-0 bg-accent/15" },
                                        style: "width: {pct}%;",
                                    }
                                }
                                label { class: "relative flex items-center gap-3 px-3 py-2 text-sm text-text",
                                    if can_vote {
                                        input {
                                            "data-testid": "poll-choice-{i}",
                                            r#type: if multi { "checkbox" } else { "radio" },
                                            name: "poll-{poll_id.0.0}",
                                            checked: ticked,
                                            onchange: move |_| {
                                                picked.set(Some(toggle_choice(&from, i32, multi)));
                                            },
                                        }
                                    }
                                    span { class: "flex-1 break-words", "data-testid": "poll-option-text", "{option}" }
                                    if counted {
                                        span { class: "text-xs text-accent", title: "Your vote", "✓" }
                                    }
                                    if visible {
                                        span {
                                            "data-testid": "poll-count-{i}",
                                            class: "text-xs text-text-muted tabular-nums",
                                            title: "{who}",
                                            "{n} · {pct}%"
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            p { "data-testid": "poll-total", class: "text-xs text-text-muted",
                if visible {
                    "{plural(total, \"voter\", \"voters\")}"
                } else {
                    "Results show once you vote."
                }
                if poll.closed {
                    " · Closed: no more votes."
                }
            }
            if poll.mine_stale {
                p {
                    "data-testid": "poll-stale-note",
                    class: "text-xs text-amber-600",
                    "The poll changed after you voted: vote again."
                }
            }
            if poll.stale > 0 && !poll.mine_stale {
                p {
                    "data-testid": "poll-stale-count",
                    class: "text-xs text-text-muted",
                    "{plural(poll.stale, \"vote\", \"votes\")} on an earlier version of the poll not counted."
                }
            }
            if poll.late > 0 {
                p {
                    "data-testid": "poll-late-note",
                    class: "text-xs text-text-muted",
                    "{plural(poll.late, \"vote\", \"votes\")} outside the close not counted."
                }
            }
            if poll.ignored_votes > 0 {
                p {
                    "data-testid": "poll-ignored-votes",
                    class: "text-xs text-text-muted",
                    "{plural(poll.ignored_votes, \"vote\", \"votes\")} for options this poll does not have ignored."
                }
            }
            if poll.ignored_edits > 0 {
                p {
                    "data-testid": "poll-ignored-edits",
                    class: "text-xs text-text-muted",
                    "{plural(poll.ignored_edits, \"edit\", \"edits\")} by its author ignored: made after a vote or the close."
                }
            }
            if let Some(err) = error() {
                p {
                    "data-testid": "poll-error",
                    class: "text-sm text-red-500",
                    "{err}"
                }
            }
            div { class: "flex flex-wrap items-center gap-2",
                if can_vote {
                    button {
                        "data-testid": "poll-vote-button",
                        class: "px-3 py-1 rounded bg-accent text-text-inverse text-sm disabled:opacity-50 disabled:cursor-not-allowed",
                        disabled: !changed,
                        onclick: {
                            let mut vote = vote.clone();
                            let choices = selected.clone();
                            move |_| vote(choices.clone())
                        },
                        if mine.is_some() {
                            "Change vote"
                        } else {
                            "Vote"
                        }
                    }
                    if mine.is_some() {
                        button {
                            "data-testid": "poll-withdraw-button",
                            class: "px-3 py-1 rounded bg-surface hover:bg-surface-hover text-text text-sm",
                            onclick: {
                                let mut vote = vote.clone();
                                move |_| vote(Vec::new())
                            },
                            "Withdraw vote"
                        }
                    }
                }
                if is_author && board.can_act() && !poll.closed {
                    if poll.editable() {
                        button {
                            "data-testid": "poll-edit-button",
                            class: "px-3 py-1 rounded bg-surface hover:bg-surface-hover text-text text-sm",
                            onclick: move |_| editing.set(true),
                            "Edit poll"
                        }
                    }
                    if confirm_close() {
                        span { class: "text-sm text-text",
                            "Close the poll? Votes after this do not count."
                        }
                        button {
                            "data-testid": "poll-close-confirm",
                            class: "px-3 py-1 rounded bg-red-500 hover:bg-red-600 text-white text-sm",
                            onclick: {
                                let (poll_id, counted) = (poll_id.clone(), poll.vote_ids.clone());
                                move |_| {
                                    confirm_close.set(false);
                                    // Pages first when the votes do not fit
                                    // one message (leftovers).
                                    let changes = super::polls::close_changes(counted.clone(), rand::random());
                                    for change in changes {
                                        if let Err(e) = super::send_poll_change(poll_id.clone(), change) {
                                            error.set(Some(format!("Failed to close: {e}")));
                                            break;
                                        }
                                    }
                                }
                            },
                            "Close poll"
                        }
                        button {
                            "data-testid": "poll-close-cancel",
                            class: "px-3 py-1 rounded bg-surface hover:bg-surface-hover text-text text-sm",
                            onclick: move |_| confirm_close.set(false),
                            "Cancel"
                        }
                    } else {
                        button {
                            "data-testid": "poll-close-button",
                            class: "px-3 py-1 rounded bg-surface hover:bg-surface-hover text-text text-sm",
                            onclick: move |_| confirm_close.set(true),
                            "Close poll"
                        }
                    }
                }
            }
            p {
                "data-testid": "poll-public-note",
                class: "text-xs text-text-muted",
                if poll.spec.hide_results {
                    "Hiding results until you vote is a courtesy only. "
                }
                "{VOTES_ARE_PUBLIC}"
            }
        }
    }
}

/// The options editor shared by the composer and the poll editor.
#[component]
pub fn PollOptionsInput(options: Signal<Vec<String>>, testid: &'static str) -> Element {
    let count = options.read().len();
    rsx! {
        div { class: "space-y-2", "data-testid": "{testid}-options",
            for (i, opt) in options.read().iter().enumerate() {
                div { key: "{i}", class: "flex items-center gap-2",
                    input {
                        "data-testid": "{testid}-option-{i}",
                        r#type: "text",
                        class: "flex-1 px-3 py-2 bg-surface border border-border rounded-lg text-text",
                        placeholder: "Option {i + 1}",
                        maxlength: MAX_OPTION_BYTES as i64,
                        value: "{opt}",
                        oninput: move |e| {
                            let v = e.value().replace(['\n', '\r'], "");
                            options
                                .with_mut(|o| {
                                    if let Some(slot) = o.get_mut(i) {
                                        *slot = v;
                                    }
                                });
                        },
                    }
                    if count > super::polls::MIN_POLL_OPTIONS {
                        button {
                            "data-testid": "{testid}-remove-option-{i}",
                            r#type: "button",
                            class: "p-2 text-text-muted hover:text-red-500",
                            title: "Remove this option",
                            onclick: move |_| {
                                options
                                    .with_mut(|o| {
                                        if i < o.len() {
                                            o.remove(i);
                                        }
                                    });
                            },
                            "✕"
                        }
                    }
                }
            }
            button {
                "data-testid": "{testid}-add-option",
                r#type: "button",
                class: "text-sm text-accent hover:underline disabled:opacity-50 disabled:no-underline",
                disabled: count >= MAX_POLL_OPTIONS,
                onclick: move |_| options.with_mut(|o| o.push(String::new())),
                if count >= MAX_POLL_OPTIONS {
                    "Ten options at most"
                } else {
                    "+ Add option"
                }
            }
        }
    }
}

/// The author's editor for a poll no vote counts on yet.
#[component]
fn PollEditor(
    poll: PollState,
    poll_id: MessageId,
    max_title: usize,
    on_done: EventHandler<()>,
) -> Element {
    let mut title = use_signal(|| poll.spec.title.clone());
    let mut question = use_signal(|| poll.spec.question.clone());
    let options = use_signal(|| poll.spec.options.clone());
    let mut multi = use_signal(|| poll.spec.multi);
    let mut hide = use_signal(|| poll.spec.hide_results);
    let mut error = use_signal(|| None::<String>);
    let spec = PollSpec {
        title: title.read().clone(),
        question: question.read().clone(),
        options: clean_options(&options.read()),
        multi: multi(),
        hide_results: hide(),
    };
    let check = spec.check(max_title);
    let unchanged = spec == poll.spec;
    let save = {
        let (spec, poll_id, seen) = (spec.clone(), poll_id.clone(), poll.vote_ids.clone());
        move |_| {
            let change = PollChange::Edit {
                poll: spec.clone(),
                seen: seen.clone(),
            };
            match super::send_poll_change(poll_id.clone(), change) {
                Ok(()) => on_done.call(()),
                Err(e) => error.set(Some(format!("Failed to save: {e}"))),
            }
        }
    };
    rsx! {
        div {
            "data-testid": "poll-editor",
            class: "mt-3 rounded-xl border border-border p-4 space-y-3",
            onclick: move |e| e.stop_propagation(),
            p { class: "text-xs text-text-muted",
                "A poll can be edited until the first vote counts. An edit that crosses a vote is ignored."
            }
            input {
                "data-testid": "poll-editor-title",
                r#type: "text",
                class: "w-full px-3 py-2 bg-surface border border-border rounded-lg text-text",
                placeholder: "Title (optional on a reply)",
                maxlength: max_title as i64,
                value: "{title}",
                oninput: move |e| title.set(e.value().replace(['\n', '\r'], "")),
            }
            textarea {
                "data-testid": "poll-editor-question",
                class: "w-full px-3 py-2 bg-surface border border-border rounded-lg text-text min-h-[80px]",
                value: "{question}",
                oninput: move |e| question.set(e.value()),
            }
            PollOptionsInput { options, testid: "poll-editor" }
            label { class: "flex items-center gap-2 text-sm text-text",
                input {
                    "data-testid": "poll-editor-multi",
                    r#type: "checkbox",
                    checked: multi(),
                    onchange: move |e| multi.set(e.checked()),
                }
                "Allow several choices"
            }
            label { class: "flex items-center gap-2 text-sm text-text",
                input {
                    "data-testid": "poll-editor-hide",
                    r#type: "checkbox",
                    checked: hide(),
                    onchange: move |e| hide.set(e.checked()),
                }
                "Hide results until you vote"
            }
            if let Err(e) = check {
                p {
                    "data-testid": "poll-editor-invalid",
                    class: "text-xs text-text-muted",
                    "{e.text()}"
                }
            }
            if let Some(err) = error() {
                p {
                    "data-testid": "poll-editor-error",
                    class: "text-sm text-red-500",
                    "{err}"
                }
            }
            div { class: "flex gap-2",
                button {
                    "data-testid": "poll-editor-cancel",
                    class: "px-3 py-1 rounded bg-surface hover:bg-surface-hover text-text text-sm",
                    onclick: move |_| on_done.call(()),
                    "Cancel"
                }
                button {
                    "data-testid": "poll-editor-save",
                    class: "px-3 py-1 rounded bg-accent text-text-inverse text-sm disabled:opacity-50 disabled:cursor-not-allowed",
                    disabled: check.is_err() || unchanged,
                    onclick: save,
                    "Save poll"
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percents_round_and_never_divide_by_zero() {
        assert_eq!(percent(0, 0), 0);
        assert_eq!(percent(1, 3), 33);
        assert_eq!(percent(2, 3), 67);
        assert_eq!(percent(3, 3), 100);
    }

    #[test]
    fn choices_toggle_one_or_many() {
        assert_eq!(toggle_choice(&[0], 2, false), vec![2]);
        assert_eq!(toggle_choice(&[2], 2, false), vec![2], "a radio stays on");
        assert_eq!(toggle_choice(&[2], 0, true), vec![0, 2]);
        assert_eq!(toggle_choice(&[0, 2], 2, true), vec![0]);
    }
}
