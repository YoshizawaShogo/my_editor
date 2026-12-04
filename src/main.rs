use my_editor::{
    Result, clipboard, config::Config, error::install_panic_hook, runtime::Runtime, status,
    terminal::TerminalSession,
};
use std::path::PathBuf;

mod cli;

fn main() {
    cap_malloc_arenas();
    install_panic_hook();

    if let Err(error) = run() {
        eprintln!("my_editor: {error}");
        std::process::exit(1);
    }
}

/// glibc の malloc arena をエディタ本体と子プロセス双方で1個に固定し、VSZ 肥大を防ぐ。
/// arena はスレッドごとに増え、その上限は既定で `8 × コア数` なので、コアの多い環境ほど
/// 実使用(RSS)は据え置きのまま仮想メモリだけが膨らむ。エディタは実質シングルスレッドで
/// arena 分割の利点が無く、rust-analyzer は多コア環境で数GB規模の VSZ を予約するため、
/// ここで抑える。プロセス内は `mallopt` で、spawn する rust-analyzer / git / シェルへは
/// 環境変数 `MALLOC_ARENA_MAX` の継承で効かせる。
fn cap_malloc_arenas() {
    #[cfg(target_env = "gnu")]
    // SAFETY: 起動直後・シングルスレッドで、mallopt / environ への並行アクセスはない。
    unsafe {
        nix::libc::mallopt(nix::libc::M_ARENA_MAX, 1);
        std::env::set_var("MALLOC_ARENA_MAX", "1");
    }
}

fn run() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let paths = match cli::parse(&args) {
        // --help / --version / --license and usage errors print and exit before
        // the terminal is touched.
        cli::Invocation::Print { code, text } => {
            cli::print(code, &text);
            std::process::exit(code);
        }
        // `--status` is a doctor command: print tool availability and exit without
        // ever entering raw mode, so it stays usable from scripts and CI.
        cli::Invocation::Status => {
            // Colour only for an interactive terminal, and honour NO_COLOR, so
            // piped or redirected output stays plain.
            let color = std::io::IsTerminal::is_terminal(&std::io::stdout())
                && std::env::var_os("NO_COLOR").is_none();
            print!(
                "{}",
                status::tool_report(
                    &Config::default(),
                    status::which,
                    &clipboard::backend_status(),
                    color
                )
            );
            return Ok(());
        }
        cli::Invocation::Edit(paths) => paths,
    };

    let tokio = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let terminal = TerminalSession::enter()?;
    let cwd = std::env::current_dir()?;
    let paths = paths
        .into_iter()
        .map(PathBuf::from)
        .map(|path| {
            if path.is_absolute() {
                path
            } else {
                cwd.join(path)
            }
        })
        .collect();
    let mut runtime = Runtime::new(terminal, paths);
    tokio.block_on(runtime.run())
}
