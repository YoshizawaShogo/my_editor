# my_editor

ターミナルで動くテキストエディタ。

## ダウンロード

[Releases](https://github.com/YoshizawaShogo/my_editor/releases) の `my_editor-x86_64-unknown-linux-musl.tar.gz` を展開し、出てきた `my_editor` を PATH の通ったフォルダ（`~/.local/bin` など）に置く。x86_64 の Linux 向けで、静的リンク（musl）なので glibc の版によらず動く。実行ファイルは GitHub Actions がこのリポジトリのソースから作っている。実行権限はダウンロードで落ちるので、tar.gz に入れてある。

```bash
tar -xzf my_editor-x86_64-unknown-linux-musl.tar.gz
mv my_editor ~/.local/bin/
```

ダウンロードしたものが同じファイルかは、同じフォルダに `.sha256` のファイルも置いて確かめる（Releases の説明にも値を書いてある）。

```bash
sha256sum -c my_editor-x86_64-unknown-linux-musl.tar.gz.sha256
```

[GitHub CLI](https://cli.github.com/) があれば、このリポジトリで作られたものだという証明書も確かめられる。

```bash
gh attestation verify my_editor-x86_64-unknown-linux-musl.tar.gz --repo YoshizawaShogo/my_editor
```

Windows から開くためのランチャー（下の「Windows から開く」）は配っていない。使うなら手元で作る。

ソースから入れるなら `cargo install --path . --locked`。

新しい版を配るときは、`Cargo.toml` の `version` を上げてコミットし、同じ番号のタグ（`v0.1.0` など）を push する（`.github/workflows/release.yml`）。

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

Windows 版のビルドは無い（内蔵ターミナルが Unix の疑似端末を使うため）。WSL に入れた my_editor を、エクスプローラーのダブルクリックやタスクバーから開けるようにする。

### 初めて設定するとき（PC を替えたときも同じ）

WSL の中で、このリポジトリのディレクトリから:

```bash
rustup target add x86_64-pc-windows-gnu
sudo apt install gcc-mingw-w64-x86-64
cargo install --path . --locked
scripts/wsl/register-open-with.sh
```

1・2行目は Windows 用のラッパーをビルドする道具で、一度入れればよい。最後のスクリプトがラッパーのビルド・配置と Windows への登録をすべて行う（足りない道具があれば、その旨を言って止まる）。管理者権限は要らない。

その後、Windows 側で一度だけ:

1. `.txt` などを右クリック →「プログラムから開く」→「別のプログラムを選択」→「PC でアプリを選択する」で `C:\Users\<ユーザー名>\AppData\Local\Programs\my_editor\my_editor.exe` を選び、「常に使う」にする。拡張子ごとに一度ずつ。
2. タスクバーに置くなら、上の `my_editor.exe` を右クリック →「スタートにピン留めする」、スタートでそれを右クリック →「タスクバーにピン留めする」。

### いつ何をするか

| こんなとき | すること |
|---|---|
| エディタを更新した | `cargo install --path . --locked` だけ。Windows 側はそのまま |
| `scripts/wsl/` の中身を変えた、アイコンを変えた | `scripts/wsl/register-open-with.sh` をもう一度（何度実行してもよい） |
| やめたい | `scripts/wsl/register-open-with.sh --remove` |

### 仕組み

ダブルクリックからエディタまで、次の順に渡す。Windows は Linux のプログラムを直接は起動できないため。

1. `my_editor.exe`（Windows 側のラッパー、`scripts/wsl/launcher.rs`）: 従来のコンソール（conhost）の窓を自分で開き、その中で `wsl.exe` を呼ぶ。Windows Terminal に窓を任せると、タスクバーで my_editor とは別のアプリとして並ぶため（`launcher.manifest` の `consoleAllocationPolicy=detached`）。
2. `wsl.exe`（Windows 標準）: WSL の中のプログラムを起動する。
3. `~/.local/bin/my_editor-open`（WSL 側のスクリプト、`scripts/wsl/my_editor-open`）: `C:\...` のパスを `/mnt/c/...` に直し、ファイルのあるフォルダをワークスペースにし、`~/.profile` から PATH を読む（rust-analyzer などのため）。
4. `my_editor`（本体）。

- 「プログラムから開く」の候補に出す拡張子は `register-open-with.sh` の `extensions` で決めている。登録先は現在のユーザーの `HKCU\Software\Classes`。
- `my_editor.exe` を引数なしで起動するとホーム（`~`）をワークスペースにして開く。
- クリップボードは WSLg の X11 経由で Windows と共有される。
- アイコンは `scripts/wsl/my_editor.ico`。`scripts/wsl/make-icon.py` で描き直せる（文字は DejaVu Sans Bold で、`fonts-dejavu-core` が要る）。

## ライセンス

MIT License と Apache License 2.0 のデュアルライセンス。どちらかを選んで使える（[LICENSE-MIT](LICENSE-MIT)、[LICENSE-APACHE](LICENSE-APACHE)）。

実行ファイルに取り込んでいる依存クレートのライセンス表記は [THIRD-PARTY-LICENSES.txt](THIRD-PARTY-LICENSES.txt) にあり、`my_editor --license` でも全文を表示できる。ビルド済みのバイナリだけを受け取った場合もライセンスを確認できるよう、実行ファイルに埋め込んでいる。

このファイルは [cargo-about](https://github.com/EmbarkStudios/cargo-about) で生成する。依存を更新したら再生成してコミットする（pre-push フックと CI で、古くなっていないか確認している）。

```bash
cargo install cargo-about --locked --features cli
cargo about generate --offline --locked --fail -o THIRD-PARTY-LICENSES.txt about.hbs
```

配布版（musl 向け）は、C の標準ライブラリ musl を実行ファイルに取り込んでいる（静的リンク）。cargo-about はクレートしか集めないので、musl の表記は [licenses/musl-COPYRIGHT](licenses/musl-COPYRIGHT) に置き、musl で作ったときだけ `--license` に出す。中身は Rust が同梱している musl 1.2.5 の `COPYRIGHT`（[公式の配布物](https://musl.libc.org/releases/) `musl-1.2.5.tar.gz` から取り出したもの）。Rust が同梱する musl の版を上げたら、このファイルと `src/cli.rs` の版の表記も合わせて差し替える。
