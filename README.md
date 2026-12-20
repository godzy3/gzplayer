# gzplayer

godzy3専用コンパクト音楽プレイヤー。iTunes ライブラリ（`iTunes Music Library.xml`）を読む Windows 用。

- コンピレーションアルバムを、アルバム名を基準に全曲そろえて表示する
- 音楽 CD の再生（CD-Text / MusicBrainz / iTunes ライブラリから曲名などを取得）
- 自作プレイリスト

設計は [docs/design.md](docs/design.md)。

## 操作
| キー | 動作 |
|---|---|
| Space | 再生 / 一時停止 |
| Ctrl+← / Ctrl+→ | 前 / 次の曲 |
| ← / → | 5 秒戻る / 進む |
| Ctrl+↑ / Ctrl+↓ | 音量 |
| Ctrl+F | 検索（Esc で消す） |
| ↑ / ↓、Enter | 曲を選ぶ、再生 |
| Alt+← / Esc | 前の一覧に戻る |
| Delete | 自作プレイリストから外す |
| Ctrl+M | ミニプレイヤーと通常表示の切り替え |

曲の右クリックで、次に再生・キューに追加・プレイリストに追加などができる。キーボードのメディアキーも使える。

## ビルド
Rust（stable, MSVC）が必要。

```
cargo run --release -p gz-app
```
