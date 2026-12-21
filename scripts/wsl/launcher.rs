//! Windows から WSL の my_editor を起動する小さな .exe。
//!
//! エクスプローラーの「プログラムから開く」で選べるのは .exe だけで、引数付きの
//! `wsl.exe ...` は選べず、候補にも出ない。そこでこれを my_editor.exe として置き、
//! 受け取ったパスを `wsl.exe -d <distro> -e <my_editor-open> <path>` に渡す。
//!
//! 窓は従来のコンソール（conhost）で開く。Windows 11 はコンソールアプリの窓を既定の
//! ターミナル（Windows Terminal）に任せるため、そのままだと窓の持ち主が
//! Windows Terminal になり、タスクバーでもピン留めした my_editor とは別のアプリとして
//! 並ぶ。マニフェスト（launcher.manifest）の `consoleAllocationPolicy=detached` で
//! 起動時にコンソールを作らせず、自分で `conhost.exe <自分> <引数>` を開き直す。
//! conhost の窓の持ち主はこの exe になる。detached を知らない古い Windows では
//! 最初からコンソールが付くので、そのまま動く。
//!
//! ディストリビューション名とランチャーのパスはビルド時に埋め込む
//! （register-open-with.sh が MY_EDITOR_WSL_DISTRO / MY_EDITOR_WSL_LAUNCHER を渡す）。

use std::process::{Command, ExitCode};

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetConsoleWindow() -> *mut core::ffi::c_void;
}

/// conhost から開き直したことの印。開き直してもコンソールが無いときに、
/// conhost を開き続けないように。
const REOPENED: &str = "MY_EDITOR_IN_CONHOST";

fn main() -> ExitCode {
    // SAFETY: 引数を取らず、ハンドルを返すだけの API。
    let has_console = !unsafe { GetConsoleWindow() }.is_null();
    if !has_console {
        if std::env::var_os(REOPENED).is_some() {
            return ExitCode::FAILURE;
        }
        let system_root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
        let conhost = std::path::Path::new(&system_root).join("System32\\conhost.exe");
        let Ok(this) = std::env::current_exe() else {
            return ExitCode::FAILURE;
        };
        let opened = Command::new(conhost)
            .arg(this)
            .args(std::env::args_os().skip(1))
            .env(REOPENED, "1")
            .spawn();
        return if opened.is_ok() { ExitCode::SUCCESS } else { ExitCode::FAILURE };
    }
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
