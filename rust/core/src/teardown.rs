use crate::xml::{attr, attr_opt, child, elements, keyword_type, text};
use anyhow::{Result, ensure};
use roxmltree::{Node, NodeId};
use std::collections::HashMap;

pub(crate) fn generated_by_robot(generator: &str) -> bool {
    generator
        .split_whitespace()
        .next()
        .is_some_and(|s| s.eq_ignore_ascii_case("robot"))
}

#[derive(Default)]
pub(crate) struct Verdict {
    failed: bool,
    passed: bool,
    changed: bool,
}
impl Verdict {
    pub fn add(&mut self, status: &str) {
        self.failed |= !matches!(status, "PASS" | "SKIP");
        self.passed |= status == "PASS";
    }
    pub fn status(&self) -> &'static str {
        if self.failed {
            "FAIL"
        } else if self.passed {
            "PASS"
        } else {
            "SKIP"
        }
    }
}

pub(crate) fn apply(status: &mut String, message: &mut String, outcome: &str, reason: &str) {
    match outcome {
        "FAIL" => {
            if status != "SKIP" {
                *status = "FAIL".into();
            }
            message.push_str(if message.is_empty() {
                "Parent suite teardown failed:\n"
            } else {
                "\n\nAlso parent suite teardown failed:\n"
            });
            message.push_str(reason);
        }
        "SKIP" => {
            *status = "SKIP".into();
            let previous = std::mem::take(message);
            *message = format!("Skipped in parent suite teardown:\n{reason}");
            if !previous.is_empty() {
                message.push_str("\n\nEarlier message:\n");
                message.push_str(&previous);
            }
        }
        _ => {}
    }
}

/// A suite has one teardown. Reconfiguring it updates the status when
/// supplied and the message only when the status element has text.
fn teardown(nodes: &[Node<'_, '_>], include_keywords: bool) -> Option<(String, String)> {
    let mut outcome = None;
    let mut message = String::new();
    let mut after_tests = false;
    for n in nodes.iter().flat_map(|&n| elements(n)) {
        if n.has_tag_name("suite") || n.has_tag_name("test") {
            after_tests = true;
        } else if n.has_tag_name("kw") {
            // In report-only mode Rebot omits non-teardown keywords
            // before the suite handler can create an implicit fixture.
            if !include_keywords && attr(n, "type") != "TEARDOWN" {
                continue;
            }
            let role = keyword_type(n);
            if role == "KEYWORD" && after_tests {
                // A listener keyword creates an implicit, passing teardown.
                outcome.get_or_insert("PASS");
            } else if role == "TEARDOWN" {
                // A newly created, interrupted fixture defaults to FAIL.
                outcome.get_or_insert("FAIL");
                for status in elements(n).filter(|s| s.has_tag_name("status")) {
                    outcome = Some(attr_opt(status, "status").unwrap_or("FAIL"));
                    let reason = text(status);
                    if !reason.is_empty() {
                        message = reason;
                    }
                }
            }
        }
    }
    outcome
        .filter(|s| matches!(*s, "FAIL" | "SKIP"))
        .map(|s| (s.to_owned(), message))
}

#[derive(Default)]
pub(crate) struct Resolved {
    pub suites: HashMap<NodeId, &'static str>,
    pub tests: HashMap<NodeId, (String, String)>,
}
impl Resolved {
    /// Resolve on each source's original ancestor chain before selection.
    /// Synthetic parents in a merge must never propagate between runs.
    pub fn for_root(root: Node<'_, '_>) -> Result<Self> {
        let mut resolved = Self::default();
        if generated_by_robot(attr(root, "generator")) {
            for n in elements(root).filter(|n| n.has_tag_name("suite")) {
                resolved.suite(&[n], &mut Vec::new(), 0, true)?;
            }
        }
        Ok(resolved)
    }

    /// Rebot's XML reader populates one logical result.suite from all
    /// top-level suites in a single report input, before removing keywords.
    pub fn for_report(
        root: Node<'_, '_>,
        suites: &[Node<'_, '_>],
        include_keywords: bool,
    ) -> Result<Self> {
        let mut resolved = Self::default();
        if generated_by_robot(attr(root, "generator")) {
            resolved.suite(suites, &mut Vec::new(), 0, include_keywords)?;
        }
        Ok(resolved)
    }

    fn suite(
        &mut self,
        suites: &[Node<'_, '_>],
        fixtures: &mut Vec<(String, String)>,
        depth: usize,
        include_keywords: bool,
    ) -> Result<Verdict> {
        ensure!(depth < 512, "XML 套件嵌套超过 512 层");
        let start = fixtures.len();
        if let Some(effect) = teardown(suites, include_keywords) {
            fixtures.push(effect);
        }
        let mut verdict = Verdict::default();
        for n in suites.iter().flat_map(|&n| elements(n)) {
            if n.has_tag_name("suite") {
                let nested = self.suite(&[n], fixtures, depth + 1, include_keywords)?;
                verdict.failed |= nested.failed;
                verdict.passed |= nested.passed;
                verdict.changed |= nested.changed;
            } else if n.has_tag_name("test") {
                let status = child(n, "status");
                let value = status.and_then(|s| attr_opt(s, "status")).unwrap_or("FAIL");
                if fixtures.is_empty() {
                    verdict.add(value);
                } else {
                    let mut value = value.to_owned();
                    let mut message = status.map(text).unwrap_or_default();
                    for (state, reason) in fixtures.iter().rev() {
                        apply(&mut value, &mut message, state, reason);
                    }
                    verdict.add(&value);
                    verdict.changed = true;
                    self.tests.insert(n.id(), (value, message));
                }
            }
        }
        if verdict.changed {
            for suite in suites {
                self.suites.insert(suite.id(), verdict.status());
            }
        }
        fixtures.truncate(start);
        Ok(verdict)
    }
}
