//! "Inject sample board" (debug builds only): a local board holding every kind
//! of forum data, owned by you, for trying the forum views without a node.
//!
//! The whole module is `#[cfg(debug_assertions)]` (see `main.rs`), so release
//! builds contain neither the generator nor the button that calls it.
//!
//! The board has a random owner key and must never reach the network, so it is
//! registered with [`crate::local_only`] before it enters `ROOMS`; that module
//! lists the paths that skip it.

use crate::components::app::freenet_api::freenet_synchronizer::SynchronizerStatus;
use crate::forum_fixture::{category, edit_post, now_ms, signed_time, titled_reply, ForumWriter};
use crate::room_data::{RoomData, Rooms};
use ed25519_dalek::SigningKey;
use rand::rngs::OsRng;
use river_core::room_state::ban::{AuthorizedUserBan, UserBan};
use river_core::room_state::content::CategoryEditPayload;
use river_core::room_state::member::{AuthorizedMember, Member, MemberId};
use river_core::room_state::member_info::{AuthorizedMemberInfo, MemberInfo};
use river_core::room_state::message::RoomMessageBody;
use river_core::room_state::privacy::SealedBytes;
use river_core::room_state::ChatRoomParametersV1;

pub const SAMPLE_BOARD_NAME: &str = "Sample board";

/// A post using every construct the composer's toolbar writes
/// (`forum::markdown_toolbar`), plus the headings posts cap.
pub const MARKDOWN_SHOWCASE: &str = "**Bold**, _italic_ and `inline code`, and a \
[link to freenet.org](https://freenet.org).

> A quoted line
> and its second line

- a list item
- another item

### A heading (the largest a post shows)

# A level-one heading, capped

```
fenced code block
```";

/// Inputs that must render inert (`forum::render` tests pin the rules): no
/// script runs, nothing loads from elsewhere, no attribute is injected. The
/// payloads would set `window.__freetalkXss` if they ever ran.
pub const HOSTILE_SAMPLE: &str =
    "Each line below is hostile markdown and must show as harmless text or a plain link.

<script>window.__freetalkXss = 1</script>

<img src=x onerror=\"window.__freetalkXss = 2\">

<iframe src=\"https://evil.invalid/frame\"></iframe>

[a javascript: link](javascript:window.__freetalkXss=3)

[a data: link](data:text/html,<script>window.__freetalkXss=4</script>)

[an attribute breakout](https://a.invalid/\"onmouseover=\"window.__freetalkXss=5)

![a tracking pixel](https://tracker.invalid/pixel.png)

<style>body { background: url(https://tracker.invalid/bg.png) }</style>";

/// What Alice answers Bob's question with (quoted later in the thread).
const ANSWER: &str = "`dx serve --features example-data,no-sync` serves it offline.";
/// Carol's follow-up.
const FOLLOW_UP: &str = "Does that need Tailwind built first?";
/// Bob's answer to it: the reply the "Where to start" post's permalink names.
const FIX: &str = "Yes: `cd ui && npm run build:css` once.";

/// Whether a sample board may be injected now: only while the node is not
/// fully connected, so the injection cannot race a sync sweep that is
/// already running. `Connecting` and `Error` count as disconnected.
pub fn injection_allowed(status: &SynchronizerStatus) -> bool {
    !matches!(status, SynchronizerStatus::Connected)
}

/// Builds the sample board, owned by a fresh key that is also your identity on
/// it. Every record is signed by its author and the state is normalized, so it
/// passes the room contract's `validate_state`.
pub fn build_sample_board() -> RoomData {
    build_sample_board_and_index().0
}

/// The sample board and its board index: `freetalk_index_core`'s example
/// index, signed by the board's own owner and members (Alice the admin, Rita
/// the revoked admin, Bob the moderator, Carol the helper) and naming the
/// room's General and Announcements, plus an Off-topic category only the
/// index holds (as if the room had pruned it), with a post filed under it.
pub fn build_sample_board_and_index() -> (RoomData, freetalk_index_core::fixtures::ExampleIndex) {
    let (room, index, _) = build_sample_board_full();
    (room, index)
}

#[cfg_attr(not(test), allow(dead_code))]
/// [`build_sample_board_and_index`] and the rooms of its restricted
/// categories (phase 5, `crate::category_rooms::example`), as the owner's
/// device holds them.
pub fn build_sample_board_full() -> (
    RoomData,
    freetalk_index_core::fixtures::ExampleIndex,
    Vec<RoomData>,
) {
    let (room, index, rooms, _) = build_sample_board_archived();
    (room, index, rooms)
}

/// Phase 6: [`build_sample_board_full`] and the board's archives
/// (`crate::archive::example`), whose archivist grant and revocation are in
/// the index it returns.
pub fn build_sample_board_archived() -> (
    RoomData,
    freetalk_index_core::fixtures::ExampleIndex,
    Vec<RoomData>,
    std::collections::BTreeMap<
        freetalk_archive_core::archivist::Slot,
        std::sync::Arc<crate::archive::SlotView>,
    >,
) {
    let mut csprng = OsRng;
    let owner_sk = SigningKey::generate(&mut csprng);
    let owner_vk = owner_sk.verifying_key();
    let owner_id = MemberId::from(&owner_vk);

    // The ordinary board-creation path, so RoomData's fields match a board you
    // created yourself.
    let mut scratch = Rooms {
        map: Default::default(),
        current_room_key: None,
        removed_rooms: Default::default(),
        notification_modes: Default::default(),
        migrated_rooms: Vec::new(),
        room_order: Vec::new(),
    };
    scratch.create_new_room_with_name(
        owner_sk.clone(),
        SAMPLE_BOARD_NAME.to_string(),
        "Sample Owner".to_string(),
        false,
    );
    let mut room = scratch
        .map
        .remove(&owner_vk)
        .expect("create_new_room_with_name inserts the board");
    // Nothing should copy this throwaway key into the delegate.
    room.key_migrated_to_delegate = true;

    let state = &mut room.room_state;

    // Configuration: the forum defaults, a description, signed by you.
    let mut config = state.configuration.configuration.clone();
    config.display.description = Some(SealedBytes::public(
        "Sample data injected locally by a debug build. It is never synced.".into(),
    ));
    state.configuration =
        river_core::room_state::configuration::AuthorizedConfigurationV1::new(config, &owner_sk);

    // Members, each with a nickname signed by their own key. The invite chain
    // runs owner -> Alice -> Bob -> Carol; Mallory, invited by Bob, is banned.
    let alice = SigningKey::generate(&mut csprng);
    let bob = SigningKey::generate(&mut csprng);
    let carol = SigningKey::generate(&mut csprng);
    let dave = SigningKey::generate(&mut csprng);
    let mallory = SigningKey::generate(&mut csprng);
    // A former admin: the board index revokes her (frontier revocation).
    let rita = SigningKey::generate(&mut csprng);
    // A trash moderator whose grant the index revokes (phase 2).
    let trent = SigningKey::generate(&mut csprng);
    // Suspended (phase 3): banned in River, with an end date in the index
    // that has not come yet.
    let eve = SigningKey::generate(&mut csprng);
    let id = |sk: &SigningKey| MemberId::from(&sk.verifying_key());

    // Alice is the admin: the owner's member_info names her a deputy.
    state.member_info.member_info.clear();
    state
        .member_info
        .member_info
        .push(AuthorizedMemberInfo::new(
            MemberInfo {
                member_id: owner_id,
                version: 0,
                preferred_nickname: SealedBytes::public("Sample Owner".into()),
                deputies: vec![id(&alice)],
            },
            &owner_sk,
        ));
    for (member, inviter, nickname) in [
        (&alice, &owner_sk, "Alice Admin"),
        (&bob, &alice, "Bob Builder"),
        (&carol, &bob, "Carol Writer"),
        (&dave, &alice, "Dave Newcomer"),
        (&mallory, &bob, "Mallory Spammer"),
        (&rita, &alice, "Rita Revoked"),
        (&trent, &alice, "Trent Trashman"),
        (&eve, &alice, "Eve Suspended"),
    ] {
        state.members.members.push(AuthorizedMember::new(
            Member {
                owner_member_id: owner_id,
                invited_by: id(inviter),
                member_vk: member.verifying_key(),
            },
            inviter,
        ));
        state
            .member_info
            .member_info
            .push(AuthorizedMemberInfo::new_with_member_key(
                MemberInfo {
                    member_id: id(member),
                    version: 0,
                    preferred_nickname: SealedBytes::public(nickname.into()),
                    deputies: Vec::new(),
                },
                member,
            ));
    }

    // Five days back at 37 minutes a message: room for ~190 messages before
    // the newest would claim a future time (and be clamped to "now", which
    // differs between two reads; `board_view_is_order_independent`).
    let start = now_ms() - 5 * 24 * 60 * 60 * 1000;
    let mut w = ForumWriter::new(owner_id, &mut state.recent_messages, start, 37 * 60 * 1000);

    // Categories, nested two deep, with icons and colors.
    let announcements = w.add(
        &owner_sk,
        category(
            "Announcements",
            Some("News about this board"),
            "#f59e0b",
            Some("\u{1F4E2}"),
            None,
        ),
    );
    let general = w.add(
        &owner_sk,
        category(
            "General",
            Some("Anything goes"),
            "#6366f1",
            Some("\u{1F4AC}"),
            None,
        ),
    );
    let help = w.add(
        &alice,
        category(
            "Help",
            Some("Questions and answers"),
            "#10b981",
            Some("\u{1F6DF}"),
            Some(&general),
        ),
    );
    w.add(
        &alice,
        category(
            "Build problems",
            None,
            "#ef4444",
            Some("\u{1F9F1}"),
            Some(&help),
        ),
    );
    // An edited category: the owner renames and recolors General.
    w.add(
        &owner_sk,
        RoomMessageBody::edit_category(
            general.clone(),
            CategoryEditPayload {
                new_name: "General discussion".to_string(),
                new_description: Some("Anything goes, within reason".to_string()),
                new_icon: Some("\u{1F5E8}\u{FE0F}".to_string()),
                new_color: "#8b5cf6".to_string(),
            },
        ),
    );

    // Lists long enough to page (forum::layout): a category of 26 threads,
    // one with 26 replies.
    let long_threads = w.add(
        &owner_sk,
        category(
            "Long threads",
            Some("More threads than fit on one page"),
            "#0ea5e9",
            Some("\u{1F4DA}"),
            None,
        ),
    );
    crate::forum_fixture::add_long_lists(&mut w, &[&alice, &bob, &carol], &long_threads);

    // A post filed under Off-topic, a category only the board index holds
    // (the room pruned it): it shows under Off-topic through the index.
    let pruned = crate::board_index::example::pruned_category_id();
    w.add(
        &rita,
        titled_reply(
            &pruned,
            "An old thread in Off-topic",
            "Off-topic itself is gone from the room; the board index still \
             names it, so this post stays filed under it.",
        ),
    );

    // Dave's first message is his join event.
    w.add(&dave, RoomMessageBody::join_event());

    // Titled posts: in categories (replies to the category) and at the root.
    let welcome = w.add(
        &owner_sk,
        titled_reply(
            &announcements,
            "Welcome to the sample board",
            "Everything here is local sample data. Post, reply, react and \
             edit freely: nothing leaves this tab.",
        ),
    );
    w.add(
        &dave,
        RoomMessageBody::public_post(
            "Hello from Dave".to_string(),
            "Just joined. This is a post outside every category.".to_string(),
        ),
    );
    let question = w.add(
        &bob,
        titled_reply(
            &help,
            "How do I build the UI?",
            "Which command builds the UI without a node?",
        ),
    );
    // An edited post: Bob fixes his title and text.
    w.add(
        &bob,
        edit_post(
            &question,
            "How do I run the UI without a node?",
            "Which command serves the UI without a Freenet node? (edited)",
        ),
    );

    // A threaded reply chain under Bob's question.
    let answer = w.add(&alice, titled_reply(&question, "", ANSWER));
    let follow_up = w.add(&carol, titled_reply(&answer, "", FOLLOW_UP));
    let fix = w.add(&bob, titled_reply(&follow_up, "", FIX));

    // Quotes, permalinks, edit history and markdown (forum::quote,
    // forum::permalink, forum::edit_history, forum::markdown_toolbar).
    {
        use crate::components::forum::permalink::Permalink;
        use crate::components::forum::quote::{quote_markdown, quotes_markdown, Quote};
        let quote =
            |id: &river_core::room_state::message::MessageId, author: &str, text: &str| Quote {
                id: id.clone(),
                author: author.to_string(),
                text: text.to_string(),
                link: Permalink::new(owner_vk, question.clone(), Some(id.clone())),
            };
        // A quoted reply: Dave quotes Alice's answer.
        w.add(
            &dave,
            titled_reply(
                &question,
                "",
                &format!(
                    "{}\nThanks, that worked for me too.",
                    quote_markdown(&quote(&answer, "Alice Admin", ANSWER))
                ),
            ),
        );
        // A multi-quote: Alice quotes Carol and Bob in one reply.
        w.add(
            &alice,
            titled_reply(
                &question,
                "",
                &format!(
                    "{}Summing this thread up for the FAQ.",
                    quotes_markdown(&[
                        quote(&follow_up, "Carol Writer", FOLLOW_UP),
                        quote(&fix, "Bob Builder", FIX),
                    ])
                ),
            ),
        );
        // A reply targeted by a permalink.
        w.add(
            &owner_sk,
            titled_reply(
                &announcements,
                "Where to start",
                &format!(
                    "New here? Read [Bob's answer about Tailwind]({}) first.",
                    Permalink::new(owner_vk, question.clone(), Some(fix.clone())).fragment()
                ),
            ),
        );
        // A post with several edits, one of them retitling it.
        let notes = w.add(
            &carol,
            RoomMessageBody::public_post("Draft notes".into(), "Version one.".into()),
        );
        w.add(
            &carol,
            edit_post(&notes, "", "Version two, with more detail."),
        );
        w.add(
            &carol,
            edit_post(
                &notes,
                "Edited notes",
                "Version three: retitled, **bold** at last.",
            ),
        );
        // Every toolbar construct, and hostile markdown that must render inert.
        w.add(
            &alice,
            titled_reply(&general, "Markdown showcase", MARKDOWN_SHOWCASE),
        );
        w.add(
            &dave,
            titled_reply(&general, "Hostile markdown (renders inert)", HOSTILE_SAMPLE),
        );
    }

    // A deleted message.
    let oops = w.add(
        &carol,
        RoomMessageBody::public_post(
            "Wrong board".to_string(),
            "Sorry, meant to post this elsewhere.".to_string(),
        ),
    );
    w.add(&carol, RoomMessageBody::delete(oops));

    // A reply to your welcome post that @mentions you, and one with a word
    // the search spec looks for (forum::notify, forum::search).
    w.add(
        &carol,
        titled_reply(
            &welcome,
            "",
            &format!(
                "Thanks {}! Is there a zeppelin emoji for the header?",
                river_core::mention::encode_mention(owner_id, "Sample Owner")
            ),
        ),
    );

    // Trent, the trash moderator, says hello (a member without messages
    // would be pruned from the room).
    w.add(
        &trent,
        titled_reply(&welcome, "", "Trent here: I keep the trash tidy."),
    );

    // Reactions.
    w.add(
        &bob,
        RoomMessageBody::reaction(welcome.clone(), "\u{1F44B}".to_string()),
    );
    w.add(
        &carol,
        RoomMessageBody::reaction(welcome, "\u{2764}\u{FE0F}".to_string()),
    );
    w.add(
        &owner_sk,
        RoomMessageBody::reaction(answer, "\u{1F44D}".to_string()),
    );

    // Threads the example moderation acts on (phase 2; the records are
    // added to the board index below).
    let moderation_posts = |w: &mut ForumWriter<'_>, purged| {
        crate::forum_fixture::add_moderation_threads(
            w,
            [&owner_sk, &alice, &carol, &dave],
            &crate::forum_fixture::ModerationCategories {
                announcements: announcements.clone(),
                general: general.clone(),
                sub: Some(help.clone()),
            },
            purged,
        )
    };

    // Mallory spams, and the owner bans her (a moderator purges the post:
    // see the replacement notice in the board index).
    let spam = w.add(
        &mallory,
        RoomMessageBody::public_post(
            "FREE TOKENS".to_string(),
            "Click my link for free tokens!!!".to_string(),
        ),
    );
    let posts = moderation_posts(&mut w, spam.clone());

    // Phase 3. The board index first: reports are sealed to its key epochs.
    let mut index = freetalk_index_core::fixtures::example_index_with(
        freetalk_index_core::fixtures::ExampleKeys {
            owner: owner_sk.clone(),
            admin: alice.clone(),
            revoked_admin: rita.clone(),
            moderator: bob.clone(),
            helper: carol.clone(),
        },
        freetalk_index_core::fixtures::ExampleCategories {
            general: general.clone(),
            announcements: announcements.clone(),
            off_topic: pruned,
        },
    );
    let moderation =
        freetalk_index_core::fixtures::add_example_moderation(&mut index, &trent, &posts);
    let dave_key = freetalk_index_core::Key(dave.verifying_key());
    let epochs = freetalk_index_core::fixtures::add_example_epochs(&mut index, &dave_key);
    let phase3 = add_phase3_room(
        &mut w,
        &index,
        &epochs,
        Phase3Keys {
            owner: &owner_sk,
            alice: &alice,
            bob: &bob,
            carol: &carol,
            dave: &dave,
            rita: &rita,
        },
        &general,
        &question,
        &spam,
        &posts.outside_scope,
    );
    // Phase 4: a poll in every state, in General.
    crate::forum_fixture::add_example_polls(
        &mut w,
        &crate::forum_fixture::PollVoters {
            you: &owner_sk,
            a: &alice,
            b: &bob,
            c: &carol,
            d: &dave,
        },
        &general,
    );
    // Phase 5: two restricted categories, and a post later moved into one.
    let phase5 =
        crate::category_rooms::example::add_main_room_parts(&mut w, &owner_sk, &carol, &general);
    // Leftovers: a thread closed with more replies than one frontier holds.
    let big = crate::forum_fixture::add_big_thread(&mut w, &alice, [&bob, &dave], &general, 12);
    // Phase 7: images in every state (crate::files::example). Carol holds
    // the attach images power, Dave does not; Bob denies a file.
    crate::files::example::add_posts(
        &mut w,
        &crate::files::example::People {
            owner: &owner_sk,
            attacher: &carol,
            plain: &dave,
        },
        // News (Announcements): General chat's first page is full.
        &announcements,
    );
    let banned_at = w.next_time_ms();
    w.finish();
    // A second apart: the room orders bans by time.
    for (n, banned) in [&mallory, &eve].into_iter().enumerate() {
        state.bans.0.push(AuthorizedUserBan::new(
            UserBan {
                owner_member_id: owner_id,
                banned_at: signed_time(banned_at + n as u64 * 1000),
                banned_user: id(banned),
            },
            owner_id,
            &owner_sk,
        ));
    }

    // Canonical form: what cleanup would make of it (the banned members move
    // to the ban evidence), so the room contract's validate_state accepts it.
    let params = ChatRoomParametersV1 { owner: owner_vk };
    room.room_state = room
        .room_state
        .normalized(&params)
        .expect("the sample board normalizes");
    room.room_state.recent_messages.rebuild_actions_state();
    let now_secs = now_ms() / 1000;
    freetalk_index_core::fixtures::add_example_phase3(
        &mut index,
        &trent,
        &freetalk_index_core::fixtures::ExamplePhase3Input {
            moderated: phase3.threads.category.clone(),
            moderated_content: crate::forum_fixture::introductions_content(),
            pending: phase3.threads.pending.clone(),
            approved: phase3.threads.approved.clone(),
            rejected: phase3.threads.rejected.clone(),
            resolved_report: phase3.resolved_report.clone(),
            resolved_link: Some(moderation.notice),
            open_report: phase3.open_report.clone(),
            warned: dave_key,
            suspended_due: freetalk_index_core::Key(mallory.verifying_key()),
            due_until: now_secs.saturating_sub(3 * 86_400),
            suspended_later: freetalk_index_core::Key(eve.verifying_key()),
            later_until: now_secs + 7 * 86_400,
        },
    );
    let (_, category_rooms) = crate::category_rooms::example::sample_rooms(
        &room,
        &mut index,
        &phase5,
        &crate::category_rooms::example::People {
            owner: &owner_sk,
            alice: &alice,
            bob: &bob,
            carol: &carol,
            dave: &dave,
        },
        "Carol Writer",
    );
    let archives = crate::archive::example::sample_archives(
        &room,
        &mut index,
        category_rooms.first().map(|r| (&phase5.staff, r)),
        Some(&phase5.vault),
    );
    // Phase 7: Carol may attach images, Bob retires one.
    freetalk_index_core::fixtures::add_example_files(
        &mut index,
        &freetalk_index_core::Key(carol.verifying_key()),
        freetalk_index_core::RecordId(crate::files::example::denied_file().0),
    );
    // Leftovers, last: a moderator's burst of concurrent records, past its
    // bound (six ignored as over the signer's bound), folded by the owner's
    // next write, a paged close of the big thread.
    freetalk_index_core::fixtures::add_example_leftovers(
        &mut index,
        &big,
        freetalk_index_core::state::MAX_SIGNER_RECORDS + 6,
    );
    (room, index, category_rooms, archives)
}

/// Who writes the sample board's phase 3 room records.
struct Phase3Keys<'a> {
    owner: &'a SigningKey,
    alice: &'a SigningKey,
    bob: &'a SigningKey,
    carol: &'a SigningKey,
    dave: &'a SigningKey,
    rita: &'a SigningKey,
}

/// The sample board's phase 3 room records, by what they show.
struct Phase3Room {
    threads: crate::forum_fixture::ModeratedThreads,
    resolved_report: river_core::room_state::message::MessageId,
    open_report: river_core::room_state::message::MessageId,
}

/// The room side of phase 3: "Introductions" (moderated in the index) with
/// a pending, an approved and a rejected thread; four reports (one sealed
/// to the old epoch, one resolved about a banned member's purged post, one
/// open, one sealed to an epoch the board ignores, so nobody here opens
/// it); and a thread whose author hid a reply, with an ignored hide by
/// someone else.
#[allow(clippy::too_many_arguments)]
fn add_phase3_room(
    w: &mut ForumWriter<'_>,
    index: &freetalk_index_core::fixtures::ExampleIndex,
    epochs: &freetalk_index_core::fixtures::ExampleEpochs,
    k: Phase3Keys<'_>,
    general: &river_core::room_state::message::MessageId,
    question: &river_core::room_state::message::MessageId,
    spam: &river_core::room_state::message::MessageId,
    outside_scope: &river_core::room_state::message::MessageId,
) -> Phase3Room {
    use crate::components::forum::room_records::TopicModAction;
    use crate::forum_fixture::{add_report, add_topic_mod, epoch_of};
    use freetalk_index_core::ReasonCode;
    let threads = crate::forum_fixture::add_moderated_threads(w, k.owner, k.dave, k.carol, k.rita);
    let old = epoch_of(index, epochs.old_epoch);
    let new = epoch_of(index, epochs.new_epoch);
    let stray = epoch_of(index, epochs.unauthorized_epoch);
    add_report(
        w,
        k.dave,
        old,
        question,
        ReasonCode::Duplicate,
        "Sealed to the old key: asked before in Help.",
    );
    let resolved_report = add_report(
        w,
        k.carol,
        new,
        spam,
        ReasonCode::Spam,
        "Token spam from a new member.",
    );
    let open_report = add_report(
        w,
        k.dave,
        new,
        outside_scope,
        ReasonCode::OffTopic,
        "This reads like an advertisement.",
    );
    add_report(
        w,
        k.rita,
        stray,
        question,
        ReasonCode::Other,
        "Sealed to an epoch the board ignores.",
    );
    // A thread whose author hides a reply in it.
    let ama = w.add(
        k.alice,
        titled_reply(
            general,
            "Ask me anything (author-moderated)",
            "I can hide replies in this thread that go off the rails.",
        ),
    );
    let kept = w.add(
        k.bob,
        titled_reply(&ama, "", "How did you start with Freenet?"),
    );
    let rant = w.add(
        k.dave,
        titled_reply(
            &ama,
            "",
            "Off-topic rant about tokens, hidden by the thread's author.",
        ),
    );
    add_topic_mod(w, k.alice, &ama, TopicModAction::OptIn { enabled: true });
    add_topic_mod(w, k.alice, &ama, TopicModAction::Hide { reply: rant });
    // Ignored: Dave is not the thread's author.
    add_topic_mod(w, k.dave, &ama, TopicModAction::Hide { reply: kept });
    Phase3Room {
        threads,
        resolved_report,
        open_report,
    }
}

/// Builds the sample board, registers it local-only, adds it to `ROOMS` and
/// opens it. Does nothing if the node has connected since the button rendered.
pub fn inject_and_open(nav: dioxus::router::Navigator) {
    use crate::components::app::{ROOMS, SYNC_STATUS};
    use crate::components::forum::routes::Route;
    use dioxus::logger::tracing::{info, warn};
    use dioxus::prelude::*;

    crate::util::defer(move || {
        let allowed = SYNC_STATUS
            .try_peek()
            .map(|s| injection_allowed(&s))
            .unwrap_or(false);
        if !allowed {
            warn!("Not injecting the sample board: connected to Freenet");
            return;
        }
        let (room, index, category_rooms, archives) = build_sample_board_archived();
        let owner_vk = room.owner_vk;
        // Phase 6: its archives are local too.
        crate::archive::set_local(owner_vk, archives);
        // Phase 7: its images, held on this device only.
        crate::files::example::register_files();
        seed_local_examples(&room, index.general.clone());
        // Registered before ROOMS sees it, so no sync pass meets it unmarked.
        crate::local_only::mark_local_only(owner_vk);
        // Phase 5: its restricted categories' rooms are local too.
        for r in &category_rooms {
            crate::local_only::mark_local_only(r.owner_vk);
        }
        // Its board index is local too: never synced.
        crate::board_index::set_local(owner_vk, index.state);
        ROOMS.with_mut(|rooms| {
            // Its notification mode is the default, Mentions & replies (the
            // example data's boards are All messages, and one is muted).
            rooms.map.insert(owner_vk, room);
            for r in category_rooms {
                rooms.map.insert(r.owner_vk, r);
            }
        });
        crate::components::forum::local_examples::reload_now();
        let board_id = bs58::encode(owner_vk.as_bytes()).into_string();
        info!("Injected local-only sample board {board_id}");
        nav.push(Route::Board { board_id });
    });
}

/// FreeTalk's browser-local example records for the sample board
/// (`forum::local_examples`): drafts, read marks, a followed category and
/// actions in each feedback state, keyed to its messages.
fn seed_local_examples(room: &RoomData, general: river_core::room_state::message::MessageId) {
    let board = crate::components::forum::board_view(room, None);
    let by_title = |t: &str| board.messages.iter().find(|m| m.title == t).cloned();
    let (Some(welcome), Some(start), Some(hello)) = (
        by_title("Welcome to the sample board"),
        by_title("Where to start"),
        by_title("Hello from Dave"),
    ) else {
        return;
    };
    crate::components::forum::local_examples::seed(
        crate::components::forum::local_examples::ExampleIds {
            board: room.owner_vk,
            category: general,
            thread: welcome.id.clone(),
            // Read up to the welcome post itself: the reply under it is new.
            thread_read_until_ms: welcome.time.timestamp_millis(),
            read_post: hello.id.clone(),
            read_post_ms: hello.time.timestamp_millis(),
            confirmed: start.id.clone(),
            pending: welcome.id,
            search_word: "zeppelin",
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use freenet_scaffold::ComposableState;
    use river_core::room_state::content::DecodedContent;
    use std::collections::HashMap;

    fn decoded(
        state: &river_core::ChatRoomStateV1,
    ) -> Vec<(river_core::room_state::message::MessageId, DecodedContent)> {
        state
            .recent_messages
            .messages
            .iter()
            .filter_map(|m| Some((m.id(), m.message.content.decode_content()?)))
            .collect()
    }

    #[test]
    fn the_sample_board_verifies_and_is_canonical() {
        let room = build_sample_board();
        let params = ChatRoomParametersV1 {
            owner: room.owner_vk,
        };
        let state = &room.room_state;
        state
            .verify(state, &params)
            .expect("every record is properly signed");
        let mut bytes = Vec::new();
        ciborium::ser::into_writer(state, &mut bytes).unwrap();
        state
            .validate_whole_state(&params, &bytes)
            .expect("the room contract's validate_state accepts it");

        // Merged into an empty room by the room's own merge, it arrives whole.
        let mut fresh = river_core::ChatRoomStateV1::default();
        fresh
            .merge_from(&params, state)
            .expect("the room's own merge accepts it");
        let mut merged = Vec::new();
        ciborium::ser::into_writer(&fresh, &mut merged).unwrap();
        assert_eq!(merged, bytes, "a merge into an empty room loses nothing");
    }

    #[test]
    fn the_sample_board_holds_every_kind_of_data() {
        let room = build_sample_board();
        let state = &room.room_state;
        let owner_id = MemberId::from(&room.owner_vk);
        let msgs = &state.recent_messages;
        let content = decoded(state);

        // You own it, so it is fully usable.
        assert_eq!(room.self_verifying_key(), Some(room.owner_vk));
        assert!(room.is_self_owner());
        assert!(room.can_participate().is_ok());

        // Members, an admin, and an invite chain three deep.
        assert!(state.members.members.len() >= 4, "several members");
        let deputies = state.member_info.deputies_of(owner_id);
        assert_eq!(deputies.len(), 1, "one admin");
        let inviter: HashMap<MemberId, MemberId> = state
            .members
            .members
            .iter()
            .map(|m| (m.member.id(), m.member.invited_by))
            .collect();
        let depth = |mut id: MemberId| {
            let mut d = 0;
            while let Some(next) = inviter.get(&id) {
                id = *next;
                d += 1;
            }
            assert_eq!(id, owner_id, "every chain ends at the owner");
            d
        };
        assert!(inviter.keys().map(|id| depth(*id)).max() >= Some(3));
        for m in &state.members.members {
            assert!(
                state
                    .member_info
                    .member_info
                    .iter()
                    .any(|i| i.member_info.member_id == m.member.id()),
                "every member has a nickname"
            );
        }

        // Nested categories with icons and colors, one of them edited.
        let categories: Vec<_> = content
            .iter()
            .filter_map(|(id, c)| c.as_category().map(|c| (id, c)))
            .collect();
        assert!(categories.len() >= 4);
        assert!(categories.iter().all(|(_, c)| c.icon.is_some()));
        let parent_of = |id: &river_core::room_state::message::MessageId| {
            categories
                .iter()
                .find(|(cid, _)| *cid == id)
                .and_then(|(_, c)| c.parent_category_id.clone())
        };
        assert!(
            categories
                .iter()
                .any(|(id, _)| parent_of(id).and_then(|p| parent_of(&p)).is_some()),
            "a category nested two deep"
        );
        assert!(
            categories
                .iter()
                .any(|(id, _)| msgs.edited_category(id, &deputies).is_some()),
            "an edited category"
        );

        // Titled posts at the root and in a category.
        let category_ids: Vec<_> = categories.iter().map(|(id, _)| (*id).clone()).collect();
        assert!(content.iter().any(|(_, c)| matches!(c,
            DecodedContent::Text(t) if !t.title.is_empty())));
        assert!(content.iter().any(|(_, c)| matches!(c,
            DecodedContent::Reply(r) if !r.title.is_empty()
                && category_ids.contains(&r.target_message_id))));

        // A reply chain: a reply to a reply to a reply to a post.
        let reply_target: HashMap<_, _> = content
            .iter()
            .filter_map(|(id, c)| match c {
                DecodedContent::Reply(r) if r.title.is_empty() => {
                    Some((id.clone(), r.target_message_id.clone()))
                }
                _ => None,
            })
            .collect();
        assert!(
            reply_target.values().any(|t| reply_target
                .get(t)
                .is_some_and(|tt| reply_target.contains_key(tt))),
            "a reply chain three deep"
        );

        // An edited post (title and text), a deleted message, reactions.
        assert!(content
            .iter()
            .any(|(id, _)| msgs.is_edited(id)
                && msgs.edited_title(id).is_some_and(|t| !t.is_empty())));
        assert!(content.iter().any(|(id, _)| msgs.is_deleted(id)));
        assert!(content
            .iter()
            .any(|(id, _)| msgs.reactions(id).is_some_and(|r| r.len() >= 2)));

        // Bans that survive normalization (Mallory, and Eve, suspended), and
        // a join event.
        assert_eq!(state.bans.0.len(), 2, "two bans");
        let banned = state.bans.0[0].ban.banned_user;
        assert!(
            !state
                .members
                .members
                .iter()
                .any(|m| m.member.id() == banned),
            "the banned member is no longer a member"
        );
        assert!(content.iter().any(|(_, c)| c.is_event()), "a join event");
    }

    #[test]
    fn the_sample_board_shows_quotes_permalinks_edits_and_markdown() {
        let room = build_sample_board();
        let state = &room.room_state;
        let content = decoded(state);
        let text_of = |c: &DecodedContent| match c {
            DecodedContent::Text(t) => Some(t.text.clone()),
            DecodedContent::Reply(r) => Some(r.text.clone()),
            _ => None,
        };
        let texts: Vec<String> = content.iter().filter_map(|(_, c)| text_of(c)).collect();
        // A quote, and a multi-quote (two blockquotes in one reply).
        assert!(texts
            .iter()
            .any(|t| t.matches("[wrote](#/board/").count() == 1));
        assert!(texts
            .iter()
            .any(|t| t.matches("[wrote](#/board/").count() == 2));
        // A permalink to a reply, and it names one on this board.
        let link = texts
            .iter()
            .find_map(|t| {
                let at = t.find("](#/board/")?;
                let end = t[at..].find(')')? + at;
                crate::components::forum::permalink::Permalink::parse(&t[at + 2..end])
            })
            .expect("a permalink in a post");
        assert_eq!(link.board, room.owner_vk);
        let reply = link.reply.expect("to a reply");
        assert!(content.iter().any(|(id, _)| *id == reply));
        // A post with several edits.
        let history = crate::components::forum::edit_history::revisions(&room);
        assert!(
            history.values().any(|v| v.len() >= 3),
            "a post edited twice"
        );
        assert!(history.values().flatten().all(|r| r.verified()));
        // Markdown: every toolbar construct, and hostile input, all inert.
        assert!(texts.iter().any(|t| t == MARKDOWN_SHOWCASE));
        assert!(texts.iter().any(|t| t == HOSTILE_SAMPLE));
        for t in &texts {
            crate::components::forum::render::tests::assert_inert(t);
        }
        let html = crate::components::forum::render::post_to_html(MARKDOWN_SHOWCASE);
        for tag in [
            "<strong>",
            "<em>",
            "<code>",
            "<a ",
            "<blockquote>",
            "<li>",
            "<h3>",
            "<pre>",
        ] {
            assert!(html.contains(tag), "{tag} missing: {html}");
        }
        let hostile = crate::components::forum::render::post_to_html(HOSTILE_SAMPLE);
        assert!(!hostile.contains("<img") && !hostile.contains("<script"));
        assert!(!hostile.contains("javascript:window"), "{hostile}");
    }

    /// No message claims a future time: its shown time would be "now".
    #[test]
    fn the_sample_board_has_no_future_message() {
        let room = build_sample_board();
        let now = now_ms();
        for m in &room.room_state.recent_messages.messages {
            let t = crate::util::utc_datetime(m.message.time).timestamp_millis() as u64;
            assert!(t <= now, "a message in the future");
        }
    }

    /// Phase 4: a poll in every state, counted as `polls.rs` says.
    #[test]
    fn the_sample_board_shows_a_poll_in_every_state() {
        use crate::forum_fixture as f;
        let (room, ex) = build_sample_board_and_index();
        let ix = crate::board_index::BoardIndex::new(
            room.owner_vk,
            ex.state.clone(),
            crate::board_index::Source::Local,
        );
        use dioxus::prelude::*;
        let dom = VirtualDom::new(|| rsx! {});
        let b = dom.in_scope(ScopeId::ROOT, || {
            crate::components::forum::board_view(&room, Some(&ix))
        });
        let poll = |title: &str| {
            let m = b
                .messages
                .iter()
                .find(|m| m.title == title || m.text == title)
                .unwrap_or_else(|| panic!("{title} is on the board"));
            (m.clone(), b.polls[&m.id].clone())
        };
        // Single choice: B's newer vote supersedes their first.
        let (m, p) = poll(f::POLL_SINGLE);
        assert_eq!((p.counts.clone(), p.total_voters), (vec![0, 0, 2, 1], 3));
        assert!(b.posts_in(Some(&ex.general)).iter().any(|t| t.id == m.id));
        // The ten-option poll is a reply in its thread.
        let (reply, p10) = poll(f::POLL_MAX_QUESTION);
        assert_eq!(reply.parent, Some(m.id.clone()));
        assert_eq!(
            p10.spec.options.len(),
            crate::components::forum::polls::MAX_POLL_OPTIONS
        );
        assert_eq!(p10.counts[9], 1);
        // Multiple choice, with your vote, and one ignored vote.
        let (_, p) = poll(f::POLL_MULTI);
        assert_eq!(p.counts, vec![1, 2, 1, 1]);
        assert_eq!((p.mine.clone(), p.ignored_votes), (Some(vec![0, 1]), 1));
        // Closed: the backdated vote is outside the frontier.
        let (_, p) = poll(f::POLL_CLOSED);
        assert!(p.closed && !p.editable());
        assert_eq!((p.counts.clone(), p.late), (vec![2, 1], 1));
        // Edited before any vote; the vote on the new version counts.
        let (m, p) = poll(f::POLL_EDITED);
        assert!(p.edited && m.edited);
        assert_eq!(p.spec.options, ["Friday", "Saturday", "Sunday"]);
        assert_eq!(p.counts, vec![0, 1, 0]);
        // An edit after a vote it had seen: ignored.
        let (_, p) = poll(f::POLL_IGNORED_EDIT);
        assert!(!p.edited);
        assert_eq!(
            (p.ignored_edits, p.spec.options.clone()),
            (1, vec!["Blue".to_string(), "Green".to_string()])
        );
        // Hidden until you vote: you have not.
        let (_, p) = poll(f::POLL_HIDDEN);
        assert!(p.spec.hide_results && !p.results_visible(b.self_id));
        assert_eq!(p.total_voters, 2);
        // Leftovers: closed on a page; the late vote (named only by
        // someone else's page) does not count.
        let (_, p) = poll(f::POLL_PAGED);
        assert!(p.closed);
        assert_eq!((p.counts.clone(), p.late), (vec![2, 1], 1));
        // River's views skip every poll record.
        let records = crate::components::forum::room_records::collect(&room);
        assert!(records.votes.len() >= 15 && records.poll_changes.len() == 6);
    }

    #[test]
    fn injection_is_refused_only_while_connected() {
        assert!(injection_allowed(&SynchronizerStatus::Disconnected));
        assert!(injection_allowed(&SynchronizerStatus::Connecting));
        assert!(!injection_allowed(&SynchronizerStatus::Connected));
    }
}
