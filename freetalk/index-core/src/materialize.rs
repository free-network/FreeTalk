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
use crate::record::{CategoryLayout, GroupRole, IndexBody, Key, Power, Principal, RecordId};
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
}

impl AuthorityView {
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
    category_records: BTreeMap<MessageId, Vec<usize>>,
    /// Records whose frontier and target are well formed.
    shape: Vec<Result<(), Reason>>,
    closures: RefCell<BTreeMap<usize, Bits>>,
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
            shape: Vec::new(),
            closures: RefCell::new(BTreeMap::new()),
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
                IndexBody::FrontierPage { .. } | IndexBody::Moderate { .. } => {}
            }
        }
        e.shape = (0..e.dag.len()).map(|i| e.check_shape(i)).collect();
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
        let target = match &r.body {
            IndexBody::GroupAdd { group, .. } | IndexBody::GroupRemove { group, .. } => {
                Some(*group)
            }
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

    /// Whether record `i` takes effect, with removals counted per `ctx`. A
    /// removal is always judged by its own causal past.
    fn valid(&self, i: usize, ctx: Ctx) -> Result<(), Reason> {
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
        let ok = match &r.body {
            IndexBody::FrontierPage { .. } => true,
            // Judged with the room's posts by `moderation.rs`, never here.
            IndexBody::Moderate { .. } => true,
            _ if *k == self.owner => true,
            IndexBody::AdminAdd { .. } => false,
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
        v
    }
}
