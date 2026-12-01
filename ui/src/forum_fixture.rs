//! Signed forum content builders (FreeTalk), shared by the example data
//! (`feature = "example-data"`) and the debug builds' sample board
//! (`crate::sample_board`).
//!
//! Everything here signs with the author's real key, so the records pass
//! `ChatRoomStateV1` verification exactly as network records do.

use ed25519_dalek::SigningKey;
use river_core::room_state::content::{
    ActionContentV1, CategoryContentV1, ReplyContentV1, ACTION_CONTENT_VERSION,
    CONTENT_TYPE_ACTION, CONTENT_TYPE_REPLY, REPLY_CONTENT_VERSION,
};
use river_core::room_state::member::MemberId;
use river_core::room_state::message::{
    AuthorizedMessageV1, MessageId, MessageV1, MessagesV1, RoomMessageBody,
};
use std::time::{Duration, UNIX_EPOCH};

/// The signed time `ms` milliseconds after the Unix epoch.
pub fn signed_time(ms: u64) -> river_core::SignedTime {
    river_core::SignedTime::from(UNIX_EPOCH + Duration::from_millis(ms))
}

/// Now, in milliseconds since the Unix epoch (wasm-compatible).
pub fn now_ms() -> u64 {
    crate::util::get_current_system_time()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

/// Appends signed messages to one room's message list, each `step_ms` after
/// the previous one.
pub struct ForumWriter<'a> {
    owner_id: MemberId,
    messages: &'a mut MessagesV1,
    time_ms: u64,
    step_ms: u64,
}

impl<'a> ForumWriter<'a> {
    pub fn new(
        owner_id: MemberId,
        messages: &'a mut MessagesV1,
        start_ms: u64,
        step_ms: u64,
    ) -> Self {
        Self {
            owner_id,
            messages,
            time_ms: start_ms,
            step_ms,
        }
    }

    /// The time the next message will carry.
    pub fn next_time_ms(&self) -> u64 {
        self.time_ms + self.step_ms
    }

    /// Signs `content` as `author_key`'s member and appends it.
    pub fn add(&mut self, author_key: &SigningKey, content: RoomMessageBody) -> MessageId {
        self.time_ms += self.step_ms;
        let msg = AuthorizedMessageV1::new(
            MessageV1 {
                room_owner: self.owner_id,
                author: MemberId::from(&author_key.verifying_key()),
                time: signed_time(self.time_ms),
                content,
            },
            author_key,
        );
        let id = msg.id();
        self.messages.messages.push(msg);
        id
    }

    /// Signs `content` with the claimed time `time_ms` (not the writer's
    /// next time): a backdated message. The writer's clock does not move.
    pub fn add_at(
        &mut self,
        author_key: &SigningKey,
        content: RoomMessageBody,
        time_ms: u64,
    ) -> MessageId {
        let msg = AuthorizedMessageV1::new(
            MessageV1 {
                room_owner: self.owner_id,
                author: MemberId::from(&author_key.verifying_key()),
                time: signed_time(time_ms),
                content,
            },
            author_key,
        );
        let id = msg.id();
        self.messages.messages.push(msg);
        id
    }

    /// Sorts into the room's canonical order and rebuilds the actions cache.
    pub fn finish(self) {
        self.messages.messages.sort_by_key(|m| m.order_key());
        self.messages.rebuild_actions_state();
    }
}

/// A reply to `target` (a post, a reply or a category); with a title, it is a
/// post in that category.
pub fn titled_reply(target: &MessageId, title: &str, text: &str) -> RoomMessageBody {
    RoomMessageBody::public_raw(
        CONTENT_TYPE_REPLY,
        REPLY_CONTENT_VERSION,
        ReplyContentV1::new(
            text.to_string(),
            target.clone(),
            String::new(),
            String::new(),
        )
        .with_title(title.to_string())
        .encode(),
    )
}

/// A category, optionally nested under `parent`.
pub fn category(
    name: &str,
    description: Option<&str>,
    color: &str,
    icon: Option<&str>,
    parent: Option<&MessageId>,
) -> RoomMessageBody {
    RoomMessageBody::category(
        CategoryContentV1::new(
            name.to_string(),
            description.map(str::to_string),
            color.to_string(),
        )
        .with_icon(icon.map(str::to_string))
        .with_parent(parent.cloned()),
    )
}

/// An edit replacing a post's title and text.
pub fn edit_post(target: &MessageId, title: &str, text: &str) -> RoomMessageBody {
    RoomMessageBody::public_raw(
        CONTENT_TYPE_ACTION,
        ACTION_CONTENT_VERSION,
        ActionContentV1::edit_with_title(target.clone(), title.to_string(), text.to_string())
            .encode(),
    )
}

/// Threads [`add_long_lists`] files in its category: more than a page
/// (`forum::layout::THREADS_PER_PAGE`), so the list pages.
pub const LONG_LIST_THREADS: usize = 25;
/// Replies to the long thread: more than a page of replies.
pub const LONG_THREAD_REPLIES: usize = 25;
/// The long thread's title.
pub const LONG_THREAD_TITLE: &str = "A thread with many replies";

/// What [`add_long_lists`] made.
pub struct LongLists {
    /// The post with [`LONG_THREAD_REPLIES`] replies
    pub long_thread: MessageId,
    /// Its replies, oldest first ("Reply 01" … )
    pub replies: Vec<MessageId>,
}

/// Lists long enough to page (FreeTalk's layout, phase 1c), in `category`:
/// [`LONG_LIST_THREADS`] posts "Thread 01" … by turns of `authors`, then
/// [`LONG_THREAD_TITLE`] with [`LONG_THREAD_REPLIES`] replies "Reply 01" …,
/// one of them answered (a nested reply stays on its parent's page).
pub fn add_long_lists(
    w: &mut ForumWriter<'_>,
    authors: &[&SigningKey],
    category: &MessageId,
) -> LongLists {
    let by = |i: usize| authors[i % authors.len()];
    for i in 1..=LONG_LIST_THREADS {
        w.add(
            by(i),
            titled_reply(
                category,
                &format!("Thread {i:02}"),
                &format!("Filler thread number {i}, so this category's list pages."),
            ),
        );
    }
    let long_thread = w.add(
        by(0),
        titled_reply(
            category,
            LONG_THREAD_TITLE,
            "Its replies fill more than one page; a permalink to a late reply opens that page.",
        ),
    );
    let mut replies = Vec::new();
    for i in 1..=LONG_THREAD_REPLIES {
        replies.push(w.add(
            by(i + 1),
            titled_reply(
                &long_thread,
                "",
                &format!("Reply {i:02} in the long thread."),
            ),
        ));
    }
    // A reply to the 22nd: on page 2 with it.
    w.add(
        by(1),
        titled_reply(&replies[21], "", "A nested answer to reply 22."),
    );
    LongLists {
        long_thread,
        replies,
    }
}

/// Where [`add_moderation_threads`] files its threads.
pub struct ModerationCategories {
    pub announcements: MessageId,
    pub general: MessageId,
    /// A subcategory of `general`, if the board has one (else `general`).
    pub sub: Option<MessageId>,
}

/// The threads the example moderation (phase 2,
/// `freetalk_index_core::fixtures::add_example_moderation`) acts on, by
/// turns of `authors` (four, repeats allowed): a pinned one, an announced
/// one and one outside the helpers' scope in Announcements; a closed thread
/// with two replies and a third reply backdated to before them (outside the
/// close's frontier); a reopened thread; a thread at the root that two
/// moderators move at once; a duplicate merged into "Build tips", whose
/// reply about fonts is split off; a post hidden then restored; a trashed
/// thread; and a thread the ignored records target. `purged` is the id of a
/// post the room no longer holds (its author was banned).
pub fn add_moderation_threads(
    w: &mut ForumWriter<'_>,
    authors: [&SigningKey; 4],
    cats: &ModerationCategories,
    purged: MessageId,
) -> freetalk_index_core::fixtures::ExamplePosts {
    let [a, b, c, d] = authors;
    let sub = cats.sub.clone().unwrap_or_else(|| cats.general.clone());
    let pinned = w.add(
        a,
        titled_reply(
            &cats.announcements,
            "Board rules (pinned)",
            "Be kind, stay on topic. A moderator pinned this thread.",
        ),
    );
    let announced = w.add(
        a,
        titled_reply(
            &cats.announcements,
            "Read me first (announced)",
            "An announcement shows above every list of the board.",
        ),
    );
    let outside_scope = w.add(
        b,
        titled_reply(
            &cats.announcements,
            "Outside the helpers' category",
            "A helper scoped to General tried to hide this; the board ignores it.",
        ),
    );
    let closed_start = w.next_time_ms();
    let closed = w.add(
        a,
        titled_reply(
            &cats.general,
            "Release schedule (closed)",
            "Closed once it was answered. Replies after the close stay hidden.",
        ),
    );
    let r1 = w.add(
        b,
        titled_reply(&closed, "", "Monthly, on the first Monday."),
    );
    let r2 = w.add(c, titled_reply(&r1, "", "Thanks, that settles it."));
    // Claims a time before the counted replies, but the close's frontier
    // does not name it: it stays hidden.
    w.add_at(
        d,
        titled_reply(&closed, "", "Backdated: sneaking in after the close."),
        closed_start + 1,
    );
    let reopened = w.add(
        c,
        titled_reply(
            &cats.general,
            "Feedback wanted (reopened)",
            "Closed by mistake and reopened.",
        ),
    );
    let moving = w.add(
        d,
        RoomMessageBody::public_post(
            "Moving day".into(),
            "Posted outside every category; two moderators filed it at once.".into(),
        ),
    );
    let merged = w.add(
        d,
        titled_reply(
            &sub,
            "Duplicate: how do I build it?",
            "Asked again; merged into the build tips.",
        ),
    );
    let merge_target = w.add(
        b,
        titled_reply(&sub, "Build tips", "Collected advice on building."),
    );
    let split_reply = w.add(
        c,
        titled_reply(
            &merge_target,
            "",
            "A tangent about fonts, split off into a thread of its own.",
        ),
    );
    let hidden_restored = w.add(
        c,
        titled_reply(
            &cats.general,
            "Reported, then restored",
            "Hidden after a report, restored when the report was found wrong.",
        ),
    );
    let trashed = w.add(
        d,
        RoomMessageBody::public_post("Trashed thread".into(), "Spam, in the trash.".into()),
    );
    let untouched = w.add(
        a,
        titled_reply(
            &cats.general,
            "Still here (ignored records)",
            "Three moderators without the power tried to hide or trash this.",
        ),
    );
    freetalk_index_core::fixtures::ExamplePosts {
        pinned,
        announced,
        closed,
        closed_frontier: [r1, r2].into(),
        reopened,
        moving,
        move_a: Some(cats.general.clone()),
        move_b: Some(sub.clone()),
        merged,
        merge_target,
        split_reply,
        split_to: Some(cats.general.clone()),
        hidden_restored,
        trashed,
        untouched,
        outside_scope,
        purged,
        purged_category: None,
    }
}

/// The moderated category the phase 3 examples file threads in.
pub fn introductions_content() -> CategoryContentV1 {
    CategoryContentV1::new(
        "Introductions".to_string(),
        Some("Say hello. New threads wait for a moderator's approval.".to_string()),
        "#14b8a6".to_string(),
    )
    .with_icon(Some("\u{1F44B}".to_string()))
}

/// The room side of the phase 3 example's approval queue.
pub struct ModeratedThreads {
    pub category: MessageId,
    pub pending: MessageId,
    pub approved: MessageId,
    pub rejected: MessageId,
}

/// "Introductions" (by `owner`), with a thread that waits, one a moderator
/// approves and one a moderator rejects (the board index's records,
/// `fixtures::add_example_phase3`, decide which is which).
pub fn add_moderated_threads(
    w: &mut ForumWriter<'_>,
    owner: &SigningKey,
    pending_author: &SigningKey,
    approved_author: &SigningKey,
    rejected_author: &SigningKey,
) -> ModeratedThreads {
    let category = w.add(owner, RoomMessageBody::category(introductions_content()));
    let approved = w.add(
        approved_author,
        titled_reply(
            &category,
            "Hello, I build things (approved)",
            "A moderator approved this introduction, so everyone sees it.",
        ),
    );
    let rejected = w.add(
        rejected_author,
        titled_reply(
            &category,
            "Cheap tokens here (rejected)",
            "A moderator rejected this: only its author sees it.",
        ),
    );
    let pending = w.add(
        pending_author,
        titled_reply(
            &category,
            "Hi, I'm new (waiting for approval)",
            "Nobody approved this yet: only its author and the moderators see it.",
        ),
    );
    ModeratedThreads {
        category,
        pending,
        approved,
        rejected,
    }
}

/// A report of `target` by `reporter`, sealed to the epoch `epoch`.
pub fn add_report(
    w: &mut ForumWriter<'_>,
    reporter: &SigningKey,
    epoch: (freetalk_index_core::RecordId, [u8; 32]),
    target: &MessageId,
    code: freetalk_index_core::ReasonCode,
    text: &str,
) -> MessageId {
    use crate::components::forum::room_records::{
        ReportBodyV1, ReportContentV1, CONTENT_TYPE_REPORT, RECORD_VERSION,
    };
    let content = ReportContentV1::seal(
        epoch.0,
        &epoch.1,
        reporter,
        &ReportBodyV1 {
            target: target.clone(),
            code,
            text: text.to_string(),
        },
    );
    w.add(
        reporter,
        RoomMessageBody::public_raw(CONTENT_TYPE_REPORT, RECORD_VERSION, content.encode()),
    )
}

/// A thread author's moderation record (or anyone's, for an ignored one).
pub fn add_topic_mod(
    w: &mut ForumWriter<'_>,
    author: &SigningKey,
    topic: &MessageId,
    action: crate::components::forum::room_records::TopicModAction,
) -> MessageId {
    use crate::components::forum::room_records::{
        TopicModContentV1, CONTENT_TYPE_TOPIC_MOD, RECORD_VERSION,
    };
    let content = TopicModContentV1 {
        topic: topic.clone(),
        action,
    };
    w.add(
        author,
        RoomMessageBody::public_raw(CONTENT_TYPE_TOPIC_MOD, RECORD_VERSION, content.encode()),
    )
}

/// The epoch `id` of `ex`'s index and its public key.
pub fn epoch_of(
    ex: &freetalk_index_core::fixtures::ExampleIndex,
    id: freetalk_index_core::RecordId,
) -> (freetalk_index_core::RecordId, [u8; 32]) {
    match ex.state.records().get(&id).map(|r| &r.body) {
        Some(freetalk_index_core::IndexBody::KeyEpoch { public, .. }) => (
            id,
            public
                .0
                .as_slice()
                .try_into()
                .expect("a 32-byte public key"),
        ),
        _ => panic!("not a key epoch"),
    }
}

/// A poll (phase 4) by `author`, filed under `parent`.
pub fn add_poll(
    w: &mut ForumWriter<'_>,
    author: &SigningKey,
    parent: Option<&MessageId>,
    poll: crate::components::forum::polls::PollSpec,
) -> MessageId {
    use crate::components::forum::polls::{PollContentV1, CONTENT_TYPE_POLL};
    use crate::components::forum::room_records::RECORD_VERSION;
    let content = PollContentV1 {
        parent: parent.cloned(),
        poll,
    };
    w.add(
        author,
        RoomMessageBody::public_raw(CONTENT_TYPE_POLL, RECORD_VERSION, content.encode()),
    )
}

fn vote_body(poll: &MessageId, version: &MessageId, choices: &[u32]) -> RoomMessageBody {
    use crate::components::forum::polls::{VoteContentV1, CONTENT_TYPE_VOTE};
    use crate::components::forum::room_records::RECORD_VERSION;
    let content = VoteContentV1 {
        poll: poll.clone(),
        version: version.clone(),
        choices: choices.to_vec(),
    };
    RoomMessageBody::public_raw(CONTENT_TYPE_VOTE, RECORD_VERSION, content.encode())
}

/// `voter`'s vote on `poll`'s version `version`.
pub fn add_vote(
    w: &mut ForumWriter<'_>,
    voter: &SigningKey,
    poll: &MessageId,
    version: &MessageId,
    choices: &[u32],
) -> MessageId {
    w.add(voter, vote_body(poll, version, choices))
}

/// A vote whose claimed time is `time_ms` (backdated).
pub fn add_vote_at(
    w: &mut ForumWriter<'_>,
    voter: &SigningKey,
    poll: &MessageId,
    choices: &[u32],
    time_ms: u64,
) -> MessageId {
    w.add_at(voter, vote_body(poll, poll, choices), time_ms)
}

/// A poll's edit or close (by its author, or by someone else: ignored).
pub fn add_poll_change(
    w: &mut ForumWriter<'_>,
    author: &SigningKey,
    poll: &MessageId,
    change: crate::components::forum::polls::PollChange,
) -> MessageId {
    use crate::components::forum::polls::{PollChangeContentV1, CONTENT_TYPE_POLL_CHANGE};
    use crate::components::forum::room_records::RECORD_VERSION;
    let content = PollChangeContentV1 {
        poll: poll.clone(),
        change,
    };
    w.add(
        author,
        RoomMessageBody::public_raw(CONTENT_TYPE_POLL_CHANGE, RECORD_VERSION, content.encode()),
    )
}

/// Titles of the example polls (`add_example_polls`).
pub const POLL_SINGLE: &str = "Poll: which editor do you use?";
pub const POLL_MULTI: &str = "Poll: where do you run a node?";
pub const POLL_CLOSED: &str = "Poll: name the next release (closed)";
pub const POLL_EDITED: &str = "Poll: meetup day (edited before any vote)";
pub const POLL_IGNORED_EDIT: &str = "Poll: logo colour (edit after a vote ignored)";
pub const POLL_HIDDEN: &str = "Poll: favourite feature (results after voting)";
/// Leftovers: closed with more votes than one message names, on a page.
pub const POLL_PAGED: &str = "Poll: board name vote (closed on pages)";
/// The ten-option poll is a reply in the single-choice poll's thread.
pub const POLL_MAX_QUESTION: &str = "Pick a number: a reply poll with ten options.";

/// Who votes in the example polls: `you` (the viewer, who authors the
/// closed and the edited poll) and four other members.
pub struct PollVoters<'a> {
    pub you: &'a SigningKey,
    pub a: &'a SigningKey,
    pub b: &'a SigningKey,
    pub c: &'a SigningKey,
    pub d: &'a SigningKey,
}

/// The example polls' ids.
pub struct ExamplePolls {
    pub single: MessageId,
    pub multi: MessageId,
    pub closed: MessageId,
    pub edited: MessageId,
    pub ignored_edit: MessageId,
    pub hidden: MessageId,
    pub max_options: MessageId,
    /// The vote backdated into the closed poll, outside its frontier
    pub backdated_vote: MessageId,
    /// Leftovers: closed counting 1,003 votes (most pruned), on a page; a
    /// page by someone else naming a later vote is ignored.
    pub paged: MessageId,
}

/// Every poll state, filed under `under`:
/// - single choice, open, with a changed vote, and a reply poll with ten options in its thread;
/// - multiple choice, open, with your vote and a vote for an option it does
///   not have (ignored);
/// - closed by you, with a vote backdated to before the close but outside
///   its frontier;
/// - edited by you before any vote, then voted on;
/// - an edit by its author after a vote (in its frontier): ignored;
/// - hidden results, which you have not voted on.
pub fn add_example_polls(
    w: &mut ForumWriter<'_>,
    k: &PollVoters<'_>,
    under: &MessageId,
) -> ExamplePolls {
    use crate::components::forum::polls::{PollChange, PollSpec};
    let spec = |title: &str, question: &str, options: &[&str], multi: bool, hide: bool| PollSpec {
        title: title.to_string(),
        question: question.to_string(),
        options: options.iter().map(|o| o.to_string()).collect(),
        multi,
        hide_results: hide,
    };

    let single = add_poll(
        w,
        k.a,
        Some(under),
        spec(
            POLL_SINGLE,
            "One choice. You can change your vote.",
            &["Vim", "Emacs", "VS Code", "Helix"],
            false,
            false,
        ),
    );
    add_vote(w, k.a, &single, &single, &[2]);
    add_vote(w, k.b, &single, &single, &[0]);
    add_vote(w, k.c, &single, &single, &[2]);
    // B changes their vote.
    add_vote(w, k.b, &single, &single, &[3]);
    let numbers: Vec<String> = (1..=crate::components::forum::polls::MAX_POLL_OPTIONS)
        .map(|n| n.to_string())
        .collect();
    let max_options = add_poll(
        w,
        k.b,
        Some(&single),
        PollSpec {
            title: String::new(),
            question: POLL_MAX_QUESTION.to_string(),
            options: numbers,
            multi: false,
            hide_results: false,
        },
    );
    add_vote(w, k.d, &max_options, &max_options, &[9]);

    let multi = add_poll(
        w,
        k.c,
        Some(under),
        spec(
            POLL_MULTI,
            "Choose all that apply.",
            &["Laptop", "Home server", "Raspberry Pi", "Cloud VM"],
            true,
            false,
        ),
    );
    add_vote(w, k.you, &multi, &multi, &[0, 1]);
    add_vote(w, k.a, &multi, &multi, &[1, 2, 3]);
    // An option the poll does not have: ignored.
    add_vote(w, k.d, &multi, &multi, &[7]);

    let closed = add_poll(
        w,
        k.you,
        Some(under),
        spec(
            POLL_CLOSED,
            "Closed: only the votes in the close's frontier count.",
            &["Aurora", "Borealis"],
            false,
            false,
        ),
    );
    // The time of the first vote: the backdated vote claims it too.
    let early_ms = w.next_time_ms();
    let v1 = add_vote(w, k.a, &closed, &closed, &[0]);
    let v2 = add_vote(w, k.b, &closed, &closed, &[1]);
    let v3 = add_vote(w, k.c, &closed, &closed, &[0]);
    add_poll_change(
        w,
        k.you,
        &closed,
        PollChange::Close {
            counted: vec![v1, v2, v3],
            pages: None,
        },
    );
    // Claims a time before the close, but the close did not count it.
    let backdated_vote = add_vote_at(w, k.d, &closed, &[1], early_ms);

    // Leftovers: a close counting more votes than one message holds. Three
    // votes the room holds and 1,000 it has pruned (fixed ids): the close
    // and one page. A page by someone else with the same set is ignored, so
    // the late vote it names does not count.
    let paged = add_poll(
        w,
        k.you,
        Some(under),
        spec(
            POLL_PAGED,
            "Closed with 1,003 votes counted: more than one message holds, so \
             the close names a page.",
            &["FreeTalk", "Plaza"],
            false,
            false,
        ),
    );
    let mut counted = vec![
        add_vote(w, k.a, &paged, &paged, &[0]),
        add_vote(w, k.b, &paged, &paged, &[0]),
        add_vote(w, k.c, &paged, &paged, &[1]),
    ];
    counted.extend((0..1_000).map(|n| MessageId(freenet_scaffold::util::FastHash(8_800_000 + n))));
    const SET: u64 = 0x5EED;
    for change in crate::components::forum::polls::close_changes(counted, SET) {
        add_poll_change(w, k.you, &paged, change);
    }
    let late = add_vote(w, k.d, &paged, &paged, &[1]);
    add_poll_change(
        w,
        k.d,
        &paged,
        PollChange::ClosePage {
            set: SET,
            counted: vec![late],
        },
    );

    let edited = add_poll(
        w,
        k.you,
        Some(under),
        spec(
            POLL_EDITED,
            "Which day?",
            &["Monday", "Tuesday"],
            false,
            false,
        ),
    );
    let edit = add_poll_change(
        w,
        k.you,
        &edited,
        PollChange::Edit {
            poll: spec(
                POLL_EDITED,
                "Which day suits you? (edited before any vote)",
                &["Friday", "Saturday", "Sunday"],
                false,
                false,
            ),
            seen: Vec::new(),
        },
    );
    add_vote(w, k.a, &edited, &edit, &[1]);

    let ignored_edit = add_poll(
        w,
        k.a,
        Some(under),
        spec(
            POLL_IGNORED_EDIT,
            "Which colour for the logo?",
            &["Blue", "Green"],
            false,
            false,
        ),
    );
    let seen = add_vote(w, k.b, &ignored_edit, &ignored_edit, &[0]);
    add_poll_change(
        w,
        k.a,
        &ignored_edit,
        PollChange::Edit {
            poll: spec(
                POLL_IGNORED_EDIT,
                "Ignored: this edit had seen a vote.",
                &["Red", "Orange"],
                false,
                false,
            ),
            seen: vec![seen],
        },
    );

    let hidden = add_poll(
        w,
        k.d,
        Some(under),
        spec(
            POLL_HIDDEN,
            "Results show once you vote.",
            &["Categories", "Polls", "Reports"],
            false,
            true,
        ),
    );
    add_vote(w, k.a, &hidden, &hidden, &[1]);
    add_vote(w, k.b, &hidden, &hidden, &[1]);

    ExamplePolls {
        single,
        multi,
        closed,
        edited,
        ignored_edit,
        hidden,
        max_options,
        backdated_vote,
        paged,
    }
}

/// Leftovers: a thread closed with more replies than one close frontier
/// holds. The room holds `present` replies; the close also counts 1,100
/// replies the room has pruned (fixed ids), so the frontier goes on pages.
/// One more reply, written after the close, stays outside it (hidden).
pub fn add_big_thread(
    w: &mut ForumWriter<'_>,
    author: &SigningKey,
    repliers: [&SigningKey; 2],
    category: &MessageId,
    present: usize,
) -> freetalk_index_core::fixtures::ExampleBigThread {
    let thread = w.add(
        author,
        titled_reply(
            category,
            "Megathread (closed with 1,100+ replies)",
            "Every reply ever posted here counts in its close; most of them \
             have been pruned from the room. A close this big goes on pages \
             in the board index.",
        ),
    );
    let mut replies: std::collections::BTreeSet<MessageId> = (0..present)
        .map(|n| {
            w.add(
                repliers[n % 2],
                titled_reply(&thread, "", &format!("Megathread reply {}", n + 1)),
            )
        })
        .collect();
    replies.extend(
        (0..1_100).map(|n| MessageId(freenet_scaffold::util::FastHash(7_700_000 + n as i64))),
    );
    w.add(
        repliers[0],
        titled_reply(
            &thread,
            "",
            "Written after the close: outside its frontier, so hidden.",
        ),
    );
    freetalk_index_core::fixtures::ExampleBigThread { thread, replies }
}
