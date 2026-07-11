# データベース仕様

- エンジン: SQLite（`rusqlite` の `bundled` feature で同梱）
- 既定パス: `~/.local/share/rsstock/rsstock.db`（`$XDG_DATA_HOME` があれば優先）
- マイグレーション: `rusqlite_migration` でバージョン管理。起動時に最新まで自動適用。

## 接続時の PRAGMA

```sql
PRAGMA journal_mode = WAL;    -- 読み書きの並行性向上
PRAGMA foreign_keys = ON;     -- 外部キー制約を有効化
PRAGMA busy_timeout = 5000;   -- ロック競合時の待機（ms）
```

書き込みは単一の writer に集約する（[fetching.md](./fetching.md) の並列モデル参照）。
SQLite は書き込みを直列化するため、取得は並列・保存は逐次（1 トランザクション集約）を基本とする。

## スキーマ

### `feeds` テーブル

feed ファイルの各 feed に対応。取得状況のメタ情報を保持する。

| カラム | 型 | 制約 | 説明 |
|---|---|---|---|
| `id` | INTEGER | PRIMARY KEY AUTOINCREMENT | 内部 ID |
| `name` | TEXT | NOT NULL UNIQUE | feed の `name` |
| `url` | TEXT | NOT NULL | feed URL（最新の設定値で更新） |
| `title` | TEXT | NULL | feed 自身のタイトル（取得結果から） |
| `created_at` | TEXT | NOT NULL | 初回登録時刻（RFC3339 / UTC） |
| `last_fetched_at` | TEXT | NULL | 直近で取得を試みた時刻 |
| `last_status` | TEXT | NULL | 直近結果: `ok` / `error` |
| `last_error` | TEXT | NULL | 直近のエラー内容（`last_status = error` 時） |
| `etag` | TEXT | NULL | 直近 `200` 応答の `ETag`。次回 `update` の `If-None-Match` に使う（[fetching.md](./fetching.md)） |
| `last_modified` | TEXT | NULL | 直近 `200` 応答の `Last-Modified`。次回 `update` の `If-Modified-Since` に使う |

- feed の `name` を論理キーとして upsert する。`name` 一致で既存行を更新、
  なければ挿入。`url` が変わっていれば更新する。
- feed ファイルから削除された feed の行や記事は **自動削除しない**（履歴として保持）。
  将来 `prune` 系コマンドで掃除する余地を残す。

### 保持ポリシー

初版は **無制限に保持** する。`articles` 全体の件数・容量に上限は設けない
（`max_items` は 1 回の `update` で処理するエントリ数の上限であり、DB の総量制限ではない）。
長期運用で DB は単調増加するため、掃除は将来の `prune` 系コマンド
（例: `--older-than` での削除）に委ねる。

### `articles` テーブル

feed の各エントリ（記事）。

| カラム | 型 | 制約 | 説明 |
|---|---|---|---|
| `id` | INTEGER | PRIMARY KEY AUTOINCREMENT | 内部 ID |
| `feed_id` | INTEGER | NOT NULL, FK → `feeds(id)` ON DELETE CASCADE | 所属 feed |
| `guid` | TEXT | NOT NULL | 重複判定キー。下記「重複判定」参照 |
| `title` | TEXT | NULL | 記事タイトル |
| `url` | TEXT | NULL | 記事 URL（link） |
| `author` | TEXT | NULL | 著者 |
| `summary` | TEXT | NULL | feed 記載の要約 / 抜粋 |
| `content` | TEXT | NULL | 記事本文。`update` が feed 同梱の `content` を markup のまま格納。無ければ NULL（表示時は `summary` にフォールバック）。[fetching.md](./fetching.md) |
| `published_at` | TEXT | NULL | 公開日時（RFC3339 / UTC）。無ければ NULL |
| `fetched_at` | TEXT | NOT NULL | この行を保存した時刻（RFC3339 / UTC） |
| `read` | INTEGER | NOT NULL DEFAULT 0 | 既読フラグ（`0` = 未読 / `1` = 既読）。下記「既読 / 未読」参照 |

#### インデックス・制約

```sql
CREATE UNIQUE INDEX idx_articles_dedup ON articles(feed_id, guid);
CREATE INDEX idx_articles_published ON articles(published_at);
CREATE INDEX idx_articles_feed ON articles(feed_id);
```

## 重複判定（dedup）

同一記事を二重保存しないためのキー `guid` を、エントリごとに次の優先順で決定する。

1. feed エントリの id / guid（`feed-rs` の `entry.id`。RSS の `<guid>`、Atom の `<id>`）
2. （1 が空の場合）記事 URL（link）
3. （2 も空の場合）`title` と `published_at` の平文連結 `"{title}|{published_at}"`
   （欠けた要素は空文字列）。ハッシュ化はしない（キーの可読性を優先し、衝突耐性は求めない）。

`(feed_id, guid)` が既存と一致する記事は **挿入しない**（スキップ）。
既存記事の内容更新（記事の編集追従）は初版では行わない＝**新規挿入のみ**。

### 既知の制約

- guid・URL は feed の値を **そのまま** 使う（URL の正規化・トラッキングパラメータ除去は
  初版では行わない）。id / URL が取得のたびに変わる feed では同じ記事が繰り返し
  「新着」と判定され、重複保存されうる。
- id・URL・title・published_at がすべて欠けたエントリは guid が `"|"` に縮退し、
  同一 feed 内の別記事どうしが誤って重複扱いになりうる。
- いずれも初版では許容する（対策＝URL 正規化やフォールバックの安定化は将来の課題）。

## 既読 / 未読

`articles.read` で記事ごとの既読状態を持つ（`0` = 未読 / `1` = 既読）。

- 新規記事を保存するときの初期値は **update 実行開始時に DB が空だったか** で決まる
  （[fetching.md](./fetching.md) の「保存」参照）。
  - articles テーブルが空（全 feed で 0 件）からの初回 update: その回の新着はすべて
    `read = 1`（既読）で保存。初回の一括取り込みで未読が大量に発生するのを防ぐ。
  - 既に 1 件でも記事があれば、新着は `read = 0`（未読）で保存。
- `show <ID>` で記事を表示すると、その記事を `read = 1` に更新する（一度でも開けば既読）。
- `list --unread` で未読（`read = 0`）のみを絞り込める（[cli.md](./cli.md)）。

## 日時の扱い

- すべて UTC に正規化した **RFC3339 文字列**（例: `2026-06-25T12:34:56Z`）で保存。
  → SQLite CLI で可読、文字列ソートで時系列順になる。
- feed に公開日時が無い記事は `published_at = NULL`。一覧の並びは
  `published_at` 降順、NULL は `fetched_at` で代替（[cli.md](./cli.md)）。

## マイグレーション方針

- `rusqlite_migration` の `Migrations` にバージョン順の SQL を定義。
- スキーマ変更は必ず新しいマイグレーションを追加する（既存を書き換えない）。
- `user_version` を `rusqlite_migration` が管理する。
