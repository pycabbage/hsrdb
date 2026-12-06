//! Dual-mode `RPG.GameCore.FixPoint` decoding and `#N[fmt]%` / bare `#N` parameter expansion.

use std::fmt::Write as _;

use crate::TextError;

/// Decodes HSR's dual-mode `RPG.GameCore.FixPoint` raw `i64` into an `f64`.
///
/// Bit 0 selects the fixed-point scale:
/// - LSB `0` (Standard mode): `(raw >> 1) as f64 / 2^32` (`ONE = 1 << 33`)
/// - LSB `1` (Extended mode): `(raw >> 1) as f64 / 2^25` (`ONE = 1 << 26`)
#[inline]
#[must_use]
pub fn fixpoint_to_f64(raw: i64) -> f64 {
    if (raw & 1) == 0 {
        (raw >> 1) as f64 / 4_294_967_296.0
    } else {
        (raw >> 1) as f64 / 33_554_432.0
    }
}

/// Encodes an `f64` into HSR's Standard-mode `FixPoint` representation (LSB `0`).
#[inline]
#[must_use]
pub fn f64_to_fixpoint_standard(value: f64) -> i64 {
    let scaled = (value * 4_294_967_296.0).round() as i64;
    scaled << 1
}

/// Encodes an `f64` into HSR's Extended-mode `FixPoint` representation (LSB `1`).
#[inline]
#[must_use]
pub fn f64_to_fixpoint_extended(value: f64) -> i64 {
    let scaled = (value * 33_554_432.0).round() as i64;
    (scaled << 1) | 1
}

/// Formatting specifier inside a `#N[fmt]` placeholder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ParamFormat {
    /// Rounded integer (`[i]`).
    Integer,
    /// Fixed-point decimal with `precision` fractional digits (`[f0]`..`[f6]`).
    Fixed(u8),
    /// Minimal/clean numeric representation (`[m]`), trimming trailing fractional zeros.
    Minimal,
}

impl ParamFormat {
    /// Parses a format token such as `"i"`, `"f0"`, `"f1"`, `"f2"`, `"f3"`, or `"m"`.
    pub fn parse(spec: &str) -> Result<Self, TextError> {
        let lower = spec.to_ascii_lowercase();
        match lower.as_str() {
            "i" => Ok(Self::Integer),
            "m" => Ok(Self::Minimal),
            s if s.starts_with('f') && s.len() == 2 => {
                let digit = s.as_bytes()[1];
                if digit.is_ascii_digit() {
                    Ok(Self::Fixed(digit - b'0'))
                } else {
                    Err(TextError::UnknownParamFormat(spec.to_owned()))
                }
            }
            _ => Err(TextError::UnknownParamFormat(spec.to_owned())),
        }
    }
}

/// A single typed parameter value for `#N[fmt]%?` and bare `#N` expansion.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ParamValue<'a> {
    /// Raw dual-mode HSR `RPG.GameCore.FixPoint` (`i64`).
    FixPoint(i64),
    /// Plain floating-point value (`f64`).
    Float(f64),
    /// Plain signed integer value (`i64`, not fixed-point encoded).
    Int(i64),
    /// Pre-formatted or localized text string (e.g. `UIText_SeriesSkillDescFormat` or
    /// `RogueTournWeeklyDisplay.DescParams`).
    Text(&'a str),
}

impl ParamValue<'_> {
    /// Converts this parameter value to `f64` if it is numeric (or parses as a finite float).
    #[must_use]
    pub fn as_f64(self) -> Option<f64> {
        match self {
            Self::FixPoint(raw) => Some(fixpoint_to_f64(raw)),
            Self::Float(v) => v.is_finite().then_some(v),
            Self::Int(v) => Some(v as f64),
            Self::Text(s) => s.trim().parse::<f64>().ok().filter(|v| v.is_finite()),
        }
    }
}

/// Parameter specification passed to [`crate::TextRenderer::render_with_params`] and
/// [`expand_params`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ParamSpec<'a> {
    /// Single level / single row of `FixPoint` parameters (Eidolons, Traces, Relics, Buffs).
    Single(&'a [i64]),
    /// Min-to-max level range for Character Skills (e.g. `"50% (Lv.1) -> 100% (Lv.10)"`).
    Range {
        /// Starting level number (e.g. `1`).
        min_lv: u32,
        /// Parameter values at `min_lv`.
        min_params: &'a [i64],
        /// Ending level number (e.g. `10` for Skill/Ultimate/Talent, `6` for Basic ATK).
        max_lv: u32,
        /// Parameter values at `max_lv`.
        max_params: &'a [i64],
    },
    /// Multiple discrete level rows for Light Cones S1..S5 (e.g. `"30%/38%/45%/53%/60%"`).
    Multi(&'a [&'a [i64]]),
    /// Single level / single row of plain `f64` parameters (`Float[]` Excel fields).
    SingleF64(&'a [f64]),
    /// Min-to-max level range of plain `f64` parameters.
    RangeF64 {
        /// Starting level number.
        min_lv: u32,
        /// Parameter values at `min_lv`.
        min_params: &'a [f64],
        /// Ending level number.
        max_lv: u32,
        /// Parameter values at `max_lv`.
        max_params: &'a [f64],
    },
    /// Multiple discrete level rows of plain `f64` parameters.
    MultiF64(&'a [&'a [f64]]),
    /// Single row of plain signed integer parameters (`Int[]` / scalar `Int` Excel fields).
    SingleInt(&'a [i64]),
    /// Single row of owned `String` text parameters.
    SingleStrings(&'a [String]),
    /// Single row of borrowed `&str` text parameters.
    SingleStrs(&'a [&'a str]),
    /// Single row of heterogeneous [`ParamValue`] entries (mixing numbers and strings).
    Values(&'a [ParamValue<'a>]),
}

impl ParamSpec<'_> {
    /// Returns the primary numeric value at 0-based index `idx` as `f64`, if present and numeric.
    ///
    /// Useful for dynamic macros such as `#{miracle:excel_K}` (which reads `ParamList[K - 1]`)
    /// or `#{gblackboard:FruitBuffCount}` (initial `ParamList[0]`).
    #[must_use]
    pub fn get_f64(&self, idx: usize) -> Option<f64> {
        match *self {
            Self::Single(slice) => slice.get(idx).copied().map(fixpoint_to_f64),
            Self::Range { min_params, .. } => min_params.get(idx).copied().map(fixpoint_to_f64),
            Self::Multi(levels) => levels
                .first()
                .and_then(|l| l.get(idx))
                .copied()
                .map(fixpoint_to_f64),
            Self::SingleF64(slice) => slice.get(idx).copied().filter(|v| v.is_finite()),
            Self::RangeF64 { min_params, .. } => {
                min_params.get(idx).copied().filter(|v| v.is_finite())
            }
            Self::MultiF64(levels) => levels
                .first()
                .and_then(|l| l.get(idx))
                .copied()
                .filter(|v| v.is_finite()),
            Self::SingleInt(slice) => slice.get(idx).map(|&v| v as f64),
            Self::SingleStrings(slice) => slice
                .get(idx)
                .and_then(|s| s.trim().parse::<f64>().ok())
                .filter(|v| v.is_finite()),
            Self::SingleStrs(slice) => slice
                .get(idx)
                .and_then(|s| s.trim().parse::<f64>().ok())
                .filter(|v| v.is_finite()),
            Self::Values(slice) => slice.get(idx).copied().and_then(ParamValue::as_f64),
        }
    }

    /// Returns the number of parameters in the primary row of this specification.
    #[must_use]
    pub fn len(&self) -> usize {
        match *self {
            Self::Single(s) | Self::SingleInt(s) => s.len(),
            Self::Range { min_params, .. } => min_params.len(),
            Self::Multi(levels) => levels.first().map_or(0, |l| l.len()),
            Self::SingleF64(s) => s.len(),
            Self::RangeF64 { min_params, .. } => min_params.len(),
            Self::MultiF64(levels) => levels.first().map_or(0, |l| l.len()),
            Self::SingleStrings(s) => s.len(),
            Self::SingleStrs(s) => s.len(),
            Self::Values(s) => s.len(),
        }
    }

    /// Returns `true` if the primary row of this specification has no parameters.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// Formats a plain `f64` value according to `fmt` and optional `%` scaling (multiplying by `100`
/// when `is_percent` is `true`).
#[must_use]
pub fn format_f64(mut val: f64, fmt: ParamFormat, is_percent: bool) -> String {
    if is_percent {
        val *= 100.0;
    }

    let mut out = match fmt {
        ParamFormat::Integer | ParamFormat::Fixed(0) => {
            let rounded = round_fixpoint_decimal(val, 0);
            format!("{rounded:.0}")
        }
        ParamFormat::Fixed(prec) => {
            let rounded = round_fixpoint_decimal(val, prec);
            let prec_usize = usize::from(prec);
            let s = format!("{rounded:.prec_usize$}");
            normalize_negative_zero(s)
        }
        ParamFormat::Minimal => format_minimal(val),
    };

    if is_percent {
        out.push('%');
    }
    out
}

/// Formats a single raw `FixPoint` value according to `fmt` and optional `%` scaling.
#[must_use]
pub fn format_fixpoint(raw: i64, fmt: ParamFormat, is_percent: bool) -> String {
    format_f64(fixpoint_to_f64(raw), fmt, is_percent)
}

/// Formats a single [`ParamValue`] according to `fmt` and optional `%` scaling.
#[must_use]
pub fn format_param_value(val: ParamValue<'_>, fmt: ParamFormat, is_percent: bool) -> String {
    match val {
        ParamValue::FixPoint(raw) => format_fixpoint(raw, fmt, is_percent),
        ParamValue::Float(v) => format_f64(v, fmt, is_percent),
        ParamValue::Int(v) => {
            if !is_percent
                && matches!(
                    fmt,
                    ParamFormat::Integer | ParamFormat::Fixed(0) | ParamFormat::Minimal
                )
            {
                v.to_string()
            } else {
                format_f64(v as f64, fmt, is_percent)
            }
        }
        ParamValue::Text(s) => {
            if is_percent {
                if let Ok(num) = s.trim().parse::<f64>()
                    && num.is_finite()
                {
                    return format_f64(num, fmt, true);
                }
                if s.ends_with('%') {
                    s.to_owned()
                } else {
                    format!("{s}%")
                }
            } else {
                s.to_owned()
            }
        }
    }
}

/// Formats a Light Cone parameter across superimposition levels (S1..S5) as slash-separated values,
/// collapsing to a single value if identical across all levels.
#[must_use]
pub fn format_light_cone_param(level_values: &[i64], fmt: ParamFormat, is_percent: bool) -> String {
    let f64_vals: Vec<f64> = level_values.iter().copied().map(fixpoint_to_f64).collect();
    format_multi_f64(&f64_vals, fmt, is_percent)
}

fn format_multi_f64(level_values: &[f64], fmt: ParamFormat, is_percent: bool) -> String {
    let Some((&first, rest)) = level_values.split_first() else {
        return String::new();
    };
    let first_str = format_f64(first, fmt, is_percent);
    if rest.is_empty() {
        return first_str;
    }

    let mut formatted = Vec::with_capacity(level_values.len());
    formatted.push(first_str);
    let mut all_equal = true;
    for &val in rest {
        let s = format_f64(val, fmt, is_percent);
        if s != formatted[0] {
            all_equal = false;
        }
        formatted.push(s);
    }

    if all_equal {
        formatted.swap_remove(0)
    } else {
        formatted.join("/")
    }
}

/// Formats a Character Skill parameter across `(min_lv, max_lv)` as
/// `"50% (Lv.1) -> 100% (Lv.10)"`, or a single value when constant across levels.
#[must_use]
pub fn format_skill_param(
    min_lv: u32,
    min_raw: i64,
    max_lv: u32,
    max_raw: i64,
    fmt: ParamFormat,
    is_percent: bool,
) -> String {
    format_range_f64(
        min_lv,
        fixpoint_to_f64(min_raw),
        max_lv,
        fixpoint_to_f64(max_raw),
        fmt,
        is_percent,
    )
}

fn format_range_f64(
    min_lv: u32,
    min_val: f64,
    max_lv: u32,
    max_val: f64,
    fmt: ParamFormat,
    is_percent: bool,
) -> String {
    let min_str = format_f64(min_val, fmt, is_percent);
    if min_lv == max_lv {
        return min_str;
    }
    let max_str = format_f64(max_val, fmt, is_percent);
    if min_str == max_str {
        min_str
    } else {
        format!("{min_str} (Lv.{min_lv}) -> {max_str} (Lv.{max_lv})")
    }
}

/// Expands all bracketed `#N[fmt]%?` and bare `#N` (`LegacyParameter`) placeholders in `text`
/// using `params`.
///
/// - Bracketed `#N[i]%` / `#N[f1]%` multiplies numeric values by `100` and appends `'%'`.
/// - Bare `#N` formats with [`ParamFormat::Minimal`] without scaling any trailing `'%'` (so
///   `#1%` with `50.0` renders `"50%"`, matching HSR's `LegacyParameter` processor).
/// - Out-of-bounds parameter indices, unrecognized format specifiers, `#{...}` macros, hex color
///   codes, and `<#1::Entity>`-style identifiers are left untouched.
#[must_use]
pub fn expand_params(text: &str, params: ParamSpec<'_>) -> String {
    if !text.contains('#') {
        return text.to_owned();
    }

    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len);
    let mut i = 0;

    while i < len {
        if bytes[i] == b'#' {
            if let Some((consumed, idx_1based, fmt, is_percent)) =
                parse_bracketed_placeholder(&text[i..])
                && let Some(rendered) = render_param_at(params, idx_1based, fmt, is_percent)
            {
                out.push_str(&rendered);
                i += consumed;
                continue;
            }

            let prev_byte = if i > 0 { Some(bytes[i - 1]) } else { None };
            if let Some((consumed, idx_1based)) = parse_bare_placeholder(&text[i..], prev_byte)
                && let Some(rendered) =
                    render_param_at(params, idx_1based, ParamFormat::Minimal, false)
            {
                out.push_str(&rendered);
                i += consumed;
                continue;
            }
        }

        // Advance by one UTF-8 character.
        let Some(ch) = text[i..].chars().next() else {
            break;
        };
        out.push(ch);
        i += ch.len_utf8();
    }

    out
}

fn render_param_at(
    params: ParamSpec<'_>,
    idx_1based: usize,
    fmt: ParamFormat,
    is_percent: bool,
) -> Option<String> {
    let idx = idx_1based.checked_sub(1)?;
    match params {
        ParamSpec::Single(slice) => {
            let &raw = slice.get(idx)?;
            Some(format_fixpoint(raw, fmt, is_percent))
        }
        ParamSpec::Range {
            min_lv,
            min_params,
            max_lv,
            max_params,
        } => {
            let &min_raw = min_params.get(idx)?;
            let &max_raw = max_params.get(idx)?;
            Some(format_skill_param(
                min_lv, min_raw, max_lv, max_raw, fmt, is_percent,
            ))
        }
        ParamSpec::Multi(levels) => {
            if levels.is_empty() {
                return None;
            }
            let mut vals = Vec::with_capacity(levels.len());
            for level in levels {
                vals.push(*level.get(idx)?);
            }
            Some(format_light_cone_param(&vals, fmt, is_percent))
        }
        ParamSpec::SingleF64(slice) => {
            let &val = slice.get(idx)?;
            Some(format_f64(val, fmt, is_percent))
        }
        ParamSpec::RangeF64 {
            min_lv,
            min_params,
            max_lv,
            max_params,
        } => {
            let &min_val = min_params.get(idx)?;
            let &max_val = max_params.get(idx)?;
            Some(format_range_f64(
                min_lv, min_val, max_lv, max_val, fmt, is_percent,
            ))
        }
        ParamSpec::MultiF64(levels) => {
            if levels.is_empty() {
                return None;
            }
            let mut vals = Vec::with_capacity(levels.len());
            for level in levels {
                vals.push(*level.get(idx)?);
            }
            Some(format_multi_f64(&vals, fmt, is_percent))
        }
        ParamSpec::SingleInt(slice) => {
            let &val = slice.get(idx)?;
            Some(format_param_value(ParamValue::Int(val), fmt, is_percent))
        }
        ParamSpec::SingleStrings(slice) => {
            let s = slice.get(idx)?;
            Some(format_param_value(
                ParamValue::Text(s.as_str()),
                fmt,
                is_percent,
            ))
        }
        ParamSpec::SingleStrs(slice) => {
            let &s = slice.get(idx)?;
            Some(format_param_value(ParamValue::Text(s), fmt, is_percent))
        }
        ParamSpec::Values(slice) => {
            let &val = slice.get(idx)?;
            Some(format_param_value(val, fmt, is_percent))
        }
    }
}

/// Parses an optional `[<fmt>]%?` suffix at the start of `s`.
///
/// Returns `(bytes_consumed, format, is_percent)`.
pub(crate) fn parse_bracket_format_suffix(s: &str) -> Option<(usize, ParamFormat, bool)> {
    let bytes = s.as_bytes();
    if bytes.first() != Some(&b'[') {
        return None;
    }
    let mut pos = 1;
    let fmt_start = pos;
    while pos < bytes.len() && bytes[pos] != b']' {
        if pos - fmt_start > 8 {
            return None;
        }
        pos += 1;
    }
    if bytes.get(pos) != Some(&b']') {
        return None;
    }

    let fmt = ParamFormat::parse(&s[fmt_start..pos]).ok()?;
    pos += 1; // skip ']'

    let is_percent = bytes.get(pos) == Some(&b'%');
    if is_percent {
        pos += 1;
    }

    Some((pos, fmt, is_percent))
}

/// Parses `#<digits>[<fmt>]%?` at the start of `s`.
///
/// Returns `(bytes_consumed, index_1based, format, is_percent)`.
fn parse_bracketed_placeholder(s: &str) -> Option<(usize, usize, ParamFormat, bool)> {
    let bytes = s.as_bytes();
    if bytes.first() != Some(&b'#') {
        return None;
    }

    let mut pos = 1;
    let digits_start = pos;
    while pos < bytes.len() && bytes[pos].is_ascii_digit() {
        pos += 1;
    }
    if pos == digits_start {
        return None;
    }
    let idx_1based: usize = s[digits_start..pos].parse().ok()?;
    if idx_1based == 0 {
        return None;
    }

    let (suffix_len, fmt, is_percent) = parse_bracket_format_suffix(&s[pos..])?;
    Some((pos + suffix_len, idx_1based, fmt, is_percent))
}

/// Parses bare `#<digits>` (`LegacyParameter`) at the start of `s`, enforcing boundary safety
/// guards so `{TextID#1}`, `{MCV#1}`, `&#160;`, `#{...}`, `#1[bad]`, hex colors (`#1a2b3c`),
/// and `<#1::Entity>` are never corrupted.
///
/// Single trailing `:` (such as `"• #1: #2"`) and trailing `%` (such as `"#1%"`) are permitted;
/// trailing `%` is NOT consumed so it remains literal text without multiplying by 100.
fn parse_bare_placeholder(s: &str, prev_byte: Option<u8>) -> Option<(usize, usize)> {
    let bytes = s.as_bytes();
    if bytes.first() != Some(&b'#') {
        return None;
    }

    // Do not match if immediately preceded by ASCII alphanumeric, '_', or '&'.
    if let Some(prev) = prev_byte
        && (prev.is_ascii_alphanumeric() || prev == b'_' || prev == b'&')
    {
        return None;
    }

    let mut pos = 1;
    let digits_start = pos;
    while pos < bytes.len() && bytes[pos].is_ascii_digit() {
        pos += 1;
    }
    if pos == digits_start {
        return None;
    }
    let idx_1based: usize = s[digits_start..pos].parse().ok()?;
    if idx_1based == 0 {
        return None;
    }

    // Check following boundary: reject `[`, ASCII alphanumeric, `_`, or `::`.
    if let Some(&next) = bytes.get(pos) {
        if next == b'[' || next.is_ascii_alphanumeric() || next == b'_' {
            return None;
        }
        if next == b':' && bytes.get(pos + 1) == Some(&b':') {
            return None;
        }
    }

    Some((pos, idx_1based))
}

/// Rounds `val` half-away-from-zero at `prec` decimal places, compensating for tiny
/// `FixPoint` binary quantization drift (e.g. `0.525 * 100.0 == 52.4999999907` -> `53.0`).
fn round_fixpoint_decimal(val: f64, prec: u8) -> f64 {
    let factor = 10_f64.powi(i32::from(prec));
    let shifted = val * factor;
    let nudged = if shifted == 0.0 {
        0.0
    } else {
        shifted + shifted.signum() * 1e-5
    };
    let rounded = nudged.round() / factor;
    if rounded == 0.0 { 0.0 } else { rounded }
}

fn format_minimal(val: f64) -> String {
    let mut s = String::new();
    let _ = write!(s, "{val:.6}");
    if s.contains('.') {
        while s.ends_with('0') {
            s.pop();
        }
        if s.ends_with('.') {
            s.pop();
        }
    }
    normalize_negative_zero(s)
}

fn normalize_negative_zero(s: String) -> String {
    if let Some(rest) = s.strip_prefix('-')
        && rest.bytes().all(|b| b == b'0' || b == b'.')
    {
        return rest.to_owned();
    }
    s
}
