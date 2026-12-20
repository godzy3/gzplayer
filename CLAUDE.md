# gzplayer

iTunes ライブラリ（XML）を読む Windows 用ミュージックプレイヤー。Rust + egui + rodio。設計は `docs/design.md` が正。

## 決まり
- 外部モデル（Astra / Sol / MiMo）への依頼には `~/.claude/agent-briefs/gzplayer.md` を添付する。この CLAUDE.md や設計を変えたら、そちらも直す
- Issue の assignee は `godzy3`。担当モデルはラベル `model:opus` / `model:astra` / `model:sol` / `model:mimo` で示す
- 1 Issue 1 ブランチ（`issue-<番号>-<短い名前>`）で PR を出す。main に直接 push しない（初回のひな形を除く）
- コミット・PR の前に `cargo fmt --all`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace` を通す
- 作者の iTunes ライブラリ（`D:\Music\iTunes\`）は読み取り専用。書き換えない。テスト用のデータは個人情報を含まない最小の XML を `crates/gz-library/tests/fixtures/` に作る
- MusicBrainz への問い合わせは 1 秒に 1 回まで。User-Agent は `gzplayer/<ver> ( https://github.com/godzy3/gzplayer )`。メールアドレスは送らない
- PowerShell で cargo を使うときは、PATH に `$env:USERPROFILE\.cargo\bin` を足す（winget で入れたばかりで、既存のシェルに反映されていないことがある）
- このリポジトリは SHA-256 形式の git。`actions/checkout` は使えないので、CI では手で取得している（`.github/workflows/ci.yml`）。SHA-1 形式で `git init` したリポジトリとは混ぜられない
