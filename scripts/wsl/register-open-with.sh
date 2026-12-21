#!/bin/bash
# WSL の my_editor を Windows の「プログラムから開く」に登録する。WSL の中で実行する。
#
#   scripts/wsl/register-open-with.sh            登録
#   scripts/wsl/register-open-with.sh --remove   登録の削除
#
# Windows 側に起動用の my_editor.exe（launcher.rs）を置き、アプリとして登録する。
# 登録するのは現在のユーザーの HKCU\Software\Classes だけで、管理者権限は要らない。
# 既定のアプリ自体は Windows がプログラムからの変更を許さないので、登録後に
# エクスプローラーの「プログラムから開く → 別のプログラムを選択」で my_editor を選び、
# 「常に使う」にする。
set -euo pipefail

app=my_editor.exe
progid=my_editor.file
classes='HKCU\Software\Classes'
# 「プログラムから開く」の候補に出す拡張子。既定のアプリは変えない。
extensions=(.txt .md .markdown .log .csv .ini .cfg .conf .json .toml .yaml .yml
    .rs .py .sh .bash .csh .tcsh .tcl .mk .c .h .cpp .hpp .js .ts .xml .sdc .xdc)

reg() { reg.exe "$@" >/dev/null; }
windows_env() { cmd.exe /c "echo %$1%" 2>/dev/null | tr -d '\r'; }

local_app_data=$(cd /mnt/c && windows_env LOCALAPPDATA)
install_dir_windows="$local_app_data\\Programs\\my_editor"
install_dir=$(wslpath -u "$install_dir_windows")

if [ "${1:-}" = "--remove" ]; then
    for extension in "${extensions[@]}"; do
        reg delete "$classes\\$extension\\OpenWithProgids" /v "$progid" /f 2>/dev/null || true
    done
    reg delete "$classes\\$progid" /f 2>/dev/null || true
    reg delete "$classes\\Applications\\$app" /f 2>/dev/null || true
    rm -rf "$install_dir"
    rm -f "$HOME/.local/bin/my_editor-open"
    echo "Removed the my_editor file association."
    exit 0
fi

command -v my_editor >/dev/null || [ -x "$HOME/.cargo/bin/my_editor" ] || {
    echo "my_editor is not installed: run 'cargo install --path . --locked' first." >&2
    exit 1
}

here=$(cd "$(dirname -- "$0")" && pwd)
distro=${WSL_DISTRO_NAME:?not running inside WSL}
launcher="$HOME/.local/bin/my_editor-open"
mkdir -p "$HOME/.local/bin"
install -m 755 "$here/my_editor-open" "$launcher"

# 起動用の .exe を Windows 向けにビルドする。
target=x86_64-pc-windows-gnu
rustup target list --installed 2>/dev/null | grep -qx "$target" || {
    echo "Needs the $target target: run 'rustup target add $target'." >&2
    exit 1
}
command -v x86_64-w64-mingw32-gcc >/dev/null || {
    echo "Needs the MinGW linker: run 'sudo apt install gcc-mingw-w64-x86-64'." >&2
    exit 1
}
mkdir -p "$install_dir"
build=$(mktemp -d)
trap 'rm -rf "$build"' EXIT
# アイコン（make-icon.py が描いた my_editor.ico）とマニフェスト（launcher.manifest、
# 窓を conhost で開くため）をリソースとして埋め込む。
printf '1 ICON "%s"\n1 24 "%s"\n' "$here/my_editor.ico" "$here/launcher.manifest" > "$build/icon.rc"
x86_64-w64-mingw32-windres "$build/icon.rc" -O coff -o "$build/icon.o"
MY_EDITOR_WSL_DISTRO=$distro MY_EDITOR_WSL_LAUNCHER=$launcher \
    rustc --edition 2024 -O -C strip=symbols --target "$target" -C link-arg="$build/icon.o" \
    -o "$build/$app" "$here/launcher.rs"
# 起動中の exe は上書きできないが名前は変えられるので、古いものは毎回別の名前で
# 横によける（前によけたものは、もう終わっていれば消える）。
rm -f "$install_dir/$app".old.* 2>/dev/null || true
if [ -e "$install_dir/$app" ] && ! cp "$build/$app" "$install_dir/$app" 2>/dev/null; then
    mv "$install_dir/$app" "$install_dir/$app.old.$(date +%s%N)"
fi
cp "$build/$app" "$install_dir/$app"
exe="$install_dir_windows\\$app"
command="\"$exe\" \"%1\""

# アプリとしての登録: 「別のプログラムを選択」の一覧に出す。
reg add "$classes\\Applications\\$app" /v FriendlyAppName /d "my_editor" /f
reg add "$classes\\Applications\\$app\\shell\\open\\command" /ve /d "$command" /f
for extension in "${extensions[@]}"; do
    reg add "$classes\\Applications\\$app\\SupportedTypes" /v "$extension" /d "" /f
done
# 拡張子ごとの候補: 同じ一覧に「おすすめ」として出す。
reg add "$classes\\$progid" /ve /d "my_editor file" /f
reg add "$classes\\$progid\\shell\\open" /v FriendlyAppName /d "my_editor" /f
reg add "$classes\\$progid\\shell\\open\\command" /ve /d "$command" /f
for extension in "${extensions[@]}"; do
    reg add "$classes\\$extension\\OpenWithProgids" /v "$progid" /t REG_NONE /f
done

echo "Installed: $exe"
echo "In Explorer, right-click a file > Open with > Choose another app > my_editor, and choose 'Always'."
echo "If it is not listed, choose 'Choose an app on your PC' and pick the file above."
