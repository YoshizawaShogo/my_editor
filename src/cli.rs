//! 起動引数の解釈 (`--help` / `--version` / `--license` / `--status` とファイル引数)。
//!
//! ビルド済みのバイナリを配ったときも、受け取った人がライセンス (このエディタ自身と、
//! 取り込んでいる依存クレートの分) を確認できるよう、全文を実行ファイルに埋め込む。
//! 依存クレートの分 (THIRD-PARTY-LICENSES.txt) は cargo-about で生成する (about.toml 参照)。
//! cargo-about はクレートしか集めないので、静的リンクする C のライブラリ (musl) の分は
//! licenses/ に置いて別に足す。

use std::io::Write;

const NAME: &str = env!("CARGO_PKG_NAME");
const VERSION: &str = env!("CARGO_PKG_VERSION");
const LICENSE: &str = env!("CARGO_PKG_LICENSE");

const LICENSE_MIT: &str = include_str!("../LICENSE-MIT");
const LICENSE_APACHE: &str = include_str!("../LICENSE-APACHE");
const THIRD_PARTY_LICENSES: &str = include_str!("../THIRD-PARTY-LICENSES.txt");

/// musl で作ると、Rust が同梱する C の標準ライブラリ musl が実行ファイルに入る
/// (静的リンク)。配布版 (release.yml) がこれ。glibc で作ったものは OS の glibc を
/// 呼ぶだけで中身を含まないので、表記も出さない。文面は Rust が同梱する musl の版
/// (1.2.5) の COPYRIGHT。
#[cfg(target_env = "musl")]
const MUSL_COPYRIGHT: Option<&str> = Some(include_str!("../licenses/musl-COPYRIGHT"));
#[cfg(not(target_env = "musl"))]
const MUSL_COPYRIGHT: Option<&str> = None;

/// 起動引数が求めていること。
#[derive(Debug, PartialEq, Eq)]
pub enum Invocation {
    /// エディタを起動せず、`text` を出して `code` で終わる。0 なら標準出力、それ以外は
    /// 標準エラー出力へ。
    Print { code: i32, text: String },
    /// `--status`: 外部ツールの有無を報告する。
    Status,
    /// エディタを起動して、これらのパス (与えられたまま。相対パスもある) を開く。
    Edit(Vec<String>),
}

/// 起動引数 (プログラム名を除く) を解釈する。
///
/// `-` で始まる引数はオプションで、知らないものは打ち間違いとしてエラーにする (黙って
/// 読み飛ばすと、`--hlep` で何も起きない理由が分からない)。`-` で始まる名前のファイルは
/// `--` の後ろに書けば開ける。情報を出すオプションは単独でだけ受け付ける。
pub fn parse(args: &[String]) -> Invocation {
    let (options, after_separator) = match args.iter().position(|arg| arg == "--") {
        Some(separator) => (&args[..separator], &args[separator + 1..]),
        None => (args, &[][..]),
    };
    let mut paths = Vec::new();
    let mut info = None;
    for arg in options {
        if !arg.starts_with('-') {
            paths.push(arg.clone());
            continue;
        }
        let requested = match arg.as_str() {
            "-h" | "--help" => Invocation::Print {
                code: 0,
                text: help(),
            },
            "-V" | "--version" => Invocation::Print {
                code: 0,
                text: version(),
            },
            "--license" => Invocation::Print {
                code: 0,
                text: license(),
            },
            "--status" => Invocation::Status,
            other => return usage_error(&format!("unknown option '{other}'")),
        };
        if info.is_some() {
            return usage_error(&format!("unexpected argument '{arg}'"));
        }
        info = Some(requested);
    }
    paths.extend(after_separator.iter().cloned());
    match info {
        Some(_) if !paths.is_empty() => usage_error(&format!("unexpected argument '{}'", paths[0])),
        Some(info) => info,
        None => Invocation::Edit(paths),
    }
}

/// `Invocation::Print` の出力を書く。`| head` などで途中で閉じられても panic しないよう、
/// 書き込みエラーは無視する。
pub fn print(code: i32, text: &str) {
    let _ = if code == 0 {
        std::io::stdout().lock().write_all(text.as_bytes())
    } else {
        std::io::stderr().lock().write_all(text.as_bytes())
    };
}

fn usage_error(message: &str) -> Invocation {
    Invocation::Print {
        code: 2,
        text: format!("{NAME}: {message}\nTry '{NAME} --help' for more information.\n"),
    }
}

fn version() -> String {
    format!("{NAME} {VERSION}\nLicense: {LICENSE} (run with --license for the full texts)\n")
}

fn help() -> String {
    format!(
        "\
{NAME} {VERSION}
A text editor for the terminal.

Usage: {NAME} [--] [PATH]...
       {NAME} OPTION

Each PATH is a file to open, or a directory to work in. The first one sets the
workspace that the file picker, the search and the file tree cover: a directory
as given, or for a file the Git repository it is in, going no further up than
the current directory. With no PATH, the workspace is the current directory.
Arguments after '--' are paths even when they begin with '-'.

Options:
  -h, --help      Show this help and exit
  -V, --version   Show the version and license and exit
      --license   Show the full license texts, including the third-party
                  crates built into this program, and exit
      --status    Show which external tools (language servers, git, the
                  clipboard, the shell) are available, and exit
"
    )
}

fn license() -> String {
    let built_in = if MUSL_COPYRIGHT.is_some() {
        "third-party crates and of the C library (musl)"
    } else {
        "third-party crates"
    };
    let musl = MUSL_COPYRIGHT.map_or_else(String::new, |copyright| {
        format!(
            "\n\
================================================================================
musl libc 1.2.5 (C standard library, statically linked)
================================================================================

{copyright}"
        )
    });
    format!(
        "\
{NAME} {VERSION} is licensed under either of

  * MIT License
  * Apache License, Version 2.0

at your option. Both license texts follow, and after them the licenses of the
{built_in} built into this program.

================================================================================
MIT License (LICENSE-MIT)
================================================================================

{LICENSE_MIT}
================================================================================
Apache License, Version 2.0 (LICENSE-APACHE)
================================================================================

{LICENSE_APACHE}

{THIRD_PARTY_LICENSES}{musl}"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_args(args: &[&str]) -> Invocation {
        parse(&args.iter().map(|arg| arg.to_string()).collect::<Vec<_>>())
    }

    fn exit_code(invocation: &Invocation) -> Option<i32> {
        match invocation {
            Invocation::Print { code, .. } => Some(*code),
            _ => None,
        }
    }

    #[test]
    fn paths_start_the_editor_and_a_separator_ends_the_options() {
        assert_eq!(parse_args(&[]), Invocation::Edit(vec![]));
        assert_eq!(
            parse_args(&["src", "Cargo.toml"]),
            Invocation::Edit(vec!["src".to_owned(), "Cargo.toml".to_owned()])
        );
        // A file whose name begins with `-` is reached after `--`.
        assert_eq!(
            parse_args(&["--", "-notes.txt", "--help"]),
            Invocation::Edit(vec!["-notes.txt".to_owned(), "--help".to_owned()])
        );
    }

    #[test]
    fn unknown_options_and_info_mixed_with_anything_are_errors() {
        // Silently skipping a typo would open the editor with no hint why.
        let Invocation::Print { code, text } = parse_args(&["--hlep"]) else {
            panic!("expected an error");
        };
        assert_eq!(code, 2);
        assert!(text.contains("unknown option '--hlep'"));
        assert_eq!(exit_code(&parse_args(&["main.rs", "-x"])), Some(2));
        // An info option shows what it shows and nothing else.
        assert_eq!(exit_code(&parse_args(&["--help", "main.rs"])), Some(2));
        assert_eq!(exit_code(&parse_args(&["--version", "--license"])), Some(2));
        assert_eq!(parse_args(&["--status"]), Invocation::Status);
        assert_eq!(exit_code(&parse_args(&["--status", "src"])), Some(2));
    }

    #[test]
    fn license_includes_our_texts_and_the_third_party_ones() {
        let Invocation::Print { code, text } = parse_args(&["--license"]) else {
            panic!("expected the license texts");
        };
        assert_eq!(code, 0);
        assert!(text.contains("Copyright (c) 2026 Shogo Yoshizawa"));
        assert!(text.contains("Apache License\n                           Version 2.0"));
        assert!(text.contains("THIRD-PARTY LICENSES"));
        assert!(text.contains("  - ratatui "));
        // This crate is ours, not a third party's: its MIT text is given once,
        // above, not again among the crates it is built from.
        let (_, third_party) = text.split_once("THIRD-PARTY LICENSES").unwrap();
        assert!(!third_party.contains(&format!("  - {NAME} ")));
        // musl is inside the program only when it was built for musl, the way
        // the released binary is.
        assert_eq!(
            text.contains("musl as a whole is licensed"),
            cfg!(target_env = "musl")
        );

        let Invocation::Print { code, text } = parse_args(&["-V"]) else {
            panic!("expected the version");
        };
        assert_eq!(code, 0);
        assert!(text.starts_with(&format!("{NAME} {VERSION}\nLicense: MIT OR Apache-2.0")));
    }
}
