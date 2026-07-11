# 設定ファイル

取得対象の feed と動作設定は、**設定ディレクトリ**に置いた複数の TOML ファイルで記述する。

- 既定パス: `~/.config/rsstock/`（`$XDG_CONFIG_HOME` があれば優先）
- 文字コード: UTF-8
- ユーザーが手で編集する。`rsstock` はこれらを **読み取り専用** で扱う。

## ファイル構成

設定ディレクトリ直下（再帰しない）の `*.toml` を読み込む。役割はファイル名で決まる。

| ファイル | 役割 |
|---|---|
| `config.toml` | 動作設定 `[settings]` を置く予約ファイル。feed は書かない。 |
| その他の `*.toml` | **feed ファイル**。中身は `[[feeds]]`。ファイル名（拡張子を除いた stem）が、`update` / `list` の `--feed` で指定する名前になる。 |

- 例: `~/.config/rsstock/blog.toml` と `technews.toml` のように、用途ごとに feed を
  分けて置ける。`--feed blog` で blog.toml の feed だけを対象にできる（[cli.md](./cli.md)）。
- feed をどのファイルに置くかは自由（1 ファイルに複数の feed を書いてよい）。
- `config.toml` は feed ファイルとして扱わない（予約名）。
- feed の `name` は **全 feed ファイル横断で一意**であること（DB 識別子になるため）。

```
~/.config/rsstock/
├── config.toml      # [settings]（任意）
├── blog.toml        # --feed blog で対象になる
└── technews.toml    # --feed technews で対象になる
```

### `config.toml`

```toml
[settings]
concurrency   = 8     # feed 取得の同時実行数（既定: 8）
per_host_concurrency = 2    # 同一ホストへの同時リクエスト上限（既定 = 下限: 2）
per_host_interval_ms = 1000 # 同一ホストへのリクエスト最小間隔ミリ秒（既定: 1000、下限: 250）
timeout_secs  = 30    # 1 リクエストのタイムアウト秒（既定: 30、上限: 300）
max_items     = 20    # 1 feed あたり処理するエントリ数の上限（既定: 20、1〜50）
user_contact  = "you@example.com"  # 任意。UA の連絡先欄に入る（UA の他の部分は固定）
```

- `config.toml` が無ければ `[settings]` はすべて既定値。
- `config.toml` 以外のファイルに書いた `[settings]` は無視する（設定は `config.toml` に集約）。

### feed ファイル（例: `blog.toml`）

```toml
[[feeds]]
name = "My Feed"
url  = "https://example.com/feed.xml"

[[feeds]]
name    = "Another Feed"
url     = "https://example.org/atom.xml"
enabled = true                 # 任意。false でこの feed をスキップ（既定: true）
```

## フィールド定義

### `[settings]`（`config.toml` 内、任意）

| キー | 型 | 必須 | 既定 | 説明 |
|---|---|---|---|---|
| `concurrency` | integer | 任意 | `8` | 同時に走らせる取得タスク数の上限（全体）。**1〜64**。大きな値は多数のホストへ同時に負荷をかけるため既定の 8〜16 程度を推奨。 |
| `per_host_concurrency` | integer | 任意 | `2` | **同一ホスト**への同時リクエスト数の上限。**2〜16**（既定が下限）。`concurrency` に加えて適用し、1 サイトへ一気に叩いて 429 を招くのを防ぐ（[fetching.md](./fetching.md)）。 |
| `per_host_interval_ms` | integer | 任意 | `1000` | 同一ホストへの連続リクエストの最小間隔（ミリ秒）。既定 1000（≒ 1 req/s）。**250 以上**。 |
| `timeout_secs` | integer | 任意 | `30` | HTTP リクエスト 1 件あたりのタイムアウト秒。**1〜300**。 |
| `max_items` | integer | 任意 | `20` | 1 feed あたり処理するエントリ数の上限（feed の先頭＝新しい方から数える）。**1〜50**。サイトによって feed が長く、初回取得で大量の記事が入るのを抑える（[fetching.md](./fetching.md)）。 |
| `user_contact` | string | 任意 | なし | User-Agent に載せる連絡先（メール / URL）。UA は `rsstock/<version> (app_repo:<プロジェクト URL>; user_contact:<連絡先>)` の固定形式で、ユーザーが変えられるのは**この連絡先欄のみ**。未設定なら `user_contact:` 欄は省略される。連絡先はコメントを壊さないようサニタイズされる（`(` `)` `\`・制御文字を除去）。RFC 9110 §10.1.5 準拠（URL/連絡先は product-version の token になり得ないため comment 内に置く）。 |

### `[[feeds]]`（feed ファイル内、全体で 1 件以上必須）

| キー | 型 | 必須 | 既定 | 説明 |
|---|---|---|---|---|
| `name` | string | **必須** | — | feed の表示名。DB 上の識別にも使う。**全 feed ファイル横断で一意**。 |
| `url` | string | **必須** | — | RSS / Atom の URL。`http` / `https` のみ許可。**全 feed ファイル横断で重複不可**（同一 URL の二重取得を防ぐ）。 |
| `enabled` | bool | 任意 | `true` | `false` の feed は取得対象から除外。 |

- feed がどのファイルに属するかは TOML のフィールドではなく、**置かれているファイル名**で決まる。

## `--config` の指定（ディレクトリ / 単一ファイル）

`--config <PATH>`（[cli.md](./cli.md)）はディレクトリでもファイルでも受け付ける。

- **ディレクトリ**（既定もこれ）: 上記ルールで `config.toml` ＋ feed ファイルを読む。
- **単一ファイル**: その 1 ファイルだけを読む。`[settings]` と `[[feeds]]` の両方を解釈し、
  `--feed` 名はそのファイルの stem。1 ファイルだけを手軽に扱いたいとき・動作確認用。

## バリデーション

設定読み込み時に以下を検証し、違反があれば **何も取得せずエラー終了**（終了コードは
[cli.md](./cli.md) 参照）。

1. 設定パスが存在しない / 読み取れない → エラー（`init` での雛形生成を案内）。
2. TOML としてパースできない → ファイル名・行番号付きでエラー。
3. feed が全体で 0 件 → エラー。
4. `name` または `url` が欠落・空文字 → エラー。
5. `name` が重複（ファイル横断）→ エラー（重複した名前を表示）。
6. `url` が重複（ファイル横断、文字列の完全一致）→ エラー（重複した URL を表示）。
   同じ feed を別名で二重登録すると `update` のたびに同一 URL へ 2 回リクエストが飛び、
   記事も二重保存されるため（配信サイトへの無用な負荷の予防）。
7. `url` のスキームが `http` / `https` 以外 → エラー。
8. 各数値設定が範囲外 → エラー（礼儀的レート制限の下限を割らせず、上限で誤設定を防ぐ）。
   - `concurrency`: 1〜64（下限を割る／上限を超える）
   - `per_host_concurrency`: 2〜16
   - `per_host_interval_ms`: 250 以上
   - `timeout_secs`: 1〜300
   - `max_items`: 1〜50

## 雛形生成

`rsstock init`（[cli.md](./cli.md)）で設定ディレクトリと雛形を生成する（既存ファイルは上書きしない）。

- ディレクトリ指定（既定）: `config.toml`（`[settings]` 雛形）と `feed.toml`（`--feed feed`
  で対象になる feed ファイルのコメント付き雛形）を生成。
- 単一ファイル指定（`--config <FILE>`）: その 1 ファイルに `[settings]` ＋ コメント feed の
  雛形を生成。
