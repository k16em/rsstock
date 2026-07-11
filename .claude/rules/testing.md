# テスト戦略

## 何をどこでテストするか

- **純粋ロジック**（`feedmap.rs` の guid 導出・URL 選択・終了コード判定など）は、`#[cfg(test)]` のユニットテストで網羅する。境界・フォールバックの各分岐を 1 テストずつ書く。
- **IO 配線**（HTTP 取得、SQLite 保存の結合）は、ユニットテストではなくモック HTTP やローカル DB を用いた結合テスト、または手動の実行確認でカバーする。
- テストしづらい箇所が出たら、まず純粋関数に切り出してテスト可能にする（`workflow.md` の TDD 参照）。

## 実行

```sh
cargo test         # 全テスト
cargo clippy       # lint。警告ゼロを維持する
cargo fmt --check  # フォーマット検査（rustfmt を採用。差分ゼロを維持する）
```

## 静的解析（Semgrep / pre-commit）

- Semgrep と pre-commit は **mise** で管理（`mise.toml` にバージョン固定）。
- ルールは**レジストリのみ**（`p/rust`）。`.pre-commit-config.yaml` の `repo: local`
  フックが、mise が PATH に通す `semgrep` バイナリをそのまま呼ぶ。
- `git commit` 時に、ステージした `.rs` ファイルへ自動実行される（findings があると失敗）。

初回セットアップ / 手動実行:

```sh
mise install                       # mise.toml のツールを入れる
pre-commit install                 # git hook を設置
pre-commit run semgrep --all-files # 手動で全体に実行
```

- フック実行時に `semgrep` を解決できるよう、シェルで mise が有効化されていること。
- ルールを足したいときは `.pre-commit-config.yaml` の entry に `--config p/<name>` を追加。

- 新しい振る舞いは**テストを先に**追加し、`cargo test` の失敗（Red）を確認してから実装する。
- CI 的なゲートとして、コミット前に `cargo test`・`cargo clippy`（警告なし）・
  `cargo fmt --check`（差分なし）を通す。

## 手動確認

- 手動での動作確認はユーザーに委ねる。実在フィードへアクセスする確認を Claude が勝手に実行せず、ユーザーに実行を依頼する。
- 依頼時は、本物のパス（`~/.config`, `~/.local/share`）を汚さないよう一時ディレクトリ（`--config` / `--db`）を使うテンプレートを渡す。

```sh
TMP=$(mktemp -d)
cargo run -- --config "$TMP/feed.toml" --db "$TMP/rsstock.db" init
# $TMP/feed.toml に [[feeds]] を確認したいフィードで記入してから:
cargo run -- --config "$TMP/feed.toml" --db "$TMP/rsstock.db" update
cargo run -- --config "$TMP/feed.toml" --db "$TMP/rsstock.db" list --limit 5
```

確認したい代表シナリオ: 初回取得で新規保存 / 再取得で skip（dedup）/ `show <id>` で本文表示 / 不正 ID や設定不在でのエラーと終了コード。
