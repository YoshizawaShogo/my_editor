mod input;

use std::{
    fs::{self, File, OpenOptions},
    io::{BufRead, BufReader, Read, Write},
    os::unix::fs::OpenOptionsExt,
    os::unix::{io::AsRawFd, process::CommandExt},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use lsp_server::{Message, Notification, Request, RequestId, Response, ResponseError};

/// How long one pass may spend draining events before it has to draw. Long
/// enough to collapse a burst into one repaint, short enough that endless
/// output still leaves the editor answering the keyboard.
const DRAIN_BUDGET: Duration = Duration::from_millis(8);

/// How much shell output may be waiting to be consumed before its reader stops
/// reading. One screen of a wide terminal is a few KB; this is room for a burst
/// without letting an endless one grow without bound.
const PTY_UNREAD_LIMIT: usize = 256 * 1024;
use nix::pty::{Winsize, openpty};
use tokio::sync::mpsc;

#[cfg(test)]
use std::os::unix::fs::PermissionsExt;

use crate::{
    Result,
    clipboard::X11Clipboard,
    config::Config,
    document::{DiskState, LargeFile},
    editor::{
        AppEvent, CtagsDefinitionEvent, Editor, Effect, FileScanEvent, GitEvent, GitInfo, GitLine,
        GitLineKind, GrepEvent, GrepHit, IoEvent, ShellcheckEvent, TerminalEvent, TreeEntry,
    },
    input::{KeyChordState, RawInput, translate},
    render,
    terminal::TerminalSession,
};

pub struct Runtime {
    editor: Editor,
    tx: mpsc::UnboundedSender<AppEvent>,
    rx: mpsc::UnboundedReceiver<AppEvent>,
    raw_tx: mpsc::UnboundedSender<RawInput>,
    raw_rx: mpsc::UnboundedReceiver<RawInput>,
    pending_keys: KeyChordState,
    startup_effects: Vec<Effect>,
    terminal: TerminalSession,
    lsp: std::collections::HashMap<u64, LspHandle>,
    shell: Option<ShellHandle>,
    rendered_line_count: usize,
    /// Owns the X11 `CLIPBOARD` selection while the editor runs; `None` when
    /// there is no X server, which leaves copies internal to the editor.
    clipboard: Option<X11Clipboard>,
    /// Whether the user has been told that there is no clipboard to copy to.
    /// Said once: every copy would otherwise nag about the same thing.
    clipboard_absence_reported: bool,
}

impl Runtime {
    pub fn new(terminal: TerminalSession, paths: Vec<PathBuf>) -> Self {
        let (tx, rx) = mpsc::unbounded_channel();
        let (raw_tx, raw_rx) = mpsc::unbounded_channel();
        let mut editor = Editor::default();
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        editor.set_workspace_root(workspace_root(&paths, &cwd));
        editor.set_workspace_ignored(paths.first().is_some_and(|path| is_git_ignored(path)));
        let mut startup_effects = vec![Effect::LoadConfig];
        // A directory argument names the workspace, not a buffer: opening it as a
        // file only ever produced `Is a directory`.
        startup_effects.extend(editor.open_paths(paths.into_iter().filter(|path| !path.is_dir())));
        Self {
            editor,
            tx,
            rx,
            raw_tx,
            raw_rx,
            pending_keys: KeyChordState::default(),
            startup_effects,
            terminal,
            lsp: std::collections::HashMap::new(),
            shell: None,
            rendered_line_count: 1,
            clipboard: X11Clipboard::spawn(),
            clipboard_absence_reported: false,
        }
    }

    /// Hand copied text to the OS clipboard, saying so when that cannot be done.
    /// A copy that silently goes nowhere is worse than no OS clipboard at all: the
    /// register still holds the text, so the editor's own paste keeps working and
    /// the user only finds out at the paste in another application.
    fn copy_to_os_clipboard(&mut self, text: &str) {
        let message = match &self.clipboard {
            Some(clipboard) => match clipboard.set(text) {
                Ok(()) => return,
                Err(error) => format!("Copy to the clipboard failed: {error}"),
            },
            None => {
                if self.clipboard_absence_reported {
                    return;
                }
                self.clipboard_absence_reported = true;
                "No X11 connection: the copy stays inside the editor".to_owned()
            }
        };
        let _ = self.tx.send(AppEvent::Error(message));
    }

    pub async fn run(&mut self) -> Result<()> {
        // Hover popups render Markdown/Rust with tree-sitter, whose queries compile
        // lazily on first use. Nothing is hovered at startup, so warm the caches now
        // (off the event loop) to avoid a stall on the first hover.
        tokio::task::spawn_blocking(crate::highlight::warm_hover_highlighting);
        let input_task = input::spawn(self.raw_tx.clone());
        let size = self.terminal.terminal_mut().size()?;
        self.editor.update(AppEvent::Resize {
            cols: size.width,
            rows: size.height,
        });
        self.draw()?;
        self.editor.take_dirty();
        for effect in std::mem::take(&mut self.startup_effects) {
            self.execute(effect).await?;
        }
        let mut disk_poll = DiskPollPolicy::new();
        let disk_check = tokio::time::sleep(disk_poll.period());
        tokio::pin!(disk_check);

        while !self.editor.should_quit() {
            tokio::select! {
                Some(raw) = self.raw_rx.recv() => {
                    if disk_poll.note_activity() {
                        disk_check
                            .as_mut()
                            .reset(tokio::time::Instant::now() + disk_poll.period());
                    }
                    // Handled here, not queued behind other events: the drain
                    // in `process_events` applies the keys still waiting in
                    // `raw_rx` straight away, so a key queued in `rx` would land
                    // after the ones typed after it ("hello" became "hlloe"
                    // whenever `select!` happened to take two keys in a row).
                    if let Some(event) =
                        translate(raw, &self.editor.focus(), &mut self.pending_keys)
                    {
                        self.process_events(event).await?;
                    }
                }
                Some(event) = self.rx.recv() => {
                    self.process_events(event).await?;
                }
                _ = &mut disk_check => {
                    let _ = self.tx.send(AppEvent::Tick);
                    let period = disk_poll.after_tick(self.editor.has_notifications());
                    disk_check
                        .as_mut()
                        .reset(tokio::time::Instant::now() + period);
                }
                else => break,
            }
        }

        input_task.abort();
        Ok(())
    }

    async fn process_events(&mut self, first: AppEvent) -> Result<()> {
        self.observe_runtime_event(&first);
        let mut effects = self.editor.update(first);
        // Drain every pending input and event before drawing, so a burst — e.g.
        // spinning the mouse wheel — collapses into a single redraw instead of
        // one per event. This matters most over SSH, where each redraw is a
        // network round-trip and a scroll repaint can be tens of KB.
        //
        // Bounded, because a command that never stops printing — `yes` — keeps
        // handing the drain more work than it can finish: the loop would never
        // reach the draw below, nor the effects that carry the Ctrl+C meant to
        // stop it.
        let deadline = Instant::now() + DRAIN_BUDGET;
        'drain: loop {
            let mut progressed = false;
            while let Ok(raw) = self.raw_rx.try_recv() {
                if let Some(event) = translate(raw, &self.editor.focus(), &mut self.pending_keys) {
                    self.observe_runtime_event(&event);
                    effects.extend(self.editor.update(event));
                }
                progressed = true;
            }
            while let Ok(event) = self.rx.try_recv() {
                self.observe_runtime_event(&event);
                effects.extend(self.editor.update(event));
                progressed = true;
                // Checked here and not only once around the loop: output arrives
                // faster than it can be drawn, so this queue never runs dry and
                // the pass has to stop itself.
                if Instant::now() >= deadline {
                    break 'drain;
                }
            }
            if !progressed {
                break;
            }
        }

        for effect in effects {
            self.execute(effect).await?;
        }

        if self.editor.take_dirty() {
            self.draw()?;
        }
        Ok(())
    }

    async fn execute(&mut self, effect: Effect) -> Result<()> {
        match effect {
            Effect::LoadConfig => {
                let tx = self.tx.clone();
                tokio::task::spawn_blocking(move || {
                    let result = load_config();
                    let _ = tx.send(AppEvent::ConfigLoaded(result));
                });
            }
            Effect::ReadFile { id, path } => {
                let tx = self.tx.clone();
                tokio::task::spawn_blocking(move || {
                    const LARGE_FILE_THRESHOLD: u64 = 10 * 1024 * 1024;
                    let is_large = fs::metadata(&path)
                        .map(|metadata| metadata.len() > LARGE_FILE_THRESHOLD)
                        .unwrap_or(false);
                    let event = if is_large {
                        let result = LargeFile::open(&path).and_then(|large| {
                            if large.validate_text() {
                                Ok(large)
                            } else {
                                Err(format!("Not UTF-8 text, cannot open: {}", path.display()))
                            }
                        });
                        IoEvent::LargeFileLoaded { id, result }
                    } else {
                        IoEvent::FileLoaded {
                            id,
                            result: read_utf8_file(&path),
                        }
                    };
                    let _ = tx.send(AppEvent::Io(event));
                    let _ = tx.send(AppEvent::Io(IoEvent::DiskStateObserved {
                        id,
                        result: disk_state(&path),
                    }));
                });
            }
            Effect::WriteFile {
                doc,
                path,
                contents,
                expected,
            } => {
                let tx = self.tx.clone();
                tokio::task::spawn_blocking(move || {
                    let result = match (expected, disk_state(&path)) {
                        (Some(expected), Ok(Some(current))) if expected != current => {
                            let _ = tx.send(AppEvent::Io(IoEvent::SaveConflict { id: doc, path }));
                            return;
                        }
                        (_, Err(error)) if path.exists() => Err(error),
                        _ => atomic_write(&path, contents.as_bytes()),
                    };
                    let saved = result.is_ok();
                    let _ = tx.send(AppEvent::Io(IoEvent::FileSaved { id: doc, result }));
                    if saved && let Ok(Some(state)) = disk_state(&path) {
                        let _ = tx.send(AppEvent::Io(IoEvent::DiskStateObserved {
                            id: doc,
                            result: Ok(Some(state)),
                        }));
                    }
                });
            }
            Effect::StartFileScan {
                root,
                respect_ignore_files,
                token,
            } => {
                let tx = self.tx.clone();
                tokio::task::spawn_blocking(move || {
                    let mut paths = Vec::new();
                    for entry in ignore::WalkBuilder::new(&root)
                        .hidden(true)
                        .git_ignore(respect_ignore_files)
                        .git_exclude(respect_ignore_files)
                        .ignore(respect_ignore_files)
                        .build()
                    {
                        match entry {
                            Ok(entry) if entry.file_type().is_some_and(|kind| kind.is_file()) => {
                                paths.push(entry.into_path());
                                if paths.len() >= 256 {
                                    let batch = std::mem::take(&mut paths);
                                    let _ = tx.send(AppEvent::FileScan(FileScanEvent::Batch {
                                        token,
                                        paths: batch,
                                    }));
                                }
                            }
                            Ok(_) => {}
                            Err(error) => {
                                let _ = tx.send(AppEvent::FileScan(FileScanEvent::Failed {
                                    token,
                                    error: format!("File scan failed: {error}"),
                                }));
                            }
                        }
                    }
                    if !paths.is_empty() {
                        let _ = tx.send(AppEvent::FileScan(FileScanEvent::Batch { token, paths }));
                    }
                    let _ = tx.send(AppEvent::FileScan(FileScanEvent::Done { token }));
                });
            }
            Effect::StartGrep {
                pattern,
                filters,
                root,
                token,
            } => {
                let tx = self.tx.clone();
                tokio::task::spawn_blocking(move || {
                    let pattern = match regex::Regex::new(&pattern) {
                        Ok(pattern) => pattern,
                        Err(error) => {
                            let _ = tx.send(AppEvent::Grep(GrepEvent::Failed {
                                token,
                                error: format!("Invalid search pattern: {error}"),
                            }));
                            return;
                        }
                    };
                    let mut walker = ignore::WalkBuilder::new(&root);
                    walker
                        .hidden(!filters.include_hidden)
                        .git_ignore(filters.respect_ignore_files)
                        .git_exclude(filters.respect_ignore_files)
                        .ignore(filters.respect_ignore_files);
                    // Prune the always-excluded directories (.git, target, …) so entire
                    // subtrees are skipped regardless of the user's exclude field.
                    let exclude_dirs = filters.exclude_dirs.clone();
                    walker.filter_entry(move |entry| {
                        !entry.file_type().is_some_and(|kind| kind.is_dir())
                            || !exclude_dirs
                                .iter()
                                .any(|dir| dir.as_str() == entry.file_name().to_string_lossy())
                    });
                    let mut hits = Vec::new();
                    for entry in walker.build().flatten() {
                        if !entry.file_type().is_some_and(|kind| kind.is_file()) {
                            continue;
                        }
                        // include/exclude follow `find -name`: shell globs on the file name.
                        let name = entry.file_name().to_string_lossy();
                        if !filters.include.is_empty()
                            && !filters
                                .include
                                .iter()
                                .any(|pattern| name_glob_match(pattern, &name))
                        {
                            continue;
                        }
                        if filters
                            .exclude
                            .iter()
                            .any(|pattern| name_glob_match(pattern, &name))
                        {
                            continue;
                        }
                        let Ok(file) = File::open(entry.path()) else {
                            continue;
                        };
                        for (line, result) in BufReader::new(file).lines().enumerate() {
                            let Ok(text) = result else { break };
                            if pattern.is_match(&text) {
                                hits.push(GrepHit {
                                    path: entry.path().to_path_buf(),
                                    line,
                                    text,
                                });
                                if hits.len() >= 128 {
                                    let batch = std::mem::take(&mut hits);
                                    let _ = tx.send(AppEvent::Grep(GrepEvent::Hits {
                                        token,
                                        hits: batch,
                                    }));
                                }
                            }
                        }
                    }
                    if !hits.is_empty() {
                        let _ = tx.send(AppEvent::Grep(GrepEvent::Hits { token, hits }));
                    }
                    let _ = tx.send(AppEvent::Grep(GrepEvent::Done { token }));
                });
            }
            Effect::ReplaceFiles {
                paths,
                pattern,
                replacement,
            } => {
                let tx = self.tx.clone();
                tokio::task::spawn_blocking(move || {
                    let result = (|| {
                        let pattern = regex::Regex::new(&pattern)
                            .map_err(|error| format!("Invalid search pattern: {error}"))?;
                        let mut changed = 0;
                        for path in paths {
                            let contents = read_utf8_file(&path)?;
                            let replaced = pattern.replace_all(&contents, replacement.as_str());
                            if replaced != contents {
                                atomic_write(&path, replaced.as_bytes())?;
                                changed += 1;
                            }
                        }
                        Ok(changed)
                    })();
                    let _ = tx.send(AppEvent::Io(IoEvent::DirectoryReplaceFinished { result }));
                });
            }
            Effect::ApplyFileEdits { path, edits_json } => {
                let tx = self.tx.clone();
                tokio::task::spawn_blocking(move || {
                    let result = apply_file_edits(&path, &edits_json).map(|()| path);
                    let _ = tx.send(AppEvent::Io(IoEvent::ExternalEditsFinished { result }));
                });
            }
            Effect::ComputeGitStatus { doc, path } => {
                let tx = self.tx.clone();
                tokio::task::spawn_blocking(move || {
                    let result = compute_git_info(&path);
                    let _ = tx.send(AppEvent::Git(GitEvent { doc, result }));
                });
            }
            Effect::RunShellcheck { doc, path } => {
                let tx = self.tx.clone();
                tokio::task::spawn_blocking(move || {
                    let diagnostics = run_shellcheck(&path);
                    let _ = tx.send(AppEvent::Shellcheck(ShellcheckEvent { doc, diagnostics }));
                });
            }
            Effect::CtagsDefinition {
                doc,
                symbol,
                root,
                side,
            } => {
                let tx = self.tx.clone();
                tokio::task::spawn_blocking(move || {
                    let location = ctags_definition(&symbol, &root);
                    let _ = tx.send(AppEvent::CtagsDefinition(CtagsDefinitionEvent {
                        doc,
                        side,
                        location,
                    }));
                });
            }
            Effect::SpawnLsp {
                server,
                language,
                command,
                root,
            } => self.spawn_lsp(server, language, command, root),
            Effect::LspSend { server, message } => {
                let parsed: Message = serde_json::from_str(&message)
                    .map_err(|error| crate::Error::Io(std::io::Error::other(error)))?;
                if let Some(handle) = self.lsp.get(&server) {
                    let _ = handle.sender.send(parsed);
                }
            }
            Effect::LspRequest {
                server,
                id,
                method,
                params,
            } => {
                let params = serde_json::from_str(&params)
                    .map_err(|error| crate::Error::Io(std::io::Error::other(error)))?;
                if let Some(handle) = self.lsp.get(&server) {
                    let _ = handle.sender.send(Message::Request(Request {
                        id: RequestId::from(id as i32),
                        method,
                        params,
                    }));
                }
            }
            Effect::ScheduleLspRestart { server, delay_ms } => {
                let tx = self.tx.clone();
                tokio::spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_millis(delay_ms)).await;
                    let _ = tx.send(AppEvent::Lsp(crate::lsp::LspEvent::RestartDue { server }));
                });
            }
            Effect::ScheduleSemanticRefresh {
                doc,
                version,
                delay_ms,
            } => {
                let tx = self.tx.clone();
                tokio::spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_millis(delay_ms)).await;
                    let _ = tx.send(AppEvent::Lsp(crate::lsp::LspEvent::SemanticRefreshDue {
                        doc,
                        version,
                    }));
                });
            }
            Effect::ListDirectory {
                path,
                respect_ignore_files,
            } => {
                let tx = self.tx.clone();
                tokio::task::spawn_blocking(move || {
                    let result = list_directory(&path, respect_ignore_files);
                    let _ = tx.send(AppEvent::Io(IoEvent::DirectoryListed { path, result }));
                });
            }
            Effect::ScheduleDragScroll { delay_ms } => {
                let tx = self.tx.clone();
                tokio::spawn(async move {
                    tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                    let _ = tx.send(AppEvent::DragScrollDue);
                });
            }
            Effect::ScheduleCompletionRefresh {
                doc,
                version,
                delay_ms,
            } => {
                let tx = self.tx.clone();
                tokio::spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_millis(delay_ms)).await;
                    let _ = tx.send(AppEvent::Lsp(crate::lsp::LspEvent::CompletionRefreshDue {
                        doc,
                        version,
                    }));
                });
            }
            Effect::ScheduleHoverProbe { doc, delay_ms } => {
                let tx = self.tx.clone();
                tokio::spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_millis(delay_ms)).await;
                    let _ = tx.send(AppEvent::Lsp(crate::lsp::LspEvent::HoverProbeDue { doc }));
                });
            }
            Effect::CheckDiskStates(files) => {
                let tx = self.tx.clone();
                tokio::task::spawn_blocking(move || {
                    for (id, path) in files {
                        let result = disk_state(&path);
                        let _ = tx.send(AppEvent::Io(IoEvent::DiskStateObserved { id, result }));
                    }
                });
            }
            Effect::ListPathCompletions { input, root, token } => {
                let tx = self.tx.clone();
                tokio::task::spawn_blocking(move || {
                    let _ = tx.send(AppEvent::FileScan(FileScanEvent::PathCompletions {
                        token,
                        paths: list_path_completions(&input, &root),
                    }));
                });
            }
            Effect::ResolveDirectPath { input, root } => {
                let tx = self.tx.clone();
                tokio::task::spawn_blocking(move || {
                    let expanded = if let Some(rest) = input.strip_prefix("~/") {
                        std::env::var_os("HOME")
                            .map(PathBuf::from)
                            .unwrap_or_else(|| root.clone())
                            .join(rest)
                    } else {
                        let path = PathBuf::from(&input);
                        if path.is_absolute() {
                            path
                        } else {
                            root.join(path)
                        }
                    };
                    let path = if expanded.exists() {
                        fs::canonicalize(&expanded).unwrap_or(expanded)
                    } else {
                        normalize_path(&expanded)
                    };
                    let canonical_root = fs::canonicalize(&root).unwrap_or(root);
                    let exists = path.is_file();
                    let parent_exists = path.parent().is_some_and(Path::is_dir);
                    let inside_root = path.starts_with(canonical_root);
                    let _ = tx.send(AppEvent::Io(IoEvent::DirectPathResolved {
                        path,
                        exists,
                        parent_exists,
                        inside_root,
                    }));
                });
            }
            Effect::SpawnShell {
                token,
                cols,
                rows,
                shell,
            } => self.spawn_shell(token, cols, rows, shell),
            Effect::TerminalInput(bytes) => {
                if let Some(shell) = &mut self.shell {
                    shell.writer.write_all(&bytes)?;
                    shell.writer.flush()?;
                }
            }
            Effect::TerminalResize { cols, rows } => {
                if let Some(shell) = &self.shell {
                    let size = Winsize {
                        ws_row: rows,
                        ws_col: cols,
                        ws_xpixel: 0,
                        ws_ypixel: 0,
                    };
                    // SAFETY: ioctl receives a valid PTY master fd and Winsize pointer.
                    unsafe {
                        nix::libc::ioctl(shell.writer.as_raw_fd(), nix::libc::TIOCSWINSZ, &size);
                    }
                }
            }
            Effect::ClipboardSystem(text) => self.copy_to_os_clipboard(&text),
            Effect::Quit => {}
        }
        Ok(())
    }

    fn spawn_lsp(&mut self, server: u64, language: String, command: Vec<String>, root: PathBuf) {
        if let Some(mut previous) = self.lsp.remove(&server) {
            let _ = previous.child.kill();
            let _ = previous.child.wait();
        }
        let Some(program) = command.first() else {
            return;
        };
        let mut child = match Command::new(program)
            .args(&command[1..])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
        {
            Ok(child) => child,
            Err(error) => {
                let message = if error.kind() == std::io::ErrorKind::NotFound {
                    "not found".to_owned()
                } else {
                    format!("Cannot start the {language} language server: {error}")
                };
                let _ = self.tx.send(AppEvent::Lsp(crate::lsp::LspEvent::Exited {
                    server,
                    error: Some(message),
                }));
                return;
            }
        };
        let Some(stdin) = child.stdin.take() else {
            return;
        };
        let Some(stdout) = child.stdout.take() else {
            return;
        };
        let (sender, receiver) = std::sync::mpsc::channel::<Message>();
        std::thread::spawn(move || {
            let mut stdin = stdin;
            while let Ok(message) = receiver.recv() {
                if message.write(&mut stdin).is_err() {
                    break;
                }
            }
        });
        let tx = self.tx.clone();
        let response_sender = sender.clone();
        let workspace_root = root.clone();
        std::thread::spawn(move || {
            let mut stdout = BufReader::new(stdout);
            loop {
                match Message::read(&mut stdout) {
                    Ok(Some(Message::Response(response))) if response.id.to_string() == "0" => {
                        let event = match parse_initialize_response(response) {
                            Ok(capabilities) => crate::lsp::LspEvent::Initialized {
                                server,
                                incremental_sync: capabilities.incremental_sync,
                                hover_provider: capabilities.hover_provider,
                                semantic_tokens_legend: capabilities.semantic_tokens_legend,
                                signature_help_triggers: capabilities.signature_help_triggers,
                                completion_triggers: capabilities.completion_triggers,
                            },
                            Err(error) => crate::lsp::LspEvent::InitializationFailed {
                                server,
                                error: Some(error),
                            },
                        };
                        let _ = tx.send(AppEvent::Lsp(event));
                    }
                    Ok(Some(Message::Response(response))) => {
                        if let Ok(id) = response.id.to_string().parse::<i64>() {
                            let result = response.error.map_or_else(
                                || Ok(response.result.unwrap_or_default()),
                                |error| Err(error.message),
                            );
                            let _ = tx
                                .send(AppEvent::Lsp(crate::lsp::LspEvent::Response { id, result }));
                        }
                    }
                    Ok(Some(Message::Notification(notification))) => {
                        handle_lsp_notification(server, notification, &tx);
                    }
                    Ok(Some(Message::Request(request))) => {
                        let response = lsp_client_response(request, &workspace_root);
                        let _ = response_sender.send(Message::Response(response));
                    }
                    Ok(None) => {
                        let _ = tx.send(AppEvent::Lsp(crate::lsp::LspEvent::Exited {
                            server,
                            error: None,
                        }));
                        break;
                    }
                    Err(error) => {
                        let _ = tx.send(AppEvent::Lsp(crate::lsp::LspEvent::Exited {
                            server,
                            error: Some(format!("LSP read error: {error}")),
                        }));
                        break;
                    }
                }
            }
        });
        let initialize = Message::Request(Request {
            id: RequestId::from(0i32),
            method: "initialize".to_owned(),
            params: serde_json::json!({
                "processId": std::process::id(),
                "rootUri": format!("file://{}", root.display()),
                "capabilities": {
                    "window": {"workDoneProgress": true},
                    "workspace": {
                        "configuration": true,
                        "workspaceFolders": true
                    },
                    "textDocument": {
                        "hover": {"contentFormat": ["markdown", "plaintext"]},
                        // No resolveSupport: without it a server has to send
                        // additionalTextEdits (the `use` line an auto-import
                        // needs) with the item itself, and we never have to
                        // resolve an item before applying it.
                        "completion": {
                            "completionItem": {
                                "snippetSupport": true,
                                "documentationFormat": ["markdown", "plaintext"]
                            },
                            // Requests say whether a trigger character or a
                            // Ctrl+Space asked for them.
                            "contextSupport": true
                        },
                        "signatureHelp": {
                            "signatureInformation": {
                                "documentationFormat": ["markdown", "plaintext"]
                            }
                        },
                        "semanticTokens": {
                            "requests": {"full": true},
                            "tokenTypes": [
                                "namespace", "type", "class", "enum", "interface", "struct",
                                "typeParameter", "parameter", "variable", "property",
                                "enumMember", "event", "function", "method", "macro", "keyword",
                                "modifier", "comment", "string", "number", "regexp", "operator",
                                "decorator"
                            ],
                            "tokenModifiers": [
                                "declaration", "definition", "readonly", "static", "deprecated",
                                "abstract", "async", "modification", "documentation", "defaultLibrary"
                            ],
                            "formats": ["relative"]
                        }
                    }
                },
                "workspaceFolders": [{
                    "uri": format!("file://{}", root.display()),
                    "name": root.file_name().and_then(|name| name.to_str()).unwrap_or("workspace")
                }],
                "clientInfo": {"name": "my_editor", "version": env!("CARGO_PKG_VERSION")}
            }),
        });
        let _ = sender.send(initialize);
        self.lsp.insert(server, LspHandle { sender, child });
        let _ = self.tx.send(AppEvent::Lsp(crate::lsp::LspEvent::Spawned {
            server,
            language,
        }));
    }

    fn spawn_shell(&mut self, token: u64, cols: u16, rows: u16, configured_shell: Option<String>) {
        if let Some(mut existing) = self.shell.take() {
            let _ = existing.child.kill();
            let _ = existing.child.wait();
        }
        let size = Winsize {
            ws_row: rows,
            ws_col: cols,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        let pty = match openpty(&size, None) {
            Ok(pty) => pty,
            Err(error) => {
                let _ = self.tx.send(AppEvent::Terminal(TerminalEvent::Exited {
                    token,
                    error: Some(format!("Cannot create a PTY: {error}")),
                }));
                return;
            }
        };
        let stdin = match pty.slave.try_clone() {
            Ok(fd) => Stdio::from(fd),
            Err(_) => return,
        };
        let stdout = match pty.slave.try_clone() {
            Ok(fd) => Stdio::from(fd),
            Err(_) => return,
        };
        let slave_fd = pty.slave.as_raw_fd();
        let shell =
            crate::status::shell_command(configured_shell.as_deref(), &crate::status::which);
        let mut shell_command = Command::new(shell);
        shell_command
            .stdin(stdin)
            .stdout(stdout)
            .stderr(Stdio::from(pty.slave));
        // SAFETY: This closure only performs async-signal-safe session/ioctl setup before exec.
        unsafe {
            shell_command.pre_exec(move || {
                nix::unistd::setsid().map_err(std::io::Error::other)?;
                if nix::libc::ioctl(slave_fd, nix::libc::TIOCSCTTY, 0) == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let child = match shell_command.spawn() {
            Ok(child) => child,
            Err(error) => {
                let _ = self.tx.send(AppEvent::Terminal(TerminalEvent::Exited {
                    token,
                    error: Some(format!("Cannot start the shell: {error}")),
                }));
                return;
            }
        };
        let master = File::from(pty.master);
        let mut reader = match master.try_clone() {
            Ok(reader) => reader,
            Err(_) => return,
        };
        let tx = self.tx.clone();
        let unread = Arc::new(AtomicUsize::new(0));
        let reader_unread = Arc::clone(&unread);
        std::thread::spawn(move || {
            let mut buffer = [0u8; 8192];
            loop {
                // Wait for the editor to work through what it already has. The
                // PTY fills while we wait, which is what makes the shell itself
                // block on write — the backpressure a terminal normally applies.
                while reader_unread.load(Ordering::Relaxed) > PTY_UNREAD_LIMIT {
                    std::thread::sleep(Duration::from_millis(2));
                }
                match reader.read(&mut buffer) {
                    Ok(0) => {
                        let _ = tx.send(AppEvent::Terminal(TerminalEvent::Exited {
                            token,
                            error: None,
                        }));
                        break;
                    }
                    Ok(read) => {
                        reader_unread.fetch_add(read, Ordering::Relaxed);
                        let _ = tx.send(AppEvent::Terminal(TerminalEvent::Output {
                            token,
                            bytes: buffer[..read].to_vec(),
                        }));
                    }
                    Err(error) if error.raw_os_error() == Some(nix::libc::EIO) => {
                        let _ = tx.send(AppEvent::Terminal(TerminalEvent::Exited {
                            token,
                            error: None,
                        }));
                        break;
                    }
                    Err(error) => {
                        let _ = tx.send(AppEvent::Terminal(TerminalEvent::Exited {
                            token,
                            error: Some(format!("PTY read error: {error}")),
                        }));
                        break;
                    }
                }
            }
        });
        self.shell = Some(ShellHandle {
            token,
            writer: master,
            child,
            unread,
        });
    }

    /// Reap the shell once its own reader reports it gone. A stale exit — from
    /// a session already replaced by [`Self::spawn_shell`] — must not tear down
    /// the handle that succeeded it.
    fn observe_runtime_event(&mut self, event: &AppEvent) {
        if let AppEvent::Terminal(TerminalEvent::Output { token, bytes }) = event
            && let Some(shell) = self.shell.as_ref().filter(|shell| shell.token == *token)
        {
            shell.unread.fetch_sub(bytes.len(), Ordering::Relaxed);
        }
        if let AppEvent::Terminal(TerminalEvent::Exited { token, .. }) = event
            && let Some(mut shell) = self.shell.take_if(|shell| shell.token == *token)
        {
            let _ = shell.child.wait();
        }
    }

    fn draw(&mut self) -> Result<()> {
        let line_count = self
            .editor
            .active_buffer()
            .map(|buffer| buffer.text.len_lines())
            .unwrap_or(1);
        let bottom_up = line_count > self.rendered_line_count;
        self.terminal
            .draw(bottom_up, |frame| render::draw(frame, &self.editor))?;
        self.rendered_line_count = line_count;
        Ok(())
    }
}

struct LspHandle {
    sender: std::sync::mpsc::Sender<Message>,
    child: Child,
}

struct ShellHandle {
    token: u64,
    writer: File,
    child: Child,
    /// Output the reader has handed over that the editor has not consumed yet.
    /// A command like `yes` writes faster than any screen can show it, and the
    /// reader waits on this rather than filling memory with a backlog nobody
    /// will ever read.
    unread: Arc<AtomicUsize>,
}

impl Drop for Runtime {
    fn drop(&mut self) {
        for handle in self.lsp.values_mut() {
            let _ = handle.child.kill();
            let _ = handle.child.wait();
        }
        if let Some(shell) = &mut self.shell {
            let _ = shell.child.kill();
            let _ = shell.child.wait();
        }
    }
}

fn handle_lsp_notification(
    server: u64,
    notification: Notification,
    tx: &mpsc::UnboundedSender<AppEvent>,
) {
    if notification.method == "textDocument/publishDiagnostics"
        && let Ok(params) = serde_json::from_value::<lsp_types::PublishDiagnosticsParams>(
            notification.params.clone(),
        )
    {
        let diagnostics = params
            .diagnostics
            .into_iter()
            .map(|diagnostic| crate::lsp::Diagnostic {
                line: diagnostic.range.start.line,
                character: diagnostic.range.start.character,
                end_line: diagnostic.range.end.line,
                end_character: diagnostic.range.end.character,
                severity: match diagnostic.severity {
                    Some(lsp_types::DiagnosticSeverity::ERROR) => {
                        crate::lsp::DiagnosticSeverity::Error
                    }
                    Some(lsp_types::DiagnosticSeverity::WARNING) => {
                        crate::lsp::DiagnosticSeverity::Warning
                    }
                    Some(lsp_types::DiagnosticSeverity::INFORMATION) => {
                        crate::lsp::DiagnosticSeverity::Information
                    }
                    _ => crate::lsp::DiagnosticSeverity::Hint,
                },
                message: diagnostic.message,
            })
            .collect();
        let _ = tx.send(AppEvent::Lsp(crate::lsp::LspEvent::Diagnostics {
            uri: params.uri.as_str().to_owned(),
            diagnostics,
        }));
    } else if notification.method == "$/progress"
        && let Some(token) = lsp_progress_token(&notification.params)
    {
        let _ = tx.send(AppEvent::Lsp(crate::lsp::LspEvent::Progress {
            server,
            token,
            message: lsp_progress_message(&notification.params),
        }));
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct InitializeCapabilities {
    incremental_sync: bool,
    hover_provider: bool,
    semantic_tokens_legend: Option<crate::lsp::SemanticTokensLegend>,
    signature_help_triggers: Vec<String>,
    completion_triggers: Vec<String>,
}

fn parse_initialize_response(
    response: Response,
) -> std::result::Result<InitializeCapabilities, String> {
    if let Some(error) = response.error {
        return Err(format!("LSP initialize failed: {}", error.message));
    }
    let value = response
        .result
        .ok_or_else(|| "LSP initialize returned no result".to_owned())?;
    let result = serde_json::from_value::<lsp_types::InitializeResult>(value)
        .map_err(|error| format!("Invalid LSP initialize result: {error}"))?;
    let incremental_sync = result
        .capabilities
        .text_document_sync
        .is_some_and(|sync| match sync {
            lsp_types::TextDocumentSyncCapability::Kind(kind) => {
                kind == lsp_types::TextDocumentSyncKind::INCREMENTAL
            }
            lsp_types::TextDocumentSyncCapability::Options(options) => {
                options.change == Some(lsp_types::TextDocumentSyncKind::INCREMENTAL)
            }
        });
    let hover_provider = matches!(
        result.capabilities.hover_provider,
        Some(lsp_types::HoverProviderCapability::Simple(true))
            | Some(lsp_types::HoverProviderCapability::Options(_))
    );
    let semantic_tokens_legend = result
        .capabilities
        .semantic_tokens_provider
        .map(|provider| match provider {
            lsp_types::SemanticTokensServerCapabilities::SemanticTokensOptions(options) => {
                options.legend
            }
            lsp_types::SemanticTokensServerCapabilities::SemanticTokensRegistrationOptions(
                options,
            ) => options.semantic_tokens_options.legend,
        })
        .map(|legend| crate::lsp::SemanticTokensLegend {
            token_types: legend
                .token_types
                .into_iter()
                .map(|token| token.as_str().to_owned())
                .collect(),
            token_modifiers: legend
                .token_modifiers
                .into_iter()
                .map(|modifier| modifier.as_str().to_owned())
                .collect(),
        });
    // A signature-help provider without explicit trigger characters still fires
    // on the conventional call punctuation.
    let signature_help_triggers = result
        .capabilities
        .signature_help_provider
        .map(|options| {
            options
                .trigger_characters
                .unwrap_or_else(|| vec!["(".to_owned(), ",".to_owned()])
        })
        .unwrap_or_default();
    let completion_triggers = result
        .capabilities
        .completion_provider
        .and_then(|options| options.trigger_characters)
        .unwrap_or_default();
    Ok(InitializeCapabilities {
        incremental_sync,
        hover_provider,
        semantic_tokens_legend,
        signature_help_triggers,
        completion_triggers,
    })
}

fn lsp_client_response(request: Request, root: &Path) -> Response {
    let result = match request.method.as_str() {
        "window/workDoneProgress/create"
        | "client/registerCapability"
        | "client/unregisterCapability" => Some(serde_json::Value::Null),
        "workspace/configuration" => {
            let count = request
                .params
                .get("items")
                .and_then(serde_json::Value::as_array)
                .map_or(0, Vec::len);
            Some(serde_json::Value::Array(vec![
                serde_json::Value::Null;
                count
            ]))
        }
        "workspace/workspaceFolders" => Some(serde_json::json!([{
            "uri": format!("file://{}", root.display()),
            "name": root.file_name().and_then(|name| name.to_str()).unwrap_or("workspace")
        }])),
        "workspace/applyEdit" => Some(serde_json::json!({
            "applied": false,
            "failureReason": "server-initiated edits are not supported"
        })),
        _ => {
            return Response {
                id: request.id,
                result: None,
                error: Some(ResponseError {
                    code: -32601,
                    message: format!("unsupported client method: {}", request.method),
                    data: None,
                }),
            };
        }
    };
    Response {
        id: request.id,
        result,
        error: None,
    }
}

fn lsp_progress_token(params: &serde_json::Value) -> Option<String> {
    let token = params.get("token")?;
    Some(
        token
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| token.to_string()),
    )
}

fn lsp_progress_message(params: &serde_json::Value) -> Option<String> {
    let value = params.get("value")?;
    if value.get("kind").and_then(serde_json::Value::as_str) == Some("end") {
        return None;
    }
    let title = value
        .get("title")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default();
    let message = value
        .get("message")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default();
    let percentage = value
        .get("percentage")
        .and_then(serde_json::Value::as_u64)
        .map(|value| format!(" {value}%"))
        .unwrap_or_default();
    let text = match (title.is_empty(), message.is_empty()) {
        (false, false) => format!("{title}: {message}{percentage}"),
        (false, true) => format!("{title}{percentage}"),
        (true, false) => format!("{message}{percentage}"),
        (true, true) => "updating".to_owned(),
    };
    Some(text)
}

/// Match a file name against a `find -name` style shell glob (`*` and `?`).
fn name_glob_match(pattern: &str, name: &str) -> bool {
    fn matches(pattern: &[char], name: &[char]) -> bool {
        match pattern.first() {
            None => name.is_empty(),
            Some('*') => {
                matches(&pattern[1..], name) || (!name.is_empty() && matches(pattern, &name[1..]))
            }
            Some('?') => !name.is_empty() && matches(&pattern[1..], &name[1..]),
            Some(character) => {
                !name.is_empty() && name[0] == *character && matches(&pattern[1..], &name[1..])
            }
        }
    }
    matches(
        &pattern.chars().collect::<Vec<_>>(),
        &name.chars().collect::<Vec<_>>(),
    )
}

/// `ls <typed-path>*`: the entries of the directory the input points at whose
/// names start with the part of the final component typed so far.
///
/// Capped because a completion list nobody can read is not worth building, and
/// directories like `/usr/bin` run to thousands of entries.
const MAX_PATH_COMPLETIONS: usize = 200;

fn list_path_completions(input: &str, root: &Path) -> Vec<PathBuf> {
    let expanded = expand_path_input(input, root);
    // A trailing separator means the directory itself was named, so list all of
    // it; otherwise the last component is a prefix to filter by.
    let (directory, prefix) = if input.ends_with('/') {
        (expanded, String::new())
    } else {
        let prefix = expanded
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        (
            expanded.parent().map(Path::to_path_buf).unwrap_or_default(),
            prefix,
        )
    };
    let Ok(entries) = fs::read_dir(&directory) else {
        return Vec::new();
    };
    let mut paths: Vec<_> = entries
        .flatten()
        .filter(|entry| {
            prefix.is_empty()
                || entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with(prefix.as_str())
        })
        .map(|entry| entry.path())
        .collect();
    paths.sort();
    paths.truncate(MAX_PATH_COMPLETIONS);
    paths
}

/// Resolve `~/`, absolute and workspace-relative inputs the same way
/// [`Effect::ResolveDirectPath`] does, so completion and confirmation agree on
/// what a typed path means.
fn expand_path_input(input: &str, root: &Path) -> PathBuf {
    if let Some(rest) = input.strip_prefix("~/") {
        return std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| root.to_path_buf())
            .join(rest);
    }
    let path = PathBuf::from(input);
    if path.is_absolute() {
        path
    } else {
        root.join(path)
    }
}

fn read_utf8_file(path: &std::path::Path) -> std::result::Result<String, String> {
    let bytes =
        std::fs::read(path).map_err(|error| format!("Cannot open {}: {error}", path.display()))?;
    if !crate::document::looks_like_text(&bytes) {
        return Err(format!("Not UTF-8 text, cannot open: {}", path.display()));
    }
    // The sample only rules the file out early; this validates all of it.
    String::from_utf8(bytes).map_err(|_| format!("Not UTF-8 text, cannot open: {}", path.display()))
}

fn apply_file_edits(path: &Path, edits_json: &str) -> std::result::Result<(), String> {
    let edits: Vec<lsp_types::TextEdit> = serde_json::from_str(edits_json)
        .map_err(|error| format!("Cannot read the language server's edits: {error}"))?;
    let mut contents = read_utf8_file(path)?;
    let rope = ropey::Rope::from_str(&contents);
    let mut replacements: Vec<_> = edits
        .into_iter()
        .map(|edit| {
            let start = crate::position::lsp_position_to_char_idx(
                &rope,
                edit.range.start.line as usize,
                edit.range.start.character as usize,
            );
            let end = crate::position::lsp_position_to_char_idx(
                &rope,
                edit.range.end.line as usize,
                edit.range.end.character as usize,
            );
            (
                rope.char_to_byte(start.0),
                rope.char_to_byte(end.0),
                edit.new_text,
            )
        })
        .collect();
    replacements.sort_by_key(|(start, _, _)| std::cmp::Reverse(*start));
    for (start, end, replacement) in replacements {
        contents.replace_range(start..end, &replacement);
    }
    atomic_write(path, contents.as_bytes())
}

/// Cadence of the external-change poll over open files. Every 2s while the user
/// is active; with no input the period doubles up to a minute, so an untouched
/// editor stops waking the process (each tick costs ~3 wakeups, which was the
/// whole idle CPU cost). Any input snaps it back, and a visible toast keeps the
/// fast cadence so it expires on time.
struct DiskPollPolicy {
    period: std::time::Duration,
}

impl DiskPollPolicy {
    const ACTIVE: std::time::Duration = std::time::Duration::from_secs(2);
    const MAX: std::time::Duration = std::time::Duration::from_secs(60);

    fn new() -> Self {
        Self {
            period: Self::ACTIVE,
        }
    }

    fn period(&self) -> std::time::Duration {
        self.period
    }

    /// Input arrived. Returns true when the poll had backed off, so the caller
    /// re-arms the timer to fire at the active cadence instead of waiting out a
    /// long idle period.
    fn note_activity(&mut self) -> bool {
        let backed_off = self.period > Self::ACTIVE;
        self.period = Self::ACTIVE;
        backed_off
    }

    /// A poll just fired; returns how long to wait for the next one.
    fn after_tick(&mut self, toast_visible: bool) -> std::time::Duration {
        self.period = if toast_visible {
            Self::ACTIVE
        } else {
            (self.period * 2).min(Self::MAX)
        };
        self.period
    }
}

/// Observe a file's on-disk state. A missing file is not an error: opening a
/// path in order to create it is a normal workflow, so `NotFound` maps to
/// `Ok(None)` ("no file on disk yet") rather than a status-line error.
fn disk_state(path: &Path) -> std::result::Result<Option<DiskState>, String> {
    let metadata = match fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(format!("Cannot stat {}: {error}", path.display()));
        }
    };
    let modified = metadata
        .modified()
        .map_err(|error| format!("Cannot read the mtime of {}: {error}", path.display()))?;
    let modified_nanos = modified
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    Ok(Some(DiskState {
        size: metadata.len(),
        modified_nanos,
    }))
}

fn normalize_path(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
            other => normalized.push(other.as_os_str()),
        }
    }
    normalized
}

/// Decide where the editor "opens" from the command-line arguments.
///
/// A file argument opens in the directory that contains it; a directory
/// argument opens in that directory as given. With no path at all we open in the
/// current working directory. In every case the argument (or the cwd) is taken
/// at face value and is never widened up to the enclosing git/project root.
/// Where the workspace is, from the first argument and the directory the editor
/// was started in.
///
/// - No argument: where it was started.
/// - A directory: exactly that directory. Naming one is how the scope is chosen
///   — a subdirectory of a large repository, so the picker and the search are
///   not wading through all of it — and widening it would take that away.
/// - A file: its directory is incidental, so the walk goes up to the repository
///   it belongs to, but no further than the directory the editor was started in.
///   Starting from a file used to leave the workspace as narrow as `src/`, where
///   the picker could not see `Cargo.toml` and the log's relative paths missed.
///   `.git` is the mark rather than `Cargo.toml` and its kin: a crate inside a
///   workspace has its own manifest, and stopping there is narrower than wanted.
fn workspace_root(paths: &[PathBuf], cwd: &Path) -> PathBuf {
    let Some(path) = paths.first() else {
        return cwd.to_path_buf();
    };
    if path.is_dir() {
        return path.clone();
    }
    let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    else {
        return cwd.to_path_buf();
    };
    parent
        .ancestors()
        .find(|directory| *directory == cwd || directory.join(".git").exists())
        .unwrap_or(parent)
        .to_path_buf()
}

/// One folder's entries for the file tree, folders first and then files, each
/// in name order regardless of case. Filtered the way the file picker's walk is
/// — hidden entries out, ignore files honoured unless the workspace itself sits
/// in an ignored tree — so the tree shows the same files the picker can find.
fn list_directory(
    path: &Path,
    respect_ignore_files: bool,
) -> std::result::Result<Vec<TreeEntry>, String> {
    let mut entries = Vec::new();
    let mut error = None;
    let walk = ignore::WalkBuilder::new(path)
        .max_depth(Some(1))
        .hidden(true)
        .git_ignore(respect_ignore_files)
        .git_exclude(respect_ignore_files)
        .ignore(respect_ignore_files)
        .build();
    // The first entry is the folder itself.
    for entry in walk.skip(1) {
        match entry {
            Ok(entry) => entries.push(TreeEntry {
                name: entry.file_name().to_string_lossy().into_owned(),
                // Followed, so a symlink to a folder opens like one.
                is_dir: entry.path().is_dir(),
                path: entry.into_path(),
            }),
            Err(failure) => {
                error.get_or_insert_with(|| format!("Cannot list {}: {failure}", path.display()));
            }
        }
    }
    if entries.is_empty()
        && let Some(error) = error
    {
        return Err(error);
    }
    entries.sort_by(|left, right| {
        right
            .is_dir
            .cmp(&left.is_dir)
            .then_with(|| left.name.to_lowercase().cmp(&right.name.to_lowercase()))
    });
    Ok(entries)
}

/// Whether `path` is excluded by a `.gitignore` rule. Opening such a path means
/// the workspace root sits inside an ignored subtree (`target/`, `node_modules/`,
/// …); the file picker and search must then ignore the ignore files, or the walk
/// comes back empty. Returns false outside a git repository or when git is absent.
fn is_git_ignored(path: &Path) -> bool {
    let directory = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    Command::new("git")
        .arg("-C")
        .arg(directory)
        .args(["check-ignore", "-q", "--"])
        .arg(path)
        // Outside a repository git says so on stderr, which would land on the
        // editor's screen: only the exit status is wanted.
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

/// Run shellcheck over `path` and return its findings as editor diagnostics.
/// Returns an empty vector — which clears any prior warnings — when shellcheck is
/// not installed, cannot be launched, or emits output we can't parse, so a
/// missing tool silently disables the feature rather than surfacing errors.
fn run_shellcheck(path: &Path) -> Vec<crate::lsp::Diagnostic> {
    if crate::status::which("shellcheck").is_none() {
        return Vec::new();
    }
    // shellcheck infers the dialect from the shebang. Startup files like .bashrc
    // have none, so without a hint every save reported SC2148 ("shell unknown");
    // the editor has already classified the file as bash, so pass that on.
    let has_shebang = File::open(path)
        .ok()
        .and_then(|file| {
            let mut first = String::new();
            BufReader::new(file).read_line(&mut first).ok()?;
            Some(first.starts_with("#!"))
        })
        .unwrap_or(true);
    let mut command = Command::new("shellcheck");
    command.arg("--format=json1");
    if !has_shebang {
        command.arg("--shell=bash");
    }
    let Ok(output) = command.arg("--").arg(path).output() else {
        return Vec::new();
    };
    // shellcheck exits non-zero when it reports findings, so the status is
    // ignored; the findings are on stdout regardless.
    parse_shellcheck(&output.stdout)
}

#[derive(serde::Deserialize)]
struct ShellcheckOutput {
    comments: Vec<ShellcheckComment>,
}

#[derive(serde::Deserialize)]
struct ShellcheckComment {
    line: u32,
    #[serde(rename = "endLine")]
    end_line: u32,
    column: u32,
    #[serde(rename = "endColumn")]
    end_column: u32,
    level: String,
    code: u32,
    message: String,
}

/// Map shellcheck's `json1` output to diagnostics. shellcheck lines/columns are
/// 1-based; the editor's diagnostics are 0-based (LSP convention), hence the
/// shift. The `SCxxxx` code is prefixed so the wiki rule is identifiable.
fn parse_shellcheck(stdout: &[u8]) -> Vec<crate::lsp::Diagnostic> {
    let Ok(parsed) = serde_json::from_slice::<ShellcheckOutput>(stdout) else {
        return Vec::new();
    };
    parsed
        .comments
        .into_iter()
        .map(|comment| {
            let severity = match comment.level.as_str() {
                "error" => crate::lsp::DiagnosticSeverity::Error,
                "warning" => crate::lsp::DiagnosticSeverity::Warning,
                "info" => crate::lsp::DiagnosticSeverity::Information,
                _ => crate::lsp::DiagnosticSeverity::Hint, // "style"
            };
            crate::lsp::Diagnostic {
                line: comment.line.saturating_sub(1),
                character: comment.column.saturating_sub(1),
                end_line: comment.end_line.saturating_sub(1),
                end_character: comment.end_column.saturating_sub(1),
                severity,
                message: format!("SC{}: {}", comment.code, comment.message),
            }
        })
        .collect()
}

/// Find `symbol`'s definition under `root` with ctags, returning the target file
/// and its 0-based line. Returns None when ctags is absent, fails, or has no tag
/// for the symbol — the editor then reports "not found". Scans the workspace on
/// each call (no cached tag file yet), restricted to the languages the editor
/// targets; csh is mapped onto the Sh parser, which ctags does not do by default.
fn ctags_definition(symbol: &str, root: &Path) -> Option<(PathBuf, u32)> {
    crate::status::which("ctags")?;
    let output = Command::new("ctags")
        .args([
            "--output-format=json",
            "--fields=+n",
            "--languages=Python,C,Sh,Rust,Tcl",
            // Extensions the editor maps to these languages beyond ctags' own
            // defaults (see Config::default): csh variants under Sh, the EDA Tcl
            // dialects under Tcl, Python stubs. Extensionless startup files have
            // nothing to map and stay unindexed.
            "--langmap=Sh:+.csh.tcsh,Tcl:+.sdc.xdc.upf.cpf.do.tm.itcl,Python:+.pyi.pyw",
            "-R",
            "-f",
            "-",
        ])
        .arg(root)
        .output()
        .ok()?;
    parse_ctags_definition(&output.stdout, symbol)
}

#[derive(serde::Deserialize)]
struct CtagsTag {
    #[serde(rename = "_type")]
    entry_type: String,
    name: String,
    path: String,
    line: Option<u32>,
}

/// Pick the first tag whose name matches `symbol` from ctags `json` output (one
/// JSON object per line) and return its path and 0-based line.
fn parse_ctags_definition(stdout: &[u8], symbol: &str) -> Option<(PathBuf, u32)> {
    stdout.split(|byte| *byte == b'\n').find_map(|line| {
        let tag: CtagsTag = serde_json::from_slice(line).ok()?;
        if tag.entry_type == "tag" && tag.name == symbol {
            tag.line
                .map(|line| (PathBuf::from(tag.path), line.saturating_sub(1)))
        } else {
            None
        }
    })
}

fn compute_git_info(path: &Path) -> std::result::Result<GitInfo, String> {
    let directory = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let file = path
        .file_name()
        .ok_or_else(|| format!("No git status for this path: {}", path.display()))?;

    let status_output = Command::new("git")
        .arg("-C")
        .arg(directory)
        .args(["status", "--porcelain", "--"])
        .arg(file)
        .output()
        .map_err(|error| format!("Cannot run git status: {error}"))?;
    if !status_output.status.success() {
        return Err(String::from_utf8_lossy(&status_output.stderr)
            .trim()
            .to_owned());
    }

    let branch_output = Command::new("git")
        .arg("-C")
        .arg(directory)
        .args(["branch", "--show-current"])
        .output()
        .map_err(|error| format!("Cannot run git branch: {error}"))?;
    let mut branch = nonempty_output(&branch_output.stdout);
    if branch.is_none() {
        let head_output = Command::new("git")
            .arg("-C")
            .arg(directory)
            .args(["rev-parse", "--short", "HEAD"])
            .output()
            .map_err(|error| format!("Cannot run git rev-parse: {error}"))?;
        branch = nonempty_output(&head_output.stdout).map(|head| format!("detached@{head}"));
    }

    let diff_output = Command::new("git")
        .arg("-C")
        .arg(directory)
        .args(["diff", "--unified=0", "HEAD", "--"])
        .arg(file)
        .output()
        .map_err(|error| format!("Cannot run git diff: {error}"))?;
    let lines = if diff_output.status.success() {
        parse_git_diff(&String::from_utf8_lossy(&diff_output.stdout))
    } else {
        Vec::new()
    };

    Ok(GitInfo {
        lines,
        branch,
        status: parse_git_file_status(&String::from_utf8_lossy(&status_output.stdout)),
    })
}

fn nonempty_output(output: &[u8]) -> Option<String> {
    let value = String::from_utf8_lossy(output).trim().to_owned();
    (!value.is_empty()).then_some(value)
}

fn parse_git_file_status(status: &str) -> Option<String> {
    let code = status.lines().next()?.get(..2)?.trim();
    (!code.is_empty()).then(|| code.to_owned())
}

fn parse_git_diff(diff: &str) -> Vec<GitLine> {
    let mut lines = Vec::new();
    for line in diff.lines() {
        let Some(hunk) = line.strip_prefix("@@ ") else {
            continue;
        };
        let mut ranges = hunk.split_whitespace();
        let old_count = ranges
            .find(|part| part.starts_with('-'))
            .and_then(|range| range.split_once(',').map(|(_, count)| count))
            .and_then(|count| count.parse::<usize>().ok())
            .unwrap_or(1);
        let Some(plus) = ranges.find(|part| part.starts_with('+')) else {
            continue;
        };
        let mut parts = plus.trim_start_matches('+').split(',');
        let start = parts
            .next()
            .and_then(|value| value.parse::<usize>().ok())
            .unwrap_or(1);
        let count = parts
            .next()
            .and_then(|value| value.parse::<usize>().ok())
            .unwrap_or(1);
        if count == 0 {
            lines.push(GitLine {
                line: start.saturating_sub(1),
                kind: GitLineKind::Deleted,
            });
        } else {
            let kind = if old_count == 0 {
                GitLineKind::Added
            } else {
                GitLineKind::Modified
            };
            for current in start..start + count {
                lines.push(GitLine {
                    line: current.saturating_sub(1),
                    kind,
                });
            }
        }
    }
    lines
}

fn load_config() -> std::result::Result<Config, String> {
    let Some(home) = std::env::var_os("HOME") else {
        return Ok(Config::default());
    };
    let path = PathBuf::from(home).join(".my_editor_rc.toml");
    let contents = match fs::read_to_string(&path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Config::default()),
        Err(error) => {
            return Err(format!(
                "Cannot read the config {}: {error}",
                path.display()
            ));
        }
    };
    toml::from_str::<Config>(&contents)
        .map(Config::merged_with_defaults)
        .map_err(|error| format!("Invalid config {}: {error}", path.display()))
}

fn atomic_write(path: &Path, contents: &[u8]) -> std::result::Result<(), String> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    if !parent.is_dir() {
        return Err(format!("No such directory: {}", parent.display()));
    }
    let existing_permissions = fs::metadata(path)
        .ok()
        .map(|metadata| metadata.permissions());
    let mut temporary = None;
    for attempt in 0..100u32 {
        let name = format!(".my_editor.{}.{}.tmp", std::process::id(), attempt);
        let candidate = parent.join(name);
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&candidate)
        {
            Ok(file) => {
                temporary = Some((candidate, file));
                break;
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(format!("Cannot create a temporary file: {error}")),
        }
    }
    let Some((temporary_path, mut file)) = temporary else {
        return Err("Cannot name a temporary file to save through".to_owned());
    };
    let write_result = (|| {
        file.write_all(contents)?;
        file.sync_all()?;
        if let Some(permissions) = existing_permissions {
            fs::set_permissions(&temporary_path, permissions)?;
        }
        fs::rename(&temporary_path, path)?;
        File::open(parent)?.sync_all()?;
        Ok::<(), std::io::Error>(())
    })();
    if let Err(error) = write_result {
        let _ = fs::remove_file(&temporary_path);
        return Err(format!("Cannot save {}: {error}", path.display()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_completions_list_the_named_directory_filtered_by_the_typed_prefix() {
        let root = std::env::temp_dir().join(format!("my_editor_paths_{}", std::process::id()));
        let nested = root.join("nested");
        fs::create_dir_all(&nested).unwrap();
        for name in ["alpha.rs", "album.rs", "beta.rs"] {
            fs::write(nested.join(name), "").unwrap();
        }

        let absolute = format!("{}/al", nested.display());
        let names = |paths: Vec<PathBuf>| -> Vec<String> {
            paths
                .iter()
                .map(|path| path.file_name().unwrap().to_string_lossy().into_owned())
                .collect()
        };

        // A prefix keeps only the entries that start with it, sorted.
        assert_eq!(
            names(list_path_completions(&absolute, Path::new("/"))),
            vec!["album.rs".to_owned(), "alpha.rs".to_owned()]
        );
        // A trailing separator names the directory itself, so everything shows.
        assert_eq!(
            names(list_path_completions(
                &format!("{}/", nested.display()),
                Path::new("/")
            )),
            vec![
                "album.rs".to_owned(),
                "alpha.rs".to_owned(),
                "beta.rs".to_owned()
            ]
        );
        // A relative input resolves against the workspace root, not the cwd.
        assert_eq!(
            names(list_path_completions("nested/be", &root)),
            vec!["beta.rs".to_owned()]
        );
        assert!(list_path_completions("/no/such/directory/x", &root).is_empty());

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_folder_lists_folders_first_without_what_git_ignores() {
        let root = std::env::temp_dir().join(format!("my_editor_tree_{}", std::process::id()));
        fs::create_dir_all(root.join(".git")).unwrap();
        fs::create_dir_all(root.join("src")).unwrap();
        fs::create_dir_all(root.join("target")).unwrap();
        fs::write(root.join(".gitignore"), "target/\n").unwrap();
        fs::write(root.join("b.txt"), "").unwrap();
        fs::write(root.join("A.txt"), "").unwrap();
        fs::write(root.join(".hidden"), "").unwrap();
        let names = |respect| {
            list_directory(&root, respect)
                .unwrap()
                .into_iter()
                .map(|entry| (entry.name, entry.is_dir))
                .collect::<Vec<_>>()
        };

        // Folders first, then files, by name whatever the case; hidden entries
        // and what the repository ignores are left out, as in the picker.
        assert_eq!(
            names(true),
            vec![
                ("src".to_owned(), true),
                ("A.txt".to_owned(), false),
                ("b.txt".to_owned(), false),
            ]
        );
        // A workspace inside an ignored tree shows everything, as the picker
        // does in the same case.
        assert!(names(false).contains(&("target".to_owned(), true)));

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn workspace_root_follows_the_argument_kind() {
        let root = std::env::temp_dir().join(format!("my_editor_root_{}", std::process::id()));
        let nested = root.join("nested");
        fs::create_dir_all(&nested).unwrap();
        let file = nested.join("main.rs");
        fs::write(&file, "").unwrap();

        // Outside any repository and outside where it started: the file's own
        // directory, as before.
        // (Only compared, never visited, so it need not exist.)
        let elsewhere = PathBuf::from("/somewhere/else");
        assert_eq!(
            workspace_root(std::slice::from_ref(&file), &elsewhere),
            nested
        );
        // A directory argument opens in that directory as given.
        assert_eq!(
            workspace_root(std::slice::from_ref(&nested), &elsewhere),
            nested
        );

        // Inside a repository: up to its root — `src/` alone hid `Cargo.toml`
        // from the picker.
        fs::create_dir_all(root.join(".git")).unwrap();
        assert_eq!(
            workspace_root(std::slice::from_ref(&file), &elsewhere),
            root
        );
        // But never past where the editor was started: `cd` into part of a large
        // repository is how its scope is narrowed.
        assert_eq!(workspace_root(std::slice::from_ref(&file), &nested), nested);
        // And a directory named outright is never widened to the repository.
        assert_eq!(workspace_root(std::slice::from_ref(&nested), &root), nested);
        // No argument: where it was started.
        assert_eq!(workspace_root(&[], &nested), nested);

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn parse_shellcheck_maps_levels_and_shifts_to_zero_based() {
        let json = br#"{"comments":[
            {"file":"x.sh","line":1,"endLine":1,"column":6,"endColumn":16,"level":"warning","code":2154,"message":"undquoted is referenced but not assigned.","fix":null},
            {"file":"x.sh","line":2,"endLine":2,"column":6,"endColumn":8,"level":"info","code":2086,"message":"Double quote to prevent globbing.","fix":null}
        ]}"#;

        let diagnostics = parse_shellcheck(json);

        assert_eq!(diagnostics.len(), 2);
        // 1-based (line 1, col 6..16) becomes 0-based (line 0, col 5..15).
        assert_eq!(diagnostics[0].line, 0);
        assert_eq!(diagnostics[0].character, 5);
        assert_eq!(diagnostics[0].end_character, 15);
        assert_eq!(
            diagnostics[0].severity,
            crate::lsp::DiagnosticSeverity::Warning
        );
        assert!(diagnostics[0].message.starts_with("SC2154: "));
        // "info" maps to Information.
        assert_eq!(
            diagnostics[1].severity,
            crate::lsp::DiagnosticSeverity::Information
        );
    }

    #[test]
    fn parse_shellcheck_returns_empty_on_garbage() {
        assert!(parse_shellcheck(b"not json").is_empty());
    }

    #[test]
    fn parse_ctags_picks_the_named_tag_and_shifts_to_zero_based() {
        let json = concat!(
            r#"{"_type": "ptag", "name": "TAG_FILE_FORMAT", "path": "x", "pattern": "2"}"#,
            "\n",
            r#"{"_type": "tag", "name": "greet", "path": "/tmp/x.tcl", "pattern": "/^proc greet/", "line": 3}"#,
            "\n",
        );

        // 1-based line 3 becomes 0-based line 2.
        assert_eq!(
            parse_ctags_definition(json.as_bytes(), "greet"),
            Some((PathBuf::from("/tmp/x.tcl"), 2))
        );
        // A name with no tag returns nothing, and pseudo-tags are ignored.
        assert_eq!(parse_ctags_definition(json.as_bytes(), "missing"), None);
        assert_eq!(
            parse_ctags_definition(json.as_bytes(), "TAG_FILE_FORMAT"),
            None
        );
    }

    #[test]
    fn name_glob_matches_like_find_dash_name() {
        assert!(name_glob_match("*.rs", "main.rs"));
        assert!(!name_glob_match("*.rs", "main.toml"));
        assert!(name_glob_match("mod?.rs", "mod1.rs"));
        assert!(!name_glob_match("mod?.rs", "mod.rs"));
        assert!(name_glob_match("*test*", "my_test_file"));
        assert!(name_glob_match("exact", "exact"));
    }

    #[test]
    fn git_status_parser_keeps_the_two_column_porcelain_code() {
        assert_eq!(parse_git_file_status(" M file.rs\n"), Some("M".to_owned()));
        assert_eq!(parse_git_file_status("MM file.rs\n"), Some("MM".to_owned()));
        assert_eq!(parse_git_file_status("?? file.rs\n"), Some("??".to_owned()));
        assert_eq!(parse_git_file_status(""), None);
    }

    #[test]
    fn git_diff_parser_distinguishes_added_and_modified_hunks() {
        let lines = parse_git_diff("@@ -0,0 +1,2 @@\n+one\n+two\n@@ -4 +6 @@\n-old\n+new\n");

        assert_eq!(lines[0].kind, GitLineKind::Added);
        assert_eq!(lines[1].kind, GitLineKind::Added);
        assert_eq!(lines[2].kind, GitLineKind::Modified);
    }

    #[test]
    fn lsp_progress_parser_returns_readable_state_and_detects_end() {
        assert_eq!(
            lsp_progress_message(&serde_json::json!({
                "token": "index",
                "value": {
                    "kind": "report",
                    "title": "Indexing",
                    "message": "workspace",
                    "percentage": 40
                }
            })),
            Some("Indexing: workspace 40%".to_owned())
        );
        assert_eq!(
            lsp_progress_message(&serde_json::json!({"token": "index", "value": {"kind": "end"}})),
            None
        );
        assert_eq!(
            lsp_progress_token(&serde_json::json!({"token": "index"})),
            Some("index".to_owned())
        );
    }

    #[test]
    fn initialize_errors_are_not_accepted_as_initialized() {
        let response = Response {
            id: RequestId::from(0),
            result: None,
            error: Some(ResponseError {
                code: -32002,
                message: "not ready".to_owned(),
                data: None,
            }),
        };

        assert_eq!(
            parse_initialize_response(response),
            Err("LSP initialize failed: not ready".to_owned())
        );
    }

    #[test]
    fn initialize_capabilities_include_hover_support() {
        let response = Response {
            id: RequestId::from(0),
            result: Some(serde_json::json!({
                "capabilities": {
                    "hoverProvider": true,
                    "textDocumentSync": 2
                }
            })),
            error: None,
        };

        assert_eq!(
            parse_initialize_response(response),
            Ok(InitializeCapabilities {
                incremental_sync: true,
                hover_provider: true,
                semantic_tokens_legend: None,
                signature_help_triggers: Vec::new(),
                completion_triggers: Vec::new(),
            })
        );
    }

    #[test]
    fn initialize_capabilities_keep_completion_trigger_characters() {
        let response = Response {
            id: RequestId::from(0),
            result: Some(serde_json::json!({
                "capabilities": {
                    "completionProvider": {"triggerCharacters": [".", ":", "'"]}
                }
            })),
            error: None,
        };

        let capabilities = parse_initialize_response(response).unwrap();

        // These are what lets `value.` ask for its methods with nothing typed.
        assert_eq!(capabilities.completion_triggers, vec![".", ":", "'"]);
    }

    #[test]
    fn initialize_capabilities_keep_semantic_token_legend() {
        let response = Response {
            id: RequestId::from(0),
            result: Some(serde_json::json!({
                "capabilities": {
                    "hoverProvider": true,
                    "textDocumentSync": 2,
                    "semanticTokensProvider": {
                        "legend": {
                            "tokenTypes": ["unresolvedReference", "function"],
                            "tokenModifiers": ["deprecated"]
                        },
                        "full": true
                    }
                }
            })),
            error: None,
        };

        assert_eq!(
            parse_initialize_response(response),
            Ok(InitializeCapabilities {
                incremental_sync: true,
                hover_provider: true,
                semantic_tokens_legend: Some(crate::lsp::SemanticTokensLegend {
                    token_types: vec!["unresolvedReference".to_owned(), "function".to_owned()],
                    token_modifiers: vec!["deprecated".to_owned()],
                }),
                signature_help_triggers: Vec::new(),
                completion_triggers: Vec::new(),
            })
        );
    }

    #[test]
    fn client_answers_lsp_progress_and_configuration_requests() {
        let progress = lsp_client_response(
            Request {
                id: RequestId::from(3),
                method: "window/workDoneProgress/create".to_owned(),
                params: serde_json::json!({"token": "index"}),
            },
            Path::new("/workspace"),
        );
        assert_eq!(progress.result, Some(serde_json::Value::Null));

        let configuration = lsp_client_response(
            Request {
                id: RequestId::from(4),
                method: "workspace/configuration".to_owned(),
                params: serde_json::json!({"items": [{}, {}]}),
            },
            Path::new("/workspace"),
        );
        assert_eq!(configuration.result, Some(serde_json::json!([null, null])));
    }

    #[test]
    fn disk_poll_backs_off_while_idle_and_snaps_back_on_input() {
        use std::time::Duration;
        let mut policy = DiskPollPolicy::new();
        assert_eq!(policy.period(), Duration::from_secs(2));

        // Idle: 2 → 4 → 8 → 16 → 32 → 60, capped.
        let periods: Vec<u64> = (0..6).map(|_| policy.after_tick(false).as_secs()).collect();
        assert_eq!(periods, vec![4, 8, 16, 32, 60, 60]);

        // Any input restores the active cadence and reports the backoff so the
        // timer gets re-armed promptly.
        assert!(policy.note_activity());
        assert_eq!(policy.period(), Duration::from_secs(2));
        assert!(!policy.note_activity(), "already active: nothing to re-arm");
    }

    #[test]
    fn disk_poll_stays_fast_while_a_toast_is_visible() {
        let mut policy = DiskPollPolicy::new();
        policy.after_tick(false);
        policy.after_tick(false);
        assert_eq!(policy.after_tick(true).as_secs(), 2);
    }

    #[test]
    fn atomic_write_replaces_contents_and_preserves_permissions() {
        let directory = std::env::temp_dir().join(format!(
            "my_editor_atomic_write_{}_{}",
            std::process::id(),
            std::thread::current().name().unwrap_or("test")
        ));
        fs::create_dir_all(&directory).unwrap();
        let path = directory.join("file.txt");
        fs::write(&path, "old").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();

        atomic_write(&path, b"new contents").unwrap();

        assert_eq!(fs::read_to_string(&path).unwrap(), "new contents");
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o640
        );
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn file_edits_use_lsp_utf16_positions() {
        let directory = std::env::temp_dir().join(format!(
            "my_editor_lsp_edit_{}_{}",
            std::process::id(),
            std::thread::current().name().unwrap_or("test")
        ));
        fs::create_dir_all(&directory).unwrap();
        let path = directory.join("file.txt");
        fs::write(&path, "a😀b\n").unwrap();
        let edits = vec![lsp_types::TextEdit {
            range: lsp_types::Range {
                start: lsp_types::Position::new(0, 1),
                end: lsp_types::Position::new(0, 3),
            },
            new_text: "X".to_owned(),
        }];

        apply_file_edits(&path, &serde_json::to_string(&edits).unwrap()).unwrap();

        assert_eq!(fs::read_to_string(&path).unwrap(), "aXb\n");
        fs::remove_dir_all(directory).unwrap();
    }
}
