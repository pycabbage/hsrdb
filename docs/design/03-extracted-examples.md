# 03. 抽出テキスト・メタデータ実例集（ライブデータ実測出力）

本ドキュメントは、Honkai: Star Rail v4.7（Global/Cognosphere、`DesignData` リビジョン `17377843`）の実バイナリデータから、[02-output-format-and-taxonomy.md](./02-output-format-and-taxonomy.md) で定義したディレクトリ体系・`.txt` マークアップ変換規則・`.txt.metadata.json` スキーマに従って**実際に抽出・描画した出力例**を全主要カテゴリにわたって示すものである。

> **実データ保証**: 本ドキュメントに掲載するすべての `.txt` および `.txt.metadata.json` は、手書きのモックアップではなく、ライブ CDN `DesignData`（`B1`/`B2`/`B3`/`B4`/`B6` + `Textmap_{jp,en,cn}.bytes`）をデコード・結合して生成した実出力のそのままの転載である（長大なファイルは `…（中略）…` の明示のうえで抜粋）。

---

## 収録サンプル一覧

| セクション | カテゴリ / 出力パス例 | 確認できる仕様・マークアップ変換・結合ポイント |
|---|---|---|
| §1.1 | `stories/main/1000201.txt` | **Task-Graph 型開拓クエスト**（`## Chapter Overview` / `## Story Summary`・連続同一目標の集約、`B1` `Act*` 対話＋分岐選択肢、`{F#私}{M#俺}` → `私/俺`、`{RUBY_B#...}` は既定でルビ除去し本文のみ保持） |
| §1.2 | `stories/main/1030101.txt` | **`PlayTimeline` カットシーン開拓クエスト**（ピノコニー開幕、`hsr-asb` `.playable` `m_Start` 順抽出＋`B6` 選択肢インターリーブ、JP/EN/CN 3言語対照） |
| §1.3 | `stories/` 設計方針（Option A 確定） | **二重対話アーキテクチャ（Task-Graph `60.50%` + `hsr-asb` `.playable` 厳密抽出 → `94.11%`）**、オンパロス `1040101`・無アンカー `431/444` 実測検証、`--no-asb` フォールバック比較 |
| §2 | `conversations/world/10101_10101007.txt` 他 | **ストーリー外会話**（`NPCDialogue` 分岐選択肢、`CrowdBubble`、`MunicipalChatConfig`、`HeartDialTalk` をフロア単位で統合） |
| §3 | `books/series/61.txt` | **書籍シリーズ**（全3巻を1ファイルへ順序通り連結・省略なし全文、`BookSeriesWorld` 結合） |
| §4 | `characters/1407.txt`, `1006.txt`, `1014.txt` | **プレイアブルキャラクター統合ファイル**（Lv.1〜Lv.max `FixPoint`、記憶の精霊 `ServantID % 10000`、軌跡・星魂 str-key、強化キット、`*LD` コラボ、ストーリー・ボイス） |
| §5 | `light_cones/23040.txt`, `relics/117.txt` | **光円錐**（重畳 S1〜S5 `FixPoint` スラッシュ併記・JP/EN/CN 3言語対照）＋**遺物セット**（2pc/4pc str-key＋4部位ストーリー統合） |
| §6 | `simulated_universe/occurrences/event_2.txt` 他 | **模擬宇宙・階差宇宙**（`Act*` + `Opt*` → `RogueDialogueOptionDisplay` 3段結合の分岐選択肢、方程式ストーリー、祝福・奇物） |
| §7 | `messages/1013.txt` | **スマホメッセージ**（`MessageGroup` → `Section` → `Item` スレッド再構成、`Sender` Enum `1/2/3/4`、選択肢、JP/EN/CN 3言語対照） |
| §8 | `cutscenes/`, `items/`, `enemies/`, `system_and_ui/` | **映像字幕**・**エンドロール**・**アチーブメント**・**チュートリアル**（`{LAYOUT_*}`）・**消耗品**・**敵図鑑**・**残余 `TextMap` キャッチオール** |

---

## 1. メインストーリー / 開拓クエスト（`stories/`）

### 1.1 Task-Graph 型ミッション（初期〜仙舟）: `stories/main/1000201`

`MainMission` (`1000201`, `Type=1` = Main) に `MissionChapterConfig` (`100001`)・`SubMission` (`SubMissionID // 100 == 1000201`)・`B1` `Config/Level/Mission/1000201/Act/*.bytes`（12ファイル）および `TalkSentenceConfig` を結合した実例である。

- 連続する同一の `(TargetText, DescrptionText)` を持つ `SubMission` ステップ（例: `100020103..100020105`）は ID レンジで集約し、全文検索時の重複ノイズを抑止している。
- 選択肢テキスト内の性別分岐 `{F#私}{M#俺}` は `私/俺` に変換され、本文中のルビ `{RUBY_B#こうえんすい}光円錐{RUBY_E#}` は**既定でルビ除去され本文 `光円錐` のみ**が保持されている（読み仮名を残したい場合は CLI `--keep-ruby` で `光円錐（こうえんすい）` を出力可能）。なお、`MissionChapterConfig.ChapterDesc`・`ChronicleConclusion.MissionConclusion`・`EndmostChronicle` を持つ任務では冒頭に `## Chapter Overview` / `## Story Summary` を、`PerformanceSkipOverride` / `PerformanceReplayOverride` を持つ任務では各 `PerformanceID` セクション要約を本文に統合する。

#### `output/jp/stories/main/1000201.txt`（抜粋）
```text
# 中心で止まる渦
ID: 1000201 | Type: main | Chapter: 今日は昨日の明日 (100001)

## Objectives
- [100020103..100020105] ここを離れて、外の状況を確認する — 見知らぬ天井から目を離し、周囲の様々な「奇物」に目を向けた、頭の中ではある女性の声が残響している。しかし、現状が彼女のことをはっきりと思い出すことを許してくれなかった。
「選択の機会がある時に、自分が後悔するようなことはしちゃだめよ」
なので、この「三月なのか」と先ほどここを離れた「丹恒」の言うことを聞くことにした。少なくとも、悪者には見えない。
さあ、仲間もできたことだし、そろそろここを離れよう。
- [100020106..100020107] 三月なのかの話を聞いて、自分を守る — 三月なのかが言ったことを心の中で繰り返す。「反物質レギオンが宇宙ステーションで逃げ回っている…」どうやら、この先の道は決して安全ではないようだ。
傍にいる三月なのかに目をやると、彼女は自信満々で頷いた。
手にしたバットを改めて見てみると、同じように自信に満ちた輝きを放っている。
同じように自信を持ってみよう。
…（中略：計9件の集約済み目標）…

## Scene: Act100020101
[男の声]: この者の座標は、宇宙ステーションから発信されたものじゃない…
[女の声]: こんな時に、まだそんなこと気にしてるの？ウチらの目の前にいるのは生きた人間、これだけは間違いないでしょ？
[男の声]: …心拍、脈拍ともに弱いな。三月、人工呼吸の準備を。
[女の声]: えっ！？ウチが？ウチは…経験不足だから！丹恒がやってよ！

## Scene: Act100020107
[三月なのか]: 後で真ん中のエレベーターから下に降りて、主制御部分を目指そう。道は知ってる？
[三月なのか]: あれ、そういえばアンタ、宇宙ステーションの制服を着てないけど、本当にここの人なの？
> 選択肢 1: そうだ。
> 選択肢 2: 覚えてない。
> 選択肢 3: ……
[三月なのか]: …本当？なんか騙されてるような気がするけど。
[三月なのか]: …まあいいや、もう聞かないよ。
[三月なのか]: 行こう、ウチが無事に送ってあげるから。
[三月なのか]: …記憶喪失？やっぱり怪我してるみたいだね。

## Scene: Act100020113
[丹恒]: 行くぞ。
[アーラン]: 待て、最上層のエレベーターの入り口だけ起動させた、そこから行くぞ。
> 選択肢 1: なんでわざわざ？
> 選択肢 2: わかった。
[アーラン]: レギオンがエレベーターを使って主制御部分に侵入することは、絶対に避けなければならない。俺は課員の安全を最優先する必要がある。
…（中略）…
> 選択肢 1: 私/俺たちを信じればいい。
> 選択肢 2: あまり思い詰めないで。
> 選択肢 3: 肩を貸そうか？
[アーラン]: …ありがとう。
[三月なのか]: 気の使い方がおかしいでしょ！

## Scene: Act100020119
[三月なのか]: ねぇ、このキラキラしたのって…まさか「光円錐」？スターピースカンパニーにしかないやつだよね？
[丹恒]: いや、「光円錐」はガーデン・オブ・リコレクションの技術だ。記憶を身につけることができるため、かなりの力を持つ強化型の奇物だと言われている。カンパニーが大金を支払って利用権を購入したらしいが――ヘルタはどうやってこれを手に入れたのか。
[アーラン]: これら「光円錐」の入手先はどれも真っ当だ。だが、俺の口からはここまでしか言えない。とりあえず、身につけてみろ、戦いの役に立つ。
```

#### `output/en/stories/main/1000201.txt`（対応シーン抜粋）
```text
# Eye of the Storm
ID: 1000201 | Type: main | Chapter: Today Is Yesterday's Tomorrow (100001)

## Scene: Act100020107
[March 7th]: So we'll take that elevator on the central platform to go down to the master control zone. Do you know the way?
[March 7th]: Um, I notice that you're not wearing the space station staff uniform. Do you really work here?
> Choice 1: Yes.
> Choice 2: I don't remember.
> Choice 3: ...
[March 7th]: ...Really? Feels like you're tricking me...
[March 7th]: ...Never mind. I won't ask if you don't wanna talk about it.
[March 7th]: Let's go, I'll take you to the safe zone~
[March 7th]: ...Memory loss, huh. You must've been injured.
```

#### `output/jp/stories/main/1000201.txt.metadata.json`
```json
{
  "schema_version": 1,
  "game": "Honkai: Star Rail",
  "game_version": "4.7",
  "design_data_revision": 17377843,
  "language": "jp",
  "category": "stories",
  "subcategory": "main",
  "document_id": "stories/main/1000201",
  "title": "中心で止まる渦",
  "source_files": [
    "BakedConfig/Config/Level/Mission/1000201/Act/Act100020101.bytes",
    "BakedConfig/Config/Level/Mission/1000201/Act/Act100020102.bytes",
    "BakedConfig/Config/Level/Mission/1000201/Act/Act100020103.bytes",
    "BakedConfig/Config/Level/Mission/1000201/Act/Act100020107.bytes",
    "BakedConfig/Config/Level/Mission/1000201/Act/Act100020108.bytes",
    "BakedConfig/Config/Level/Mission/1000201/Act/Act100020109.bytes",
    "BakedConfig/Config/Level/Mission/1000201/Act/Act100020110.bytes",
    "BakedConfig/Config/Level/Mission/1000201/Act/Act100020111.bytes",
    "BakedConfig/Config/Level/Mission/1000201/Act/Act100020113.bytes",
    "BakedConfig/Config/Level/Mission/1000201/Act/Act100020116.bytes",
    "BakedConfig/Config/Level/Mission/1000201/Act/Act100020117.bytes",
    "BakedConfig/Config/Level/Mission/1000201/Act/Act100020119.bytes",
    "BakedConfig/ExcelOutput/MainMission.bytes",
    "BakedConfig/ExcelOutput/MissionChapterConfig.bytes",
    "BakedConfig/ExcelOutput/PerformanceA.bytes",
    "BakedConfig/ExcelOutput/PerformanceC.bytes",
    "BakedConfig/ExcelOutput/PerformanceD.bytes",
    "BakedConfig/ExcelOutput/SubMission.bytes",
    "BakedConfig/ExcelOutput/TalkSentenceConfig.bytes"
  ],
  "primary_ids": {
    "main_mission_id": 1000201,
    "chapter_id": 100001
  },
  "textmap_hash64_count": 111,
  "details": {
    "mission_type": "main",
    "chapter_id": 100001,
    "chapter_name": "今日は昨日の明日",
    "sub_mission_ids": [
      100020101, 100020102, 100020103, 100020104, 100020105,
      100020106, 100020107, 100020108, 100020109, 100020110,
      100020111, 100020112, 100020113, 100020114, 100020115,
      100020116, 100020117, 100020118, 100020119, 100020131,
      100020132, 100020133, 100020134
    ],
    "performance_ids": [
      100020101, 100020102, 100020103, 100020107, 100020108,
      100020109, 100020111, 100020113, 100020116, 100020119
    ],
    "dialogue_mode": "task_graph",
    "speakers": [
      "アーラン",
      "三月なのか",
      "丹恒",
      "女の声",
      "慌てるスタッフ",
      "男の声"
    ],
    "talk_sentence_count": 59,
    "choice_count": 13
  }
}
```

---

### 1.2 `PlayTimeline` アンカー型カットシーン（ピノコニー開幕）: `stories/main/1030101`

ピノコニー以降のストーリーでは、通常の台詞再生が `B6` の `PlayTimeline`（`.playable` タイムライン）へ移行しているが、`PlayOptionTalk` と `WaitCustomString("TalkSentence_103010010")` のアンカーにより、タイムライン前後の `TalkSentenceConfig` 範囲（`103010001..103010003` および `103010010..103010017`）を `DesignData` のみで正確に再構成できる。

JP では主人公の口調差 `{F#の}{M#んだ}` → `の/んだ`、`{F#ね}{M#な}` → `ね/な`、`{F#の}{M#のか}` → `の/のか` が男女両検索対応の形で展開されている点に注目されたい。

#### `output/jp/stories/main/1030101.txt`（`DS103010102` 抜粋）
```text
# この夜の果てへ
ID: 1030101 | Type: main | Chapter: 喧噪と騒動 (103001)

## Objectives
- [103010101] 列車の仲間からのメッセージを確認する — 新たな旅がまもなく始まる。列車の仲間からのメッセージを確認して、みんなの準備ができているか確かめよう。
- [103010102] 列車のラウンジに戻り、航路会議に参加する — 新たな旅がまもなく始まる。パムはグループチャットで、今回の航路会議では「3つのこと」を強調するつもりだと話した。車掌がせっかくもったいぶっていることなので、航路会議では厳粛な態度をとるであろう車掌の引き立て役ができるように、今のうちに心の準備をしておくといいかもしれない。
列車のラウンジでちょうどいい場所を探してみんなが集まるまで待とう。
…（中略）…

## Scene: DS103010102 (PlayTimeline Anchored)
[三月なのか]: 車掌さん、まだ来ないの？
[姫子]: パムでも油を売ることがあるのね。
[パム]: コホン、待たせたな。重要なことじゃから、準備に少し時間がかかってしまった。
> 選択肢 1: それで、どうしたの/んだ？
  [三月なのか]: うん、そんなに重要なことって何？
> 選択肢 2: 車掌からの重大発表なんて珍しいね/な。
  [三月なのか]: うん、そんなに重要なことって何？
> 選択肢 3: また航路を変えるの/のか？
  [三月なのか]: え？荷物まとめたばっかなのに！
[パム]: 乗客の諸君は知っとるじゃろうが、次の列車の目的地は「宴の星」ピノコニーじゃ。
[パム]: 皆が宇宙でも有名な星空ホテルをずっと楽しみにしておったことはオレも知っておる。じゃが、出発する前に改めて3つのことを注意しておきたい。
[パム]: 1つ目、ピノコニーが位置するアスデナは「憶質」が充満しとる星系で、歴史的に記憶域から漏れ出した「大ホール」の1つでもある。数千年の歳月が経っても、この先の憶質の濃度は平均値よりも高い状態を保っておる。
[パム]: 普通なら大した問題ではないのじゃが…人それぞれ体の状態は異なるからな。目眩、幻覚、記憶の混乱などの症状が現れた場合は、くれぐれも油断せぬように！
[パム]: 2つ目、ピノコニーは「調和」のファミリーの領地であり、ファミリーが他の派閥を公に招待するのは今回が初めてのことじゃ。列車も客として招かれとる以上、守るべきルールはしっかり守ること。これを忘れるでないぞ。
[三月なのか]: わかった、郷に入っては郷に従えってことだね！安心して、車掌さん。ナナシビトの顔に泥を塗るようなことはしないから。
[パム]: 最後、3つ目じゃが…これは注意というよりも、無理を承知でオレから皆に頼みたいことがある。
[パム]: できれば——休暇の合間に、数人の「ナナシビト」に関する情報を探ってきてもらいたい。
```

#### `output/en/stories/main/1030101.txt`（同一シーン抜粋）
```text
# Long Day's Journey Into Night
ID: 1030101 | Type: main | Chapter: The Sound and the Fury (103001)

## Scene: DS103010102 (PlayTimeline Anchored)
[March 7th]: Pom-Pom's not here yet?
[Himeko]: Pom-Pom knows how to keep people on the edge of their seats.
[Pom-Pom]: *ahem* Apologies for the delay, dear passengers. Something important came up, so I, the conductor, had to spend some time preparing!
> Choice 1: So... what came up?
  [March 7th]: Yeah! What was so important?
> Choice 2: It's rare for the conductor to make an announcement.
  [March 7th]: Yeah! What was so important?
> Choice 3: Are we switching routes again?
  [March 7th]: Huh? But I only just finished packing my bags!
[Pom-Pom]: I thought everyone knew! Our next destination is the Planet of Festivities, Penacony.
…（以下同様）…
```

#### `output/cn/stories/main/1030101.txt`（同一シーン抜粋）
```text
# 长日入夜行
ID: 1030101 | Type: main | Chapter: 喧哗与骚动 (103001)

## Scene: DS103010102 (PlayTimeline Anchored)
[三月七]: 列车长还没来吗？
[姬子]: 帕姆也有卖关子的时候啊。
[帕姆]: 咳咳，各位乘客久等了。因为是重要的事，所以列车长我花了点时间准备帕。
> 选项 1: 所以是什么事？
  [三月七]: 对啊对啊，什么事这么重要？
> 选项 2: 难得见列车长发话。
  [三月七]: 对啊对啊，什么事这么重要？
> 选项 3: 又要变更航线了吗？
  [三月七]: 啊？我才刚刚收拾好行李欸！
[帕姆]: 各位乘客应该都知道了帕？列车此行的目的地是「盛会之星」匹诺康尼。
```

#### `output/jp/stories/main/1030101.txt.metadata.json`（冒頭5 `SubMission` ＋ `DS103010102` 抜粋範囲のメタデータ）
```json
{
  "schema_version": 1,
  "game": "Honkai: Star Rail",
  "game_version": "4.7",
  "design_data_revision": 17377843,
  "language": "jp",
  "category": "stories",
  "subcategory": "main",
  "document_id": "stories/main/1030101",
  "title": "この夜の果てへ",
  "source_files": [
    "BakedConfig/ExcelOutput/MainMission.bytes",
    "BakedConfig/ExcelOutput/MissionChapterConfig.bytes",
    "BakedConfig/ExcelOutput/SubMission.bytes",
    "BakedConfig/ExcelOutput/TalkSentenceConfig.bytes",
    "BakedConfig/Story/Discussion/Mission/1030101/DS103010102.bytes"
  ],
  "primary_ids": {
    "main_mission_id": 1030101,
    "chapter_id": 103001
  },
  "textmap_hash64_count": 32,
  "details": {
    "mission_type": "main",
    "chapter_id": 103001,
    "chapter_name": "喧噪と騒動",
    "sub_mission_ids": [103010101, 103010102, 103010103, 103010104, 103010105],
    "performance_ids": [103010102],
    "dialogue_mode": "play_timeline_anchored",
    "learned_sid_prefixes": [10301],
    "speakers": ["パム", "三月なのか", "姫子"],
    "talk_sentence_count": 14,
    "choice_count": 3
  }
}
```

---

### 1.3 二重対話アーキテクチャと Option A (`crates/hsr-asb`) 確定仕様

`TalkSentenceConfig.bytes`（非ゼロ **`248,808` 行**、物理 `248,809` 行）を全件監査した結果、HSR v4.7 の会話システムは2つの方式に分かれていることが判明している：

1. **Task-Graph / Excel 直接参照（`150,522` 行 = `60.50%`）**:
   - `B1`/`B6` 内の `PlayAndWaitSimpleTalk`, `PlaySimpleTalk`, `PlayOptionTalk`, `PlayMissionTalk`（`FixPoint` 範囲 `315` 件含む）, `MunicipalChatActionTalk`, `PlayAndWaitRogueSimpleTalk` 等（`150,154` 行）および `ExcelOutput` 直接参照（`2,097` 行、和集合 `150,522` 行）。
2. **`PlayTimeline` 駆動カットシーン（`98,286` 行 = `39.50%`）— 【Option A: `crates/hsr-asb` 実装確定】**:
   - ピノコニー（v2.0）・オンパロス（v3.0）・v4.x の演出会話は `B6` の `PlayTimeline` / `BattlePerformTimeline` / `DebateInitialize`（`6,081` `B6` グラフ + `2` `B1` グラフ、`23,725` ユニーク `.playable` パス）が Unity `Asb` 内の `.playable` クリップを再生する構造になっている。
   - **Option A（`crates/hsr-asb`、既定有効）による厳密抽出**: `AsbV`（`SRAM` + Jenkins `lookup2` BDZ MPHF、実測 **`23,517/23,517` = `100.0000%`**）と `BlockV`（`SRBM`）の O(1) ルックアップにより、全 `9,893` `.block` ファイルから **`58` ファイル・`139.97 MiB`（`59.01 GiB` の `0.232%`）のみ** を部分シークし、Pure Safe Rust（`#![forbid(unsafe_code)]`、`oozextract 0.5` + `lz4_flex` + `UnityPlayer.dll` 静的バイトからの動的 `Mr0k` 鍵導出、Windows 専用 DLL ゼロ）で全 **`23,516/23,516`** `.playable` を **`0.90 秒` コールド**（キャッシュ `output/cache/asb/{fingerprint}/playables.zst` ヒット時は **`< 20 ms` ウォーム**、全 13 言語共通）で厳密 EOF パースする（`0` エラー）。
   - **実測回収成果**: `TalkSentenceConfig` の厳密帰属率は **`60.50%` → `94.11%`（`234,138 / 248,808`）** へ跳ね上がり、アンカー皆無の `PlayTimeline` グラフ **`431 / 444`（`97.07%`、`93/97` 任務、`6,840` ユニーク SID / `6,596` 新規回収）** も厳密な `m_Start` タイムスタンプ順で復元される（残り `10` 件は台詞なし演出、`3` 件は未出荷 `.playable`）。また `LiveStreamSwitchClip` の固有 `21` `TextID` と `54` 件の `Style.SpeakerID` 上書きも回収する。

#### 運用モード比較（既定: Option A `hsr-asb` vs `--no-asb` フォールバック）

| 項目 | **Option A（確定・既定）: `crates/hsr-asb` `.playable` 直接解析** | **フォールバック（`--no-asb` または `Asb/` 不在時）: `DesignData` 単体** |
|---|---|---|
| テキスト網羅率 | **100.00%**（全 `248,808` 台詞＋全 `TextMap` キーを漏れなく抽出） | **100.00%**（抽出テキスト総量は完全同一） |
| 必要な入力データ | `DesignData` ＋ ローカル `Asb` の **`.playable` 58 `.block`（`139.97 MiB` = `0.232%` のみ部分シーク）** ＋ `UnityPlayer.dll` 静的バイト | `DesignData` のみ（既定 3 言語最小 `371.16 MiB`、圧縮・暗号化ゼロ） |
| 実行速度・依存関係 | **`0.90s` コールド / `<20ms` ウォーム**、100% Pure Safe Rust（`oozextract 0.5` + `lz4_flex`、Windows DLL 不要・OS 非依存） | 数秒〜十数秒、純 Safe Rust |
| 厳密任務帰属・並び順精度 | **`94.11%`（`234,138/248,808`）** を厳密直接帰属、無アンカーグラフ **`431/444`（`97.07%`）** を厳密 `m_Start` 順復元、`+21` `LiveStreamSwitchClip` `TextID` 回収 | アンカー＋経験的プレフィックス推定で `98.69%` 帰属（残り `3,256` 行 = `1.31%` は `block_*.txt` に収録；複数プレフィックス混在タイムラインは近似） |

---

## 2. ストーリー外会話（`conversations/world/`）

ストーリー外の NPC 対話（`NPCDialogue`）、プロップ対話（`PropDialogue`）、街頭会話（`MunicipalChatConfig`）、群衆バブル（`CrowdBubble`）、およびピノコニーのクロックトリック内心の声（`HeartDialTalk`）は、マップの**フロア単位（`{plane_id}_{floor_id}.txt`）**に統合する。

### 2.1 NPC 分岐対話: `conversations/world/10101_10101007`（からくり工房「パーペチュアル」）

#### `output/jp/conversations/world/10101_10101007.txt`
```text
# 行政区 - からくり工房「パーペチュアル」
PlaneID: 10101 | FloorID: 10101007

## NPC Dialogue (Act_501029404)
[セーバル]: アハハ、今のは冗談だよ。何の話がしたいの？
> 選択肢 1: からくり工房って一体何をしているの/んだ？
> 選択肢 2: ここでライブをやってるって聞いたけど？
> 選択肢 3: もう知りたいことはない。
[セーバル]: この内装を見れば、あんたにも分かるでしょ？もちろん機械修理をやってるんだよ。
> 選択肢 1: どんな機械でも直せるの？
> 選択肢 2: 普段はどんな風に商売しているの/んだ？
> 選択肢 3: なるほど。
```

#### `output/en/conversations/world/10101_10101007.txt`
```text
# Administrative District - Neverwinter Workshop
PlaneID: 10101 | FloorID: 10101007

## NPC Dialogue (Act_501029404)
[Serval]: Ahaha, just kidding. What's up?
> Choice 1: What does the workshop actually do?
> Choice 2: I heard there are gigs here sometimes?
> Choice 3: That's all questions I have.
[Serval]: Just look at the decor — you can probably guess, right? It's a mechanical repairs shop, of course.
> Choice 1: You can fix all kinds of machines?
> Choice 2: How's business normally?
> Choice 3: I see.
```

#### `output/jp/conversations/world/10101_10101007.txt.metadata.json`（`Act_501029404` 冒頭抜粋範囲のメタデータ）
```json
{
  "schema_version": 1,
  "game": "Honkai: Star Rail",
  "game_version": "4.7",
  "design_data_revision": 17377843,
  "language": "jp",
  "category": "conversations",
  "subcategory": "world",
  "document_id": "conversations/world/10101_10101007",
  "title": "行政区 - からくり工房「パーペチュアル」",
  "source_files": [
    "BakedConfig/Config/Level/NPCDialogue/P10101/F10101007_G5/Act/Act_501029404.bytes",
    "BakedConfig/ExcelOutput/MazeFloor.bytes",
    "BakedConfig/ExcelOutput/MazePlane.bytes",
    "BakedConfig/ExcelOutput/TalkSentenceConfig.bytes"
  ],
  "primary_ids": {
    "plane_id": 10101,
    "floor_id": 10101007
  },
  "textmap_hash64_count": 11,
  "details": {
    "plane_id": 10101,
    "floor_id": 10101007,
    "plane_name": "行政区",
    "floor_name": "からくり工房「パーペチュアル」",
    "world_id": 201,
    "speakers": ["セーバル"],
    "sources": { "npc_dialogue": 1 },
    "talk_sentence_count": 2
  }
}
```

### 2.2 群衆バブル・街頭会話・クロックトリック（`CrowdBubble` / `MunicipalChatConfig` / `HeartDialTalk`）

#### `output/jp/conversations/world/10101_10101001.txt`（行政区）
```text
# 行政区
PlaneID: 10101 | FloorID: 10101001

## Crowd Bubble (Act501153012)
[とても神秘的な男性]: レムスティーン家のことは、みんな知っている……
[同調する男性]: 確かに…それと、あのランドゥー家も……
[心配する男性]: ああ、ゲーテ家も…やっぱり闇が深すぎる！
[完全に理解した女性]: あまり知りすぎるのもよくない、としか言いようがないわ……
[困惑するお年寄り]: なんだなんだ、いったい何の話をしてるんだ？

## Municipal Chat (MunicipalChatConfig_F10101001_0001)
セーバル！セーバル！
本物だあ！本物のセーバルだああ！
サイン、サインしてください！！
```

#### `output/en/conversations/world/10101_10101001.txt`
```text
# Administrative District
PlaneID: 10101 | FloorID: 10101001

## Crowd Bubble (Act501153012)
[Mysterious Man]: Everyone knows about the Limesteins' encounter...
[Assentient Man]: Yep, yep... and the Landaus...
[Concerned Man]: *sigh* I also heard that the Goethes... wow, there's so much going on here!
[Completely Understanding Woman]: All I can say is, knowing too much can be a mistake...
[Confused Old Woman]: Huh, what? What are you guys talking about?

## Municipal Chat (MunicipalChatConfig_F10101001_0001)
Serval! Serval!
It's actually her! I can't believe it!
Could I pleeease get your autograph?
```

#### `output/jp/conversations/world/20312_20312001.txt` / `en`（クロックトリック `HeartDialTalk` 抜粋）
```text
# 稚児の夢
PlaneID: 20312 | FloorID: 20312001

## HeartDial Inner Thoughts (HeartDialTalk)
- [HeartDial #103050403]: カギが開いてる…
- [HeartDial #103050404]: ミハイル
- [HeartDial #103050405]: 静かだな
時計の音が聞こえるだけ
- [HeartDial #103050406]: チク…タク…
```

```text
# A Child's Dream
PlaneID: 20312 | FloorID: 20312001

## HeartDial Inner Thoughts (HeartDialTalk)
- [HeartDial #103050403]: The workshop door isn't locked...
- [HeartDial #103050404]: Mikhail
- [HeartDial #103050405]: So quiet
Nothing but the tick-tocking of the clocks
- [HeartDial #103050406]: Tick tock...
```

---

## 3. 書籍シリーズ（`books/series/`）

`BookSeriesConfig`（`BookSeriesID=61`）に `BookSeriesWorld`・全3巻の `LocalbookConfig`（`BookSeriesInsideID` 昇順）・`ItemConfigBook` を結合し、**複数巻の書籍を1ファイルへ完全統合**した実例（省略なし全文）。

#### `output/jp/books/series/61.txt`（全文）
```text
# 「ヘルタ」恋愛詩
BookSeriesID: 61 | World: 宇宙ステーション「ヘルタ」 | Volumes: 3

Summary: スタッフであるロキ・マルティネスが想い人に向けて書いた詩。

## Volume 1: 「ヘルタ」恋愛詩 その1
リリー、俺のリリー。
どうして君を愛してしまったのだろう？
君の白いスカートに裾は、
地面へと降り立つ鳩のように、
この心を惑わせる。

ロキ・マルティネス

## Volume 2: 「ヘルタ」恋愛詩 その2
ヘルタを離れた君は、羽のように軽くなり、
豊穣の肌の上で、踊っている。
この心も同じようにステップを踏む。
星核も一緒に跳ねて、星軌を塞いでしまった。

ロキ・マルティネス

## Volume 3: 「ヘルタ」恋愛詩 その3
巨大な環と星々の他に、宇宙には1人の女性がいる
彼女は俺を問いただす。一生俺を問いただすのだ。
その答えは、ブラックホールのか細い縁に落ちている。
彼女の目は雲のため息、
ブルーは孤独によって俺の名前となる。

ロキ・マルティネス
```

#### `output/en/books/series/61.txt`（全文）
```text
# Space Station Love Poems
BookSeriesID: 61 | World: Herta Space Station | Volumes: 3

Summary: Poem written by researcher Rocky Martinez for his lover.

## Volume 1: Space Station Love Poems (I)
Ley, oh, my Ley.
How did I fall so deeply in love with you?
Your white skirt,
is like a landed wild dove,
tugging at my heart unknowingly.

Rocky Martinez

## Volume 2: Space Station Love Poems (II)
You were as light as a swallow when leaving the station,
You danced a tap dance on the skin of the Abundance.
You made my heart jump up and down as you danced.
And made the Stellaron obstruct the Star Rail one chunk at a time.

Rocky Martinez

## Volume 3: Space Station Love Poems (III)
Other than the halo and starlight, there is another woman in the cosmos.
She brings with her my inquiries, ones that would last my entire lifetime.
The answer lies at the fragile edges of the black hole.
Her eyes are like the sighs of the clouds,
Loneliness has turned blue into my name.

Rocky Martinez
```

#### `output/jp/books/series/61.txt.metadata.json`
```json
{
  "schema_version": 1,
  "game": "Honkai: Star Rail",
  "game_version": "4.7",
  "design_data_revision": 17377843,
  "language": "jp",
  "category": "books",
  "subcategory": "series",
  "document_id": "books/series/61",
  "title": "「ヘルタ」恋愛詩",
  "source_files": [
    "BakedConfig/ExcelOutput/BookSeriesConfig.bytes",
    "BakedConfig/ExcelOutput/BookSeriesWorld.bytes",
    "BakedConfig/ExcelOutput/ItemConfigBook.bytes",
    "BakedConfig/ExcelOutput/LocalbookConfig.bytes"
  ],
  "primary_ids": {
    "book_series_id": 61
  },
  "textmap_hash64_count": 9,
  "details": {
    "book_series_id": 61,
    "world_id": 1,
    "world_name": "宇宙ステーション「ヘルタ」",
    "volume_count": 3,
    "book_ids": [190172, 190173, 190174],
    "is_tarot_booklet": false
  }
}
```

---

## 4. プレイアブルキャラクター（`characters/`）

1キャラクターに関するプロフィール・4言語CV・全スキル（Lv.1〜Lv.max `FixPoint` 展開）・記憶の精霊（`ServantID % 10000 == AvatarID`）・軌跡（str-key）・星魂（str-key）・強化キット・キャラクターストーリー・全ボイス書き起こしを**1ファイルに完全統合**する。

> **注（スキル最大レベル表記 — 確定仕様）**: 本番のキャラスキル出力では、**`"50% (Lv.1) -> 100% (Lv.10)"`** 形式（通常攻撃は標準上限 **`Lv.6`**、戦闘スキル・必殺技・天賦は標準上限 **`Lv.10`**、全レベル不変の定数パラメータは単一値）を採用する（`01` §6 判断 4・`02` §3.4 準拠）。なお以下の v4.7 生テーブル検証スナップショットでは `AvatarSkillConfig` の生テーブル最大行（`Lv.10`/`Lv.15`）の数値をそのまま転載している。

### 4.1 記憶の精霊付きキャラクター統合例: `characters/1407`（キャストリス ＋ 死竜・ボリュクス）

#### `output/jp/characters/1407.txt`（各セクション抜粋・計265行）
```text
# キャストリス
ID: 1407 | 運命: 記憶 | 属性: 量子 | レアリティ: ★5
CV: JP=斎藤千和 / EN=Melody Muze / CN=阮从青 / KR=이세레나

## Profile
死を崇める都市国家、絶えず雪が舞うエイジリアは、すでに甘美で安らかな眠りに就いた。
ステュクスの娘キャストリス、「死」の火種を探し求める黄金裔。世の魂の慟哭を慰め、運命の孤独に抱擁を与える者である。
——旅立つといい。生も死も等しき旅路。蝶が枝にとまる時、凋落したものは新生するのだ。

## Skills
### 哀悼、死海の小波 (通常攻撃 / 単体攻撃)
指定した敵単体にキャストリスの最大HP25% (Lv.1) -> 70% (Lv.10)分の量子属性ダメージを与える。

### 沈黙、幽蝶の慈しみ (戦闘スキル / 拡散攻撃)
味方それぞれの残りHP30%分のHPを消費し、指定した敵単体にキャストリスの最大HP25% (Lv.1) -> 63% (Lv.15)分の量子属性ダメージを与え、さらに隣接する敵にキャストリスの最大HPの15% (Lv.1) -> 38% (Lv.15)分の量子属性ダメージを与える。
残りHPが足りない場合、残りHPが1になる。
死竜がフィールドにいる時、戦闘スキルは「骸爪、冥竜の抱擁」に切り替わる。

### 亡者の怒哮、蘇生の鐘 (必殺技 / 召喚)
記憶の精霊「死竜」を召喚し、その行動順を100%早める。同時に、境界「遺世の冥域」を展開し、敵全体の全属性耐性を10% (Lv.1) -> 25% (Lv.15)ダウンさせる。キャストリスが天賦のダメージアップ効果を持っている場合、死竜にその効果を拡散する。死竜は165の初期速度と、「新蕾」の上限100%分の固定最大HPを持つ。
死竜は自身のターンが3回経過した後、またはHPが0になった時にフィールドから消え、同時に境界「遺世の冥域」を解除する。
…（中略：天賦・秘技・強化戦闘スキル等 計7スキル）…

## Memosprite (Servant): 死竜・ボリュクス (ServantID: 11407)
### 冥茫裂く爪痕 (精霊スキル)
敵全体にキャストリスの最大HP20.0% (Lv.1) -> 56.0% (Lv.10)分の量子属性ダメージを与える。

### 晦冥焼き払う息吹 (精霊スキル)
「晦冥焼き払う息吹」を発動すると、死竜の最大HP25%分のHPを消費し、敵全体にキャストリスの最大HP12.0% (Lv.1) -> 33.6% (Lv.10)分の量子属性ダメージを与える。
1回の攻撃で「晦冥焼き払う息吹」を重複して発動することができ、その際、ダメージ倍率はそれぞれ14.0% (Lv.1) -> 39.2% (Lv.10)/17.0% (Lv.1) -> 47.6% (Lv.10)までアップする。…
…（中略：精霊天賦3件＋精霊スキル1件）…

## Traces
- **瓶の中の暗流**: 死竜以外の味方が治癒を受けた後、治癒量の100%を「新蕾」に変換する。ただし、死竜がフィールドにいる場合は、死竜のHPに変換される。味方それぞれが累積できる変換量のカウントは「新蕾」の上限の12%を超えない。任意のユニットが行動した後、累積できる変換量のカウントはリセットされる。
- **反転した炬火**: キャストリスの残りHPが自身の最大HP50%以上の時、キャストリスの速度+40%。…
- **寸陰留まる西風**: 死竜が「晦冥焼き払う息吹」を発動するたびに、与ダメージ+30%。この効果は最大6層まで累積できる。ターンが終了するまで継続。

## Eidolons
- E1 雪地の聖女、記憶を棺に閉じ込めて: 敵の残りHPが最大HP80%/50%以下の時、その敵に対する「骸爪、冥竜の抱擁」、「冥茫裂く爪痕」、「晦冥焼き払う息吹」、「幽墟奪略の晦翼」の与ダメージは本来の120%/140%になる。
…（中略：E2〜E6 全6凸を収録）…

## Character Stories
### Story 5（抜粋）
初めて{NICKNAME}と出会った場所。
出会いとは不思議なものだ——見慣れた街道でも、その人がいるだけで特別な意味を持つようになるのだから。
「{NICKNAME}さん…私は必ず、自分の手であなたに……」

門の刻が近づくにつれ、約束した旅立ちの時も近づいてくる。
あの輝く陽光の下、長く冷たい生涯をかけて、彼女/彼と一緒に最初で最後の願いを込めて綴る——

本当の「抱擁」を終わりの句点にした、「キャストリス」という名の詩篇を。

## Voice Lines
- [初対面]: オクヘイマへようこそ、私はキャストリスと申します——あ…ごめんなさい、人と距離をとってしまうのは私の癖のようなものでして。もう少し傍に行くこともできないわけではないのです…その、あなたさえよければですが……
- [{NICKNAME}について]: 次に花が咲き誇る時、新しい世界で再び会えるのなら…どうか私たちの約束を忘れないでいてくださいね。
- [必殺技・発動]: 私たちを守って、「死」よ！
…（中略：全68ボイスを `SortID` 昇順で収録）…
```

#### `output/en/characters/1407.txt`（冒頭＋精霊＋軌跡抜粋）
```text
# Castorice
ID: 1407 | Path: Remembrance | Element: Quantum | Rarity: 5★
CV: JP=斎藤千和 / EN=Melody Muze / CN=阮从青 / KR=이세레나

## Skills
### Lament, Nethersea's Ripple (Basic ATK / Single Target)
Deals Quantum DMG equal to 25% (Lv.1) -> 70% (Lv.10) of Castorice's Max HP to one designated enemy.

## Memosprite (Servant): Netherwing: Pollux (ServantID: 11407)
### Claw Splits the Veil (Memosprite Skill)
Deals Quantum DMG equal to 20.0% (Lv.1) -> 56.0% (Lv.10) of Castorice's Max HP to all enemies.

## Traces
- **Contained Dark Tide**: After ally targets (excluding Netherwing) receive healing, converts 100% of the healed amount into "Newbud." If Netherwing is on the field, this is converted to Netherwing's HP instead. Each ally target can accumulate a conversion amount up to 12% of the max "Newbud." After any unit takes action, all units reset their accumulated conversion amount.
```

#### `output/jp/characters/1407.txt.metadata.json`
```json
{
  "schema_version": 1,
  "game": "Honkai: Star Rail",
  "game_version": "4.7",
  "design_data_revision": 17377843,
  "language": "jp",
  "category": "characters",
  "subcategory": "playable",
  "document_id": "characters/1407",
  "title": "キャストリス",
  "source_files": [
    "BakedConfig/ExcelOutput/AvatarAtlas.bytes",
    "BakedConfig/ExcelOutput/ItemConfigAvatar.bytes",
    "BakedConfig/ExcelOutput/StoryAtlas.bytes",
    "BakedConfig/ExcelOutput/VoiceAtlas.bytes",
    "BakedConfig/ExcelOutputGameCore/AvatarConfig.bytes",
    "BakedConfig/ExcelOutputGameCore/AvatarRankConfig.bytes",
    "BakedConfig/ExcelOutputGameCore/AvatarServantConfig.bytes",
    "BakedConfig/ExcelOutputGameCore/AvatarServantSkillConfig.bytes",
    "BakedConfig/ExcelOutputGameCore/AvatarSkillConfig.bytes",
    "BakedConfig/ExcelOutputGameCore/AvatarSkillTreeConfig.bytes"
  ],
  "primary_ids": {
    "avatar_id": 1407
  },
  "textmap_hash64_count": 208,
  "details": {
    "avatar_id": 1407,
    "is_collab_ld": false,
    "rarity": 5,
    "damage_type": "Quantum",
    "path": "Memory",
    "has_enhanced_kit": false,
    "servant_id": 11407,
    "servant_name": "死竜・ボリュクス",
    "cv": {
      "jp": "斎藤千和",
      "en": "Melody Muze",
      "cn": "阮从青",
      "kr": "이세레나"
    },
    "skill_count": 7,
    "story_count": 5,
    "voice_count": 68
  }
}
```

### 4.2 強化キット（`AvatarConfigEnhanced`）と `*LD.bytes` コラボキャラの収録例

強化対象10キャラ（`characters/1006.txt` 銀狼 等）には `## Enhanced Kit` セクションを統合し、Fate コラボ4キャラ（`*LD.bytes`、`characters/1014.txt` セイバー 等）も同一ディレクトリ・同一形式で透過的に収録する。

#### `output/jp/characters/1006.txt`（`## Enhanced Kit` 実出力抜粋）
```text
## Enhanced Kit
- [Enhanced E2] ボットネット: 敵が戦闘に入る時、受けるダメージ+20%。敵が味方の攻撃を受ける時、銀狼は100%の基礎確率でその敵にランダムな「欠陥」を1つ埋め込む。
- [Enhanced Skill] |アカウントがBANされた|: 80% (Lv.1) -> 140% (Lv.15)の基礎確率で敵全体の防御力-36.0% (Lv.1) -> 49.5% (Lv.15)、3ターン継続。敵全体に銀狼の攻撃力228% (Lv.1) -> 456% (Lv.15)分の量子属性ダメージを与える。
```

#### `output/jp/characters/1014.txt`（`*LD` コラボ・既定ルビ除去 実出力抜粋；`--keep-ruby` 指定時は `風王結界（インビジブル・エア）` / `約束された勝利の剣（エクスカリバー）`）
```text
# セイバー
ID: 1014 | 運命: 壊滅 | 属性: 風 | レアリティ: ★5
CV: JP=川澄 綾子 / CN=白杺瓒 / KR=정유정

## Skills
### 風王結界 (通常攻撃 / 単体攻撃)
指定した敵単体にセイバーの攻撃力50% (Lv.1) -> 140% (Lv.10)分の風属性ダメージを与える。

### 約束された勝利の剣 (必殺技 / 全体攻撃)
敵全体にセイバーの攻撃力140% (Lv.1) -> 350% (Lv.15)分の風属性ダメージを与える。さらに10ヒットする。1ヒットごとにランダムな敵単体にセイバーの攻撃力55% (Lv.1) -> 138% (Lv.15)分の風属性ダメージを与える。必殺技を発動した後、次の通常攻撃が「解放されし黄金の王権」に強化され、「解放されし黄金の王権」のみ発動できるようになる。
```

---

## 5. 光円錐・遺物セット（`light_cones/`, `relics/`）

### 5.1 光円錐: `light_cones/23040`（重畳 S1〜S5 `FixPoint` 展開・JP / EN / CN 3言語対照）

`EquipmentConfig` (`23040`) + `EquipmentSkillConfig`（S1〜S5 の5行をインラインスラッシュ併記へ集約）+ `ItemConfigEquipment`（来歴）を1ファイルへ統合。

#### `output/jp/light_cones/23040.txt`（全文）
```text
# 永訣よ美しくあれ
ID: 23040 | 運命: 記憶 | レアリティ: ★5

## Skill: 銘刻 (S1-S5)
装備キャラの最大HP+30%/38%/45%/53%/60%。装備キャラまたは装備キャラの記憶の精霊が自身のターンでHPを失った時、装備キャラは「冥花」を獲得する。「冥花」を持つ場合、装備キャラおよびその記憶の精霊によるダメージは、ターゲットの防御力を30%/35%/40%/45%/50%無視する。2ターン継続。
また、装備キャラの記憶の精霊が消えた時、装備キャラの行動順が12%/15%/18%/21%/24%早まる。この効果は1回まで発動でき、装備キャラが必殺技を発動するたびに、発動可能回数がリセットされる。

## Lore
それは幾度目かの別れの儀式だった。
少女は零れ落ちる月光を踏みしめ、川辺で別れの花冠を編んだ。

古の哀歌は冷たい空気の中で凍りつき、静かな川は遥か彼方の花畑へと流れ込む。
血に染まった巻物、錆びた長剣、詩が刺繍されたハンカチ…彼女は彼らの生涯の物語と共に、遺品を受け取った。

「私の目はレンズのように、いつまでも星空を想っている」
これは早逝した学者に捧げる墓碑銘。
「戦士たる者、人生も死も、冷静に見つめなければならない」
これは無名の戦士が一生涯貫いた言葉。
「命とは光を放つ死にすぎない」
これは永遠を追い求めた詩人が命で綴った最後の一文。
……

「どの花も、誇らしげに咲いていた……」
川が静かに奏でる嘆きの中、彼女は亡き者に詩篇と花冠、そして思い出を捧げた——
「枯れゆくことが避けられないのなら、少なくとも…私たちの別れは、より美しいものであってほしい……」
```

#### `output/en/light_cones/23040.txt`（スキル抜粋）
```text
# Make Farewells More Beautiful
ID: 23040 | Path: Remembrance | Rarity: 5★

## Skill: Engrave (S1-S5)
Increases the wearer's Max HP by 30%/38%/45%/53%/60%. When the wearer or their memosprite loses HP during their own turn, the wearer gains "Death Flower." "Death Flower" allows the wearer and their memosprite to ignore 30%/35%/40%/45%/50% of the target's DEF when dealing DMG, lasting for 2 turn(s).
When the wearer's memosprite disappears, advances the wearer's action by 12%/15%/18%/21%/24%. This effect can only trigger up to 1 time, and the trigger count resets every time the wearer uses Ultimate.
```

#### `output/cn/light_cones/23040.txt`（スキル抜粋）
```text
# 让告别，更美一些
ID: 23040 | Path: 记忆 | Rarity: 5★

## Skill: 铭刻 (S1-S5)
使装备者的生命上限提高30%/38%/45%/53%/60%，装备者或装备者的忆灵在自身回合内损失生命值时，装备者获得【冥花】，【冥花】可以使装备者和装备者的忆灵造成伤害时，无视目标30%/35%/40%/45%/50%的防御力，持续2回合。
当装备者的忆灵消失时，使装备者行动提前12%/15%/18%/21%/24%。该效果最多触发1次，装备者每次施放终结技时重置触发次数。
```

#### `output/jp/light_cones/23040.txt.metadata.json`
```json
{
  "schema_version": 1,
  "game": "Honkai: Star Rail",
  "game_version": "4.7",
  "design_data_revision": 17377843,
  "language": "jp",
  "category": "light_cones",
  "subcategory": "equipment",
  "document_id": "light_cones/23040",
  "title": "永訣よ美しくあれ",
  "source_files": [
    "BakedConfig/ExcelOutput/ItemConfigEquipment.bytes",
    "BakedConfig/ExcelOutputGameCore/EquipmentConfig.bytes",
    "BakedConfig/ExcelOutputGameCore/EquipmentSkillConfig.bytes"
  ],
  "primary_ids": {
    "equipment_id": 23040
  },
  "textmap_hash64_count": 5,
  "details": {
    "equipment_id": 23040,
    "rarity": 5,
    "path": "Memory",
    "skill_id": 23040,
    "skill_name": "銘刻"
  }
}
```

### 5.2 遺物セット: `relics/117`（死水に潜る先駆者 — 2pc/4pc ＋ 全部位ストーリー統合）

`RelicSetSkillConfig` および `RelicDataInfo` は**文字列キー（`xxHash64`）**で `TextMap` を参照する代表テーブルであり、4部位の連作ストーリーを1セット1ファイルへ統合している。

#### `output/jp/relics/117.txt`（冒頭＋頭部・手部抜粋、全73行）
```text
# 死水に潜る先駆者
SetID: 117

## Set Bonuses
- 2-Pc: デバフの影響を受けている敵への与ダメージ+12%。
- 4-Pc: 会心率+4%。デバフを2/3つ以上付与されている敵に対する、装備キャラの会心ダメージ+8%/12%。装備キャラが敵にデバフを付与した後、上記の効果が2倍になる、1ターン継続。

## Pieces & Lore
### 先駆者の断熱ヘルメット (頭部)
エオルケロンでよくみられるデザインの潜水用のヘルメット。この小さなシールドから見えるのは、人には耐えきれない無限の暗黒のみ。

エオルケロンの夜の空は、積雲ときらめく星の輪に覆われている。赤紫色の雪が分厚いヘルメットの上に降り積もり、錆びた溝を埋めて浸蝕の痕を隠した。彼女たちはヒマラヤスギ林の間に座って…旅の途中の休憩を堪能している。
…（中略：頭部・手部・胴体・脚部の4部位すべてを収録）…
```

#### `output/en/relics/117.txt`（セット効果＋頭部冒頭抜粋）
```text
# Pioneer Diver of Dead Waters
SetID: 117

## Set Bonuses
- 2-Pc: Increases DMG dealt to enemies with debuffs by 12%.
- 4-Pc: Increases CRIT Rate by 4%. The wearer deals 8%/12% increased CRIT DMG to enemies with at least 2/3 debuffs. After the wearer inflicts a debuff on enemy targets, the aforementioned effects increase by 100%, lasting for 1 turn(s).

## Pieces & Lore
### Pioneer's Heatproof Shell (Head)
A heavy diving helmet in a style common in Orkron. Through the small porthole, one can only see the unbearable and endless expanse of darkness.
```

#### `output/jp/relics/117.txt.metadata.json`
```json
{
  "schema_version": 1,
  "game": "Honkai: Star Rail",
  "game_version": "4.7",
  "design_data_revision": 17377843,
  "language": "jp",
  "category": "relics",
  "subcategory": "cavern_relic",
  "document_id": "relics/117",
  "title": "死水に潜る先駆者",
  "source_files": [
    "BakedConfig/ExcelOutput/RelicDataInfo.bytes",
    "BakedConfig/ExcelOutputGameCore/RelicSetConfig.bytes",
    "BakedConfig/ExcelOutputGameCore/RelicSetSkillConfig.bytes"
  ],
  "primary_ids": {
    "set_id": 117
  },
  "textmap_hash64_count": 23,
  "details": {
    "set_id": 117,
    "is_planar_ornament": false,
    "piece_count": 4,
    "piece_names": [
      "先駆者の断熱ヘルメット",
      "先駆者の虚極コンパス",
      "先駆者の密閉された鉛の潜水服",
      "先駆者の星に泊まるアンカー"
    ]
  }
}
```

---

## 6. 模擬宇宙・階差宇宙（`simulated_universe/`）

### 6.1 イベント分岐対話: `simulated_universe/occurrences/event_2`（遊牧の鉱夫）

模擬宇宙のイベント選択肢は、**`RogueHandBookEvent` → `RogueNPC` (`RogueNPC10101.bytes`) → `DialoguePath` (`Act0010101.bytes` の `PlayRogueOptionTalk.RogueOptionID`) ＋ `OptionPath` (`Opt0010101.bytes` の `OptionList[].{OptionID, DisplayID}`) → `RogueDialogueOptionDisplay` (`OptionTitle`, `OptionDesc`)** の3段 FK 結合により、選択肢名と効果文の両方を完全復元する。

#### `output/jp/simulated_universe/occurrences/event_2.txt`（全文）
```text
# 遊牧の鉱夫
EventHandbookID: 2 | Type: イベント

## Dialogue
[模擬宇宙]: 今は夕暮れ時、あなたは熱波の中に立っている。鉱地がめまいを誘発してくる。鉱脈は溶けたバターのように燃え盛る。
[模擬宇宙]: 「偉大なる存護の星神、クリフォト…其は私たちの声を聞いてくださる」鉱夫たちはシャベルを持ち上げては下げる。彼らは熱狂的な動物のようで、信者のようにも見える。
[模擬宇宙]: 誰かがこちらを見ている——探索ライトをつけた『鉱夫リーダー』だ。彼の腕は真っ黒で逞しく、唇も真っ黒。彼の豪快な笑顔は忘れ難い。彼は金歯を1つつけており、それがあなたの頭の中で拡大し、歪みつづけ、最後に見たのは彼の「笑顔」だけ——パレットの絵具のように、口と目が混ぜられて1つになっている。
[模擬宇宙]: 「琥珀王の恩恵、『クリフォト』がこの地脈を存護する。1つ選んで持ち帰るがいい」
> 選択肢 1: クリフォトの恩恵 — 祝福をランダムで2個強化する
> 選択肢 2: クリフォトの祝福 — ★2の「存護」の祝福を1個獲得する
```

#### `output/en/simulated_universe/occurrences/event_2.txt`（全文）
```text
# Nomadic Miners
EventHandbookID: 2 | Type: Occurrence

## Dialogue
[Simulated Universe]: It's dusk, and you're standing amid the heat waves. The atmosphere at the mines makes you dizzy, the mineral veins burning like melted butter.
[Simulated Universe]: "Great Qlipoth, Aeon of Preservation... THEY can hear our voices." The miners raise and dip their shovels like frenzied animals — or the faithful.
[Simulated Universe]: Someone notices you — It's the "lead miner" wearing a detector lamp. His arms are dark and muscular, and his lips are in a similar shade of ink. His hearty smile is very memorable. He has a gold tooth that ceaselessly expands and twists in your brain, till all you can see is his "smile" — His lips and eyes fuse together, like the melting sludge of paint on a palette.
[Simulated Universe]: "Qlipoth, the blessing of the Amber Lord, preserves these leylines. You can have one of them."
> Choice 1: Qlipoth's Favor. — Enhance 2 random Blessings.
> Choice 2: Qlipoth's Blessing. — Obtain a 2-star Blessing of Preservation.
```

#### `output/jp/simulated_universe/occurrences/event_2.txt.metadata.json`
```json
{
  "schema_version": 1,
  "game": "Honkai: Star Rail",
  "game_version": "4.7",
  "design_data_revision": 17377843,
  "language": "jp",
  "category": "simulated_universe",
  "subcategory": "occurrences",
  "document_id": "simulated_universe/occurrences/event_2",
  "title": "遊牧の鉱夫",
  "source_files": [
    "BakedConfig/Config/Level/Rogue/RogueDialogue/Event0010101/Act0010101.bytes",
    "BakedConfig/Config/Level/Rogue/RogueDialogue/Event0010101/Opt0010101.bytes",
    "BakedConfig/Config/Level/Rogue/RogueNPC/RogueNPC10101.bytes",
    "BakedConfig/ExcelOutput/RogueDialogueOptionDisplay.bytes",
    "BakedConfig/ExcelOutput/RogueHandBookEvent.bytes",
    "BakedConfig/ExcelOutput/TalkSentenceConfig.bytes"
  ],
  "primary_ids": {
    "event_handbook_id": 2
  },
  "textmap_hash64_count": 11,
  "details": {
    "rogue_subsystem": "occurrence",
    "event_id": 2,
    "speakers": ["模擬宇宙"],
    "choice_count": 2
  }
}
```

### 6.2 階差宇宙 方程式・ストーリー: `simulated_universe/equations/formula_150100`

#### `output/jp/simulated_universe/equations/formula_150100.txt`（全文）
```text
# 建創者
FormulaID: 150100 | MazeBuffID: 615020

## Effect
RPを100消費してスキルを発動できる。「存護」の運命と臨界共鳴し、味方それぞれに最大HP80%分の耐久値を持つバリアを付与する、2ターン継続。味方全体の総バリア耐久値に応じて、敵全体に物理属性ダメージを与える。

## Formula Story
[階差宇宙]: マルチカラー星の地下警報が次々と鳴り響き、最高レベルの危機が迫っていることを告げている。準備を整えたアナイアレイトギャングが1000隻以上の戦艦を集結させ、その「存護」の果実をむき、その骨と肉を食らい、種を踏みにじろうとしていた。
[階差宇宙]: かつて人々の非難にさらされた建創者の高い壁が、ついに役割を発揮する時が来た。人々はあなたの先見の明を称賛したが、あなたの心の中には思わず寂しさがよぎる。砦を築いたあなたは、それが役立つことを誰よりも望んでいなかったのだ。
[階差宇宙]: 瞬く間に、惑星を覆う防壁に向かって激しい砲火が浴びせられた。
[階差宇宙]: 地面を震わせながら、耳をつんざくような爆音が襲いかかる。それは最初の防衛線が突破されたことを意味していた。攻撃によって空を覆っていた外殻が破壊され、巨大な質量を伴って2つ目の防壁に落下していく。
[階差宇宙]: 天穹の覆いがなくなると、2層目の防壁に密集した兵器が敵艦に向けて自由に火を吹く。攻撃は最高の防御だ。建創者ですらもその道理はよくわかっていた。
[階差宇宙]: 初めて「一分一秒が非常に長く感じる」という焦りを、身をもって体験した。戦いはマルチカラー星の壁で昼夜を分かたず続いている。建創者たちの集団が突撃して壁が崩れると、さらに多くの人々がそれを埋め、壁の基礎の一部となった。
[階差宇宙]: アナイアレイトギャングの攻撃はますます激しさを増しているが、あなたは彼らにこれ以上消耗戦を続ける力がないとわかっていた。彼らはすべてを賭けて捨て身の一撃に出るしかないのだ。
[階差宇宙]: 天穹を失ったマルチカラー星に、再び太陽の光が降り注ぐ。あなたはボヴィーリ-IIIの夢を見た。琥珀色の輝きの中で、亡くなった人々があなたにほほ笑んで別れを告げる。
```

#### `output/en/simulated_universe/equations/formula_150100.txt`（冒頭抜粋）
```text
# The Architects
FormulaID: 150100 | MazeBuffID: 615020

## Effect
Spend 100 points of Energy to use the ability and achieve Boundary Resonance with the Path of Preservation. Provides all allies with a Shield that can absorb DMG equal to 80% of their respective Max HP, lasting for 2 turn(s). Based on the total Shield Effect of all allies, deals Physical DMG to all enemies.

## Formula Story
[Divergent Universe]: The underground alarms are ringing on the Resplendence, the highest-level threat looming. Locked and loaded, the Annihilation Gang has assembled thousands of warships and is ready to peel open this fruit of "Preservation" — eat its flesh and bone, while grinding its seeds to dust.
```

### 6.3 祝福・奇物カタログ（`blessings_and_buffs.txt`, `curios.txt` 抜粋）

#### `output/jp/simulated_universe/blessings_and_buffs.txt` / `en`（強化前後 `Lv.1/Lv.2` スラッシュ併記）
```text
# 模擬宇宙：祝福・バフ

## [612031] 神性構築・不静定構造
キャラが攻撃を受けた後、攻撃者に対して、自身のバリア耐久値340%/420%分の「反震」ダメージを与える。このダメージで敵を倒すことはできない。

## [612032] 神性構築・マクロ偏析
戦闘開始時、キャラは最大HP1%/10%分の耐久力を持つ特殊バリアを獲得する。他のバリアを獲得した時、この特殊バリアは同量の耐久値をアップする。この特殊バリアは2ターンごとに解除され、その後再度獲得する。
```

```text
# Simulated Universe: Blessings & Buffs

## [612031] Divine Construct: Metastatic Field
After a character is attacked, deals Quake DMG to the attacker, equal to 340%/420% of the character's current Shield Effect. This DMG cannot defeat the enemy.

## [612032] Divine Construct: Macrosegregation
At the start of the battle, characters gain a special Shield that can absorb DMG equal to 1%/10% of their Max HP. Whenever another Shield is gained, this special Shield will also strengthen in equal value. For every 2 turn(s), this will be removed, and then this special Shield can be regained.
```

#### `output/jp/simulated_universe/curios.txt` / `en`（抜粋）
```text
# 模擬宇宙：奇物

## [1] 次元削減ダイス
Effect: 戦闘に勝利して祝福を選択する時、祝福を追加で1回選択できる。ただし、選択できる祝福の数-1。効果を2回発動した後、この奇物は壊れる
Lore: 9個の6面ダイスが奇妙な三角錐を形成している。それは絶えず自身の次元を削減して、三次元の世界に二次元の平面として存在する。誰が何のために作ったかは、未だに分からない。
```

```text
# Simulated Universe: Curios

## [1] Dimension Reduction Dice
Effect: When choosing your Blessings after winning a battle, 1 extra Blessing(s) can be chosen, but the number of available Blessings will be reduced by 1. This Curio will be destroyed once this effect has been triggered 2 time(s).
Lore: Nine six-sided dice make up this bizarre pyramidal device. It can continuously reduce the number of dimensions it occupies and exists in the 3-dimensional world as a purely 2-dimensional entity. No one knows who created it or why.
```

---

## 7. スマホメッセージ（`messages/`）

`MessageContactsConfig` (`1013` ヘルタ) → `MessageGroupConfig` (`10002`) → `MessageSectionConfig` (`1000200`) → `MessageItemConfig`（`NextItemIDList` 走査、ZigZag デコード済み `Sender`: `1=NPC`, `2=PlayerChoice`, `3=PlayerAuto`, `4=System`）によりスレッドを再構成した実例（**JP / EN / CN 3言語対照**）。

#### `output/jp/messages/1013.txt`（全13グループから Thread `10002` を抜粋；`{NICKNAME}` は既定でリテラル保持、`--nickname` で任意置換可）
```text
# ヘルタ
ContactID: 1013
Signature: アカウント停止 | 連絡窓口：アスター

## Thread 10002 (Section 1000200)
[ヘルタ]: ハーイ、{NICKNAME}、いい話があるの
[ヘルタ]: 早く私のオフィスに来て！待ってるね～！
[{NICKNAME}]: ？
> 選択肢 1: 傍にいるじゃん？
> 選択肢 2: 直接私/俺に言えばいいのに/だろ
[ヘルタ]: [オート返信]ただいま離席中、返信は期待しないで
[{NICKNAME}]: ？ ？
```

#### `output/en/messages/1013.txt`
```text
# Herta
ContactID: 1013
Signature: This account is disabled | Business Contact: Asta

## Thread 10002 (Section 1000200)
[Herta]: Hey, {NICKNAME}, it's Herta. I need you for something good
[Herta]: Come to my office quickly! I'm waiting!
[{NICKNAME}]: ?
> Choice 1: But you're right next to me
> Choice 2: Can't you just tell me
[Herta]: [Automatic reply] Hi, I'm currently unavailable, and I won't be contacting you later
[{NICKNAME}]: ???
```

#### `output/cn/messages/1013.txt`
```text
# 黑塔
ContactID: 1013
Signature: 此号停用 | 商务联系：艾丝妲

## Thread 10002 (Section 1000200)
[黑塔]: 嘿，{NICKNAME}，我是黑塔，有好事找你
[黑塔]: 速来我的办公室！等你！
[{NICKNAME}]: ？
> 选项 1: 可你就在我旁边啊
> 选项 2: 你直接说不就行了
[黑塔]: [自动回复]您好，我现在有事不在，一会也不会和您联系
[{NICKNAME}]: ？ ？
```

#### `output/jp/messages/1013.txt.metadata.json`（連絡先 `1013` 全13グループ統合ファイルの実測メタデータ）
```json
{
  "schema_version": 1,
  "game": "Honkai: Star Rail",
  "game_version": "4.7",
  "design_data_revision": 17377843,
  "language": "jp",
  "category": "messages",
  "subcategory": "contacts",
  "document_id": "messages/1013",
  "title": "ヘルタ",
  "source_files": [
    "BakedConfig/ExcelOutput/MessageContactsConfig.bytes",
    "BakedConfig/ExcelOutput/MessageGroupConfig.bytes",
    "BakedConfig/ExcelOutput/MessageItemConfig.bytes",
    "BakedConfig/ExcelOutput/MessageSectionConfig.bytes"
  ],
  "primary_ids": {
    "contact_id": 1013
  },
  "textmap_hash64_count": 262,
  "details": {
    "contact_id": 1013,
    "contact_name": "ヘルタ",
    "contact_type": 1,
    "group_count": 13,
    "section_count": 13,
    "message_count": 199,
    "has_choices": true
  }
}
```

---

## 8. 映像字幕・エンドロール・アチーブメント・チュートリアル・アイテム・敵・残余 `TextMap`

### 8.1 ムービー字幕: `cutscenes/videos/1`（オープニング映像 `CS_Chap01_Act010`）

#### `output/jp/cutscenes/videos/1.txt` / `en`（全文）
```text
# CS_Chap01_Act010
VideoID: 1 | VideoPath: CS_Chap01_Act010.usm

## Subtitles
[00:02.23 - 00:03.27] 宇宙…
[00:06.07 - 00:07.57] 銀河列車…
[00:10.17 - 00:12.33] 星神…
[00:14.27 - 00:17.43] はぁ…SF映画の世界にでも召喚されたの/のか？
[00:18.53 - 00:22.53] 私/俺の体の中に 星核とかいう訳の分からないものまで…
[00:22.57 - 00:23.90] 星を捕まえてるの？
[00:24.13 - 00:26.93] えへへ ウチもやったことあるよ～
[00:28.27 - 00:33.50] まあ 星じゃなくて——ライトだったんだけどね
```

```text
# CS_Chap01_Act010
VideoID: 1 | VideoPath: CS_Chap01_Act010.usm

## Subtitles
[00:02.23 - 00:03.27] The universe...
[00:06.07 - 00:07.57] The Astral Express...
[00:10.17 - 00:12.33] Aeons...
[00:14.27 - 00:17.43] ...Did I get dragged into a science fiction movie or something?
[00:18.53 - 00:22.53] This "Stellaron" thing... in my body...
[00:22.57 - 00:23.90] Are you trying to catch the stars?
[00:24.13 - 00:26.93] Hee-hee, I've done stuff like that before.
[00:28.27 - 00:33.50] But, it wasn't stars for me though... it was lights.
```

#### `output/jp/cutscenes/videos/1.txt.metadata.json`
```json
{
  "schema_version": 1,
  "game": "Honkai: Star Rail",
  "game_version": "4.7",
  "design_data_revision": 17377843,
  "language": "jp",
  "category": "cutscenes",
  "subcategory": "videos",
  "document_id": "cutscenes/videos/1",
  "title": "CS_Chap01_Act010",
  "source_files": [
    "BakedConfig/Config/CutSceneCaption/CS_Chap01_Act010_Caption.bytes",
    "BakedConfig/ExcelOutput/VideoConfig.bytes"
  ],
  "primary_ids": {
    "video_id": 1
  },
  "textmap_hash64_count": 8,
  "details": {
    "cutscene_type": "video_caption",
    "video_id": 1,
    "video_path": "CS_Chap01_Act010.usm",
    "caption_count": 8,
    "duration_sec": 33.5
  }
}
```

### 8.2 エンドロール字幕: `cutscenes/rolling_subtitles/PerformanceRollingSubtitles2_2_1`（ピノコニー v2.2）

#### `output/jp/cutscenes/rolling_subtitles/PerformanceRollingSubtitles2_2_1.txt` / `en`（抜粋）
```text
# PerformanceRollingSubtitles2_2_1
RoleConnector: 役

## Page 1
「夢の地」ピノコニー
完

## Page 4
主演
{NICKNAME}
準主演
丹恒 役 丹恒
三月なのか 役 ？？？
ヴェルト・ヨウ 役 ヨアヒム・ノキアンビルタネン
アベンチュリン 役 カカワーシャ
ミーシャ、「時計屋」 役 ラグウォーク・シャール・ミハイル
ギャラガー 役 ピノコニー
…（中略）…

## Page 5
この旅が、いつか群星に辿り着かんことを。
```

```text
# PerformanceRollingSubtitles2_2_1
RoleConnector: as

## Page 1
Penacony, Land of the Dreams
The End

## Page 4
Lead Actors
{NICKNAME}
Starring
Dan Heng as Dan Heng
??? as March 7th
Joachim Nokianvirtanen as Welt Yang
Kakavasha as Aventurine
Mikhail Char Legwork as Misha, Watchmaker
Gallagher as Gallagher
…

## Page 5
May This Journey Lead Us Starward
```

### 8.3 アチーブメント・チュートリアル（`system_and_ui/achievements/`, `system_and_ui/tutorials/`）

#### `output/jp/system_and_ui/achievements/1.txt` / `en`（`FixPoint` 展開抜粋）
```text
# 我、開拓者なり
SeriesID: 1 | TotalAchievements: 25

## Achievements
- [4010201] 運命の中（一）: Lv.40の光円錐を1枚保有する
- [4010202] 運命の中（二）: Lv.60の光円錐を1枚保有する
- [4010101] 不滅のアンバー: 開拓者が「存護」の運命に踏み出す
- [4010103] 愛する時間はたっぷりある: Lv.80の光円錐を4枚保有する
```

```text
# I, Trailblazer
SeriesID: 1 | TotalAchievements: 25

## Achievements
- [4010201] Destiny Beckons (I): Possess 1 Lv. 40 Light Cone
- [4010202] Destiny Beckons (II): Possess 1 Lv. 60 Light Cone
- [4010101] Ever-Burning Amber: Tread on the Path of Preservation
- [4010103] Time Enough for Love: Possess 4 Light Cones at Lv. 80
```

#### `output/jp/system_and_ui/tutorials/combat.txt` / `en`（`{LAYOUT_*}` PC 向け変換抜粋）
```text
# チュートリアル：戦闘（抜粋）

## [Group 1102] 行動順
### Page 1 (ID: 110102)
アクションバーには敵と味方の行動順が表示されています。上にいるユニットが先に行動します。

### Page 2 (ID: 110103)
アクションバーをクリックすると、全ユニットの右下に行動値が表示されます。行動値は次の行動までの間隔を示しています。この数値が小さいほど、アクションバーで上に位置します。
```

```text
# Tutorials: Combat (Excerpt)

## [Group 1102] Action Order
### Page 2 (ID: 110103)
Click Action Order to display the action value in the bottom right corner of every target. Action value represents the interval until the next action. The lower the value, the sooner the action will be on the Action Order.
```

### 8.4 アイテム（消耗品）・エネミー（陣営別図鑑）（`items/`, `enemies/`）

#### `output/jp/items/consumables.txt` / `en`（抜粋）
```text
# アイテム：消耗品

## [400006] 奇妙なお菓子 (★1)
サイクロン原理を応用した熟した種子。
口に入れると、種子はポッピングキャンディのように口の上部に跳ね上がる。
跳ねあがった後は落ちてこないので、うつぶせになって食べることが推奨されている。

「人間は、衣住食が満たされると、無茶なことを愛するようになる」
Sources: 「万能合成マシン」 / 自動販売機

## [401025] クラシックスラーダ (★2)
スラーダにとって、クラシックは最高を意味する。スラーダはレシピの変更を3回試みたが、3回とも顧客に激怒され元に戻すことになった。

「二重盲検法を行った結果、7割を超える顧客が新しいレシピとクラシックレシピを区別することができませんでした」
Sources: 「万能合成マシン」 / アンダーソン
```

```text
# Items: Consumables

## [400006] Trick Snack (★1)
A packet of cooked seeds made by utilizing the Vortex Theory.
Eat a handful of them, and they'll launch themselves to the roof of your mouth like popping candy.
Downside is, they'll stay there. It's recommended that you eat them while lying on your stomach.

"People start all sorts of shenanigans when they're fed."
Sources: Omni-Synthesizer / Vending Machine
```

#### `output/jp/enemies/camps/1.txt` / `en`（ヤリーロ-VI カカリア抜粋）
```text
# ヤリーロ-VI
MonsterCampID: 1

## [1004010] カカリア (TemplateID: 1004010)
ベロブルグの守護者、永屹の城・ベロブルグの最高統治者。
カカリアは歴代の守護者より神の権能を引き継いでいるため、戦闘中に氷雪の力で敵を凍結させることができる。

### Skills
- 骨を刺す寒冷 (スキル): 指定した味方単体に氷属性ダメージを与える。
- 長い氷期の兆し (スキル): 「氷刃」を召喚する。
- 無尽なる冬の絶罰 (スキル): 味方全体に大量の氷属性ダメージを与える。
- 永遠に囚われし霜 (スキル): 指定した味方単体に少量の氷属性ダメージを与え、高確率で攻撃を受けた味方を凍結状態にする。
- 雪国の聖者の怒り (スキル): チャージ状態に入り、次の行動の時に味方全体に「無尽なる冬の絶罰」を発動。
```

```text
# Jarilo-VI
MonsterCampID: 1

## [1004010] Cocolia (TemplateID: 1004010)
The Guardian of Belobog, and the indisputable ruler of the Towering Citadel, Belobog.
Cocolia possesses the divine authority passed down through the generations of Guardians, giving her command over ice and snow to freeze her enemies in battle.

### Skills
- Chill of Bone-Piercing Coagulation (Ability): Deals Ice DMG to a single target.
- Omen of Everlasting Freeze (Ability): Summons Ice Edges.
- Punishment of Endless Winter (Ability): Deals massive Ice DMG to all targets.
- Hoarfrost of Eternal Isolation (Ability): Deals minor Ice DMG to a single target, with a high chance to Freeze the target.
- Wrath of Winterland Saints (Ability): Enters the Charging state. The next action casts "Punishment of Endless Winter" on all targets.
```

### 8.5 残余 `TextMap` キャッチオール（取りこぼしゼロ保証）: `system_and_ui/residual_textmap_00`

全16カテゴリの構造化ドキュメントで一度も参照されなかった残余 `TextMap` キー（C# UI コード／Prefab 固定文言、および未解決 `B1` エントリ `38` 件中の固有 `93` キー等）は、`u64 hash64` 昇順で `2,000` キーごとに分割出力する（EN/JP は `21,026` キー → `11` シャード `00..10`・総計 **`5,212`** ドキュメント、CN は `23,367` キー → `12` シャード `00..11`・総計 **`5,213`** ドキュメント）。

#### `output/jp/system_and_ui/residual_textmap_00.txt` / `en`（実測サンプル抜粋）
```text
# 未分類・UIテキスト（シャード 00）
Shard: 00 (2,000 keys/shard, sorted by u64 hash64)

[21234ec4abe2c892] プーマンが飛び込んできた！
[367660a7900f85ac] ログアウト
[9eb1c64a8fb12279] 敵を倒して戦利品を解放しよう
[b745137dc0e90c0f] 建木の新芽を剪定する
[d4dea3669c65567e] この本を
[e24e3bf9950cb14c] 画質
[ec8d04be91c03d35] 飛翔する幣を獲得（#1/#2）
```

```text
# Residual TextMap (Shard 00)
Shard: 00 (2,000 keys/shard, sorted by u64 hash64)

[21234ec4abe2c892] A Trotter has suddenly intruded!
[367660a7900f85ac] Log Out
[9eb1c64a8fb12279] Defeat the formidable foe to unlock the treasure
[b745137dc0e90c0f] Clip Ambrosial Arbor's Bud
[d4dea3669c65567e] This book is dedicated to
[e24e3bf9950cb14c] Graphics Quality
[ec8d04be91c03d35] Obtained Coin(s) of Whimsy (#1/#2)
```

#### `output/jp/system_and_ui/residual_textmap_00.txt.metadata.json`（サンプル7件の実測値、本番シャードは最大 `2,000` 件）
```json
{
  "schema_version": 1,
  "game": "Honkai: Star Rail",
  "game_version": "4.7",
  "design_data_revision": 17377843,
  "language": "jp",
  "category": "system_and_ui",
  "subcategory": "residual_textmap",
  "document_id": "system_and_ui/residual_textmap_00",
  "title": "未分類・UIテキスト（シャード 00）",
  "source_files": [
    "BakedConfig/ExcelOutput/Textmap_jp.bytes"
  ],
  "primary_ids": {
    "shard_index": 0
  },
  "textmap_hash64_count": 7,
  "details": {
    "subsystem": "residual_textmap",
    "shard_index": 0,
    "hash64_range": [
      "21234ec4abe2c892",
      "ec8d04be91c03d35"
    ],
    "entry_count": 7
  }
}
```

---

## 9. 確定済み出力仕様サマリー

ユーザー承認を経た最終出力仕様は以下の通り確定している（詳細は [01-overview-and-architecture.md](./01-overview-and-architecture.md) §6・[02-output-format-and-taxonomy.md](./02-output-format-and-taxonomy.md) 参照）：

1. **プレースホルダ描画（確定既定値）**:
   - `{NICKNAME}` → **既定ではリテラル `{NICKNAME}` をそのまま保持**（`ナナシビト` / `A Nameless` / `无名客` への自動置換なし；`--nickname <TEXT>` で任意置換可）。
   - `{F#...}{M#...}` → 男女両検索可能な `A/B` 併記（例: `どうしたの/んだ？`、`私/俺`、`--gender female|male` で単一化可）。
   - `{RUBY_B#top}base{RUBY_E#}` → **既定ではルビを除去して本文 `base` のみ出力**；CLI `--keep-ruby`（既定 `false`）指定時のみ `base（top）`（`cn,cht,jp`）または `base (top)`（その他言語、例: `約束された勝利の剣（エクスカリバー）`）を保持。
2. **多段階パラメータ展開（確定既定値）**:
   - 光円錐（S1〜S5）: スラッシュ連結インライン表記（例: `30%/38%/45%/53%/60%`）。
   - キャラスキル: **`"50% (Lv.1) -> 100% (Lv.10)"`** 形式（通常攻撃は標準上限 `Lv.6`、全レベル不変の定数パラメータは単一値のまま出力）。
3. **二重対話（`PlayTimeline` `39.50%`）の方針（Option A 確定）**:
   - 第 8 クレート **`crates/hsr-asb`** による `.playable` 直接解析を**既定有効**とし、`58` `.block`（`139.97 MiB` = `0.232%`）の O(1) 部分シーク（`0.90s` コールド / `<20ms` ウォーム）で `TalkSentenceConfig` 厳密帰属率 **`94.11%`**（`234,138/248,808`）・無アンカーグラフ **`431/444`（`97.07%`）** を厳密 `m_Start` 順に復元する。`--no-asb` 指定時または `Asb/` 不在時は `DesignData` 単体モードへ自動フォールバックする。
4. **ファイル粒度・ディレクトリ構造（適正再配置済み）**:
   - 全 16 カテゴリ（`stories/` へ章概要・あらすじ・`PerformanceSkip*`/`PerformanceReplayOverride`/`PerformanceRecallData`/`MainStoryActView`/`StroyLineUIData` を統合、`world/` へ `MappingInfo` FK 結合・`NavMapTab`・`NounAtlas`・`TitanAtlas` 等を統合、`characters/` へ `StoryAtlasTextmap` を統合）および `.txt` + `.txt.metadata.json` の 1:1 ペア出力。
