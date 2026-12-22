use crate::xml::{attr, child, elements, text};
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

/// Resolve fixtures on the original ancestor chain. Synthetic parents may
/// contain children from different runs and cannot own a common teardown.
#[derive(Default)]
pub(crate) struct Resolved {
    pub suites: HashMap<NodeId, &'static str>,
    pub tests: HashMap<NodeId, (String, String)>,
}
impl Resolved {
    pub fn for_root(root: Node<'_, '_>) -> Result<Self> {
        let mut resolved = Self::default();
        if generated_by_robot(attr(root, "generator")) {
            for n in elements(root).filter(|n| n.has_tag_name("suite")) {
                resolved.suite(n, &mut Vec::new(), 0)?;
            }
        }
        Ok(resolved)
    }

    fn suite(
        &mut self,
        suite: Node<'_, '_>,
        fixtures: &mut Vec<(String, String)>,
        depth: usize,
    ) -> Result<Verdict> {
        ensure!(depth < 512, "XML 套件嵌套超过 512 层");
        let start = fixtures.len();
        for kw in elements(suite).filter(|n| {
            n.has_tag_name("kw") && attr(*n, "type") == "TEARDOWN" && !attr(*n, "name").is_empty()
        }) {
            // RF treats a named but interrupted teardown without a final
            // status as a failure. Its message may legitimately be empty.
            let status_node = child(kw, "status");
            let state = status_node
                .and_then(|s| s.attribute("status"))
                .unwrap_or("FAIL");
            if matches!(state, "FAIL" | "SKIP") {
                fixtures.push((state.to_owned(), status_node.map(text).unwrap_or_default()));
            }
        }
        let mut verdict = Verdict::default();
        for n in elements(suite) {
            if n.has_tag_name("suite") {
                let nested = self.suite(n, fixtures, depth + 1)?;
                verdict.failed |= nested.failed;
                verdict.passed |= nested.passed;
                verdict.changed |= nested.changed;
            } else if n.has_tag_name("test") {
                let status = child(n, "status");
                let value = status.and_then(|s| s.attribute("status")).unwrap_or("FAIL");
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
            self.suites.insert(suite.id(), verdict.status());
        }
        fixtures.truncate(start);
        Ok(verdict)
    }
}
