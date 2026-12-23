//! Only materialize the suite hierarchy. Test bodies, fixture/keyword subtrees,
//! metadata and extensions are copied as original XML, not reconstructed from
//! the smaller HTML report model.
use crate::candidates::{Candidate, suite_name};
use crate::teardown::{Resolved, generated_by_robot};
use crate::xml::{
    attr, attr_opt, child, elements, escape, escaped_attr, namespaces, text, with_source,
};
use anyhow::{Context, Result, ensure};
use roxmltree::{Node, NodeId};
use std::{
    collections::{HashMap, HashSet},
    io::Write,
    path::Path,
};

const GENERATOR: &str = "Robotframework-XMLMergeTool";
#[derive(Default)]
struct SuiteIndex<'a, 's> {
    by_path: HashMap<Vec<String>, Vec<Node<'a, 's>>>,
    by_id: HashMap<(String, Vec<String>), Node<'a, 's>>,
}
impl<'a, 's> SuiteIndex<'a, 's> {
    fn visit(&mut self, n: Node<'a, 's>, path: &mut Vec<String>) -> Result<()> {
        ensure!(path.len() <= 512, "XML 套件嵌套超过 512 层");
        for suite in elements(n).filter(|n| n.has_tag_name("suite")) {
            path.push(suite_name(suite).to_owned());
            if child(suite, "test").is_some() {
                if let Some(id) = attr_opt(suite, "id").filter(|s| !s.is_empty()) {
                    self.by_id
                        .entry((id.to_owned(), path.clone()))
                        .or_insert(suite);
                }
                self.by_path.entry(path.clone()).or_default().push(suite);
            }
            self.visit(suite, path)?;
            path.pop();
        }
        Ok(())
    }
    fn get(&self, c: &Candidate) -> Result<Node<'a, 's>> {
        let by_id = c
            .suite_id
            .as_ref()
            .and_then(|id| self.by_id.get(&(id.clone(), c.suite_path_parts.clone())));
        by_id
            .or_else(|| self.by_path.get(&c.suite_path_parts)?.get(c.occurrence))
            .copied()
            .with_context(|| {
                format!(
                    "未能在 {} 中定位套件 {}",
                    c.file_path.display(),
                    c.suite_path
                )
            })
    }
}

fn attributes(n: Node<'_, '_>, omit: &str) -> String {
    let mut out = String::new();
    namespaces(
        n,
        &mut out,
        n.has_tag_name("suite") || n.has_tag_name("msg"),
    );
    let source = n.document().input_text();
    for a in n
        .attributes()
        .filter(|a| a.name() != omit || a.namespace().is_some())
    {
        out.push(' ');
        out.push_str(&source[a.range()]);
    }
    out
}

fn raw(n: Node<'_, '_>) -> String {
    if n.is_text() {
        // A single parsed text node can span adjacent CDATA and text tokens.
        return escape(n.text().unwrap_or_default()).replace('\r', "&#13;");
    }
    n.document().input_text()[n.range()].to_owned()
}

fn status(node: Option<Node<'_, '_>>, state: &str, message: &str) -> String {
    let attrs = node.map(|n| attributes(n, "status")).unwrap_or_default();
    format!(
        "<status{attrs} status=\"{}\">{}</status>",
        escaped_attr(state),
        escape(message)
    )
}
fn test_content(test: Node<'_, '_>, resolved: &Resolved) -> String {
    let mut out = attributes(test, "id");
    out.push('>');
    let applied = resolved.tests.get(&test.id());
    let mut seen = false;
    for n in test.children() {
        if let Some((state, message)) = applied.filter(|_| n.has_tag_name("status")) {
            out.push_str(&status(Some(n), state, message));
            seen = true;
        } else if n.is_text() {
            out.push_str(&raw(n));
        } else {
            out.push_str(&n.document().input_text()[n.range()]);
        }
    }
    if let Some((state, message)) = applied.filter(|_| !seen) {
        out.push_str(&status(None, state, message));
    }
    out.push_str("</test>");
    out
}

enum Part {
    Suite(Branch),
    Test(String),
    Raw(String),
}
#[derive(Default)]
struct Branch {
    name: String,
    attrs: String,
    parts: Vec<Part>,
    // Match the first child in document order, including already copied
    // suite subtrees when the user selected both a parent and its child.
    children: HashMap<String, usize>,
}
impl Branch {
    fn push(&mut self, suite: Self) {
        self.children
            .entry(suite.name.clone())
            .or_insert(self.parts.len());
        self.parts.push(Part::Suite(suite));
    }
    fn parent(&mut self, parts: &[String]) -> &mut Self {
        let mut current = self;
        for part in parts {
            if !current.children.contains_key(part) {
                current.push(Self {
                    name: part.clone(),
                    attrs: format!(" name=\"{}\"", escaped_attr(part)),
                    ..Self::default()
                });
            }
            let index = current.children[part];
            let Part::Suite(next) = &mut current.parts[index] else {
                unreachable!()
            };
            current = next;
        }
        current
    }
    fn copy(suite: Node<'_, '_>, resolved: &Resolved) -> Self {
        let mut out = Self {
            name: suite_name(suite).to_owned(),
            attrs: attributes(suite, "id"),
            ..Self::default()
        };
        let applied = resolved.suites.get(&suite.id());
        let mut seen = false;
        for n in suite.children() {
            if n.has_tag_name("suite") {
                out.push(Self::copy(n, resolved));
            } else if n.has_tag_name("test") {
                out.parts.push(Part::Test(test_content(n, resolved)));
            } else if let Some(state) = applied.filter(|_| n.has_tag_name("status")) {
                out.parts.push(Part::Raw(status(Some(n), state, &text(n))));
                seen = true;
            } else {
                out.parts.push(Part::Raw(raw(n)));
            }
        }
        if let Some(state) = applied.filter(|_| !seen) {
            out.parts.push(Part::Raw(status(None, state, "")));
        }
        out
    }
    fn write(&self, out: &mut impl Write, prefix: &str) -> Result<()> {
        let (mut suites, mut tests) = (0, 0);
        for part in &self.parts {
            match part {
                Part::Suite(branch) => {
                    suites += 1;
                    let id = format!("{prefix}s{suites}");
                    write!(out, "<suite id=\"{id}\"{}>", branch.attrs)?;
                    branch.write(out, &format!("{id}-"))?;
                    out.write_all(b"</suite>")?;
                }
                Part::Test(content) => {
                    tests += 1;
                    write!(out, "<test id=\"{prefix}t{tests}\"{content}")?;
                }
                Part::Raw(xml) => out.write_all(xml.as_bytes())?,
            }
        }
        Ok(())
    }
}

fn message_key(n: Node<'_, '_>) -> (String, String, String) {
    (
        attr(n, "level").into(),
        attr(n, "timestamp").into(),
        text(n),
    )
}

fn errors(root: Node<'_, '_>, chosen: &HashSet<NodeId>, file: &str, out: &mut String) {
    let Some(errors) = child(root, "errors").filter(|n| child(*n, "msg").is_some()) else {
        return;
    };
    let mut counts = HashMap::new();
    for suite in elements(root).filter(|n| n.has_tag_name("suite")) {
        for msg in suite
            .descendants()
            .filter(|n| n.has_tag_name("msg") && matches!(attr(*n, "level"), "WARN" | "ERROR"))
        {
            let count = counts.entry(message_key(msg)).or_insert(0usize);
            if msg.ancestors().any(|n| chosen.contains(&n.id())) {
                *count += 1;
            }
        }
    }
    for msg in elements(errors).filter(|n| n.has_tag_name("msg")) {
        match counts.get_mut(&message_key(msg)) {
            Some(0) => continue,
            Some(count) => {
                *count -= 1;
                if msg.namespaces().len() == 0 {
                    out.push_str(&raw(msg));
                } else {
                    out.push_str(&format!("<msg{}>", attributes(msg, "")));
                    for c in msg.children() {
                        out.push_str(&raw(c));
                    }
                    out.push_str("</msg>");
                }
            }
            None => {
                let label = if matches!(attr(msg, "html"), "true" | "yes") {
                    escape(file).into_owned()
                } else {
                    file.to_owned()
                };
                out.push_str(&format!(
                    "<msg{}>{}</msg>",
                    attributes(msg, ""),
                    escape(&format!("[{label}] {}", text(msg)))
                ));
            }
        }
    }
}

pub(crate) fn write_merged(selected: &[&Candidate], mut out: impl Write) -> Result<()> {
    ensure!(!selected.is_empty(), "没有可合并的数据。");
    let mut by_file: HashMap<&Path, Vec<&Candidate>> = HashMap::new();
    let mut paths = Vec::new();
    for &c in selected {
        let group = by_file.entry(&c.file_path).or_default();
        if group.is_empty() {
            paths.push(c.file_path.as_path());
        }
        group.push(c);
    }
    let (mut generator, mut schema, mut rpa) =
        (GENERATOR.to_owned(), "4".to_owned(), "false".to_owned());
    let mut merged = Branch::default();
    let mut messages = String::new();
    for (i, path) in paths.iter().enumerate() {
        let group = &by_file[path];
        with_source(path, Some(group[0].digest), true, |root, _, _| {
            let resolved = Resolved::for_root(root)?;
            let source = if resolved.tests.is_empty() {
                attr(root, "generator")
            } else {
                GENERATOR
            };
            if i == 0 {
                if !source.is_empty() {
                    generator = source.to_owned();
                }
                if let Some(v) = attr_opt(root, "rpa").filter(|s| !s.is_empty()) {
                    rpa = v.into();
                }
                if let Some(v) = attr_opt(root, "schemaversion") {
                    schema = v.into();
                }
            } else if generated_by_robot(source) != generated_by_robot(&generator) {
                generator = GENERATOR.to_owned();
            }
            let mut index = SuiteIndex::default();
            index.visit(root, &mut Vec::new())?;
            let mut chosen = HashSet::new();
            for c in group {
                let suite = index.get(c)?;
                chosen.insert(suite.id());
                let parent = merged.parent(&c.suite_path_parts[..c.suite_path_parts.len() - 1]);
                parent.push(Branch::copy(suite, &resolved));
                if let Some(tail) = suite.tail() {
                    parent.parts.push(Part::Raw(escape(tail).into_owned()));
                }
            }
            errors(root, &chosen, &group[0].file_name, &mut messages);
            Ok(())
        })?;
    }
    writeln!(out, "<?xml version=\"1.0\" encoding=\"UTF-8\"?>")?;
    write!(
        out,
        "<robot generator=\"{}\" generated=\"{}\" rpa=\"{}\" schemaversion=\"{}\">",
        escaped_attr(&generator),
        chrono::Local::now().format("%Y%m%d %H:%M:%S%.3f"),
        escaped_attr(&rpa),
        schema
    )?;
    merged.write(&mut out, "")?;
    writeln!(out, "<statistics/><errors>{messages}</errors></robot>")?;
    out.flush()?;
    Ok(())
}
