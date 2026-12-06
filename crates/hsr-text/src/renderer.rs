//! High-level [`TextRenderer`], lookup traits, and rendering options.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::hash::BuildHasher;

use serde::{Deserialize, Serialize};
use unicode_normalization::UnicodeNormalization as _;

use crate::brace::{expand_braces, expand_lookups};
use crate::fixpoint::{ParamSpec, ParamValue, expand_params};
use crate::hash::text_hash64;
use crate::language::Language;
use crate::macro_expand::expand_hash_macros;
use crate::xml::{expand_semantic_xml_tags, strip_xml_tags};

/// Controls how `{F#A}{M#B}` / `{M#B}{F#A}` gender branches are rendered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GenderMode {
    /// Emit `A` if `A == B`, otherwise `"{A}/{B}"` (default).
    #[default]
    Both,
    /// Emit only the female (`{F#...}`) branch.
    Female,
    /// Emit only the male (`{M#...}`) branch.
    Male,
}

/// Configuration options for [`TextRenderer`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RenderOptions {
    /// Target language (determines fullwidth vs halfwidth parentheses when `keep_ruby` is `true`).
    pub language: Language,
    /// Optional custom Trailblazer nickname replacing `{NICKNAME}`.
    ///
    /// Defaults to `None`, which preserves `"{NICKNAME}"` verbatim.
    pub nickname: Option<String>,
    /// Gender branch rendering mode. Defaults to [`GenderMode::Both`].
    pub gender: GenderMode,
    /// Whether to preserve ruby readings (`{RUBY_B#top}base{RUBY_E#}`).
    ///
    /// Defaults to `false`, stripping ruby annotations to `base`.
    /// When `true`, renders `base（top）` for `cn`/`cht`/`jp` and `base (top)` for all other
    /// languages (including `en` and `kr`).
    pub keep_ruby: bool,
}

impl RenderOptions {
    /// Creates default rendering options for `language`:
    /// - `nickname: None` (`{NICKNAME}` preserved verbatim)
    /// - `gender: GenderMode::Both`
    /// - `keep_ruby: false` (ruby stripped to `base`)
    #[must_use]
    pub const fn new(language: Language) -> Self {
        Self {
            language,
            nickname: None,
            gender: GenderMode::Both,
            keep_ruby: false,
        }
    }

    /// Sets a custom nickname to replace `{NICKNAME}`.
    #[must_use]
    pub fn with_nickname(mut self, nickname: impl Into<String>) -> Self {
        self.nickname = Some(nickname.into());
        self
    }

    /// Sets the [`GenderMode`] for `{F#...}` / `{M#...}` branches.
    #[must_use]
    pub const fn with_gender(mut self, gender: GenderMode) -> Self {
        self.gender = gender;
        self
    }

    /// Sets whether ruby annotations (`{RUBY_B#top}base{RUBY_E#}`) are kept.
    #[must_use]
    pub const fn with_keep_ruby(mut self, keep_ruby: bool) -> Self {
        self.keep_ruby = keep_ruby;
        self
    }
}

impl Default for RenderOptions {
    fn default() -> Self {
        Self::new(Language::En)
    }
}

/// Lookup provider for resolving recursive `{TextID#...}` tokens.
pub trait TextLookup {
    /// Looks up raw `TextMap` text by its `u64` `xxHash64` key.
    fn lookup_hash64(&self, hash64: u64) -> Option<Cow<'_, str>>;

    /// Looks up raw `TextMap` text by the string argument inside `{TextID#key}`.
    ///
    /// The default implementation hashes `key` via [`text_hash64`] and delegates to
    /// [`Self::lookup_hash64`]; if that returns `None` and `key` parses as a decimal `u64`,
    /// it falls back to looking up that numeric hash directly.
    fn lookup_key(&self, key: &str) -> Option<Cow<'_, str>> {
        if let Some(text) = self.lookup_hash64(text_hash64(key)) {
            return Some(text);
        }
        if let Ok(id) = key.parse::<u64>() {
            return self.lookup_hash64(id);
        }
        None
    }
}

/// Lookup provider for resolving `{TEXTJOIN#N}` tokens.
pub trait TextJoinLookup {
    /// Looks up the default `TextJoinItem` text for `TextJoinID = id`.
    fn lookup_text_join(&self, id: u32) -> Option<Cow<'_, str>>;
}

/// Lookup provider for resolving HSR dynamic `#{name:args}` / `#{name}` macros and
/// data-bearing semantic XML tags (`<gridfightinfo ...>`, `<property ...>`).
pub trait DynamicMacroLookup {
    /// Resolves a `#{name:args}` (or `#{name}` with empty `args`) macro token.
    ///
    /// Receives the active [`ParamSpec`] (if any) so macros such as `#{miracle:excel_K}` or
    /// `#{gblackboard:FruitBuffCount}` can inspect the enclosing row's parameters.
    /// Return `None` to preserve the original macro token verbatim.
    fn resolve_hash_macro(
        &self,
        _name: &str,
        _args: &str,
        _params: Option<&ParamSpec<'_>>,
    ) -> Option<String> {
        None
    }

    /// Resolves a data-bearing semantic XML tag (`<gridfightinfo ...>` or `<property ...>`)
    /// before general XML tag stripping.
    ///
    /// `tag_name` is normalized to lowercase (`"gridfightinfo"` or `"property"`), and `attrs`
    /// contains the trimmed attribute string (without any trailing `/`).
    /// Return `None` to fall back to standard XML tag stripping.
    fn resolve_xml_semantic_tag(&self, _tag_name: &str, _attrs: &str) -> Option<String> {
        None
    }
}

/// Default no-op [`DynamicMacroLookup`] implementation that leaves all `#{...}` macros
/// untouched and lets semantic XML tags fall through to standard XML stripping.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NoopMacroLookup;

impl DynamicMacroLookup for NoopMacroLookup {}

impl<T: DynamicMacroLookup + ?Sized> DynamicMacroLookup for &T {
    fn resolve_hash_macro(
        &self,
        name: &str,
        args: &str,
        params: Option<&ParamSpec<'_>>,
    ) -> Option<String> {
        (**self).resolve_hash_macro(name, args, params)
    }

    fn resolve_xml_semantic_tag(&self, tag_name: &str, attrs: &str) -> Option<String> {
        (**self).resolve_xml_semantic_tag(tag_name, attrs)
    }
}

impl<T: TextLookup + ?Sized> TextLookup for &T {
    fn lookup_hash64(&self, hash64: u64) -> Option<Cow<'_, str>> {
        (**self).lookup_hash64(hash64)
    }

    fn lookup_key(&self, key: &str) -> Option<Cow<'_, str>> {
        (**self).lookup_key(key)
    }
}

impl<T: TextJoinLookup + ?Sized> TextJoinLookup for &T {
    fn lookup_text_join(&self, id: u32) -> Option<Cow<'_, str>> {
        (**self).lookup_text_join(id)
    }
}

impl<S: BuildHasher> TextLookup for HashMap<u64, String, S> {
    fn lookup_hash64(&self, hash64: u64) -> Option<Cow<'_, str>> {
        self.get(&hash64).map(|s| Cow::Borrowed(s.as_str()))
    }
}

impl<S: BuildHasher> TextLookup for HashMap<u64, &str, S> {
    fn lookup_hash64(&self, hash64: u64) -> Option<Cow<'_, str>> {
        self.get(&hash64).copied().map(Cow::Borrowed)
    }
}

impl TextLookup for BTreeMap<u64, String> {
    fn lookup_hash64(&self, hash64: u64) -> Option<Cow<'_, str>> {
        self.get(&hash64).map(|s| Cow::Borrowed(s.as_str()))
    }
}

impl<S: BuildHasher> TextLookup for HashMap<String, String, S> {
    fn lookup_hash64(&self, hash64: u64) -> Option<Cow<'_, str>> {
        let key = hash64.to_string();
        self.get(&key).map(|s| Cow::Borrowed(s.as_str()))
    }

    fn lookup_key(&self, key: &str) -> Option<Cow<'_, str>> {
        self.get(key).map(|s| Cow::Borrowed(s.as_str()))
    }
}

impl TextLookup for BTreeMap<String, String> {
    fn lookup_hash64(&self, hash64: u64) -> Option<Cow<'_, str>> {
        let key = hash64.to_string();
        self.get(&key).map(|s| Cow::Borrowed(s.as_str()))
    }

    fn lookup_key(&self, key: &str) -> Option<Cow<'_, str>> {
        self.get(key).map(|s| Cow::Borrowed(s.as_str()))
    }
}

impl<S: BuildHasher> TextJoinLookup for HashMap<u32, String, S> {
    fn lookup_text_join(&self, id: u32) -> Option<Cow<'_, str>> {
        self.get(&id).map(|s| Cow::Borrowed(s.as_str()))
    }
}

impl<S: BuildHasher> TextJoinLookup for HashMap<u32, &str, S> {
    fn lookup_text_join(&self, id: u32) -> Option<Cow<'_, str>> {
        self.get(&id).copied().map(Cow::Borrowed)
    }
}

impl TextJoinLookup for BTreeMap<u32, String> {
    fn lookup_text_join(&self, id: u32) -> Option<Cow<'_, str>> {
        self.get(&id).map(|s| Cow::Borrowed(s.as_str()))
    }
}

/// Callback adapter implementing [`TextLookup`] from a `Fn(u64) -> Option<String>`.
pub struct FnTextLookup<F>(pub F);

impl<F> fmt::Debug for FnTextLookup<F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("FnTextLookup").finish_non_exhaustive()
    }
}

impl<F> TextLookup for FnTextLookup<F>
where
    F: Fn(u64) -> Option<String>,
{
    fn lookup_hash64(&self, hash64: u64) -> Option<Cow<'_, str>> {
        (self.0)(hash64).map(Cow::Owned)
    }
}

/// Callback adapter implementing [`TextLookup`] from a `Fn(&str) -> Option<String>`.
pub struct FnTextKeyLookup<F>(pub F);

impl<F> fmt::Debug for FnTextKeyLookup<F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("FnTextKeyLookup").finish_non_exhaustive()
    }
}

impl<F> TextLookup for FnTextKeyLookup<F>
where
    F: Fn(&str) -> Option<String>,
{
    fn lookup_hash64(&self, hash64: u64) -> Option<Cow<'_, str>> {
        let key = hash64.to_string();
        (self.0)(&key).map(Cow::Owned)
    }

    fn lookup_key(&self, key: &str) -> Option<Cow<'_, str>> {
        (self.0)(key).map(Cow::Owned)
    }
}

/// Callback adapter implementing [`TextJoinLookup`] from a `Fn(u32) -> Option<String>`.
pub struct FnTextJoinLookup<F>(pub F);

impl<F> fmt::Debug for FnTextJoinLookup<F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("FnTextJoinLookup").finish_non_exhaustive()
    }
}

impl<F> TextJoinLookup for FnTextJoinLookup<F>
where
    F: Fn(u32) -> Option<String>,
{
    fn lookup_text_join(&self, id: u32) -> Option<Cow<'_, str>> {
        (self.0)(id).map(Cow::Owned)
    }
}

/// Deterministic, OS-independent HSR `TextMap` renderer.
///
/// Pipeline order:
/// 1. Recursive `{TextID#...}` & `{TEXTJOIN#N}` expansion (cycle-safe, max depth 4).
/// 2. Literal `\n` (`0x5C 0x6E`), CRLF/CR -> LF `'\n'`, and NBSP (`\u{00A0}`) -> ASCII `' '`
///    normalization (before XML/macro parsing so `<PetPalQuestDesc\u{00A0}type=...>` and
///    `<icon\u{00A0}...>` are parsed cleanly).
/// 3. Dynamic `#{name:args}` / `#{name}` macro expansion via [`DynamicMacroLookup`] (when set).
/// 4. Data-bearing semantic XML tag expansion (`<gridfightinfo ...>`, `<property ...>`) via
///    [`DynamicMacroLookup`] (when set).
/// 5. Whitelist-based iterative XML tag stripping (inner tags first; `<br>` -> `'\n'`).
/// 6. `{BRACE}` token expansion (`{LAYOUT_*}`, `{SPACE}`, `{Img#}`, `{C#}`/`{C1..4#}`,
///    `{RUBY_B#}...{RUBY_E#}`, `{F#}{M#}`, `{NICKNAME}`).
/// 7. `#N[fmt]%?` and bare `#N` (`LegacyParameter`) parameter expansion (when `ParamSpec` is
///    provided).
/// 8. Final normalization: NBSP (`\u{00A0}`) -> ASCII `' '`, Unicode NFC normalization, and
///    per-line trailing whitespace trimming without breaking intentional paragraphs.
pub struct TextRenderer<'a> {
    options: RenderOptions,
    text_lookup: Option<&'a dyn TextLookup>,
    text_join_lookup: Option<&'a dyn TextJoinLookup>,
    macro_lookup: Option<&'a dyn DynamicMacroLookup>,
}

impl fmt::Debug for TextRenderer<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TextRenderer")
            .field("options", &self.options)
            .field("has_text_lookup", &self.text_lookup.is_some())
            .field("has_text_join_lookup", &self.text_join_lookup.is_some())
            .field("has_macro_lookup", &self.macro_lookup.is_some())
            .finish()
    }
}

impl<'a> TextRenderer<'a> {
    /// Creates a new renderer with the given [`RenderOptions`].
    #[must_use]
    pub const fn new(options: RenderOptions) -> Self {
        Self {
            options,
            text_lookup: None,
            text_join_lookup: None,
            macro_lookup: None,
        }
    }

    /// Attaches a [`TextLookup`] provider for resolving `{TextID#...}` tokens.
    #[must_use]
    pub const fn with_text_lookup(mut self, lookup: &'a dyn TextLookup) -> Self {
        self.text_lookup = Some(lookup);
        self
    }

    /// Attaches a [`TextJoinLookup`] provider for resolving `{TEXTJOIN#N}` tokens.
    #[must_use]
    pub const fn with_text_join_lookup(mut self, lookup: &'a dyn TextJoinLookup) -> Self {
        self.text_join_lookup = Some(lookup);
        self
    }

    /// Attaches a [`DynamicMacroLookup`] provider for resolving `#{...}` macros and
    /// data-bearing semantic XML tags (`<gridfightinfo>`, `<property>`).
    #[must_use]
    pub const fn with_macro_lookup(mut self, lookup: &'a dyn DynamicMacroLookup) -> Self {
        self.macro_lookup = Some(lookup);
        self
    }

    /// Returns a reference to the active [`RenderOptions`].
    #[must_use]
    pub const fn options(&self) -> &RenderOptions {
        &self.options
    }

    /// Renders raw `TextMap` text without numeric `#N[fmt]%` parameter expansion.
    #[must_use]
    pub fn render(&self, raw: &str) -> String {
        self.render_internal(raw, None)
    }

    /// Renders raw `TextMap` text with `#N[fmt]%` and bare `#N` parameter expansion using `params`.
    #[must_use]
    pub fn render_with_params(&self, raw: &str, params: ParamSpec<'_>) -> String {
        self.render_internal(raw, Some(params))
    }

    /// Convenience helper for single-row `FixPoint` parameters (Eidolons, Traces, Relics, Buffs).
    #[must_use]
    pub fn render_single(&self, raw: &str, params: &[i64]) -> String {
        self.render_internal(raw, Some(ParamSpec::Single(params)))
    }

    /// Convenience helper for single-row plain `f64` parameters (`Float[]` Excel fields).
    #[must_use]
    pub fn render_single_f64(&self, raw: &str, params: &[f64]) -> String {
        self.render_internal(raw, Some(ParamSpec::SingleF64(params)))
    }

    /// Convenience helper for single-row plain signed integer parameters (`Int[]` Excel fields).
    #[must_use]
    pub fn render_single_ints(&self, raw: &str, params: &[i64]) -> String {
        self.render_internal(raw, Some(ParamSpec::SingleInt(params)))
    }

    /// Convenience helper for single-row heterogeneous [`ParamValue`] parameters.
    #[must_use]
    pub fn render_single_values(&self, raw: &str, params: &[ParamValue<'_>]) -> String {
        self.render_internal(raw, Some(ParamSpec::Values(params)))
    }

    /// Convenience helper for Character Skills (`"50% (Lv.1) -> 100% (Lv.10)"`; single value if
    /// constant across `min_lv` and `max_lv`).
    #[must_use]
    pub fn render_skill(
        &self,
        raw: &str,
        min_lv: u32,
        min_params: &[i64],
        max_lv: u32,
        max_params: &[i64],
    ) -> String {
        self.render_internal(
            raw,
            Some(ParamSpec::Range {
                min_lv,
                min_params,
                max_lv,
                max_params,
            }),
        )
    }

    /// Convenience helper for Light Cones across superimposition levels S1..S5
    /// (`"30%/38%/45%/53%/60%"`; single value if constant across all levels).
    #[must_use]
    pub fn render_light_cone(&self, raw: &str, level_params: &[&[i64]]) -> String {
        self.render_internal(raw, Some(ParamSpec::Multi(level_params)))
    }

    fn render_internal(&self, raw: &str, params: Option<ParamSpec<'_>>) -> String {
        // 1. Recursive {TextID#...} and {TEXTJOIN#N} resolution.
        let step1 = expand_lookups(raw, self.text_lookup, self.text_join_lookup);

        // 2. Restore literal `\n` (0x5C 0x6E), normalize CRLF/CR to LF, and convert NBSP
        //    (\u{00A0}) to ASCII space BEFORE macro/XML parsing.
        let step2 = normalize_newlines_and_nbsp(&step1);

        // 3 & 4. Dynamic `#{...}` macro expansion and semantic XML tag expansion (`<gridfightinfo>`,
        //        `<property>`) before general XML stripping.
        let step3 = match self.macro_lookup {
            Some(lookup) => {
                let after_hash = expand_hash_macros(&step2, params.as_ref(), lookup);
                expand_semantic_xml_tags(&after_hash, lookup)
            }
            None => step2,
        };

        // 5. Whitelist-based XML stripping (innermost first, `<br>` -> `\n`).
        let step4 = strip_xml_tags(&step3);

        // 6. {BRACE} expansion ({LAYOUT_*}, {SPACE}, {Img#}, {C*#}, {RUBY_*}, {F#}/{M#}, {NICKNAME}).
        let step5 = expand_braces(&step4, &self.options);

        // 7. #N[fmt]%? and bare #N parameter expansion.
        let step6 = match params {
            Some(spec) => expand_params(&step5, spec),
            None => step5,
        };

        // 8. Final normalization: NBSP -> ASCII space, NFC, trim trailing spaces per line.
        finalize_text(&step6)
    }
}

fn normalize_newlines_and_nbsp(input: &str) -> String {
    let mut s = if input.contains("\\n") {
        input.replace("\\n", "\n")
    } else {
        input.to_owned()
    };
    if s.contains('\r') {
        s = s.replace("\r\n", "\n").replace('\r', "\n");
    }
    if s.contains('\u{00A0}') {
        s = s.replace('\u{00A0}', " ");
    }
    s
}

fn finalize_text(input: &str) -> String {
    // Replace NBSP (\u{00A0}) with regular ASCII space and apply Unicode NFC.
    let nfc: String = input
        .chars()
        .map(|c| if c == '\u{00A0}' { ' ' } else { c })
        .nfc()
        .collect();

    // Trim trailing horizontal whitespace per line without collapsing blank paragraph lines.
    if !nfc.contains('\n') {
        return nfc.trim_end_matches([' ', '\t']).to_owned();
    }

    let mut out = String::with_capacity(nfc.len());
    for (idx, line) in nfc.split('\n').enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        out.push_str(line.trim_end_matches([' ', '\t']));
    }
    out
}
