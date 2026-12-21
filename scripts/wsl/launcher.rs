//! Windows から WSL の my_editor を起動する小さな .exe。
//!
//! エクスプローラーの「プログラムから開く」で選べるのは .exe だけで、引数付きの
//! `wsl.exe ...` は選べず、候補にも出ない。そこでこれを my_editor.exe として置き、
//! 受け取ったパスを `wsl.exe -d <distro> -e <my_editor-open> <path>` に渡す。
//! コンソールアプリなので、ダブルクリックすると Windows が既定のターミナルで窓を
//! 開き、wsl.exe はその窓をそのまま使う。
//!
//! ディストリビューション名とランチャーのパスはビルド時に埋め込む
//! （register-open-with.sh が MY_EDITOR_WSL_DISTRO / MY_EDITOR_WSL_LAUNCHER を渡す）。

use std::process::{Command, ExitCode};

fn main() -> ExitCode {
    let status = Command::new("wsl.exe")
        .args(["-d", env!("MY_EDITOR_WSL_DISTRO")])
        .args(["-e", env!("MY_EDITOR_WSL_LAUNCHER")])
        .args(std::env::args_os().skip(1))
        .status();
    match status {
        Ok(status) => ExitCode::from(status.code().unwrap_or(1).clamp(0, 255) as u8),
        Err(error) => {
            eprintln!("Cannot start wsl.exe: {error}");
            // 窓がすぐ閉じてエラーが読めないので、Enter まで待つ。
            let _ = std::io::stdin().read_line(&mut String::new());
            ExitCode::FAILURE
        }
    }
}
