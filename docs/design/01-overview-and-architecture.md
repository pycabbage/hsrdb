# 01. 全体概要・アーキテクチャ設計（Honkai: Star Rail 全テキスト抽出器）

> **リファレンス検証ビルド**: Honkai: Star Rail v4.7 Global / Cognosphere（`vendor/StarRail_4.7`、クライアント版数 `OSPRODWin4.7.0`、ローカルリビジョン `17006872`、ライブ CDN `DesignData` リビジョン `17377843`）
> **関連設計ドキュメント**:
> - [02-output-format-and-taxonomy.md](./02-output-format-and-taxonomy.md) — 出力ディレクトリ構造・全 16 カテゴリの抽出仕様・100.00% カバレッジ内訳・マークアップ整形規則・メタデータスキーマ・v4.8+ 未知テーブル自動フォールバック
> - [03-extracted-examples.md](./03-extracted-examples.md) — ライブ v4.7 データから実際に抽出した `.txt` + `.txt.metadata.json` の出力例集
> - [04-binary-protocols-and-rust-design.md](./04-binary-protocols-and-rust-design.md) — バイナリプロトコル仕様（`DesignData`＋`Asb`/`.playable`）・実行時自己完結 IL2CPP／スキーマ導出アルゴリズム・8 クレート Rust ワークスペース設計・テスト計画

---

## 1. プロジェクトの目的と厳格要件

本ツール（`hsrdb`）は、ローカルに配置されたゲームデータディレクトリ（`vendor/StarRail_4.7` および同構成の将来バージョン）のみを起点として、Honkai: Star Rail に含まれる**全てのユーザー向けテキストデータを一切の漏れなく** `.txt` + `.txt.metadata.json` ペアとして `output/<lang>/` へ抽出するクロスプラットフォーム Rust 製 CLI・ライブラリ群である。

### 1.1 厳格な入出力境界（完全自己完結原則）

| 区分 | 内容 | 制約・保証 |
|---|---|---|
| **入力** | (1) Rust 抽出器バイナリ（`hsrdb`）<br>(2) `--game-dir` で指定するゲームデータ一式（例: `vendor/StarRail_4.7` や将来の `vendor/StarRail_4.8`、読み取り専用；`DesignData` 起動設定・IL2CPP メタデータ・`Asb` `.playable` 58 ブロックおよび `UnityPlayer.dll` の静的バイト読取）<br>(3) 任意の前回実行キャッシュ（`output/cache/`） | **外部の復号鍵・事前抽出スキーマファイル・事前生成パス一覧・外部ツール（Python/objdump/Capstone/Oodle Windows DLL 等）を一切要求しない。** キャッシュが完全に空／不在の状態でも 100% 正常動作し、キャッシュ有無にかかわらずバイト同一の出力を生成する。公開ログイン前 CDN アクセスのみゲーム内データから自動導出して実行する。 |
| **出力** | (1) `output/<lang>/**/*.txt` + `.txt.metadata.json`<br>(2) 任意の中間キャッシュ **`output/cache/`** | `output/cache/` に保存する CDN バンドル（`designdata/`）、導出済みバイナリスキーマ／パス索引（`schema/`）、および `.playable` タイムライン索引（`asb/`）は、すべて Rust 抽出器＋`--game-dir`（＋公開 CDN）から完全に再生成可能である。 |

### 1.2 機能・品質要件との対応

| 要件 | 設計上の対応 |
|---|---|
| **全テキストデータのゼロ漏れ抽出**（ストーリー、書籍、ストーリー外会話、選択肢、模擬宇宙、キャラ性能説明文、その他すべて） | インストール済み `11,580` ファイル（`98.64 GiB`）＋ライブ CDN 全サブシステムを網羅監査し、**全ゲームテキストの 100% が `DesignData` 内に集約**されていることを証明済み（§3）。さらに `crates/hsr-asb` がローカル `.playable`（`58` `.block` / `139.97 MiB` のみ部分シーク）から `PlayTimeline` 台詞順序と `LiveStreamSwitchClip` の固有 `21` `TextID` を厳密回収し、`Textmap_{lang}.bytes` 全キーに対する残余キャッチオール出力と自動カバレッジ検証で **`100.00%`（漏れ 0 件）** を機械的に保証する。 |
| **非テキスト資産の除外**（ボイス、3D モデル、画像、効果音など） | 音声 `.pck`・動画 `.usm`・3D モデル／テクスチャ等の巨大 `.block` 群はダウンロードも全展開もしない。CDN から取得するのは `DesignData` のみ（既定 3 言語 `en,jp,cn` で `371.16 MiB` [`B0..B4,B6` + 3 言語；全 `tag == ""` 共通バンドル＋`StartTextMap` 含め `395.17 MiB`]、全 13 言語でも `1.11 GiB`）。ローカル `Asb` からも `.playable` を含む **`58 / 9,893` `.block` ファイル（`139.97 MiB` = `59.01 GiB` の `0.232%`）のみ** を O(1) 部分シーク読取する（`--no-asb` で完全無効化も可能）。 |
| **実行時完全自己完結スキーマ導出** | 事前生成した v4.7 固定スキーマファイルを同梱せず、Rust 抽出器自身が `--game-dir`（`GameAssembly.dll` + `global-metadata.dat` + `startup-metadata.dat`）から純粋 Safe Rust（`#![forbid(unsafe_code)]` + `iced-x86`）で実行時に IL2CPP メタデータ・全バイナリスキーマ・全ポリモーフィックディスパッチャ・パス索引を導出し（コールド起動 **`~0.2–0.5 秒`**）、`output/cache/schema/<fingerprint>/` へキャッシュする（ウォーム起動 **`< 50 ms`**）。また `hsr-asb` も `UnityPlayer.dll` 生バイトから `Mr0k` 鍵を動的導出する（コールド **`0.90 秒`**／ウォーム **`< 20 ms`**）。 |
| **クロスプラットフォーム対応** | **Windows / Linux / macOS** の全 OS で同一動作する純粋 Safe Rust 実装（OS 固有 API・Windows 専用 DLL ゼロ、`GameAssembly.dll`/`UnityPlayer.dll` の実行・ロードなし、`memmap2` 不要、`oozextract` + `lz4_flex`、`rustls-tls`、パス `/` 正規化、改行 LF 統一；§5.4）。 |
| **バージョン前方互換性（`v4.7` → `v4.8+`）** | ハードコード RVA・鍵・難読化シンボル名ゼロの構造的導出により、マイナーアップデート時の新キャラ／新任務／新書籍／新遺物／シンボル再難読化・`Mr0k` 鍵ローテーションにコード変更なしで自動追従し、`.playable` レイアウト変動時のグレースフル EOF 劣化フォールバックおよび未知イベントテーブルの汎用スキーマ抽出＋残余 `TextMap` でゼロ漏れ収容する（§5.5）。 |
| **全文検索（FTS）に適したドキュメント粒度** | キャラ名や通常攻撃 1 個単位の細切れファイルを生成せず、意味的なまとまり（キャラ単位・書籍シリーズ単位・任務単位・遺物セット単位・模擬宇宙イベント単位・世界単位など）で **16 カテゴリ**（v4.7 ベースラインで EN/JP `~5,215`・CN `~5,216` ドキュメント）に集約する（詳細は [02](./02-output-format-and-taxonomy.md) 参照）。 |
| **出力先・言語オプション・Rust 規約** | `output/<lang>/` に出力（CLI `--lang` 既定値 `en,jp,cn`、全 13 言語・`all` 対応）。`crates/` 以下 **8 クレート構成**（`hsr-asb` 含む）、ルート `[workspace.dependencies]`・`rustfmt.toml`・`[workspace.lints.clippy]` を有効化（詳細は [04](./04-binary-protocols-and-rust-design.md) 参照）。 |

---

## 2. 全体データフロー・アーキテクチャ

```mermaid
flowchart LR
    subgraph Local["ローカルゲームデータ (--game-dir, 読み取り専用)"]
        BV["StreamingAssets/<br/>BinaryVersion.bytes (246 B)<br/>ClientConfig.bytes (201 B)"]
        BIN["GameAssembly.dll (PE)<br/>il2cpp_data/Metadata/<br/>global-metadata.dat (101.91 MiB)<br/>startup-metadata.dat (4.03 MiB)"]
        ASB_LOCAL["StreamingAssets/Asb/Windows/<br/>AsbV (SRAM) / BlockV (SRBM)<br/>58/9,893 .block (139.97 MiB 部分シーク)<br/>UnityPlayer.dll (生バイト Mr0k 鍵導出)"]
    end

    subgraph Network["公開ログイン前エンドポイント (無認証・HTTPS)"]
        DP["query_dispatch -> query_gateway<br/>(Base64 + Protobuf)<br/>ex_resource_url (field 5)"]
        CDN["autopatchos.starrails.com<br/>M_DesignV.bytes (SRMI v3)<br/>DesignV_{md5}.bytes (BE v4)<br/>共通 B0..B6 + 指定言語 TextMap"]
    end

    subgraph Cache["中間キャッシュ (output/cache/, 任意・再生成可能)"]
        DD["output/cache/designdata/{rev}/<br/>MD5 検証済み DesignData バンドル"]
        SC_CACHE["output/cache/schema/{fingerprint}/<br/>schema.hsrs.zst (~424.8 KiB)<br/>paths.hsrp.zst (~183.8 KiB)"]
        ASB_CACHE["output/cache/asb/{fingerprint}/<br/>playables.zst (<20ms ウォーム)<br/>全13言語共通 .playable 索引"]
    end

    subgraph Bootstrap["実行時自己完結スキーマ導出 (コールド ~0.2-0.5s / ウォーム 0ms)"]
        IL2["hsr-il2cpp<br/>(純粋 Rust PE + iced-x86 マイクロ評価器)<br/>ゼロハードコード RVA/シンボル復元"]
        SCH["hsr-schema<br/>(iced-x86 + rayon)<br/>全 10,805 型・309 ディスパッチャ・<br/>2,192 Excel 導出 + HSRS/HSRP キャッシュ"]
    end

    subgraph Pipeline["デコード・整形・セマンティック抽出パイプライン"]
        DEC["hsr-designdata<br/>DesignV (無圧縮無暗号) + xxHash64<br/>TextMap / Excel / B1・B6・derive_path_table (113,876 パス)"]
        ASB["hsr-asb (Option A / --no-asb で省略可)<br/>SRAM BDZ MPHF (23,517/23,517)<br/>動的 Mr0k + oozextract + lz4_flex<br/>23,516 .playable (0.90s コールド)"]
        RND["hsr-text<br/>XML 41/42 タグ除去・{NICKNAME} 保持<br/>ルビ既定除去 (--keep-ruby)・FixPoint・NFC"]
        BLD["hsr-extractor<br/>16 カテゴリ FK 結合・PlayTimeline 厳密復元 (94.11%)<br/>残余 TextMap 100.00% 網羅検証"]
    end

    subgraph Output["出力ディレクトリ (output/{lang}/)"]
        OUT["16 カテゴリ配下の<br/>{path}.txt + {path}.txt.metadata.json"]
    end

    BV --> DP --> CDN -->|"並列取得 + MD5 検証"| DD
    BIN -->|"キャッシュミス時のみ"| IL2 --> SCH --> SC_CACHE
    DD --> SCH
    DD --> DEC
    SC_CACHE -->|"ウォーム <50ms"| DEC
    DEC -.->|"コールド時 paths.hsrp.zst 保存"| SC_CACHE
    ASB_LOCAL -->|"キャッシュミス時 0.90s"| ASB
    DEC -->|"参照 .playable 一覧"| ASB
    ASB -.->|"playables.zst 保存"| ASB_CACHE
    ASB_CACHE -->|"ウォーム <20ms"| BLD
    ASB --> BLD
    DEC --> RND --> BLD
    DEC --> BLD
    BLD -->|"原子的書き込み + 100% 検証"| OUT
```

### パイプラインの 5 ステージ

1. **Bootstrap & Dispatch (`hsr-dispatch`)**:
   - `--game-dir` の `BinaryVersion.bytes` と `ClientConfig.bytes` を解析し、`version`・`dispatch_seed`・`GlobalDispatchUrlList` を取得する。
   - 公開 `query_dispatch` → `query_gateway`（`os01→os02`・`dp01→dp02` 自動フェイルオーバー）を実行して `ex_resource_url`（field 5）を取得し、対象言語に必要な `DesignData` バンドル（`B0, B1, B2, B3, B4, B6` + 指定言語フル `TextMap`）を並列ダウンロード＋MD5 検証して `output/cache/designdata/<rev>/` へ保存する（`--offline` 時は既存キャッシュを使用）。
2. **実行時自己完結メタデータ＆スキーマ・パス索引導出 (`hsr-il2cpp` + `hsr-schema` + `hsr-designdata`)**:
   - `GameAssembly.dll`（PE ヘッダ／COFF タイムスタンプ）・`global-metadata.dat`・`startup-metadata.dat`・`DesignV` MD5 から SHA-256 フィンガープリントを算出し、`output/cache/schema/<fingerprint>/` に有効な `schema.hsrs.zst`（`424.8 KiB`）および `paths.hsrp.zst`（`183.8 KiB`）が存在すれば **`< 50 ms`** で即ロードし、`hsr-il2cpp` / `iced-x86` は一切実行しない（`0 ms`）。
   - キャッシュ不在／バージョン変更時（コールド起動）は、純粋 Safe Rust（`#![forbid(unsafe_code)]` + `iced-x86`）で `hsr-il2cpp` と `hsr-schema` が `GameAssembly.dll`（必要セクションのみ読込）・`global-metadata.dat`・`startup-metadata.dat` から IL2CPP メタデータ、全 `10,805` バイナリスキーマ、全 `309` ポリモーフィックディスパッチャ（`10,044` スロット）、全 `2,192` Excel ファイル定義を導出し、さらに `hsr-designdata::derive_path_table` がこれらと `DesignData` を連携させて全 `113,876` `B1`/`B5`/`B6` パス索引を **ハードコード RVA・難読化シンボル名・外部ファイル一切なし** で動的導出（合計 **`~0.2–0.5 秒`**、ピーク RAM `< 450 MiB`）し、`hsr-schema` 経由で `output/cache/schema/<fingerprint>/` へ保存する。
3. **DesignData デコード & `.playable` タイムライン抽出 (`hsr-designdata` + `hsr-asb`)**:
   - `DesignData` 全バンドルは**無圧縮・無暗号**であり、`DesignV` から `(offset, size)` スライスで O(1) 参照する。指定言語の `Textmap_{lang}.bytes`（約 `492,767`〜`495,527` 行、`u64 hash64` キーで衝突 0 件）、`ExcelOutput`（`B2`/`B3`/`B4`: テキスト関連 `1,047` テーブル＋FK 補助テーブル、`*LD.bytes` 統合）、および `GameCoreConfigLoader` バイナリ設定（`B1`/`B6`: `96,246` ファイル）を完全デコードする。
   - 並行して **`hsr-asb`**（既定有効、`--no-asb` で無効化可）が `AsbV`（`SRAM` + Jenkins `lookup2` BDZ MPHF、`23,517/23,517`）と `BlockV`（`SRBM`）から `B1`/`B6` 参照 `.playable` を含む **`58 / 9,893` `.block` ファイル（`139.97 MiB` = `0.232%`）のみ** を O(1) 部分シークし、`UnityPlayer.dll` 生バイトから動的導出した `Mr0k` 鍵＋`oozextract`＋`lz4_flex`（100% Pure Safe Rust）で全 `23,516/23,516` `.playable` の `TrackAsset`・9 種対話／テキストクリップを **`0.90 秒`** で抽出し、`output/cache/asb/{fingerprint}/playables.zst` へキャッシュする（ウォーム **`< 20 ms`**、全 13 言語共通）。
4. **テキスト整形・プレースホルダ解決 (`hsr-text`)**:
   - リテラル `\n` 復元、全 `41/42` 種の XML タグ除去（スペース属性付き `15` タグ・ネスト `<unbreak>` 対応、地の文 `<...>` 保護）、`{NICKNAME}` のリテラル保持（`--nickname <TEXT>` で任意上書き可）、`{F#...}{M#...}` 展開、`{RUBY_B#...}` の既定ルビ除去（`--keep-ruby` で `base（top）` / `base (top)` 保持可）、`{TEXTJOIN#N}`・`{LAYOUT_*#...}` 展開、デュアルモード `FixPoint` による `#N[fmt]%` 展開（光円錐 `30%/38%/45%/53%/60%`・キャラスキル `"50% (Lv.1) -> 100% (Lv.10)"`）、Unicode NFC 正規化を行う。
5. **セマンティック統合・出力・網羅性検証 (`hsr-extractor`)**:
   - Excel テーブル群と `B1`/`B6` グラフおよび `hsr-asb` `.playable` タイムライン索引を FK 結合し（`TalkSentenceConfig` 厳密帰属率 **`94.11%`** = `234,138 / 248,808`、無アンカーグラフ **`431 / 444` [`97.07%`]** を `m_Start` 順に復元）、16 カテゴリ単位で FTS 最適粒度の `.txt` + `.txt.metadata.json` を決定論的に生成する。
   - 処理済み `TextMap` `u64 hash64` 集合をトラッキングし、いずれのドメイン文書にも未参照の残余キーを `system_and_ui/residual_textmap_NN.txt` として必ず出力することで、**各言語 `TextMap` の `100.00%` カバレッジ**を厳密検証する。

---

## 3. 全データソース網羅監査サマリー（ゼロ漏れ根拠）

実装に先立ち、`vendor/StarRail_4.7` 内の**全 `11,580` ファイル（`105,915,342,064 B` = `98.64 GiB`、未分類ファイル 0 件）**およびライブ CDN の全更新サブシステムに対して独立したクロス検証を含む完全監査を実施した。

その結果、**ユーザー向けゲームテキストは 100% が `DesignData` 内に存在し、`DesignData` 外部に固有のゲームテキストは 0 件**であることが証明された。

| データソース | ローカル規模（rev `17006872`） | ライブ CDN 規模 | 監査手法と検証結果 | 抽出器での役割 |
|---|---|---|---|---|
| **`DesignData`** (`TextMap` `B7..B32`) | `13` StartTextMap (`1.17 MiB`, `cn` `1,153` 行・他 12 言語 `1,152` 行) | **rev `17377843`**: 全 `13` 言語 `925.81 MiB`（`6,408,813` 行、`492,767`〜`495,527` 行/言語；CDN StartTextMap は全 13 言語 `1,153` 行） | 全 13 言語バイト完全デコード（エラー 0）。`StartTextMap` は `TextMap` の 100% 真部分集合。`u64 hash64` は全言語で衝突 0 件（`i32 hash32` は各言語 3 件衝突）。 | **抽出中核** |
| **`DesignData`** (`ExcelOutput` `B2`/`B3`/`B4`) | `12` 起動用テーブル (`0.07 MiB`, `1,075` 行) | **rev `17377843`**: `2,235` ファイル (`52.70 MiB`, `2,192` テーブル + `43` ヘッダ, `921,066` 行) | `2,235/2,235` EOF 完全デコード。テキスト参照テーブル **`1,047` 個**（バイナリ `TextID` `1,004` + 文字列キー `57`、重複 14）＋ `14` 個の `*LD.bytes` を特定。EN\|JP\|CN 和集合 `495,528` キーの **`94.34%`（`467,474` 件）** をカバー。インライン散文 0 件。 | **抽出中核** |
| **`DesignData`** (`B0`/`B1`/`B5`/`B6` バイナリ設定) | `9` 起動用設定 (`0.20 MiB`) | **rev `17377843`**: `141,836` エントリ (`156.23 MiB`) | `96,246/96,246`（`100.0000%`）EOF 完全デコード。`B1`+`B6` から `150,154` `TalkSentenceID`、Excel 未掲載の **`5,493` 固有バイナリ `TextID`**・**`1,388` 固有文字列キー**を回収。`B5`（`1,660` 件）および未解決 `B6`（`135` 件）はテキスト 0 件。未解決 `B1` の固有 93 キーも全件 `TextMap` 内に存在。ライブインライン CJK 散文 0 件。 | **抽出中核（`B0,B1,B6`）** |
| **`GameAssembly.dll` + `il2cpp_data/Metadata/`** | `3` ファイル (`643.82 MiB`: `GameAssembly.dll` `537.88 MiB` + `global-metadata.dat` `101.91 MiB` + `startup-metadata.dat` `4.03 MiB`) | — | ゲームテキスト 0 件。ただしコールド起動時に `hsr-il2cpp` / `hsr-schema` がバイナリスキーマ・ポリモーフィックディスパッチャ・文字列リテラルを動的導出するために読み取る（ウォームキャッシュ時はスキップ）。 | **スキーマ導出元（テキスト 0）** |
| **`RawRes/RawConfig`** (`*.dat`, `AsRf`, `Octrees`, `Stages`) | `118` ファイル (`861.31 MiB`; `38` `.dat` = `360.22 MiB`) | rev `17211182`: `2` `.dat` 更新 + `AsRfIncrV.bytes` (`28.30 MiB`) | IL2CPP 全 `85,219` 型監査（`IConfigDataPoolMember` 実装 92 型中テキスト関連 0、`GameCoreConfigLoader` 545 `Load*` 中 DBDC は 3D ステージ 7 種のみで残り 538 種は `DesignData`）＋全 `10,235` DBDC チャンク完全パース（全 `1,771,840` 文字列がアセットパス／エンジン識別子、ゲームテキスト 0 件）。`AsRf` (`SRAR`)・`Octrees/Stages` (`77` `GFF\x01`, `459.65 MiB`) もテキスト 0 件。 | **対象外** |
| **`Lua`** (`Lua/Windows/`) | `16` ファイル (`43.52 MiB`, `20,327` モジュール) | rev `17175930`: 全 `14` バンドル更新 (`52.17 MiB`, 同 `20,327` パス) | `\x04\x01` バイトコード全 `20,327/20,327` 展開（文字列定数 `974,708` ローカル / `1,135,475` CDN）。CJK `427` 文字列（`253` モジュール）および英語候補 `341` 件を全数確認：100% デバッグログ・DevUI・エラーメッセージのみ。 | **対象外** |
| **`Asb`** (`.block` / `UnityFS` `ENCR`) | `9,901` ファイル (`59.09 GiB`, `9,893` `.block`, `733,520` バンドル) | rev `17211182`: `+3`/`-1` ブロック（マニフェスト `81.47 MiB` 確認） | 全 `733,520` バンドル監査の結果、固有の本文テキストは `0` 件（`4,682` `TextAsset`・UI プレハブにゲーム本文なし）。一方、`PlayTimeline` 演出順序を持つ `.playable`（`23,516` バンドル）は `AsbV`（`SRAM` + Jenkins `lookup2` BDZ MPHF, `23,517/23,517` 一致）＋`BlockV`（`SRBM`）経由で **`58 / 9,893` `.block` ファイル（`139.97 MiB` = `0.232%`）のみ** に局在し、Pure Safe Rust（`oozextract 0.5` + `lz4_flex` + 動的 `Mr0k`）で **`0.90 秒`** 展開・厳密 EOF 検証（`0` エラー）可能。`TalkSentenceConfig` 厳密帰属率を `60.50%` → **`94.11%`**（`234,138 / 248,808`）、無アンカーグラフ **`431 / 444`**（`97.07%`）を `m_Start` 順に復元＋`LiveStreamSwitchClip` の固有 `21` `TextID` を回収。 | **YES: `.playable` `58` ブロック `139.97 MiB` のみ部分シーク**（`hsr-asb`、`--no-asb` で省略可；§6 判断 5） |
| **`Video`** (`.usm`) | `1,237` ファイル (`30.83 GiB`, `1,235` `.usm`) | rev `17211182`: `1,236` `.usm` (`+1`) | 全 `.usm` の CRID ヘッダ検査および最大動画（`506.70 MiB` / `531.3 MB`）の EOF 全走査で `@SBT` 字幕トラック **0 件**。全動画字幕は `DesignData` `B1` の `VideoCaptionConfig` (`328` 件) に格納。 | **対象外** |
| **`Audio`** (`.pck`) | `133` ファイル (`6.70 GiB`, `131` `.pck`) | rev `17211182`: `840` `.pck` + `PckPatchConfig.json` (`531 B`) | 全 AKPK パックは純粋な音声／効果音のみ。ボイス文字起こしは `DesignData` の `VoiceAtlas`・`TalkSentenceConfig` に格納。 | **対象外** |
| **`StreamingAssets` 直下設定 / `NativeData` / `NativeConfig` / `IFix`** | `10` ファイル (`0.05 MiB` = 直下設定 `4` + `NativeData` `5` + `NativeConfig` `1`) | rev `17148223`: `IFix` `27.2 KiB`（`27,857 B`; パッチ本体 `27,725 B` = `27.1 KiB`）；`NativeData` 差分 0 | `BinaryVersion.bytes` / `ClientConfig.bytes` は Dispatch 起動に使用。他は GPU `.ini`・Vulkan JSON・C# 挙動パッチ 5 メソッドのみ。ゲームテキスト 0 件。 | **起動設定のみ使用** |
| **`MiHoYoSDKRes` / `data.unity3d`** | `15` ファイル (`65.95 MiB`) | — | HoYoverse アカウント／課金／規約／国コード等の**非ゲーム共通 SDK UI**（`15` 言語 × `745` キー + 国名 `274` キー）のみ。崩壊：スターレイル固有テキスト 0 件（§6 判断 6 参照）。 | **対象外（既定除外）** |
| **その他実行バイナリ / `Plugins` / `Resources` / `il2cpp_data/{Resources,etc}`** | `129` ファイル (`444.29 MiB`; 上記 3 ファイルと計 `132` ファイル = `1,140,969,880 B` = `1.06 GiB`) | — | `StarRail.exe`, `UnityPlayer.dll`, `HoYoKProtect.sys`, `mhypbase.dll`, CEF, .NET BCL 等。ゲームテキスト 0 件。ただし `UnityPlayer.dll` のみ `hsr-asb` が生バイト静的走査（ロード・実行なし）で `Mr0k` 復号鍵を動的導出するために使用する。 | **`UnityPlayer.dll` のみ静的鍵導出に使用（テキスト 0）** |

> **アーキテクチャ上の重要帰結**: ユーザー向けゲーム本文テキストの 100.00% は **`DesignData`（無圧縮・無暗号）** に格納されており、スキーマ導出には `--game-dir` の `GameAssembly.dll` + `global-metadata.dat` + `startup-metadata.dat` を、さらに `PlayTimeline` カットシーンの厳密な任務帰属と `m_Start` 発話順復元のために **`crates/hsr-asb` がローカル `Asb` から `.playable` を含む `58 / 9,893` `.block` ファイル（`139.97 MiB` = `0.232%`）のみ** を Pure Safe Rust（`oozextract 0.5` + `lz4_flex` + `UnityPlayer.dll` 静的バイトからの動的 `Mr0k` 鍵導出、Windows 専用 DLL ゼロ）で部分シーク読み取りする。`DBDC`・Lua バイトコード・CRID `.usm`・AKPK `.pck`・`IFix`・`oo2core` ネイティブ DLL は一切不要である。

---

## 4. 出力構成・カテゴリ体系の概要

出力は `output/<lang>/` 配下に全 **16 トップレベルカテゴリ** として配置し、すべてのドキュメントは `<path>.txt` と `<path>.txt.metadata.json` のペアで構成する。パス名は言語間で完全に一致する決定論的 ID／ASCII スラッグを採用し、多言語比較・インデックス更新を容易にする。

| # | トップレベルディレクトリ | 粒度・主な収録内容 |
|---:|---|---|
| 1 | `stories/` | 開拓／開拓続聞／同行／冒険／日常クエスト単位（`{main,branch,companion,daily,gap,other}/{main_mission_id}.txt`；`other/` は将来未知の `MainMissionType` 用予約）。冒頭に **`## Chapter Overview` / `## Story Summary`**（`MissionChapterConfig.ChapterDesc`・`ChronicleConclusion`・`EndmostChronicle`）および `PerformanceID` 単位のセクションあらすじ（`PerformanceSkipOverride` `4,191`・`PerformanceReplayOverride` `321` 等、未結合分と `PerformanceRecallData`/`MainStoryActView`/`StroyLineUIData` は `stories/misc_recaps.txt`）を統合し、`hsr-asb` の `.playable` 厳密抽出（`94.11%` = `234,138/248,808`、`431/444` 無アンカーグラフ復元）＋未帰属会話ブロック（`unattached_dialogues/block_{sid_prefix}.txt`）で全 `248,808` 台詞を 100% 網羅 |
| 2 | `conversations/` | マップフロア単位のストーリー外 NPC・オブジェクト会話／街頭会話／吹き出し／クロックトリック（`world/{plane_id}_{floor_id}.txt`）＋NPC 名鑑（`npc_directory.txt`） |
| 3 | `cutscenes/` | 動画・戦闘チュートリアル字幕（`videos/{video_id}.txt`, `328` 件）＋エンドロール／スタッフロール（`rolling_subtitles/{name}.txt`, `8` 件） |
| 4 | `books/` | 書籍シリーズ単位で全巻を統合（`series/{book_series_id}.txt`, `849` シリーズ）＋タロットブック（`tarot/{section}.txt`） |
| 5 | `messages/` | 連絡先（キャラクター／グループ）単位で全スマホメッセージ履歴・選択肢を統合（`{contact_id}.txt`, `316` 連絡先）＋イベントチャット |
| 6 | `characters/` | プレイアブルキャラ単位（`{avatar_id}.txt`, `99` 名 = 本編 `95` + Fate コラボ `*LD` `4`）：プロフィール・全スキル・強化スキル・記憶の精霊・軌跡・星魂・強化星魂・キャラストーリー（`StoryAtlas` + `StoryAtlasTextmap` 見出し）・全ボイス文字起こしを 1 ファイルに統合 |
| 7 | `light_cones/` | 光円錐単位（`{equipment_id}.txt`, `172` 件）：名称・ストーリー・重畳ランク S1〜S5 展開済みスキル効果 |
| 8 | `relics/` | 遺物／オーナメントセット単位（`{set_id}.txt`, `64` セット）：2/4 セット効果＋全部位の名前・背景ストーリーを統合 |
| 9 | `simulated_universe/` | 模擬宇宙・階差宇宙・黄金と機械・宇宙の蝗害・不可知域：イベント会話分岐（`occurrences/{id}.txt`）＋祝福・奇物・セプター・方程式・加重奇物などの機能別統合ファイル（全 `107` `Rogue*` テーブル） |
| 10 | `currency_wars/` | マネーウォーズ（`GridFight*` 全 `85` テーブル）の役割・スキル・オーグメント・装備・ステージ等を 5 ファイルに集約 |
| 11 | `fate_collab/` | Fate/stay night コラボ聖杯戦争（`Fate*` 全 `30` テーブル）のマスター会話・宝具・令呪・特性等を 4 ファイルに集約 |
| 12 | `enemies/` | 敵図鑑・固有ボス・敵スキル・戦闘ステータス／バフ・エンドコンテンツ（忘却の庭／虚構叙事／末日の幻影 等、全 `62` テーブル） |
| 13 | `items/` | 消耗品・素材・クエストアイテム・貴重品・レコード（音楽）・プロフィール装飾・合成／入手経路（全 `15` テーブル） |
| 14 | `world/` | 世界（星系）単位（`{world_id}.txt`, `9` 世界）＋共通ランドマーク（`common_landmarks.txt`）＋アーカイブ用語辞典（`data_bank_terms.txt`, `NounAtlas` `103`）＋オンパロス・タイタン図鑑（`amphoreus_titans.txt`, `TitanAtlas` `18` + `TitanAtlasGroup` `4`）：マップエリア・フロア名・`NavMapTab` 地域解説（`81` 件）・`MappingInfo` 界域アンカー／施設説明（`TeleportConfig` `491/491` 等の FK 結合＋`WorldLevel` 重複排除）・`MapSpaceTypeConfig`/`SubNavMapName`/`MapProgressConfig`/`MapShortCutConfig`・ギミック・秘技（`*LD` 含む） |
| 15 | `events/` | 期間限定イベント・常設ミニゲーム（`523` テーブル＋`B1` `ClockPark`/`TrainParty`/`Hipplen` をイベント単位 1 ファイルに集約；将来の未知イベントは `extra_{slug}.txt` へ自動収容） |
| 16 | `system_and_ui/` | アチーブメント（シリーズ別 9 ファイル + `team_towers.txt` の計 10 ファイル）・チュートリアル・ロード画面 Tips・システムメール・デイリー/クエスト・UI メニュー/エラー・ショップ/跳躍/依頼・`TextJoin` 選択肢、将来の未知非イベントテーブル用 `extra_tables/{table}.txt`、および**残余 `TextMap` キャッチオール**（`residual_textmap_NN.txt`、2,000 キー/ファイル） |

*各カテゴリの正確な予想ファイル数（v4.7 で EN/JP `5,212`・CN `5,213` ドキュメント）・FK 結合仕様・100.00% カバレッジ表は [02-output-format-and-taxonomy.md](./02-output-format-and-taxonomy.md)、実データ出力例は [03-extracted-examples.md](./03-extracted-examples.md) を参照。*

---

## 5. CLI インターフェース・キャッシュ・プラットフォーム・互換性設計

エントリポイントとなるバイナリは `hsrdb`（`crates/hsr-cli`）とし、単一コマンドでダウンロード・スキーマ導出・検証付き抽出まで一貫実行できる。

### 5.1 サブコマンド構成

```text
hsrdb extract [OPTIONS]     # 既定の主処理: CDN 同期 + スキーマ導出(必要時) + 全テキスト抽出 + 100% 検証
hsrdb fetch   [OPTIONS]     # Dispatch/Gateway 解決 + DesignData のキャッシュ取得のみ実行
hsrdb info    [OPTIONS]     # ローカル BinaryVersion / ClientConfig および output/cache/ 状態を表示
```

### 5.2 主要 CLI オプション（`hsrdb extract`）

| オプション | 既定値 | 説明 |
|---|---|---|
| `--game-dir <PATH>` | `vendor/StarRail_4.7` | ローカルのゲームデータディレクトリ（読み取り専用；v4.8+ でも同構成ならそのまま指定可） |
| `--output-dir <PATH>` | `output` | 抽出結果の出力先ルート（`output/<lang>/...` を生成） |
| `--cache-dir <PATH>` | `output/cache` | CDN `DesignData`（`designdata/<rev>/`）、動的導出済みスキーマ／パス索引（`schema/<fingerprint>/`）、および `.playable` タイムライン索引（`asb/<fingerprint>/playables.zst`）のキャッシュ先。不在・空でも自動再生成される |
| `--lang <LIST>` | `en,jp,cn` | 抽出対象言語のカンマ区切りリスト。`all` または 13 言語コード（`cn,cht,en,kr,jp,fr,de,es,pt,ru,th,vi,id`） |
| `--offline` | `false` | HTTP 通信を行わず、`--cache-dir` 内の既存 `DesignData` のみを使用して抽出する |
| `--rebuild-cache` | `false` | `output/cache/schema/` および `output/cache/asb/` の既存キャッシュを無視し、`--game-dir` から IL2CPP／スキーマ／パス索引／`.playable` 索引を再導出する |
| `--no-cache` | `false` | `output/cache/schema/` および `output/cache/asb/` の既存キャッシュを参照・書き込みせず、メモリ上のみで毎回完全自己導出・抽出を実行する（キャッシュ不要動作・クリーン再現性の明示モード） |
| `--region <NAME>` | `prod_official_asia` | `query_gateway` 問い合わせ先リージョン（`prod_official_{asia,eur,usa,cht}`；全リージョン同一 CDN URL、失敗時は自動フェイルオーバー） |
| `--nickname <TEXT>` | *(未指定: `{NICKNAME}` 保持)* | `{NICKNAME}` の置換文字列を任意指定で上書き（既定では置換せずリテラル `{NICKNAME}` をそのまま保持） |
| `--keep-ruby` | `false` | `{RUBY_B#top}base{RUBY_E#}` のルビを残すかどうか（既定 `false`: ルビを除去して本文 `base` のみ出力；`true` 指定時は `cn,cht,jp` で `base（top）`、その他で `base (top)` を出力） |
| `--gender <MODE>` | `both` | `{F#...}{M#...}` 性別分岐の展開方式（`both` / `female` / `male`） |
| `--no-asb` | `false` | `hsr-asb` によるローカル `Asb`（`.playable`）直接抽出を無効化し、`DesignData` 単体のアンカー／経験的プレフィックス＋フォールバックへ切り替える |
| `--categories <LIST>` | `all` | デバッグ・部分再生成用のカテゴリフィルタ（例: `stories,characters`；部分抽出時は全体残余カバレッジ検証をスキップ） |
| `--clean` | `false` | 抽出前に対象 `output/<lang>/` をクリーンアップしてから出力する（`output/cache/` は削除しない） |
| `--strict-coverage <BOOL>` / `--no-strict-coverage` | `true` | 全カテゴリ抽出時、対象言語の `TextMap` キー到達率が `100.00%` 未満の場合に非ゼロ終了する |
| `--jobs <N>` | CPU コア数 | 並列ダウンロードおよび並列デコード／出力のスレッド数 |

### 5.3 信頼性・キャッシュ管理・終了コード

- **読み取り専用保証**: `--game-dir` へは一切書き込まない。全生成物（抽出テキスト＋中間キャッシュ）は `--output-dir` / `--cache-dir`（既定 `output/` 配下）に完全に閉じ込める。
- **原子的書き込み（Atomic Write）**: CDN ダウンロードファイルおよび `output/cache/schema/` ファイルは `.part` 一時ファイルへ書き出して MD5／整合性検証後にリネームする。
- **キャッシュキーの自動無効化**: `output/cache/schema/<fingerprint>/` は `(format_version, GameAssembly.dll PE ヘッダ／タイムスタンプ, global-metadata.dat, startup-metadata.dat, DesignV MD5)` の SHA-256 フィンガープリントで分離されるため、ゲームバージョン更新やホットフィックス適用時に古いキャッシュを誤用しない。
- **決定論的出力**: 全ドキュメントパス・セクション順序・JSON キー順序・残余バケット順序を ID または `u64 hash64` 昇順で固定し、同一入力から常にバイト単位で同一の出力を生成する。
- **終了コード**: `0` = 成功、`1` = 一般エラー（I/O・引数）、`2` = Dispatch/CDN 通信または MD5 検証エラー、`3` = IL2CPP／スキーマ導出またはバイナリデコードエラー、`4` = カバレッジ検証失敗（`--strict-coverage` 時）。

### 5.4 OS・プラットフォーム非依存性（Windows / Linux / macOS）

`hsrdb` バイナリ自体は **Windows / Linux / macOS** いずれの OS 上でも同一のコード・同一の結果で動作するよう設計する：

- **100% Pure Safe Rust（`#![forbid(unsafe_code)]`）**: OS 固有 API（`winapi` / `windows-sys` / `libc`）・`memmap2`・Windows 専用ネイティブ DLL（`oo2core_*.dll` 等）・外部コマンド（Python / `objdump` / Capstone C ライブラリ）を一切使用しない。`.playable` 展開も純粋 Safe Rust の `oozextract 0.5` + `lz4_flex` で完結させる。
- **PE バイナリの静的バイト解析**: `GameAssembly.dll` および `UnityPlayer.dll` を OS にロード・実行せず、純粋 Rust の PE パーサ＋`std::fs::File::seek` で必要セクション／生バイトのみを読み取り、純粋 Rust の `iced-x86` および静的バイトパターン走査で解析するため、Linux / macOS（x86_64・ARM64 を含む）でも Windows とビット単位で完全に同一のスキーマ・`Mr0k` 鍵・出力を導出できる。
- **ネットワーク・パス・改行の正規化**: HTTP クライアントは `reqwest` + `rustls-tls`（OpenSSL／OS 証明書ストア非依存）、ファイル I/O は `std::path::PathBuf`、論理ゲームパス・メタデータ内 `source_files`/`document_id` はすべて `/` 区切り、出力 `.txt` / `.json` は UTF-8（BOM なし）・LF (`\n`) に統一する。

### 5.5 バージョン前方互換性設計（`v4.7` → `v4.8+`）

本設計は `vendor/StarRail_4.7` だけでなく、将来のバージョン（`v4.8`, `v4.9`, ...）のクライアントデータに対しても高い互換性を保つ。

| 将来ビルドでの変更内容 | `hsrdb` の挙動 | 必要な修正 |
|---|---|---|
| **マイナーパッチ更新（`v4.7` → `v4.8+`）**<br>・新キャラ／新アイテム／新光円錐／新遺物／新書籍／新スマホメッセージ／新敵／新アチーブメント／新チュートリアル<br>・新開拓／開拓続聞／同行／冒険／日常クエスト・新マップ NPC 会話<br>・`GameAssembly.dll` の RVA 変動・難読化シンボル名総入れ替え・`global-metadata.dat` LCG 定数ローテーション・`UnityPlayer.dll` `Mr0k` 鍵ローテーション・CDN リビジョン更新 | **完全自動追従**。`BinaryVersion`/`ClientConfig` から新バージョンの CDN を自動解決し、`hsr-il2cpp` + `hsr-schema` + `hsr-designdata` がハードコード RVA／難読化名ゼロで新スキーマ・新ポリモーフィックディスパッチャ・新パス索引を動的導出し、`hsr-asb` も `UnityPlayer.dll` 生バイト走査＋Oodle マジック自己検証で `Mr0k` 鍵を自動再導出する。万一 `.playable` の stripped TypeTree フィールド構成が変化しても厳密 EOF 検査でドリフトを検知し、IL2CPP レイアウト補完または `DesignData` フォールバックへグレースフルに退避する。 | **コード変更 0 行** |
| **新イベント・新常設コンテンツの追加**（既存の 44 イベントスラッグ・16 コアドメインに未登録の新規 `ExcelOutput` テーブル） | **ゼロ漏れ自動収容**。未知のテキスト参照 `ExcelOutput` テーブルはスキーマ駆動の汎用エクストラクタが自動的に検出し、イベント系は `events/extra_{slug}.txt`、その他は `system_and_ui/extra_tables/{table}.txt` へ出力する（[02](./02-output-format-and-taxonomy.md) 参照）。さらに `residual_textmap_NN.txt` が 100.00% 網羅の最終安全網として機能する。 | **0 行**（専用カテゴリへの昇格も宣言的マッピング数行のみ） |
| **大規模エンジン刷新（例: v5.0 / v6.0 級）**<br>・Dispatch/CDN プロトコル自体の刷新<br>・IL2CPP メタデータ難読化テンプレート自体の構造変更（パック構造体ストライド変更・新文字列暗号方式等）<br>・`FCOEMCEDLNL` に代わる新バイナリシリアライザ導入 | **安全に即座にフェイルファスト**。起動時自己検証（`images[0] == "mscorlib.dll"`, `TextmapRow` 検出, EOF 検証）が不一致を検出し、どの構造マッチャ／フォーマット層が変化したかを明示した診断エラー（終了コード `2` または `3`）で停止する。サイレント破損や不完全出力は起こさない。 | 該当クレート（`hsr-il2cpp` / `hsr-dispatch` / `hsr-designdata`）の構造マッチャ更新 |

---

## 6. 確定済み設計判断・トレードオフ一覧

ユーザー承認を経た最終設計判断を以下に確定記録する。すべてのクレート実装・ドキュメント（`01`〜`04`）はこの決定に準拠する。

### 判断 1: `{NICKNAME}`（主人公名）の展開方針 — 【確定: リテラル `{NICKNAME}` 保持】
- **実測**: EN `7,383` 件・JP `5,668` 件・CN `7,513` 件のテキストに出現。
- **確定方針**: **既定では置換を行わず、リテラル `{NICKNAME}` をそのまま保持する**（`ナナシビト` / `A Nameless` / `无名客` への自動置換は行わない）。ユーザーが任意の名称へ置換したい場合のみ、CLI オプション `--nickname <TEXT>` で上書き可能とする。

### 判断 2: `{F#...}{M#...}`（男女開拓者の性別分岐）の展開方針 — 【確定: `--gender both`】
- **実測**: EN `2,547` 件、CN `2,482` 件に対し、**JP では `34,067` 件**（一人称・語尾・呼称の差分が膨大）。
- **確定方針**: 既定値 `--gender both` とし、前後で同一なら 1 回のみ、異なれば `女性案/男性案`（例: `彼女/彼`、`あたし/俺`）として**両方の言い回しを全文検索にヒットする形**で保持する。単一パターンが必要な用途には `--gender female` / `--gender male` を提供する。

### 判断 3: `{RUBY_B#読み}本文{RUBY_E#}`（ルビ・当て字）の展開方針 — 【確定: 既定ルビ除去 + `--keep-ruby`】
- **実測**: **JP で `18,157` 件**（EN `2,185` 件、CN `2,205` 件）。固有名詞の当て字（例: `{RUBY_B#ちょうげん}調弦{RUBY_E#}の{RUBY_B#ま}間{RUBY_E#}`、`{RUBY_B#とおさかりん}遠坂凛{RUBY_E#}`）に多用される。
- **確定方針**: **既定ではルビを除去し、本文 `base` のみを出力する**（例: `調弦の間`、`遠坂凛`）。読み仮名や当て字の注釈も併記したい用途向けに CLI フラグ **`--keep-ruby`（既定 `false`）** を設け、`true` 指定時のみ `base（top）`（`cn,cht,jp`）／`base (top)`（その他言語）へ展開する。

### 判断 4: スキル・光円錐のレベル変動パラメータ（`#N[fmt]%`）の展開方針 — 【確定】
- **実測**: `20,217` 行に出現。光円錐は重畳 S1〜S5（5 段階）、キャラ通常攻撃は標準上限 Lv.6（星魂 Lv.7、テーブル最大行 Lv.10）、戦闘スキル／必殺技／天賦は標準上限 Lv.10（星魂 Lv.12、バフ込みテーブル最大行 Lv.15）の `FixPoint` 配列を持つ。
- **確定方針**:
  - **光円錐（S1〜S5）**: 全 5 段階をスラッシュ連結でインライン表記する（例: **`30%/38%/45%/53%/60%`**）。
  - **キャラスキル**: **`"50% (Lv.1) -> 100% (Lv.10)"`** 形式の単一段落範囲併記とする（通常攻撃は標準上限 **`Lv.6`**、戦闘スキル／必殺技／天賦は標準上限 **`Lv.10`**）。全レベルで数値が変化しない定数パラメータ（例: `3` ターン）は単一値のまま出力する。

### 判断 5: `PlayTimeline` 駆動カットシーン（`39.50%` = `98,286` 台詞）の扱い — 【確定: Option A `crates/hsr-asb` 実装】
- **背景（重要発見）**: 全 `248,808` 行の `TalkSentenceConfigRow` のうち、`60.50%`（`150,522` 行）は `B1`/`B6` タスクグラフ・Excel から直接参照される一方、残り `39.50%`（`98,286` 行、主にピノコニー 2.x・オンパロス 3.x・4.x の演出シーン）は `B6` `LevelGraphConfig` 内の `PlayTimeline("*.playable")` 等（`6,081` `B6` グラフ + `2` `B1` グラフ、`23,725` ユニーク `.playable` パス）が Unity `Asb` 内の `.playable` クリップを呼び出して再生する。
- **確定方針（Option A: `crates/hsr-asb` 実装確定・既定有効）**:
  - ワークスペースに第 8 クレート **`crates/hsr-asb`**（`#![forbid(unsafe_code)]`、`oozextract 0.5` + `lz4_flex`、Windows 専用 DLL ゼロ、Windows / Linux / macOS 完全非依存）を追加し、ローカル `Asb` から `.playable` のみを直接解析する。
  - `AsbV`（`SRAM` + Jenkins `lookup2` BDZ MPHF、実測 **`23,517/23,517` = `100.0000%`**）と `BlockV`（`SRBM`）による O(1) ルックアップで、全 `9,893` `.block` ファイルのうち **わずか `58` ファイル・`139.97 MiB`（`59.01 GiB` の `0.232%`）のみ** を部分シーク読取する。`Mr0k` 暗号化ブロック（`2,784` バンドル = `11.84%`）の復号鍵は `UnityPlayer.dll` の静的バイト走査＋Oodle マジック自己検証で実行時に動的導出する（ハードコード鍵・RVA ゼロ）。
  - 全 `23,516` バンドルでローカル `ClassID=115` `MonoScript` が完結（`ext_script_refs = 0`）しており、実測 **`23,516/23,516` をコールド `0.90 秒`**（`0` エラー）で厳密 EOF パースし、**`output/cache/asb/{fingerprint}/playables.zst`** へキャッシュする（ウォーム **`< 20 ms`**、全 13 言語共通）。
  - 9 種の対話／テキストクリップを抽出し、`TalkSentenceConfig` の厳密任務帰属率を **`60.50%` → `94.11%`（`234,138 / 248,808`）** へ引き上げ、従来の無アンカー `PlayTimeline` グラフ **`431 / 444`（`97.07%`、`93/97` 任務、`6,840` ユニーク SID / `6,596` 新規回収）** を厳密な `m_Start` タイムスタンプ順で復元する（残り `10` 件は台詞なし演出、`3` 件は未出荷 `.playable`）。加えて `LiveStreamSwitchClip` の固有 `21` `TextID` と `54` 件の `Style.SpeakerID` 上書きも回収する。
  - **`--no-asb` フォールバック & v4.8+ 耐性**: `--no-asb` 指定時またはローカル `Asb/` 不在時は `DesignData` 単体のアンカー／経験的プレフィックス＋`unattached_dialogues/block_{sid_prefix}.txt` へ自動フォールバックし、将来バージョン（v4.8+）での stripped TypeTree フィールド変更に対しても厳密 EOF ドリフト検知によるグレースフル劣化を備える。

### 判断 6: 非ゲーム・プラットフォーム認証 SDK UI（`MiHoYoSDKRes` / `data.unity3d`）の扱い — 【確定: 除外】
- **実測**: HoYoverse アカウントログイン・年齢認証・課金エラー・ISO 国名リスト（`15` 言語 × `745` + `274` キー）。スターレイル固有のゲームテキストは 0 件。
- **確定方針**: ゲーム内テキストではないため**抽出対象外（除外）**とする。

### 判断 7: バイナリスキーマ＆パス索引・`.playable` 索引の実行時自己完結導出と `output/cache/` キャッシュ — 【確定】
- **背景**: `DesignData` の `FCOEMCEDLNL` バイナリは IL2CPP フィールドオフセット順ではなく、コンパイラ生成 `FromBinary` メソッドのビットマスク順で直列化されるため、メタデータ＋バイトコード解析によるスキーマ取得が必須となる。
- **確定方針（完全自己完結＋キャッシュ）**:
  - 事前生成した v4.7 固定スキーマファイル・鍵・パス表を一切リポジトリに埋め込まない。
  - **コールド起動（`output/cache/` 不在時）**: `hsr-il2cpp` + `hsr-schema` が純粋 Safe Rust（`#![forbid(unsafe_code)]` + `iced-x86`）のみで `--game-dir`（`GameAssembly.dll` + `global-metadata.dat` + `startup-metadata.dat`）から全 `10,805` 型・`309` ディスパッチャ・`2,192` Excel 定義を導出し、`hsr-designdata::derive_path_table` がこれらと CDN `DesignData` を連携させて全 `113,876` パス索引を動的に導出する（必要セクション読込のみで **`~0.2–0.5 秒`**、ピーク RAM `< 450 MiB`）。さらに `hsr-asb` が `.playable` 索引を **`0.90 秒`** で導出する。
  - **ウォーム起動（`output/cache/` ヒット時）**: 導出済み `schema.hsrs.zst`（`424.8 KiB`）+ `paths.hsrp.zst`（`183.8 KiB`）= **`608.6 KiB`**（Zstd L19）を `output/cache/schema/<fingerprint>/` から **`< 50 ms`**、`playables.zst` を `output/cache/asb/<fingerprint>/` から **`< 20 ms`** で即ロードし、`hsr-il2cpp` / `iced-x86` / `.block` シークを完全スキップする。キャッシュ削除時や将来の `v4.8+` 差し替え時は完全自動で再導出される。

### 判断 8: 残余 `TextMap` キャッチオール（`system_and_ui/residual_textmap_NN.txt`） — 【確定】
- **実測**: 全 `ExcelOutput`（`94.34%`）＋全 `B1`/`B6` 構造化抽出（EN\|JP\|CN 和集合 `472,160 / 495,528` = `95.28%`、EN/JP `471,749 / 492,775` = `95.73%`；さらに `hsr-asb` が `LiveStreamSwitchClip` の `21` `TextID` を `stories/` へ直接回収）を経ても、C# UI コードや Unity プレハブから直接参照される画面ラベル・設定項目・エラーメッセージ等および未解決 `B1` 由来の `93` キーが残る（ベースライン EN/JP `21,026` キー [`4.27%`]、CN `23,367` キー [`4.72%`]）。
- **確定方針**: 抽出完了時に未到達の `TextMap` キーを `u64 hash64` 昇順で `2,000` キー／ファイルに分割し、`system_and_ui/residual_textmap_00.txt`〜（EN/JP `11` シャード `00..10`、CN `12` シャード `00..11`）として必ず出力する。これにより「一つの例外もありません」というゼロ漏れ要件を **100.00% 厳密に保証**する。
