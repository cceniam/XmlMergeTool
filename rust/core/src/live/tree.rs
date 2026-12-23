//! RFView-style projection. The desktop gets a window of rows, never a
//! clone of the full execution tree. All reads and searches run off the UI.
use super::{
    index::{Entry, ROOT},
    *,
};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub enum Level {
    #[default]
    All,
    Failed,
    Error,
    Warn,
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub enum Scope {
    #[default]
    All,
    Test,
    Keyword,
    Message,
}

#[derive(Default, Clone, Debug, PartialEq, Eq)]
pub struct Filter {
    pub query: String,
    pub level: Level,
    pub scope: Scope,
}
impl Filter {
    pub fn enabled(&self) -> bool {
        self.level != Level::All || !self.query.is_empty()
    }
    fn accepts(&self, e: Entry, entries: &[Entry]) -> bool {
        match self.level {
            Level::All => true,
            Level::Failed => {
                e.status == Status::Fail
                    || (e.kind == Kind::Message
                        && e.parent != ROOT
                        && entries[e.parent as usize].status == Status::Fail)
            }
            Level::Error => e.status == Status::Error,
            Level::Warn => e.status == Status::Warn,
        }
    }
    fn in_scope(&self, kind: Kind) -> bool {
        match self.scope {
            Scope::All => true,
            Scope::Keyword => kind == Kind::Keyword,
            Scope::Test => kind == Kind::Test,
            Scope::Message => kind == Kind::Message,
        }
    }
}

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Expansion {
    #[default]
    Default,
    All,
    None,
}

#[derive(Clone, Debug)]
pub enum Action {
    Toggle(Id),
    Locate(Id),
    Parent(Id),
    Subtree(Id),
    CollapseSiblings(Id),
    Expand(Expansion),
    Filter(Filter),
    Step(bool),
    Context,
    Follow(bool),
}

#[derive(Clone, Debug)]
pub struct Row {
    pub id: Id,
    pub depth: u16,
    pub kind: Kind,
    pub status: Status,
    pub expandable: bool,
    pub expanded: bool,
    pub matched: bool,
    pub node: Node,
}

#[derive(Clone, Default, Debug)]
pub struct Page {
    pub start: usize,
    pub total: usize,
    pub rows: Vec<Row>,
    pub target: Option<usize>,
    pub bookmark: Option<Bookmark>,
    pub selected: Option<Id>,
    pub following: bool,
    pub unread: usize,
    pub matches: usize,
    pub position: usize,
    pub searching: bool,
    pub filter: Filter,
}

#[derive(Clone, Debug)]
pub struct Detail {
    pub path: Vec<String>,
    pub node: Node,
    pub status: Status,
    pub failure: String,
}

#[derive(Default)]
pub(super) struct Tree {
    filter: Filter,
    expansion: Expansion,
    overrides: BTreeMap<Id, bool>,
    expanded: Vec<bool>,
    visible: Vec<Id>,
    hits: Vec<Id>,
    found: Vec<bool>,
    pending: Vec<Id>,
    fixture_count: usize,
    selected: Option<Id>,
    following: bool,
    paused_at: usize,
    user_control: bool,
    dirty: bool,
    jump: bool,
}

fn ancestors(entries: &[Entry], id: Id) -> impl Iterator<Item = Id> + '_ {
    std::iter::successors(Some(id), |&i| {
        let parent = entries[i as usize].parent;
        (parent != ROOT).then_some(parent)
    })
}

impl Tree {
    pub(super) fn restore(&mut self, entries: &[Entry], id: Id) {
        self.pause(entries);
        self.reveal(entries, id);
    }

    pub(super) fn changed(&mut self, parser: &Parser, info: &Summary) {
        self.dirty = true;
        // A suite teardown can revise status matches of already closed tests.
        if self.fixture_count != parser.fixtures.len() {
            self.fixture_count = parser.fixtures.len();
            self.found.clear();
            self.pending.clear();
        }
        if !self.user_control && !self.following {
            self.following = !info.complete && !info.catching_up() && info.error.is_none();
            self.paused_at = info.nodes;
        }
        if self.following {
            self.selected = info.nodes.checked_sub(1).map(|i| i as Id);
            self.jump = true;
            if info.complete || info.error.is_some() {
                self.pause(&parser.index.entries);
            }
        }
    }
    fn pause(&mut self, entries: &[Entry]) {
        if self.following
            && let Some(id) = self.selected
        {
            for p in ancestors(entries, id).skip(1) {
                self.overrides.insert(p, true);
            }
        }
        if self.following || !self.user_control {
            self.paused_at = entries.len();
        }
        self.user_control = true;
        self.following = false;
    }

    fn reveal(&mut self, entries: &[Entry], id: Id) {
        self.selected = Some(id);
        for parent in ancestors(entries, id).skip(1) {
            self.overrides.insert(parent, true);
        }
        self.jump = true;
        self.dirty = true;
    }

    fn clear_filter(&mut self) {
        self.filter = Filter::default();
        self.found.clear();
        self.pending.clear();
        self.hits.clear();
        self.dirty = true;
    }

    fn rebuild(&mut self, entries: &[Entry]) {
        if !self.dirty {
            return;
        }
        self.dirty = false;
        self.visible.clear();
        self.hits.clear();
        let filtering = self.filter.enabled();
        let mut keep = vec![!filtering; entries.len()];
        self.expanded.clear();
        self.expanded
            .resize(entries.len(), self.expansion == Expansion::All);
        if filtering {
            let mut excluded_depth = u16::MAX;
            let mut matched_depth = u16::MAX;
            for (i, e) in entries.iter().enumerate() {
                if e.depth <= excluded_depth {
                    excluded_depth = u16::MAX;
                }
                if e.depth <= matched_depth {
                    matched_depth = u16::MAX;
                }
                if self.filter.level == Level::Failed
                    && e.kind == Kind::Test
                    && e.status != Status::Fail
                {
                    excluded_depth = e.depth;
                }
                if e.depth >= excluded_depth {
                    continue;
                }
                keep[i] = e.depth > matched_depth;
                if self.filter.accepts(*e, entries)
                    && (self.filter.query.is_empty() || self.found.get(i) == Some(&true))
                {
                    self.hits.push(i as Id);
                    keep[i] = true;
                    if self.filter.level == Level::All
                        && matches!(e.kind, Kind::Test | Kind::Keyword)
                    {
                        matched_depth = matched_depth.min(e.depth);
                    }
                }
            }
        }
        if filtering || self.expansion == Expansion::Default {
            for (i, e) in entries.iter().enumerate().rev() {
                if self.expansion == Expansion::Default
                    && !filtering
                    && (e.status.failed() || (e.depth == 0 && e.kind == Kind::Suite))
                {
                    self.expanded[i] = true;
                }
                if e.parent != ROOT {
                    let p = e.parent as usize;
                    if filtering && keep[i] {
                        keep[p] = true;
                        self.expanded[p] = self.expansion != Expansion::None;
                    } else if self.expansion == Expansion::Default && self.expanded[i] {
                        self.expanded[p] = true;
                    }
                }
            }
            if filtering && self.selected.is_none() && !self.hits.is_empty() {
                self.selected = self.hits.first().copied();
                self.jump = true;
            }
        }
        for (&id, &open) in &self.overrides {
            self.expanded[id as usize] = open;
        }
        if self.following
            && let Some(id) = self.selected
        {
            for p in ancestors(entries, id).skip(1) {
                self.expanded[p as usize] = true;
            }
        }
        let mut hidden_below = u16::MAX;
        for (i, e) in entries.iter().enumerate() {
            if e.depth > hidden_below || !keep[i] {
                continue;
            }
            self.visible.push(i as Id);
            hidden_below = if self.expanded[i] { u16::MAX } else { e.depth };
        }
    }
}

impl Session {
    /// Incremental full-body search. A new filter immediately supersedes an
    /// earlier scan. The worker calls this repeatedly between poll turns.
    pub fn search_step(&mut self, limit: usize) -> Result<bool> {
        let Some(src) = &mut self.source else {
            return Ok(false);
        };
        let index = &mut src.parser.index;
        let tree = &mut self.tree;
        if tree.filter.query.is_empty() {
            return Ok(false);
        }
        let start = tree.found.len();
        let end = start.saturating_add(limit.max(1)).min(index.entries.len());
        let check = |index: &mut index::Index, id: Id, bytes: &mut usize| -> Result<bool> {
            let entry = index.entries[id as usize];
            if !tree.filter.in_scope(entry.kind) {
                return Ok(false);
            }
            let node = index.read(id)?;
            *bytes += node.name.len()
                + node.args.len()
                + node.details.len()
                + node.reason.len()
                + node.source.len();
            if tree.filter.scope == Scope::Message {
                return Ok(node.name.to_lowercase().contains(&tree.filter.query));
            }
            Ok(node.matches(&tree.filter.query)
                || entry
                    .status
                    .label()
                    .to_lowercase()
                    .contains(&tree.filter.query))
        };
        // A closing node may have gained a reason, status or additional
        // arguments after its first scan. Only recheck already scanned ids.
        let mut bytes = 0;
        for id in tree.pending.drain(..) {
            tree.found[id as usize] = check(index, id, &mut bytes)?;
            tree.dirty = true;
        }
        for i in start..end {
            tree.found.push(check(index, i as Id, &mut bytes)?);
            tree.dirty = true;
            // A page of 4096 long messages can otherwise occupy the worker
            // for seconds, delaying polling and cancellation.
            if bytes >= 8 << 20 {
                break;
            }
        }
        tree.pending.extend(
            index
                .open
                .keys()
                .copied()
                .filter(|&id| (id as usize) < tree.found.len()),
        );
        Ok(tree.found.len() < index.entries.len())
    }

    pub fn action(&mut self, action: Action) {
        let index = self.source.as_ref().map(|s| &s.parser.index);
        let entries = index.map_or(&[][..], |i| i.entries.as_slice());
        let tree = &mut self.tree;
        let count = entries.len();
        tree.rebuild(entries);
        tree.pause(entries);
        tree.dirty = true;
        match action {
            Action::Toggle(id) if (id as usize) < count => {
                tree.overrides.insert(id, !tree.expanded[id as usize]);
                tree.selected = Some(id);
            }
            Action::Locate(id) | Action::Parent(id) if (id as usize) < count => {
                let parent = entries[id as usize].parent;
                let target = if matches!(action, Action::Parent(_)) && parent != ROOT {
                    parent
                } else {
                    id
                };
                tree.clear_filter();
                tree.reveal(entries, target);
            }
            Action::Subtree(id) | Action::CollapseSiblings(id) if (id as usize) < count => {
                let e = entries[id as usize];
                if matches!(action, Action::Subtree(_)) {
                    for (i, item) in entries.iter().enumerate().skip(id as usize) {
                        if i > id as usize && item.depth <= e.depth {
                            break;
                        }
                        if item.kind != Kind::Message {
                            tree.overrides.insert(i as Id, true);
                        }
                    }
                } else {
                    for (i, item) in entries.iter().enumerate() {
                        if item.parent == e.parent && i as Id != id && item.kind != Kind::Message {
                            tree.overrides.insert(i as Id, false);
                        }
                    }
                }
                tree.reveal(entries, id);
            }
            Action::Follow(true) => {
                tree.clear_filter();
                tree.following = true;
                tree.selected = count.checked_sub(1).map(|i| i as Id);
                tree.jump = true;
            }
            Action::Expand(mode) => {
                tree.expansion = mode;
                tree.overrides.clear();
                tree.selected = None;
                tree.jump = true;
            }
            Action::Filter(mut filter) => {
                filter.query = filter.query.trim().to_lowercase();
                tree.clear_filter();
                tree.filter = filter;
                tree.expansion = Expansion::Default;
                tree.overrides.clear();
                tree.selected = None;
                tree.jump = true;
            }
            Action::Context => {
                tree.clear_filter();
                if let Some(id) = tree.selected {
                    tree.reveal(entries, id);
                }
            }
            Action::Step(back) if !tree.hits.is_empty() => {
                let n = tree.hits.len();
                let current = tree
                    .selected
                    .and_then(|id| tree.hits.binary_search(&id).ok());
                let next = if back {
                    (current.unwrap_or(0) + n - 1) % n
                } else {
                    current.map_or(0, |i| (i + 1) % n)
                };
                tree.reveal(entries, tree.hits[next]);
            }
            _ => (),
        }
    }

    pub fn page(&mut self, top: usize, size: usize) -> Result<Page> {
        let Some(src) = &mut self.source else {
            return Ok(Page {
                filter: self.tree.filter.clone(),
                ..Default::default()
            });
        };
        let index = &mut src.parser.index;
        let tree = &mut self.tree;
        tree.rebuild(&index.entries);
        let total = tree.visible.len();
        let target = std::mem::take(&mut tree.jump).then(|| {
            tree.selected
                .and_then(|id| tree.visible.binary_search(&id).ok())
                .unwrap_or(0)
        });
        let start = target
            .unwrap_or(top)
            .saturating_sub(size / 3)
            .min(total.saturating_sub(size));
        let mut rows = Vec::new();
        for &id in tree.visible.iter().skip(start).take(size) {
            let entry = index.entries[id as usize];
            let mut node = index.read(id)?;
            let expandable = index
                .entries
                .get(id as usize + 1)
                .is_some_and(|e| e.parent == id);
            for field in [&mut node.name, &mut node.args, &mut node.reason] {
                let at = if field.len() > 96 && !tree.filter.query.is_empty() {
                    field.to_lowercase().find(&tree.filter.query).unwrap_or(0)
                } else {
                    0
                };
                let from = field.floor_char_boundary(at.saturating_sub(28).min(field.len()));
                let to = field.floor_char_boundary((from + 1024).min(field.len()));
                let mut snippet = field[from..to].replace(['\r', '\n', '\t'], " ");
                if from > 0 {
                    snippet.insert(0, '…');
                }
                if to < field.len() {
                    snippet.push('…');
                }
                *field = snippet;
            }
            node.details = String::new();
            node.source = String::new();
            node.line = String::new();
            rows.push(Row {
                id,
                depth: entry.depth,
                kind: entry.kind,
                status: entry.status,
                matched: tree.hits.binary_search(&id).is_ok(),
                expandable,
                expanded: expandable && tree.expanded[id as usize],
                node,
            });
        }
        let bookmark = if tree.user_control && !tree.following && self.info.error.is_none() {
            let anchor = tree
                .visible
                .get(target.unwrap_or(top))
                .copied()
                .or(tree.selected);
            anchor.map(|anchor| Bookmark {
                length: self.info.consumed,
                digest: src.hash.clone().finalize().into(),
                anchor,
            })
        } else {
            None
        };
        Ok(Page {
            start,
            total,
            rows,
            target,
            bookmark,
            selected: tree.selected,
            following: tree.following,
            unread: if tree.following {
                0
            } else {
                index.entries.len().saturating_sub(tree.paused_at)
            },
            matches: tree.hits.len(),
            position: tree
                .selected
                .and_then(|id| tree.hits.binary_search(&id).ok())
                .map_or(0, |i| i + 1),
            searching: !tree.filter.query.is_empty() && tree.found.len() < index.entries.len(),
            filter: tree.filter.clone(),
        })
    }

    pub fn detail(&mut self, id: Id) -> Result<Detail> {
        let src = self.source.as_mut().context("等待文件")?;
        let index = &mut src.parser.index;
        let mut node = index.read(id)?;
        let status = index.entries[id as usize].status;
        let mut path = Vec::new();
        let mut location = node.source.clone();
        let mut reason = node.reason.clone();
        if status == Status::Fail && reason.is_empty() {
            let depth = index.entries[id as usize].depth;
            let mut skip = u16::MAX;
            for child in id as usize + 1..index.entries.len() {
                let entry = index.entries[child];
                if entry.depth <= depth {
                    break;
                }
                if entry.depth > skip {
                    continue;
                }
                skip = u16::MAX;
                if !entry.status.failed() {
                    skip = entry.depth;
                    continue;
                }
                let n = index.read(child as Id)?;
                reason = if entry.kind == Kind::Message {
                    n.name
                } else {
                    n.reason
                };
                if !reason.is_empty() {
                    break;
                }
            }
        }
        let mut test = String::new();
        let mut line = node.line.clone();
        for parent in ancestors(&index.entries, id).skip(1).collect::<Vec<_>>() {
            let n = index.read(parent)?;
            if index.entries[parent as usize].kind == Kind::Test {
                test.clone_from(&n.name);
            }
            if location.is_empty() {
                location = n.source;
            }
            if line.is_empty() {
                line = n.line;
            }
            if reason.is_empty() {
                reason = n.reason;
            }
            if let Some((state, msg)) = src.parser.fixtures.get(&parent)
                && index.entries[id as usize].kind == Kind::Test
            {
                crate::teardown::apply(&mut String::new(), &mut node.reason, state.label(), msg);
                reason.clone_from(&node.reason);
            }
            path.push(if n.name.is_empty() { n.label } else { n.name });
        }
        path.reverse();
        if !line.is_empty() {
            location = format!("{location}:{line}");
        }
        node.source = location;
        let mut parts = [&test, &node.name, &reason, &node.source]
            .into_iter()
            .map(String::as_str)
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>();
        parts.dedup();
        let failure = parts.join("\n");
        Ok(Detail {
            path,
            node,
            status,
            failure,
        })
    }
}
