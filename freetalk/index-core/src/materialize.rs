//! The authority view of a board: a pure function of the held record set.
//!
//! # Authority at a record's position
//!
//! A record's signer is judged by the records in its causal past (memvault
//! §6). The owner (`board_owner`) always has every power. An **entry** (an
//! owner's `AdminAdd`, a group's owner or member entry, a `Grant`) stands for
//! a record `x` when it is in `x`'s causal past and no **counting** removal
//! ends it: a removal ends the entry for `x` when the entry is in the
//! removal's causal past and `x` is not at or below the removal's frontier.
//!
//! Which removals count is where the two kinds of record differ:
//!
//! - an ordinary record: every effective removal held, wherever it sits, so
//!   a record placed beside or before a revocation (backdating) does not
//!   escape it;
//! - a removal (`AdminRemove`, `GroupRemove`, `GrantRevoke`): only the
//!   removals in its own causal past. So two admins revoking each other
//!   concurrently are both effective, and both end.
//!
//! Records on one subject (a category) supersede those in their causal past;
//! of the concurrent ones left, the highest id wins.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

use ed25519_dalek::VerifyingKey;
use river_core::room_state::content::CategoryContentV1;
use river_core::room_state::message::MessageId;

use crate::dag::{Bits, Dag};
use crate::record::{
    CategoryLayout, EpochScope, GroupRole, IndexBody, Key, MemberAction, ModReason, Power,
    Principal, RecordId, ReportAction,
};
use crate::state::IndexState;

/// Why a held record has no effect.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Reason {
    /// The signer never held the authority this record needs at its position.
    NotAuthorized,
    /// The signer lacks this power for the record's category.
    MissingPower(Power),
    /// The signer held the authority, but a revocation's frontier ends it
    /// for this record.
    Revoked,
    /// The group or grant it names is not a valid record in its causal past.
    UnknownTarget,
    /// A frontier entry outside the record's causal past, or a page that is
    /// not a parent `FrontierPage` by the same signer.
    BadFrontier,
    /// Phase 3: a key epoch wrapped to a key that is not a member of its
    /// scope at its position, or chained to something that is not an
    /// earlier epoch of the same scope, or numbered wrongly.
    BadEpoch,
    /// Leftovers: the signer (not the owner) already has
    /// `MAX_SIGNER_RECORDS` records before this one in the index's
    /// topological order (depth, then id), so this one is not applied. A
    /// key that writes many concurrent records gains nothing past that.
    SignerCap,
}

#[derive(Clone, PartialEq, Debug, Default)]
pub struct GroupView {
    pub name: String,
    pub owners: BTreeSet<Principal>,
    pub members: BTreeSet<Principal>,
}

#[derive(Clone, PartialEq, Debug)]
pub struct GrantView {
    pub principal: Principal,
    pub powers: BTreeSet<Power>,
    pub categories: BTreeSet<MessageId>,
}

#[derive(Clone, PartialEq, Debug)]
pub struct CategoryView {
    /// The winning record.
    pub record: RecordId,
    /// `None`: retired.
    pub content: Option<CategoryContentV1>,
    /// The winning record's layout (phase 1c): group, order, or a group
    /// heading itself.
    pub layout: Option<CategoryLayout>,
}

/// A key epoch that took effect (phase 3).
#[derive(Clone, PartialEq, Debug)]
pub struct EpochView {
    pub epoch: u32,
    /// Its X25519 public key: what a report is sealed to.
    pub public: [u8; 32],
    pub signer: Key,
    /// The keys it is wrapped to.
    pub recipients: BTreeSet<Key>,
    /// The earlier epochs whose keys it carries.
    pub chain: BTreeSet<RecordId>,
}

/// A warning or suspension that took effect (phase 3).
#[derive(Clone, PartialEq, Debug)]
pub struct MemberNote {
    pub record: RecordId,
    pub signer: Key,
    pub action: MemberAction,
    pub reason: ModReason,
}

/// The winning resolution of a report (phase 3).
#[derive(Clone, PartialEq, Debug)]
pub struct ResolutionView {
    pub record: RecordId,
    pub signer: Key,
    pub resolved: bool,
    pub action: ReportAction,
    pub links: BTreeSet<RecordId>,
    pub reason: ModReason,
}

/// Phase 7: a denied file (the winning `FileDeny` record on it).
#[derive(Clone, PartialEq, Debug)]
pub struct FileDenyView {
    pub record: RecordId,
    pub signer: Key,
    pub reason: ModReason,
}

/// Phase 5: where a restricted category's room is, and who belongs to it
/// (the winning owner record for the category).
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct CategoryRoomView {
    pub record: RecordId,
    /// The room's owner key (River's room parameter).
    pub room_owner: Key,
    /// The access group: its members belong to the room.
    pub access: RecordId,
    /// The category's moderator group: its members are the room's deputies,
    /// with the board's admins.
    pub moderators: Option<RecordId>,
}

/// Phase 6: an archivist grant that took effect, and the owner's
/// revocations of it (empty while it stands).
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ArchivistView {
    pub key: Key,
    pub revoked: BTreeSet<RecordId>,
}

/// The board's authority state now: what stands after every held record.
#[derive(Clone, PartialEq, Debug)]
pub struct AuthorityView {
    pub owner: Key,
    pub admins: BTreeSet<Key>,
    pub groups: BTreeMap<RecordId, GroupView>,
    pub grants: BTreeMap<RecordId, GrantView>,
    pub categories: BTreeMap<MessageId, CategoryView>,
    /// Owner records whose ancestors have not all arrived.
    pub pending: BTreeSet<RecordId>,
    pub ignored: BTreeMap<RecordId, Reason>,
    /// Phase 3: every key epoch that took effect, by scope.
    pub epochs: BTreeMap<EpochScope, BTreeMap<RecordId, EpochView>>,
    /// Phase 3: warnings that took effect, by record.
    pub warnings: BTreeMap<RecordId, MemberNote>,
    /// Phase 3: suspensions not lifted, by member (the winning record).
    pub suspensions: BTreeMap<Key, MemberNote>,
    /// Phase 3: the winning resolution of each report.
    pub resolutions: BTreeMap<MessageId, ResolutionView>,
    /// Phase 5: restricted categories by category id.
    pub category_rooms: BTreeMap<MessageId, CategoryRoomView>,
    /// Phase 6: archivist grants by record id.
    pub archivists: BTreeMap<RecordId, ArchivistView>,
    /// Phase 7: the owner's public-uploads switch (off without a record).
    pub public_uploads: bool,
    /// Phase 7: denied files by id (the winning record says denied).
    pub denied_files: BTreeMap<RecordId, FileDenyView>,
}

impl AuthorityView {
    /// Phase 6: the standing (unrevoked) grant of `key`, if any.
    pub fn archivist_grant(&self, key: &Key) -> Option<RecordId> {
        self.archivists
            .iter()
            .filter(|(_, a)| a.key == *key && a.revoked.is_empty())
            .map(|(id, _)| *id)
            .max()
    }

    /// Phase 5: the keys that belong in `category`'s room now: the access
    /// group's members, the board's admins and the moderator group's
    /// members. Empty when the category is not restricted. The board owner
    /// is the room's owner through the derived key, not a member.
    pub fn category_room_members(&self, category: &MessageId) -> BTreeSet<Key> {
        let Some(c) = self.category_rooms.get(category) else {
            return BTreeSet::new();
        };
        let mut out = self.principal_keys(&Principal::Group(c.access));
        out.extend(self.category_room_deputies(category));
        out.remove(&self.owner);
        out
    }

    /// Phase 5: the keys that should be `category`'s room's deputies now:
    /// the board's admins and the moderator group's members.
    pub fn category_room_deputies(&self, category: &MessageId) -> BTreeSet<Key> {
        let Some(c) = self.category_rooms.get(category) else {
            return BTreeSet::new();
        };
        let mut out: BTreeSet<Key> = self.admins.clone();
        if let Some(m) = c.moderators {
            out.extend(self.principal_keys(&Principal::Group(m)));
        }
        out.remove(&self.owner);
        out
    }

    /// Phase 5: the restricted category whose room `room_owner` owns.
    pub fn category_of_room(&self, room_owner: &Key) -> Option<&MessageId> {
        self.category_rooms
            .iter()
            .find(|(_, c)| c.room_owner == *room_owner)
            .map(|(id, _)| id)
    }

    /// The keys `principal` stands for now: itself, or a group's members
    /// (nested groups expanded once each).
    pub fn principal_keys(&self, principal: &Principal) -> BTreeSet<Key> {
        let mut out = BTreeSet::new();
        let mut seen = BTreeSet::new();
        let mut todo = vec![*principal];
        while let Some(p) = todo.pop() {
            match p {
                Principal::Key(k) => {
                    out.insert(k);
                }
                Principal::Group(g) => {
                    if seen.insert(g) {
                        if let Some(v) = self.groups.get(&g) {
                            todo.extend(v.members.iter().copied());
                        }
                    }
                }
            }
        }
        out
    }

    /// The board's moderators now (phase 3): the owner, the admins and
    /// every key holding `HidePosts` anywhere.
    pub fn moderators(&self) -> BTreeSet<Key> {
        let mut out: BTreeSet<Key> = self.admins.iter().copied().collect();
        out.insert(self.owner);
        for g in self.grants.values() {
            if g.powers.contains(&Power::HidePosts) {
                out.extend(self.principal_keys(&g.principal));
            }
        }
        out
    }

    pub fn is_moderator(&self, key: &Key) -> bool {
        self.moderators().contains(key)
    }

    /// Who an epoch of `scope` is for now.
    pub fn scope_members(&self, scope: &EpochScope) -> BTreeSet<Key> {
        match scope {
            EpochScope::Moderators => self.moderators(),
            EpochScope::Group(g) => self.principal_keys(&Principal::Group(*g)),
        }
    }

    /// The current epoch of `scope`: of the epochs that took effect, those
    /// no other one follows, then the highest record id.
    pub fn current_epoch(&self, scope: &EpochScope) -> Option<(RecordId, &EpochView)> {
        let all = self.epochs.get(scope)?;
        let followed: BTreeSet<&RecordId> = all.values().flat_map(|e| &e.chain).collect();
        all.iter()
            .filter(|(id, _)| !followed.contains(id))
            .max_by_key(|(id, e)| (e.epoch, **id))
            .map(|(id, e)| (*id, e))
    }

    /// Whether `scope` needs a new epoch: it has members and no current
    /// epoch, or the current one is not wrapped to exactly its members now
    /// (someone left, so later reports must not reach them; or someone
    /// joined and cannot read yet).
    pub fn needs_rotation(&self, scope: &EpochScope) -> bool {
        let members = self.scope_members(scope);
        match self.current_epoch(scope) {
            None => !members.is_empty(),
            Some((_, e)) => e.recipients != members,
        }
    }

    /// The epoch a report may be sealed to now: the current one, if it
    /// reaches no key outside `scope` now. A joiner missing from it reads
    /// it after the next rotation through the chain.
    pub fn sealable_epoch(&self, scope: &EpochScope) -> Option<RecordId> {
        let members = self.scope_members(scope);
        self.current_epoch(scope)
            .filter(|(_, e)| e.recipients.is_subset(&members))
            .map(|(id, _)| id)
    }

    /// Whether `key` holds `power` for `category` now (the board when
    /// `None`). A grant scoped to a category covers its subcategories.
    pub fn has_power(&self, key: &Key, power: Power, category: Option<&MessageId>) -> bool {
        if *key == self.owner || self.admins.contains(key) {
            return true;
        }
        let mut scope = Vec::new();
        let mut next = category.cloned();
        while let Some(c) = next {
            if scope.contains(&c) {
                break;
            }
            next = self
                .categories
                .get(&c)
                .and_then(|v| v.content.as_ref())
                .and_then(|c| c.parent_category_id.clone());
            scope.push(c);
        }
        self.grants.values().any(|g| {
            g.powers.contains(&power)
                && (g.categories.is_empty() || scope.iter().any(|c| g.categories.contains(c)))
                && self.contains(&g.principal, key, &mut BTreeSet::new())
        })
    }

    /// `principal` is `key`, or a group that has `key` as a member now.
    pub fn contains(
        &self,
        principal: &Principal,
        key: &Key,
        seen: &mut BTreeSet<RecordId>,
    ) -> bool {
        match principal {
            Principal::Key(k) => k == key,
            Principal::Group(g) => {
                seen.insert(*g)
                    && self
                        .groups
                        .get(g)
                        .is_some_and(|v| v.members.iter().any(|p| self.contains(p, key, seen)))
            }
        }
    }
}

impl IndexState {
    pub fn materialize(&self, board_owner: &VerifyingKey) -> AuthorityView {
        Eval::new(self, Key(*board_owner)).view()
    }
}

/// Which removals count.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub(crate) enum Ctx {
    /// Every effective removal.
    All,
    /// Effective removals in this record's causal past.
    Past(usize),
    /// None: tells a revoked signer from one that never had authority.
    Unrevoked,
}

pub(crate) struct Eval<'a> {
    pub(crate) dag: Dag<'a>,
    pub(crate) owner: Key,
    admin_adds: BTreeMap<Key, Vec<usize>>,
    admin_removes: BTreeMap<Key, Vec<usize>>,
    group_creates: BTreeMap<RecordId, usize>,
    /// Including the members and owners a `GroupCreate` names.
    group_entries: BTreeMap<(RecordId, GroupRole), Vec<(usize, Principal)>>,
    group_removes: BTreeMap<(RecordId, GroupRole, Principal), Vec<usize>>,
    grants: Vec<usize>,
    grant_revokes: BTreeMap<RecordId, Vec<usize>>,
    pub(crate) category_records: BTreeMap<MessageId, Vec<usize>>,
    /// Phase 3: suspensions and lifts by member, resolutions by report.
    suspension_records: BTreeMap<Key, Vec<usize>>,
    resolve_records: BTreeMap<MessageId, Vec<usize>>,
    /// Phase 5: `CategoryRoom` records by category.
    category_room_records: BTreeMap<MessageId, Vec<usize>>,
    /// Phase 6: archivist grants, and revocations by the grant they end.
    archivist_grants: Vec<usize>,
    archivist_revokes: BTreeMap<RecordId, Vec<usize>>,
    /// Phase 7: the owner's file policy records, and denials by file.
    file_policy: Vec<usize>,
    file_denies: BTreeMap<RecordId, Vec<usize>>,
    /// Records whose frontier and target are well formed.
    shape: Vec<Result<(), Reason>>,
    closures: RefCell<BTreeMap<usize, Bits>>,
    /// Leftovers: non-owner records past their signer's
    /// `MAX_SIGNER_RECORDS`-th in topological order (`Reason::SignerCap`).
    pub(crate) over_signer_cap: Bits,
    memo: RefCell<BTreeMap<(Ctx, usize), Result<(), Reason>>>,
}

impl<'a> Eval<'a> {
    pub(crate) fn new(state: &'a IndexState, owner: Key) -> Self {
        let dag = Dag::new(state.records());
        let mut e = Eval {
            owner,
            admin_adds: BTreeMap::new(),
            admin_removes: BTreeMap::new(),
            group_creates: BTreeMap::new(),
            group_entries: BTreeMap::new(),
            group_removes: BTreeMap::new(),
            grants: Vec::new(),
            grant_revokes: BTreeMap::new(),
            category_records: BTreeMap::new(),
            suspension_records: BTreeMap::new(),
            resolve_records: BTreeMap::new(),
            category_room_records: BTreeMap::new(),
            archivist_grants: Vec::new(),
            archivist_revokes: BTreeMap::new(),
            file_policy: Vec::new(),
            file_denies: BTreeMap::new(),
            shape: Vec::new(),
            closures: RefCell::new(BTreeMap::new()),
            over_signer_cap: Bits::new(0),
            memo: RefCell::new(BTreeMap::new()),
            dag,
        };
        for i in 0..e.dag.len() {
            match &e.dag.recs[i].body {
                IndexBody::AdminAdd { key } => e.admin_adds.entry(*key).or_default().push(i),
                IndexBody::AdminRemove { key, .. } => {
                    e.admin_removes.entry(*key).or_default().push(i)
                }
                IndexBody::GroupCreate {
                    owners, members, ..
                } => {
                    let g = e.dag.ids[i];
                    e.group_creates.insert(g, i);
                    for (role, set) in [(GroupRole::Owner, owners), (GroupRole::Member, members)] {
                        let list = e.group_entries.entry((g, role)).or_default();
                        list.extend(set.iter().map(|p| (i, *p)));
                    }
                }
                IndexBody::GroupAdd {
                    group,
                    principal,
                    role,
                } => e
                    .group_entries
                    .entry((*group, *role))
                    .or_default()
                    .push((i, *principal)),
                IndexBody::GroupRemove {
                    group,
                    principal,
                    role,
                    ..
                } => e
                    .group_removes
                    .entry((*group, *role, *principal))
                    .or_default()
                    .push(i),
                IndexBody::Grant { .. } => e.grants.push(i),
                IndexBody::GrantRevoke { grant, .. } => {
                    e.grant_revokes.entry(*grant).or_default().push(i)
                }
                IndexBody::Category { category, .. } => e
                    .category_records
                    .entry(category.clone())
                    .or_default()
                    .push(i),
                IndexBody::Member { action, .. } => {
                    if !matches!(action, MemberAction::Warn { .. }) {
                        e.suspension_records
                            .entry(*action.member())
                            .or_default()
                            .push(i)
                    }
                }
                IndexBody::Resolve { report, .. } => {
                    e.resolve_records.entry(report.clone()).or_default().push(i)
                }
                IndexBody::CategoryRoom { category, .. } => e
                    .category_room_records
                    .entry(category.clone())
                    .or_default()
                    .push(i),
                IndexBody::ArchivistGrant { .. } => e.archivist_grants.push(i),
                IndexBody::ArchivistRevoke { grant, .. } => {
                    e.archivist_revokes.entry(*grant).or_default().push(i)
                }
                IndexBody::FilePolicy { .. } => e.file_policy.push(i),
                IndexBody::FileDeny { file, .. } => e.file_denies.entry(*file).or_default().push(i),
                IndexBody::FrontierPage { .. }
                | IndexBody::Moderate { .. }
                | IndexBody::KeyEpoch { .. }
                | IndexBody::Fold
                | IndexBody::ReplyPage { .. } => {}
            }
        }
        e.shape = (0..e.dag.len()).map(|i| e.check_shape(i)).collect();
        let mut over = Bits::new(e.dag.len());
        let mut seen: BTreeMap<Key, usize> = BTreeMap::new();
        for &i in &e.dag.order {
            let k = e.dag.recs[i].signer;
            if k == e.owner {
                continue;
            }
            let n = seen.entry(k).or_default();
            if *n >= crate::state::MAX_SIGNER_RECORDS {
                over.set(i);
            }
            *n += 1;
        }
        e.over_signer_cap = over;
        e
    }

    /// Target and frontier checks that read only the causal past.
    fn check_shape(&self, i: usize) -> Result<(), Reason> {
        let r = self.dag.recs[i];
        let in_past = |id: &RecordId| {
            self.dag
                .index
                .get(id)
                .is_some_and(|&j| self.dag.before(j, i))
        };
        if let IndexBody::Resolve { links, .. } = &r.body {
            if !links.iter().all(in_past) {
                return Err(Reason::UnknownTarget);
            }
        }
        // Phase 5: the access and moderator groups must be groups in the
        // record's causal past.
        if let IndexBody::CategoryRoom {
            access, moderators, ..
        } = &r.body
        {
            let is_group = |g: &RecordId| {
                in_past(g)
                    && matches!(
                        self.dag.index.get(g).map(|&j| &self.dag.recs[j].body),
                        Some(IndexBody::GroupCreate { .. })
                    )
            };
            if !is_group(access) || !moderators.as_ref().is_none_or(is_group) {
                return Err(Reason::UnknownTarget);
            }
        }
        let target = match &r.body {
            IndexBody::GroupAdd { group, .. } | IndexBody::GroupRemove { group, .. } => {
                Some(*group)
            }
            IndexBody::KeyEpoch {
                scope: EpochScope::Group(group),
                ..
            } => Some(*group),
            IndexBody::GrantRevoke { grant, .. } => Some(*grant),
            _ => None,
        };
        if let Some(t) = target {
            let kind_ok = match (
                &r.body,
                self.dag.index.get(&t).map(|&j| &self.dag.recs[j].body),
            ) {
                (IndexBody::GrantRevoke { .. }, Some(IndexBody::Grant { .. })) => true,
                (IndexBody::GrantRevoke { .. }, _) => false,
                (_, Some(IndexBody::GroupCreate { .. })) => true,
                _ => false,
            };
            if !in_past(&t) || !kind_ok {
                return Err(Reason::UnknownTarget);
            }
        }
        if let Some(f) = r.body.frontier() {
            if !f.entries.iter().all(in_past) {
                return Err(Reason::BadFrontier);
            }
            for p in &f.pages {
                let page_ok = r.parents.contains(p)
                    && self.dag.index.get(p).is_some_and(|&j| {
                        let page = self.dag.recs[j];
                        page.signer == r.signer
                            && match &page.body {
                                IndexBody::FrontierPage { entries } => entries.iter().all(in_past),
                                _ => false,
                            }
                    });
                if !page_ok {
                    return Err(Reason::BadFrontier);
                }
            }
        }
        Ok(())
    }

    /// Records at or below removal `m`'s frontier.
    fn closure_has(&self, m: usize, x: usize) -> bool {
        if let Some(c) = self.closures.borrow().get(&m) {
            return c.get(x);
        }
        let f = self.dag.recs[m].body.frontier().expect("a removal");
        let mut heads: BTreeSet<RecordId> = f.entries.clone();
        for p in &f.pages {
            if let IndexBody::FrontierPage { entries } = &self.dag.recs[self.dag.index[p]].body {
                heads.extend(entries);
            }
        }
        let c = self
            .dag
            .closure(heads.iter().filter_map(|h| self.dag.index.get(h).copied()));
        let hit = c.get(x);
        self.closures.borrow_mut().insert(m, c);
        hit
    }

    fn counts(&self, m: usize, ctx: Ctx) -> bool {
        match ctx {
            Ctx::Unrevoked => false,
            Ctx::Past(c) if !self.dag.before(m, c) => false,
            _ => self.valid(m, ctx).is_ok(),
        }
    }

    /// Entry `e` is ended for `x` by one of `removals`.
    fn ended(&self, e: usize, removals: Option<&Vec<usize>>, x: usize, ctx: Ctx) -> bool {
        removals
            .into_iter()
            .flatten()
            .any(|&m| self.dag.before(e, m) && self.counts(m, ctx) && !self.closure_has(m, x))
    }

    fn is_admin(&self, k: &Key, x: usize, ctx: Ctx) -> bool {
        self.admin_adds.get(k).into_iter().flatten().any(|&a| {
            self.dag.recs[a].signer == self.owner
                && self.dag.before(a, x)
                && !self.ended(a, self.admin_removes.get(k), x, ctx)
        })
    }

    fn privileged(&self, k: &Key, x: usize, ctx: Ctx) -> bool {
        *k == self.owner || self.is_admin(k, x, ctx)
    }

    fn contains(
        &self,
        p: &Principal,
        k: &Key,
        x: usize,
        ctx: Ctx,
        seen: &mut BTreeSet<(RecordId, GroupRole)>,
    ) -> bool {
        match p {
            Principal::Key(key) => key == k,
            Principal::Group(g) => self.in_group(k, *g, GroupRole::Member, x, ctx, seen),
        }
    }

    /// Each group is explored once per question, so a cycle or a second path
    /// adds nothing.
    fn in_group(
        &self,
        k: &Key,
        g: RecordId,
        role: GroupRole,
        x: usize,
        ctx: Ctx,
        seen: &mut BTreeSet<(RecordId, GroupRole)>,
    ) -> bool {
        if !seen.insert((g, role)) {
            return false;
        }
        let Some(&create) = self.group_creates.get(&g) else {
            return false;
        };
        if !self.dag.before(create, x) || self.valid(create, ctx).is_err() {
            return false;
        }
        let Some(entries) = self.group_entries.get(&(g, role)) else {
            return false;
        };
        entries.iter().any(|&(e, p)| {
            (e == create || (self.dag.before(e, x) && self.valid(e, ctx).is_ok()))
                && !self.ended(e, self.group_removes.get(&(g, role, p)), x, ctx)
                && self.contains(&p, k, x, ctx, seen)
        })
    }

    pub(crate) fn has_power(
        &self,
        k: &Key,
        power: Power,
        cats: &[&MessageId],
        x: usize,
        ctx: Ctx,
    ) -> bool {
        self.privileged(k, x, ctx)
            || self.grants.iter().any(|&g| {
                let IndexBody::Grant {
                    principal,
                    powers,
                    categories,
                } = &self.dag.recs[g].body
                else {
                    unreachable!()
                };
                powers.contains(&power)
                    && (categories.is_empty() || cats.iter().any(|c| categories.contains(c)))
                    && self.dag.before(g, x)
                    && self.valid(g, ctx).is_ok()
                    && !self.ended(g, self.grant_revokes.get(&self.dag.ids[g]), x, ctx)
                    && self.contains(principal, k, x, ctx, &mut BTreeSet::new())
            })
    }

    /// A moderator at `x`'s position (phase 3): the owner, an admin, or a
    /// key holding `HidePosts` for any category.
    pub(crate) fn is_moderator(&self, k: &Key, x: usize, ctx: Ctx) -> bool {
        self.privileged(k, x, ctx)
            || self.grants.iter().any(|&g| {
                let IndexBody::Grant {
                    principal, powers, ..
                } = &self.dag.recs[g].body
                else {
                    unreachable!()
                };
                powers.contains(&Power::HidePosts)
                    && self.dag.before(g, x)
                    && self.valid(g, ctx).is_ok()
                    && !self.ended(g, self.grant_revokes.get(&self.dag.ids[g]), x, ctx)
                    && self.contains(principal, k, x, ctx, &mut BTreeSet::new())
            })
    }

    /// A key epoch's basis (phase 3): every wrap names a member of its scope
    /// at its position (removals counted per `ctx`), and it chains only to
    /// earlier epochs of its scope, numbered one past the highest.
    fn check_epoch(&self, i: usize, ctx: Ctx) -> Result<(), Reason> {
        let IndexBody::KeyEpoch {
            scope,
            epoch,
            wraps,
            chain,
            ..
        } = &self.dag.recs[i].body
        else {
            return Ok(());
        };
        let member = |k: &Key| match scope {
            EpochScope::Moderators => self.is_moderator(k, i, ctx),
            EpochScope::Group(g) => {
                self.in_group(k, *g, GroupRole::Member, i, ctx, &mut BTreeSet::new())
            }
        };
        if !wraps.keys().all(member) {
            return Err(Reason::BadEpoch);
        }
        let mut highest: Option<u32> = None;
        for prev in chain.keys() {
            let j = match self.dag.index.get(prev) {
                Some(&j) if self.dag.before(j, i) => j,
                _ => return Err(Reason::BadEpoch),
            };
            match &self.dag.recs[j].body {
                IndexBody::KeyEpoch {
                    scope: s, epoch: e, ..
                } if s == scope => highest = highest.max(Some(*e)),
                _ => return Err(Reason::BadEpoch),
            }
        }
        let expected = highest.map_or(Some(0), |h| h.checked_add(1));
        if expected != Some(*epoch) {
            return Err(Reason::BadEpoch);
        }
        Ok(())
    }

    /// Whether record `i` takes effect, with removals counted per `ctx`. A
    /// removal is always judged by its own causal past.
    pub(crate) fn valid(&self, i: usize, ctx: Ctx) -> Result<(), Reason> {
        let r = self.dag.recs[i];
        let ctx = match ctx {
            Ctx::Unrevoked => Ctx::Unrevoked,
            _ if r.body.is_revocation() => Ctx::Past(i),
            c => c,
        };
        if let Some(v) = self.memo.borrow().get(&(ctx, i)) {
            return *v;
        }
        let v = self.judge(i, ctx);
        self.memo.borrow_mut().insert((ctx, i), v);
        v
    }

    fn judge(&self, i: usize, ctx: Ctx) -> Result<(), Reason> {
        // A pending record takes no effect (`view` lists it as pending).
        if !self.dag.complete[i] {
            return Err(Reason::NotAuthorized);
        }
        self.shape[i]?;
        let r = self.dag.recs[i];
        let k = &r.signer;
        // The epoch's basis binds the owner too. It is the record's causal
        // past: a removal it has not seen does not void it (the current
        // epoch then reaches a removed key, so it needs a rotation and
        // nothing is sealed to it: `AuthorityView::sealable_epoch`).
        self.check_epoch(i, Ctx::Past(i))?;
        if self.over_signer_cap.get(i) {
            return Err(Reason::SignerCap);
        }
        let ok = match &r.body {
            // Pages and folds carry no authority of their own.
            IndexBody::FrontierPage { .. } | IndexBody::ReplyPage { .. } | IndexBody::Fold => true,
            // Judged with the room's posts by `moderation.rs`, never here.
            IndexBody::Moderate { .. } => true,
            _ if *k == self.owner => true,
            IndexBody::AdminAdd { .. } => false,
            // Phase 5: only the owner holds the derived room key.
            IndexBody::CategoryRoom { .. } => false,
            // Phase 6: archivists are the owner's to name and to end.
            IndexBody::ArchivistGrant { .. } | IndexBody::ArchivistRevoke { .. } => false,
            // Phase 7: the switch is the owner's.
            IndexBody::FilePolicy { .. } => false,
            IndexBody::FileDeny { .. } => {
                if self.has_power(k, Power::RetireImages, &[], i, ctx) {
                    true
                } else if ctx != Ctx::Unrevoked && self.valid(i, Ctx::Unrevoked).is_ok() {
                    return Err(Reason::Revoked);
                } else {
                    return Err(Reason::MissingPower(Power::RetireImages));
                }
            }
            IndexBody::KeyEpoch { scope, .. } => {
                self.is_admin(k, i, ctx)
                    || matches!(scope, EpochScope::Group(g)
                        if self.in_group(k, *g, GroupRole::Owner, i, ctx, &mut BTreeSet::new()))
            }
            IndexBody::Member {
                action: MemberAction::Warn { .. },
                ..
            }
            | IndexBody::Resolve { .. } => self.is_moderator(k, i, ctx),
            IndexBody::Member { .. } => self.is_admin(k, i, ctx),
            IndexBody::AdminRemove { .. }
            | IndexBody::GroupCreate { .. }
            | IndexBody::Grant { .. }
            | IndexBody::GrantRevoke { .. } => self.is_admin(k, i, ctx),
            IndexBody::GroupAdd { group, role, .. }
            | IndexBody::GroupRemove { group, role, .. } => {
                self.is_admin(k, i, ctx)
                    || (*role == GroupRole::Member
                        && self.in_group(k, *group, GroupRole::Owner, i, ctx, &mut BTreeSet::new()))
            }
            IndexBody::Category {
                category, content, ..
            } => {
                let mut cats = vec![category];
                if let Some(p) = content.as_ref().and_then(|c| c.parent_category_id.as_ref()) {
                    cats.push(p);
                }
                if self.has_power(k, Power::ManageCategories, &cats, i, ctx) {
                    true
                } else if ctx != Ctx::Unrevoked && self.valid(i, Ctx::Unrevoked).is_ok() {
                    return Err(Reason::Revoked);
                } else {
                    return Err(Reason::MissingPower(Power::ManageCategories));
                }
            }
        };
        if ok {
            Ok(())
        } else if ctx != Ctx::Unrevoked && self.valid(i, Ctx::Unrevoked).is_ok() {
            Err(Reason::Revoked)
        } else {
            Err(Reason::NotAuthorized)
        }
    }

    /// Entry `e` stands now: valid, and no effective removal that saw it.
    fn stands_now(&self, e: usize, removals: Option<&Vec<usize>>) -> bool {
        removals
            .into_iter()
            .flatten()
            .all(|&m| !(self.dag.before(e, m) && self.valid(m, Ctx::All).is_ok()))
    }

    pub(crate) fn view(&self) -> AuthorityView {
        let n = self.dag.len();
        // Removals first, in topological order: each is judged only by its
        // past, so every later question finds them memoized.
        for &i in &self.dag.order {
            if self.dag.complete[i] && self.dag.recs[i].body.is_revocation() {
                let _ = self.valid(i, Ctx::All);
            }
        }
        let mut v = AuthorityView {
            owner: self.owner,
            admins: BTreeSet::new(),
            groups: BTreeMap::new(),
            grants: BTreeMap::new(),
            categories: BTreeMap::new(),
            pending: BTreeSet::new(),
            ignored: BTreeMap::new(),
            epochs: BTreeMap::new(),
            warnings: BTreeMap::new(),
            suspensions: BTreeMap::new(),
            resolutions: BTreeMap::new(),
            category_rooms: BTreeMap::new(),
            archivists: BTreeMap::new(),
            public_uploads: false,
            denied_files: BTreeMap::new(),
        };
        let mut effective = Bits::new(n);
        for &i in &self.dag.order {
            if !self.dag.complete[i] {
                v.pending.insert(self.dag.ids[i]);
                continue;
            }
            // Moderation has no authority of its own; its verdicts are
            // `ModerationView::verdicts`.
            if matches!(self.dag.recs[i].body, IndexBody::Moderate { .. }) {
                continue;
            }
            match self.valid(i, Ctx::All) {
                Ok(()) => effective.set(i),
                Err(reason) => {
                    v.ignored.insert(self.dag.ids[i], reason);
                }
            }
        }
        for (k, adds) in &self.admin_adds {
            if adds
                .iter()
                .any(|&a| effective.get(a) && self.stands_now(a, self.admin_removes.get(k)))
            {
                v.admins.insert(*k);
            }
        }
        for (&g, &create) in &self.group_creates {
            if !effective.get(create) {
                continue;
            }
            let IndexBody::GroupCreate { name, .. } = &self.dag.recs[create].body else {
                unreachable!()
            };
            let mut gv = GroupView {
                name: name.clone(),
                ..Default::default()
            };
            for role in [GroupRole::Owner, GroupRole::Member] {
                for &(e, p) in self.group_entries.get(&(g, role)).into_iter().flatten() {
                    if effective.get(e) && self.stands_now(e, self.group_removes.get(&(g, role, p)))
                    {
                        match role {
                            GroupRole::Owner => gv.owners.insert(p),
                            GroupRole::Member => gv.members.insert(p),
                        };
                    }
                }
            }
            v.groups.insert(g, gv);
        }
        for &g in &self.grants {
            let id = self.dag.ids[g];
            if effective.get(g) && self.stands_now(g, self.grant_revokes.get(&id)) {
                let IndexBody::Grant {
                    principal,
                    powers,
                    categories,
                } = &self.dag.recs[g].body
                else {
                    unreachable!()
                };
                v.grants.insert(
                    id,
                    GrantView {
                        principal: *principal,
                        powers: powers.clone(),
                        categories: categories.clone(),
                    },
                );
            }
        }
        for (c, recs) in &self.category_records {
            let live: Vec<usize> = recs.iter().copied().filter(|&i| effective.get(i)).collect();
            let winner = live
                .iter()
                .copied()
                .filter(|&i| !live.iter().any(|&j| self.dag.before(i, j)))
                .max_by_key(|&i| self.dag.ids[i]);
            if let Some(w) = winner {
                let IndexBody::Category {
                    content, layout, ..
                } = &self.dag.recs[w].body
                else {
                    unreachable!()
                };
                v.categories.insert(
                    c.clone(),
                    CategoryView {
                        record: self.dag.ids[w],
                        content: content.clone(),
                        layout: layout.clone(),
                    },
                );
            }
        }
        self.phase3_view(&effective, &mut v);
        for (c, recs) in &self.category_room_records {
            if let Some(w) = self.winner(recs, &effective) {
                if let IndexBody::CategoryRoom {
                    room_owner_vk,
                    access,
                    moderators,
                    ..
                } = &self.dag.recs[w].body
                {
                    v.category_rooms.insert(
                        c.clone(),
                        CategoryRoomView {
                            record: self.dag.ids[w],
                            room_owner: *room_owner_vk,
                            access: *access,
                            moderators: *moderators,
                        },
                    );
                }
            }
        }
        for &g in &self.archivist_grants {
            if !effective.get(g) {
                continue;
            }
            let IndexBody::ArchivistGrant { key } = &self.dag.recs[g].body else {
                unreachable!()
            };
            let id = self.dag.ids[g];
            let revoked: BTreeSet<RecordId> = self
                .archivist_revokes
                .get(&id)
                .into_iter()
                .flatten()
                .filter(|&&r| effective.get(r))
                .map(|&r| self.dag.ids[r])
                .collect();
            v.archivists
                .insert(id, ArchivistView { key: *key, revoked });
        }
        if let Some(w) = self.winner(&self.file_policy, &effective) {
            if let IndexBody::FilePolicy { public_uploads } = &self.dag.recs[w].body {
                v.public_uploads = *public_uploads;
            }
        }
        for (file, recs) in &self.file_denies {
            if let Some(w) = self.winner(recs, &effective) {
                let r = self.dag.recs[w];
                if let IndexBody::FileDeny {
                    denied: true,
                    reason,
                    ..
                } = &r.body
                {
                    v.denied_files.insert(
                        *file,
                        FileDenyView {
                            record: self.dag.ids[w],
                            signer: r.signer,
                            reason: reason.clone(),
                        },
                    );
                }
            }
        }
        v
    }

    /// The maximal records of `recs` that took effect, then the highest id.
    fn winner(&self, recs: &[usize], effective: &Bits) -> Option<usize> {
        let live: Vec<usize> = recs.iter().copied().filter(|&i| effective.get(i)).collect();
        live.iter()
            .copied()
            .filter(|&i| !live.iter().any(|&j| self.dag.before(i, j)))
            .max_by_key(|&i| self.dag.ids[i])
    }

    /// Key epochs, warnings, suspensions and resolutions (phase 3).
    fn phase3_view(&self, effective: &Bits, v: &mut AuthorityView) {
        for &i in &self.dag.order {
            if !effective.get(i) {
                continue;
            }
            let r = self.dag.recs[i];
            let id = self.dag.ids[i];
            match &r.body {
                IndexBody::KeyEpoch {
                    scope,
                    epoch,
                    public,
                    wraps,
                    chain,
                } => {
                    v.epochs.entry(*scope).or_default().insert(
                        id,
                        EpochView {
                            epoch: *epoch,
                            public: public.0.as_slice().try_into().unwrap_or([0; 32]),
                            signer: r.signer,
                            recipients: wraps.keys().copied().collect(),
                            chain: chain.keys().copied().collect(),
                        },
                    );
                }
                IndexBody::Member {
                    action: action @ MemberAction::Warn { .. },
                    reason,
                } => {
                    v.warnings.insert(
                        id,
                        MemberNote {
                            record: id,
                            signer: r.signer,
                            action: action.clone(),
                            reason: reason.clone(),
                        },
                    );
                }
                _ => {}
            }
        }
        for (member, recs) in &self.suspension_records {
            if let Some(w) = self.winner(recs, effective) {
                let r = self.dag.recs[w];
                if let IndexBody::Member {
                    action: action @ MemberAction::Suspend { .. },
                    reason,
                } = &r.body
                {
                    v.suspensions.insert(
                        *member,
                        MemberNote {
                            record: self.dag.ids[w],
                            signer: r.signer,
                            action: action.clone(),
                            reason: reason.clone(),
                        },
                    );
                }
            }
        }
        for (report, recs) in &self.resolve_records {
            if let Some(w) = self.winner(recs, effective) {
                let r = self.dag.recs[w];
                if let IndexBody::Resolve {
                    resolved,
                    action,
                    links,
                    reason,
                    ..
                } = &r.body
                {
                    v.resolutions.insert(
                        report.clone(),
                        ResolutionView {
                            record: self.dag.ids[w],
                            signer: r.signer,
                            resolved: *resolved,
                            action: *action,
                            links: links.clone(),
                            reason: reason.clone(),
                        },
                    );
                }
            }
        }
    }
}
