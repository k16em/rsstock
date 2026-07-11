# rsstock

RSS / Atom feed を取得し、記事を SQLite に保存する CLI（Rust, edition 2024）。

- 仕様: `docs/specs/`（read-first.md が入口）。**仕様が正。** 仕様と実装が食い違ったら仕様を先に直す。
- 開発ルールは `.claude/rules/` に分割。作業前に必ず該当ルールに従う。

## 開発ルール（@import で読み込み）

@.claude/rules/workflow.md
@.claude/rules/architecture.md
@.claude/rules/coding-style.md
@.claude/rules/documentation.md
@.claude/rules/tech-stack.md
@.claude/rules/testing.md

## よく使うコマンド

```sh
cargo test            # ユニットテスト
cargo clippy          # lint（警告ゼロを維持）
cargo run -- <CMD>    # init / update / list / show <id> / feeds / skill install|uninstall
```

デフォルトのパス: 設定ディレクトリ `~/.config/rsstock/`（`config.toml` ＋ フィードファイル群）、DB `~/.local/share/rsstock/rsstock.db`。
動作確認は本物のパスを汚さないよう `--config` / `--db` で一時ディレクトリを指定する。
