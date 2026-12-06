//! Whitelist-based XML rich-text and HSR dynamic tag stripping.
//!
//! Strips all known Unity `TextMeshPro` and HSR rich-text/dynamic tags while preserving
//! non-markup angle-bracket prose such as `<Thinking of you at Aurum Alley>`.
//!
//! Innermost whitelisted tags are peeled iteratively so nested attribute markup like
//! `<variable factor=<unbreak>#1[i]</unbreak> ...>` is removed cleanly before the outer tag.

use crate::renderer::DynamicMacroLookup;

/// Maximum number of inside-out stripping passes for nested attribute tags.
const MAX_XML_PASSES: usize = 8;

/// Expands data-bearing semantic XML tags (`<gridfightinfo ...>` and `<property ...>`) via
/// `lookup` before general XML tag stripping removes them.
///
/// Handles self-contained tags (`<gridfightinfo type=item id=350601>`), self-closing tags
/// (`<property type=ExtraHPAddedRatio1 display=all/>`), and paired placeholder forms
/// (`<gridfightinfo type=item id=350601 color=rarity><name></gridfightinfo>`).
/// Tags for which `lookup` returns `None` are left verbatim for [`strip_xml_tags`].
#[must_use]
pub fn expand_semantic_xml_tags(input: &str, lookup: &dyn DynamicMacroLookup) -> String {
    if !input.contains('<') {
        return input.to_owned();
    }

    let bytes = input.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len);
    let mut i = 0;

    while i < len {
        let Some(rel_lt) = input[i..].find('<') else {
            out.push_str(&input[i..]);
            break;
        };
        let lt_pos = i + rel_lt;
        out.push_str(&input[i..lt_pos]);

        let mut scan = lt_pos + 1;
        let mut found_gt = None;
        let mut found_nested_lt = None;
        while scan < len {
            match bytes[scan] {
                b'>' => {
                    found_gt = Some(scan);
                    break;
                }
                b'<' => {
                    found_nested_lt = Some(scan);
                    break;
                }
                _ => scan += 1,
            }
        }

        if let Some(nested_lt) = found_nested_lt {
            out.push_str(&input[lt_pos..nested_lt]);
            i = nested_lt;
            continue;
        }

        let Some(gt_pos) = found_gt else {
            out.push_str(&input[lt_pos..]);
            break;
        };

        let inner = &input[lt_pos + 1..gt_pos];
        if let Some((canonical_tag, attrs, is_self_closing)) = parse_semantic_opening_tag(inner)
            && let Some(resolved) = lookup.resolve_xml_semantic_tag(canonical_tag, attrs)
        {
            out.push_str(&resolved);
            let after_open = gt_pos + 1;
            i = if is_self_closing {
                after_open
            } else {
                consume_semantic_closing_span(input, after_open, canonical_tag)
            };
            continue;
        }

        out.push_str(&input[lt_pos..=gt_pos]);
        i = gt_pos + 1;
    }

    out
}

/// Extracts the value for `key` (matched ASCII case-insensitively) from a space-delimited XML
/// attribute string such as `"type=item id=350601 color=rarity"` or
/// `"type=\"ExtraHPAddedRatio1\" display='all'"`.
#[must_use]
pub fn parse_xml_attr<'a>(attrs: &'a str, key: &str) -> Option<&'a str> {
    let mut rest = attrs;
    while !rest.is_empty() {
        rest = rest.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == '\u{00A0}');
        if rest.is_empty() {
            break;
        }

        let key_end = rest
            .find(|c: char| c == '=' || c.is_ascii_whitespace() || c == '\u{00A0}')
            .unwrap_or(rest.len());
        let attr_key = &rest[..key_end];
        rest = &rest[key_end..];

        let Some(after_eq) = rest.strip_prefix('=') else {
            continue;
        };
        rest = after_eq;

        let value = if let Some(after_quote) = rest.strip_prefix('"') {
            if let Some(end_q) = after_quote.find('"') {
                let v = &after_quote[..end_q];
                rest = &after_quote[end_q + 1..];
                v
            } else {
                let v = after_quote;
                rest = "";
                v
            }
        } else if let Some(after_quote) = rest.strip_prefix('\'') {
            if let Some(end_q) = after_quote.find('\'') {
                let v = &after_quote[..end_q];
                rest = &after_quote[end_q + 1..];
                v
            } else {
                let v = after_quote;
                rest = "";
                v
            }
        } else {
            let val_end = rest
                .find(|c: char| c.is_ascii_whitespace() || c == '\u{00A0}')
                .unwrap_or(rest.len());
            let v = &rest[..val_end];
            rest = &rest[val_end..];
            v
        };

        if attr_key.eq_ignore_ascii_case(key) {
            return Some(value);
        }
    }
    None
}

fn parse_semantic_opening_tag(inner: &str) -> Option<(&'static str, &str, bool)> {
    if inner.starts_with('/') {
        return None;
    }

    let name_len = inner
        .bytes()
        .take_while(|&b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        .count();
    if name_len == 0 {
        return None;
    }

    let tag_name = &inner[..name_len];
    let canonical = if tag_name.eq_ignore_ascii_case("gridfightinfo") {
        "gridfightinfo"
    } else if tag_name.eq_ignore_ascii_case("property") {
        "property"
    } else {
        return None;
    };

    let after = &inner[name_len..];
    if !is_valid_opening_tag_tail(after) {
        return None;
    }

    let trimmed = after.trim_matches(|c: char| c.is_ascii_whitespace() || c == '\u{00A0}');
    let (attrs_raw, is_self_closing) = match trimmed.strip_suffix('/') {
        Some(before_slash) => (before_slash, true),
        None => (trimmed, false),
    };
    let attrs = attrs_raw.trim_matches(|c: char| c.is_ascii_whitespace() || c == '\u{00A0}');
    Some((canonical, attrs, is_self_closing))
}

/// If `input[after_open..]` consists solely of optional whitespace and empty placeholder tags
/// (`<name>`, `<name/>`, `</name>`, `<icon...>`, `</icon>`) followed by `</{canonical_tag}>`,
/// returns the byte offset immediately after that closing tag; otherwise returns `after_open`.
fn consume_semantic_closing_span(input: &str, after_open: usize, canonical_tag: &str) -> usize {
    let mut cursor = after_open;
    let len = input.len();

    while cursor < len {
        let rest = &input[cursor..];
        let trimmed = rest.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == '\u{00A0}');
        cursor = len - trimmed.len();
        if cursor >= len || !input[cursor..].starts_with('<') {
            return after_open;
        }
        let Some(rel_gt) = input[cursor + 1..].find('>') else {
            return after_open;
        };
        let gt_pos = cursor + 1 + rel_gt;
        let inner = &input[cursor + 1..gt_pos];
        if inner.contains('<') {
            return after_open;
        }

        if let Some(closing_rest) = inner.strip_prefix('/') {
            let trimmed_name =
                closing_rest.trim_matches(|c: char| c.is_ascii_whitespace() || c == '\u{00A0}');
            if trimmed_name.eq_ignore_ascii_case(canonical_tag) {
                return gt_pos + 1;
            }
            if trimmed_name.eq_ignore_ascii_case("name")
                || trimmed_name.eq_ignore_ascii_case("icon")
            {
                cursor = gt_pos + 1;
                continue;
            }
            return after_open;
        }

        let name_len = inner
            .bytes()
            .take_while(|&b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            .count();
        let placeholder_name = &inner[..name_len];
        let tail = &inner[name_len..];
        if (placeholder_name.eq_ignore_ascii_case("name")
            || placeholder_name.eq_ignore_ascii_case("icon"))
            && is_valid_opening_tag_tail(tail)
        {
            cursor = gt_pos + 1;
            continue;
        }
        return after_open;
    }

    after_open
}

/// Strips all whitelisted Unity/HSR XML tags from `input`, converting `<br>` / `<br/>` / `<br />`
/// to `'\n'` and preserving all inner text and non-whitelisted angle-bracket prose.
#[must_use]
pub fn strip_xml_tags(input: &str) -> String {
    if !input.contains('<') {
        return input.to_owned();
    }

    let mut current = input.to_owned();
    for _ in 0..MAX_XML_PASSES {
        let (next, changed) = strip_xml_tags_once(&current);
        current = next;
        if !changed {
            break;
        }
    }
    current
}

/// Runs a single pass that removes innermost whitelisted tags (tags containing no nested `<`).
fn strip_xml_tags_once(input: &str) -> (String, bool) {
    let bytes = input.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len);
    let mut i = 0;
    let mut changed = false;

    while i < len {
        let Some(rel_lt) = input[i..].find('<') else {
            out.push_str(&input[i..]);
            break;
        };
        let lt_pos = i + rel_lt;
        out.push_str(&input[i..lt_pos]);

        // Scan forward from lt_pos + 1 for the first '<' or '>'.
        let mut scan = lt_pos + 1;
        let mut found_gt = None;
        let mut found_nested_lt = None;
        while scan < len {
            match bytes[scan] {
                b'>' => {
                    found_gt = Some(scan);
                    break;
                }
                b'<' => {
                    found_nested_lt = Some(scan);
                    break;
                }
                _ => scan += 1,
            }
        }

        if let Some(nested_lt) = found_nested_lt {
            // Outer '<' has a nested '<' before any '>'. Keep outer prefix for a later pass
            // after inner tags are stripped.
            out.push_str(&input[lt_pos..nested_lt]);
            i = nested_lt;
            continue;
        }

        let Some(gt_pos) = found_gt else {
            // Unclosed '<' at end of string; preserve verbatim.
            out.push_str(&input[lt_pos..]);
            break;
        };

        let inner = &input[lt_pos + 1..gt_pos];
        match classify_tag(inner) {
            TagAction::Strip => {
                changed = true;
            }
            TagAction::Newline => {
                out.push('\n');
                changed = true;
            }
            TagAction::Keep => {
                out.push_str(&input[lt_pos..=gt_pos]);
            }
        }
        i = gt_pos + 1;
    }

    (out, changed)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TagAction {
    Strip,
    Newline,
    Keep,
}

fn classify_tag(inner: &str) -> TagAction {
    let (is_closing, rest) = if let Some(stripped) = inner.strip_prefix('/') {
        (true, stripped)
    } else {
        (false, inner)
    };

    let name_len = rest
        .bytes()
        .take_while(|&b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        .count();

    if name_len == 0 {
        return TagAction::Keep;
    }

    let tag_name = &rest[..name_len];
    if !tag_name.as_bytes()[0].is_ascii_alphabetic() {
        return TagAction::Keep;
    }

    if !is_whitelisted_tag(tag_name) {
        return TagAction::Keep;
    }

    let after = &rest[name_len..];
    let valid_syntax = if is_closing {
        after.trim().is_empty()
    } else {
        is_valid_opening_tag_tail(after)
    };

    if !valid_syntax {
        return TagAction::Keep;
    }

    if !is_closing && tag_name.eq_ignore_ascii_case("br") {
        TagAction::Newline
    } else {
        TagAction::Strip
    }
}

/// Validates the portion of an opening tag immediately following the whitelisted tag name.
///
/// Accepts:
/// - empty or whitespace-only (`<unbreak>`, `<unbreak >`)
/// - self-closing (`<br/>`, `<br />`)
/// - Unity `tag=value` syntax (`<color=#f29e38ff>`, `<align="center">`, `<size=24>`)
/// - space-delimited XML/TMP attributes (`<variable factor=1>`, `<a type=OpenURL2>`,
///   `<sprite "icon">`)
///
/// Rejects prose phrases like `<a secret note>` or `<i think so>` that have spaces without
/// attribute syntax.
fn is_valid_opening_tag_tail(after: &str) -> bool {
    let trimmed = after.trim();
    if trimmed.is_empty() || trimmed == "/" {
        return true;
    }
    if after.starts_with('=') {
        return true;
    }
    if after
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_whitespace() || c == '\u{00A0}')
    {
        return trimmed.contains('=') || trimmed.starts_with('"');
    }
    false
}

/// Returns `true` if `name` (matched ASCII case-insensitively) is one of the known
/// Unity `TextMeshPro` or HSR rich-text/dynamic markup tags.
#[must_use]
pub fn is_whitelisted_tag(name: &str) -> bool {
    // Compare using a small stack buffer to avoid heap allocation on every `<...>`.
    let bytes = name.as_bytes();
    if bytes.is_empty() || bytes.len() > 32 {
        return false;
    }
    let mut buf = [0u8; 32];
    for (dst, &src) in buf.iter_mut().zip(bytes.iter()) {
        *dst = src.to_ascii_lowercase();
    }
    let Ok(lower) = std::str::from_utf8(&buf[..bytes.len()]) else {
        return false;
    };

    matches!(
        lower,
        // Standard Unity TextMeshPro & HSR decoration/layout tags
        "align"
            | "alpha"
            | "b"
            | "br"
            | "color"
            | "cspace"
            | "font"
            | "i"
            | "indent"
            | "it"
            | "line-height"
            | "line-indent"
            | "link"
            | "lowercase"
            | "margin"
            | "mark"
            | "mspace"
            | "nobr"
            | "noparse"
            | "page"
            | "pos"
            | "rotate"
            | "s"
            | "size"
            | "smallcaps"
            | "space"
            | "sprite"
            | "strikethrough"
            | "style"
            | "sub"
            | "sup"
            | "u"
            | "unbreak"
            | "uppercase"
            | "voffset"
            | "width"
            // HSR game / event semantic tags (17 observed in TextMap)
            | "activatednum"
            | "afterbattlebonusthreshold"
            | "equips"
            | "gainotherroletrait"
            | "gridfightcontext"
            | "militaryrank"
            | "name"
            | "properties"
            | "randomgrant"
            | "removedaffix"
            | "rhythm"
            | "role"
            | "rolepropertymod"
            | "round"
            | "threshold"
            | "traitvar"
            | "value"
            // HSR space-attribute tags (15 observed in TextMap)
            | "a"
            | "anno"
            | "bonfireoption"
            | "gridfightcolor"
            | "gridfightgamemod"
            | "gridfightinfo"
            | "gridfightmod"
            | "icon"
            | "layerparam"
            | "petpalquestdesc"
            | "property"
            | "quality"
            | "textswitch"
            | "variable"
            | "variableproperty"
    )
}
