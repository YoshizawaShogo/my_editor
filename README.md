# my_editor

ターミナルで動くテキストエディタ。

## 起動

```
my_editor [--] [PATH]...
my_editor OPTION
```

`PATH` は開くファイルか、作業するディレクトリ。最初の `PATH` がワークスペース（ファイルピッカー・検索・ファイルツリーの範囲）を決める。ディレクトリならそのまま、ファイルならそれを含む Git リポジトリ（ただし起動したディレクトリより上には行かない）。`PATH` が無ければ起動したディレクトリ。`--` の後ろは `-` で始まってもパスとして扱う。

| オプション | 内容 |
|---|---|
| `-h`, `--help` | 使い方を表示して終了 |
| `-V`, `--version` | バージョンとライセンスを表示して終了 |
| `--license` | ライセンスの全文（依存クレートの分を含む）を表示して終了 |
| `--status` | 外部ツール（言語サーバー・git・クリップボード・シェル）の有無を表示して終了 |

オプションは単独で使う。知らないオプションは終了コード2のエラーになる。

## ライセンス

MIT License と Apache License 2.0 のデュアルライセンス。どちらかを選んで使える（[LICENSE-MIT](LICENSE-MIT)、[LICENSE-APACHE](LICENSE-APACHE)）。

実行ファイルに取り込んでいる依存クレートのライセンス表記は [THIRD-PARTY-LICENSES.txt](THIRD-PARTY-LICENSES.txt) にあり、`my_editor --license` でも全文を表示できる。ビルド済みのバイナリだけを受け取った場合もライセンスを確認できるよう、実行ファイルに埋め込んでいる。

このファイルは [cargo-about](https://github.com/EmbarkStudios/cargo-about) で生成する。依存を更新したら再生成してコミットする（pre-push フックと CI で、古くなっていないか確認している）。

```bash
cargo install cargo-about --locked --features cli
cargo about generate --offline --locked --fail -o THIRD-PARTY-LICENSES.txt about.hbs
```
