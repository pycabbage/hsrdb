//! Text rendering, `FixPoint` formatting, XML/brace markup handling, hashing, and NFC
//! normalization for Honkai: Star Rail `TextMap` strings.

#![forbid(unsafe_code)]

// Kept referenced so workspace-managed `regex` dependency triggers no unused-dependency warning
// while parsing uses faster zero-backtracking hand-written scanners.
use regex as _;

mod brace;
mod error;
mod fixpoint;
mod hash;
mod language;
mod macro_expand;
mod renderer;
mod xml;

pub use crate::brace::MAX_LOOKUP_DEPTH;
pub use crate::error::TextError;
pub use crate::fixpoint::{
    ParamFormat, ParamSpec, ParamValue, expand_params, f64_to_fixpoint_extended,
    f64_to_fixpoint_standard, fixpoint_to_f64, format_f64, format_fixpoint,
    format_light_cone_param, format_param_value, format_skill_param,
};
pub use crate::hash::{stable_hash32, text_hash64, xxhash64};
pub use crate::language::Language;
pub use crate::macro_expand::expand_hash_macros;
pub use crate::renderer::{
    DynamicMacroLookup, FnTextJoinLookup, FnTextKeyLookup, FnTextLookup, GenderMode,
    NoopMacroLookup, RenderOptions, TextJoinLookup, TextLookup, TextRenderer,
};
pub use crate::xml::{
    expand_semantic_xml_tags, is_whitelisted_tag, parse_xml_attr, strip_xml_tags,
};

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    #[test]
    fn language_enum_roundtrip_and_properties() {
        assert_eq!(Language::ALL.len(), 13);
        for (idx, &lang) in Language::ALL.iter().enumerate() {
            let expected_id = (idx + 1) as u32;
            assert_eq!(lang.language_type_id(), expected_id);
            assert_eq!(Language::from_language_type_id(expected_id), Ok(lang));
            assert_eq!(Language::from_code(lang.as_code()), Ok(lang));
            assert_eq!(
                Language::from_code(&lang.as_code().to_ascii_uppercase()),
                Ok(lang)
            );
            assert_eq!(lang.to_string(), lang.as_code());
            assert_eq!(lang.as_code().parse::<Language>(), Ok(lang));
            assert_ne!(lang.culture_code(), "");
            assert_ne!(lang.default_nickname(), "");
        }

        // Fullwidth ruby parentheses only for cn / cht / jp (NOT en / kr / others).
        assert!(Language::Cn.uses_fullwidth_ruby_parens());
        assert!(Language::Cht.uses_fullwidth_ruby_parens());
        assert!(Language::Jp.uses_fullwidth_ruby_parens());
        assert!(!Language::En.uses_fullwidth_ruby_parens());
        assert!(!Language::Kr.uses_fullwidth_ruby_parens());
        assert!(!Language::Fr.uses_fullwidth_ruby_parens());

        assert_eq!(
            Language::from_code("xx"),
            Err(TextError::UnknownLanguage("xx".to_owned()))
        );
        assert_eq!(
            Language::from_language_type_id(0),
            Err(TextError::UnknownLanguageTypeId(0))
        );
        assert_eq!(
            Language::from_language_type_id(14),
            Err(TextError::UnknownLanguageTypeId(14))
        );
    }

    #[test]
    fn stable_hash32_known_vectors_and_utf16() {
        // Empty string: h1 = 5381, h2 = 5381
        let expected_empty = i32::from_ne_bytes(
            5381u32
                .wrapping_add(5381u32.wrapping_mul(1_566_083_941))
                .to_ne_bytes(),
        );
        assert_eq!(stable_hash32(""), expected_empty);

        // Single ASCII char "A" (0x0041) updates only h1.
        let h1_a = ((5381u32 << 5).wrapping_add(5381)) ^ 0x0041;
        let expected_a = i32::from_ne_bytes(
            h1_a.wrapping_add(5381u32.wrapping_mul(1_566_083_941))
                .to_ne_bytes(),
        );
        assert_eq!(stable_hash32("A"), expected_a);

        // Two ASCII chars "AB" update h1 with 'A' and h2 with 'B'.
        let h2_b = ((5381u32 << 5).wrapping_add(5381)) ^ 0x0042;
        let expected_ab = i32::from_ne_bytes(
            h1_a.wrapping_add(h2_b.wrapping_mul(1_566_083_941))
                .to_ne_bytes(),
        );
        assert_eq!(stable_hash32("AB"), expected_ab);

        // Surrogate pair (UTF-16LE two code units: 0xD83D, 0xDE00).
        let h1_hi = ((5381u32 << 5).wrapping_add(5381)) ^ 0xD83D;
        let h2_lo = ((5381u32 << 5).wrapping_add(5381)) ^ 0xDE00;
        let expected_emoji = i32::from_ne_bytes(
            h1_hi
                .wrapping_add(h2_lo.wrapping_mul(1_566_083_941))
                .to_ne_bytes(),
        );
        assert_eq!(stable_hash32("\u{1F600}"), expected_emoji);

        // Deterministic HSR key hash check (AvatarRankConfig key format).
        let key = "AvatarRankDesc_100102";
        assert_eq!(stable_hash32(key), stable_hash32(key));
        assert_ne!(stable_hash32("AvatarRankDesc_100101"), stable_hash32(key));
    }

    #[test]
    fn xxhash64_and_text_hash64_vectors() {
        // Standard xxHash64(b"", seed = 0) test vector.
        assert_eq!(xxhash64(b""), 0xEF46_DB37_51D8_E999);
        assert_eq!(text_hash64(""), 0xEF46_DB37_51D8_E999);
        assert_eq!(
            text_hash64("BakedConfig/ExcelOutput/TalkSentenceConfig.bytes"),
            xxhash64(b"BakedConfig/ExcelOutput/TalkSentenceConfig.bytes")
        );
        // Official XXH64("a", 0) vector.
        assert_eq!(xxhash64(b"a"), 0xD24E_C4F1_A98C_6E5B);
        assert_eq!(text_hash64("a"), 0xD24E_C4F1_A98C_6E5B);
    }

    #[test]
    fn fixpoint_dual_mode_standard_and_extended() {
        // Standard mode (LSB 0): ONE = 1 << 33
        assert!((fixpoint_to_f64(0) - 0.0).abs() < 1e-12);
        assert!((fixpoint_to_f64(1i64 << 33) - 1.0).abs() < 1e-12);
        assert!((fixpoint_to_f64(1i64 << 32) - 0.5).abs() < 1e-12);
        assert!((fixpoint_to_f64(-(1i64 << 33)) - (-1.0)).abs() < 1e-12);
        assert!((fixpoint_to_f64(f64_to_fixpoint_standard(0.24)) - 0.24).abs() < 1e-9);
        assert!((fixpoint_to_f64(f64_to_fixpoint_standard(320.0)) - 320.0).abs() < 1e-9);

        // Extended mode (LSB 1): ONE = (1 << 26) | 1
        assert!((fixpoint_to_f64(1) - 0.0).abs() < 1e-12);
        assert!((fixpoint_to_f64((1i64 << 26) | 1) - 1.0).abs() < 1e-12);
        assert!((fixpoint_to_f64((1i64 << 25) | 1) - 0.5).abs() < 1e-12);
        let neg_one_ext = (-(1i64 << 25) << 1) | 1;
        assert!((fixpoint_to_f64(neg_one_ext) - (-1.0)).abs() < 1e-12);
        assert!((fixpoint_to_f64(f64_to_fixpoint_extended(1250.75)) - 1250.75).abs() < 1e-6);
    }

    #[test]
    fn param_formats_and_percent_handling() {
        let p_half = f64_to_fixpoint_standard(0.5);
        let p_quarter = f64_to_fixpoint_standard(0.2456);
        let p_three = f64_to_fixpoint_standard(3.0);
        let p_one_two = f64_to_fixpoint_standard(1.2);

        assert_eq!(format_fixpoint(p_half, ParamFormat::Integer, true), "50%");
        assert_eq!(format_fixpoint(p_half, ParamFormat::Fixed(0), true), "50%");
        assert_eq!(
            format_fixpoint(p_quarter, ParamFormat::Fixed(1), true),
            "24.6%"
        );
        assert_eq!(
            format_fixpoint(p_quarter, ParamFormat::Fixed(2), true),
            "24.56%"
        );
        assert_eq!(
            format_fixpoint(p_quarter, ParamFormat::Fixed(3), true),
            "24.560%"
        );
        assert_eq!(format_fixpoint(p_three, ParamFormat::Minimal, false), "3");
        assert_eq!(
            format_fixpoint(p_one_two, ParamFormat::Minimal, false),
            "1.2"
        );

        // Negative zero normalization
        let tiny_neg = f64_to_fixpoint_standard(-0.00001);
        assert_eq!(format_fixpoint(tiny_neg, ParamFormat::Integer, false), "0");
        assert_eq!(
            format_fixpoint(tiny_neg, ParamFormat::Fixed(1), false),
            "0.0"
        );
    }

    #[test]
    fn light_cone_s1_to_s5_scaling_and_constant() {
        let renderer = TextRenderer::new(RenderOptions::new(Language::En));
        let s1 = [
            f64_to_fixpoint_standard(0.30),
            f64_to_fixpoint_standard(2.0),
        ];
        let s2 = [
            f64_to_fixpoint_standard(0.375),
            f64_to_fixpoint_standard(2.0),
        ];
        let s3 = [
            f64_to_fixpoint_standard(0.45),
            f64_to_fixpoint_standard(2.0),
        ];
        let s4 = [
            f64_to_fixpoint_standard(0.525),
            f64_to_fixpoint_standard(2.0),
        ];
        let s5 = [
            f64_to_fixpoint_standard(0.60),
            f64_to_fixpoint_standard(2.0),
        ];
        let levels: [&[i64]; 5] = [&s1, &s2, &s3, &s4, &s5];

        let raw = "Increases Max HP by <color=#f29e38ff><unbreak>#1[i]%</unbreak></color> for <unbreak>#2[i]</unbreak> turn(s).";
        let output = renderer.render_light_cone(raw, &levels);
        assert_eq!(
            output,
            "Increases Max HP by 30%/38%/45%/53%/60% for 2 turn(s)."
        );
    }

    #[test]
    fn skill_min_to_max_level_scaling_and_constant() {
        let renderer = TextRenderer::new(RenderOptions::new(Language::En));
        let lv1 = [
            f64_to_fixpoint_standard(0.50),
            f64_to_fixpoint_standard(3.0),
        ];
        let lv10 = [
            f64_to_fixpoint_standard(1.00),
            f64_to_fixpoint_standard(3.0),
        ];
        let raw = "Deals <unbreak>#1[i]%</unbreak> ATK DMG for #2[i] turns.";
        let output = renderer.render_skill(raw, 1, &lv1, 10, &lv10);
        assert_eq!(
            output,
            "Deals 50% (Lv.1) -> 100% (Lv.10) ATK DMG for 3 turns."
        );

        // Basic ATK Lv.1 -> Lv.6
        let lv6 = [
            f64_to_fixpoint_standard(1.00),
            f64_to_fixpoint_standard(3.0),
        ];
        assert_eq!(
            renderer.render_skill("Deals #1[i]% ATK DMG.", 1, &lv1, 6, &lv6),
            "Deals 50% (Lv.1) -> 100% (Lv.6) ATK DMG."
        );

        // Decimal [f1]% skill scaling
        let d_min = [f64_to_fixpoint_standard(0.36)];
        let d_max = [f64_to_fixpoint_standard(0.495)];
        assert_eq!(
            renderer.render_skill("DEF -#1[f1]%", 1, &d_min, 15, &d_max),
            "DEF -36.0% (Lv.1) -> 49.5% (Lv.15)"
        );
    }

    #[test]
    fn nickname_preserved_by_default_and_replaced_when_overridden() {
        let default_renderer = TextRenderer::new(RenderOptions::new(Language::En));
        assert_eq!(default_renderer.options().nickname, None);
        assert_eq!(
            default_renderer.render("Welcome aboard, {NICKNAME}!"),
            "Welcome aboard, {NICKNAME}!"
        );

        let custom_renderer =
            TextRenderer::new(RenderOptions::new(Language::En).with_nickname("Stelle"));
        assert_eq!(
            custom_renderer.render("Welcome aboard, {NICKNAME}!"),
            "Welcome aboard, Stelle!"
        );
    }

    #[test]
    fn ruby_stripped_by_default_and_language_specific_when_kept() {
        let raw_jp = "{RUBY_B#こうえんすい}光円錐{RUBY_E#}と{RUBY_B#とおさかりん}遠坂凛{RUBY_E#}";
        let raw_en = "{RUBY_B#The Hunt}Lan{RUBY_E#}";

        // Default: keep_ruby == false -> stripped to base across all languages.
        for lang in [
            Language::Jp,
            Language::Cn,
            Language::Cht,
            Language::En,
            Language::Kr,
        ] {
            let r = TextRenderer::new(RenderOptions::new(lang));
            assert!(!r.options().keep_ruby);
            assert_eq!(r.render(raw_jp), "光円錐と遠坂凛");
            assert_eq!(r.render(raw_en), "Lan");
        }

        // keep_ruby == true -> fullwidth parens for cn/cht/jp.
        for lang in [Language::Cn, Language::Cht, Language::Jp] {
            let r = TextRenderer::new(RenderOptions::new(lang).with_keep_ruby(true));
            assert_eq!(
                r.render(raw_jp),
                "光円錐（こうえんすい）と遠坂凛（とおさかりん）"
            );
        }

        // keep_ruby == true -> halfwidth parens for en/kr/etc.
        for lang in [Language::En, Language::Kr, Language::De] {
            let r = TextRenderer::new(RenderOptions::new(lang).with_keep_ruby(true));
            assert_eq!(r.render(raw_en), "Lan (The Hunt)");
        }

        // Empty top reading does not emit empty parens.
        let r_jp = TextRenderer::new(RenderOptions::new(Language::Jp).with_keep_ruby(true));
        assert_eq!(r_jp.render("{RUBY_B#}星穹{RUBY_E#}"), "星穹");
    }

    #[test]
    fn gender_branches_pairs_and_standalone() {
        let both = TextRenderer::new(RenderOptions::new(Language::En));
        let female =
            TextRenderer::new(RenderOptions::new(Language::En).with_gender(GenderMode::Female));
        let male =
            TextRenderer::new(RenderOptions::new(Language::En).with_gender(GenderMode::Male));

        // Different branches: {F#A}{M#B} and reversed {M#B}{F#A}
        assert_eq!(both.render("{F#she}{M#he} left"), "she/he left");
        assert_eq!(both.render("{M#he}{F#she} left"), "she/he left");
        assert_eq!(female.render("{M#he}{F#she} left"), "she left");
        assert_eq!(male.render("{F#she}{M#he} left"), "he left");

        // Identical branches collapse to single A
        assert_eq!(both.render("{F#they}{M#they}"), "they");
        assert_eq!(both.render("{M#same}{F#same}"), "same");

        // Empty side in a pair
        assert_eq!(both.render("そう{F#}{M#だ}"), "そう/だ");
        assert_eq!(both.render("そう{F#わ}{M#}"), "そうわ/");

        // Standalone {F#A} / {M#B}
        assert_eq!(both.render("Hello {F#Ms. }Smith"), "Hello Ms. Smith");
        assert_eq!(female.render("Hello {F#Ms. }Smith"), "Hello Ms. Smith");
        assert_eq!(male.render("Hello {F#Ms. }Smith"), "Hello Smith");
        assert_eq!(both.render("Hello {M#Mr. }Smith"), "Hello Mr. Smith");
        assert_eq!(male.render("Hello {M#Mr. }Smith"), "Hello Mr. Smith");
        assert_eq!(female.render("Hello {M#Mr. }Smith"), "Hello Smith");

        // Nested brace inside gender branch ({NICKNAME})
        let custom = TextRenderer::new(RenderOptions::new(Language::Jp).with_nickname("開拓者"));
        assert_eq!(
            custom.render("{F#{NICKNAME}ちゃん}{M#{NICKNAME}くん}"),
            "開拓者ちゃん/開拓者くん"
        );
    }

    #[test]
    fn layout_space_img_color_wrappers_and_preserved_placeholders() {
        let renderer = TextRenderer::new(RenderOptions::new(Language::En));
        let raw = "{LAYOUT_MOBILE#Tap}{LAYOUT_KEYBOARD#Press [F]}{LAYOUT_CONTROLLER#Press A}{LAYOUT_CONTROLLER_PS#Press X}{LAYOUT_PS5#Press O}{SPACE}to interact.{Img#Icon_01} {C#Wrapped} {C1#One} {C4#Four} {BIRTH} {MCV#1} {0} {1} {RPGRepeatIndex}";
        assert_eq!(
            renderer.render(raw),
            "Press [F] to interact. Wrapped One Four {BIRTH} {MCV#1} {0} {1} {RPGRepeatIndex}"
        );
    }

    #[test]
    fn layout_group_prefers_keyboard_and_falls_back_to_first_non_empty() {
        let renderer = TextRenderer::new(RenderOptions::new(Language::En));

        // Keyboard present and non-empty -> emits keyboard variant.
        assert_eq!(
            renderer.render("{LAYOUT_MOBILE#Tap}{LAYOUT_KEYBOARD#Click}"),
            "Click"
        );

        // Missing keyboard -> falls back to first non-empty variant in contiguous group.
        assert_eq!(
            renderer.render("{LAYOUT_MOBILE#Tap}{LAYOUT_CONTROLLER#Press}"),
            "Tap"
        );

        // Empty keyboard -> falls back to first non-empty variant in contiguous group.
        assert_eq!(
            renderer.render("{LAYOUT_MOBILE#Tap}{LAYOUT_KEYBOARD#}{LAYOUT_CONTROLLER#Press}"),
            "Tap"
        );
        assert_eq!(
            renderer.render("{LAYOUT_KEYBOARD#}{LAYOUT_MOBILE#Tap}{LAYOUT_CONTROLLER#Press}"),
            "Tap"
        );
        assert_eq!(
            renderer.render("{LAYOUT_MOBILE#}{LAYOUT_KEYBOARD#}{LAYOUT_CONTROLLER#Press}"),
            "Press"
        );
        assert_eq!(
            renderer.render("{LAYOUT_MOBILE#Tap}{LAYOUT_KEYBOARD#{Img#Icon_01}}"),
            "Tap"
        );

        // All variants empty -> emits nothing.
        assert_eq!(renderer.render("{LAYOUT_MOBILE#}{LAYOUT_KEYBOARD#}"), "");

        // Separate contiguous groups in one string are resolved independently.
        assert_eq!(
            renderer.render(
                "{LAYOUT_MOBILE#Tap}{LAYOUT_CONTROLLER#Press} or {LAYOUT_MOBILE#Hold}{LAYOUT_KEYBOARD#Click}"
            ),
            "Tap or Click"
        );
    }

    #[test]
    fn xml_stripping_nested_attributes_and_prose_preservation() {
        let renderer = TextRenderer::new(RenderOptions::new(Language::En));

        // Nested <unbreak> inside <variable ...> attribute MUST NOT leak attribute text,
        // even when #1[i] expands to a string containing `->`!
        let lv1 = [f64_to_fixpoint_standard(0.5)];
        let lv10 = [f64_to_fixpoint_standard(1.0)];
        let nested = "<variable factor=<unbreak>#1[i]</unbreak> prop=ATK>Damage: <unbreak>#1[i]%</unbreak></variable>";
        assert_eq!(
            renderer.render_skill(nested, 1, &lv1, 10, &lv10),
            "Damage: 50% (Lv.1) -> 100% (Lv.10)"
        );

        // Literal angle-bracket prose MUST be preserved!
        let prose = "Track title: <Thinking of you at Aurum Alley> and <a quiet song> where x < y.";
        assert_eq!(renderer.render(prose), prose);

        // All 15 space-attribute tags + <br> + standard TMP/HSR tags
        let tags = "<icon SpriteName=Foo><property type=HP>HP</property> <gridfightinfo type=1>GF</gridfightinfo> <gridfightmod k=v>M</gridfightmod> <variableproperty k=v>VP</variableproperty> <bonfireoption id=1/> <PetPalQuestDesc id=2>Pet</PetPalQuestDesc> <textswitch a=1>TS</textswitch> <gridfightgamemod a=1>GM</gridfightgamemod> <anno id=1>A</anno> <gridfightcolor c=1>GC</gridfightcolor> <layerparam id=1>LP</layerparam> <quality q=5>Q</quality> <a type=OpenURL2 url=https://example.com>Link</a><br>Line 2<br/>Line 3<br />Line 4";
        assert_eq!(
            renderer.render(tags),
            "HP GF M VP  Pet TS GM A GC LP Q Link\nLine 2\nLine 3\nLine 4"
        );

        // Semantic tags + decoration tags including uppercase <I>
        let semantic = "<b>Bold</b> <I>Italic</I> <rhythm>Beat</rhythm> <MilitaryRank>General</MilitaryRank> <ActivatedNum>3</ActivatedNum> <AfterBattleBonusThreshold>5</AfterBattleBonusThreshold>";
        assert_eq!(renderer.render(semantic), "Bold Italic Beat General 3 5");
    }

    #[test]
    fn recursive_textid_and_textjoin_with_cycle_safety() {
        let mut texts: HashMap<u64, String> = HashMap::new();
        texts.insert(text_hash64("KEY_L1"), "L1({TextID#KEY_L2})".to_owned());
        texts.insert(text_hash64("KEY_L2"), "L2({TextID#KEY_L3})".to_owned());
        texts.insert(text_hash64("KEY_L3"), "L3({TextID#KEY_L4})".to_owned());
        texts.insert(text_hash64("KEY_L4"), "L4({TextID#KEY_L5})".to_owned());
        texts.insert(text_hash64("KEY_L5"), "TOO_DEEP".to_owned());
        // Direct & indirect cycle
        texts.insert(text_hash64("CYCLE_A"), "A->{TextID#CYCLE_B}".to_owned());
        texts.insert(text_hash64("CYCLE_B"), "B->{TextID#CYCLE_A}".to_owned());

        let mut joins: HashMap<u32, String> = HashMap::new();
        joins.insert(54, "<color=#fff>Warp Trotter</color>".to_owned());
        joins.insert(99, "Nested {TextID#KEY_L4}".to_owned());

        let renderer = TextRenderer::new(RenderOptions::new(Language::En))
            .with_text_lookup(&texts)
            .with_text_join_lookup(&joins);

        // Depth limit 4 stops before expanding KEY_L5.
        assert_eq!(
            renderer.render("{TextID#KEY_L1}"),
            "L1(L2(L3(L4({TextID#KEY_L5}))))"
        );

        // Cycle breaks cleanly without recursing infinitely.
        assert_eq!(
            renderer.render("{TextID#CYCLE_A}"),
            "A->B->{TextID#CYCLE_A}"
        );

        // TextJoin resolution + XML stripping inside resolved text.
        assert_eq!(
            renderer.render("Caught a {TEXTJOIN#54}!"),
            "Caught a Warp Trotter!"
        );
        assert_eq!(renderer.render("{TEXTJOIN#99}"), "Nested L4(TOO_DEEP)");

        // Missing keys remain verbatim.
        assert_eq!(
            renderer.render("{TextID#UNKNOWN} {TEXTJOIN#404}"),
            "{TextID#UNKNOWN} {TEXTJOIN#404}"
        );
    }

    #[test]
    fn literal_newlines_nbsp_nfc_and_paragraph_trimming() {
        let renderer = TextRenderer::new(RenderOptions::new(Language::Jp));

        // Literal `\n` (0x5C 0x6E), NBSP (\u{00A0}), NFD combining sequence (`か` + `\u{3099}` -> `が`),
        // trailing spaces on lines, and intentional blank paragraph line.
        let raw = "Skyler\u{00A0}Davenport   \\n\\nか\u{3099}んばる \t \\n行3  ";
        let output = renderer.render(raw);
        assert_eq!(output, "Skyler Davenport\n\nがんばる\n行3");
        assert!(!output.contains('\u{00A0}'));
        assert!(!output.contains('\r'));
    }

    #[test]
    fn callback_lookup_adapters_work() {
        let text_cb = FnTextKeyLookup(|k: &str| (k == "GREET").then(|| "Hello\\nWorld".to_owned()));
        let join_cb = FnTextJoinLookup(|id: u32| (id == 1).then(|| "Trailblazer".to_owned()));
        let renderer = TextRenderer::new(RenderOptions::new(Language::En))
            .with_text_lookup(&text_cb)
            .with_text_join_lookup(&join_cb);

        assert_eq!(
            renderer.render("{TextID#GREET}, {TEXTJOIN#1}!"),
            "Hello\nWorld, Trailblazer!"
        );
    }

    #[test]
    fn single_params_multidigit_oob_and_percent_after_closing_tag() {
        let renderer = TextRenderer::new(RenderOptions::new(Language::En));
        // March 7th E2 style single-row params + multi-digit #10 + Extended mode + OOB #99
        let params = [
            f64_to_fixpoint_standard(0.24),
            f64_to_fixpoint_standard(320.0),
            f64_to_fixpoint_standard(3.0),
            0,
            0,
            0,
            0,
            0,
            0,
            f64_to_fixpoint_extended(0.075),
        ];
        let raw =
            "Shield: <unbreak>#1[i]</unbreak>% + #2[i] for #3[m] turns (ext #10[i]%, oob #99[i]%).";
        assert_eq!(
            renderer.render_single(raw, &params),
            "Shield: 24% + 320 for 3 turns (ext 8%, oob #99[i]%)."
        );
        assert_eq!(
            ParamFormat::parse("bad"),
            Err(TextError::UnknownParamFormat("bad".to_owned()))
        );
    }

    #[test]
    fn ruby_and_gender_interplay_and_malformed_ruby() {
        let keep_jp = TextRenderer::new(RenderOptions::new(Language::Jp).with_keep_ruby(true));
        let strip_jp = TextRenderer::new(RenderOptions::new(Language::Jp));

        // Ruby inside gender branches
        let raw1 = "{F#{RUBY_B#わたし}私{RUBY_E#}}{M#{RUBY_B#おれ}俺{RUBY_E#}}";
        assert_eq!(strip_jp.render(raw1), "私/俺");
        assert_eq!(keep_jp.render(raw1), "私（わたし）/俺（おれ）");

        // Gender branch inside ruby base
        let raw2 = "{RUBY_B#ゆうしゃ}{F#彼女}{M#彼}{RUBY_E#}";
        assert_eq!(strip_jp.render(raw2), "彼女/彼");
        assert_eq!(keep_jp.render(raw2), "彼女/彼（ゆうしゃ）");

        // Stray or unclosed ruby markers are cleanly stripped
        assert_eq!(keep_jp.render("テスト{RUBY_E#}値"), "テスト値");
        assert_eq!(keep_jp.render("{RUBY_B#よみ}未閉鎖"), "未閉鎖");
    }

    #[test]
    fn nbsp_normalized_before_xml_tag_stripping() {
        let renderer = TextRenderer::new(RenderOptions::new(Language::Jp));

        // Real JP/CN bug: NBSP (\u{00A0}) immediately after tag name prevented strip_xml_tags
        // from recognizing `<PetPalQuestDesc\u{00A0}type=...>` and `<icon\u{00A0}...>`.
        let raw_pet = "祈りクエスト：<PetPalQuestDesc\u{00A0}type=1>達成済み</PetPalQuestDesc> <PetPalQuestDesc\u{00A0}type=praydrop\u{00A0}index=0/>";
        assert_eq!(renderer.render(raw_pet), "祈りクエスト：達成済み");

        let raw_icon = "獲得<icon\u{00A0}id=0>報酬";
        assert_eq!(renderer.render(raw_icon), "獲得報酬");

        // Direct `strip_xml_tags` also handles NBSP-delimited attributes.
        assert_eq!(
            strip_xml_tags("<PetPalQuestDesc\u{00A0}type=1>OK</PetPalQuestDesc>"),
            "OK"
        );
    }

    #[test]
    fn semantic_xml_tags_expanded_via_dynamic_macro_lookup() {
        struct SemanticLookup;
        impl DynamicMacroLookup for SemanticLookup {
            fn resolve_xml_semantic_tag(&self, tag_name: &str, attrs: &str) -> Option<String> {
                match tag_name {
                    "gridfightinfo" => {
                        let kind = parse_xml_attr(attrs, "type")?;
                        let id = parse_xml_attr(attrs, "id")?;
                        match (kind, id) {
                            ("item", "101") => Some("Red Gem".to_owned()),
                            ("item", "99999") => Some("Basic Weapon Box".to_owned()),
                            ("role", "1304") => Some("Aventurine".to_owned()),
                            _ => None,
                        }
                    }
                    "property" => {
                        let display = parse_xml_attr(attrs, "display").unwrap_or("");
                        if display.eq_ignore_ascii_case("icon") {
                            return Some(String::new());
                        }
                        match parse_xml_attr(attrs, "type")? {
                            "HPAddedRatio" | "ExtraHPAddedRatio1" => {
                                Some("HP Amplification".to_owned())
                            }
                            "ExtraAllDamageTypeAddedRatio1" => Some("DMG Amplification".to_owned()),
                            _ => None,
                        }
                    }
                    _ => None,
                }
            }
        }

        let lookup = SemanticLookup;
        let renderer =
            TextRenderer::new(RenderOptions::new(Language::En)).with_macro_lookup(&lookup);

        // Self-contained `<gridfightinfo>` (both with ASCII space and NBSP)
        let raw_items = "Obtains #1 \"<gridfightinfo type=item id=101>.\" After #2 Node(s), obtains \"<gridfightinfo\u{00A0}type=item\u{00A0}id=99999>.\"";
        assert_eq!(
            renderer.render_single_ints(raw_items, &[1, 2]),
            "Obtains 1 \"Red Gem.\" After 2 Node(s), obtains \"Basic Weapon Box.\""
        );

        // Paired `<gridfightinfo ...><name></gridfightinfo>` and `type=role`
        let raw_paired = "Deploy <gridfightinfo type=role id=1304 color=rarity><name></gridfightinfo> with <gridfightinfo type=item id=101><name></gridfightinfo>!";
        assert_eq!(
            renderer.render(raw_paired),
            "Deploy Aventurine with Red Gem!"
        );

        // `<property type=... display=all>` vs `display=icon`
        let raw_prop = "<unbreak>#2[i]%</unbreak> <property type=ExtraAllDamageTypeAddedRatio1 display=all>, <unbreak>#1[i]%</unbreak> <property type=HPAddedRatio display=all><property type=HPAddedRatio display=icon>";
        let params = [
            f64_to_fixpoint_standard(0.15),
            f64_to_fixpoint_standard(0.20),
        ];
        assert_eq!(
            renderer.render_single(raw_prop, &params),
            "20% DMG Amplification, 15% HP Amplification"
        );

        // `NoopMacroLookup` falls back cleanly to standard XML stripping.
        let noop = NoopMacroLookup;
        let noop_renderer =
            TextRenderer::new(RenderOptions::new(Language::En)).with_macro_lookup(&noop);
        assert_eq!(
            noop_renderer.render("<property type=HPAddedRatio display=all>HP</property>"),
            "HP"
        );
    }

    #[test]
    fn hash_macros_expanded_via_dynamic_macro_lookup() {
        struct MockMacroLookup;
        impl DynamicMacroLookup for MockMacroLookup {
            fn resolve_hash_macro(
                &self,
                name: &str,
                args: &str,
                params: Option<&ParamSpec<'_>>,
            ) -> Option<String> {
                match name {
                    "series_ref_skill_desc" if args == "UIText_SeriesSkillDescFormat,151129,2" => {
                        Some(
                            "• Silver Wolf: CRIT DMG +40%\n• {NICKNAME}: Team CRIT DMG +30%"
                                .to_owned(),
                        )
                    }
                    "room_comp_type" if args == "1" => Some("<u>Boss</u>".to_owned()),
                    "room_attribute" if args == "105" => Some("Wild Growth".to_owned()),
                    "miracle" => {
                        let id = if let Some(idx_str) = args.strip_prefix("excel_") {
                            let k = idx_str.parse::<usize>().ok()?;
                            params?.get_f64(k.checked_sub(1)?)?.round() as u32
                        } else {
                            args.parse::<u32>().ok()?
                        };
                        match id {
                            9062 => Some("Rotting Fruit of the Alien Tree".to_owned()),
                            9258 => Some("Golden Coin of Discord".to_owned()),
                            _ => None,
                        }
                    }
                    "PixAir" if args == "Damage" => Some("30/60/120".to_owned()),
                    "gblackboard" if args == "FruitBuffCount" => {
                        let initial = params?.get_f64(0)?;
                        Some(format!("{initial}"))
                    }
                    "gblackboard" if args == "BonusRatio" => Some("0.25".to_owned()),
                    "gblackboard" if args == "AlreadyPct" => Some("25.5%".to_owned()),
                    "keyword" if args == "7" => Some("Elation".to_owned()),
                    "gridfight_keep_win" => {
                        Some("Zero-Sum Game Season Consecutive Victory: #1".to_owned())
                    }
                    _ => None,
                }
            }
        }

        let lookup = MockMacroLookup;
        let renderer = TextRenderer::new(RenderOptions::new(Language::En).with_nickname("Stelle"))
            .with_macro_lookup(&lookup);

        // `#{series_ref_skill_desc:...}` (also expands `{NICKNAME}` when nickname is overridden)
        let raw_series =
            "Enhances Elation:\\n#{series_ref_skill_desc:UIText_SeriesSkillDescFormat,151129,2}";
        assert_eq!(
            renderer.render(raw_series),
            "Enhances Elation:\n• Silver Wolf: CRIT DMG +40%\n• Stelle: Team CRIT DMG +30%"
        );

        // `#{room_comp_type:1}`, `#{room_attribute:105}`, `#{keyword:7}` (strips returned `<u>`)
        assert_eq!(
            renderer.render("Enter #{room_comp_type:1} with #{room_attribute:105} (#{keyword:7})."),
            "Enter Boss with Wild Growth (Elation)."
        );

        // `#{miracle:excel_1}` reads ParamList[0], `#{miracle:9258}` uses literal ID
        let miracle_params = [f64_to_fixpoint_standard(9062.0)];
        assert_eq!(
            renderer.render_single(
                "Gain #{miracle:excel_1} or #{miracle:9258}.",
                &miracle_params
            ),
            "Gain Rotting Fruit of the Alien Tree or Golden Coin of Discord."
        );

        // `#{PixAir:Damage}` multi-level value
        assert_eq!(
            renderer.render("Deals #{PixAir:Damage} DMG."),
            "Deals 30/60/120 DMG."
        );

        // Trailing `[i]` / `[i]%` / `[f1]%` format suffix handling
        let gb_params = [f64_to_fixpoint_standard(1.0)];
        assert_eq!(
            renderer.render_single(
                "Blessings: #{gblackboard:FruitBuffCount}[i], Ratio: #{gblackboard:BonusRatio}[i]%, Done: #{gblackboard:AlreadyPct}[f1]%.",
                &gb_params
            ),
            "Blessings: 1, Ratio: 25%, Done: 25.5%."
        );

        // `#{gridfight_keep_win:...}` template expansion & unresolved `#{blackboard:Count}[i]` preserved
        assert_eq!(
            renderer.render("#{gridfight_keep_win:1,10,UIText_GridFightS2_Season1_WinningStreak} | #{blackboard:Count}[i]"),
            "Zero-Sum Game Season Consecutive Victory: #1 | #{blackboard:Count}[i]"
        );

        // JP literal `#` immediately before `{RUBY_B#...}` is NOT corrupted by hash macro parser!
        let jp_renderer =
            TextRenderer::new(RenderOptions::new(Language::Jp)).with_macro_lookup(&lookup);
        assert_eq!(
            jp_renderer.render("#{RUBY_B#こわ}壊{RUBY_E#}れた"),
            "#壊れた"
        );
    }

    #[test]
    fn legacy_bare_params_and_float_int_text_param_specs() {
        let renderer = TextRenderer::new(RenderOptions::new(Language::En));

        // Bare `#1` and bare `#1%` MUST NOT multiply by 100, while bracketed `#1[i]%` MUST multiply by 100!
        let float_params = [50.0_f64, 0.25_f64, 1.5_f64];
        assert_eq!(
            renderer.render_single_f64("Bare #1% vs bracketed #2[i]% vs decimal #3", &float_params),
            "Bare 50% vs bracketed 25% vs decimal 1.5"
        );

        // `SingleInt` (plain integers, e.g. ChallengeTargetConfig / MonopolyGoodsConfig)
        assert_eq!(
            renderer.render_single_ints(
                "Clear within #1[i] cycles for +#2% bonus (target #3).",
                &[10, 100, 30_000]
            ),
            "Clear within 10 cycles for +100% bonus (target 30000)."
        );

        // `SingleStrs` / `SingleStrings` for `UIText_SeriesSkillDescFormat` (`• #1: #2` & `・#1：#2`)
        let en_tpl = "• #1: #2";
        assert_eq!(
            renderer.render_with_params(en_tpl, ParamSpec::SingleStrs(&["Aha", "Elation +40%"])),
            "• Aha: Elation +40%"
        );
        let jp_tpl = "・#1：#2";
        let owned = vec!["銀狼LV.999".to_owned(), "会心ダメージ+40%".to_owned()];
        assert_eq!(
            renderer.render_with_params(jp_tpl, ParamSpec::SingleStrings(&owned)),
            "・銀狼LV.999：会心ダメージ+40%"
        );

        // Heterogeneous `ParamValue` (e.g. `RogueTournWeeklyDisplay.DescParams`)
        let mixed = [
            ParamValue::Text("Golden Blood"),
            ParamValue::Int(3),
            ParamValue::Float(0.4),
            ParamValue::FixPoint(f64_to_fixpoint_standard(1.25)),
        ];
        assert_eq!(
            renderer.render_single_values("Activate #1 #2 times: DMG +#3[i]% (×#4).", &mixed),
            "Activate Golden Blood 3 times: DMG +40% (×1.25)."
        );

        // `MultiF64` and `RangeF64`
        let f_lv1 = [0.3_f64, 2.0];
        let f_lv2 = [0.6_f64, 2.0];
        let f_lv3 = [1.2_f64, 2.0];
        let f_levels: [&[f64]; 3] = [&f_lv1, &f_lv2, &f_lv3];
        assert_eq!(
            renderer.render_with_params("Scale #1[i]% (#2)", ParamSpec::MultiF64(&f_levels)),
            "Scale 30%/60%/120% (2)"
        );
        assert_eq!(
            renderer.render_with_params(
                "Skill #1[i]% (#2)",
                ParamSpec::RangeF64 {
                    min_lv: 1,
                    min_params: &f_lv1,
                    max_lv: 10,
                    max_params: &f_lv3,
                }
            ),
            "Skill 30% (Lv.1) -> 120% (Lv.10) (2)"
        );

        // Safety guards: NEVER corrupt `#{...}`, hex colors, `<#1::Entity>`, `{MCV#1}`, `&#1;`,
        // unrecognized `#1[bad]`, or out-of-bounds `#99`.
        let safe_raw =
            "#{blackboard:Count}[i] #FFFFFF #1a2b3c <#1::Entity> {MCV#1} &#1; #1[bad] #99 real=#1";
        assert_eq!(
            renderer.render_single_ints(safe_raw, &[42]),
            "#{blackboard:Count}[i] #FFFFFF #1a2b3c <#1::Entity> {MCV#1} &#1; #1[bad] #99 real=42"
        );
    }

    #[test]
    fn all_public_types_implement_debug() {
        let r = TextRenderer::new(RenderOptions::default());
        let cb1 = FnTextLookup(|_: u64| None::<String>);
        let cb2 = FnTextKeyLookup(|_: &str| None::<String>);
        let cb3 = FnTextJoinLookup(|_: u32| None::<String>);
        let noop = NoopMacroLookup;
        let pv = ParamValue::Int(1);
        assert_ne!(format!("{r:?}"), "");
        assert_ne!(format!("{cb1:?}"), "");
        assert_ne!(format!("{cb2:?}"), "");
        assert_ne!(format!("{cb3:?}"), "");
        assert_ne!(format!("{noop:?}"), "");
        assert_ne!(format!("{pv:?}"), "");
    }
}
