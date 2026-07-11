# 採用クレートと制約

## 方針

- **システムライブラリへの依存を避ける**。配布を簡単にするため、ピュア Rust か同梱（vendored）で完結させる。
  - TLS は `rustls`（OpenSSL に依存しない）。
  - SQLite は `rusqlite` の `bundled` feature（C を同梱）。
- クレートのバージョンは固定しすぎず、追加時に最新の互換版を取る。

## 主要クレート

| 用途 | クレート |
|---|---|
| CLI | `clap`（derive） |
| 非同期ランタイム | `tokio` |
| HTTP | `reqwest`（`rustls`, gzip/brotli） |
| feed パース | `feed-rs`（RSS/Atom 両対応） |
| DB | `rusqlite`（`bundled`）+ `rusqlite_migration` |
| 設定 | `serde` + `toml` |
| パス | `directories`（XDG 準拠） |
| 日時 | `chrono` |
| エラー | `anyhow` / `thiserror` |
| ログ | `tracing` / `tracing-subscriber` |

## 既知の制約（重要）

- `rusqlite::Connection` は `!Send` 前提で単一スレッドから使う。非同期タスク間で共有しない。書き込みは単一 writer に集約する。

## クレート調査の作法

- **ソースを直接漁らない。** API を確認するときは `cargo doc -p <crate> --no-deps` を生成して参照する。
- それでも分からなければ、シグネチャを仮定して実装し、コンパイラの型エラーで確証を得る。
