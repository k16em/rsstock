# CLI 仕様

コマンド名: `rsstock`。引数解析は `clap`（derive）を用いる。

```
rsstock <COMMAND> [OPTIONS]
```

## グローバルオプション

すべてのサブコマンドで利用可能。

| オプション | 説明 |
|---|---|
| `--config <PATH>` | 設定ディレクトリ（または単一ファイル）のパスを上書き（[configuration.md](./configuration.md)） |
| `--db <PATH>` | データベースのパスを上書き |
| `-v`, `--verbose` | ログを詳細化（`-vv` でさらに詳細） |
| `-q`, `--quiet` | 進捗・警告を抑制（エラーは出す） |
| `-h`, `--help` / `-V`, `--version` | ヘルプ / バージョン |

## サブコマンド

### `rsstock init`

設定ディレクトリ・データディレクトリを作成し、設定の雛形と空の DB を用意する。

- ディレクトリ指定（既定）: `config.toml`（`[settings]` 雛形）と `feed.toml`（`--feed feed`
  で対象になる feed ファイルの雛形）を生成。単一ファイル指定（`--config <FILE>`）はそのファイルに
  `[settings]` ＋ feed 雛形を生成（[configuration.md](./configuration.md)）。
- 既存ファイルは上書きしない（存在すればスキップして通知）。
- DB が無ければ作成しマイグレーションを適用。
- 出力: 生成 / 既存のパスを表示。

### `rsstock update`

設定の feed を取得し、新着記事を DB に保存する。保存するのは feed の XML に含まれる
テキストだけで、記事ページ（link 先）へは HTTP アクセスしない。詳細は
[fetching.md](./fetching.md)。

| オプション | 説明 |
|---|---|
| `--feed <NAME>` | 指定した **feed ファイル**（ファイル名 = stem）の feed のみ取得（複数指定可）。無指定なら全 feed ファイルが対象 |
| `--concurrency <N>` | 同時実行数を上書き（`settings.concurrency` より優先） |
| `--max-items <N>` | 1 feed あたり処理するエントリ数の上限を上書き（`settings.max_items` より優先）。1〜50 に丸める |

- 進捗として、取得を開始した feed 名を **標準エラー** に出す（例: `updating: <NAME>`）。
  標準出力（サマリ）を汚さないため stderr に出し、`--quiet` で抑制する。
- 標準出力（`--quiet` 時を除く）に **サマリ** を出す。例:

  ```
  My Feed        : 3 new, 0 skipped (ok)
  Another Feed   : 0 new, 12 skipped (ok)
  Broken Feed    : error - request timed out
  ---
  2/3 feeds ok, 3 new articles
  ```

- 1 つの feed が失敗しても他は継続する（部分的失敗を許容）。
- 終了コードは下記「終了コード」を参照。

### `rsstock list`

保存済み記事の **一覧** をプレーンテキストで標準出力へ出す。

| オプション | 既定 | 説明 |
|---|---|---|
| `--feed <NAME>` | 全 feed | 指定した **feed ファイル**（ファイル名 = stem）に属する feed の記事のみ表示。無指定なら全 feed |
| `--limit <N>` | `20` | 最大件数。1〜1000 に丸める |
| `--since <DATE>` | なし | `YYYY-MM-DD` 以降に絞る（`published_at` 基準。無い記事は `fetched_at` で代替＝一覧の並び順と同じ基準） |
| `--unread` | 全件 | 未読（`read = 0`）の記事のみに絞る |
| `--read` | 全件 | 既読（`read = 1`）の記事のみに絞る（`--unread` と排他） |
| `--sort <KEY>` | `published` | 並び替えキー: `published`（既定）/ `id` / `fetched`（取得日 `fetched_at`） |
| `--reverse` | 新しい順 | 指定で並び順を反転 |

並び順: `--sort` のキーで降順（既定）。`--reverse` で昇順に反転する。
同値の場合は `id` を二次キーにする。

- `published`: `published_at` 降順（NULL は `fetched_at` で代替）。
- `id`: `articles.id` 降順。
- `fetched`: 取得日時 `fetched_at` 降順。

出力フォーマット（1 記事 1 ブロック、タブ区切りではなく可読重視の行形式）:

```
* [42] 2026-06-25  My Feed
       Example unread title
       https://example.com/posts/unread-article
  [41] 2026-06-24  My Feed
       Example read title
       https://example.com/posts/read-article
```

- 先頭の `*` は **未読**マーカー。既読の記事は空白でそろえる（`[id]` の桁を合わせる）。
- 続く `[42]` は `articles.id`（`show` で参照する）。
- 日付は `published_at`（無ければ `fetched_at` を `~` 付きで表示）。
- パイプ前提のため ANSI 色は付けない（端末判定で色付けする場合も `--quiet` や非 TTY では無効）。

### `rsstock show <ID>`

指定 `ID`（`articles.id`）の記事 **本文** をプレーンテキストで標準出力へ出す。
存在する記事を表示したら、その記事を **既読**（`read = 1`）に更新する（`--json` でも同様）。

| オプション | 説明 |
|---|---|
| `--json` / `-j` | 記事を JSON で出力する |
| `--short` | `--json` と併用。本文（`content`）が 400 文字を超える場合、先頭 400 文字に切り詰める |

```
Title : Example article title
Feed  : My Feed
URL   : https://example.com/posts/example-article
Date  : 2026-06-25T09:00:00Z

<本文（content）。未取得なら summary をフォールバック表示>
```

- `content` が NULL（feed が本文を同梱していない）の場合は `summary` を
  フォールバック表示する（注記は出さない）。
- 存在しない ID はエラー終了。
- `--json` / `-j` 指定時は、整形済み JSON を標準出力へ出す（テキスト整形・フォールバックは
  行わず、値をそのまま含める）。キー: `id` / `title` / `feed` / `url` / `published_at` /
  `fetched_at` / `read` / `summary` / `content`。
  - `read` は既読フラグ（真偽値）。既読更新はこの JSON 出力後の状態を表す（＝常に `true`）。
  - `--short` 指定時は `content` が 400 文字（Unicode スカラー値）を超える場合のみ先頭
    400 文字に切り詰める。省略記号などは付けず切り詰めるだけ。`summary` 等は変更しない。
    `--json` を伴わない `--short` はエラー。

### `rsstock show unread`

未読（`read = 0`）の記事の **本文** を、公開日時（`published_at`）の昇順（古い順、
NULL は `fetched_at` で代替）でまとめて標準出力へ出す。未読の積み残しを順に読むための
サブコマンド。

| オプション | 説明 |
|---|---|
| `--json` / `-j` | 記事の配列を JSON で出力する |
| `--short` | `--json` と併用。各記事の本文（`content`）が 400 文字を超える場合、先頭 400 文字に切り詰める |

- 表示した記事は `show <ID>` と同じく **既読**（`read = 1`）に更新する（一度読んだら未読から外れる）。
- テキスト出力は `show <ID>` と同じ記事ブロックを、記事間を区切り線で区切って並べる。
- `--json` / `-j` 指定時は、`show <ID>` と同じキーのオブジェクトを要素とする **配列** を出力する
  （`read` は出力後の状態 = すべて `true`）。未読が無ければ空配列 `[]`。
- 未読が無い場合、テキスト出力では標準エラーにその旨を出し、標準出力には何も出さない。

### `rsstock feeds`

設定に定義された feed（全 feed ファイル）と DB 上の取得状況を一覧表示する。

| オプション | 既定 | 説明 |
|---|---|---|
| `--sort <KEY>` | 設定順 | 並び替えキー: `id` / `articles`（記事数）/ `fetched`（取得日 `last_fetched_at`）/ `file`（feed ファイル名） |
| `--reverse` | 昇順 | 指定で並び順を反転 |

```
ID  NAME            FILE   ARTICLES  LAST_FETCH            STATUS
1   Rust Blog       blog   128       2026-06-25T09:10:00Z  ok
2   Example News    news   340       2026-06-25T09:10:02Z  ok
-   Broken Feed     news   0         -                     error
```

- 先頭の `ID` は `feeds.id`（内部 ID）。まだ一度も取得していない feed は DB 行が無いため `-`。
- `FILE` は feed が定義されている feed ファイル名（拡張子なし、`--feed` で指定する値と同じ）。
- `--sort` 省略時は設定の定義順（feed ファイル名順 → ファイル内の記述順）。指定時はそのキーの昇順で並べ、`--reverse`
  で降順に反転する。値が無い行（未取得 = `id` / `last_fetched_at` が空）は末尾にまとめる。`file` は
  ファイル名の昇順で並べ、同一ファイル内は設定の記述順を保つ。

### `rsstock skill install` / `rsstock skill uninstall`

`install` は AI エージェント向けの利用ガイド（`SKILL.md`）を
`~/.agents/skills/rsstock/SKILL.md` に書き出す。`SKILL.md` はバイナリに埋め込まれており
（リポジトリの `skill/SKILL.md`）、既存ファイルがあれば上書きする。

`uninstall` は同じパスのファイルを削除し、空になった `rsstock/` ディレクトリも片付ける。
未インストールの場合もエラーにはせず、その旨を表示する。

いずれも結果（出力先 / 削除の有無）を表示する。`skill` はサブコマンドを取るグループ。

## 終了コード

| コード | 意味 |
|---|---|
| `0` | 正常終了（`update` は全 feed 成功、または新着 0 でも成功扱い） |
| `1` | 一般エラー（設定不正、DB エラー、`show` の ID 不在など） |
| `2` | `update` で **一部の** feed が失敗（部分的失敗） |
| `3` | `update` で **すべての** feed が失敗 |

## 標準出力 / 標準エラーの方針

- **標準出力**: ユーザーが消費するデータ（`list` / `show` の内容、`update` のサマリ）。
- **標準エラー**: 進捗・警告・ログ・エラーメッセージ。
- パイプ利用を想定し、`list` / `show` の本体出力に余計な装飾を混ぜない。

### 制御文字のサニタイズ（テキスト出力）

feed 由来のテキスト（`title` / `url` / `summary` / `content`）は第三者が管理する
未検証データであり、ANSI エスケープ等の制御文字で端末表示を改ざんできる
（ターミナルインジェクション）。`list` / `show` のテキスト出力では次のように無害化する。

- 本文（`content` / `summary`）: 改行（LF）とタブは保持し、それ以外の制御文字
  （C0 制御・C1 制御・DEL。単独の CR を含む）は除去する。
- 1 行フィールド（`list` の各行、`show` のヘッダの `Title` / `URL`）: 上記に加えて
  改行・タブも空白 1 個に置換し、1 行に収める。
- `--json` 出力は機械可読出力としてサニタイズせず値をそのまま含める（`show` の
  「値をそのまま含める」方針）。JSON の文字列エスケープで C0 制御文字は `\uXXXX` に
  エスケープされるが、**DEL（U+007F）と C1（U+0080–U+009F）は生のまま出力される**点に
  注意。JSON 出力を端末へ直接表示する用途は想定しない（表示にはテキスト出力を使う）。
