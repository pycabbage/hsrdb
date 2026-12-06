//! Expansion of HSR dynamic `#{name:args}` and `#{name}` hash macros.

use crate::brace::find_matching_brace;
use crate::fixpoint::{ParamSpec, format_f64, parse_bracket_format_suffix};
use crate::renderer::DynamicMacroLookup;

/// Expands all `#{name:args}` and `#{name}` macro tokens (with optional trailing `[fmt]%?`
/// format specifiers) using `lookup`.
///
/// - When `lookup.resolve_hash_macro(name, args, params)` returns `Some(resolved)`:
///   - If a trailing `[fmt]%?` specifier immediately follows `}`:
///     - If `resolved` parses as a finite `f64`, it is formatted via [`format_f64`].
///     - Otherwise `resolved` is emitted as-is and the trailing `[fmt]` (plus `%` when
///       `resolved` already ends with `'%'`) is stripped.
///   - If no trailing `[fmt]` specifier is present, `resolved` is emitted verbatim.
/// - When `lookup` returns `None` or the token name is not a valid macro identifier
///   (`[A-Za-z0-9_]+`, e.g. literal `#` before `{RUBY_B#...}`), the original text is
///   preserved untouched.
#[must_use]
pub fn expand_hash_macros(
    input: &str,
    params: Option<&ParamSpec<'_>>,
    lookup: &dyn DynamicMacroLookup,
) -> String {
    if !input.contains("#{") {
        return input.to_owned();
    }

    let len = input.len();
    let mut out = String::with_capacity(len);
    let mut i = 0;

    while i < len {
        let Some(rel_hash) = input[i..].find("#{") else {
            out.push_str(&input[i..]);
            break;
        };
        let hash_pos = i + rel_hash;
        out.push_str(&input[i..hash_pos]);

        let open_brace = hash_pos + 1;
        let Some(close_brace) = find_matching_brace(input, open_brace) else {
            out.push_str(&input[hash_pos..]);
            break;
        };

        let body = &input[open_brace + 1..close_brace];
        let (name, args) = match body.split_once(':') {
            Some((n, a)) => (n, a),
            None => (body, ""),
        };

        if is_valid_macro_name(name)
            && let Some(resolved) = lookup.resolve_hash_macro(name, args, params)
        {
            let after_close = close_brace + 1;
            if let Some((suffix_len, fmt, is_percent)) =
                parse_bracket_format_suffix(&input[after_close..])
            {
                if let Ok(num) = resolved.trim().parse::<f64>()
                    && num.is_finite()
                {
                    out.push_str(&format_f64(num, fmt, is_percent));
                    i = after_close + suffix_len;
                } else {
                    out.push_str(&resolved);
                    if is_percent && !resolved.ends_with('%') {
                        i = after_close + suffix_len - 1;
                    } else {
                        i = after_close + suffix_len;
                    }
                }
            } else {
                out.push_str(&resolved);
                i = after_close;
            }
            continue;
        }

        // Preserve `#` and advance by 1 byte so nested `#{...}` inside `{...}` can still match.
        out.push('#');
        i = open_brace;
    }

    out
}

fn is_valid_macro_name(name: &str) -> bool {
    !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}
