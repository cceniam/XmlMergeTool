//! The checkboxes drive merge/Excel. Table selection is transient and scopes
//! context actions. A row index from the viewport is never a candidate ID.
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::Arc,
};
use xml_merge_core::Batch;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Field {
    Check,
    Path,
    Status,
    Default,
    Conflict,
    Time,
    File,
}

impl Field {
    pub const ALL: [Self; 7] = [
        Self::Check,
        Self::Path,
        Self::Status,
        Self::Default,
        Self::Conflict,
        Self::Time,
        Self::File,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::Check => "勾选",
            Self::Path => "测试套件路径",
            Self::Status => "状态",
            Self::Default => "默认推荐",
            Self::Conflict => "冲突组大小",
            Self::Time => "开始时间",
            Self::File => "来源文件",
        }
    }
    pub fn width(self) -> f32 {
        match self {
            Self::Check => 52.,
            Self::Path => 399.,
            Self::Status => 108.,
            Self::Default => 108.,
            Self::Conflict => 120.,
            Self::Time => 182.,
            Self::File => 236.,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ColumnSpec {
    pub field: Field,
    pub width: f32,
    pub visible: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Columns(pub Vec<ColumnSpec>);
impl Default for Columns {
    fn default() -> Self {
        Self(
            Field::ALL
                .iter()
                .map(|&field| ColumnSpec {
                    field,
                    width: field.width(),
                    visible: true,
                })
                .collect(),
        )
    }
}
impl Columns {
    pub fn validate(&mut self) {
        if self.0.len() != Field::ALL.len()
            || Field::ALL
                .iter()
                .any(|f| !self.0.iter().any(|c| c.field == *f))
            || self.0[0].field != Field::Check
        {
            *self = Self::default();
        }
        for col in &mut self.0 {
            col.width = col.width.clamp(48., 1400.);
            if matches!(col.field, Field::Check | Field::Path) {
                col.visible = true;
            }
        }
    }
    pub fn visible(&self) -> impl Iterator<Item = &ColumnSpec> {
        self.0.iter().filter(|c| c.visible)
    }
    pub fn reorder(&mut self, from: usize, to: usize) {
        let positions: Vec<_> = self
            .0
            .iter()
            .enumerate()
            .filter_map(|(i, c)| c.visible.then_some(i))
            .collect();
        if from == 0 || to == 0 || from == to {
            return;
        }
        if let (Some(&from), Some(&to)) = (positions.get(from), positions.get(to)) {
            let col = self.0.remove(from);
            self.0.insert(to, col);
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Row {
    Group(usize),
    Candidate(usize),
}
impl Row {
    pub fn key(self) -> u64 {
        match self {
            Self::Group(i) => 2 * i as u64 + 1,
            Self::Candidate(i) => 2 * i as u64,
        }
    }
    pub fn candidate(self) -> Option<usize> {
        match self {
            Self::Candidate(i) => Some(i),
            Self::Group(_) => None,
        }
    }
}

pub struct Group {
    pub name: String,
    pub depth: usize,
    pub members: Vec<usize>,
    pub checked: usize,
    pub collapsed: bool,
}
#[derive(Default, Clone)]
pub struct Filters {
    pub query: String,
    pub status: Option<&'static str>,
    pub conflicts: bool,
    pub checked: bool,
}

#[derive(Default)]
pub struct Review {
    pub batch: Arc<Batch>,
    pub tree: bool,
    pub filters: Filters,
    pub checked: Vec<bool>,
    pub recommended: Vec<bool>,
    pub conflicts: Vec<usize>,
    pub rows: Vec<Row>,
    pub filtered: Vec<usize>,
    pub groups: Vec<Group>,
    pub count: usize,
    pub status_counts: [usize; 3],
    pub sort: Option<(Field, bool)>,
    routes: Vec<Vec<usize>>,
    tree_order: Vec<usize>,
    terms: Vec<String>,
    paths: Vec<String>,
    filenames: Vec<String>,
    matches: Vec<bool>,
}
impl Review {
    pub fn new(batch: Arc<Batch>, tree: bool) -> Self {
        let candidates = &batch.candidates;
        let n = candidates.len();
        let mut defaults = vec![false; n];
        for i in batch.recommended() {
            defaults[i] = true;
        }
        let mut sizes = HashMap::new();
        let mut groups: Vec<Group> = Vec::new();
        let mut keys: HashMap<&[String], usize> = HashMap::new();
        let mut routes = Vec::with_capacity(n);
        let mut terms = Vec::with_capacity(n);
        let mut paths = Vec::with_capacity(n);
        let mut filenames = Vec::with_capacity(n);
        let mut status_counts = [0; 3];
        for (i, c) in candidates.iter().enumerate() {
            *sizes.entry(&c.suite_path_parts).or_insert(0usize) += 1;
            let mut route = Vec::new();
            for (depth, part) in c.suite_path_parts.iter().enumerate() {
                let key = &c.suite_path_parts[..=depth];
                let id = *keys.entry(key).or_insert_with(|| {
                    groups.push(Group {
                        name: part.clone(),
                        depth,
                        members: Vec::new(),
                        checked: 0,
                        collapsed: false,
                    });
                    groups.len() - 1
                });
                groups[id].members.push(i);
                route.push(id);
            }
            routes.push(route);
            let path = c.suite_path.to_lowercase();
            let filename = c.file_name.to_lowercase();
            terms.push(format!("{path} {filename}"));
            paths.push(path);
            filenames.push(filename);
            if let Some(pos) = ["PASS", "FAIL", "SKIP"].iter().position(|v| *v == c.status) {
                status_counts[pos] += 1;
            }
        }
        let conflicts = candidates
            .iter()
            .map(|c| sizes[&c.suite_path_parts])
            .collect();
        let mut tree_order: Vec<_> = (0..n).collect();
        // Compare segments, keeping distinct paths contiguous even when a name contains " / ".
        let names: Vec<_> = groups.iter().map(|g| g.name.to_lowercase()).collect();
        tree_order.sort_by(|&a, &b| {
            let key = |i: usize| routes[i].iter().map(|&k| (&names[k], k));
            key(a)
                .cmp(key(b))
                .then_with(|| filenames[a].cmp(&filenames[b]))
                .then_with(|| candidates[a].candidate_id.cmp(&candidates[b].candidate_id))
        });
        let mut state = Self {
            batch,
            tree,
            groups,
            routes,
            terms,
            filenames,
            paths,
            status_counts,
            conflicts,
            tree_order,
            checked: defaults.clone(),
            recommended: defaults,
            matches: vec![false; n],
            ..Self::default()
        };
        state.rebuild();
        state
    }
    pub fn depth(&self, row: Row) -> usize {
        match row {
            Row::Group(g) => self.groups[g].depth,
            Row::Candidate(i) if self.tree => self.routes[i].len(),
            _ => 0,
        }
    }
    pub fn checks(&self, row: Row) -> (bool, bool) {
        match row {
            Row::Candidate(i) => (self.checked[i], false),
            Row::Group(i) => {
                let g = &self.groups[i];
                (
                    g.checked == g.members.len(),
                    g.checked != 0 && g.checked < g.members.len(),
                )
            }
        }
    }
    pub fn selected(&self) -> Vec<usize> {
        self.checked
            .iter()
            .enumerate()
            .filter_map(|(i, &on)| on.then_some(i))
            .collect()
    }
    pub fn set_checked(&mut self, indices: &[usize], yes: bool) {
        for &i in indices {
            self.checked[i] = yes;
        }
        self.rebuild();
    }
    pub fn check_row(&mut self, row: Row, yes: bool) {
        match row {
            Row::Candidate(i) => self.checked[i] = yes,
            Row::Group(g) => {
                for &i in &self.groups[g].members {
                    self.checked[i] = yes;
                }
            }
        }
        self.rebuild();
    }
    pub fn check_filtered(&mut self, on: Option<bool>) {
        for &i in &self.filtered {
            self.checked[i] = on.unwrap_or(!self.checked[i]);
        }
        self.rebuild();
    }
    pub fn restore(&mut self) {
        self.checked.clone_from(&self.recommended);
        self.rebuild();
    }
    pub fn expand(&mut self, yes: bool) {
        for g in &mut self.groups {
            g.collapsed = !yes;
        }
        self.rebuild();
    }
    pub fn toggle(&mut self, g: usize) {
        self.groups[g].collapsed = !self.groups[g].collapsed;
        self.rebuild();
    }
    pub fn rebuild(&mut self) {
        self.filtered.clear();
        self.rows.clear();
        self.count = self.checked.iter().filter(|on| **on).count();
        for g in &mut self.groups {
            g.checked = g.members.iter().filter(|&&i| self.checked[i]).count();
        }
        for (i, c) in self.batch.candidates.iter().enumerate() {
            let f = &self.filters;
            let ok = (!f.checked || self.checked[i])
                && (!f.conflicts || self.conflicts[i] > 1)
                && f.status.is_none_or(|v| v == c.status)
                && (f.query.is_empty() || self.terms[i].contains(&f.query));
            self.matches[i] = ok;
            if ok {
                self.filtered.push(i);
            }
        }
        if self.tree {
            let mut seen = vec![false; self.groups.len()];
            'candidate: for &i in &self.tree_order {
                if !self.matches[i] {
                    continue;
                }
                for &g in &self.routes[i] {
                    if !seen[g] {
                        self.rows.push(Row::Group(g));
                        seen[g] = true;
                    }
                    if self.groups[g].collapsed {
                        continue 'candidate;
                    }
                }
                self.rows.push(Row::Candidate(i));
            }
        } else {
            let (field, reverse) = self.sort.unwrap_or((Field::Path, false));
            let items = &self.batch.candidates;
            let mut indices = self.filtered.clone();
            indices.sort_by(|&a, &b| {
                let cmp = match field {
                    Field::Check => self.checked[a].cmp(&self.checked[b]),
                    Field::Path => self.paths[a].cmp(&self.paths[b]),
                    Field::Default => self.recommended[a].cmp(&self.recommended[b]),
                    Field::Conflict => self.conflicts[a].cmp(&self.conflicts[b]),
                    Field::Time => items[a].suite_starttime.cmp(&items[b].suite_starttime),
                    Field::Status => items[a].status.cmp(&items[b].status),
                    Field::File => self.filenames[a].cmp(&self.filenames[b]),
                };
                if reverse { cmp.reverse() } else { cmp }
            });
            self.rows.extend(indices.into_iter().map(Row::Candidate));
        }
    }
    pub fn context(&self, clicked: usize, highlighted: &[usize]) -> Vec<usize> {
        let rows = if highlighted.contains(&clicked) {
            highlighted
        } else {
            std::slice::from_ref(&clicked)
        };
        let mut chosen = vec![false; self.checked.len()];
        for &row in rows {
            match self.rows.get(row) {
                Some(Row::Candidate(i)) => chosen[*i] = true,
                Some(Row::Group(g)) => {
                    for &i in &self.groups[*g].members {
                        chosen[i] = self.matches[i];
                    }
                }
                None => (),
            }
        }
        chosen
            .into_iter()
            .enumerate()
            .filter_map(|(i, on)| on.then_some(i))
            .collect()
    }
}

pub fn append(active: &[PathBuf], incoming: &[PathBuf]) -> Vec<PathBuf> {
    let mut seen = HashSet::new();
    let added: Vec<_> = incoming
        .iter()
        .filter(|p| p.is_file() && p.extension().is_some_and(|s| s.eq_ignore_ascii_case("xml")))
        .filter_map(|p| std::path::absolute(p).ok())
        .filter(|p| seen.insert(p.clone()))
        .collect();
    if added.is_empty() {
        return Vec::new();
    }
    active
        .iter()
        .filter(|p| !seen.contains(*p))
        .cloned()
        .chain(added)
        .collect()
}
pub fn safe_name(name: &str) -> String {
    let s = name.replace(|c: char| c.is_control() || "<>:\"/\\|?*".contains(c), "_");
    let mut s: String = s.trim_matches([' ', '.']).chars().take(120).collect();
    let prefix = s.split('.').next().unwrap_or("").to_ascii_uppercase();
    if s.is_empty() {
        return "suite".into();
    }
    if matches!(prefix.as_str(), "CON" | "NUL" | "AUX" | "PRN")
        || ((prefix.starts_with("COM") || prefix.starts_with("LPT"))
            && prefix.len() == 4
            && matches!(prefix.as_bytes()[3], b'1'..=b'9'))
    {
        s.insert(0, '_');
    }
    s
}
pub fn with_extension(path: &Path, extension: &str) -> PathBuf {
    if path
        .extension()
        .is_some_and(|s| s.eq_ignore_ascii_case(extension))
    {
        return path.to_owned();
    }
    let mut out = path.to_owned();
    out.set_extension(extension);
    out
}
pub use xml_merge_core::time_label;
