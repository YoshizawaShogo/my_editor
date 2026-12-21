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

use core::ffi::c_void;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetConsoleWindow() -> *mut c_void;
    fn GetCurrentConsoleFontEx(output: *mut c_void, maximum: i32, font: *mut FontInfo) -> i32;
    fn SetCurrentConsoleFontEx(output: *mut c_void, maximum: i32, font: *mut FontInfo) -> i32;
    fn SetConsoleOutputCP(code_page: u32) -> i32;
    fn SetConsoleCP(code_page: u32) -> i32;
}

/// CONSOLE_FONT_INFOEX
#[repr(C)]
struct FontInfo {
    size: u32,
    index: u32,
    width: i16,
    height: i16,
    family: u32,
    weight: u32,
    face: [u16; 32],
}

/// conhost の窓のフォントを Consolas にする。日本語の環境では conhost は既定で
/// 日本語フォントを使い、罫線や `…`・`●` のような幅のあいまいな文字を全角の幅で
/// 描くので、半角1マスとして置いているエディタの枠やステータスがずれる。Consolas
/// ではそれらは半角で、日本語は Windows のフォントリンクで代わりのフォントから出る。
/// 大きさは今の設定のまま。日本語のコードページ（932）のままでは conhost が
/// 日本語フォントしか選ばせないので、先に UTF-8（65001）にする。
fn use_consolas() {
    use std::os::windows::io::AsRawHandle;
    // 標準出力ではなく画面そのものを開く（標準出力のハンドルでは変わらなかった）。
    let Ok(screen) = std::fs::OpenOptions::new().read(true).write(true).open("CONOUT$") else {
        return;
    };
    // SAFETY: 開いた画面のハンドルと、大きさを入れた構造体を渡すだけ。
    unsafe {
        SetConsoleOutputCP(65001);
        SetConsoleCP(65001);
        let output = screen.as_raw_handle();
        let mut font = FontInfo {
            size: size_of::<FontInfo>() as u32,
            index: 0,
            width: 0,
            height: 0,
            family: 0,
            weight: 0,
            face: [0; 32],
        };
        if GetCurrentConsoleFontEx(output, 0, &mut font) == 0 {
            return;
        }
        font.face = [0; 32];
        for (slot, unit) in font.face.iter_mut().zip("Consolas".encode_utf16()) {
            *slot = unit;
        }
        font.width = 0;
        font.family = 0; // FF_DONTCARE: 前のフォント（ラスタかもしれない）の種類を引き継がない
        font.weight = 400;
        SetCurrentConsoleFontEx(output, 0, &mut font);
    }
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
    let child = Command::new("wsl.exe")
        .args(["-d", env!("MY_EDITOR_WSL_DISTRO")])
        .args(["-e", env!("MY_EDITOR_WSL_LAUNCHER")])
        .args(std::env::args_os().skip(1))
        .spawn();
    // 自分で開いた conhost の窓のときだけ。Windows Terminal などはフォントを
    // 自分で持っているので触らない。wsl.exe は起動時に窓の設定を整え直して
    // フォントを日本語フォントに戻すので、その後に指定する。間に合わない
    // こともあるので、少し間を空けてもう一度。
    if child.is_ok() && std::env::var_os(REOPENED).is_some() {
        std::thread::spawn(|| {
            for wait in [300, 1500] {
                std::thread::sleep(std::time::Duration::from_millis(wait));
                use_consolas();
            }
        });
    }
    let status = child.and_then(|mut child| child.wait());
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
