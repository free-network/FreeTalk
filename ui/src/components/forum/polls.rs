//! FreeTalk's polls (phase 4): three room content types, read by the forum
//! only (River's views skip them, `room_records::is_freetalk_record`).
//!
//! - **Poll** ([`CONTENT_TYPE_POLL`]): a thread or a reply carrying a
//!   question and 2 to [`MAX_POLL_OPTIONS`] options, single or multiple
//!   choice, optionally "hide results until you vote". It is filed under
//!   its `parent` as a post or reply is, so it shows wherever one would.
//! - **Vote** ([`CONTENT_TYPE_VOTE`]): names the poll, the version it was
//!   cast on, and the chosen options (none: the vote is withdrawn).
//! - **Poll change** ([`CONTENT_TYPE_POLL_CHANGE`]): the poll author's edit
//!   (carrying the votes its author had seen) or close (carrying the votes
//!   that count, its *frontier*).
//!
//! What counts is a pure function of the records the room holds
//! ([`tally`]), so every reader shows the same result:
//!
//! - Only the poll's author edits or closes it. One signer's own records are
//!   ordered by their claimed time, then id: it affects nobody but that
//!   signer.
//! - A member's newest vote (claimed time, then id) on the poll's current
//!   version supersedes their older ones. A vote naming an option the
//!   version does not have, or several options on a single-choice poll, is
//!   ignored (it supersedes nothing).
//! - The earliest close wins. Only votes in its frontier count, so a vote
//!   backdated to before the close cannot enter a closed poll. Edits after
//!   the close are ignored.
//! - An edit is valid only when every vote in its frontier is a vote the
//!   room holds and that did not count on the version it replaces: an author
//!   who had seen a counted vote cannot edit, and a frontier naming a vote
//!   that was pruned cannot be checked, so it does not pass either. Votes
//!   cast on an earlier version do not count on the edited one (their
//!   voters vote again).
//! - Votes by non-members and banned members never reach this: River's
//!   contract refuses a non-member's message and removes a banned member's.
//! - River prunes old messages. A pruned vote simply stops counting (the
//!   result is counted from what remains); a pruned poll takes its votes'
//!   meaning with it. There is no exemption for polls.
//!
//! "Hide results until you vote" is a courtesy of the UI only: votes are
//! readable in the room by anyone who can read the board.

use std::collections::{BTreeMap, BTreeSet};

use river_core::room_state::member::MemberId;
use river_core::room_state::message::MessageId;

use super::room_records::RoomRecord;

// The poll records and their wire format live in `freetalk-client`, shared
// with riverctl's archivist.
pub use freetalk_client::records::{
    close_changes, decode_poll, ClosePages, PollChange, PollChangeContentV1, PollContentV1,
    PollSpec, VoteContentV1, CONTENT_TYPE_POLL, CONTENT_TYPE_POLL_CHANGE, CONTENT_TYPE_VOTE,
    MAX_CLOSE_PAGE_VOTES, MAX_FRONTIER, MAX_OPTION_BYTES, MAX_POLL_OPTIONS, MIN_POLL_OPTIONS,
};

/// A poll as the board shows it now.
#[derive(Clone, PartialEq, Debug)]
pub struct PollState {
    pub author: MemberId,
    pub parent: Option<MessageId>,
    /// The version in effect (after the valid edits)
    pub spec: PollSpec,
    /// Its id: what a vote names now
    pub version: MessageId,
    /// A valid edit made the version
    pub edited: bool,
    /// The author's edits that did not take effect
    pub ignored_edits: usize,
    pub closed: bool,
    /// Counted votes per option
    pub counts: Vec<usize>,
    /// Who chose each option
    pub voters: Vec<Vec<MemberId>>,
    /// Members whose vote counts
    pub total_voters: usize,
    /// Your counted choices (`None`: no counted vote)
    pub mine: Option<Vec<u32>>,
    /// Your newest vote was cast on an earlier version
    pub mine_stale: bool,
    /// Members whose newest vote names an earlier version
    pub stale: usize,
    /// Votes left out of the close's frontier
    pub late: usize,
    /// Votes the version does not accept (an option it does not have, ...)
    pub ignored_votes: usize,
    /// Every vote the room holds for the poll: an edit's or close's frontier
    pub vote_ids: Vec<MessageId>,
}

impl PollState {
    /// Whether to show the counts to you: always once closed, to the poll's
    /// author, and to anyone who voted; otherwise only if the poll does not
    /// ask to hide them.
    pub fn results_visible(&self, self_id: Option<MemberId>) -> bool {
        !self.spec.hide_results
            || self.closed
            || self.mine.is_some()
            || self_id == Some(self.author)
    }

    /// Whether its author may still edit it: open, and no vote counts.
    pub fn editable(&self) -> bool {
        !self.closed && self.total_voters == 0
    }
}

type Stamp = (i64, i64);

fn stamp<T>(r: &RoomRecord<T>) -> Stamp {
    (r.time_ms, r.id.0 .0)
}

/// Counts a poll: `id`/`author`/`original` from the poll message, `votes`
/// and `changes` the room's records (any poll's; only this one's are read),
/// `self_id` for "your vote". See the module docs for the rules.
#[allow(clippy::too_many_arguments)]
pub fn tally(
    id: &MessageId,
    author: MemberId,
    parent: Option<MessageId>,
    original: &PollSpec,
    votes: &[RoomRecord<VoteContentV1>],
    changes: &[RoomRecord<PollChangeContentV1>],
    self_id: Option<MemberId>,
    max_title: usize,
) -> PollState {
    let votes: Vec<&RoomRecord<VoteContentV1>> =
        votes.iter().filter(|v| &v.content.poll == id).collect();
    let mut own: Vec<&RoomRecord<PollChangeContentV1>> = changes
        .iter()
        .filter(|c| &c.content.poll == id && c.author == author)
        .collect();
    own.sort_by_key(|c| stamp(c));

    // The earliest close with a frontier within bounds. A paged close
    // (leftovers) also counts the votes on the author's pages of its set
    // that the room holds, the lowest ids first, at most `count` of them;
    // a pruned page's votes stop counting, as a pruned vote does.
    let close = own.iter().find_map(|c| match &c.content.change {
        PollChange::Close { counted, pages } if counted.len() <= MAX_FRONTIER => {
            let mut frontier: BTreeSet<MessageId> = counted.iter().cloned().collect();
            if let Some(p) = pages {
                let mut held: Vec<&&RoomRecord<PollChangeContentV1>> = own
                    .iter()
                    .filter(|r| {
                        matches!(&r.content.change, PollChange::ClosePage { set, counted }
                            if *set == p.set && counted.len() <= MAX_CLOSE_PAGE_VOTES)
                    })
                    .collect();
                held.sort_by_key(|r| r.id.0 .0);
                for r in held.into_iter().take(p.count as usize) {
                    if let PollChange::ClosePage { counted, .. } = &r.content.change {
                        frontier.extend(counted.iter().cloned());
                    }
                }
                if frontier.len() > MAX_FRONTIER {
                    return None;
                }
            }
            Some((stamp(c), frontier))
        }
        _ => None,
    });
    let eligible: Vec<&RoomRecord<VoteContentV1>> = votes
        .iter()
        .copied()
        .filter(|v| close.as_ref().is_none_or(|(_, f)| f.contains(&v.id)))
        .collect();
    let late = votes.len() - eligible.len();

    // Votes that count on a version, ignoring supersession: any valid,
    // non-empty vote naming it.
    let counted_on = |version: &MessageId, spec: &PollSpec| -> BTreeSet<MessageId> {
        eligible
            .iter()
            .filter(|v| &v.content.version == version)
            .filter(|v| !v.content.choices.is_empty() && spec.accepts(&v.content.choices))
            .map(|v| v.id.clone())
            .collect()
    };
    let held: BTreeSet<&MessageId> = votes.iter().map(|v| &v.id).collect();

    let (mut version, mut spec, mut edited, mut ignored_edits) =
        (id.clone(), original.clone(), false, 0usize);
    for c in &own {
        let PollChange::Edit { poll, seen } = &c.content.change else {
            continue;
        };
        let after_close = close.as_ref().is_some_and(|(at, _)| stamp(c) > *at);
        let counted = counted_on(&version, &spec);
        let frontier_ok = seen.len() <= MAX_FRONTIER
            && seen
                .iter()
                .all(|s| held.contains(s) && !counted.contains(s));
        if after_close || !frontier_ok || poll.check(max_title).is_err() {
            ignored_edits += 1;
            continue;
        }
        version = c.id.clone();
        spec = poll.clone();
        edited = true;
    }

    // Each member's newest valid vote on the current version, and each
    // member's newest vote of any version (to tell who voted on an older one).
    let mut current: BTreeMap<MemberId, (Stamp, &VoteContentV1)> = BTreeMap::new();
    let mut newest_any: BTreeMap<MemberId, (Stamp, bool)> = BTreeMap::new();
    let mut ignored_votes = 0;
    for v in &eligible {
        let s = stamp(v);
        let on_current = v.content.version == version;
        if on_current && !spec.accepts(&v.content.choices) {
            ignored_votes += 1;
            continue;
        }
        if newest_any.get(&v.author).is_none_or(|(o, _)| *o < s) {
            newest_any.insert(v.author, (s, on_current));
        }
        if on_current && current.get(&v.author).is_none_or(|(o, _)| *o < s) {
            current.insert(v.author, (s, &v.content));
        }
    }
    let mut counts = vec![0; spec.options.len()];
    let mut voters = vec![Vec::new(); spec.options.len()];
    let mut total_voters = 0;
    let mut mine = None;
    for (who, (_, vote)) in &current {
        if vote.choices.is_empty() {
            continue;
        }
        total_voters += 1;
        for c in &vote.choices {
            counts[*c as usize] += 1;
            voters[*c as usize].push(*who);
        }
        if Some(*who) == self_id {
            let mut c = vote.choices.clone();
            c.sort_unstable();
            mine = Some(c);
        }
    }
    let stale_of = |who: &MemberId| {
        newest_any.get(who).is_some_and(|(_, on)| !on) && !current.contains_key(who)
    };
    let stale = newest_any.keys().filter(|w| stale_of(w)).count();
    let mine_stale = self_id.is_some_and(|s| stale_of(&s));
    let mut vote_ids: Vec<MessageId> = votes.iter().map(|v| v.id.clone()).collect();
    vote_ids.sort_by_key(|v| v.0 .0);
    PollState {
        author,
        parent,
        spec,
        version,
        edited,
        ignored_edits,
        closed: close.is_some(),
        counts,
        voters,
        total_voters,
        mine,
        mine_stale,
        stale,
        late,
        ignored_votes,
        vote_ids,
    }
}

/// The board's polls by message id: every poll message the room shows
/// (deleted ones excluded) whose spec is valid, counted.
pub fn board_polls(
    room: &crate::room_data::RoomData,
    records: &super::room_records::RoomRecords,
    self_id: Option<MemberId>,
    max_title: usize,
) -> BTreeMap<MessageId, PollState> {
    room.room_state
        .recent_messages
        .display_messages()
        .filter_map(|msg| {
            let content = decode_poll(&msg.message.content, &room.secrets)?;
            content.poll.check(max_title).ok()?;
            let id = msg.id();
            let state = tally(
                &id,
                msg.message.author,
                content.parent,
                &content.poll,
                &records.votes,
                &records.poll_changes,
                self_id,
                max_title,
            );
            Some((id, state))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use freenet_scaffold::util::FastHash;
    use freetalk_client::records::SpecError;

    fn m(n: i64) -> MessageId {
        MessageId(FastHash(n))
    }

    fn who(n: i64) -> MemberId {
        MemberId(FastHash(n))
    }

    fn hex(b: &[u8]) -> String {
        b.iter().map(|x| format!("{x:02x}")).collect()
    }

    fn spec(options: &[&str], multi: bool) -> PollSpec {
        PollSpec {
            title: "Lunch".into(),
            question: "Where?".into(),
            options: options.iter().map(|s| s.to_string()).collect(),
            multi,
            hide_results: false,
        }
    }

    fn vote(id: i64, by: i64, t: i64, version: i64, choices: &[u32]) -> RoomRecord<VoteContentV1> {
        RoomRecord {
            id: m(id),
            author: who(by),
            time_ms: t,
            content: VoteContentV1 {
                poll: m(100),
                version: m(version),
                choices: choices.to_vec(),
            },
        }
    }

    fn change(id: i64, by: i64, t: i64, change: PollChange) -> RoomRecord<PollChangeContentV1> {
        RoomRecord {
            id: m(id),
            author: who(by),
            time_ms: t,
            content: PollChangeContentV1 {
                poll: m(100),
                change,
            },
        }
    }

    fn count(
        original: &PollSpec,
        votes: &[RoomRecord<VoteContentV1>],
        changes: &[RoomRecord<PollChangeContentV1>],
    ) -> PollState {
        tally(
            &m(100),
            who(1),
            None,
            original,
            votes,
            changes,
            Some(who(2)),
            100,
        )
    }

    /// The wire format of the poll records is pinned: the room keeps them
    /// signed as they are.
    #[test]
    fn poll_encodings_are_pinned() {
        let poll = PollContentV1 {
            parent: Some(m(7)),
            poll: PollSpec {
                title: "T".into(),
                question: "Q".into(),
                options: vec!["a".into(), "b".into()],
                multi: true,
                hide_results: false,
            },
        };
        assert_eq!(
            hex(&poll.encode()),
            "a266706172656e740764706f6c6ca5657469746c656154687175657374696f6e6151\
             676f7074696f6e738261616162656d756c7469f56c686964655f726573756c7473f4"
        );
        let vote = VoteContentV1 {
            poll: m(1),
            version: m(2),
            choices: vec![0, 3],
        };
        assert_eq!(
            hex(&vote.encode()),
            "a364706f6c6c016776657273696f6e026763686f69636573820003"
        );
        let close = PollChangeContentV1 {
            poll: m(1),
            change: PollChange::Close {
                counted: vec![m(5)],
                pages: Default::default(),
            },
        };
        assert_eq!(
            hex(&close.encode()),
            "a264706f6c6c01666368616e6765a165436c6f7365a167636f756e7465648105"
        );
        // Leftovers: a paged close and a page.
        let paged = PollChangeContentV1 {
            poll: m(1),
            change: PollChange::Close {
                counted: vec![m(5)],
                pages: Some(ClosePages { set: 7, count: 1 }),
            },
        };
        assert_eq!(
            hex(&paged.encode()),
            "a264706f6c6c01666368616e6765a165436c6f7365a267636f756e7465648105657061676573a2637365740765636f756e7401"
        );
        let page = PollChangeContentV1 {
            poll: m(1),
            change: PollChange::ClosePage {
                set: 7,
                counted: vec![m(6)],
            },
        };
        assert_eq!(
            hex(&page.encode()),
            "a264706f6c6c01666368616e6765a169436c6f736550616765a2637365740767636f756e7465648106"
        );
        for c in [paged, page] {
            let back: PollChangeContentV1 =
                ciborium::de::from_reader(c.encode().as_slice()).unwrap();
            assert_eq!(back, c);
        }
        let edit = PollChangeContentV1 {
            poll: m(1),
            change: PollChange::Edit {
                poll: spec(&["x", "y"], false),
                seen: Vec::new(),
            },
        };
        let back: PollChangeContentV1 =
            ciborium::de::from_reader(edit.encode().as_slice()).unwrap();
        assert_eq!(back, edit);
        let back: PollContentV1 = ciborium::de::from_reader(poll.encode().as_slice()).unwrap();
        assert_eq!(back, poll);
    }

    #[test]
    fn specs_hold_to_the_rules() {
        assert_eq!(spec(&["a", "b"], false).check(100), Ok(()));
        assert_eq!(
            spec(&["a"], false).check(100),
            Err(SpecError::TooFewOptions)
        );
        let eleven: Vec<String> = (0..11).map(|i| i.to_string()).collect();
        let refs: Vec<&str> = eleven.iter().map(String::as_str).collect();
        assert_eq!(
            spec(&refs, false).check(100),
            Err(SpecError::TooManyOptions)
        );
        assert_eq!(spec(&refs[..10], false).check(100), Ok(()));
        assert_eq!(
            spec(&["a", " "], false).check(100),
            Err(SpecError::EmptyOption)
        );
        assert_eq!(
            spec(&["a", "a "], false).check(100),
            Err(SpecError::DuplicateOption)
        );
        let long = "x".repeat(MAX_OPTION_BYTES + 1);
        assert_eq!(
            spec(&["a", &long], false).check(100),
            Err(SpecError::LongOption)
        );
        assert_eq!(spec(&["a", "b"], false).check(3), Err(SpecError::Title));
        let mut q = spec(&["a", "b"], false);
        q.question = "  ".into();
        assert_eq!(q.check(100), Err(SpecError::Question));
        let single = spec(&["a", "b", "c"], false);
        assert!(single.accepts(&[2]) && single.accepts(&[]));
        assert!(!single.accepts(&[0, 1]) && !single.accepts(&[3]));
        let multi = spec(&["a", "b", "c"], true);
        assert!(multi.accepts(&[0, 2]) && !multi.accepts(&[1, 1]));
    }

    #[test]
    fn a_newer_vote_supersedes_and_bad_ones_are_ignored() {
        let s = spec(&["a", "b", "c"], false);
        let votes = vec![
            vote(1, 2, 10, 100, &[0]),
            vote(2, 2, 20, 100, &[1]), // you change your vote
            vote(3, 3, 10, 100, &[2]),
            vote(4, 3, 30, 100, &[9]),    // no such option: ignored
            vote(5, 4, 10, 100, &[0, 1]), // two on a single-choice poll
            vote(6, 5, 10, 100, &[0]),
            vote(7, 5, 10, 100, &[]), // same time, higher id: withdrawn
        ];
        let p = count(&s, &votes, &[]);
        assert_eq!(p.counts, vec![0, 1, 1]);
        assert_eq!(p.total_voters, 2);
        assert_eq!(p.mine, Some(vec![1]));
        assert_eq!(p.ignored_votes, 2);
        let mut rev = votes.clone();
        rev.reverse();
        assert_eq!(
            count(&s, &rev, &[]),
            p,
            "the order of records does not matter"
        );
        let multi = count(&spec(&["a", "b", "c"], true), &votes, &[]);
        assert_eq!(multi.counts, vec![1, 2, 1], "member 4's two choices count");
    }

    #[test]
    fn a_paged_close_counts_its_authors_pages_of_its_set() {
        let s = spec(&["a", "b"], false);
        let votes = vec![
            vote(1, 2, 10, 100, &[0]),
            vote(2, 3, 20, 100, &[1]),
            vote(3, 4, 30, 100, &[1]),
            vote(4, 5, 40, 100, &[0]),
        ];
        let page = |id, by, set, counted: &[i64]| {
            change(
                id,
                by,
                5,
                PollChange::ClosePage {
                    set,
                    counted: counted.iter().map(|c| m(*c)).collect(),
                },
            )
        };
        let close = change(
            10,
            1,
            50,
            PollChange::Close {
                counted: vec![m(1)],
                pages: Some(ClosePages { set: 7, count: 1 }),
            },
        );
        // The author's page of set 7 counts; another set's, and someone
        // else's page of set 7, do not.
        let changes = [
            close.clone(),
            page(11, 1, 7, &[2]),
            page(12, 1, 8, &[3]),
            page(13, 9, 7, &[4]),
        ];
        let p = count(&s, &votes, &changes);
        assert!(p.closed);
        assert_eq!((p.counts.clone(), p.late), (vec![1, 1], 2));
        // More pages than the close names: the lowest ids, `count` of them.
        let p = count(
            &s,
            &votes,
            &[close.clone(), page(15, 1, 7, &[3]), page(14, 1, 7, &[2])],
        );
        assert_eq!(p.counts, vec![1, 1], "page 14 (vote 2) counts, 15 does not");
        // A pruned page: its votes stop counting; the close still closes.
        let p = count(&s, &votes, std::slice::from_ref(&close));
        assert!(p.closed);
        assert_eq!(p.counts, vec![1, 0]);
    }

    #[test]
    fn close_changes_page_a_frontier_past_one_message() {
        let small: Vec<MessageId> = (0..10).map(m).collect();
        assert_eq!(close_changes(small.clone(), 1).len(), 1);
        let big: Vec<MessageId> = (0..(2 * MAX_CLOSE_PAGE_VOTES + 1) as i64).map(m).collect();
        let changes = close_changes(big.clone(), 3);
        assert_eq!(changes.len(), 3);
        let Some(PollChange::Close {
            counted,
            pages: Some(ClosePages { set: 3, count: 2 }),
        }) = changes.last()
        else {
            panic!("the close is last and names two pages");
        };
        assert_eq!(counted.len(), MAX_CLOSE_PAGE_VOTES);
        // Every message fits River's forum message size.
        for c in &changes {
            let bytes = PollChangeContentV1 {
                poll: m(i64::MIN),
                change: c.clone(),
            }
            .encode();
            assert!(bytes.len() < 10_000, "{} bytes", bytes.len());
        }
        // The close and its pages count every vote.
        let records: Vec<RoomRecord<PollChangeContentV1>> = changes
            .into_iter()
            .enumerate()
            .map(|(i, c)| change(1_000_000 + i as i64, 1, 50, c))
            .collect();
        let votes: Vec<RoomRecord<VoteContentV1>> = big
            .iter()
            .enumerate()
            .map(|(i, id)| vote(id.0 .0, 1_000 + i as i64, 10, 100, &[0]))
            .collect();
        let p = count(&spec(&["a", "b"], false), &votes, &records);
        assert_eq!((p.counts[0], p.late), (big.len(), 0));
    }

    #[test]
    fn a_close_counts_its_frontier_only() {
        let s = spec(&["a", "b"], false);
        let votes = vec![
            vote(1, 2, 10, 100, &[0]),
            vote(2, 3, 20, 100, &[1]),
            // Backdated to before the close, but not in its frontier.
            vote(3, 4, 5, 100, &[1]),
            vote(4, 2, 50, 100, &[1]),
        ];
        let close = |id, t, counted: &[i64]| {
            change(
                id,
                1,
                t,
                PollChange::Close {
                    counted: counted.iter().map(|c| m(*c)).collect(),
                    pages: Default::default(),
                },
            )
        };
        let p = count(&s, &votes, &[close(10, 30, &[1, 2])]);
        assert!(p.closed);
        assert_eq!(p.counts, vec![1, 1]);
        assert_eq!(p.late, 2);
        // The earliest close wins; a close by someone else is ignored.
        let p2 = count(
            &s,
            &votes,
            &[close(11, 40, &[1, 2, 3, 4]), close(10, 30, &[1, 2]), {
                let mut c = close(12, 1, &[]);
                c.author = who(9);
                c
            }],
        );
        assert_eq!(p2, p);
    }

    #[test]
    fn edits_count_only_before_the_first_vote() {
        let s = spec(&["a", "b"], false);
        let edit = |id, by, t, options: &[&str], seen: &[i64]| {
            change(
                id,
                by,
                t,
                PollChange::Edit {
                    poll: spec(options, false),
                    seen: seen.iter().map(|x| m(*x)).collect(),
                },
            )
        };
        // Before any vote: valid.
        let p = count(&s, &[], &[edit(10, 1, 5, &["a", "b", "c"], &[])]);
        assert!(p.edited && p.editable());
        assert_eq!((p.spec.options.len(), p.version.clone()), (3, m(10)));
        // An edit by someone else is no edit at all.
        let p = count(&s, &[], &[edit(10, 7, 5, &["x", "y"], &[])]);
        assert!(!p.edited);
        assert_eq!(p.ignored_edits, 0);
        // Its author had seen a counted vote: ignored.
        let votes = vec![vote(1, 2, 3, 100, &[1])];
        let p = count(&s, &votes, &[edit(10, 1, 5, &["x", "y"], &[1])]);
        assert!(!p.edited);
        assert_eq!((p.ignored_edits, p.counts.clone()), (1, vec![0, 1]));
        // A frontier naming a vote the room does not hold (pruned): ignored.
        let p = count(&s, &[], &[edit(10, 1, 5, &["x", "y"], &[42])]);
        assert_eq!(p.ignored_edits, 1);
        // An edit that had not seen a vote takes effect; the vote, cast on
        // the earlier version, no longer counts and its voter is stale.
        let p = count(&s, &votes, &[edit(10, 1, 5, &["x", "y"], &[])]);
        assert!(p.edited);
        assert_eq!((p.total_voters, p.stale, p.mine_stale), (0, 1, true));
        // An uncounted vote (withdrawn) in the frontier does not block.
        let w = vec![vote(1, 2, 3, 100, &[])];
        assert!(count(&s, &w, &[edit(10, 1, 5, &["x", "y"], &[1])]).edited);
        // An invalid spec is ignored.
        assert_eq!(
            count(&s, &[], &[edit(10, 1, 5, &["x"], &[])]).ignored_edits,
            1
        );
        // After the close: ignored.
        let closed = vec![
            change(
                9,
                1,
                4,
                PollChange::Close {
                    counted: vec![],
                    pages: Default::default(),
                },
            ),
            edit(10, 1, 5, &["x", "y"], &[]),
        ];
        assert_eq!(count(&s, &[], &closed).ignored_edits, 1);
    }

    #[test]
    fn results_hide_until_you_vote_unless_closed_or_yours() {
        let mut s = spec(&["a", "b"], false);
        s.hide_results = true;
        let p = count(&s, &[vote(1, 3, 1, 100, &[0])], &[]);
        assert!(!p.results_visible(Some(who(2))));
        assert!(p.results_visible(Some(who(1))), "the author sees them");
        let p = count(&s, &[vote(1, 2, 1, 100, &[0])], &[]);
        assert!(p.results_visible(Some(who(2))));
        let p = count(
            &s,
            &[],
            &[change(
                9,
                1,
                4,
                PollChange::Close {
                    counted: vec![],
                    pages: Default::default(),
                },
            )],
        );
        assert!(p.results_visible(None));
    }
}
