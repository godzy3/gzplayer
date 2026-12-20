# gzplayer

godzy3専用コンパクト音楽プレイヤー。iTunes ライブラリ（`iTunes Music Library.xml`）を読む Windows 用。

- コンピレーションアルバムを、アルバム名を基準に全曲そろえて表示する
- 音楽 CD の再生（CD-Text / MusicBrainz / iTunes ライブラリから曲名などを取得）
- 自作プレイリスト

設計は [docs/design.md](docs/design.md)。

## ビルド
Rust（stable, MSVC）が必要。

```
cargo run --release -p gz-app
```
