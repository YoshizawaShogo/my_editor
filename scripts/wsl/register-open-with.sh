#!/bin/bash
# WSL の my_editor を Windows の「プログラムから開く」に登録する。WSL の中で実行する。
#
#   scripts/wsl/register-open-with.sh            登録
#   scripts/wsl/register-open-with.sh --remove   登録の削除
#
# 登録するのは現在のユーザーの HKCU\Software\Classes だけで、管理者権限は要らない。
# 既定のアプリ自体は Windows がプログラムからの変更を許さないので、登録後に
# エクスプローラーの「プログラムから開く → 別のプログラムを選択」で my_editor を選び、
# 「常に使う」にする。
set -euo pipefail

progid=my_editor.file
classes='HKCU\Software\Classes'
# 「プログラムから開く」の候補に出す拡張子。既定のアプリは変えない。
extensions=(.txt .md .markdown .log .csv .ini .cfg .conf .json .toml .yaml .yml
    .rs .py .sh .bash .csh .tcsh .tcl .mk .c .h .cpp .hpp .js .ts .xml .sdc .xdc)

reg() { reg.exe "$@" >/dev/null; }

if [ "${1:-}" = "--remove" ]; then
    for extension in "${extensions[@]}"; do
        reg delete "$classes\\$extension\\OpenWithProgids" /v "$progid" /f 2>/dev/null || true
    done
    reg delete "$classes\\$progid" /f 2>/dev/null || true
    rm -f "$HOME/.local/bin/my_editor-open"
    echo "Removed the my_editor file association."
    exit 0
fi

command -v my_editor >/dev/null || [ -x "$HOME/.cargo/bin/my_editor" ] || {
    echo "my_editor is not installed: run 'cargo install --path . --locked' first." >&2
    exit 1
}

here=$(cd "$(dirname -- "$0")" && pwd)
mkdir -p "$HOME/.local/bin"
install -m 755 "$here/my_editor-open" "$HOME/.local/bin/my_editor-open"

distro=${WSL_DISTRO_NAME:?not running inside WSL}
launcher="$HOME/.local/bin/my_editor-open"
# wsl.exe はコンソールアプリなので、Windows が既定のターミナル（Windows 11 なら
# 通常 Windows Terminal）で窓を開いてくれる。wt.exe を挟むと `;` がコマンドの
# 区切りとして解釈され、ファイル名によっては壊れる。
command="C:\\Windows\\System32\\wsl.exe -d $distro -e $launcher \"%1\""

reg add "$classes\\$progid" /ve /d "my_editor file" /f
reg add "$classes\\$progid\\shell\\open" /v FriendlyAppName /d "my_editor" /f
reg add "$classes\\$progid\\shell\\open\\command" /ve /d "$command" /f
for extension in "${extensions[@]}"; do
    reg add "$classes\\$extension\\OpenWithProgids" /v "$progid" /t REG_NONE /f
done

echo "Registered: $command"
echo "In Explorer, right-click a file > Open with > Choose another app > my_editor, and tick 'Always'."
