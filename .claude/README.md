# .claude/

このディレクトリは rsstock プロジェクトを進めるうえでの取り決め（ルール）を置く場所です。

- ルール本体は `rules/` 以下にトピック別で分割しています。
- ルートの `CLAUDE.md` がこれらを `@import` で読み込み、Claude のセッションに自動で反映されます。
- 人間が読む場合も `rules/` の各 Markdown をそのまま参照してください。

## ファイル一覧

| ファイル | 内容 |
|---|---|
| `rules/workflow.md` | 進め方（TDD、仕様駆動、確認の取り方、コミット方針） |
| `rules/architecture.md` | クレート・モジュール構成、並行/データの流れ |
| `rules/coding-style.md` | コードの書き方の規約 |
| `rules/documentation.md` | コメント・設定ファイル・文書の置き場所 |
| `rules/tech-stack.md` | 採用クレートと、それに伴う制約 |
| `rules/testing.md` | テスト戦略と実行方法 |

ルールを更新したら、この一覧と `CLAUDE.md` の `@import` 行も合わせて見直すこと。
