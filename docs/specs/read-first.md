# rsstock 仕様書

`rsstock` は、登録した RSS / Atom feed を取得し、各記事のメタデータと feed 同梱の本文を
ローカルの SQLite データベースに保存する CLI アプリケーションです。保存した記事は
プレーンテキストとして標準出力へ出力します。

## ドキュメント構成

| ファイル | 内容 |
|---|---|
| [read-first.md](./read-first.md) | 概要・ゴール・技術スタック（本書） |
| [configuration.md](./configuration.md) | 設定ディレクトリ（`config.toml` ＋ feed ファイル群）の仕様 |
| [database.md](./database.md) | SQLite スキーマとデータ保存の仕様 |
| [cli.md](./cli.md) | サブコマンドと標準出力フォーマット |
| [fetching.md](./fetching.md) | 取得・並列処理・エラー処理の挙動 |

## ゴール

- `~/.config/rsstock/` に置いた feed ファイル群の feed を取得する。
- 各記事のメタデータ（タイトル・URL・公開日時など）と、feed が同梱する本文を
  `~/.local/share/rsstock/rsstock.db`（SQLite）に保存する。
- 取得済みの記事をプレーンテキストで標準出力へ出力する（一覧・本文表示）。
- 同じ記事を重複保存しない（再取得しても新着のみ追加）。
- feed 単位の取得失敗が全体を止めないこと（部分的失敗の許容）。
- 既読 / 未読を管理する。`show` で開いた記事を既読にし、未読のみ一覧で絞り込める
  （[cli.md](./cli.md) / [database.md](./database.md)）。

## 非ゴール（初版では扱わない）

- お気に入り、タグ付け。
- インタラクティブな TUI / 対話的閲覧。
- feed の追加・削除をコマンドから行う編集機能（設定はユーザーが feed ファイルを直接編集）。
- スケジューラ常駐（定期実行は cron / systemd timer 等の外部機構に委ねる）。
- 全文検索（将来的な拡張候補）。

## 用語

- **feed**: feed ファイル（[configuration.md](./configuration.md)）に登録された RSS / Atom の配信元。
- **entry / article（記事）**: feed に含まれる各エントリ。DB 上は `articles` テーブル。
- **本文（content）**: feed の `content` 要素（RSS `<content:encoded>` / Atom `<content>`）に
  同梱された本文。summary（description / summary）とは区別する（[fetching.md](./fetching.md) 参照）。

## 技術スタック

| 領域 | クレート | 備考 |
|---|---|---|
| CLI 引数 | `clap`（derive） | サブコマンド構成 |
| 非同期ランタイム | `tokio` | feed / 記事の並列取得 |
| HTTP クライアント | `reqwest`（`rustls`） | 並列取得・タイムアウト・リダイレクト。TLS は rustls |
| feed パース | `feed-rs` | RSS / Atom を統一的に扱う |
| DB | `rusqlite`（`bundled`） | SQLite を同梱、システム依存なし |
| マイグレーション | `rusqlite_migration` | スキーマ初期化・更新 |
| 設定読み込み | `serde` + `toml` | 設定 TOML（`config.toml` ＋ feed ファイル群）のデシリアライズ |
| パス解決 | `directories` | XDG ベースディレクトリ準拠 |
| 日時 | `chrono` | RFC3339 への正規化 |
| エラー | `anyhow`（アプリ）+ `thiserror`（ライブラリ層） | |
| ログ | `tracing` + `tracing-subscriber` | `-v` で詳細出力 |

## ディレクトリとパス

XDG Base Directory に準拠し、環境変数があればそれを優先する。

| 用途 | 既定パス | 上書きする環境変数 |
|---|---|---|
| 設定ディレクトリ | `~/.config/rsstock/`（`config.toml` ＋ feed ファイル群） | `$XDG_CONFIG_HOME/rsstock/` |
| データベース | `~/.local/share/rsstock/rsstock.db` | `$XDG_DATA_HOME/rsstock/rsstock.db` |

- ディレクトリが存在しない場合は自動作成する。
- 上記パスは CLI フラグ `--config` / `--db` で上書きできる（[cli.md](./cli.md)）。
