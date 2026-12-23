use anyhow::{Context, Result, bail, ensure};
use quick_xml::{Reader, events::Event};
use roxmltree::{Document, Node, ParsingOptions};
use sha2::{Digest, Sha256};
use std::{borrow::Cow, fs, path::Path};

pub(crate) type Fingerprint = [u8; 32];

pub(crate) fn elements<'a, 'b>(node: Node<'a, 'b>) -> impl Iterator<Item = Node<'a, 'b>> {
    node.children().filter(Node::is_element)
}
pub(crate) fn child<'a, 's>(node: Node<'a, 's>, tag: &str) -> Option<Node<'a, 's>> {
    node.children().find(|n| n.has_tag_name(tag))
}
// roxmltree's attribute("id") also matches ext:id. Robot and lxml's
// Element.get("id") only consider unqualified attributes, in either order.
pub(crate) fn attr_opt<'a>(node: Node<'a, '_>, key: &str) -> Option<&'a str> {
    node.attributes()
        .find(|a| a.name() == key && a.namespace().is_none())
        .map(|a| a.value())
}
pub(crate) fn attr<'a>(node: Node<'a, '_>, key: &str) -> &'a str {
    attr_opt(node, key).unwrap_or_default()
}
// RF's KeywordHandler accepts an absent/empty type as a regular keyword
// and dispatches explicit types case-insensitively.
pub(crate) fn keyword_type<'a>(node: Node<'a, '_>) -> &'a str {
    let role = attr(node, "type");
    if role.is_empty() {
        return "KEYWORD";
    }
    ["KEYWORD", "SETUP", "TEARDOWN"]
        .into_iter()
        .find(|name| role.eq_ignore_ascii_case(name))
        .unwrap_or(role)
}
pub(crate) fn text(node: Node<'_, '_>) -> String {
    if node.first_child() == node.last_child() {
        return node.text().unwrap_or_default().to_owned();
    }
    node.descendants()
        .filter(Node::is_text)
        .filter_map(|n| n.text())
        .collect()
}
pub(crate) fn escape(s: &str) -> Cow<'_, str> {
    quick_xml::escape::escape(s)
}
pub(crate) fn escaped_attr(s: &str) -> String {
    escape(s)
        .replace('\r', "&#13;")
        .replace('\n', "&#10;")
        .replace('\t', "&#9;")
}
pub(crate) fn schema(root: Node<'_, '_>, allow_legacy: bool) -> Result<()> {
    ensure!(
        root.has_tag_name("robot") && root.tag_name().namespace().is_none(),
        "缺少有效的 <robot> 根节点"
    );
    let version = attr_opt(root, "schemaversion");
    if !matches!(version, Some("3" | "4")) && !(allow_legacy && version.is_none()) {
        let version = version.unwrap_or("(missing)");
        if allow_legacy {
            bail!("不支持 Robot Framework XML schema {version}，仅支持 3 和 4。");
        }
        bail!(
            "Unsupported Robot Framework XML schema {version}: supported versions are 3 and 4 (RF 6.0/6.1)"
        )
    }
    Ok(())
}

pub fn fingerprint(path: &Path) -> Result<Fingerprint> {
    let mut file = fs::File::open(path)?;
    let mut hash = Sha256::new();
    std::io::copy(&mut file, &mut hash)?;
    Ok(hash.finalize().into())
}

fn decode(bytes: Vec<u8>) -> Result<String> {
    let utf32 = bytes.starts_with(&[0xff, 0xfe, 0, 0])
        || bytes.starts_with(&[0, 0, 0xfe, 0xff])
        || bytes.starts_with(b"<\0\0\0")
        || bytes.starts_with(b"\0\0\0<");
    let utf16 = bytes.starts_with(&[0xff, 0xfe])
        || bytes.starts_with(&[0xfe, 0xff])
        || bytes.starts_with(b"<\0")
        || bytes.starts_with(b"\0<");
    if utf16 || utf32 {
        let little = matches!(bytes[0], b'<' | 0xff);
        let width = if utf32 { 4 } else { 2 };
        ensure!(bytes.len().is_multiple_of(width), "XML 编码不完整");
        let mut out = String::new();
        if width == 2 {
            for ch in char::decode_utf16(bytes.as_chunks::<2>().0.iter().copied().map(|b| {
                if little {
                    u16::from_le_bytes(b)
                } else {
                    u16::from_be_bytes(b)
                }
            })) {
                out.push(ch?);
            }
        } else {
            for &b in bytes.as_chunks::<4>().0 {
                let n = if little {
                    u32::from_le_bytes(b)
                } else {
                    u32::from_be_bytes(b)
                };
                out.push(char::from_u32(n).context("XML 编码无效")?);
            }
        }
        return Ok(out);
    }
    String::from_utf8(bytes).context("XML 不是有效的 UTF-8")
}

// This fallback is only used for damaged desktop input. Keep the longest
// well-formed prefix and close interrupted elements, without touching the source.
fn recover(input: &str) -> Result<String> {
    let start = input.find("<robot").context("找不到 <robot>")?;
    let mut out = String::new();
    if let Some(pos) = input[..start].find("<!DOCTYPE") {
        out.push_str(&input[pos..start]);
    }
    let mut reader = Reader::from_str(&input[start..]);
    reader.config_mut().check_end_names = false;
    let mut stack: Vec<String> = Vec::new();
    loop {
        let begin = reader.buffer_position() as usize;
        let event = reader.read_event();
        let end = reader.buffer_position() as usize;
        match event {
            Ok(Event::Eof) | Err(_) => break,
            Ok(Event::Start(ref tag)) => {
                ensure!(stack.len() < 512, "XML 嵌套超过 512 层");
                stack.push(tag.name().as_ref().to_owned());
            }
            Ok(Event::End(ref tag)) => {
                let name = tag.name();
                let Some(at) = stack.iter().rposition(|s| s == name.as_ref()) else {
                    continue;
                };
                for closed in stack.drain(at..).rev() {
                    out.push_str("</");
                    out.push_str(&closed);
                    out.push('>');
                }
                if stack.is_empty() {
                    break;
                }
                continue;
            }
            _ => (),
        }
        out.push_str(&input[start + begin..start + end]);
        if stack.is_empty() {
            break;
        }
    }
    for name in stack.into_iter().rev() {
        out.push_str("</");
        out.push_str(&name);
        out.push('>');
    }
    Ok(out)
}

fn parse(input: &str, desktop: bool) -> std::result::Result<Document<'_>, roxmltree::Error> {
    Document::parse_with_options(
        input,
        ParsingOptions {
            allow_dtd: desktop,
            entity_resolver: Some(&|_, _| Err("不支持外部 XML 实体".into())),
            ..Default::default()
        },
    )
}

// Nodes originating inside entity declarations don't have contiguous ranges
// in the document body. Materialize those documents only, before copying ranges.
fn materialize(node: Node<'_, '_>, out: &mut String, depth: usize, limit: usize) -> Result<()> {
    ensure!(
        depth <= 512 && out.len() <= limit,
        "XML 实体展开超过允许的范围"
    );
    if node.is_text() {
        out.push_str(&escape(node.text().unwrap_or_default()));
    } else if node.is_element() {
        use std::fmt::Write;
        let source = node.document().input_text();
        let tag = &source[node.range()];
        let name = tag
            .strip_prefix('<')
            .and_then(|s| s.split([' ', '\n', '\r', '\t', '/', '>']).next())
            .context("无法读取 XML 元素名")?;
        write!(out, "<{name}")?;
        namespaces(node, out, false);
        for a in node.attributes() {
            write!(
                out,
                " {}=\"{}\"",
                &source[a.range_qname()],
                escaped_attr(a.value())
            )?;
        }
        out.push('>');
        for c in node.children() {
            materialize(c, out, depth + 1, limit)?;
        }
        write!(out, "</{name}>")?;
    } else if node.is_comment() || node.is_pi() {
        out.push_str(&node.document().input_text()[node.range()]);
    }
    Ok(())
}

// Namespace declarations are separate from attributes in roxmltree. A
// detached subtree also needs the bindings defined on its former ancestors.
pub(crate) fn namespaces(n: Node<'_, '_>, out: &mut String, detached: bool) {
    for ns in n.namespaces() {
        if !detached
            && n.parent_element()
                .is_some_and(|p| p.lookup_namespace_uri(ns.name()) == Some(ns.uri()))
        {
            continue;
        }
        out.push_str(" xmlns");
        if let Some(prefix) = ns.name() {
            out.push(':');
            out.push_str(prefix);
        }
        out.push_str("=\"");
        out.push_str(&escaped_attr(ns.uri()));
        out.push('"');
    }
}

pub(crate) fn with_source<T>(
    path: &Path,
    expected: Option<Fingerprint>,
    desktop: bool,
    visit: impl FnOnce(Node<'_, '_>, Fingerprint, Option<String>) -> Result<T>,
) -> Result<T> {
    let bytes = fs::read(path).with_context(|| format!("无法读取文件 {}", path.display()))?;
    let digest: Fingerprint = Sha256::digest(&bytes).into();
    ensure!(
        expected.is_none_or(|hash| hash == digest),
        "源 XML 已变化，请重新加载: {}",
        path.display()
    );
    let mut input = decode(bytes)?;
    let mut warnings = Vec::new();
    if input.contains('\0') {
        ensure!(desktop && input.contains("<robot"), "XML 含有 NUL 字节");
        input.retain(|c| c != '\0');
        warnings.push("已移除 NUL 字节。");
    }
    let mut retried = false;
    let doc = loop {
        let err = match parse(&input, desktop) {
            Ok(doc) => break doc,
            Err(e) => e,
        };
        use roxmltree::Error::*;
        match err {
            EntityReferenceLoop(_) => bail!("XML 实体展开超过允许的范围或存在循环"),
            UnknownEntityReference(ref name, _) => bail!("不支持未定义或外部 XML 实体: {name}"),
            EntityResolver(..) => bail!("外部 XML 实体已禁用"),
            _ if desktop && !retried => {
                retried = true;
                input = recover(&input.replace("&#0;", ""))?;
                warnings.push("已恢复损坏的 XML，内容可能不完整。请核对测试数量。");
            }
            _ => bail!("XML 解析失败: {err}"),
        }
    };
    let root = doc.root_element();
    schema(root, desktop)?;
    let warning = (!warnings.is_empty()).then(|| warnings.concat());
    if input[..root.range().start].contains("<!DOCTYPE") {
        let mut expanded = String::new();
        materialize(
            root,
            &mut expanded,
            0,
            input.len().saturating_mul(100).saturating_add(1 << 20),
        )?;
        return visit(Document::parse(&expanded)?.root_element(), digest, warning);
    }
    visit(root, digest, warning)
}
