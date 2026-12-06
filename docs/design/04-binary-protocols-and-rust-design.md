# 04. バイナリプロトコル仕様・Rust 実装アーキテクチャ設計

> **対象ビルド**: Honkai: Star Rail v4.7 Global / Cognosphere（`vendor/StarRail_4.7`, `OSPRODWin4.7.0`, ローカル rev `17006872`, CDN `DesignData` rev `17377843`）
> **Rust ツールチェーン（確認済み環境）**: `rustc 1.100.1` / `cargo 1.100.1` / `clippy 0.1.100` / `rustfmt 1.11.0-stable`（Rust Edition **2024**）
> **関連ドキュメント**: [01-overview-and-architecture.md](./01-overview-and-architecture.md) / [02-output-format-and-taxonomy.md](./02-output-format-and-taxonomy.md) / [03-extracted-examples.md](./03-extracted-examples.md)

本書は、Rust 実装フェーズで参照すべき**全バイナリフォーマット（`DesignData`＋`Asb`/`.playable`）・HTTP/Protobuf プロトコル・テキスト整形アルゴリズム・8 クレートワークスペース設計・実行時自己完結スキーマ導出＆`output/cache/` キャッシュ方式・OS 非依存／クロスバージョン設計・品質テスト計画**を過不足なく規定する。すべてのオフセット・エンディアン・型・RVA・実測値は、`vendor/StarRail_4.7`、`GameAssembly.dll`・`UnityPlayer.dll` 解析、復号済み IL2CPP メタデータ、およびライブ CDN 応答に対する独立検証で 100% 確認済みである。

---

## 1. ローカル起動設定ファイルのバイナリ仕様

`StarRail_Data/StreamingAssets/` 直下の設定ファイルは、`RPG.Utilities.dll` のビッグエンディアン `ByteBuffer`（`DDENCEMCKLN`）で直列化されている。文字列は **`u16 BE` バイト長 + UTF-8 生バイト**（NUL 終端なし）、配列は **`u32 BE` 要素数 + 要素列**、`bool` は **1 バイト**（`0x00`/`0x01`）である。

### 1.1 `BinaryVersion.bytes`（246 B — `RPG.GameCore.VersionData.Deserialize`, RVA `0xf33cd60`）

| オフセット | 型（エンディアン） | v4.7 実測値 | IL2CPP フィールド / 用途 |
|---:|---|---|---|
| `0x0000` | `str` (`u16 BE` + UTF-8) | `"V4.7Live"` | `VersionData.Branch` |
| `0x000a` | `u32 BE` | `17006872` (`0x01038118`) | `VersionData.Revision` |
| `0x000e` | `3 × u32 BE` | `(4, 7, 0)` | `MajorVersion`, `MinorVersion`, `PatchVersion` |
| `0x001a` | `15 × u32 BE` | `(0, 0, 17006872)` × 5 | `AssetVersion`（`EHNACJOODNL`: 5 サブシステム版数トリプル） |
| `0x0056` | `str` | `"20261029-0524"` | `VersionData.Time` |
| `0x0065` | `str` | `"PROD"` | `VersionData.PakType`（`E_PakType`: `DEV=0..PROD=5, PREbeta=6`） |
| `0x006b` | `str` | `""` | `VersionData.PakTypeDetail` |
| `0x006d` | `str` | `"StartAsset"` | `AssetVersion+0x18` |
| `0x0079` | `str` | `"StartDesignData"` | `AssetVersion+0x10` |
| `0x008a` | `str` | `"1404d25f6b"` | **`VersionData.DispatchSeed`**（10 桁 hex — **`query_gateway` 必須**） |
| `0x0096` | `str` | `"20261029-0524-V4.7Live-17006872-OSPRODWin4.7.0-OSLive"` | **`static VersionData.BuildId`**（`'-'` 分割の 5 番目 `[4]` が `version` クエリ文字列） |
| `0x00cd` | `str` | `"53292f77d31711f1a145bd97476ff874"` | `AssetVersion+0x20`（32 桁 hex リソース MD5。**`dispatch_seed` ではない**） |
| `0x00ef` | `u32 BE` | `17006872` | `VersionData.GameCoreVersion` |
| `0x00f3` | `bool` (`u8`) | `true` (`0x01`) | `VersionData.IsEnableExcludeAsset` |
| `0x00f4` | `str` (`u16 BE` + UTF-8) | `""` (`00 00`) | `VersionData.Sdk_PS_Client_Id`（PS 版等で非空になり得るため必ず `str` で読む） |

**`version` 文字列の導出規則**:
1. 第 1 優先: `BuildId.split('-').nth(4)`（v4.7 では `"OSPRODWin4.7.0"`）。
2. フォールバック: `format!("{prefix}{pak_type}Win{major}.{minor}.{patch}")`（`ClientConfig.ScriptDefines` に `"OVERSEA_BUILD"` を含めば `prefix = "OS"`、それ以外は `"CN"`）。

### 1.2 `ClientConfig.bytes`（201 B — `RPG.Client.ClientStartupConfig.Deserialize`, RVA `0xd4da800`）

| オフセット | 型（エンディアン） | v4.7 実測値 | IL2CPP フィールド |
|---:|---|---|---|
| `0x0000` | `str` | `"OverSeaLive"` | `ChannelName` |
| `0x000d` | `str` | `"com.HoYoverse.hkrpgoversea"` | `BundleIdentifier` |
| `0x0029` | `str` | `"Star Rail"` | `ProductName` |
| `0x0034` | `str` | `"OVERSEA_BUILD"` | `ScriptDefines` |
| `0x0043` | `u32 BE` + `str[]` | `2`: `os01`, `os02` の `/query_dispatch` URL | **`GlobalDispatchUrlList`** |
| `0x00b9` | `u32 BE` + `str[]` | `0` | `OriginTestGlobalDispatchUrlList` |
| `0x00bd` | `u32 BE` + `str[]` | `0` | `OriginCbGlobalDispatchUrlList` |
| `0x00c1` | `u32 BE` + `str[]` | `0` | `OriginLiveGlobalDispatchUrlList` |
| `0x00c5` | `i32 BE`（符号付き） | `0` | `DefaultServerIndex` |

*(補足: `DevConfig.bytes` 45 B は抽出器では参照不要。)*

---

## 2. 公開ログイン前 HTTP + Protobuf プロトコル仕様

ログインやアカウント認証は一切不要。すべて公開 HTTPS `GET`（`User-Agent: UnityPlayer/2019.4.34f1`）で、応答ボディは **標準 Base64 でエンコードされた Protobuf バイナリ** である。読み取るフィールドは ~10 個のみのため、外部 `.proto` コード生成器は使わず ~50 行の手書き Protobuf ワイヤデコーダで実装する。

### 2.1 Step 1: `query_dispatch`

- **エンドポイント**: `ClientConfig.GlobalDispatchUrlList` を順に試行（失敗時 `os01` → `os02` 自動フェイルオーバー）。
  - Primary: `https://globaldp-prod-os01.starrails.com/query_dispatch`
  - Backup: `https://globaldp-prod-os02.starrails.com/query_dispatch`
- **クエリパラメータ**:
  - `version=<dispatch_version>`（**必須**, 例: `OSPRODWin4.7.0`）
  - `is_new_format=1`（**必須**: 省略または `0` の場合 `retcode=3`）
  - `language_type=3`, `platform_type=3`, `channel_id=1`, `sub_channel_id=1`（クライアント標準パラメータ）
- **Protobuf 応答 (`GKFHJJFJDJG` / `Dispatch`)**:
  - `field 1` (`varint`): `retcode`（`0` のときは省略。非ゼロならエラー／次 URL へフェイルオーバー）
  - `field 2` (`string`): `msg`
  - `field 4` (`repeated message`, `JILJOLKDALE` / `RegionInfo`):
    - `field 1` (`string`): `name`（`prod_official_asia` / `prod_official_eur` / `prod_official_usa` / `prod_official_cht`）
    - `field 3` (`string`): `dispatch_url`（例: `https://prod-official-asia-dp01.starrails.com/query_gateway`）
    - `field 4` (`string`): `env_type`（`"2"`）
    - `field 5` (`string`): `display_name`（`"Asia"` 等）
    - `field 7` (`string`): `dispatch_url_backup`（`dp02` URL）

### 2.2 Step 2: `query_gateway`

- **エンドポイント**: 選択リージョンの `field 3`（失敗時は `field 7` へフェイルオーバー。全 4 グローバルリージョンで返却される CDN URL は完全同一）。
- **クエリパラメータ**:

| パラメータ | 値 | 必須 | 実測エラー挙動 |
|---|---|---|---|
| `version` | `OSPRODWin4.7.0` | **必須** | 省略すると `retcode=9` (`RET_SUB_CHANNEL_ERROR`: `"forbidden version: ..."`) |
| `dispatch_seed` | `1404d25f6b` | **必須** | 省略／不一致で `retcode=3` (`VersionError`: `"client version not match"`) |
| `platform_type` | `3` (PC/Windows) | **必須** | 省略で `retcode=7` (`RET_CDN_ERROR`: `"invalid base asset config"`)・`field 5` 欠落 |
| `language_type` | `3` (`1..13`) | 推奨 | `0` または `>=14` で `retcode=5` (`RET_LANGUAGE_ERROR`) |
| `is_need_url` | `1` | 推奨 | CDN URL 返却フラグ |
| `t` | `<unix_sec>` | 任意 | タイムスタンプ |
| `channel_id`, `sub_channel_id`, `account_type` | `1`, `1`, `1` | 任意 | グローバル公式チャネル |

- **Protobuf 応答 (`EBIPBHFLPHL` → `RPG.Client.ServerDispatchData._ParseServerDispatchData`, RVA `0xeb1b490`)**:

| フィールド番号 | ワイヤ型 | C# フィールド / 意味 | v4.7 ライブ実測例 |
|---:|---|---|---|
| **`5`** | `string` | **`_DesignDataBundleVersionUpdateUrl`**（`ex_resource_url`） | `https://autopatchos.starrails.com/design_data/V4.7Live/output_17377843_1b28a696e1f4_3acfccf30501b3` |
| `6` | `string` | `_AssetBundleVersionUpdateUrl`（Asb/RawRes/Audio/Video 共通、本ツールでは不使用） | `.../asb/V4.7Live/output_17211182_...` |
| `7` | `string` | `_LuaBundleVersionUpdateUrl`（本ツールでは不使用） | `.../lua/V4.7Live/output_17175930_...` |
| **`12`** | `varint` | **`retcode`**（`RPG.Client.ServerDispatchReturnCode`: `0=Success`, `3=VersionError`, `5=RET_LANGUAGE_ERROR`, `7=RET_CDN_ERROR`, `9=RET_SUB_CHANNEL_ERROR` 等。`0` 時は省略） | `0`（省略） |
| **`13`** | `string` | エラーメッセージ `msg` | `""`（省略） |
| `14` | `string` | `Name`（リージョン名） | `"prod_official_asia"` |
| `15` | `varint` | `EnableDesignDataBundleVersionUpdate` | `1` |

### 2.3 対応 13 言語 `LanguageType` 対照表

| `LanguageType` | `DesignV` `tag` / `--lang` | 言語 | `Textmap_{lang}` バンドルサイズ (v4.7) | `Textmap` 行数 | 参考: `Default_Nickname_*`（※既定は `{NICKNAME}` 保持） |
|---:|---|---|---:|---:|---|
| `1` | `cn` | 簡体字中国語 | `53.89 MiB` | `495,527` | `无名客` |
| `2` | `cht` | 繁体字中国語 | `54.02 MiB` | `492,796` | `無名客` |
| `3` | `en` | 英語 | `60.46 MiB` | `492,775` | `A Nameless` |
| `4` | `kr` | 韓国語 | `69.52 MiB` | `492,767` | `무명객` |
| `5` | `jp` | 日本語 | `70.71 MiB` | `492,775` | `ナナシビト` |
| `6` | `fr` | フランス語 | `67.77 MiB` | `492,771` | `Sans Nom` |
| `7` | `de` | ドイツ語 | `67.44 MiB` | `492,772` | `Namenlos` |
| `8` | `es` | スペイン語 | `64.11 MiB` | `492,771` | `Anónimo` |
| `9` | `pt` | ポルトガル語 | `64.52 MiB` | `492,772` | `Sem Nome` |
| `10` | `ru` | ロシア語 | `90.89 MiB` | `492,769` | `Безымянный` |
| `11` | `th` | タイ語 | `124.02 MiB` | `492,772` | `ผู้มาเยือนนิรนาม` |
| `12` | `vi` | ベトナム語 | `75.03 MiB` | `492,772` | `Khách Vô Danh` |
| `13` | `id` | インドネシア語 | `63.43 MiB` | `492,774` | `Nameless` |

---

## 3. `DesignData` コンテナ・マニフェスト・パスハッシュ仕様

### 3.1 CDN URL パス規則（`ex_resource_url` = `field 5` 配下）

1. マニフェストポインタ: `{ex_resource_url}/client/Windows/M_DesignV.bytes`（`SRMI` v3, 66 B）または `{ex_resource_url}/client/Windows/M_Design_ArchiveV.bytes`（JSONL, 657 B）。
2. インデックス本体: `{ex_resource_url}/client/Windows/DesignV_{content_hash}.bytes`（v4.7 で `2,307,298 B`）。
3. 各バンドルファイル:
   - **`tag == ""`**（共通バンドル `B0..B6` および `StartTextMap`）: `{ex_resource_url}/client/Windows/{md5}.bytes`
   - **`tag != ""`**（13 言語フル `TextMap`）: **`{ex_resource_url}/client/Windows/{tag}/{md5}.bytes`**（※`{tag}/` なしだと HTTP 404）。

### 3.2 `SRMI` v3 マニフェスト（`M_DesignV.bytes`, 66 B）

```text
0x00  [u8; 4]     magic        = b"SRMI"
0x04  u16 BE      version      = 3  (v2 の M_IFixV は 62 B で PrevPatch なし)
0x06  u16 BE      sub_version  = 1
0x08  u32 LE      total_size   = 66 (url_len == 0 時)
0x0c  u16 LE      sec_count    = 0
0x0e  u16 LE      sec_stride   = 12
0x10  3 × u32 LE  major, minor, patch_version  (例: 0, 0, 17377843)
0x1c  4 × u32 LE  content_hash (RPG.Client.ByteHash16: _HashA..D)  ※要注意!
0x2c  u64 LE      file_size    (DesignV_{md5}.bytes の厳密バイト長)
0x34  u64 LE      timestamp    (Unix epoch 秒)
0x3c  u16 LE      url_len      (+ [u8; url_len] BaseAssetsDownloadUrl)
0x3e+ u32 LE      prev_patch   (version >= 3 のみ)
```

> **重要（`ByteHash16` エンディアン注意）**: `SRMI` 内の `content_hash`（`+0x1c`, 16 B）は **`4 × u32 LE`**（`RPG.Client.ByteHash16 { _HashA, _HashB, _HashC, _HashD }`）として格納されている。ファイル名 MD5 文字列は各 `u32` を小文字 8 桁 hex に変換して連結する（`format!("{:08x}{:08x}{:08x}{:08x}", a, b, c, d)`）。一方、後述の `DesignV`（ビッグエンディアン）では同じ `ByteHash16` が `4 × u32 BE`＝通常の生 MD5 16 バイト順で格納される。

### 3.3 `DesignV_{md5}.bytes`（ビッグエンディアン v4 インデックス）

```text
Header (16 bytes, Big-Endian):
  0x00  u32 BE  magic             = 0x0000_00FF
  0x04  u32 BE  version           = 4
  0x08  u32 BE  bundle_count      (v4.7 CDN: 33)
  0x0c  u32 BE  total_entry_count (v4.7 CDN: 144,123)

Repeat bundle_count times:
  u64 BE    bundle_id        (== entries[0].sub_id)
  [u8; 16]  bundle_md5       (生 MD5 16 バイト -> 小文字 hex "{md5}.bytes")
  u64 BE    file_size        (バンドルファイルの厳密バイト長)
  u32 BE    sub_count
  Repeat sub_count times (16 bytes each):
    u64 BE  sub_id           (xxHash64(UTF-8(short_name), seed = 0))
    u32 BE  sub_size
    u32 BE  sub_offset       (連続パッキング; sum(sub_size) == file_size)
  u16 BE    tag_len
  [u8; tag_len] tag          ("" または "en", "jp", "cn", ...)
  u8        flags            (常に 0x80)
```

- **無圧縮・無暗号**: 全 33 バンドル（`1,191,092,918 B`）は圧縮ヘッダ・XOR 暗号を一切持たない。`&bundle[sub_offset .. sub_offset + sub_size]` で直接ペイロードを取得できる。
- **抽出時にダウンロードすべきバンドル**:
  - 共通バンドル: **`B0`** (`0.20 MiB`), **`B1`** (`128.02 MiB`), **`B2`** (`31.96 MiB`), **`B3`** (`0.25 MiB`), **`B4`** (`20.50 MiB`), **`B6`** (`5.17 MiB`) = 合計 **`186.10 MiB`**（`B5` `22.84 MiB` はテキスト 0 件、13 個の `StartTextMap` 計 `1.17 MiB` はフル `TextMap` の真部分集合のため省略可能。検証用途で `B0..B6` 全 7 共通バンドルを取得すると `208.93 MiB`、さらに 13 `StartTextMap` を含む全 `tag == ""` 20 バンドルでは `210.11 MiB`）。
  - 言語バンドル: `--lang` 指定言語の `tag == lang` バンドルのみ（既定 `en,jp,cn` で `60.46 + 70.71 + 53.89 = 185.06 MiB` → 必要最小合計 **`371.16 MiB`**、全 `tag == ""` 含め `395.17 MiB` で完結）。

### 3.4 `DesignV` `sub_id` パスハッシュ規則（`xxHash64`）

`IPHMMEIDKHM.HHPMEJLCAPC` (`0x1d627660`) → `DesignDataShortNameHash` (`0x1fef8430`) → `KCOMLCELHFC.PAKFEFGCHFM` (`0x1ef6b6d0`):

```rust
// 標準 xxHash64 (seed = 0)、大文字小文字変換・区切り変換なし
fn designv_sub_id(short_name: &str) -> u64 {
    xxhash_rust::xxh64::xxh64(short_name.as_bytes(), 0)
}

// GameCoreConfigLoader.JsonToBinaryPath (0x1e9081e0) 規則:
fn json_to_baked_path(rel_json_path: &str) -> String {
    let norm = rel_json_path.replace('\\', "/");
    let trimmed = norm.trim_start_matches('/');
    let stem = trimmed.strip_suffix(".json").unwrap_or(trimmed);
    format!("BakedConfig/{stem}.bytes")
}
```

- ExcelOutput 例: `"BakedConfig/ExcelOutput/TalkSentenceConfig.bytes"`, `"BakedConfig/ExcelOutputGameCore/AvatarRankConfig.bytes"`, `"BakedConfig/ExcelOutput/Textmap_jp.bytes"`。
- Story/Level Config 例: `"Story/Discussion/Mission/1030101/DS103010102.json"` → `"BakedConfig/Story/Discussion/Mission/1030101/DS103010102.bytes"`。

---

## 4. `TextMap` と `RPG.Client.TextID` のバイナリ仕様

### 4.1 `RPG.Client.TextID` デュアルハッシュ（`0x1ef8bcd0`）

`TextID` は元キー文字列から算出される 2 つのハッシュを持つ：
1. `hash: i32` — 2 レーン DJB2 `StableHash32`（UTF-16LE コードユニット単位、初期シード **`h1 = 5381u32, h2 = 5381u32`** [`0x1505`]、偶数・奇数コードユニットをそれぞれ `h = ((h << 5).wrapping_add(h)) ^ (c as u32)` [= `h.wrapping_mul(33) ^ c`] で更新し、最後に `h1.wrapping_add(h2.wrapping_mul(1566083941)) as i32` を返す）。
2. **`hash64: u64`** — 標準 `xxHash64(UTF-8(key), seed = 0)`。

> **必須規約**: `TextMap` のルックアップキーは**必ず `u64 hash64` を使う**。v4.7 では全 13 言語で `i32 hash` が **3 ペア衝突**（`-1408607729`, `337618646`, `1651268891`）する一方、`u64 hash64` の衝突は全 `6,408,813` 行で **0 件** である。

### 4.2 `Textmap_{lang}.bytes` ワイヤフォーマット（`TextmapRow.FromBinaryWithoutNew`, `0x1ee31ae0`）

`TextmapExcelTable` はインデックス付きテーブルのため、**先頭 `HashIndex` 1 バイトなし**で直接 `row_count` から始まる。`.binary_header.bytes` は不要で、線形走査 1 パスで全行を高速に読み込める：

```text
row_count : svarint32 (ZigZag LEB128)
Repeat row_count times:
  mask : uvarint64 (観測値: 0x03 または 0x07)
  if mask & 1 != 0:   // ID: RPG.Client.TextID (内部ビットマスクなし)
    hash32 : svarint32 (ZigZag LEB128)
    hash64 : uvarint64 (符号なし LEB128 — ZigZag なし!)
  if mask & 2 != 0:   // Text: string
    len    : uvarint32
    utf8   : [u8; len]  (改行は 2 バイト ASCII `\n` = 0x5C 0x6E; 生 LF/CR は 0 件)
  if mask & 4 != 0:   // HasParam: bool
    has_param : u8 (0x00 / 0x01; false 時は省略)
```

---

## 5. 統一バイナリシリアライザ `FCOEMCEDLNL` 完全仕様

`ExcelOutput`（`B2`/`B3`/`B4`: `2,192` データテーブル, `2,081` スキーマ）および `GameCoreConfigLoader` バイナリ設定（`B1`/`B6`: `96,246+` ファイル, `8,852` スキーマ）は、共通のストリームリーダ `FCOEMCEDLNL`・LEB128 コーデック `MOMNMLHNPLH.BIKABOFADBP` (`0x1e3f0720`)・プリミティブ補助群 `NJLMNDLDGNF` を共有する。

### 5.1 ファイルフレーミングの差異

| 対象 | 先頭 `HashIndex` 1 バイト | 行数プレフィックス | 備考 |
|---|---|---|---|
| **`ExcelOutput` 非インデックス標準テーブル（`2,055` 個）** | **あり**（`0x00`） | `row_count: svarint32` | 空ファイルは `[0x00]` (1 B) または `[0x00, 0x00]` (2 B) |
| **`ExcelOutput` インデックス／シャードテーブル（`129` 個）** | **なし** | `row_count: svarint32` | 43 個の `.binary_header.bytes` に対応。`*LD.bytes` シャードを含め全データファイルを個別に線形読込して統合する（ヘッダ不要） |
| **`ExcelOutput` 例外カスタム `IndexKey` テーブル（`8` 個）** | **なし** | `row_count: svarint32` | `GuideChallengeData`, `GuideChallengeTab`, `GuideRogueData`, `GuideRogueTab`, `RaidConfig`, `RaidConfigLD`, `RogueTalkNameColor`, `SpecialNPCData`（実行時導出スキーマ `HSRS` の `has_hash_index` フラグで厳密管理） |
| **`B1` / `B6` `GameCoreConfigLoader` 設定ファイル** | **なし** | **なし** | 先頭バイト 0 から直ちにルートオブジェクト（またはポリモーフィックルートの `uvarint type_id`、例: `SharedRuntimeGroup` の `RtLevelGroupInfoBase`）を開始 |

### 5.2 存在ビットマスクと全ワイヤ型仕様

すべての直列化オブジェクト（`reads_bytes == true` の場合）は、スキーマに記録された **`mask_words` 個**（厳密に **`0` [`reads_bytes == false`]、`1` [`IMOBOOHNHAM`]、`2` [`ABIMIPAIIEH`]、または `4` [`NEHCCAFEBNL`]** — **`3` は存在しない**）の **符号なし LEB128 `u64`** ビットマスクで始まり、セットされたビット `b` の昇順にフィールドが続く（未セットは既定値）。

> **重要（`mask_words` とビット順）**:
> - `mask_words` は **`ceil((max_bit + 1) / 64)` から再計算してはならない**。v4.7 実データで `AudioConfig`（`max_bit=159`）・`FiveDimMoveConfig`（`150`）・`GameCoreConstValue`（`151`）は `NEHCCAFEBNL` のため常に **4 語**（`ceil=3` ではない）を読み、`LevelGroupInfo`（`max_bit=49`）は `ABIMIPAIIEH` のため **2 語**（`ceil=1` ではない）を読む。必ずスキーマの `mask_words` 値をそのまま使用する。
> - **ビット順は IL2CPP メモリオフセット順と異なる**ため、必ず実行時導出スキーマ定義（`SchemaRegistry` / `HSRS`、§8）に従う。

| カテゴリ | C# 型 | ワイヤエンコーディング |
|---|---|---|
| **1 バイトスカラー** | `bool`, `byte`, `sbyte` | 生 1 バイト（`bool`: `!= 0`） |
| **符号付き整数・ハッシュ** | `short`, `int`, `long`, `FixPoint`, `StringHash`, `DateTime` | **ZigZag LEB128 (`svarint`)**: `((u >> 1) as i64) ^ -((u & 1) as i64)` |
| **符号なし整数** | `ushort`, `uint`, `ulong`, 文字列長, ポリモーフィック `type_id` | **符号なし LEB128 (`uvarint`)**（ZigZag なし） |
| **列挙型 (`enum`)** | 全 C# `enum`（`NJLMNDLDGNF.OJNNBEJLDIJ<E>` @ `0x17df2600`） | `Enum.GetUnderlyingType(E)` による **3 値分岐**（`HSRS` の `enum_wire: u8` で確定管理）：符号付き（`sbyte`/`short`/`int`/`long` — 全 `635` Excel enum も含む）→ **`svarint` (`0`)**、符号なし多バイト（`ushort`/`uint`/`ulong`）→ **`uvarint` (`1`)**、**`byte` (`0x17df275b`) → 生 1 バイト `raw_u8` (`2`)**（`>=128` で varint と差異あり） |
| **浮動小数点** | `float` / `double` | IEEE-754 LE `4 B` / `8 B` |
| **文字列** | `string`, `FilePath`, `FormatString` | `uvarint byte_len` + UTF-8 生バイト |
| **`RPG.Client.TextID`** | 標準 (`textid_bin`) / 稀な文字列上書き (`textid_str`) | 標準: `svarint32 hash32` + `uvarint64 hash64`（内部マスクなし）。文字列上書き: `string` を読み `xxHash64(utf8, 0)` |
| **`RPG.GameCore.JsonEnum`** | `JsonEnum` | `2 × uvarint` (`category_id`, `value_id`) |
| **ベクトル・行列・カーブ** | `FixVec2`/`IVec2` (`2×svarint`), `FixVec3`/`IVec3` (`3×svarint`), `MVector2`/`FloatCurveFrame` (`2×f32 LE`), `MVector3` (`3×f32 LE`), `MColor`/`MRect`/`BMAGJGLPIIF`/`Vector3CurveFrame` (`4×f32 LE`), `Vector4CurveFrame` (`5×f32 LE`), `CNHKFCHOEHK` (`16×f32 LE`) | 固定パック（内部ビットマスクなし） |
| **`DynamicFloat`** | `RPG.GameCore.DynamicFloat` (`0x1e865aa0`) | `u8 is_dynamic`: `0` → `svarint64 fixed_val` (`FixPoint`); `1` → `u8 op_cnt` + `u8[op_cnt]` + `u8 const_cnt` + `svarint64[const_cnt]` + `u8 hash_cnt` + `svarint32[hash_cnt]` |
| **`DynamicValue`** | `RPG.GameCore.DynamicValue` (`0x1e869b00`) | `svarint tag`: `0`=svarint64, `1`=f64 LE, `2`=bool, `3`=svarint cnt + `DV[cnt]`, `4`=svarint cnt + `(DV,DV)[cnt]`, `5`=string, その他=`Null` |
| **`DynamicValueLookup`** | `ENEIHJJPNPI` (`0x1e42f4b0`) | `cnt = uvarint & 0xFFFF`; 各要素: `svarint32 key_hash`, `bool is_dyn`; `is_dyn==true` なら `bool is_task` (`TaskConfig` ポリモーフィック or `DynamicFloat`) + `bool has_mm` + `bool has_pred` (+ 任意 `2×DynamicFloat`, `PropertyAdsorptionConfig`) + `ReadInfo`; `is_dyn==false` なら `svarint64 fixed` + `bool has_mm` (+ 任意 `2×svarint64`) + `ReadInfo`（`ReadInfo`: `u8 mode`; `!=0` なら `string` + `svarint32`） |
| **コレクション** | `T[]`, `List<T>`, `HashSet<T>`, `PooledList<T>`, `NativeContainer<T>`, `Dictionary<K,V>`, `PooledDictionary<K,V>` | **`svarint32 count`**（ZigZag！） + `count` 個の要素または `(K, V)` ペア |

### 5.3 デュアルモード `RPG.GameCore.FixPoint` デコード式（`0x1eefc0f0`）

`FixPoint` の生値 `raw: i64` は **LSB (`bit 0`) で固定小数点スケールを切り替える**：

```rust
#[inline]
pub fn fixpoint_to_f64(raw: i64) -> f64 {
    if (raw & 1) == 0 {
        // Standard モード: ONE_STANDARD = 2^33 (raw >> 1 を 2^32 で除算)
        (raw >> 1) as f64 / 4_294_967_296.0
    } else {
        // Extended モード: ONE_EXTENDED = 2^26 (raw >> 1 を 2^25 で除算)
        (raw >> 1) as f64 / 33_554_432.0
    }
}
```

### 5.4 ポリモーフィックディスパッチ仕様（`309` ディスパッチャ / `10,044` スロット）

基底型が `polymorphic_dispatchers` に含まれるフィールド／要素／ルートは、直前に `uvarint type_id` を読み込み、`(base_type, type_id) -> (concrete_deser_class, reads_bytes)` を解決して具象サブクラスをデコードする：

1. **静的デリゲート配列ディスパッチャ（`32` 基底型）**: `TaskConfig`（`4,074` スロット）、`PredicateConfig`（`658` スロット）、`MiAtomConfigBase`（`558`）等。
2. **インライン switch/分岐ディスパッチャ（`277` 基底型）**: `OptionTalkInfo`（`5`）、`SharedValue`（`9`）、`MunicipalChatActionBase`（`7`）、`RtLevelGroupInfoBase`（`3`）等。**1-based の `SwitchRefBase`（`1..13`）および `CaseContainerBase`（`1..5`）**を含め、全スロットの正確な `type_id` 番号が実行時導出スキーマ（`HSRS`）にそのまま格納されるため、ランタイムは単純なテーブル引きのみでよい。
3. **ゼロフィールド具象クラスの 2 パターン区別（必須）**:
   - **`reads_bytes == false`（真の 0 バイトサブクラス、`1,275` 型）**: `type_id` の後ろを **0 バイト**消費する（`0x00` マスクすら読まない）。
   - **`reads_bytes == true, fields.is_empty()`（テールコール 1 バイトサブクラス、例: `TargetFetchDialogueEntity`）**: フィールド数 0 でも **`uvarint` マスク 1 語（`0x00`）を消費**する。実行時導出スキーマ（`HSRS`）の `reads_bytes` フラグに従うことで `96,246 / 96,246`（100.0000%）の EOF 完全一致を保証する。

### 5.5 `Asb` / `.playable` タイムラインバイナリプロトコル仕様（Option A: `crates/hsr-asb`）

`PlayTimeline` 駆動カットシーンの厳密な任務帰属と `m_Start` 発話順復元を行うため、`crates/hsr-asb`（`#![forbid(unsafe_code)]`、`oozextract 0.5` + `lz4_flex`、Windows 専用 DLL ゼロ、OS 非依存）はローカル `Asb` から `B1`/`B6` が参照する `.playable` バンドルのみを O(1) 部分シークで解析する。

1. **`AsbV`（`SRAM` v5.1）& `BlockV`（`SRBM`）O(1) BDZ MPHF ルックアップ**:
   - `AsbV_<md5>.bytes`（ヘッダ `40 B`: `magic="SRAM"`, `ver=(5,1)`, `sec_cnt=8`, `6×u32 LE (c3, c4, seed1, c6, c7, seed2)`）および `BlockV`（`SRBM`）を読み、`Sec 0`（ブロック MD5 → `<md5>.block`）・`Sec 2`（バンドル `(block_idx, block_offset, bundle_size)`）・`Sec 3`（`buckets[c3]`）・`Sec 4`（`fp[c4]`）・`Sec 5`（`vals[c4]`）を参照する。
   - キーは **大文字小文字そのままの相対パス** に対する `key = xxHash64(UTF-8(raw_path), 0)` と Bob Jenkins `lookup2` 9 ステップ混合（`a = 0x9E3779B9 + lo`, `b = 0x9E3779B9 + hi`, `c = seed1 + 8`）による 3 ハッシュ BDZ MPHF：`idx = (buckets[a % c3] + buckets[b % c3] + buckets[c % c3]) % c4`、`fp[idx] == (a, b)` で `bundle_idx = vals[idx].0` を O(1) 解決する。
   - **ライブ v4.7 実測**: `B1`/`B6` 参照 `23,725` ユニークパス（`23,783` 参照）中 **`23,517 / 23,517`（`100.0000%`, `0` ミス）** を解決（残り `208` は未出荷／旧パス）。対象は全 `9,893` `.block` ファイルのうち **わずか `58` ファイル・`139.97 MiB`（`146,764,775 B` = `59.01 GiB` の `0.232%`、`23,516` ユニークバンドル）** のみ（オフディスク `SubPackId=2002` は `0` 件）。
2. **`ENCR` コンテナ・動的 `Mr0k` 復号・Pure Safe Rust 伸長**:
   - 全 `23,516` バンドルが `ENCR` v0（`25 B` ヘッダ、`flags=0x43`）、`BlocksInfo` は LZ4HC（`lz4_flex` の `safe-decode` + `checked-decode` で展開）、1 バンドル＝厳密に 1 CAB（`SerializedFile` v21、`enable_type_tree = 0`）。
   - データブロック `24,246` 個の内訳：`comp_type=6` 生 Oodle **`20,972`**（`Mermaid`/`Kraken`/`Leviathan` → `oozextract 0.5`、0 `unsafe`・0 FFI）、`comp_type=7` **`Mr0k` + Oodle `3,271` ブロック（`2,784` バンドル = `11.84%`）**、`comp_type=0` 無圧縮 `3`。
   - **動的 `Mr0k` 鍵導出（ゼロハードコード・OS 非依存）**: `UnityPlayer.dll` を OS にロードせず `std::fs::read` の不活性バイト列として読み込み、PE セクション走査で `mt19937_64` 乗数 `0x5851F42D4C957F2D` と `+0x120 B` 以内の `mov ecx, 0xB00`（`B9 00 0B 00 00`）を検出 → `seed` と `base_rva` を抽出して `RK[11]`/`ConstKey[16]`/`KeyBlock[128]` を導出、先頭 `mr0k` ブロックで復号後ヘッダが Oodle マジック `0x8C {0x06, 0x0A, 0x0C}` に一致＋Oodle 展開成功することで自己検証する（`~0.03s`、ハードコード鍵・RVA ゼロ）。
3. **自己完結ローカル `MonoScript` & 9 種対話／テキストクリップ（厳密 EOF 検証）**:
   - 全 `23,516` バンドルで **`ext_script_refs = 0`** であり、各 `MonoBehaviour`（`ClassID=114`）の `m_Script` が同一 CAB 内のローカル `ClassID=115` `MonoScript`（平文 `m_ClassName`/`m_Namespace`/`m_AssemblyName`）を指すため、`data.unity3d` や IL2CPP なしで 100% クラス識別できる。
   - `TrackAsset`（`m_Muted`, `m_Clips[].{m_Start, m_Duration, m_Asset}`）および全 9 種の対話／テキストクリップ（`PlaySimpleTalkClip` [`91,458`], `ScreenTransferTextClip` [`1,156`], `BPTalkClip` [`171`], `DebateClip` [`69`], `SimpleTalkMarkerClip` [`4,773` ≠0], `LiveStreamSwitchClip` [`62`: `Excel+B1+B6` に未出現の固有 **`21` `TextID`** を回収], `ShowSDFTextClip` [`185`: `29` 一致 / `19` 新規], `ShowFateShowCaptionDialogClip` [`5`], `DanmuAddSequenceClip` [`9`]）を厳密 EOF パースする。
   - **実測性能と回収精度**: **`23,516 / 23,516` をコールド `0.90 秒`**（`0` 展開失敗、`0` EOF エラー、`0` トラックエラー、`0` 未結合クリップ）で抽出し、**`output/cache/asb/{fingerprint}/playables.zst`** へキャッシュする（ウォーム **`< 20 ms`**、全 13 言語共通）。`TalkSentenceConfig` の厳密帰属率は **`60.50%` → `94.11%`（`234,138 / 248,808`）**、無アンカー `PlayTimeline` グラフは **`431 / 444`（`97.07%`、`93/97` 任務）** を厳密 `m_Start` 順に復元する。
   - **`--no-asb` & v4.8+ EOF ドリフト耐性**: `--no-asb` 指定時または `Asb/` 不在時は `DesignData` 単体へ自動フォールバックする。v4.8+ で stripped TypeTree のフィールド変更が起きても、`pos == body.len()` の厳密 EOF チェックが即座にドリフトを検知し、IL2CPP レイアウト補完または `DesignData` フォールバックへ安全にグレースフル劣化する。

---

## 6. テキスト整形・マークアップ処理パイプライン（`hsr-text`）

[02-output-format-and-taxonomy.md](./02-output-format-and-taxonomy.md) で定義された正規レンダリング規則を、Rust で単一パス／決定的パイプラインとして実装する：

1. **改行復元**: リテラル 2 文字 `\n`（`0x5C 0x6E`）→ 実改行 `'\n'`（LF）。
2. **`#N[fmt]%` 数値展開**（対象行に `ParamList` 等がある場合）:
   - `N` は 1-based インデックス。`%` が直続する場合は `fixpoint_to_f64(raw) * 100.0`。
   - 書式指定子: `[i]`（四捨五入整数）、`[f0]`〜`[f3]`（小数点以下 `K` 桁）、`[m]`（ミリ／時間等整形）。
   - **光円錐（S1〜S5）**: 値が変動するパラメータはスラッシュ連結インライン表記（例: **`30%/38%/45%/53%/60%`**）、不変なら単一値。
   - **キャラスキル**: 値が変動するパラメータは **`"50% (Lv.1) -> 100% (Lv.10)"`** 形式（通常攻撃は標準上限 **`Lv.6`**、戦闘スキル・必殺技・天賦は標準上限 **`Lv.10`**）、全レベル不変の定数パラメータは単一値のまま出力。
3. **`{BRACE}` トークン展開**:
   - `{TextID#...}` → 再帰的に `TextMap` 解決（循環防止の深さ上限 4）。
   - `{TEXTJOIN#N}` → `TextJoinConfig[N].DefaultItem` → `TextJoinItem` のテキストへ展開。
   - `{NICKNAME}` → **既定ではリテラル `{NICKNAME}` をそのまま保持**（自動置換しない）；CLI `--nickname <TEXT>` 指定時のみ指定文字列へ置換。
   - `{F#A}{M#B}` / `{M#B}{F#A}` → `--gender both` 時、`A == B` なら `A`、異なれば `A/B`（`female`/`male` 指定時は片方）。
   - `{RUBY_B#top}base{RUBY_E#}` → **既定ではルビを除去し本文 `base` のみを保持**；CLI `--keep-ruby`（既定 `false`）指定時のみ全角括弧言語（`cn,cht,jp`）で `base（top）`、その他（`en,kr` 等）で `base (top)` へ展開。
   - `{LAYOUT_KEYBOARD#K}`（他 `{LAYOUT_MOBILE#...}` / `{LAYOUT_CONTROLLER*#...}` と組）→ Keyboard/PC 案を採用。
   - `{SPACE}` → `" "`、`{Img#...}` → 除去、`{C#...}` / `{C1..4#...}` → ラッパのみ除去。
4. **XML リッチテキスト・動的タグ除去**（既知の EN 41 / JP・CN 42 タグをホワイトリスト処理）：
   - `<variable factor=<unbreak>#1[i]</unbreak> ...>` のような**属性内ネストタグ**を先に処理してから外側の `<tag attr=val ...>` / `</tag>` / `<tag .../>` を除去し、内包テキストのみ保持する。
   - ホワイトリスト外の地の文の `<...>`（例: `<Thinking of you at Aurum Alley>`）は**絶対に除去しない**。
5. **正規化**: Unicode **NFC**（`unicode-normalization`）、UTF-8（BOM なし）、LF 統一。

---

## 7. Rust ワークスペース・クレート設計

`INSTRUCTIONS.md` の規約（`crates/` 配下にライブラリ＋CLI、共通依存はルート `[workspace.dependencies]`、`rustfmt` & `clippy` 有効化）および**完全自己完結（外部データゼロ・`#![forbid(unsafe_code)]`）**要件に従い、循環依存ゼロの **8 クレート構成**（`crates/hsr-asb` を含む）とする。

### 7.1 クレート依存関係（厳密 DAG・循環なし）

```mermaid
flowchart TD
    CLI["crates/hsr-cli<br/>(バイナリ: hsrdb)"]
    EXT["crates/hsr-extractor<br/>(16 カテゴリ統合ビルダー・FK結合・出力・網羅検証)"]
    DISP["crates/hsr-dispatch<br/>(BinaryVersion/ClientConfig/Dispatch/Gateway/CDN並列取得)"]
    DD["crates/hsr-designdata<br/>(SRMI/DesignV/xxHash64/TextMap/FCOEMCEDLNL/4パスHSRP導出)"]
    SCH["crates/hsr-schema<br/>(HSRS/HSRPコーデック + iced-x86 Excel/Story/309ディスパッチャ導出)"]
    IL["crates/hsr-il2cpp<br/>(Safe Rust PE解析 + global/startup-metadata復号 + マイクロ評価器)"]
    ASB["crates/hsr-asb<br/>(AsbV SRAM BDZ MPHF + 動的Mr0k + oozextract/lz4_flex + .playable)"]
    TXT["crates/hsr-text<br/>(FixPoint・XML 42タグ・{BRACE}・NFC テキスト整形)"]

    CLI --> IL
    CLI --> SCH
    CLI --> DD
    CLI --> DISP
    CLI --> ASB
    CLI --> EXT
    DISP --> DD
    EXT --> DD
    EXT --> SCH
    EXT --> ASB
    EXT --> TXT
    DD --> SCH
    SCH --> IL
```

### 7.2 各クレートの責務と主要公開 API

| クレート | 種別 | 主な責務・主要型 |
|---|---|---|
| **`hsr-il2cpp`** | lib | Pure Safe Rust（`#![forbid(unsafe_code)]`、`memmap2`・OS 固有クレート不使用）によるクロスプラットフォーム実行時 IL2CPP メタデータ復元層。Pure Rust PE セクションリーダ `PeImage::open_sections`（Windows / Linux / macOS で `GameAssembly.dll` をロード／実行せず `.text`/`.rdata`/`.upx0` のみバイト読込）、5 段階構造アンカー発見（`MHY\0` → `il2cpp_codegen_register` → `MetadataRegistration`/`CodeGenModule`）、`iced-x86` 整数 ALU マイクロエバリュエータ（~350 LOC）による `MetadataCache` 10–12 関数の復号定数自動抽出、`Il2CppMetadata`（`images`, `types`, `fields`, `enum_underlying`, `methods`+RVA [`776,172`], `string_literals`, `rva_to_typeinfo`, `rva_to_methodinfo`）。ハードコードされた RVA・XOR 鍵・難読化名はゼロ（コールド `~80–150 ms`）。 |
| **`hsr-schema`** | lib | 実行時スキーマ＆ポリモーフィックディスパッチャ導出＋`output/cache/schema/{fingerprint}/` キャッシュ層（スキーマおよびパス索引はすべて実行時に動的導出し、必要時のみ `output/cache/schema/{fingerprint}/` へキャッシュする）。`SchemaDeriver`（Pure Rust `iced-x86` + `rayon` により `Il2CppMetadata` と `GameAssembly.dll` 対象関数スライス計 **`5.90 MiB`** [`Excel 1.34 MiB` + `Story/Dispatchers 4.56 MiB`] から全 `10,805` 型・`309` ディスパッチャ [`32` 配列 + `277` インライン、`10,044` スロット]・`2,192` Excel ファイル定義・`1,592` enum ワイヤ型を自動導出）、`SchemaRegistry`、`PathTable`、および `HSRS`/`HSRP` の Zstd シリアライザ／デシリアライザ。 |
| **`hsr-designdata`** | lib | ネットワーク非依存（`reqwest`/`rustls` 不使用）の純粋なバイナリ形式パーサ＋4 パス `HSRP` パス索引導出層。`SrmiManifest::parse`, `DesignVIndex::parse`, `designv_sub_id` (`xxHash64`), `DesignDataArchive`（`output/cache/designdata/<rev>/` 内のバンドル参照）、`TextMap`（`HashMap<u64, TextEntry>`）、`FcoReader`、`DynamicDecoder`（`decode_excel_table`・`decode_config_root`）、`Value` AST、`derive_path_table(archive, schema, string_literals)`（4 パスで全 `113,876` パスを自己導出、`~60–140 ms` 並列）。 |
| **`hsr-dispatch`** | lib | ネットワーク＆ローカル起動設定層（`hsr-designdata` の `SrmiManifest`/`DesignVIndex` を再利用）。`BinaryVersion::parse`, `ClientConfig::parse`, `query_dispatch`（`os01→os02` フェイルオーバー）, `query_gateway`（`dp01→dp02` フェイルオーバー）, `CdnDownloader`（並列取得＋ストリーミング MD5 検証＋`.part` 原子リネーム＋`output/cache/designdata/<rev>/` 管理）。 |
| **`hsr-asb`** | lib | Pure Safe Rust（`#![forbid(unsafe_code)]`、`oozextract 0.5` + `lz4_flex`、Windows 専用 DLL ゼロ、OS 非依存）の `.playable` タイムライン抽出層。`AsbV`（`SRAM` + Jenkins `lookup2` BDZ MPHF、`23,517/23,517`）& `BlockV`（`SRBM`）パーサ、`UnityPlayer.dll` 静的バイトからの動的 `Mr0k` 鍵導出＋Oodle マジック自己検証、`ENCR` コンテナ展開（`58/9,893` `.block` / `139.97 MiB` のみ部分シーク）、`SerializedFile` v21 + ローカル `ClassID=115` `MonoScript`（`ext_script_refs = 0`）+ `TrackAsset` & 9 種対話／テキストクリップ厳密 EOF パーサ、および全 13 言語共通 `output/cache/asb/{fingerprint}/playables.zst` キャッシュ（`0.90s` コールド / `<20ms` ウォーム、v4.8+ EOF ドリフト時のグレースフル劣化対応）。 |
| **`hsr-text`** | lib | `fixpoint_to_f64`, `stable_hash32`, `xxhash64`, `TextRenderer`（`RenderOptions { nickname, gender, keep_ruby, language }`、`TextJoinLookup`、全 41/42 XML タグ・`{NICKNAME}` 既定リテラル保持・ルビ既定除去＆`--keep-ruby`・光円錐 `30%/38%/45%/53%/60%`＆キャラスキル `"50% (Lv.1) -> 100% (Lv.10)"` `#N[fmt]%` 展開、NFC 正規化）。 |
| **`hsr-extractor`** | lib | `ExtractionContext`（1 言語分の `TextMap` + デコード済み Excel/B1/B6 リポジトリ + `Option<&TimelineIndex>` from `hsr-asb` + `HashSet<u64>` 到達トラッカー）、16 カテゴリ別エクストラクタ（`stories/` 章概要・あらすじ・`PerformanceSkip*`/`PerformanceReplayOverride` 統合、`world/` `MappingInfo` FK 結合・`WorldLevel` 重複排除・`NavMapTab`/`NounAtlas`/`TitanAtlas` 統合、`characters/` `StoryAtlasTextmap` 統合、難読化 Excel テーブル `119` 件の型駆動抽出、v4.8+ 未知テーブル自動フォールバックを含む）、`DualDialogueResolver`（`hsr-asb` 優先＋`--no-asb` フォールバック）、`DocumentWriter`（`/` 正規化・LF 統一）、`CoverageReport`（100.00% 検証）。 |
| **`hsr-cli`** | bin (`hsrdb`) | `clap` CLI パーサ（`extract` / `fetch` / `info`、`--cache-dir output/cache`・`--no-cache`・`--rebuild-cache`・`--nickname`・`--keep-ruby`・`--gender`・`--no-asb`）、ロギング（`tracing`）、`rayon` 並列制御、終了コード制御。 |

### 7.3 ルート `Cargo.toml`（`[workspace.dependencies]` & `[workspace.lints]`）

```toml
[workspace]
resolver = "3"
members = [
    "crates/hsr-il2cpp",
    "crates/hsr-schema",
    "crates/hsr-designdata",
    "crates/hsr-dispatch",
    "crates/hsr-text",
    "crates/hsr-asb",
    "crates/hsr-extractor",
    "crates/hsr-cli",
]

[workspace.package]
version = "0.1.0"
edition = "2024"
rust-version = "1.85"
license = "MIT OR Apache-2.0"

[workspace.dependencies]
# 内部クレート
hsr-il2cpp = { path = "crates/hsr-il2cpp" }
hsr-schema = { path = "crates/hsr-schema" }
hsr-designdata = { path = "crates/hsr-designdata" }
hsr-dispatch = { path = "crates/hsr-dispatch" }
hsr-text = { path = "crates/hsr-text" }
hsr-asb = { path = "crates/hsr-asb" }
hsr-extractor = { path = "crates/hsr-extractor" }

# 共通外部クレート（すべてルートでバージョン一元管理・100% Pure Safe Rust・OS 非依存）
anyhow = "1"
base64 = "0.22"
clap = { version = "4", features = ["derive"] }
iced-x86 = { version = "1", default-features = false, features = ["std", "decoder"] }
lz4_flex = { version = "0.11", default-features = false, features = ["std", "safe-decode", "checked-decode"] }
md-5 = "0.10"
oozextract = "0.5"
rayon = "1"
regex = "1"
reqwest = { version = "0.12", default-features = false, features = ["blocking", "rustls-tls"] }
serde = { version = "1", features = ["derive"] }
serde_json = "1"
sha2 = "0.10"
thiserror = "2"
tracing = "0.1"
tracing-subscriber = { version = "0.3", features = ["env-filter"] }
unicode-normalization = "0.1"
xxhash-rust = { version = "0.8", features = ["xxh64"] }
zstd = "0.13"

[workspace.lints.rust]
unsafe_code = "forbid"
missing_debug_implementations = "warn"

[workspace.lints.clippy]
all = { level = "warn", priority = -1 }
pedantic = { level = "warn", priority = -1 }
unwrap_used = "warn"
expect_used = "warn"
module_name_repetitions = "allow"
cast_possible_truncation = "allow"
cast_sign_loss = "allow"
cast_precision_loss = "allow"
missing_errors_doc = "allow"
missing_panics_doc = "allow"
```

*各クレートの `Cargo.toml` に `[lints] workspace = true` を設定する。`unsafe_code = "forbid"` により PE/IL2CPP 解析・x86-64 デコード・`Mr0k`/Oodle/LZ4 展開・バイナリ抽出の全工程を 100% Safe Rust（Windows 専用 DLL・C ライブラリ依存・`memmap2` ゼロ）で実装する。*

### 7.4 `rustfmt.toml`

```toml
edition = "2024"
max_width = 100
newline_style = "Unix"
use_small_heuristics = "Default"
```

### 7.5 OS・プラットフォーム非依存設計規約（Windows / Linux / macOS）

`hsrdb` は解析対象クライアントが Windows PE バイナリ（`GameAssembly.dll`）であっても、**抽出器自体は Windows / Linux / macOS（`x86_64` / `aarch64`）の全プラットフォームで同一ビルド・同一出力となるクロスプラットフォーム設計**とする：

- **`#![forbid(unsafe_code)]`・OS 固有クレート禁止**: 全 8 クレートで `unsafe_code = "forbid"` を強制し、`winapi`・`windows-sys`・`windows`・`memmap2` 等の OS 固有／`unsafe` 依存を一切持たない。
- **外部ランタイム／ネイティブ C・Windows DLL 非依存**: Python、`objdump`、Capstone C ライブラリ、`oo2core_*.dll`、システム OpenSSL を一切要求しない。Oodle / LZ4 伸長は Pure Safe Rust の `oozextract 0.5` + `lz4_flex`（`safe-decode`, `checked-decode`）、HTTPS 通信は `reqwest` + `rustls-tls`（`default-features = false`）で完結させる。
- **Pure Rust PE セクションリーダ＋静的バイト解析**: `hsr-il2cpp` および `hsr-asb` は `std::fs::File` + `Seek`/`Read` で `GameAssembly.dll` および `UnityPlayer.dll` の DOS/COFF/Optional ヘッダ・セクションテーブル・生バイト列を不活性データとして解析する（DLL の動的ロード・実行は一切しない）。これにより Linux や macOS（Apple Silicon 含む）上でも Windows とビット単位で完全に同一のメタデータ・スキーマ・`Mr0k` 鍵を導出できる。
- **可搬パス＆改行正規化**: ローカルファイル操作には `std::path::Path` / `PathBuf` を用いる一方、`DesignV` 短縮名・論理ゲームパス・`.txt.metadata.json` 内の `source_files` / `document_id` は常に `/` 区切りへ正規化し、すべての出力 `.txt` / `.json` ファイルは UTF-8（BOM なし）・**LF (`\n`)** で書き出す。

---

## 8. 実行時完全自己導出エンジン & `output/cache/` キャッシュ設計

### 8.1 設計原則（ゼロ事前データ・ゼロ外部鍵・ゼロハードコード）

抽出器バイナリと `--game-dir`（`vendor/StarRail_4.7` と同等のゲームデータ）のみから完全に動作させるため、**事前生成したスキーマファイルやパス一覧、復号鍵、RVA、難読化シンボル名（`FCOEMCEDLNL`, `NJLMNDLDGNF`, `OJNNBEJLDIJ`, `EIBJGIEGOML` 等）をコードにもバイナリにも一切ハードコードしない**。実行時に以下の 3 フェーズで自己導出し、結果を `output/cache/` に自動キャッシュする（`output/cache/` が空または `--no-cache` でも完全に同一の結果を再生成する）。

### 8.2 Phase 1: `hsr-il2cpp` — IL2CPP メタデータのゼロハードコード実行時復号

`global-metadata.dat`（`101.91 MiB`）はファイル全体暗号化されておらず、先頭 `0x208` B がデコイヘッダ（`MHY\0\0\0\0\0...`）で、真の `0x208` B `s_GlobalMetadataHeader` は `GameAssembly.dll` の `.rdata` に埋め込まれている。また `startup-metadata.dat`（`4.03 MiB`）には `images`（`143 × 40 B`）と `genericClasses`（`443,701 × 8 B`、`List<T>`/`Dictionary<K,V>`/`TableLRUCache<K,V>` 解決に必須）が格納されている（`UnityPlayer.dll` は不要）。

1. **セクション限定 Pure Rust PE I/O**: Pure Rust の PE パーサで DOS/COFF/セクションテーブルを解析し（DLL をロード／実行しないため Linux / macOS / Windows で完全同一動作）、Phase 1 では `.text`（`67.20 MiB`）+ `.rdata`（`83.40 MiB`）+ `.upx0`（`22.00 MiB`）+ `global-metadata.dat` + `startup-metadata.dat`（計 `278.54 MiB`）のみを `std::fs::File` で読み込む（`340.15 MiB` の `il2cpp` コードセクションは Phase 1 で一切ロードしない）。
2. **5 段階ゼロハードコード構造発見チェーン**（`GameAssembly.dll` は `il2cpp_get_api_table` のみエクスポートするため、メタデータマジックをアンカーとする）：
   1. `global_metadata[0..8]`（`MHY\0\0\0\0\0`）の `.rdata` 内の一意出現箇所 → `s_GlobalMetadataHeader` RVA。
   2. `.text` 全体から `s_GlobalMetadataHeader` を指す RIP 相対 `LEA` を走査 → 唯一のヒットが 15 命令分岐なしの `il2cpp_codegen_register`。
   3. 連続する 5 組の `(LEA rax, [rip+rdata]; MOV [rip+data_slot], rax)` をデコード → `s_CodeGenModule`, `s_Il2CppMetadataRegistration`, `s_Il2CppCodeRegistration`, `s_CodeGenOptions`, `s_GlobalMetadataHeader` の全 RVA と `.data` スロットを特定。
   4. `s_Il2CppMetadataRegistration` 内のポインタ群を構造判定（ハードコードオフセット 0）：`types[]`（先頭 32 レコードが `1 <= ty <= 0x21 && (bits & 0x3f) == 0` を 32/32 満たす唯一の `.rdata` ポインタ）、`arrayTypes[]`（`types[]` 内 VA + 小ランクの 32 B レコード）、`genericInsts[]`（`argc in 1..32` + `types[]` 内 VA の 16 B レコード）。
   5. `s_CodeGenModule` 内の `methodPointers[]` を構造判定：有効コード VA または NULL が連続し、要素数が `methods_count`（`776,172`）に厳密一致する唯一の `.rdata` ポインタ（`SetupMethods` の参照オフセットでもクロス検証）。
3. **`MetadataCache` ~10–12 関数の構造アンカー同定＋`iced-x86` 整数 ALU マイクロエバリュエータ（~350 行）**:
   - `MetadataCache::Initialize`: `"global-metadata.dat\0"` / `"startup-metadata.dat\0"` への唯一の `.text` `LEA` 参照から `header_skip`（`0x208`）とマジック除数（`div 70` → `typedefs_count`, `div 26` → `methods_count`, `div 40` → `images_count`, `gen_cls_count`）を抽出。
   - `GetStringFromIndex`: 近傍 512 KiB 内でビットパック `(shr 23, & 0xff) / (shr 25, & 0x3f)` + QWORD-XOR ループを持つ唯一の関数。
   - `ParseImages`: `s_StartupMetadata` 参照関数 7 件のうち `GetStringFromIndex` を呼ぶ唯一の関数。
   - `InitializeMethodMetadata`: `s_GlobalMetadataHeader` 参照関数のうち `.text` 呼出回数最大（`10,414` 呼出）の関数 → 8 分岐 switch ジャンプテーブルから **Case 5**（文字列リテラル＋QWORD-XOR 復号）、**Case 3**（`GetMethodInfoFromMethodDefinitionIndex` → `MethodDef` LCG・`GetTypeInfoFromTypeDefIndex`・`SetupMethods`）、さらに **`rva_to_typeinfo`（usage=1）と `rva_to_methodinfo`（usage=3）** を取得。
   - `GetTypeInfoFromTypeDefIndex`（70 B `TypeDef` 展開）: Case 3 の呼出先かつ `.upx0`（`22 MiB`）内で `MetaHdr`/`GlobalMeta` を参照する唯一の関数。
   - `SetupFields`（`fieldOffsets` 上の `test ebp, 0x1000000`）・`GetParameters`・`FieldDefaultValues`（enum 値用）・`GetGenericContainer`/`GetGenericParameter` を近傍 240 KiB から同定（`properties`/`events`/`paramDefaultValues` は不使用のためスキップ）。
   - これら ~10–12 関数に Safe Rust マイクロ評価器を適用してビルド固有のヘッダ `xor`/`add`・LCG・QWORD-XOR キーストリームを動的抽出し、直後に **`images[0] == "mscorlib.dll"`, `RPG.GameCore.TextmapRow` 存在, UTF-8 エラー 0** で自己検証する。完了次第、生 `.text`/`.upx0`/`gm`/`sm` バッファを即座に解放する。
   - *クロスバージョン注記*: RVA・ランダムマスク・LCG 定数が毎回変わるマイナー更新やリビルドには自動追従する。将来ゲーム側がメタデータ難読化テンプレート構造自体を全面刷新した場合のみ、上記 ~10 個の構造マッチャ更新が必要となる（その際は自己検証が即座に明確な診断メッセージ付きで終了コード `3` にて失敗する）。

### 8.3 Phase 2: `hsr-schema` — Excel・StoryConfig・309 ディスパッチャのゼロハードコード自動抽出

Phase 1 で得た `Il2CppMetadata` を入力に、`GameAssembly.dll` の `il2cpp` セクションからは**対象メソッドのバイト列スライスのみ**（Excel `2,081` メソッド = `1.34 MiB` + Story `8,852` メソッド & `309` ディスパッチャ [`32` 配列 `.cctor` `0.21 MiB` + ラッパ `0.57 MiB` + `277` インライン `0.19 MiB` + プロローグ `0.07 MiB` + スキーマ本体 `3.53 MiB`] = **`4.56 MiB`** → **計 `5.90 MiB`**）を `File::seek` で読み出し、`iced-x86` + `rayon` で並列解析する：

1. **ゼロハードコード構造ブートストラップ**:
   - 公開型 `RPG.GameCore.TextmapRow.FromBinary` / `RPG.GameCore.LevelGraphConfig.FromBinary` の `param[0]` → **`BinaryReaderType`**（v4.7 では `FCOEMCEDLNL`）。
   - `LevelGraphConfig.FromBinary` 内の Call #1 → **`RVA_ALLOC`**（`il2cpp_object_new`）、Call #2（および `TextmapRow.FromBinaryWithoutNew` Call #1）→ **`RVA_READ_VARINT`**。
   - `TextmapRow.FromBinaryWithoutNew` 内の `(BinaryReaderType, ref string) -> void` 呼出先の宣言型 → **`SerializerHelperType`**（v4.7 では `NJLMNDLDGNF`）。
   - `SerializerHelperType` 上の `(BinaryReaderType, ref T) -> void`（非 `RPG.`/`System.` 型 `T`）から 6 難読化型を **6/6 一意に構造同定**：`ulong` `1/2/4` 個の `struct` → **`BitMask64`/`128`/`256`** と読込 RVA、`float` `4/16` 個の `struct` → 固定 `<4f>`/`<16f>`、唯一の `class`（`Dictionary<StringHash, ...>` 保持）→ **`DynamicValueLookup`**。
   - `(BinaryReaderType, ref RPG.Client.TextID) -> void` の 3 メソッドは内部 Call #1 で分離：`RVA_READ_VARINT`×2 の 2 個 → **`textid_bin`**、`RVA_READ_STRING` + `TextID..ctor` の 1 個 → **`textid_str`**。
   - 全 enum ワイヤ型は IL2CPP `value__` 基底型から 100% 確定（`0 / 2,540` 不一致：`sbyte/short/int/long` → `0=svarint`、`ushort/uint/ulong` → `1=uvarint`、`byte` → `2=raw_u8`）。
2. **`ExcelOutput` スキーマ＆ファイル対応（`2,081` 型・`2,235/2,235` ファイル）**:
   - `RPG.GameCore.Config.dll` 内で静的 `(BinaryReaderType, [ref] Self)` を持つ全型を列挙し、静的 `Dictionary<K, RowType>` フィールドを持つローダクラス（`1,986` 個）を自動発見。
   - `is_indexed` = `TableLRUCache` 含有フィールドの有無、`has_hash_index = (静的 byte フィールドあり) && (!is_indexed)`（`2,192/2,192` 検証済み）。
   - 各ローダメソッドの RIP 相対参照先文字列リテラルを `BakedConfig/ExcelOutput{,AdventureGame,GameCore}/<lit>{,.bytes,.binary_header.bytes}` へ整形して `xxHash64` でライブ `DesignV` `sub_id` と照合 → `2,235/2,235`（100.00%）自動マッピング。
   - 難読化 Row クラスを持つ `119` テキストテーブルも非難読化ファイル名＋型駆動抽出（全 `TextID` / 文字列キー / `FixPoint[]`）で自動処理し、唯一の中核 FK 結合テーブル `AvatarExRankConfig.bytes` も構造的カラム判定（`AvatarConfig.AvatarID` の部分集合整数列＝`AvatarID`、`TextMap` ヒット文字列 2 列＝`Name`/`Desc`、唯一の `TextID`＝`Tag`、唯一の `FixPoint[]`＝`Params`）で難読化フィールド名ゼロを実現。
3. **`309` ポリモーフィックディスパッチャ（`10,044` スロット）**:
   - **`32` 静的デリゲート配列ディスパッチャ**: `RPG.GameCore.Config.dll` で `(BinaryReaderType) -> Base` メソッドを 2 個以上持つクラス（`32/32` 偽陽性 0）の `.cctor` を解析し、`rva_to_methodinfo` → 配列スロット `idx` → ラッパ内 `rva_to_typeinfo` から具象サブクラスを抽出。
   - **`277` インライン switch / 分岐ディスパッチャ**: 非配列型でサブクラスを 1 個以上持ち静的 `(BinaryReaderType, ref Base) -> void` を持つ候補（`283` 個 → `277/277` 網羅）のうち `RVA_ALLOC` より前に `RVA_READ_VARINT` を呼ぶものを対象に、ジャンプテーブル（`dec`/`sub`/`add -k`/`lea [reg-k]` による 1-based `base_case` 含む）および分岐ツリーを整数シンボリック実行して全スロットを復元。
4. **`8,852` `StoryConfig` スキーマ抽出**:
   - メソッド名に一切依存せず `(BinaryReaderType, Self) -> void`（優先）または `(BinaryReaderType, ref Self) -> void` シグネチャで `8,852/8,852`（欠落 0）を BFS 抽出し、最初のビットテスト前の `RVA_READ_VARINT` / `BitMask64/128/256` 呼出・テールジャンプ数から厳密な `mask_words`（`0/1/2/4`）と `reads_bytes`（`false/true`）を確定し、`[rsp+off]` スピル追跡＋`test`/`bt`＋`[obj_reg + disp]`（クラスは `off`、構造体は `off - 0x10`）で全フィールドビットを復元する。
   - 統合マージ時は `ExcelOutput`（`2,081`）を土台に `StoryConfig`（`8,852`）を上書き統合（重複 `128` → 計 **`10,805` 型**）、`wire_idx` から冗長な `enum_*` を除去し、スロット側の冗長な `reads_bytes` を排して型テーブル `flags[bit0=reads_bytes]` を唯一の真実源とする。

### 8.4 Phase 3: `hsr-designdata` — 4 パス `HSRP` パス索引の実行時自己導出（`113,876` パス・外部リストゼロ）

外部パスリストを一切使わず、ライブ `DesignData` と Phase 1 の `global-metadata.dat` 文字列リテラルのみから 4 パスで `113,876 / 113,876`（`B1` `107,333` + `B6` `6,119` + `B5` `424`；+ `B0` `ConfigManifest.json` = `113,877`）を自己導出する：

1. **Pass 1（`B0` `ConfigManifest.json`＋生 `B1..B6` パス／ID 走査）**: `B0` `ConfigManifest.json`（`2,638` パス）＋生 `B1`/`B5`/`B6`（`156.23 MiB`）に対する 1 パス・バイト走査（埋込 `Config/`・`Story/`・`Stages/`・`LevelOutput/` パスおよび `MainMission`/`SubMission`/`Act`/`P*_F*_G*`/`DS*`/`Story*` ID テンプレートを `xxHash64` 照合）→ **`110,391` パス**。
2. **Pass 2（`ExcelOutput` `B2`/`B3`/`B4` 展開）**: デコード済み `PerformanceA/C/D/E/Video`, `DialogueGroup`, `TutorialData`, `Video/CutScene/LoopCGConfig`, `Rogue*`, `TrainParty*`, `ClockPark*`, `TarotBookInteraction`, `ActivityHipplenIncident` 等のパス文字列列を回収 → **`112,946` パス（`+2,555`）**。
3. **Pass 3（デコード済み `B1`/`B6` コンテナ再帰走査）**: 復号した `RtLevelFloorInfo`（→ `SharedRuntimeGroup`）, `MainMissionInfoConfig`（→ `SubMission`）, `RogueNPCConfig`（→ `Act`/`Opt`）, `TarotBookConfig`（→ `79` 件の `Section_*.bytes`）, `LevelGraphConfig`（→ `OverrideCaptionPath`）内のパス参照を再帰追跡 → **`113,719` パス（`+773`）**（将来パッチで新規追加されたパスも生 ASCII 未出現のまま自動捕捉）。
4. **Pass 4（復号済み `global-metadata.dat` IL2CPP 文字列リテラル＆`{0}` テンプレート展開）**: Phase 1 復号済み文字列リテラルの `Config/`・`Story/` パスおよび `{0}` 書式テンプレート（`TarotBookConfig.json`, `PerformanceIDs.json`, `HeartDial_Script_{0}.json`, `ChenLingFes_Level{0}.json` 等）を Excel ID で展開 → **`113,876` パス（`+157`）**。*(なお未解決 `B1` `38` 件の固有 `93` `TextID` はすべて `residual_textmap_*` で 100% 網羅される。)*

### 8.5 `output/cache/` レイアウト・フィンガープリント無効化・バイナリ形式（`HSRS`/`HSRP`）

```text
output/cache/                                    # 任意キャッシュ（削除しても 100% 再生成可能）
├── designdata/
│   └── <design_patch_rev>/                      # 例: 17377843/
│       ├── M_DesignV.bytes
│       ├── DesignV_<md5>.bytes
│       ├── <md5>.bytes                          # B0..B4, B6 (MD5 検証済み)
│       └── <lang>/<md5>.bytes                   # 選択言語のフル TextMap
├── schema/
│   └── <fingerprint_sha256_16>/                 # (format_ver, GameAssembly PEヘッダ/タイムスタンプ, global-meta, startup-meta, DesignV MD5) の SHA-256
│       ├── schema.hsrs.zst                      # 434,950 B (424.8 KiB)
│       ├── paths.hsrp.zst                       # 188,234 B (183.8 KiB)
│       └── meta.json                            # 入力フィンガープリント・導出統計の監査メタ情報
└── asb/
    └── <fingerprint_sha256_16>/                 # (format_ver, AsbV MD5, 参照 .playable 集合ハッシュ) の SHA-256
        └── playables.zst                        # 全 13 言語共通 .playable タイムライン索引（コールド 0.90s / ウォーム <20ms）
```

- **高速かつ厳密な自動無効化**: `format_version`・`GameAssembly.dll` の PE ヘッダ／COFF `TimeDateStamp`／セクションテーブル＋ファイルサイズ・`global-metadata.dat`・`startup-metadata.dat`・`DesignV` の MD5 から SHA-256 フィンガープリントを算出する（`GameAssembly.dll` 全 538 MiB を毎回ハッシュせず、ウォーム起動時の照合＋ロードを `< 50 ms` に抑える）。ゲーム更新や CDN パッチでいずれか 1 つでも変化すれば自動的にコールド導出が走り、新フィンガープリント下へ原子的に保存される。
- **`HSRS` (`schema.hsrs.zst`, 無圧縮 `1,328,929 B` / Zstd L19 `434,950 B` = `424.8 KiB`)**:
  1. Magic `b"HSRS"` + `u16 LE format_version = 1` + `uvarint len + utf8 game_version`
  2. 文字列プール（`35,993` 語）: `uvarint count`, `count × (uvarint len, utf8)`
  3. 型定義テーブル（`10,805` 型）: `(name_idx, flags[bit0=reads_bytes, bit1=is_struct], mask_words, field_count, fields[(bit, name_idx, type_idx, wire_idx)])`（`wire_idx` は非 enum オーバーライド専用）
  4. ポリモーフィックディスパッチャテーブル（`309` 基底 / `10,044` スロット）: `(base_idx, slot_count, slots[(type_id, deser_class_idx)])`（`reads_bytes` は型テーブルが単一真実源）
  5. Excel ファイルテーブル（`2,192` ファイル）: `(hash64: u64 LE, path_idx, row_class_idx, flags[bit0=has_hash_index, bit1=is_indexed])`
  6. Enum ワイヤ型テーブル（`1,592` 個、ネスト含め空キー除外）: `(enum_idx: uvarint, enum_wire: u8)`（`0=svarint`, `1=uvarint`, `2=raw_u8`）
- **`HSRP` (`paths.hsrp.zst`, 無圧縮 `1,831,084 B` / Zstd L19 `188,234 B` = `183.8 KiB`)**:
  1. Magic `b"HSRP"` + `u16 LE format_version = 1` + `uvarint path_count`（`113,876`；`B0` `ConfigManifest.json` と `B7..B32` `Textmap_*.bytes` は固定既知パスのため格納不要）
  2. ソート済みレコード × `path_count`: `(bundle_idx: u8, lcp_len: u8, suffix_len: uvarint, suffix_utf8)`（`max_lcp = 142 <= 255` 検証済み；ロード時に `xxHash64` で ~15 ms 再構築）

### 8.6 コールド導出 vs ウォームキャッシュ 実測見積もり（Pure Safe Rust + `rayon`）

| フェーズ | コールド実行（`output/cache/` 空・初回） | ウォーム実行（`output/cache/` ヒット） | コールド ピーク RAM |
|---|---:|---:|---:|
| **Phase 1: `hsr-il2cpp`**（Pure Rust PE アンカー＋~350 LOC マイクロ評価＋メタデータ復元） | `~80–150 ms`（並列; 全型フル走査 `170–340 ms`） | **`0 ms`**（完全スキップ） | `~350–420 MiB`（直後に解放） |
| **Phase 2A: `ExcelOutput` スキーマ**（`2,081` 型・`1.34 MiB` x86-64） | `~15–30 ms` | **`< 2 ms`**（`HSRS` 読込に統合） | `< 20 MiB` |
| **Phase 2B: `StoryConfig` + `309` ディスパッチャ**（`8,852` 型・`4.56 MiB` x86-64） | `~15–40 ms`（並列; 単一 `35–70 ms`） | **`< 20 ms`**（`HSRS` 展開） | `~40–60 MiB` |
| **Phase 3: 4 パス `HSRP` 導出**（`113,876` パス・`156.23 MiB` 走査） | `~60–140 ms`（並列） | **`< 20–30 ms`**（`HSRP` 展開+ハッシュ） | `~180–220 MiB` |
| **Phase 4: `hsr-asb` `.playable` 抽出**（`58` `.block` / `139.97 MiB` シーク、`23,516` バンドル） | **`~0.90 s`**（並列、`Mr0k` `0.03s` 含む） | **`< 20 ms`**（`playables.zst` 読込、全 13 言語共通） | `~180 MiB` |
| **ブートストラップ合計** | **`~1.1–1.5 秒`**（`--no-asb` 時 `~0.2–0.5 秒`） | **`< 70 ms`**（`0 ms` IL2CPP / `0 ms` `.block` シーク） | **`< 450 MiB`**（各フェーズ非重複） |

### 8.7 クロスバージョン互換性（`v4.7` → `v4.8+`）の技術的機構と許容境界

1. **コード変更 0 行で自動維持される領域（マイナーアップデート全般）**:
   - `BinaryVersion.bytes` / `ClientConfig.bytes` からの動的 Dispatch 解決、`hsr-il2cpp` による RVA・XOR マスク・LCG 定数の実行時抽出、`hsr-schema` による非難読化型アンカーからの全ビットマスク／ディスパッチャ／enum 導出、4 パス `HSRP` 自己導出、および `hsr-asb` による `UnityPlayer.dll` 静的バイトからの動的 `Mr0k` 鍵導出＋ローカル `MonoScript` 解決により、**新キャラクター、新開拓／開拓続聞／同行／冒険／日常任務、新マップ NPC 会話、新アイテム・光円錐・遺物・書籍・スマホメッセージ・敵・アチーブメント・チュートリアル**は、シンボル名・RVA・`Mr0k` 鍵・行フォーマットが変わってもコード修正ゼロで自動抽出される。
2. **新イベント・新常設モード・`.playable` レイアウト変動へのグレースフル対応**:
   - `hsr-extractor` はテキスト参照を持つ全 `ExcelOutput` テーブル（`RPG.Client.TextID` 型列または `TextMap` ヒット文字列列）をスキーマ情報から自動検出するため、既知ドメイン／`44` イベントスラグに未登録の新規テーブルはドロップされず、汎用スキーマ駆動エクストラクタによって **`events/extra_{slug}.txt`** または **`system_and_ui/extra_tables/{table}.txt`** へ自動ルーティングされる（[02](./02-output-format-and-taxonomy.md) §6.4 参照）。また `hsr-asb` は v4.8+ で stripped TypeTree のフィールド構成が変化した場合でも厳密 EOF チェックでドリフトを検知し、IL2CPP レイアウト補完または `--no-asb` 相当の `DesignData` フォールバックへ安全にグレースフル劣化する。さらに `system_and_ui/residual_textmap_NN.txt` が未到達 `TextMap` キーを全件回収し `100.00%` カバレッジを保証する。大型常設モードを専用カテゴリへ昇格する際も、宣言的マッピングを数行追加するだけで済む。
3. **許容される破壊的変更の境界（Fail-Fast 保証）**:
   - 将来のメジャー刷新（例: v5.0 級の Dispatch/CDN プロトコル全面変更、または v6.0 級のバイナリシリアライザ／IL2CPP メタデータ難読化テンプレート全面刷新）が発生した場合、各段の起動時自己検証（`images[0] == "mscorlib.dll"`, `TextmapRow` 発見, `pos == len` 厳密 EOF 検証）が即座に不整合を検知し、原因箇所を明示した診断メッセージとともに **終了コード `3`（通信・CDN 層は `2`）で確実に停止**する。

---

## 9. パフォーマンス・エラーハンドリング・テスト＆品質ゲート計画

### 9.1 並列実行とメモリ設計

- **CDN ダウンロード**: 最大 8 スレッド並列、`.part` ストリーミング MD5 検証、既存キャッシュはサイズ＋MD5 一致でスキップ。
- **デコードの共有化（言語非依存データの一度きりロード）**: `ExcelOutput`（`52.7 MiB`）と `B1`/`B6`（`133.2 MiB`）は**全言語共通**であるため 1 回だけデコードし、その後 `--lang` で指定された各言語の `Textmap_{lang}.bytes` を読み込み、`rayon` で言語別またはカテゴリ別に並列出力する。
- **想定メモリ使用量**: 共通バンドル群（~`190 MiB`）＋1 言語 `TextMap`（`55〜125 MiB`）＋デコード済みインデックス（~`300〜500 MiB`）≒ ピーク **~`1.0〜1.5 GiB` RAM**。実行時間はキャッシュ済み 3 言語（`en,jp,cn`）全抽出で **10〜30 秒程度**を目標とする。

### 9.2 エラーハンドリング方針

- ライブラリクレート（`hsr-il2cpp`, `hsr-schema`, `hsr-dispatch`, `hsr-designdata`, `hsr-asb`, `hsr-text`, `hsr-extractor`）は `thiserror` による型付きエラー（`Il2CppError`, `SchemaError`, `DispatchError`, `DecodeError`, `AsbError`, `ExtractError`）を返し、`unwrap()` / `expect()` を本番コードから排除する（Clippy `unwrap_used` / `expect_used` 警告を有効化）。
- CLI（`hsr-cli`）のみ `anyhow::Result` でラップして分かりやすいコンテキスト付きメッセージと [01-overview-and-architecture.md](./01-overview-and-architecture.md) §5.3 の終了コードを出力する。

### 9.3 多層テスト＆検証ゲート

| テスト層 | 対象・検証内容 |
|---|---|
| **単体テスト (`cargo test`)** | `BigEndianReader`、`BinaryVersion`/`ClientConfig` パース（既知 246B/201B ベクタ）、`SRMI` v2/v3（`ByteHash16` 4×u32 LE）、`DesignV` v4、`StableHash32`・`xxHash64`、`TextID` デュアルハッシュ、`FixPoint` Standard/Extended 両モード境界値（March 7th E2 / Arrows / Extended 実測値）、LEB128/ZigZag、`HSRS`/`HSRP` ラウンドトリップ、`AsbV` `SRAM` Jenkins `lookup2` BDZ MPHF・動的 `Mr0k`・`ENCR`/`SerializedFile` パーサ、`TextRenderer`（全 42 XML タグ・ネスト `<variable>`・リテラル `<...>` 保護・`{NICKNAME}` 既定リテラル保持＆`--nickname`・`{F#}{M#}`・`{RUBY_B#}` 既定除去＆`--keep-ruby`・`{TEXTJOIN#54}`・光円錐 `30%/38%/45%/53%/60%`＆キャラスキル `"50% (Lv.1) -> 100% (Lv.10)"` `#N[fmt]%`・NFC）。 |
| **キャッシュなし完全自己完結コールドテスト** | 空の `output/cache/`（または `--no-cache`）で `--game-dir vendor/StarRail_4.7` から実行し、外部事前データ一切なしで `hsr-il2cpp`（`143` イメージ・`85,219` 型・`776,172` メソッド RVA）→ `hsr-schema`（`10,805` 型・`309` ディスパッチャ・`2,192` Excel ファイル・`1,592` enum）→ `HSRP`（`113,876` パス）→ `hsr-asb`（`AsbV` `23,517/23,517`、動的 `Mr0k`、`23,516/23,516` `.playable` `0` エラー）がエラー 0 件で自己導出されることを検証。 |
| **フルコーパス EOF 統合テスト** | 自己導出スキーマ＋ライブ CDN `DesignData`＋ローカル `Asb` に対し、全 **`2,192 / 2,192` ExcelOutput テーブル**（`921,066` 行）、全 **`13 / 13` 言語 `TextMap`**（`6,408,813` 行）、全 **`96,246 / 96,246` `B1`/`B6` ストーリー設定ファイル**、および全 **`23,516 / 23,516` `.playable` バンドル**が `pos == len` の厳密 EOF・エラー 0 件でデコード完了することを検証（`--no-asb` フォールバックも併せて検証）。 |
| **100.00% ゼロ漏れカバレッジテスト** | `hsrdb extract --lang en,jp,cn --strict-coverage` を実行し、`en`（`492,775`）・`jp`（`492,775`）・`cn`（`495,527`）の全 `u64 hash64` キーが 1 件の漏れもなく出力ドキュメントへ到達すること、`TalkSentenceConfig` の全 `248,808` 件（うち `94.11%` = `234,138` 件厳密帰属、`431/444` 無アンカーグラフ復元）が到達すること、および `stories/`・`world/`・`characters/` への適正配置を自動検証。 |
| **コールド／ウォーム決定論・スキーマ整合性テスト** | 1 回目（コールド導出、`output/cache/` 生成）と 2 回目（ウォームキャッシュ、`hsr-il2cpp` スキップ）で全出力 `.txt` / `.txt.metadata.json` の SHA-256 が 100% バイト一致すること、および全 `.txt.metadata.json` が共通スキーマに適合し `.txt` と 1:1 ペアであることを検証。 |
| **静的解析・フォーマットゲート** | 全コミット・完了前に以下をすべてエラー・警告 0 で通過させる：<br>`cargo fmt --all -- --check`<br>`cargo clippy --workspace --all-targets -- -D warnings`<br>`cargo test --workspace` |
