# アーキテクチャ

## クレート構成

テスト容易性のため **lib + bin** に分ける。結合テスト（`tests/`）は `rsstock::` 経由で
ライブラリ API を参照する。

| モジュール | 役割 |
|---|---|
| `main.rs` | エントリポイント。CLI をパースして `rsstock::run` を呼ぶ。 |
| `lib.rs` | クレートルート。`run` / `init_tracing` と全モジュールを公開。 |
| `cli.rs` | clap によるコマンド・引数定義。 |
| `config.rs` | `feed.toml` の読み込みと検証。 |
| `paths.rs` | XDG ベースのパス解決。 |
| `db.rs` | rusqlite 接続、マイグレーション、クエリ、行モデル。 |
| `fetch.rs` | 取得パイプライン（feed 取得 → dedup → 保存）。 |
| `feedmap.rs` | IO を持たない純粋ロジック（guid 導出・URL 選択・終了コード判定）。 |
| `output.rs` | 各コマンドの標準出力整形。 |

## テストの配置

- 純粋ロジックのユニットテストは各モジュール内の `#[cfg(test)]`。
- IO 配線の結合テストは `tests/`（`wiremock` + `tempfile`）。
- 詳細は `testing.md`。

## 並行・データの流れ（fetch）

仕様 `docs/specs/fetching.md` の通り、フェーズを分ける。

1. **取得（非同期・並列）**: feed の HTTP は `tokio` + `reqwest`。同時実行数は `buffer_unordered` で `concurrency` に制限する。
2. **保存（同期・単一 writer）**: DB 書き込みは並列化しない。取得結果をメモリに集め、1 トランザクションでまとめて書く。SQLite の書き込み直列化に合わせる。
