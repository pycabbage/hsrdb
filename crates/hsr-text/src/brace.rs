//! Brace-depth-aware `{BRACE}` placeholder expansion for HSR `TextMap` strings.

use crate::renderer::{GenderMode, RenderOptions, TextJoinLookup, TextLookup};

/// Maximum recursion depth for `{TextID#...}` and `{TEXTJOIN#N}` expansion.
pub const MAX_LOOKUP_DEPTH: usize = 4;

#[derive(Debug, Clone, PartialEq, Eq)]
enum ActiveLookup {
    TextId(String),
    TextJoin(u32),
}

/// Recursively resolves `{TextID#...}` and `{TEXTJOIN#N}` tokens up to [`MAX_LOOKUP_DEPTH`],
/// preventing infinite cycles.
#[must_use]
pub fn expand_lookups(
    input: &str,
    text_lookup: Option<&dyn TextLookup>,
    text_join_lookup: Option<&dyn TextJoinLookup>,
) -> String {
    if (text_lookup.is_none() && text_join_lookup.is_none()) || !input.contains('{') {
        return input.to_owned();
    }
    let mut stack = Vec::new();
    expand_lookups_inner(input, text_lookup, text_join_lookup, 0, &mut stack)
}

fn expand_lookups_inner(
    input: &str,
    text_lookup: Option<&dyn TextLookup>,
    text_join_lookup: Option<&dyn TextJoinLookup>,
    depth: usize,
    stack: &mut Vec<ActiveLookup>,
) -> String {
    if depth >= MAX_LOOKUP_DEPTH || !input.contains('{') {
        return input.to_owned();
    }

    let len = input.len();
    let mut out = String::with_capacity(len);
    let mut i = 0;

    while i < len {
        let Some(rel_open) = input[i..].find('{') else {
            out.push_str(&input[i..]);
            break;
        };
        let open = i + rel_open;
        out.push_str(&input[i..open]);

        let Some(close) = find_matching_brace(input, open) else {
            out.push_str(&input[open..]);
            break;
        };

        let token = &input[open + 1..close];
        if let Some(key) = token.strip_prefix("TextID#") {
            let frame = ActiveLookup::TextId(key.to_owned());
            if !stack.contains(&frame)
                && let Some(lookup) = text_lookup
                && let Some(resolved) = lookup.lookup_key(key)
            {
                stack.push(frame);
                let expanded = expand_lookups_inner(
                    resolved.as_ref(),
                    text_lookup,
                    text_join_lookup,
                    depth + 1,
                    stack,
                );
                stack.pop();
                out.push_str(&expanded);
                i = close + 1;
                continue;
            }
        } else if let Some(id_str) = token.strip_prefix("TEXTJOIN#")
            && let Ok(id) = id_str.trim().parse::<u32>()
        {
            let frame = ActiveLookup::TextJoin(id);
            if !stack.contains(&frame)
                && let Some(lookup) = text_join_lookup
                && let Some(resolved) = lookup.lookup_text_join(id)
            {
                stack.push(frame);
                let expanded = expand_lookups_inner(
                    resolved.as_ref(),
                    text_lookup,
                    text_join_lookup,
                    depth + 1,
                    stack,
                );
                stack.pop();
                out.push_str(&expanded);
                i = close + 1;
                continue;
            }
        }

        // Preserve non-lookup (or unresolved/cyclic) brace token, while still expanding any
        // nested `{TextID#...}` / `{TEXTJOIN#...}` inside its body (e.g. `{F#{TEXTJOIN#54}}`).
        if token.contains('{') {
            out.push('{');
            let inner = expand_lookups_inner(token, text_lookup, text_join_lookup, depth, stack);
            out.push_str(&inner);
            out.push('}');
        } else {
            out.push_str(&input[open..=close]);
        }
        i = close + 1;
    }

    out
}

/// Applies all non-lookup `{BRACE}` transformations:
/// 1. Contiguous `{LAYOUT_*#...}` groups (preferring non-empty `LAYOUT_KEYBOARD`, otherwise falling
///    back to the first non-empty variant in the group), `{SPACE}` -> `" "`, `{Img#...}` -> `""`,
///    `{C#...}` / `{C1..4#...}` -> unwrapped inner text.
/// 2. `{RUBY_B#top}base{RUBY_E#}` -> stripped to `base` by default, or `base（top）` / `base (top)`
///    when `options.keep_ruby == true`.
/// 3. `{F#A}{M#B}` / `{M#B}{F#A}` and standalone `{F#A}` / `{M#B}` according to `options.gender`.
/// 4. `{NICKNAME}` -> preserved verbatim when `options.nickname == None`, replaced when `Some`.
#[must_use]
pub fn expand_braces(input: &str, options: &RenderOptions) -> String {
    if !input.contains('{') {
        return input.to_owned();
    }

    let step1 = expand_layout_space_img_color(input);
    let step2 = expand_ruby(&step1, options);
    let step3 = expand_gender(&step2, options.gender);
    if let Some(ref nickname) = options.nickname {
        step3.replace("{NICKNAME}", nickname)
    } else {
        step3
    }
}

/// Handles `{LAYOUT_*#...}`, `{SPACE}`, `{Img#...}`, and `{C#...}` / `{C1..4#...}` recursively.
fn expand_layout_space_img_color(input: &str) -> String {
    if !input.contains('{') {
        return input.to_owned();
    }

    let len = input.len();
    let mut out = String::with_capacity(len);
    let mut i = 0;

    while i < len {
        let Some(rel_open) = input[i..].find('{') else {
            out.push_str(&input[i..]);
            break;
        };
        let open = i + rel_open;
        out.push_str(&input[i..open]);

        let Some(close) = find_matching_brace(input, open) else {
            out.push_str(&input[open..]);
            break;
        };

        let token = &input[open + 1..close];
        if token == "SPACE" {
            out.push(' ');
            i = close + 1;
            continue;
        }

        if token.starts_with("Img#") {
            i = close + 1;
            continue;
        }

        if let Some((first_variant, first_body, first_end)) = parse_layout_token_at(input, open) {
            let mut keyboard_choice: Option<String> = None;
            let mut fallback_choice: Option<String> = None;

            let mut consider = |variant: &str, body: &str| {
                let expanded = expand_layout_space_img_color(body);
                if expanded.is_empty() {
                    return;
                }
                if variant == "KEYBOARD" && keyboard_choice.is_none() {
                    keyboard_choice = Some(expanded);
                } else if fallback_choice.is_none() {
                    fallback_choice = Some(expanded);
                }
            };

            consider(first_variant, first_body);
            let mut cursor = first_end;
            while let Some((variant, body, end)) = parse_layout_token_at(input, cursor) {
                consider(variant, body);
                cursor = end;
            }

            if let Some(chosen) = keyboard_choice.or(fallback_choice) {
                out.push_str(&chosen);
            }
            i = cursor;
            continue;
        }

        if let Some((prefix, body)) = token.split_once('#')
            && is_color_wrapper_prefix(prefix)
        {
            out.push_str(&expand_layout_space_img_color(body));
            i = close + 1;
            continue;
        }

        // Preserve other brace tokens (such as `{F#...}`, `{RUBY_B#...}`, `{NICKNAME}`),
        // recursively processing any nested layout/space/img/C wrappers inside them.
        if token.contains('{') {
            out.push('{');
            out.push_str(&expand_layout_space_img_color(token));
            out.push('}');
        } else {
            out.push_str(&input[open..=close]);
        }
        i = close + 1;
    }

    out
}

fn parse_layout_token_at(input: &str, pos: usize) -> Option<(&str, &str, usize)> {
    let rest = input.get(pos..)?;
    if !rest.starts_with("{LAYOUT_") {
        return None;
    }
    let close = find_matching_brace(input, pos)?;
    let token = &input[pos + 1..close];
    let after_prefix = token.strip_prefix("LAYOUT_")?;
    let (variant, body) = after_prefix.split_once('#')?;
    if !is_layout_variant(variant) {
        return None;
    }
    Some((variant, body, close + 1))
}

fn is_layout_variant(variant: &str) -> bool {
    !variant.is_empty()
        && variant
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
}

fn is_color_wrapper_prefix(prefix: &str) -> bool {
    if prefix == "C" {
        return true;
    }
    if let Some(digits) = prefix.strip_prefix('C') {
        return !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit());
    }
    false
}

/// Handles `{RUBY_B#top}base{RUBY_E#}` ruby markup.
fn expand_ruby(input: &str, options: &RenderOptions) -> String {
    if !input.contains("{RUBY_") {
        return input.to_owned();
    }

    let len = input.len();
    let mut out = String::with_capacity(len);
    let mut i = 0;

    while i < len {
        let Some(rel) = input[i..].find("{RUBY_") else {
            out.push_str(&input[i..]);
            break;
        };
        let start = i + rel;
        out.push_str(&input[i..start]);

        if let Some(after_end) = input[start..].strip_prefix("{RUBY_E#}") {
            // Stray closing ruby tag without a matching opener: strip it.
            i = len - after_end.len();
            continue;
        }

        if input[start..].starts_with("{RUBY_B#")
            && let Some(open_close) = find_matching_brace(input, start)
        {
            let top = &input[start + "{RUBY_B#".len()..open_close];
            let body_start = open_close + 1;
            if let Some(rel_end) = input[body_start..].find("{RUBY_E#}") {
                let base = &input[body_start..body_start + rel_end];
                out.push_str(base);
                if options.keep_ruby && !top.is_empty() {
                    if options.language.uses_fullwidth_ruby_parens() {
                        out.push('（');
                        out.push_str(top);
                        out.push('）');
                    } else {
                        out.push_str(" (");
                        out.push_str(top);
                        out.push(')');
                    }
                }
                i = body_start + rel_end + "{RUBY_E#}".len();
                continue;
            }
            // Unclosed `{RUBY_B#top}` without `{RUBY_E#}`: strip the tag wrapper itself.
            i = body_start;
            continue;
        }

        // Unrecognized `{RUBY_` literal: advance past `{RUBY_`.
        out.push_str("{RUBY_");
        i = start + "{RUBY_".len();
    }

    out
}

/// Handles `{F#A}{M#B}`, `{M#B}{F#A}`, and standalone `{F#A}` / `{M#B}` gender branches.
fn expand_gender(input: &str, mode: GenderMode) -> String {
    if !input.contains("{F#") && !input.contains("{M#") {
        return input.to_owned();
    }

    let len = input.len();
    let mut out = String::with_capacity(len);
    let mut i = 0;

    while i < len {
        let Some((pos, kind, content, end)) = find_next_gender_token(input, i) else {
            out.push_str(&input[i..]);
            break;
        };
        out.push_str(&input[i..pos]);

        // Check whether the opposite gender token immediately follows `end`.
        if let Some((next_kind, next_content, next_end)) = parse_gender_token_at(input, end)
            && next_kind != kind
        {
            let (female, male) = match kind {
                GenderTokenKind::Female => (content, next_content),
                GenderTokenKind::Male => (next_content, content),
            };
            emit_gender_pair(&mut out, female, male, mode);
            i = next_end;
            continue;
        }

        // Standalone `{F#A}` or `{M#B}` token.
        match (kind, mode) {
            (GenderTokenKind::Female, GenderMode::Female | GenderMode::Both)
            | (GenderTokenKind::Male, GenderMode::Male | GenderMode::Both) => {
                out.push_str(content);
            }
            (GenderTokenKind::Female, GenderMode::Male)
            | (GenderTokenKind::Male, GenderMode::Female) => {}
        }
        i = end;
    }

    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GenderTokenKind {
    Female,
    Male,
}

fn emit_gender_pair(out: &mut String, female: &str, male: &str, mode: GenderMode) {
    match mode {
        GenderMode::Female => out.push_str(female),
        GenderMode::Male => out.push_str(male),
        GenderMode::Both => {
            if female == male {
                out.push_str(female);
            } else {
                out.push_str(female);
                out.push('/');
                out.push_str(male);
            }
        }
    }
}

fn find_next_gender_token(
    input: &str,
    from: usize,
) -> Option<(usize, GenderTokenKind, &str, usize)> {
    let mut cursor = from;
    while cursor < input.len() {
        let rel = input[cursor..].find('{')?;
        let pos = cursor + rel;
        if let Some((kind, content, end)) = parse_gender_token_at(input, pos) {
            return Some((pos, kind, content, end));
        }
        cursor = pos + 1;
    }
    None
}

fn parse_gender_token_at(input: &str, pos: usize) -> Option<(GenderTokenKind, &str, usize)> {
    let rest = input.get(pos..)?;
    let kind = if rest.starts_with("{F#") {
        GenderTokenKind::Female
    } else if rest.starts_with("{M#") {
        GenderTokenKind::Male
    } else {
        return None;
    };

    let close = find_matching_brace(input, pos)?;
    let content = &input[pos + 3..close];
    Some((kind, content, close + 1))
}

/// Finds the byte index of the `}` matching the `{` at `open_idx`, respecting nested `{...}`.
pub(crate) fn find_matching_brace(s: &str, open_idx: usize) -> Option<usize> {
    let bytes = s.as_bytes();
    if bytes.get(open_idx) != Some(&b'{') {
        return None;
    }

    let mut depth: usize = 0;
    let mut i = open_idx;
    while i < bytes.len() {
        match bytes[i] {
            b'{' => depth += 1,
            b'}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}
