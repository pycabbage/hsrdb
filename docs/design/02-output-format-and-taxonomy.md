# 02. 出力フォーマット・ドキュメント分類体系（Taxonomy）と100%網羅性設計

本ドキュメントは、Honkai: Star Rail v4.7（Global/Cognosphere、`DesignData` リビジョン `17377843`）から抽出する**全テキストデータ**のディレクトリ構造、`.txt` プレーンテキスト描画規則、`.txt.metadata.json` スキーマ、全16カテゴリの外部キー（FK）結合・粒度設計、およびライブデータ実測に基づく**100.00%網羅性（取りこぼしゼロ）**を定義する。

---

## 1. 設計方針と前提

### 1.1 基本要件の充足
- **出力ルート**: `output/<lang>/`（CLI `--lang` でカンマ区切り指定、既定値: `en,jp,cn`）。出力ファイルおよびメタデータ JSON 内のパス区切りは OS 非依存のスラッシュ `/`、改行は **LF (`\n`)** に統一する（Windows / Linux / macOS 全環境でバイト同一出力）。中間キャッシュ（CDN ダウンロード済み `DesignData`、実行時に `--game-dir` から導出した `HSRS`/`HSRP` スキーマ・パス索引、および `hsr-asb` の `.playable` タイムライン索引 `output/cache/asb/{fingerprint}/playables.zst`）を保存する場合は **`output/cache/`** 配下に限定し、キャッシュなしでも Rust 抽出器＋ゲームデータ単体で 100% 再現可能とする（詳細は `01-overview-and-architecture.md` / `04-binary-protocols-and-rust-design.md` 参照）。
- **対応全13言語**（`AllowedTextLanguage.bytes` 準拠）:

| `LanguageType` | `<lang>`（出力ディレクトリ名） | Culture Code | 言語名 | `Textmap_{lang}.bytes` 総キー数（rev `17377843`） | 参考: `ConstValueCommon.Default_Nickname_*`（※既定では置換せず `{NICKNAME}` 保持） |
|---:|---|---|---|---:|---|
| `1` | `cn` | `zh-CN` | 簡体字中国語 | `495,527` | `无名客` |
| `2` | `cht` | `zh-TW` | 繁体字中国語 | `492,796` | `無名客` |
| `3` | `en` | `en-US` | 英語 | `492,775` | `A Nameless` |
| `4` | `kr` | `ko-KR` | 韓国語 | `492,767` | `무명객` |
| `5` | `jp` | `ja-JP` | 日本語 | `492,775` | `ナナシビト` |
| `6` | `fr` | `fr-FR` | フランス語 | `492,771` | `Sans Nom` |
| `7` | `de` | `de-DE` | ドイツ語 | `492,772` | `Namenlos` |
| `8` | `es` | `es-MX` | スペイン語 | `492,771` | `Anónimo` |
| `9` | `pt` | `pt-BR` | ポルトガル語 | `492,772` | `Sem Nome` |
| `10` | `ru` | `ru-RU` | ロシア語 | `492,769` | `Безымянный` |
| `11` | `th` | `th-TH` | タイ語 | `492,772` | `ผู้มาเยือนนิรนาม` |
| `12` | `vi` | `vi-VN` | ベトナム語 | `492,772` | `Khách Vô Danh` |
| `13` | `id` | `id-ID` | インドネシア語 | `492,774` | `Nameless` |

*(注: `EN | JP | CN` 3言語の和集合は `495,528` キー、全13言語の和集合は `495,530` キー。全言語で `u64 hash64` 衝突は `0` 件、`i32 hash32` 衝突は `3` 件存在するため、抽出器は必ず **`u64 hash64`（`xxHash64`）を主キー**とする。)*

### 1.2 全文検索（FTS）に適した粒度設計の原則
1. **意味的に完結したエンティティ単位で1ファイルに統合する**:
   - キャラクター名や通常攻撃1件だけでファイルを作らず、1キャラクターのプロフィール・全スキル・軌跡・星魂・強化キット・記憶の精霊（Servant）・キャラクターストーリー・ボイス書き起こしを `characters/{avatar_id}.txt` に統合する。
   - 書籍は巻ごとではなくシリーズ単位（`books/series/{book_series_id}.txt`）に全巻を順序通りに統合し、遺物はセット単位（`relics/{set_id}.txt`）に2/4セット効果＋全部位のストーリーを統合する。
   - ストーリーは `MainMission` 単位（`stories/{type}/{main_mission_id}.txt`）に目標・会話・選択肢・タイムライン台詞を時系列統合し、ストーリー外会話はフロア単位（`conversations/world/{plane_id}_{floor_id}.txt`）にまとめる。
   - 結果として、約50万キーのテキストが **1言語あたり `5,212〜5,213` 件の意味的に凝集したドキュメント**（構造化 `5,201` 件 + 残余 `TextMap` シャード: EN/JP `11` 件 → 計 `5,212` 件、CN `12` 件 → 計 `5,213` 件）に整理される（極小マイクロファイル乱立も、数十MBの巨大単一ファイルも回避）。
2. **決定的・言語非依存な ASCII / ID ベースファイル名**:
   - ファイルパスは `characters/1001.txt`、`books/series/1.txt`、`stories/main/1030101.txt` のように**ゲーム内IDまたは小文字ASCII `snake_case`** で統一する。
   - 理由: (a) 13言語すべてで同一ドキュメントが完全に同一パスを取り多言語対照が容易、(b) Windows / Linux / macOS 全環境でのパス長（Windows `MAX_PATH` 等）・禁止文字（`:`, `?`, `*`, `/`, `"`, `<`, `>`, `|`, 末尾ピリオド）・大文字小文字差異による衝突を根絶、(c) 同名ローカライズタイトルの上書き事故を防止。
   - ローカライズ済みの正式タイトルは `.txt` 先頭行（`# <Title>`）および `.txt.metadata.json` の `"title"` フィールドに必ず記載し、FTS インデックス対象とする。
3. **100.00% 網羅性（取りこぼしゼロ）の保証**:
   - 全 `1,047` テキスト参照 `ExcelOutput` テーブル（バイナリ `TextID` 参照 `1,004` + 文字列キー `xxHash64` 参照 `57`、`14` 重複；`*LD.bytes` コラボシャード `14` テーブル含む）および全 `96,246` `B1`/`B6` バイナリコンフィグを構造化カテゴリ `01..16` に抽出する（これだけで EN/JP `95.73%`、CN `95.28%` を構造化カバー）。
   - さらに、`TalkSentenceConfig` の全 `248,808` 非ゼロ行のうちグラフ未参照の残余は `stories/unattached_dialogues/block_{sid//10000}.txt` へ、上記いずれにも未参照の残余 `TextMap` キー（UI文字列・未解決 `B1` の `93` キー等）は `system_and_ui/residual_textmap_{nn}.txt` へ漏れなく出力することで、**全言語 100.00% 網羅を数学的に保証**する。

---

## 2. ディレクトリツリー全体像（16トップレベルカテゴリ）

すべてのドキュメントは **`<path>.txt`** と **`<path>.txt.metadata.json`** のペアで出力される。

```text
output/<lang>/
├── stories/                                    # 1. ストーリー・任務（~2,272 docs）
│   ├── main/{main_mission_id}.txt              #    開拓クエスト（Type=1, 373 docs; Chapter Overview/Story Summary + PerformanceIDあらすじ + hsr-asb厳密タイムライン統合）
│   ├── gap/{main_mission_id}.txt               #    開拓クエスト・幕間（Type=7, 106 docs）
│   ├── companion/{main_mission_id}.txt         #    同行クエスト（Type=6, 67 docs）
│   ├── branch/{main_mission_id}.txt            #    冒険クエスト（Type=2, 1,567 docs）
│   ├── daily/{main_mission_id}.txt             #    デイリークエスト（Type=3, 95 docs）
│   ├── other/{main_mission_id}.txt             #    将来追加される未知 MainMissionType 用予約（v4.7: 0 docs）
│   ├── misc_recaps.txt                         #    未結合あらすじ・リコール・幕／視点タイトル索引（1 doc）
│   └── unattached_dialogues/
│       └── block_{sid_prefix}.txt              #    未紐付け TalkSentenceConfig 補完（TalkSentenceID//10000 ブロック）
├── conversations/                              # 2. ストーリー外会話・NPC（838 docs）
│   ├── world/{plane_id}_{floor_id}.txt         #    フロア別NPC・街頭・プロップ・クロックトリック会話（837 docs）
│   └── npc_directory.txt                       #    NPC・フィールド敵NPC名鑑（1 doc）
├── cutscenes/                                  # 3. ムービー字幕・エンドロール（336 docs）
│   ├── videos/{video_id_or_stem}.txt           #    タイムスタンプ付き映像字幕（328 docs）
│   └── rolling_subtitles/{name}.txt            #    エピローグ・スタッフロール字幕（8 docs）
├── books/                                      # 4. 書籍・読物・タロットブック（852 docs）
│   ├── series/{book_series_id}.txt             #    書籍シリーズ（全巻統合, 849 docs）
│   └── tarot/{sections|sentences|mails}.txt    #    タロットブック（B1 Booklet + Excel, 3 docs）
├── messages/                                   # 5. スマホメッセージ・チャット（317 docs）
│   ├── {contact_id}.txt                        #    連絡先別メッセージ履歴（316 docs）
│   └── event_chats.txt                         #    イベント専用チャット（1 doc）
├── characters/                                 # 6. プレイアブルキャラクター（99 docs）
│   └── {avatar_id}.txt                         #    通常95体 + *LD Fateコラボ4体（精霊・強化キット統合）
├── light_cones/                                # 7. 光円錐（172 docs）
│   └── {equipment_id}.txt                      #    光円錐プロフィール・フレーバー・S1〜S5スキル
├── relics/                                     # 8. 遺物・次元界オーナメント（64 docs）
│   └── {set_id}.txt                            #    セット効果（2pc/4pc）＋全部位の名称・解説・ストーリー
├── simulated_universe/                         # 9. 模擬宇宙・階差宇宙・黄金と機械・不可知域（133 docs）
│   ├── occurrences/event_{event_id}.txt        #    イベント図鑑・分岐対話（96 docs）
│   ├── equations/formula_{formula_id}.txt      #    階差宇宙 方程式ストーリー（27 docs）
│   └── {blessings_and_buffs|curios|scepters_and_components|equations_and_boons|
│        dice_and_paths|occurrences_misc|talk_speakers|dlc_and_modes|
│        tourn_weekly|misc}.txt                 #    構造化カタログ（10 docs）
├── currency_wars/                              # 10. 通貨戦争 / GridFight（5 docs）
│   └── {roles_and_skills|augments_and_traits|equipment_and_items|
│        stages_and_quests|misc}.txt            #    全85 GridFight* テーブル
├── fate_collab/                                # 11. Fateコラボ / 聖杯戦争（4 docs）
│   └── {masters_and_talks|hougu_and_reiju|traits_buffs_and_status|
│        case_board_and_misc}.txt               #    全30 Fate* テーブル
├── enemies/                                    # 12. 敵・ボス・戦闘ステータス・エンドコンテンツ（23 docs）
│   ├── camps/{camp_id|unaffiliated}.txt        #    陣営別エネミー図鑑・スキル（20 docs）
│   ├── unique_bosses.txt                       #    歴戦余韻・固有ボス（1 doc）
│   ├── combat_status_and_buffs.txt             #    戦闘ステータス・バフ・追加効果（1 doc）
│   └── endgame_challenges.txt                  #    忘却の庭・虚構叙事・末日の幻影・ステージ名（1 doc）
├── items/                                      # 13. アイテム・レコード・装飾（7 docs）
│   └── {consumables|materials|mission_items|valuables|music_records|
│        profile_and_decor|synthesis_and_sources}.txt
├── world/                                      # 14. 世界・惑星・マップ・探索ギミック・用語辞典（12 docs）
│   ├── {world_id}.txt                          #    9世界（マップ・エリア解説 NavMapTab・界域アンカー MappingInfo・ギミック）
│   ├── common_landmarks.txt                    #    共通マップアイコン・非所属ランドマーク（MappingInfo 共通フォールバック, 1 doc）
│   ├── data_bank_terms.txt                     #    アーカイブ用語辞典（NounAtlas 103 + ChangeInfo, 1 doc）
│   └── amphoreus_titans.txt                    #    オンパロス・タイタン図鑑（TitanAtlas 18 + TitanAtlasGroup 4, 1 doc）
├── events/                                     # 15. イベント・常設ミニゲーム（44 docs）
│   └── {activity_slug}.txt                     #    イベント別統合ファイル（全523テーブル + B1イベント対話）
└── system_and_ui/                              # 16. アチーブメント・チュートリアル・UI・残余TextMap（37〜38 docs）
    ├── achievements/{series_id|team_towers}.txt#    アチーブメントシリーズ別（10 docs）
    ├── tutorials/{category}.txt                #    チュートリアル・ガイド（10 docs）
    ├── loading_tips.txt                        #    ロード画面Tips（1 doc）
    ├── mails.txt                               #    システムメール（1 doc）
    ├── {quests|ui_menus_and_errors|shops_gacha_expeditions|
    │    text_joins_and_emojis}.txt             #    クエスト・UI・ショップ・ガチャ・TextJoin（4 docs）
    └── residual_textmap_{nn}.txt               #    残余TextMap全件キャッチオール（2,000キー/shard; EN/JP: 00..10 [11 docs], CN: 00..11 [12 docs]）
```

---

## 3. `.txt` プレーンテキスト描画・マークアップ変換仕様

ゲーム内 `TextMap` 文字列には、Unity Rich Text タグ、HSR 独自の動的タグ、性別・ルビ・入力デバイス等の `{BRACE}` トークン、および `FixPoint` 数値パラメータ `#N[fmt]%` が含まれる。全文検索のヒット率と人間可読性を両立するため、以下の確定的変換パイプラインを全テキストに適用する。

### 3.1 エンコーディング・正規化・改行
- **文字コード**: UTF-8（BOM なし）、Unicode **NFC** 正規化、改行コードは OS 非依存で **LF (`\n`)** に統一（Windows 環境でも CRLF を出力しない）。ノーブレークスペース（`\u00A0`、例: JP `AvatarAtlas.CV_EN` 内の `Skyler\u00a0Davenport`）は全文検索時のフレーズ一致のため通常半角スペース（`0x20`）へ正規化する。
- **改行エスケープ復元**: `TextMap` 内の改行は全13言語で生 LF/CR が `0` 件であり、すべて2バイトASCIIリテラル `\n`（`0x5C 0x6E`、`en`: `18,336` 行、`jp`: `18,701` 行、`cn`: `18,107` 行）で格納されている。描画時に必ず実改行 `\n` へ復元する。

### 3.2 XML リッチテキスト・動的タグの除去規則（全 `41` EN / `42` JP,CN タグ）

`TextMap` 全件スキャンにより確認された全タグと処理方針は以下の通り：

| 区分 | 確認済みタグ（括弧内は EN 出現数；スペース属性タグは EN/JP/CN 完全同数） | 変換規則 |
|---|---|---|
| **装飾・レイアウト（単純 / `tag=val`、10種）** | `<unbreak>` (`53,353`), `<color=#RRGGBBAA>` (`49,568`), `<i>` (`10,880`), `<u>` (`9,516`), `<align="center">` (`4,200`), `<b>` (`3,109`), `<size=N>` (`1,432`), `<s>` (`167`), `<it>` (`4`), `<I>` (`1`, JP/CNのみ) | 開始・終了タグを除去し、内包テキストをそのまま保持する（例: `<unbreak>24%</unbreak>` → `24%`）。 |
| **ゲーム・イベント意味タグ（`<tag>`、17種）** | `<rhythm>` (`134`), `<name>` (`115`), `<value>` (`4`), `<threshold>` (`4`), `<role>` (`3`), `<gainotherroletrait>` (`3`), `<rolepropertymod>` (`2`), `<properties>` (`2`), `<randomgrant>` (`2`), `<round>` (`1`), `<gridfightcontext>` (`1`), `<equips>` (`1`), `<removedaffix>` (`1`), `<MilitaryRank>` (`1`), `<traitvar>` (`1`), `<ActivatedNum>` (`1`), `<AfterBattleBonusThreshold>` (`1`) | タグを除去し、内包テキストを保持する。 |
| **スペース区切り属性タグ（`<tag attr=val ...>`、15種・計 `4,625` 箇所）** | `<icon SpriteName=...>` (`2,728`, 閉じタグなし), `<property type=...>` (`967`), `<gridfightinfo type=...>` (`466` 開 / `114` 閉), `<gridfightmod ...>` (`248`), `<variableproperty ...>` (`90`), `<variable ...>` (`52` 開 / `4` 閉; うち4件は属性 `factor=...` 内に `<unbreak>#1[i]</unbreak>` をネスト), `<bonfireoption ...>` (`45`, うち `18` 件は自己閉じ `/>`), `<PetPalQuestDesc ...>` (`8`), `<textswitch ...>` (`6` 対), `<gridfightgamemod ...>` (`4`), `<anno ...>` (`3` 対), `<gridfightcolor ...>` (`3` 対), `<layerparam ...>` (`3`), `<quality ...>` (`1`), `<a type=OpenURL2 ...>` (`1` 対) | 既知タグ名または属性構文を持つ開始・終了・自己閉じタグのみを除去し、内包テキストを保持する。**処理順**: 先に `<unbreak>` 等の内側の単純タグを剥がしてから外側の `<variable ...>` 等を除去することで、属性内ネストを安全に処理する。 |

> **通常文章中の山括弧保護**: 英語テキストには `<Thinking of you at Aurum Alley>` など3件の**マークアップではない通常文章の `<...>`** が存在する。汎用正規表現 `<[^>]+>` で無差別に消去せず、必ず**ホワイトリスト（上記全42タグ名、大文字小文字区別または既知集合）**に基づいてタグを除去する。

### 3.3 `{BRACE}` プレースホルダの変換規則（全 `23` EN / `21` JP,CN トークン）

| トークン | EN 出現数 | JP 出現数 | CN 出現数 | 既定の変換規則（FTS 最適化） |
|---|---:|---:|---:|---|
| `{NICKNAME}` | `7,383` | `5,668` | `7,513` | **既定では置換せず、リテラル `{NICKNAME}` をそのまま保持する**（`ナナシビト`／`A Nameless`／`无名客` への自動置換は行わない）。CLI `--nickname <TEXT>` を指定した場合のみ、指定文字列へ置換する。 |
| `{F#...}` / `{M#...}` | `2,547` / `2,495` | `34,067` / `34,127` | `2,482` / `2,481` | **男女両分岐保持（既定 `--gender both`）**: 隣接する対 `{F#A}{M#B}` または `{M#B}{F#A}` について、`A == B` なら `A`、異なれば **`A/B`** と出力（例: `{F#she}{M#he}` → `she/he`、`それで、どうした{F#の}{M#んだ}？` → `それで、どうしたの/んだ？`）。片側が空の場合は非空側を保持（例: `{F#}{M#だ}` → `/だ`）。これにより女主人公・男主人公どちらの語尾・代名詞でも全文検索にヒットする。CLI `--gender female\|male` で単一性別出力も可能。 |
| `{RUBY_B#top}base{RUBY_E#}` | `2,185` | `18,157` | `2,205` | **既定ではルビを除去し、本文 `base` のみを保持する**（例: `{RUBY_B#ちょうげん}調弦{RUBY_E#}の{RUBY_B#ま}間{RUBY_E#}` → `調弦の間`、`{RUBY_B#とおさかりん}遠坂凛{RUBY_E#}` → `遠坂凛`）。CLI フラグ **`--keep-ruby`（既定 `false`）** を指定した場合のみ、`cn, cht, jp` は全角 **`base（top）`**、その他言語（`en, kr` 等）は半角 **`base (top)`** へ展開する。 |
| `{TEXTJOIN#N}` | `1,335` | `1,346` | `1,332` | `TextJoinConfig.bytes`（`203` 行）の `TextJoinID = N` → `DefaultItem` → `TextJoinItem.bytes`（`574` 行）の `TextJoinText` へ展開（例: `{TEXTJOIN#54}` → EN `Warp Trotter` / JP `次元プーマン` / CN `次元扑满`）。全選択肢一覧は `system_and_ui/text_joins_and_emojis.txt` にも全収録するため、非既定選択肢名でも検索可能。 |
| `{LAYOUT_MOBILE#a}` / `{LAYOUT_KEYBOARD#b}` / `{LAYOUT_CONTROLLER#c}` / `{LAYOUT_CONTROLLER_PS#d}` | `545`/`545`/`545`/`8` | `321`/`327`/`326`/`27` | `15`/`15`/`15`/`15` | 既定は PC 向け `LAYOUT_KEYBOARD` の文言を採用（未定義時は最初の非空バリアント）。 |
| `{SPACE}` | `316` | `0` | `0` | 半角スペース `" "` へ置換。 |
| `{C#...}`, `{C1#...}`〜`{C4#...}` | `8`/`669`/`243`/`161`/`48` | `0`/`677`/`243`/`161`/`48` | `0`/`677`/`243`/`161`/`48` | ラッパーを除去し内包テキストを保持。 |
| `{TextID#...}` | `200` | `200` | `200` | 引数を `TextMap` で再帰解決し展開。 |
| `{Img#...}` | `25` | `25` | `25` | インラインアイコン参照のため除去。 |
| `{BIRTH}`, `{MCV#...}`, `{0}`, `{1}`, `{RPGRepeatIndex}` | `5`/`3`/`6`/`1`/`1` | `5`/`3`/`6`/`1`/`1` | `5`/`3`/`6`/`1`/`1` | 実行時動的値のためプレースホルダをそのまま保持。 |

### 3.4 数値パラメータ `#N[fmt]%` とデュアルモード `RPG.GameCore.FixPoint` 展開

`TextMap` 内の `20,217` 行（EN/JP、`20,214` CN）が `#N[i]%`, `#N[i]`, `#N[f1]%`, `#N[f1]`, `#N[f2]%`, `#N[f0]%`, `#N[f3]%`, `#N[m]`, `#N[f2]` 形式の1-basedパラメータ参照を含む。
- **デュアルモード `FixPoint` デコード**（`GameAssembly.dll` `0x1eefc0f0` / `0x1eefc3f0` 検証済み）:
  - `(raw & 1) == 0`（Standard モード）: `(raw >> 1) as f64 / 2^32`（`ONE = 1 << 33`）
  - `(raw & 1) == 1`（Extended モード）: `(raw >> 1) as f64 / 2^25`（`ONE = 1 << 26`）
- **パーセント換算**: プレースホルダ直後に `%` がある場合は展開値に `100.0` を掛けてから丸め・書式化する（`[i]` / `[f0]`: 四捨五入整数、`[fK]`: 小数点以下 `K` 桁、`[m]`: そのまま）。
- **多段階レベル値のインライン表現**:
  - **光円錐（`EquipmentSkillConfig`、重畳 S1〜S5）**: 全5段階の値が異なるパラメータは **`30%/38%/45%/53%/60%`** のようにスラッシュ連結でインライン表記し、全レベル同一値（例: `3` ターン）は単一値 `3` のまま描画する。
  - **キャラクタースキル（`AvatarSkillConfig`）**: 標準上限レベル（通常攻撃 **`Lv.6`**、戦闘スキル・必殺技・天賦 **`Lv.10`**）と Lv.1 で値が異なるパラメータは **`"50% (Lv.1) -> 100% (Lv.10)"`** 形式（通常攻撃は `50% (Lv.1) -> 100% (Lv.6)`）の単一段落範囲併記に集約する。全レベルで不変な定数パラメータは単一値のまま出力する。
  - **単一レベル行（星魂 `AvatarRankConfig`・軌跡 `AvatarSkillTreeConfig`・遺物セット `RelicSetSkillConfig`・バフ等）**: 単一値をそのまま展開（例: 三月なのか2凸 `AvatarRankConfig 100102` → `24%`、`320`、`3`）。

### 3.5 `.txt` 本文のマークダウン風構造規約
全文検索エンジン・人間の双方にとって可読性が高く一貫した書式を採用する：
- **1行目**: `# <ドキュメントタイトル>`（例: `# 三月なのか`、`# 第1章 宇宙ステーション「ヘルタ」: 今日は昨日の明日`）
- **ヘッダメタ行（任意・簡潔に数行）**: `ID: 1001 | 運命: 存護 | 属性: 氷 | レアリティ: ★4`
- **セクション見出し**: `## <セクション名>` / `### <サブセクション名>`
- **会話・選択肢**:
  - 発話: `[話者名]: 発話テキスト`（話者不明・ナレーションは `発話テキスト` または `[ナレーション]: ...`）
  - 選択肢: `> 選択肢 1: 選択肢テキスト`（分岐先がある場合はインデントまたはセクション参照）
- **ムービー字幕**: `[00:02.23 - 00:03.27] 宇宙…`

---

## 4. `.txt.metadata.json` スキーマ仕様

すべての `<path>.txt` に対し、同ディレクトリに `<path>.txt.metadata.json`（UTF-8 BOM なし、LF `\n` 統一、インデント2スペースの整形 JSON）を出力する。JSON 内の相対パス（`document_id`, `source_files`）は実行 OS を問わず常にフォワードスラッシュ `/` 区切りとする。

### 4.1 共通トップレベルフィールド（全ドキュメント必須）

| フィールド名 | 型 | 必須 | 説明 |
|---|---|---|---|
| `schema_version` | `integer` | 必須 | メタデータスキーマバージョン（現行 `1`）。 |
| `game` | `string` | 必須 | 固定値 `"Honkai: Star Rail"`。 |
| `game_version` | `string` | 必須 | 抽出対象クライアントバージョン（例: `"4.7"`）。 |
| `design_data_revision` | `integer` | 必須 | `M_DesignV.bytes` の `PatchVersion`（例: `17377843`）。 |
| `language` | `string` | 必須 | 出力言語コード（`en`, `jp`, `cn` 等13種のいずれか）。 |
| `category` | `string` | 必須 | 16トップレベルディレクトリ名（`stories`, `characters` 等）。 |
| `subcategory` | `string` | 必須 | サブ分類（例: `main`, `branch`, `world`, `series`, `playable`, `collab_ld`, `residual_textmap`）。 |
| `document_id` | `string` | 必須 | `output/<lang>/` からの相対パス（拡張子 `.txt` 除く、OS 非依存の `/` 区切り。例: `"characters/1001"`）。全言語間で完全一致する不変ID。 |
| `title` | `string` | 必須 | 対象言語でのドキュメントタイトル（`.txt` 1行目 `# <title>` と一致）。 |
| `source_files` | `string[]` | 必須 | このドキュメントの生成に使用した `DesignData` 内 `BakedConfig/...` パス一覧（OS 非依存の `/` 区切り、重複除去・ソート済み）。 |
| `primary_ids` | `object` | 必須 | 主キーIDのマップ（例: `{"avatar_id": 1001}`, `{"main_mission_id": 1030101}`, `{"book_series_id": 1}`）。 |
| `textmap_hash64_count` | `integer` | 必須 | このドキュメントに収録されたユニーク `TextMap` `u64 hash64` キー総数。 |
| `details` | `object` | 必須 | カテゴリ固有の検索ファセット・構造化メタデータ（下記 §4.2）。 |

### 4.2 カテゴリ別 `details` フィールド定義

| `category` | `details` の主要フィールド |
|---|---|
| `stories` | `mission_type` (`"main"\|"gap"\|"companion"\|"branch"\|"daily"\|"other"`), `chapter_id`, `chapter_name`, `sub_mission_ids: int[]`, `performance_ids: int[]`, `dialogue_mode` (`"task_graph"\|"play_timeline_asb"\|"play_timeline_anchored"\|"play_timeline_fallback"\|"mixed"\|"objectives_only"`), `learned_sid_prefixes?: int[]`（`--no-asb` 帰属時）, `speakers: string[]`, `talk_sentence_count: int`, `choice_count: int` |
| `conversations` | `plane_id`, `floor_id`, `plane_name`, `floor_name`, `world_id`, `speakers: string[]`, `sources` (`npc_dialogue`, `prop_dialogue`, `municipal_chat`, `crowd_bubble`, `heart_dial` 各件数), `talk_sentence_count: int` |
| `cutscenes` | `cutscene_type` (`"video_caption"\|"rolling_subtitles"`), `video_id`, `video_path`, `caption_count: int`, `duration_sec: float` |
| `books` | `book_series_id`, `world_id`, `world_name`, `volume_count: int`, `book_ids: int[]`, `is_tarot_booklet: bool` |
| `messages` | `contact_id`, `contact_name`, `contact_type`, `group_count: int`, `section_count: int`, `message_count: int`, `has_choices: bool` |
| `characters` | `avatar_id`, `is_collab_ld: bool`, `rarity: int`, `damage_type: string`（正規 enum 名、例: `"Ice"`, `"Quantum"`）, `path: string`（正規 enum 名、例: `"Knight"`, `"Memory"`）, `has_enhanced_kit: bool`, `servant_id: int\|null`, `servant_name: string\|null`, `cv` (`{jp, en, cn, kr}`), `skill_count: int`, `story_count: int`, `voice_count: int` |
| `light_cones` | `equipment_id`, `rarity: int`, `path: string`（正規 enum 名、例: `"Memory"`）, `skill_id: int`, `skill_name: string` |
| `relics` | `set_id`, `is_planar_ornament: bool`, `piece_count: int`, `piece_names: string[]` |
| `simulated_universe` | `rogue_subsystem` (`"occurrence"\|"equation_story"\|"blessings"\|"curios"\|"scepters"\|...`), `event_id` / `formula_id`, `speakers: string[]`, `choice_count: int` |
| `currency_wars` | `subsystem`, `table_names: string[]`, `entry_count: int` |
| `fate_collab` | `subsystem`, `table_names: string[]`, `entry_count: int` |
| `enemies` | `camp_id: int\|null`, `camp_name: string\|null`, `is_unique_boss: bool`, `monster_template_ids: int[]`, `entry_count: int` |
| `items` | `item_category`, `item_main_types: int[]`, `entry_count: int` |
| `world` | `world_id`, `plane_count: int`, `floor_count: int`, `prop_count: int` |
| `events` | `event_slug`, `excel_tables: string[]`, `b1_config_count: int`, `entry_count: int` |
| `system_and_ui` | `subsystem` (`"achievements"\|"tutorials"\|"loading_tips"\|"mails"\|"ui"\|"extra_tables"\|"residual_textmap"`), `series_id` (アチーブメント時), `shard_index` & `hash64_range: [string, string]` (`residual_textmap` 時), `entry_count: int` |

> **正規 enum キーの統一規約**: `characters` の `details.damage_type`（例: `"Ice"`, `"Quantum"`）および `characters` / `light_cones` の `details.path`（例: `"Knight"` [= 存護 / Preservation], `"Memory"` [= 記憶 / Remembrance]）には、対象言語のローカライズ表示名ではなく、**ゲーム内部の正規 enum 識別子（`DamageType` / `AvatarBaseType`）**をそのまま格納する。これにより、全13言語間で完全に一致するファセット検索キーを保証する（`03-extracted-examples.md` の全実例と一致）。

### 4.3 `.txt.metadata.json` 実例（ライブ CDN rev `17377843` 実測値: `characters/1001`）

```json
{
  "schema_version": 1,
  "game": "Honkai: Star Rail",
  "game_version": "4.7",
  "design_data_revision": 17377843,
  "language": "jp",
  "category": "characters",
  "subcategory": "playable",
  "document_id": "characters/1001",
  "title": "三月なのか",
  "source_files": [
    "BakedConfig/ExcelOutput/AvatarAtlas.bytes",
    "BakedConfig/ExcelOutput/ItemConfigAvatar.bytes",
    "BakedConfig/ExcelOutput/StoryAtlas.bytes",
    "BakedConfig/ExcelOutput/VoiceAtlas.bytes",
    "BakedConfig/ExcelOutputGameCore/AvatarConfig.bytes",
    "BakedConfig/ExcelOutputGameCore/AvatarRankConfig.bytes",
    "BakedConfig/ExcelOutputGameCore/AvatarSkillConfig.bytes",
    "BakedConfig/ExcelOutputGameCore/AvatarSkillTreeConfig.bytes"
  ],
  "primary_ids": {
    "avatar_id": 1001
  },
  "textmap_hash64_count": 305,
  "details": {
    "avatar_id": 1001,
    "is_collab_ld": false,
    "rarity": 4,
    "damage_type": "Ice",
    "path": "Knight",
    "has_enhanced_kit": false,
    "servant_id": null,
    "servant_name": null,
    "cv": {
      "jp": "小倉唯",
      "en": "Skyler Davenport",
      "cn": "诺亚",
      "kr": "정혜원"
    },
    "skill_count": 6,
    "story_count": 7,
    "voice_count": 119
  }
}
```

*(注: 上記 `"damage_type": "Ice"` および `"path": "Knight"` はローカライズ名ではなく、§4.2 で規定した言語非依存の正規 enum キーであり、`03-extracted-examples.md` の `"Quantum"` / `"Memory"` 等と統一されている。)*

---

## 5. 全16カテゴリ詳細定義・ソーステーブル・FK結合規則・粒度根拠

以下の全FKカラム名・テーブル結合規則は、ライブ CDN `DesignData`（rev `17377843`）および `GameAssembly.dll` 逆アセンブルに対して100%検証済みである。

```mermaid
flowchart LR
  subgraph Characters["6. Characters (99 Avatars + 7 Servants)"]
    AC["AvatarConfig + LD (99) + Enhanced (10)"] --> AS["AvatarSkillConfig + LD"]
    AC --> AST["AvatarSkillTreeConfig + LD (str-key)"]
    AC --> AR["AvatarRankConfig + LD + EnhancedRank + ExRank (str-key)"]
    AC --> SA["StoryAtlas (466) & VoiceAtlas (5,555)"]
    AC --> AA["AvatarAtlas (90 CV)"]
    AC --> AVS["AvatarServantConfig (7, ServantID%10000) -> ServantSkill"]
    AC --> AE["AvatarEnhancedSkill (32) & AvatarMazeBuff + LD"]
  end
  subgraph Gear["7-8. Light Cones & Relics"]
    EC["EquipmentConfig (172)"] --> ES["EquipmentSkillConfig (Lv1..5, FixPoint)"]
    EC --> ICE["ItemConfigEquipment.ID"]
    RS["RelicSetConfig (64)"] --> RSS["RelicSetSkillConfig (2pc/4pc, str-key)"]
    RS --> RDI["RelicDataInfo (196 pieces/lore, str-key)"]
    RS --> RC["RelicConfig.SetID <- ItemConfigRelic.ID (790)"]
  end
  subgraph Narrative["1, 4, 5. Stories, Books & Messages"]
    MM["MissionChapterConfig.ID <- MainMission (2,208)"] --> SM["SubMission (15,014, SubMissionID//100)"]
    MM --> PE["B1/B6 PerformanceA/C/D/E + PlayTimeline -> TalkSentenceConfig (248,808)"]
    BS["BookSeriesConfig (849) -> BookSeriesWorld"] --> LB["LocalbookConfig (1,144) <- ItemConfigBook.ID (785)"]
    MC["MessageContactsConfig (316)"] --> MG["MessageGroup (789) -> Section (801) -> Item (14,024)"]
  end
```

### カテゴリ 1: `stories/` — ストーリー・任務（想定 `~2,272` docs）
- **パス規約**:
  - `stories/main/{main_mission_id}.txt`（開拓クエスト `MainMissionType.Main = 1`: `373` docs）
  - `stories/gap/{main_mission_id}.txt`（開拓クエスト・幕間 `MainMissionType.Gap = 7`: `106` docs）
  - `stories/companion/{main_mission_id}.txt`（同行クエスト `MainMissionType.Companion = 6`: `67` docs）
  - `stories/branch/{main_mission_id}.txt`（冒険クエスト `MainMissionType.Branch = 2`: `1,567` docs）
  - `stories/daily/{main_mission_id}.txt`（デイリークエスト `MainMissionType.Daily = 3`: `95` docs）
  - `stories/other/{main_mission_id}.txt`（将来追加される未知 `MainMissionType` 用予約: v4.7 では `0` docs）
  - `stories/misc_recaps.txt`（未結合の退職済み任務あらすじ約 `29` 件および `PerformanceRecallData`/`PerformanceCategoryData`/`MainStoryActView`/`StroyLineUIData` 索引: `1` doc）
  - `stories/unattached_dialogues/block_{sid_prefix}.txt`（未紐付け `TalkSentenceConfig` 補完: `TalkSentenceID // 10000` ブロック）
- **ソースデータ**:
  - `ExcelOutput`（`20` テキストテーブル）: `MainMission` (`2,208`), `SubMission` (`15,014`), `MissionChapterConfig` (`81`: `ChapterName`/`StageName`/`ChapterSequence`/`ChapterDesc`), `MainMissionType` (`6`), `ChronicleConclusion` (`458`: `MissionConclusion`), `EndmostChronicle` (`32`: `MainMissionID` + Title/Summary), `TalkSentenceConfig` (`248,808` 非ゼロ行; `B2`), `MissionStoryEvent`, `MissionGotoConfig`、および `stories/` へ統合するあらすじ・回想・幕／視点系 10 テーブル：**`PerformanceSkipOverride`** (`4,191` 行), **`PerformanceReplayOverride`** (`321` 行、`PerformanceSkipOverride` と重複 `0`), **`PerformanceRecallData`** (`300`), **`PerformanceCategoryData`** (`10`), **`PerformanceSkipFlagC/D/E`** (`764`/`6,991`/`12,482`, str-key), **`PerformanceSkipCharacter`** (`262`, str-key), **`MainStoryActView`** (`6`: 序章〜第五幕), **`StroyLineUIData`** (`68`: 視点タイトル)（+ `TalkSentenceMultiVoice` の `TalkSentenceID` 参照）。
  - `B1`/`B6` コンフィグ（`33,243` ファイル）: `B1` `Config/Level/Mission/`（`MissionInfo_{MainMissionID}`, `Mission_{SubMissionID}` 等の `LevelGraphConfig`）, `B6` `Story/Discussion/Mission/`, `Story/Mission/`, `Story/BattlePerformance/`, `PerformanceA/C/D/DS/CG/E` ブリッジテーブル経由の演技グラフ。
  - ローカル `Asb` `.playable` タイムライン（`crates/hsr-asb`、`58/9,893` `.block` ファイル `139.97 MiB` のみ部分シーク、`23,516` バンドル；`--no-asb` で省略可）。
- **ドキュメント先頭セクションと FK 結合・Dual Dialogue 統合規則**:
  1. **`## Chapter Overview` / `## Story Summary` の明示描画**: `stories/{type}/{main_mission_id}.txt` の冒頭（目標・会話セクションの前）に、以下を必ず描画する：
     - `MainMission.ChapterID -> MissionChapterConfig.ID`（`832/832` 一致）から `ChapterName`/`StageName`/`ChapterSequence` および **`ChapterDesc`** を **`## Chapter Overview`** として出力。
     - `ChronicleConclusion.MissionID -> MainMission.MainMissionID`（`458/458` 一致）の **`MissionConclusion`**、および `EndmostChronicle`（`32` 行: `PHFMCACHFIJ`/`KEMBKKLCPBD` → `MainMissionID`、`LGPDIDLJFOI`=Title、`GFOGDOBBJAF`=Summary）を **`## Story Summary`** として出力。
  2. **`PerformanceID` 単位のセクションあらすじ統合**:
     - `PerformanceSkipOverride`（`4,191` 行中 **`4,170/4,191` = `99.50%`** 結合：`PerformanceA/C/D/DS/E/CG.PerformancePath` 経由 `4,161` + `PerformanceID // 100` 経由 `+9`）および `PerformanceReplayOverride`（`321` 行中 **`313/321` = `97.51%`** 結合）を各任務の該当シーン／セクション直下に直接付与する（`PerformanceSkipFlagC/D/E`・`PerformanceSkipCharacter` の登場人物情報も併記）。
     - どの現役 `MainMission` にも結合しない残余（削除済み任務 `1054505`/`2021102` 等の約 `29` 件）および `PerformanceRecallData` (`300`)・`PerformanceCategoryData` (`10`)・`MainStoryActView` (`6`)・`StroyLineUIData` (`68`) は `stories/misc_recaps.txt` に収録する。
  3. **`SubMission` 結合**: `SubMission` には `MainMissionID` カラムが存在しないため、**`SubMissionID // 100 == MainMissionID`**（`14,964 / 15,014 = 99.67%` 一致）および `B1` `MainMissionInfoConfig.SubMissionList` で結合。
  4. **Task-Graph 対話＋Excel 直接参照（計 `150,522` 行 = `60.50%`）**: `PlaySimpleTalk`, `PlayAndWaitSimpleTalk`, `PlayOptionTalk`, `PlayMissionTalk`（`StartSentenceID`/`EndSentenceID` の `FixPoint` 範囲 `315` 行を含む）等の `B1`/`B6` グラフを走査し、話者名（`TalkSentenceConfig.TextmapTalkSentenceName`）、本文（`TalkSentenceText`）、分岐選択肢を順序付きで出力。
  5. **`PlayTimeline` 駆動カットシーン（既定: Option A `crates/hsr-asb` による `.playable` 厳密抽出）**:
     - `B6`（`6,081` グラフ）+ `B1`（`2` グラフ）が参照する `23,725` ユニーク `.playable` パスを `AsbV`（`SRAM` BDZ MPHF、`23,517/23,517` 一致）経由で `58` `.block` ファイル（`139.97 MiB`）から部分シーク抽出し、`TrackAsset.m_Clips` の **`m_Start` タイムスタンプ昇順**で 9 種クリップ（`PlaySimpleTalkClip`, `ScreenTransferTextClip`, `BPTalkClip`, `DebateClip`, `SimpleTalkMarkerClip`, `LiveStreamSwitchClip`, `ShowSDFTextClip`, `ShowFateShowCaptionDialogClip`, `DanmuAddSequenceClip`）を直接展開して `B6` `PlayOptionTalk` 選択肢ツリーとインターリーブする。
     - これにより **`TalkSentenceConfig` の厳密帰属率は `60.50%` → `94.11%`（`234,138 / 248,808`、`+83,616` 行回収）** へ向上し、アンカー皆無の `PlayTimeline` グラフ **`431 / 444`（`97.07%`、`93/97` 任務、`6,840` ユニーク SID / `6,596` 新規回収）** も厳密な発話順で任務ドキュメントへ統合される。さらに `LiveStreamSwitchClip` の固有 `21` `TextID`（`Excel+B1+B6` に未出現）および `54` 件の `Style.SpeakerID` 上書きも直接任務内へ収録する。
     - **`--no-asb` フォールバック（または `Asb/` 不在時）**: `B6` の `TriggerCustomString`/`WaitCustomString("TalkSentence_<id>")` アンカー（`+11,993` 行）＋経験的学習 `MainMissionID -> {TalkSentenceID // 10000}`（決定的タイブレーク付き、`+83,037` 行）へグレースフルに退避する。
  6. **未紐付けフォールバック**: 上記および他カテゴリ（`conversations/`, `simulated_universe/`, `books/`, `events/`）のいずれにも未紐付けの残余 `TalkSentenceConfig` 行（`hsr-asb` 有効時は `14,670` 行 [`5.89%`]：未ルーティング `B1` ミニゲーム `LINews`/`FiveDim`・動的計算 ID・未使用／削除済み行等；`--no-asb` 時は `3,256` 行）を `TalkSentenceID // 10000` ブロック単位で `stories/unattached_dialogues/block_{sid_prefix}.txt` へ出力し、**全 `248,808` 台詞の 100.00% 収録**を保証する。
- **粒度根拠**: クエスト1本＝1ストーリー体験であり、章概要・あらすじ・セクション要約・任務目標・会話・選択肢を1ファイルにまとめることで、「特定の章・キャラの発言」を検索した際に文脈ごとヒットする。

### カテゴリ 2: `conversations/` — ストーリー外会話・NPC（想定 `838` docs）
- **パス規約**:
  - `conversations/world/{plane_id}_{floor_id}.txt`（フロア別ストーリー外会話: `837` docs）
  - `conversations/npc_directory.txt`（`NPCData` `2,060` + `NPCMonsterData` `303`: `1` doc）
  - *(※従来の `conversations/story_recaps.txt` にあった `PerformanceSkip*` は `stories/` へ、`StoryAtlasTextmap` は `characters/` へそれぞれ適正配置した。)*
- **ソースデータ**:
  - `ExcelOutput`（`6` テーブル）: `DialogueNPC` (`1,725`, `InteractTitle` str-key), `DialogueProp` (`378`, `InteractTitle` str-key), `HeartDialTalk` (`1,135`), `HeartDialEmo` (`4`), `NPCData`, `NPCMonsterData`（+ `HeartDialDialogue.ControlTalkList` の `TalkSentenceID`）。
  - `B1` コンフィグ（`58,945` ファイル）: `NPCDialogue` (`7,229`), `PropDialogue` (`2,970`), `MunicipalChatConfig` (`1,993`), `CrowdBubble` (`181`), `HeartDial` (`45`), `SharedRuntimeGroup` (`31,393`), `RuntimeFloor` (`762`), `GroupGraph` (`11,029`), `LevelInstanceGraph` (`823`), `Props`/`Maze`/`NPC`。
- **FK結合**: 各 `B1` パスの `P<PlaneID>/F<FloorID>` または `HeartDial_Floor_<FloorID>` を主キーとし、フロア上の全NPC対話・プロップ対話・街頭会話・クロックトリック・群衆バブル・UIプロンプトを1ファイルへ統合（`InclinationText`, `VisitorBehaviorConfig`, `HeartDialDialogue` を含め計 `20,315` 件の `TalkSentenceID` を吸収）。
- **粒度根拠**: NPC1人ごとに数千の小ファイルを作ると FTS 結果が断片化するため、「マップのフロア単位」で街の会話・調べ物テキストをまとめるのが探索文脈と合致する。

### カテゴリ 3: `cutscenes/` — ムービー字幕・エンドロール字幕（想定 `336` docs）
- **パス規約**:
  - `cutscenes/videos/{video_id_or_stem}.txt`（`328` docs）
  - `cutscenes/rolling_subtitles/{name}.txt`（`8` docs）
- **ソースデータ**: `B1` `VideoCaptionConfig`（`Config/CutSceneCaption/`, `Config/BattleCollegeCaption/`, `Config/VideoCaption/` 計 `328` 件、ブリッジテーブル `VideoConfig` / `CutSceneConfig` / `LoopCGConfig` の `CaptionPath` から結合）および `PerformanceRollingSubtitlesConfig`（`Config/Performance/PerformanceRollingSubtitles*` 計 `8` 件）。
- **粒度根拠**: 各プリレンダリング映像・エンドロールは独立した作品単位であり、タイムスタンプ付き全文字幕を1ファイルとすることで映像ごとの台詞検索が可能。

### カテゴリ 4: `books/` — 書籍・読物・タロットブック（想定 `852` docs）
- **パス規約**:
  - `books/series/{book_series_id}.txt`（書籍シリーズ単位: `849` docs）
  - `books/tarot/{sections|sentences|mails}.txt`（タロットブック: `3` docs）
- **ソースデータ**:
  - `ExcelOutput`（`20` テーブル）: `BookSeriesConfig` (`849`), `LocalbookConfig` (`1,144` 巻), `ItemConfigBook` (`785`), `BookSeriesWorld`, `BookDisplayType`, `TarotBookSentence` (`1,437`), `TarotMails` (`294`), 他 `Tarot*`/`Book*` テーブル。
  - `B1` コンフィグ（`104` ファイル）: `Config/ConfigBooklet/TarotBook/TarotBookConfig` (`1`) + `Section_*.bytes` (`79`) + `Config/Level/TarotBook/` (`24`, `314` `TalkSentenceID`)。
- **FK結合**:
  - `BookSeriesConfig.BookSeriesID -> LocalbookConfig.BookSeriesID`（`BookSeriesInsideID` 昇順で全巻連結）。
  - `BookSeriesConfig.BookSeriesWorld -> BookSeriesWorld.BookSeriesWorld`（`849/849` 一致、所属世界名）。
  - `ItemConfigBook.ID -> LocalbookConfig.BookID`（`785/785` 一致、アイテムフレーバー）。
- **粒度根拠**: 上下巻に分かれた書物を1シリーズ1ファイルに統合することで、書籍横断のキーワード検索で文脈が分断されない。

### カテゴリ 5: `messages/` — スマホメッセージ・チャット（想定 `317` docs）
- **パス規約**:
  - `messages/{contact_id}.txt`（連絡先別スレッド全履歴: `316` docs）
  - `messages/event_chats.txt`（イベント専用チャット: `1` doc）
- **ソースデータ**: `ExcelOutput`（`10` テーブル）: `MessageContactsConfig` (`316`), `MessageGroupConfig` (`789`), `MessageSectionConfig` (`801`), `MessageItemConfig` (`14,024`), `MessageItemTextOverride` (`28`), `RestaurantMessageConfig` (`154`), `IdleLiveMessageContent` (`110`), 他3テーブル。
- **FK結合**:
  - `MessageContactsConfig.ID -> MessageGroupConfig.MessageContactsID`
  - `MessageGroupConfig.MessageSectionIDList -> MessageSectionConfig.ID`（`801/801`）
  - `MessageSectionConfig.StartMessageItemIDList`（`List<int>`, `809/809`）から `MessageItemConfig.NextItemIDList` を深さ優先で辿り会話スレッド・選択肢分岐を再構成（`MessageItemConfig.SectionID -> MessageSectionConfig.ID` [`14,010/14,024`] および `MessageItemTextOverride.ItemID -> MessageItemConfig.ID` [`28/28`] を併用）。
- **粒度根拠**: 1連絡先（キャラクター／グループチャット）の全やり取りを1ファイルにまとめることで、「カフカからのスマホメッセージ」等の検索に即座に該当する。

### カテゴリ 6: `characters/` — プレイアブルキャラクター（想定 `99` docs）
- **パス規約**: `characters/{avatar_id}.txt`（`95` 通常 + `4` `*LD` コラボ = `99` docs）
- **ソースデータ**: `ExcelOutput`（`55` テーブル — `StoryAtlas` + `StoryAtlasTextmap` [`17` 行: `キャラクター詳細`, `ストーリー・1..4` 見出し] を含む、`*LD` シャード統合）:
  - 本体・コラボ: `AvatarConfig` (`95`) + **`AvatarConfigLD`** (`4`: Saber `1014`, Archer `1015`, Rin Tohsaka `1508`, Gilgamesh `1509`)
  - スキル・強化: `AvatarSkillConfig` (`7,131`) + `AvatarSkillConfigLD` (`293`) + **`AvatarConfigEnhanced`** (`10` 行、`+64` 強化スキルID回収) + `AvatarEnhancedSkill` (`32`)
  - 軌跡（str-key）: `AvatarSkillTreeConfig` (`5,439`, str-key) + `AvatarSkillTreeConfigLD` (`200`, str-key)
  - 星魂（str-key）: `AvatarRankConfig` (`630`, str-key) + `AvatarRankConfigLD` (`24`, str-key) + **`AvatarEnhancedRank`** (`20` 行、`+60` 強化星魂ID回収で `654/654` 完全回収) + **`AvatarExRankConfig`** (`3`, クラス `EIBJGIEGOML`: `ACCJKGEKHKP`=`AvatarID`, `PHFMCACHFIJ`=`ExRankID`, `OENAMINOLLF`=Name str-key, `NMAHGFAPENI`=Desc str-key, `AGOHEFBOPNO`=Tag `TextID`, `NNACKOBKFGE`=`FixPoint[]`)
  - 記憶の精霊（Servant）: **`AvatarServantConfig`** (`7` 体: ラフトラ `11402` / ミュリオン `18007` / 死竜・ボリュクス `11407` / イカルン `11409` / デミウルゴス `11415` / 長夜 `11413` / 夏空フライト `11512`) → `AvatarServantSkillConfig` (`480`)
  - 状態・バフ・図鑑・ボイス: `AvatarStatusConfig(+LD)`, `AvatarMazeBuff(+LD)` (bin+str), `StoryAtlas` (`466`) + **`StoryAtlasTextmap`** (`17`, `conversations/` より移管), `VoiceAtlas` (`5,555`, `SortID` 昇順), `AvatarAtlas` (`90`, 4言語CV), `ItemConfigAvatar(+LD)`, `ItemConfigAvatarRank(+LD)`, `ItemConfigAvatarPlayerIcLD`, `AvatarComefrom(+LD)`, `AvatarDemoGuide` (`322`), `AvatarDetailTabConfig` (str-key), `ILBattleAvatar*` 等。
- **重要FK結合**: `AvatarConfig` には `ServantID` カラムが存在しないため、記憶の精霊は **`ServantID % 10000 == AvatarID`**（`7/7` 完全一致）→ `SkillIDList -> AvatarServantSkillConfig.SkillID` で結合する。
- **粒度根拠**: ユーザー追加指示「キャラクター名や通常攻撃の性能説明文だけで1ファイルを作成するべきではありません」に直接対応し、1キャラに関する全テキストを1ファイルへ完全集約する。

### カテゴリ 7: `light_cones/` — 光円錐（想定 `172` docs）
- **パス規約**: `light_cones/{equipment_id}.txt`（`172` docs）
- **ソースデータ**: `ExcelOutput`（`3` テーブル）: `EquipmentConfig` (`172`), `ItemConfigEquipment` (`172`), `EquipmentSkillConfig` (`860` = `172 × 5` 重畳段階)。
- **FK結合**: `EquipmentConfig.EquipmentID -> ItemConfigEquipment.ID`（フレーバー・来歴テキスト）および `EquipmentConfig.SkillID -> EquipmentSkillConfig.SkillID`（`Level = 1..5` の `ParamList` `FixPoint` をインライン併記展開）。
- **粒度根拠**: 光円錐1種＝1ドキュメント（性能＋ストーリー）で検索性が高い。

### カテゴリ 8: `relics/` — 遺物・次元界オーナメント（想定 `64` docs）
- **パス規約**: `relics/{set_id}.txt`（`64` docs）
- **ソースデータ**: `ExcelOutput`（`6` テーブル）: `RelicSetConfig` (`64`), `RelicSetSkillConfig` (`98`, str-key + `FixPoint`), `RelicDataInfo` (`196`, str-key: 部位名・`ItemBGDesc`・`BGStoryTitle`・`BGStoryContent`), `ItemConfigRelic` (`790`), `RelicBaseType` (`7`), 他1テーブル（中間結合に `RelicConfig` を使用）。
- **FK結合**: `RelicSetConfig.SetID` → `RelicSetSkillConfig.SetID`（2pc/4pc）+ `RelicDataInfo.SetID`（全部位ストーリー）+ `ItemConfigRelic.ID -> RelicConfig.ID -> RelicConfig.SetID`（`790/790` 一致）。
- **粒度根拠**: 部位別6分割ではなく1セット1ファイルにまとめることで、セット効果と一連の背景物語が1ドキュメントで通読・検索できる。

### カテゴリ 9: `simulated_universe/` — 模擬宇宙・階差宇宙・黄金と機械・不可知域（想定 `133` docs）
- **パス規約**:
  - `simulated_universe/occurrences/event_{event_id}.txt`（`RogueHandBookEvent` `96` イベント図鑑＋紐付く `B1` 分岐対話: `96` docs）
  - `simulated_universe/equations/formula_{formula_id}.txt`（`RogueTournFormula.FormulaStoryJson` 階差宇宙方程式ストーリー: `27` docs）
  - `simulated_universe/{blessings_and_buffs|curios|scepters_and_components|equations_and_boons|dice_and_paths|occurrences_misc|talk_speakers|dlc_and_modes|tourn_weekly|misc}.txt`（全サブシステム構造化カタログ: `10` docs）
- **ソースデータ**:
  - `ExcelOutput`（`107` テーブル）: `RogueMazeBuff` (`1,853`), `RogueDialogueOptionDisplay` (`2,302`), `RogueMiracleEffect` (`1,038`), `RogueMiracleDisplay` (`314`), `RogueTournMiracleDisplay` (`166`), `RogueTalkNameConfig` (`524`), `RoguePersonaStyleGift` (`337`), `RogueTournFormulaDisplay` (`324`), `RogueTournWeeklyDisplay` (`306`), `RogueMagicUnit` (`277`), `RogueDLCChessBoardEvent` (`150`), `RogueHandBookEvent` (`96`), `RogueNousDiceSurface` (`80`), `RogueBonus` (`79`), 他全 `Rogue*` テーブル。
  - `B1` コンフィグ（`1,542` ファイル）: `Config/Level/RogueDialogue/` (`Opt*` `RogueDialogueEventConfig` + `Act*` `LevelGraphConfig`) および `Config/Level/Rogue/`（`RogueNPCConfig`, `LevelGraphConfig` — 計 `3,896` 件の `TalkSentenceID` を回収）。
- **粒度根拠**: 長文のイベント対話・方程式ストーリーは1件1ファイル（計 `123` 件）で文脈を保ち、祝福・奇物・セプター・サイコロ等の短文カタログ群は機能別 `10` ファイルへ集約する。

### カテゴリ 10: `currency_wars/` — 通貨戦争 / マネーウォーズ（`GridFight*`、想定 `5` docs）
- **パス規約**: `currency_wars/{roles_and_skills|augments_and_traits|equipment_and_items|stages_and_quests|misc}.txt`
- **ソースデータ**: `ExcelOutput` 全 `85` `GridFight*` テーブル（`17,146` 行）— `GridFightFrontSkill` (`8,024`), `GridFightBackBESkillConfig` (`1,062`), `GridFightBackSkillExtraDesc` (`1,069`), `GridFightBackRoleRank` (`498`), `GridFightRoleStar` (`482`), `GridFightAugment` (`411`), `GridFightBackEquipment` (`345`), `GridFightTraitMazebuff` (`273`), `GridFightItems` (`269`), `GridFightEquipment` (`240`), `GridFightBackBEConfig` (`210`, bin+str), `GridFightDivisionStage` (`168`, str-key), `GridFightGamePlayResource` (str-key), `GridFightConstCommon` (str-key) 等。
- **粒度根拠**: 大規模常設モード `GridFight` の全 `85` テーブルを5機能別ファイルへ束ね、検索ノイズを抑制。

### カテゴリ 11: `fate_collab/` — Fateコラボ・聖杯戦争（`Fate*`、想定 `4` docs）
- **パス規約**: `fate_collab/{masters_and_talks|hougu_and_reiju|traits_buffs_and_status|case_board_and_misc}.txt`
- **ソースデータ**: `ExcelOutput` 全 `30` `Fate*` テーブル（`1,516` 行）— `FateMazeBuff` (`383`), `FateMasterTalk` (`329`), `FateStatusConfig` (`141`), `FateRinHouguConfig` (`107`), `FateReiju` (`70`), `FateAffix` (`71`), `FateTraitBuff` (`64`), `FateReijuAffix` (`60`), `FateBuff` (`51`), `FateHougu` (`34`), `FateMaster` (`21`), `FateHandbookMaster` (`21`, bin+str), `FateRinCaseBoardInfo` (`19`) 等。*(プレイアブル4キャラの性能・プロフィール・ボイスは `characters/` に統合済み。)*

### カテゴリ 12: `enemies/` — 敵・ボス・戦闘ステータス・エンドコンテンツ（想定 `23` docs）
- **パス規約**:
  - `enemies/camps/{camp_id}.txt` + `enemies/camps/unaffiliated.txt`（`MonsterCamp` `19` 陣営 + 無所属 = `20` docs）
  - `enemies/unique_bosses.txt`（固有ボス: `1` doc）
  - `enemies/combat_status_and_buffs.txt`（状態異常・バフ・追加効果: `1` doc）
  - `enemies/endgame_challenges.txt`（忘却の庭・虚構叙事・末日の幻影・ステージ名: `1` doc）
- **ソースデータ**: `ExcelOutput`（`62` テーブル、`47,794` 行）— `MonsterConfig` (`2,781`), `MonsterTemplateConfig` (`665`), `MonsterUniqueConfig` (`35`), `MonsterTemplateUniqueConfig` (`29`), `MonsterSkillConfig` (`3,744`), `MonsterStatusConfig` (`754`), `StatusConfig` (`2,851`), `MazeBuff` (`2,058`, bin+str), `BattleEventConfig` (`522`, bin+str), `ExtraEffectConfig` (`326`), `ChallengeMazeConfig` (`639`), `StageConfig` (`29,776`), `StageTestConfig` (`839`), `EvoBdSCMazeBuff`, `PixAir*`, `TreasureDungeonBuff` 等。
- **重要FK結合**: 通常敵は `MonsterConfig.MonsterTemplateID -> MonsterTemplateConfig.MonsterTemplateID`（→ `MonsterCampID` で陣営分類）、固有ボスは **`MonsterUniqueConfig.MonsterTemplateID -> MonsterTemplateUniqueConfig.MonsterTemplateID`**（`35/35` 一致、`MonsterTemplateConfig` には `0/35`）で結合する。

### カテゴリ 13: `items/` — アイテム・消耗品・育成素材・レコード・装飾（想定 `7` docs）
- **パス規約**: `items/{consumables|materials|mission_items|valuables|music_records|profile_and_decor|synthesis_and_sources}.txt`
- **ソースデータ**: `ExcelOutput`（`15` テーブル: アイテム系 `13` + 蓄音機レコード `2`）— `ItemConfig` (`2,972`, `RPG.GameCore.ItemMainType` 別分類: `1`=`Virtual` [`58`], `5`=`Usable` [`1,191`], `6`=`Material` [`756`], `7`=`Mission` [`685`], `8`=`Display` [`260`], `9`=`Pet` [`22`]), `ItemComefrom` (`2,402`), `ItemConfigDisk` (`285`) + `BackGroundMusic` (`297`) + `BackGroundMusicGroup` (`7`), `ItemPlayerCard` (`126`), `ItemConfigPlayerRoomDynamic` (`83`), `ItemComposeTag` (str-key), `ItemComposeType` (str-key) 等。
- **粒度根拠**: 1アイテム1行のファイルを約3,000個出力する代わりに、アイテム種別7カテゴリへ統合して FTS 効率を最適化。

### カテゴリ 14: `world/` — 世界・マップ・エリア・探索ギミック・用語辞典（想定 `12` docs）
- **パス規約**:
  - `world/{world_id}.txt`（`9` 世界：マップエリア・フロア名・`NavMapTab` 地域解説・界域アンカー／施設 `MappingInfo`・探索ギミック）
  - `world/common_landmarks.txt`（世界非所属の共通ランドマーク・マップアイコン用 `MappingInfo` フォールバック: `1` doc）
  - `world/data_bank_terms.txt`（アーカイブ用語辞典 `NounAtlas` `103` 行 + `ChangeInfo` `11` 行: `1` doc）
  - `world/amphoreus_titans.txt`（オンパロス・タイタン図鑑 `TitanAtlas` `18` 行 + `TitanAtlasGroup` `4` 行 + `ChangeInfo` `6` 行: `1` doc）
- **ソースデータ**: `ExcelOutput`（`34` テーブル）— `WorldDataConfig` (`9` 世界), `MazePlane` (`383`) + `MazePlaneLD` (`11`), `MazeFloor` (`703`, str-key) + `MazeFloorLD` (`22`, str-key), **`MappingInfo`** (`1,742` 行 / `1,027` ユニーク ID), `MazeProp` (`1,877`), `MazeSkill` (`210`) + `MazeSkillLD` (`8`), `RaidConfig(+LD)`, `MiniMapIcon` (`425`, str-key), `PlayerRoomSubAreaConfig` (`3`), および適正移管された世界／マップ／図鑑テーブル：**`NavMapTab`** (`82` 行、`81` 件の地域ロア解説 — `system_and_ui/` より移管), **`NounAtlas`** (`103` + `ChangeInfo` `11`), **`TitanAtlas`** (`18` + `ChangeInfo` `6`) + **`TitanAtlasGroup`** (`4`), **`MapSpaceTypeConfig`** (`10`: 現実/夢境/黎明/永夜), **`SubNavMapName`** (`1`: 学長室), **`MapProgressConfig`** (`8`), **`MapShortCutConfig`** (`29`)（以上 `events/` より移管）。
- **FK 結合と `MappingInfo` 厳密結合・重複排除規則**:
  1. `WorldDataConfig.ID` → `MazePlane(+LD).WorldID` → `MazeFloor(+LD)`（`PlaneID` / `FloorID`）、および `NavMapTab.WorldID -> WorldDataConfig.ID` (`82/82`) / `NavMapTab.ID -> MazeFloor.FloorID` (`82/82`) を統合。
  2. **`MappingInfo` の多段 FK 結合チェーン**（`MappingInfo` 自体は `WorldID`/`PlaneID`/`FloorID` 列を持たないため、以下の優先順で必ず解決する）：
     - ① **`TeleportConfig.ID == MappingInfo.ID`**（**`491 / 491` 界域アンカーが完全一致** → `PlaneID` / `FloorID` → `MazePlane.WorldID`）
     - ② **`MapEntrance.ID == MappingInfo.ID`**（`183` 件）
     - ③ **`MappingInfoEntranceConfig.ID -> EntranceID -> MapEntrance`**（`52` 件）
     - ④ **`MapShortCutConfig.MappingInfoID -> EntranceID -> MapEntrance`**（`29` 件）
     - ⑤ **`MappingInfo.ID // 100 -> MazePlane.PlaneID`**（`64` 件）
     - ⑥ **`B1` `SharedRuntimeGroup.PropList[].MappingInfoID`**（配置プロップ由来）
     - ⑦ **共通フォールバック（`world/common_landmarks.txt`）**: 世界に属さない汎用マップアイコン（`2102` 救命アンカー、`2105` 戦利品、`1401..1406` 均衡の試練 等）を収容。
  3. **`WorldLevel` 重複排除**: `MappingInfo` の `1,742` 行（`1,027` ユニーク ID）のうち `902 / 1,027` ID は `WorldLevel` 間で `(Name, Desc)` が完全同一であるため、同一 `ID` 内で重複する `(Name, Desc)` を除外して FTS ノイズを防ぐ（差分のある `125` ID のみバリエーションを保持）。

### カテゴリ 15: `events/` — イベント・常設ミニゲーム（想定 `44` docs）
- **パス規約**: `events/{activity_slug}.txt`（`44` docs）
- **ソースデータ**:
  - `ExcelOutput`（`523` テーブル、`30,497` 行）をイベント接頭辞で44グループへ決定的に統合（上位: `activity_hub_and_misc` [`106` テーブル], `idle_live` [`29`], `dice_event` [`26`], `planet_fes` [`23`], `marble` [`19`], `drink_maker` [`19`], `limao_news` [`18`], `saga_of_primaveral_blade` [`18`], `chimera` [`17`], `mem_restaurant` [`16`], `origami_bird_clash` [`16`], `monopoly` [`15`], `train_party` [`15`], `hipplen` [`14`], `heliobus_ghost_hunting` [`12`], `misc_mechcraft` [`12`], `misc_chenling` [`11`], `evolve_build` [`10`], `aether_divide` [`10`], `luminary_wardance` [`10`], `belobog_museum` [`10`], `clock_park` [`9`], `aurum_alley` [`7`], `parkour` [`7`], `misc_cakerace` [`7`], `tales_of_the_fantastic` [`6`], `comic_dessert` [`6`], `space_zoo` [`6`], `sound_hunt_ninjutsu` [`6`], `pix_air` [`5`], `boxing_club` [`5`], `misc_blindbox` [`5`], `misc_teamtowers` [`4`], `dreamscape_pass` [`3`], `dreamjolt_tv` [`3`], `summon_event` [`3`], `misc_battlecollege` [`3`], `misc_fivedim` [`3`], `misc_raidcollection` [`3`], `fever_time` [`2`], `guess_silhouette` [`1`], `march_7th_photography` [`1`], `star_fight` [`1`], `silver_wolf_event` [`1`]）。
  - `B1` コンフィグ（`740` ファイル）: `Config/Level/TrainParty/` (`328`), `Config/Level/LittleGame/` (`282`), `Config/Gameplays/Hipplen/Incident/` (`76`), `Config/ConfigActivityClockPark/` (`54`) — `IdleLiveChatStoryPhase`, `CakeConfig`, `MazePuzzleOrigamiColony`, `ChimeraDuelMaster` を含め計 `292` 件のイベント内 `TalkSentenceID` を統合。
  - 文字列キー参照イベントテーブル（`IdleLiveEquip`, `AetherDividePassiveSkill`, `ActivityGuessSilhouette`, `NormalMode`, `SpecialMode`, `PetMarbleView`, `MarbleSeal`, `PlanetFesAvatar`, `MonopolyEventOption`, `BoxingClub*`, `AlleySpecialOrder`, `ChimeraTeam`, `ChenLingFesLevelConfig`, `SpaceZoo*`, `EvoBdSCGearTypeConfig`, `EvolveGearTypeConfig`, `MuseumActivityQuest`, `PixAirPlaneConfig`, `ActivityDiceConstValueCommo`, `FightFestConstValueCommon` 等）を漏れなく収録。

### カテゴリ 16: `system_and_ui/` — アチーブメント・チュートリアル・UI・残余 `TextMap`（想定 `37〜38` docs）
- **パス規約**:
  - `system_and_ui/achievements/{series_id}.txt` + `team_towers.txt`（`AchievementSeries` `9` シリーズ [`1,993` 件] + `TeamTowersAchievement` [`5` 件]: `10` docs）
  - `system_and_ui/tutorials/{category}.txt`（`TutorialGuideGroup` `886` -> `TutorialGuideData` `1,600`、`TutorialGuideTalkData` `2,880` [`B1` `TutorialData.TutorialJsonPath` 経由、1,336 `B1` コンフィグ]、`GuideChallenge*`/`GuideRogue*`: `10` docs）
  - `system_and_ui/loading_tips.txt`（`LoadingDesc` `423`: `1` doc）
  - `system_and_ui/mails.txt`（`SysMailConfig` `38` + `SysMailGotoConfig` `2`: `1` doc）
  - `system_and_ui/{quests|ui_menus_and_errors|shops_gacha_expeditions|text_joins_and_emojis}.txt`（`QuestData` `6,063`, `MenuItemName` `2,357`, `RetCodeError` `852`, `TextJoinConfig`/`TextJoinItem` `574`, `EmojiConfig` `495`, `ConstValueClient` `2,124` [str-key], `ShopConfig` / `ShopGoodsConfig` / `ShopGoodsPackConfig` / `CityShopConfig`, `GachaBasicInfo`, `ExpeditionData`, `RecommendConfig` [str-key] 等: `4` docs）
  - **`system_and_ui/residual_textmap_{nn}.txt`**（**取りこぼしゼロ保証キャッチオール**: カテゴリ 1〜16 の構造化データで一度も出力されなかった全 `Textmap_{lang}.bytes` エントリを `u64 hash64` 昇順に並べ、`2,000` キーごとに分割出力。言語別残余キー数に応じて EN/JP は `11` シャード [`00..10`, `21,026` キー]、CN および 3言語和集合は `12` シャード [`00..11`, `23,367` / `23,368` キー]）。

---

## 6. 100.00% 網羅性検証（ライブ実測カバレッジ表）

ライブ CDN `DesignData`（rev `17377843`）上の**全 `1,047` テキスト参照 `ExcelOutput` テーブル**、**全 `96,246` `B1`/`B6` バイナリコンフィグ**、および **EN / JP / CN `TextMap`** に対する全テーブル・全キー網羅検証スクリプトによる実測結果を以下に示す。

### 6.1 全16カテゴリ別 想定ドキュメント数・`TextMap` カバレッジ実測表

*(注: `Gross Union` は各カテゴリ単体が参照するユニーク `hash64` 総数、`Excl` 列はカテゴリ 1→16 の優先順で排他帰属したユニーク `hash64` 数であり、縦合計は各言語の `TextMap` 総キー数と **1キーの過不足もなく一致** する。)*

| # | カテゴリ (`output/<lang>/...`) | Excel テーブル | B1/B6 コンフィグ | 想定 Docs | 帰属 `TalkSentenceID` | Gross Union | Excl Union | Excl EN | Excl JP | Excl CN |
|---:|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| 1 | `stories/` | `10` | `33,243` | `2,271` | `223,991` | `249,689` | `249,689` | `249,689` | `249,689` | `249,689` |
| 2 | `conversations/` | `12` | `58,945` | `839` | `20,315` | `36,612` | `29,434` | `29,430` | `29,430` | `29,434` |
| 3 | `cutscenes/` | `0` | `336` | `336` | `0` | `2,215` | `1,938` | `1,938` | `1,938` | `1,938` |
| 4 | `books/` | `20` | `104` | `852` | `314` | `9,120` | `9,119` | `9,117` | `9,117` | `9,119` |
| 5 | `messages/` | `10` | `0` | `317` | `0` | `17,632` | `17,632` | `17,632` | `17,632` | `17,632` |
| 6 | `characters/` | `54` | `0` | `99` | `0` | `21,999` | `21,998` | `21,932` | `21,932` | `21,998` |
| 7 | `light_cones/` | `3` | `0` | `172` | `0` | `1,720` | `1,720` | `1,720` | `1,720` | `1,720` |
| 8 | `relics/` | `6` | `0` | `64` | `0` | `1,150` | `1,150` | `1,150` | `1,150` | `1,150` |
| 9 | `simulated_universe/` | `107` | `1,542` | `133` | `3,896` | `23,293` | `23,264` | `23,264` | `23,264` | `23,264` |
| 10 | `currency_wars/` | `85` | `0` | `5` | `0` | `15,289` | `15,270` | `15,228` | `15,228` | `15,270` |
| 11 | `fate_collab/` | `30` | `0` | `4` | `0` | `3,264` | `3,263` | `3,263` | `3,263` | `3,263` |
| 12 | `enemies/` | `62` | `0` | `23` | `0` | `24,699` | `24,665` | `24,432` | `24,432` | `24,665` |
| 13 | `items/` | `15` | `0` | `7` | `0` | `11,713` | `11,674` | `11,674` | `11,674` | `11,674` |
| 14 | `world/` | `24` | `0` | `9` | `0` | `5,017` | `4,379` | `4,379` | `4,379` | `4,379` |
| 15 | `events/` | `523` | `740` | `44` | `292` | `37,858` | `37,636` | `37,620` | `37,620` | `37,636` |
| 16a | `system_and_ui/`（構造化分） | `86` | `1,336` | `26` | `0` | `20,562` | `19,329` | `19,281` | `19,281` | `19,329` |
| **小計** | **構造化ドキュメント合計** | **`1,047`** | **`96,246`** | **`5,201`** | **`248,808`** | — | **`472,160`** (`95.28%`) | **`471,749`** (`95.73%`) | **`471,749`** (`95.73%`) | **`472,160`** (`95.28%`) |
| 16b | `system_and_ui/residual_textmap_*` | `0` | `0` | `11〜12`* | `0` | `23,368` | `23,368` (`4.72%`) | `21,026` (`4.27%`) | `21,026` (`4.27%`) | `23,367` (`4.72%`) |
| **合計** | **全カテゴリ総計（100.00%）** | **`1,047`** | **`96,246`** | **`5,212〜5,213`*** | **`248,808`** | — | **`495,528`** (**`100.00%`**) | **`492,775`** (**`100.00%`**) | **`492,775`** (**`100.00%`**) | **`495,527`** (**`100.00%`**) |

*\*残余シャード数は `ceil(残余キー数 / 2000)` により言語ごとに決定される: EN / JP は `11` シャード（`00..10`）で総計 **`5,212` docs**、CN および 3言語和集合は `12` シャード（`00..11`）で総計 **`5,213` docs**。*

*(注: 上記 §6.1 は `DesignData` rev `17377843` の全 `1,047` テーブルに対する初期網羅監査ベースライン値である。最終設計では §5 で規定した通り、`PerformanceSkip*`/`PerformanceReplayOverride`/`PerformanceRecallData`/`PerformanceCategoryData`/`MainStoryActView`/`StroyLineUIData` を `stories/` へ、`NavMapTab`/`NounAtlas`/`TitanAtlas`/`TitanAtlasGroup`/`MapSpaceTypeConfig`/`SubNavMapName`/`MapProgressConfig`/`MapShortCutConfig` を `world/` へ、`StoryAtlasTextmap` を `characters/` へ適正移管している（全 `1,047` テーブル合計および `100.00%` カバレッジは不変）。さらに `hsr-asb` が `LiveStreamSwitchClip` の固有 `21` `TextID` を残余から `stories/` へ直接回収する。)*

### 6.2 `TalkSentenceConfig`（全 `248,808` 非ゼロ台詞）完全帰属内訳（Option A `hsr-asb` 既定）

| 帰属階層 | 帰属経路 | 台詞数 | 比率 | 出力先 |
|---|---|---:|---:|---|
| **Tier 1（直接グラフ＋Excel）** | `B1`/`B6` 直接タスクグラフ（`150,154` 行、`PlayMissionTalk` `StartSentenceID`/`EndSentenceID` 範囲 `315` 行含む）＋ Excel 8テーブル直接参照（`2,097` 行; 和集合） | **`150,522`** | **`60.50%`** | `stories/`, `conversations/`, `simulated_universe/`, `books/`, `events/` |
| **Tier 2（`hsr-asb` `.playable` 厳密抽出・既定）** | `crates/hsr-asb` による `23,516` `.playable`（`58` `.block` / `139.97 MiB`、`0.90s` コールド）の `TrackAsset.m_Start` 順直接抽出（`PlaySimpleTalkClip`, `ScreenTransferTextClip`, `BPTalkClip`, `DebateClip` 等；無アンカー **`431/444` [`97.07%`]** グラフ含む） | **`+83,616`** | **`33.61%`** | `stories/{main\|gap\|companion\|branch\|daily}/{main_mission_id}.txt`（厳密帰属累計 **`234,138` = `94.11%`**） |
| **Tier 3（未紐付けフォールバック）** | 未ルーティング `B1` ミニゲーム（`LINews`/`FiveDim` 等）・動的計算 `B1` ID・削除済み／未使用行の数値ブロック補完（`TalkSentenceID // 10000`） | `14,670` | `5.89%` | `stories/unattached_dialogues/block_{sid_prefix}.txt` |
| **合計（全非ゼロ行; 物理行 `248,809` のうち `ID=0` 空行 `1` 件除く）** | **全 `TalkSentenceConfig` 台詞** | **`248,808`** | **`100.00%`** | **未抽出台詞 `0` 件** |

*(注: `--no-asb` 指定時またはローカル `Asb/` 不在時は、`B6` カスタム文字列アンカー `11,993` 行 [`4.82%`] ＋経験的プレフィックス結合 `83,037` 行 [`33.37%`] ＋未紐付けフォールバック `3,256` 行 [`1.31%`] の `DesignData` 単体モードへ自動退避し、同様に全 `248,808` 台詞の `100.00%` 収録を維持する。)*

### 6.3 残余 `TextMap`（`4.27%〜4.72%`）および非 `TextMap` テキストの網羅確認
1. **残余 `TextMap` キャッチオール（EN/JP `21,026` キー、CN `23,367` キー、Union `23,368` キー）**:
   - 主に C# UI コード／Prefab から直接参照されるシステム文言、未解決 `B1` エントリ `38` 件に含まれる `93` 個の非 Excel `TextID`、および戦闘アビリティ上書き文字列等から成る。
   - これら全件を `system_and_ui/residual_textmap_00.txt` 〜 `residual_textmap_10.txt`（EN/JP: `11` シャード）または `residual_textmap_11.txt`（CN: `12` シャード、1シャード最大 `2,000` キー、`u64 hash64` 昇順）へ出力することで、**未抽出の `TextMap` エントリが `0` 件になることを実行時アサーションで検証**できる。
2. **インライン非 `TextMap` 文字列の監査結果**:
   - 全 `2,192` `ExcelOutput` テーブル（`921,066` 行）の非ASCII文字列は `8` テーブル `9` フィールドのみ（開発者コメント `SpecialAvatarRelic.Comment2`/`DecalConfig.Comment`/`TalkSentenceImage.Comment`、禁則文字 `AllowedTextLanguage`、`Default_Nickname_*`、`≤/≥`、`TestHotUpdateExcel`、ゼロ幅スペース混入1件）であり、**ユーザー向けゲーム本文は `0` 件**。
   - 全 `B1`/`B6` コンフィグのインラインCJKも100%デバッグログ・開発コメント・非稼働 WhiteBox プロトタイプ（`ElfSpecialEventConfig_002`）であり、**ユーザー向けゲーム本文は `0` 件**。
   - 非 `DesignData` ファイル群（`Lua` `20,327` モジュール、`Asb` `733,565` バンドル、`Video` `1,236` `.usm`、`Audio` `840` `.pck`、`RawRes`、`NativeData`、`IFix`）にも固有ゲームテキストは **`0` 件**（詳細は `01-overview-and-architecture.md` 参照）。
   - 以上により、本分類体系に基づく `DesignData` 抽出のみで **Honkai: Star Rail v4.7 の全テキストデータ 100.00% 網羅**が成立する。

### 6.4 将来バージョン（v4.8+）前方互換性と未知テーブル自動フォールバック

Rust 抽出器は事前生成スキーマや外部鍵に一切依存せず、実行時に `--game-dir`（例: `vendor/StarRail_4.7` や将来の `vendor/StarRail_4.8` 内の `GameAssembly.dll` + `global-metadata.dat` + `startup-metadata.dat`）と CDN `DesignData` から全スキーマ・パス索引・テーブル対応・`enum` 基底型を動的導出する（結果は任意で `output/cache/` にキャッシュ）。これにより、v4.8 以降のマイナーアップデートに対しても以下の通り取りこぼしなく前方互換を維持する：

1. **既存ドメインへのコンテンツ追加（コード変更不要で自動対応）**:
   - スキーマおよび `B1`/`B6` パス索引を実行時に動的導出するため、新キャラクター（`*LD`・記憶の精霊・強化キット含む）、開拓／開拓クエスト・幕間（続聞）／同行／冒険／デイリー任務、新規マップの NPC・街頭会話、アイテム、光円錐、遺物セット、書籍、スマホメッセージ、敵、アチーブメント、チュートリアルは既存テーブルおよび `B1`/`B6` 構造へ自動追加され、**コード変更ゼロで完全抽出**される。
   - 未知の `MainMissionType` 値が追加された場合は、§2 で予約済みの `stories/other/{main_mission_id}.txt` へ自動フォールバックする。
2. **新イベント・新常設モードによる未知 `ExcelOutput` テーブルの自動収録**:
   - 将来ビルド（例: `vendor/StarRail_4.8`）で、既知の `44` イベントスラグやコアテーブル群に一致しない新規テキスト参照テーブル（`RPG.Client.TextID` 型フィールド、または `xxHash64` で `TextMap` にヒットする文字列フィールドを持つテーブル；難読化クラス／フィールド名も型ベースで自動検出）が追加された場合、ドロップせず汎用スキーマ駆動 `ExcelOutput` 抽出器で自動出力する：
     - `Activity*` 等のイベント系テーブル、または共通接頭辞を持つ新イベント／新モードのテーブル群 → **`events/extra_{slug}.txt`** へ自動出力（小文字 ASCII `snake_case` スラッグ）。
     - その他の未分類テキスト参照テーブル → **`system_and_ui/extra_tables/{table}.txt`** へ自動出力（小文字 ASCII `snake_case` テーブル名、`details.subsystem = "extra_tables"`）。
   - なお、新規の大型常設モードを専用のセマンティックカテゴリへ昇格したい場合も、宣言的なテーブルマッピングを数行追加するだけで対応できる。
3. **`hsr-asb` の前方互換性とグレースフル劣化**:
   - `hsr-asb` は `UnityPlayer.dll` の静的バイト走査＋Oodle マジック自己検証により `Mr0k` 鍵のローテーションへ自動追従し、`.playable` 内のローカル `MonoScript`（`ClassID=115`, `ext_script_refs = 0`）でクラス識別を行う。万一 v4.8+ で stripped TypeTree のフィールド構成が変化した場合も、厳密 EOF チェック（`pos == body.len()`）で即座にドリフトを検知し、IL2CPP レイアウト補完または `--no-asb` と同等の `DesignData` フォールバックへ安全に退避するため抽出全体が停止しない。
4. **100.00% 網羅性の最終安全網**:
   - 万一、新フォーマットのコンフィグや未登録の UI 参照から新キーが出現した場合でも、**`system_and_ui/residual_textmap_{nn}.txt`** がすべての未出力 `TextMap` `u64 hash64` キーを漏れなく捕捉し、`--strict-coverage` 検証により 100.00% の `TextMap` 網羅性（取りこぼしゼロ）を保証する。

