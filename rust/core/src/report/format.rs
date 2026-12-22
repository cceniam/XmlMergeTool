//! Robot Framework 6.1.1 documentation and link syntax.
//! Delimiters are indexed in reverse so long unmatched markup stays linear.
use std::{
    borrow::Cow,
    fmt::Write,
    path::{Component, Path, PathBuf},
};

fn image(s: &str) -> bool {
    let lower = s.to_ascii_lowercase();
    lower.starts_with("data:image/")
        || [".jpg", ".jpeg", ".png", ".gif", ".bmp", ".svg"]
            .iter()
            .any(|ext| lower.ends_with(ext))
}
fn picture(src: &str, title: &str) -> String {
    let title = if title.is_empty() { src } else { title };
    format!(
        "<img src=\"{}\" title=\"{}\">",
        src.replace('"', "&quot;"),
        title.replace('"', "&quot;")
    )
}
fn anchor(href: &str, content: &str) -> String {
    format!(
        "<a href=\"{}\">{}</a>",
        href.replace('"', "&quot;"),
        if content.is_empty() { href } else { content }
    )
}
fn suffixes(b: &[u8], allowed: &[u8]) -> Vec<bool> {
    let mut suffix = vec![true; b.len() + 1];
    for i in (0..b.len()).rev() {
        suffix[i] = b[i] == b' ' || (allowed.contains(&b[i]) && suffix[i + 1]);
    }
    suffix
}
fn urls(input: &str, images: bool) -> String {
    if !input.contains("://") {
        return input.to_owned();
    }
    let b = input.as_bytes();
    let mut end_ok = suffixes(b, b")]}\"'.,!?:;|");
    for i in (0..b.len()).rev() {
        if b[i] == b'\n' || (end_ok[i + 1] && b")]}\"'.,!?:;|".contains(&b[i])) {
            end_ok[i] = true;
        }
    }
    let mut out = String::new();
    let mut copied = 0;
    let mut i = 0;
    while i < b.len() {
        let from = i;
        i += 1;
        if from > 0 && b[from] != b' ' && b[from - 1] != b'\n' {
            continue;
        }
        let mut start = from + usize::from(b[from] == b' ');
        while start < b.len() && b"\"'([{".contains(&b[start]) {
            start += 1;
        }
        if start == b.len() || !b[start].is_ascii_alphabetic() {
            continue;
        }
        let mut body = start + 1;
        while body < b.len() && (b[body].is_ascii_alphanumeric() || b"_+.-".contains(&b[body])) {
            body += 1;
        }
        if !b[body..].starts_with(b"://") {
            continue;
        }
        body += 3;
        let mut end = body;
        while end < b.len() && !b[end].is_ascii_whitespace() && b[end] != b'|' {
            end += 1;
            if end_ok[end] {
                break;
            }
        }
        if end == body || !end_ok[end] {
            continue;
        }
        out.push_str(&input[copied..start]);
        let url = &input[start..end];
        let link = if images && image(url) {
            picture(url, "")
        } else {
            anchor(url, "")
        };
        out.push_str(&link);
        copied = end;
        i = end;
    }
    out.push_str(&input[copied..]);
    out
}

fn escaped(s: &str) -> Cow<'_, str> {
    if !s.contains(['&', '<', '>']) {
        return Cow::Borrowed(s);
    }
    Cow::Owned(
        s.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;"),
    )
}
pub(super) fn html(s: &str) -> Cow<'_, str> {
    let plain = escaped(s);
    if plain.contains("://") {
        Cow::Owned(urls(&plain, false))
    } else {
        plain
    }
}
pub(super) fn attribute(s: &str) -> Cow<'_, str> {
    let plain = escaped(s);
    if !plain.contains(['"', '\n', '\r', '\t']) {
        return plain;
    }
    Cow::Owned(
        plain
            .replace('"', "&quot;")
            .replace('\n', "&#10;")
            .replace('\r', "&#13;")
            .replace('\t', "&#09;"),
    )
}

fn emphasis(s: String, marker: &[u8], tag: &str) -> String {
    let b = s.as_bytes();
    if !b.contains(&marker[0]) {
        return s;
    }
    let n = b.len();
    let bold = marker == b"*";
    let suffix = suffixes(b, b"\"').,!?:;");
    let mut closes = vec![n; n + 1];
    for i in (0..n).rev() {
        if !matches!(b[i], b'\n' | b'\r') {
            closes[i] = closes[i + 1];
        }
        if b[i..].starts_with(marker) {
            let end = i + marker.len();
            if suffix[end] || (bold && end < n && b[end] == b'_' && suffix[end + 1]) {
                closes[i] = i;
            }
        }
    }
    let mut out = String::new();
    let (mut copied, mut i) = (0, 0);
    while i < n {
        let pos = i;
        i += 1;
        if pos > 0 && b[pos] != b' ' {
            continue;
        }
        let mut start = pos + usize::from(b[pos] == b' ');
        while start < n && b"\"'(".contains(&b[start]) {
            start += 1;
        }
        if bold && start < n && b[start] == b'_' {
            start += 1;
        }
        let content = start + marker.len();
        if !b[start..].starts_with(marker)
            || content >= n
            || b[content] == b' '
            || (!bold && b[content] == marker[0])
            || closes[content + 1] == n
        {
            continue;
        }
        let end = closes[content + 1];
        out.push_str(&s[copied..start]);
        write!(out, "<{tag}>{}</{tag}>", &s[content..end]).unwrap();
        i = end + marker.len();
        copied = i;
    }
    out.push_str(&s[copied..]);
    out
}

fn inline(s: &str) -> String {
    let s = emphasis(s.to_owned(), b"*", "b");
    let s = emphasis(s, b"_", "i");
    let s = emphasis(s, b"\x60\x60", "code");
    if !s.contains('[') || !s.contains('|') {
        return urls(&s, true);
    }
    let b = s.as_bytes();
    let n = b.len();
    let next = |mark: u8| {
        let mut at = vec![n; n + 1];
        for i in (0..n).rev() {
            at[i] = if b[i] == mark {
                i
            } else if matches!(b[i], b'\r' | b'\n') {
                n
            } else {
                at[i + 1]
            };
        }
        at
    };
    let bars = next(b'|');
    let ends = next(b']');
    let mut out = String::new();
    let (mut copied, mut i) = (0, 0);
    while i + 2 < n {
        let bar = bars[i + 2];
        if b[i] != b'[' || matches!(b[i + 1], b'\r' | b'\n') || bar == n || ends[bar + 1] == n {
            i += 1;
            continue;
        }
        let end = ends[bar + 1];
        let (a, b) = s[i + 1..end].split_once('|').unwrap();
        let (a, b) = (a.trim(), b.trim());
        out.push_str(&urls(&s[copied..i], true));
        let link = if image(b) {
            anchor(a, &picture(b, a))
        } else if image(a) {
            picture(a, b)
        } else {
            anchor(a, b)
        };
        out.push_str(&link);
        i = end + 1;
        copied = i;
    }
    out.push_str(&urls(&s[copied..], true));
    out
}

#[derive(PartialEq, Eq, Clone, Copy)]
enum Block {
    Space,
    Table,
    Pre,
    List,
    Heading(usize),
    Rule,
    Paragraph,
}
fn kind(line: &str) -> Block {
    let s = line.trim();
    if s.is_empty() {
        return Block::Space;
    }
    if s.starts_with("| ") && s.ends_with(" |") && !s.contains(['\n', '\r']) {
        return Block::Table;
    }
    if s == "|" || s.starts_with("| ") {
        return Block::Pre;
    }
    if s.starts_with("- ") {
        return Block::List;
    }
    let level = s.len() - s.trim_start_matches('=').len();
    if (1..=3).contains(&level) && s.len() >= level * 2 + 3 && s.ends_with(&s[..level]) {
        let inner = &s[level..s.len() - level];
        if inner.starts_with(char::is_whitespace)
            && inner.ends_with(char::is_whitespace)
            && !inner.trim().is_empty()
        {
            return Block::Heading(level);
        }
    }
    if s.len() >= 3 && s.bytes().all(|c| c == b'-') {
        return Block::Rule;
    }
    Block::Paragraph
}

fn table(lines: &[&str]) -> String {
    let mut width = 0;
    let rows = lines
        .iter()
        .map(|line| {
            let s = &line[1..line.len() - 1];
            let mut row = Vec::new();
            let mut start = 0;
            for (i, w) in s.as_bytes().windows(3).enumerate() {
                if w == b" | " {
                    row.push(s[start..i + 1].trim());
                    start = i + 2;
                }
            }
            row.push(s[start..].trim());
            width = width.max(row.len());
            row
        })
        .collect::<Vec<_>>();
    let mut out = String::from("<table border=\"1\">");
    for mut row in rows {
        row.resize(width, "");
        out.push_str("\n<tr>");
        for cell in row {
            let (tag, content) = if cell.starts_with('=') && cell.ends_with('=') {
                ("th", cell[1..(cell.len() - 1).max(1)].trim())
            } else {
                ("td", cell)
            };
            write!(out, "\n<{tag}>{}</{tag}>", inline(content)).unwrap();
        }
        out.push_str("\n</tr>");
    }
    out.push_str("\n</table>");
    out
}
pub(super) fn doc(s: &str) -> String {
    let escaped = escaped(s);
    let mut lines = escaped.lines().peekable();
    let mut blocks = Vec::new();
    while let Some(line) = lines.next() {
        let block = kind(line);
        let mut group = vec![line.trim()];
        if !matches!(block, Block::Heading(_) | Block::Rule | Block::Space) {
            while let Some(&next) = lines.peek() {
                if next.trim().is_empty()
                    || (kind(next) != block && !(block == Block::List && next.starts_with(' ')))
                {
                    break;
                }
                group.push(next.trim());
                lines.next();
            }
        }
        blocks.push(match block {
            Block::Space => continue,
            Block::Table => table(&group),
            Block::Pre => {
                let content = group
                    .iter()
                    .map(|s| inline(s.get(2..).unwrap_or("")))
                    .collect::<Vec<_>>()
                    .join("\n");
                format!("<pre>\n{content}\n</pre>")
            }
            Block::List => {
                let mut items: Vec<String> = Vec::new();
                for line in group {
                    if let Some(item) = line.strip_prefix("- ") {
                        items.push(item.trim().to_owned())
                    } else {
                        write!(items.last_mut().unwrap(), " {line}").unwrap();
                    }
                }
                let mut out = String::from("<ul>");
                for item in items {
                    write!(out, "\n<li>{}</li>", inline(&item)).unwrap();
                }
                out.push_str("\n</ul>");
                out
            }
            Block::Heading(n) => {
                let level = n + 1;
                format!(
                    "<h{level}>{}</h{level}>",
                    group[0][n..group[0].len() - n].trim()
                )
            }
            Block::Rule => "<hr>".into(),
            Block::Paragraph => format!("<p>{}</p>", inline(&group.join(" "))),
        });
    }
    blocks.join("\n")
}

pub(super) fn source_name(source: &str) -> String {
    if source.is_empty() {
        return String::new();
    }
    let path = Path::new(source)
        .components()
        .filter(|c| *c != Component::CurDir)
        .collect::<PathBuf>();
    if path.as_os_str().is_empty() {
        ".".into()
    } else {
        path.to_string_lossy().into_owned()
    }
}
fn normalized(path: &Path) -> PathBuf {
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_owned());
    let mut result = PathBuf::new();
    for c in absolute.components() {
        if c == Component::ParentDir {
            result.pop();
        } else {
            result.push(c);
        }
    }
    result
}
pub(super) fn link(target: &Path, dir: &Path) -> String {
    let target = normalized(target);
    let mut path = pathdiff::diff_paths(&target, normalized(dir))
        .unwrap_or(target)
        .to_string_lossy()
        .into_owned();
    if cfg!(windows) {
        path = path.replace('\\', "/");
    }
    let drive = cfg!(windows) && path.as_bytes().get(1) == Some(&b':');
    let mut url = String::new();
    if drive {
        url.push_str("file:///");
        path[..1].make_ascii_uppercase();
    }
    for (i, c) in path.bytes().enumerate() {
        if c.is_ascii_alphanumeric() || b"/-_.~".contains(&c) || (drive && i == 1) {
            url.push(c as char);
        } else {
            write!(url, "%{c:02X}").unwrap();
        }
    }
    url
}
