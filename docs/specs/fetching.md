# 取得・並列処理

`rsstock update`（feed の更新）の内部挙動を定義する。`update` は feed の XML を
取得してパースし、feed が同梱するテキストだけを保存する。記事ページ（link 先）への
HTTP アクセスは行わない。

## `update` の全体フロー

```
1. 設定（config.toml ＋ feed ファイル群）を読み込み・検証（configuration.md）
2. DB を開きマイグレーション適用（database.md）
3. 対象 feed を決定（--feed / enabled で絞り込み）
4. feed を並列取得・パース            ── 並列（concurrency 上限・ホスト単位スロットル）
5. 各 feed のエントリから新着を判定    ── DB の dedup キーで照合
6. 新着エントリのメタデータと feed 同梱テキストを列に割り当て（下記「列の割り当て」）
7. 取得結果を 1 トランザクションで保存   ── 単一 writer（逐次）
8. feeds.last_* を更新し、サマリを出力
```

**`update` は記事ページ（link 先）の本文取得を行わない。** 取得するのは feed の
XML だけで、記事本文は feed が同梱していればそれを格納する（下記「列の割り当て」）。

### 列の割り当て（手順 6）

feed をパースした時点で手元にあるテキストを、DB の列へ次のように割り当てる。

- `summary` 列 ← エントリの `description` / `summary`（feed-rs の `entry.summary`）。
- `content` 列 ← エントリの `content`（RSS `<content:encoded>` / Atom `<content>`、
  feed-rs の `entry.content`）。**feed が同梱していれば markup のまま「そのまま」格納**する。
- feed に `content` が無ければ `content` 列は NULL のまま（何もしない）。表示時は
  `summary` にフォールバックする（[cli.md](./cli.md) の `show`）。

## 並列モデル

並列するのは `update` の feed 取得（手順 4）。

- 非同期ランタイムは `tokio`。HTTP は `reqwest`（単一 `Client` を共有 = コネクション再利用）。
- 同時実行数は `tokio::sync::Semaphore` で `settings.concurrency`（既定 8）に制限する。
- **ホスト単位のスロットル**: 全体の `concurrency` に加え、**同一ホスト**への feed 取得を
  `settings.per_host_concurrency`（既定 2）の同時数に制限し、連続するリクエストの開始間隔を
  `settings.per_host_interval_ms`（既定 1000ms ≒ 1 req/s、下限 250ms）以上空ける。
  - 同一ホストに多数の feed を登録していると、無制限だと一気に叩いて `429 Too Many
    Requests` を招く。これを予防する礼儀的なレート制限。ホストは URL の権限部で判定する。
- **DB 書き込みは並列化しない。** 取得タスクはメモリ上に結果を集め、保存は
  単一トランザクションでまとめて行う（SQLite の書き込み直列化特性に合わせる）。
  - 記事数が多い場合に備え、一定件数ごとにコミットするバッチ保存も許容。

## HTTP リクエスト共通仕様

- User-Agent: `rsstock/<version> (app_repo:<プロジェクト URL>; user_contact:<連絡先>)` の固定形式
  （RFC 9110 §10.1.5 準拠。URL/連絡先は product-version の token になり得ないため comment に置く）。
  プロジェクト URL を載せ、過剰アクセス時に運営者が識別・連絡できるようにする（礼儀）。
  ユーザーが設定できるのは `settings.user_contact`（連絡先欄）のみで、未設定なら `user_contact:`
  欄は省略する。連絡先はコメント/ヘッダを壊さないようサニタイズする。
- タイムアウト: `settings.timeout_secs`（既定 30 秒）。接続・読み取りに適用。
- リダイレクト: 追従（上限あり、例: 10 回）。
- 圧縮: gzip / br を許可。
- 失敗時リトライ: 初版は **リトライしない**（失敗は記録して次回の `update` に委ねる）。
- 文字コード: HTTP ヘッダ / HTML メタの charset を尊重し UTF-8 へデコード。
- **条件付き GET**: 前回保存した検証子があれば、`ETag` を `If-None-Match`、
  `Last-Modified` を `If-Modified-Since` で送る。変わっていない feed の再ダウンロードと負荷を
  減らす（`429` 予防にも効く）。

## feed の取得とパース（手順 4–5）

1. feed URL を条件付き GET（上記）。`304 Not Modified` なら **変化なし** として扱い、
   パースも記事更新もしない（その feed は `0 new`・`ok`、検証子は据え置き）。
   HTTP エラー（4xx/5xx）・タイムアウト・接続失敗はその feed を `error` として記録し、
   他 feed の処理は継続。
2. `200` のときレスポンスの `ETag` / `Last-Modified` を `feeds` に保存し（次回の条件付き
   GET に使う）、本文（バイト列）を `feed-rs` でパース。RSS / Atom を自動判別。
   - パース失敗もその feed の `error` として扱う。
3. パース結果のタイトルを `feeds.title` に反映。
4. **件数の絞り込み**: `max_items`（`settings.max_items`、`--max-items` で上書き。
   既定 20、`0` で無制限）が有効なら、feed の **先頭から `max_items` 件** だけを以降の
   処理対象にする。feed は新しい順を前提とし、dedup の **前** に切り詰めるため、1 feed が
   生む新着・本文取得リクエストは最大 `max_items` 件に収まる（サイトによって feed が長く、
   初回取得で大量のリクエストが飛ぶのを抑える）。
5. 各エントリについて dedup キー（[database.md](./database.md)）を算出し、
   `(feed_id, guid)` が既存にあれば **skipped**、なければ **新着** とする。
6. 新着エントリからメタデータ（title / url / author / summary / published_at）を抽出し、
   「列の割り当て」に従って `summary` / `content` を決める。
   - `published_at` は UTC・RFC3339 に正規化。日時欠落時は NULL。

## 保存（手順 7–8）

- 新着記事を `articles` に挿入。`UNIQUE(feed_id, guid)` 違反は無視（並行実行や
  feed 内重複に対する安全網）。
- 新規記事の既読フラグ（`read`）は、**update 実行開始時に articles テーブルが空だったか**
  で決める（[database.md](./database.md) の「既読 / 未読」）。
  - 空（全 feed で 0 件）なら、その回の新着はすべて `read = 1`（既読）。
  - 1 件でもあれば、新着は `read = 0`（未読）。
  - 判定は実行開始時点の状態で固定し、その update 内の挿入順には依存しない。
- 各 feed の `last_fetched_at` / `last_status` / `last_error` を更新。
- すべて単一トランザクション（または件数バッチ）でコミット。

## エラー処理・部分的失敗

- feed 単位の失敗は当該 feed のみ `error` 記録し、処理を継続。
- 終了コードは結果に応じて決定（[cli.md](./cli.md) の「終了コード」）:
  - 全 feed 成功 → `0`
  - 一部の feed 失敗 → `2`
  - 全 feed 失敗 → `3`

## 礼儀・安全面

- 同一ホストへの過剰アクセスを避けるため、`concurrency` に加えてホスト単位の
  レート制限（`per_host_concurrency` / `per_host_interval_ms`）を適用する（上記「並列モデル」）。
- `429 Too Many Requests` への能動的なリトライ・`Retry-After` 待ちは行わない（HTTP 共通仕様の
  とおり初版はリトライしない）。当該リクエストは失敗として記録し、次回の `update` に委ねる。
  スロットルは 429 を**事前に避ける**ための予防策。
- **ホスト単位のサーキットブレーカー**: `update` で、ある feed の取得が `429` を返したら、その
  ホストを実行中ずっと「停止」扱いにし、**同じホストの残り feed は取得せずスキップ**する
  （Zenn のように 1 ホストへ多数の feed を登録しているケースの 429 連鎖を防ぐ）。
  - 停止後のスキップは当該 feed の `error` として記録する。`Retry-After` 待ちや再開はしない。
  - 既に送信済み（acquire 通過済み）のリクエストは止められないため、停止は**以降の acquire**に
    対して効く。
- **ダウンロードサイズの上限**: feed 応答の本文（解凍後）には固定の上限を設け、超過した応答は
  その feed の `error` として扱う（ダウンロードし切らずに打ち切る）。巨大 feed や gzip/br の
  伸張爆弾によるクライアント側 OOM を防ぐ自衛策。上限は設定不要の安全ネット（実装定数）。
- **リダイレクトとホスト単位スロットルの関係**（既知の制約）: スロットルは**元 URL のホスト**で
  判定するため、リダイレクトで別ホストへ飛ぶと転送先はそのホストのレート制御を受けない。
  実害は小さいが、リダイレクトが多い feed では認識しておく。
- `robots.txt` の尊重は初版では行わない（ユーザーが明示的に登録した feed が対象のため）。
  必要なら設定で有効化できるよう拡張余地を残す。
