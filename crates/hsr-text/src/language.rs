//! Supported Honkai: Star Rail text languages (`AllowedTextLanguage`).

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::TextError;

/// All 13 officially supported Honkai: Star Rail text languages (`LanguageType` 1..=13).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    /// Simplified Chinese (`zh-CN`, `LanguageType = 1`).
    Cn,
    /// Traditional Chinese (`zh-TW`, `LanguageType = 2`).
    Cht,
    /// English (`en-US`, `LanguageType = 3`).
    En,
    /// Korean (`ko-KR`, `LanguageType = 4`).
    Kr,
    /// Japanese (`ja-JP`, `LanguageType = 5`).
    Jp,
    /// French (`fr-FR`, `LanguageType = 6`).
    Fr,
    /// German (`de-DE`, `LanguageType = 7`).
    De,
    /// Spanish (`es-MX`, `LanguageType = 8`).
    Es,
    /// Portuguese (`pt-BR`, `LanguageType = 9`).
    Pt,
    /// Russian (`ru-RU`, `LanguageType = 10`).
    Ru,
    /// Thai (`th-TH`, `LanguageType = 11`).
    Th,
    /// Vietnamese (`vi-VN`, `LanguageType = 12`).
    Vi,
    /// Indonesian (`id-ID`, `LanguageType = 13`).
    Id,
}

impl Language {
    /// All 13 supported languages in canonical `LanguageType` order (`1..=13`).
    pub const ALL: [Self; 13] = [
        Self::Cn,
        Self::Cht,
        Self::En,
        Self::Kr,
        Self::Jp,
        Self::Fr,
        Self::De,
        Self::Es,
        Self::Pt,
        Self::Ru,
        Self::Th,
        Self::Vi,
        Self::Id,
    ];

    /// Returns the lowercase output directory / `DesignV` tag code (e.g. `"en"`, `"jp"`, `"cn"`).
    #[must_use]
    pub const fn as_code(self) -> &'static str {
        match self {
            Self::Cn => "cn",
            Self::Cht => "cht",
            Self::En => "en",
            Self::Kr => "kr",
            Self::Jp => "jp",
            Self::Fr => "fr",
            Self::De => "de",
            Self::Es => "es",
            Self::Pt => "pt",
            Self::Ru => "ru",
            Self::Th => "th",
            Self::Vi => "vi",
            Self::Id => "id",
        }
    }

    /// Parses a language code (case-insensitive, e.g. `"en"`, `"JP"`, `"cht"`).
    pub fn from_code(code: &str) -> Result<Self, TextError> {
        match code.trim().to_ascii_lowercase().as_str() {
            "cn" => Ok(Self::Cn),
            "cht" => Ok(Self::Cht),
            "en" => Ok(Self::En),
            "kr" => Ok(Self::Kr),
            "jp" => Ok(Self::Jp),
            "fr" => Ok(Self::Fr),
            "de" => Ok(Self::De),
            "es" => Ok(Self::Es),
            "pt" => Ok(Self::Pt),
            "ru" => Ok(Self::Ru),
            "th" => Ok(Self::Th),
            "vi" => Ok(Self::Vi),
            "id" => Ok(Self::Id),
            _ => Err(TextError::UnknownLanguage(code.to_owned())),
        }
    }

    /// Returns the numeric `LanguageType` identifier (`1..=13`) used by HSR protocols.
    #[must_use]
    pub const fn language_type_id(self) -> u32 {
        match self {
            Self::Cn => 1,
            Self::Cht => 2,
            Self::En => 3,
            Self::Kr => 4,
            Self::Jp => 5,
            Self::Fr => 6,
            Self::De => 7,
            Self::Es => 8,
            Self::Pt => 9,
            Self::Ru => 10,
            Self::Th => 11,
            Self::Vi => 12,
            Self::Id => 13,
        }
    }

    /// Resolves a numeric `LanguageType` identifier (`1..=13`) into a [`Language`].
    pub const fn from_language_type_id(id: u32) -> Result<Self, TextError> {
        match id {
            1 => Ok(Self::Cn),
            2 => Ok(Self::Cht),
            3 => Ok(Self::En),
            4 => Ok(Self::Kr),
            5 => Ok(Self::Jp),
            6 => Ok(Self::Fr),
            7 => Ok(Self::De),
            8 => Ok(Self::Es),
            9 => Ok(Self::Pt),
            10 => Ok(Self::Ru),
            11 => Ok(Self::Th),
            12 => Ok(Self::Vi),
            13 => Ok(Self::Id),
            _ => Err(TextError::UnknownLanguageTypeId(id)),
        }
    }

    /// Returns the BCP-47 culture code (e.g. `"ja-JP"`, `"en-US"`, `"zh-CN"`).
    #[must_use]
    pub const fn culture_code(self) -> &'static str {
        match self {
            Self::Cn => "zh-CN",
            Self::Cht => "zh-TW",
            Self::En => "en-US",
            Self::Kr => "ko-KR",
            Self::Jp => "ja-JP",
            Self::Fr => "fr-FR",
            Self::De => "de-DE",
            Self::Es => "es-MX",
            Self::Pt => "pt-BR",
            Self::Ru => "ru-RU",
            Self::Th => "th-TH",
            Self::Vi => "vi-VN",
            Self::Id => "id-ID",
        }
    }

    /// Returns `true` for CJK languages (`cn`, `cht`, `jp`) that render kept ruby annotations
    /// with fullwidth parentheses `base（top）` instead of halfwidth `base (top)`.
    #[must_use]
    pub const fn uses_fullwidth_ruby_parens(self) -> bool {
        matches!(self, Self::Cn | Self::Cht | Self::Jp)
    }

    /// Returns the game's `ConstValueCommon.Default_Nickname_*` fallback string for this language.
    ///
    /// Note that [`crate::RenderOptions`] preserves `"{NICKNAME}"` verbatim by default
    /// (`nickname: None`); callers may opt in to passing this string explicitly.
    #[must_use]
    pub const fn default_nickname(self) -> &'static str {
        match self {
            Self::Cn => "无名客",
            Self::Cht => "無名客",
            Self::En => "A Nameless",
            Self::Kr => "무명객",
            Self::Jp => "ナナシビト",
            Self::Fr => "Sans Nom",
            Self::De => "Namenlos",
            Self::Es => "Anónimo",
            Self::Pt => "Sem Nome",
            Self::Ru => "Безымянный",
            Self::Th => "ผู้มาเยือนนิรนาม",
            Self::Vi => "Khách Vô Danh",
            Self::Id => "Nameless",
        }
    }
}

impl fmt::Display for Language {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_code())
    }
}

impl FromStr for Language {
    type Err = TextError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::from_code(s)
    }
}
