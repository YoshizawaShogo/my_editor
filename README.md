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

## Windows から開く（WSL 経由）

Windows 版のビルドは無い（内蔵ターミナルが Unix の疑似端末を使うため）。WSL に入れた my_editor を、エクスプローラーでファイルをダブルクリックしたときに開くエディタにできる。

```bash
cargo install --path . --locked
scripts/wsl/register-open-with.sh
```

WSL の中で実行する。Windows 向けの起動用 `my_editor.exe`（`scripts/wsl/launcher.rs`）を `%LOCALAPPDATA%\Programs\my_editor\` にビルドして置き、アプリとして登録する。ビルドには `rustup target add x86_64-pc-windows-gnu` と MinGW（`gcc-mingw-w64-x86-64`）が要る。登録するのは現在のユーザーの `HKCU\Software\Classes` だけで、管理者権限は要らない。

登録後、エクスプローラーでファイルを右クリック →「プログラムから開く」→「別のプログラムを選択」で my_editor を選び、「常に使う」にする（既定のアプリは Windows がプログラムからの変更を許さない）。一覧に無ければ「PC でアプリを選択する」で上の `my_editor.exe` を選ぶ。

- ダブルクリックすると `my_editor.exe` が Windows の既定のターミナルで窓を開き、`wsl.exe` を通して `~/.local/bin/my_editor-open` を呼ぶ。これが Windows のパスを WSL のパスに直し、ファイルのあるフォルダをワークスペースにして起動する。「プログラムから開く」で選べるのは .exe だけで、引数付きの `wsl.exe` は選べないため、この中継を挟む。
- PATH は `~/.profile` から読むので、rust-analyzer など `~/.cargo/bin` のツールも使える。クリップボードは WSLg の X11 経由で Windows と共有される。
- 「プログラムから開く」の候補に出す拡張子は `register-open-with.sh` の `extensions` で決めている。
- `my_editor.exe` を引数なしで起動するとホーム（`~`）をワークスペースにして開くので、タスクバーやスタートにピン留めして使える。アイコンは `scripts/wsl/my_editor.ico`（`scripts/wsl/make-icon.py` で描き直せる。文字は DejaVu Sans Bold で、`fonts-dejavu-core` が要る）。
- 取り消しは `scripts/wsl/register-open-with.sh --remove`。

## ライセンス

MIT License と Apache License 2.0 のデュアルライセンス。どちらかを選んで使える（[LICENSE-MIT](LICENSE-MIT)、[LICENSE-APACHE](LICENSE-APACHE)）。

実行ファイルに取り込んでいる依存クレートのライセンス表記は [THIRD-PARTY-LICENSES.txt](THIRD-PARTY-LICENSES.txt) にあり、`my_editor --license` でも全文を表示できる。ビルド済みのバイナリだけを受け取った場合もライセンスを確認できるよう、実行ファイルに埋め込んでいる。

このファイルは [cargo-about](https://github.com/EmbarkStudios/cargo-about) で生成する。依存を更新したら再生成してコミットする（pre-push フックと CI で、古くなっていないか確認している）。

```bash
cargo install cargo-about --locked --features cli
cargo about generate --offline --locked --fail -o THIRD-PARTY-LICENSES.txt about.hbs
```
