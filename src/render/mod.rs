use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph},
};

use crate::{
    diff::{DiffKind, Segment, aligned, rope_lines, word_segments},
    editor::{ActiveBuffer, Editor},
    position::{char_idx_to_display_pos, display_col_after},
};

/// Stands in for the usual status line, which reports on an editable buffer a
/// large file does not have.
const LARGE_FILE_STATUS: &str = "<read only> large file";

const BG: Color = Color::Rgb(0x16, 0x18, 0x21);
const FG: Color = Color::Rgb(0xc6, 0xc8, 0xd1);
const MUTED: Color = Color::Rgb(0x6b, 0x70, 0x89);
/// The caret's own line number, drawn white against the muted rest of the
/// gutter so the cursor row is findable at a glance — including while focus is
/// in the find pane or the shell, where the terminal cursor sits elsewhere.
const CURRENT_LINE_NUMBER: Color = Color::Rgb(0xff, 0xff, 0xff);

// Syntax palette, shared by LSP semantic tokens ([`semantic_color`]) and the
// tree-sitter fallback ([`highlight_color`]). Both map the same token category
// to the same colour so a token never flickers when the LSP result arrives to
// replace (or is replaced by) the tree-sitter guess. Keywords, operators and
// numbers are deliberately three distinct hues — folding them together (e.g.
// `fn`, `%` and `2` all orange) makes a line hard to read at a glance.
const CODE_KEYWORD: Color = Color::Rgb(0xa0, 0x93, 0xc7); // purple: fn, if, let, return, mut
const CODE_OPERATOR: Color = Color::Rgb(0xe2, 0xa4, 0x78); // orange: %, ==, &, +
const CODE_FUNCTION: Color = Color::Rgb(0x84, 0xa0, 0xc6); // blue: solve, println, new
const CODE_TYPE: Color = Color::Rgb(0x89, 0xb8, 0xc2); // cyan: String, usize, bool
const CODE_STRING: Color = Color::Rgb(0xb4, 0xbe, 0x82); // green: "text", 'c'
const CODE_NUMBER: Color = Color::Rgb(0xd7, 0xb8, 0x7a); // amber: 0, 1, 2, true
const CODE_BUILTIN: Color = Color::Rgb(0xc6, 0x8b, 0xa5); // dusty rose: macros, lifetimes
const SELECTION: Color = Color::Rgb(0x27, 0x2c, 0x42);
/// Behind the lines pinned over the top of a pane: a shade off the text's own
/// background, so the header reads as a header and not as text in place.
const STICKY_BG: Color = Color::Rgb(0x1e, 0x21, 0x2e);
/// One colour per indent level, cycling. Dim enough to sit under the code
/// rather than compete with it, while the change of hue still counts the
/// levels at a glance.
const INDENT_GUIDES: [Color; 6] = [
    Color::Rgb(0x5c, 0x3c, 0x42), // red
    Color::Rgb(0x5c, 0x4c, 0x36), // amber
    Color::Rgb(0x55, 0x57, 0x3b), // olive
    Color::Rgb(0x3a, 0x57, 0x46), // green
    Color::Rgb(0x36, 0x4a, 0x62), // blue
    Color::Rgb(0x4b, 0x3e, 0x5e), // violet
];
/// Blanks nobody meant to leave, at the end of a line.
const TRAILING_WHITESPACE: Color = Color::Rgb(0x7d, 0x46, 0x4d);
/// Behind a character that passes for ASCII but is not. A full-width space is
/// the reason this is a background and not a colour: there is no glyph to
/// colour, so the block itself has to be what shows.
const CONFUSABLE_BG: Color = Color::Rgb(0x5f, 0x33, 0x3c);
/// A more prominent selection tint for list rows (pickers), where the subtle
/// editor selection colour is hard to spot.
const SELECTION_STRONG: Color = Color::Rgb(0x3c, 0x4a, 0x78);
const STATUS_BG: Color = Color::Rgb(0x0f, 0x11, 0x17);
const ADDED_BG: Color = Color::Rgb(0x24, 0x30, 0x25);
const REMOVED_BG: Color = Color::Rgb(0x38, 0x22, 0x28);
const CHANGED_BG: Color = Color::Rgb(0x38, 0x30, 0x22);
/// The part of a changed line that actually differs, tinted above the row's own
/// background so the eye lands on the edit rather than the whole line.
const WORD_ADDED_BG: Color = Color::Rgb(0x3f, 0x5c, 0x3f);
const WORD_REMOVED_BG: Color = Color::Rgb(0x63, 0x36, 0x40);
const POPUP_BG: Color = Color::Rgb(0x1e, 0x21, 0x32);
// A teal that sits clearly off the navy SELECTION hue, so the word-at-cursor
// highlight reads as distinct from a range selection rather than a lighter shade
// of it. Kept in Iceberg's cyan family (cf. CODE_TYPE #89b8c2).
const OCCURRENCE_BG: Color = Color::Rgb(0x24, 0x49, 0x4c);
const MATCHING_BRACKET_BG: Color = Color::Rgb(0x4a, 0x50, 0x68);
// Behind a match in the find results. Those rows sit on POPUP_BG, which is
// lighter than the buffer background, so an amber foreground alone washes out —
// the match gets a filled block, the way occurrences do in the buffer.
const SEARCH_MATCH_BG: Color = Color::Rgb(0x8a, 0x5d, 0x1a);
const SEARCH_MATCH_FG: Color = Color::Rgb(0xff, 0xf4, 0xdd);

pub fn draw(frame: &mut Frame<'_>, editor: &Editor) {
    let areas = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(1), Constraint::Length(1)])
        .split(frame.area());

    frame.render_widget(Block::default().style(Style::default().bg(BG)), areas[0]);
    if editor.search_pane_visible() {
        let (left, divider, right) = split_panes(areas[0]);
        let (left_status, right_status) = split_status_areas(frame, areas[1]);
        let file_focused = editor.document_focused();
        draw_file_half(frame, left, left_status, editor, file_focused);
        draw_segments(
            frame,
            right_status,
            tool_status_segments(editor, !file_focused),
            !file_focused,
        );
        draw_split_divider(frame, divider);
        if let Some(search) = editor.search_view() {
            draw_search_pane(frame, right, &search);
        }
    } else if let Some(tree) = editor.tree_view() {
        let (left, divider, right) = split_panes(areas[0]);
        let (left_status, right_status) = split_status_areas(frame, areas[1]);
        draw_file_half(frame, left, left_status, editor, true);
        // The tree is read with the mouse and never holds focus.
        draw_segments(
            frame,
            right_status,
            tool_status_segments(editor, false),
            false,
        );
        draw_split_divider(frame, divider);
        draw_tree_pane(frame, right, &tree);
    } else if editor.shell_visible() {
        let (left, divider, right) = split_panes(areas[0]);
        let (left_status, right_status) = split_status_areas(frame, areas[1]);
        let shell_focused = editor.shell_focused();
        draw_file_half(frame, left, left_status, editor, !shell_focused);
        draw_segments(
            frame,
            right_status,
            tool_status_segments(editor, shell_focused),
            shell_focused,
        );
        if let Some(screen) = editor.terminal_screen() {
            draw_terminal(
                frame,
                right,
                screen,
                editor.shell_focused(),
                editor.terminal_selection_view(),
            );
        }
        draw_split_divider(frame, divider);
    } else if editor.show_start_page() {
        draw_start_page(frame, areas[0]);
        draw_status_text(frame, areas[1], editor.status().unwrap_or("Ready"));
    } else if let Some((left, right, true)) = editor.split_buffers() {
        let (left_area, divider, right_area) = split_panes(areas[0]);
        draw_diff(
            frame,
            left_area,
            right_area,
            &left,
            &right,
            DiffViewport {
                focused: editor.focused_side(),
                top_row: editor.diff_top_row(),
                hunks: editor.diff_hunk_position(),
            },
        );
        draw_split_divider(frame, divider);
        draw_split_status(frame, areas[1], editor, &left, &right);
    } else if let Some((left, right, false)) = editor.split_buffers() {
        let (left_area, divider, right_area) = split_panes(areas[0]);
        let focused = editor.focused_side();
        draw_buffer(
            frame,
            left_area,
            &left,
            focused == crate::editor::Side::Left,
        );
        draw_buffer(
            frame,
            right_area,
            &right,
            focused == crate::editor::Side::Right,
        );
        draw_split_divider(frame, divider);
        draw_split_status(frame, areas[1], editor, &left, &right);
    } else if let Some(buffer) = editor.active_buffer() {
        draw_buffer(frame, areas[0], &buffer, true);
        draw_status(frame, areas[1], editor, &buffer);
    } else if let Some(buffer) = editor.active_large_buffer() {
        draw_large_buffer(frame, areas[0], &buffer);
        draw_large_status(frame, areas[1], editor, &buffer);
    } else {
        frame.render_widget(
            Paragraph::new("my_editor").style(Style::default().fg(FG)),
            areas[0],
        );
        draw_status_text(frame, areas[1], editor.status().unwrap_or("No buffer"));
    }
    if let Some(picker) = editor.picker_view() {
        draw_picker(frame, &picker);
    }
    if let Some(completion) = editor.completion_view() {
        draw_completion(frame, editor, &completion);
    }
    if let Some(confirm) = editor.confirm_view() {
        draw_confirm(frame, confirm);
    }
    if let Some(hover) = editor.hover_view() {
        draw_hover(frame, editor, hover);
    }
    if let Some(help) = editor.signature_help_view() {
        draw_signature_help(frame, editor, &help);
    }
    // The rename prompt is modal, so it draws last — on top of any hover or
    // diagnostic popup that would otherwise sit over it.
    if let Some(rename) = editor.rename_view() {
        draw_rename(frame, rename);
    }
    if let Some(goto) = editor.goto_view() {
        draw_goto_line(frame, goto);
    }
}

fn split_panes(area: Rect) -> (Rect, Rect, Rect) {
    let left_width = area.width / 2;
    let divider_width = u16::from(area.width > 0);
    let right_width = area
        .width
        .saturating_sub(left_width.saturating_add(divider_width));
    let left = Rect::new(area.x, area.y, left_width, area.height);
    let divider = Rect::new(area.x + left_width, area.y, divider_width, area.height);
    let right = Rect::new(divider.x + divider_width, area.y, right_width, area.height);
    (left, divider, right)
}

fn draw_split_divider(frame: &mut Frame<'_>, area: Rect) {
    if area.width == 0 {
        return;
    }
    frame.render_widget(
        Block::default()
            .borders(Borders::LEFT)
            .border_style(Style::default().fg(MUTED).bg(BG)),
        area,
    );
}

/// The workspace's folders: the root on a heading line, then each entry
/// indented by depth — a folder with ▸ or ▾ for shut or open, a file under the
/// same indent. Each level of indent carries a faint guide, straight down from
/// the ▾ of the folder it belongs to and in the rainbow the editor's own indent
/// guides use, so which folder a row is in can be read off the line it hangs
/// from instead of by counting spaces. The file the left pane shows is marked,
/// so the tree says where it sits as well as what is around it.
fn draw_tree_pane(frame: &mut Frame<'_>, area: Rect, tree: &crate::editor::TreeView<'_>) {
    if area.height == 0 {
        return;
    }
    let background = Style::default().bg(POPUP_BG);
    let mut lines = vec![Line::from(Span::styled(
        tree.root.clone(),
        Style::default().fg(MUTED).bg(POPUP_BG),
    ))];
    lines.extend(
        tree.rows
            .iter()
            .skip(tree.scroll)
            .take(usize::from(area.height.saturating_sub(1)))
            .map(|row| {
                let marker = match (row.entry.is_dir, row.expanded) {
                    (true, true) => "▾ ",
                    (true, false) => "▸ ",
                    (false, _) => "  ",
                };
                let style = if row.current {
                    Style::default().fg(FG).bg(SELECTION_STRONG)
                } else if row.entry.is_dir {
                    Style::default()
                        .fg(CODE_FUNCTION)
                        .bg(POPUP_BG)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(FG).bg(POPUP_BG)
                };
                let mut spans: Vec<Span<'static>> = (0..row.depth)
                    .map(|level| {
                        Span::styled(
                            "│ ",
                            Style::default()
                                .fg(INDENT_GUIDES[level % INDENT_GUIDES.len()])
                                .bg(POPUP_BG),
                        )
                    })
                    .collect();
                spans.push(Span::styled(
                    marker,
                    Style::default().fg(MUTED).bg(POPUP_BG),
                ));
                spans.push(Span::styled(row.entry.name.clone(), style));
                Line::from(spans)
            }),
    );
    frame.render_widget(Paragraph::new(lines).style(background), area);
}

fn draw_terminal(
    frame: &mut Frame<'_>,
    area: Rect,
    screen: &vt100::Screen,
    focused: bool,
    selection: Option<crate::editor::TerminalSelectionView>,
) {
    let (screen_rows, screen_cols) = screen.size();
    let rows = area.height.min(screen_rows);
    let cols = area.width.min(screen_cols);
    let lines = terminal_lines(screen, rows, cols, selection);
    frame.render_widget(
        Paragraph::new(lines).style(Style::default().fg(FG).bg(Color::Rgb(0x12, 0x14, 0x1c))),
        area,
    );
    // Over the top-right of the log, where output is least likely to be busy.
    // It is the only way back to the previous command: the shell owns the
    // keyboard, so a key for this would be one the shell stops receiving.
    if let Some((start, end)) = crate::editor::terminal_prev_button_range(area.x, area.width)
        && area.height > 0
    {
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                crate::editor::TERMINAL_PREV_BUTTON,
                Style::default().fg(FG).bg(SELECTION),
            ))),
            Rect::new(start, area.y, end - start, 1),
        );
    }
    if focused && screen.scrollback() == 0 {
        let (row, col) = screen.cursor_position();
        if row < rows && col < cols {
            frame.set_cursor_position((area.x + col, area.y + row));
        }
    }
}

fn terminal_lines(
    screen: &vt100::Screen,
    rows: u16,
    cols: u16,
    selection: Option<crate::editor::TerminalSelectionView>,
) -> Vec<Line<'static>> {
    (0..rows)
        .map(|row| {
            let mut spans = Vec::new();
            let mut run = String::new();
            let mut run_style = None;
            for col in 0..cols {
                let Some(cell) = screen.cell(row, col) else {
                    continue;
                };
                if cell.is_wide_continuation() {
                    continue;
                }
                let mut style = terminal_style(cell);
                if selection.is_some_and(|selection| {
                    (row, col) >= selection.start && (row, col) <= selection.end
                }) {
                    style = style.bg(SELECTION).add_modifier(Modifier::REVERSED);
                }
                if run_style.is_some_and(|current| current != style) {
                    spans.push(Span::styled(std::mem::take(&mut run), run_style.unwrap()));
                }
                run_style = Some(style);
                if cell.has_contents() {
                    run.push_str(cell.contents());
                } else {
                    run.push(' ');
                }
            }
            if let Some(style) = run_style {
                spans.push(Span::styled(run, style));
            }
            Line::from(spans)
        })
        .collect()
}

fn terminal_style(cell: &vt100::Cell) -> Style {
    let mut style = Style::default()
        .fg(terminal_color(cell.fgcolor(), FG))
        .bg(terminal_color(cell.bgcolor(), Color::Rgb(0x12, 0x14, 0x1c)));
    let mut modifiers = Modifier::empty();
    if cell.bold() {
        modifiers |= Modifier::BOLD;
    }
    if cell.italic() {
        modifiers |= Modifier::ITALIC;
    }
    if cell.underline() {
        modifiers |= Modifier::UNDERLINED;
    }
    if cell.inverse() {
        modifiers |= Modifier::REVERSED;
    }
    style = style.add_modifier(modifiers);
    style
}

fn terminal_color(color: vt100::Color, default: Color) -> Color {
    match color {
        vt100::Color::Default => default,
        vt100::Color::Idx(index) => Color::Indexed(index),
        vt100::Color::Rgb(red, green, blue) => Color::Rgb(red, green, blue),
    }
}

fn draw_popup_frame(frame: &mut Frame<'_>, area: Rect) -> Rect {
    frame.render_widget(Clear, area);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(MUTED))
        .style(Style::default().bg(POPUP_BG));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    inner
}

fn overlay_area(frame: &Frame<'_>) -> Rect {
    let mut area = frame.area();
    area.height = area.height.saturating_sub(1);
    area
}

fn draw_confirm(frame: &mut Frame<'_>, message: &str) {
    let viewport = overlay_area(frame);
    let width = viewport.width.saturating_sub(4).clamp(1, 76);
    let area = Rect {
        x: viewport.x + (viewport.width.saturating_sub(width)) / 2,
        y: viewport.y + viewport.height.saturating_sub(3) / 2,
        width,
        height: 4.min(viewport.height),
    };
    let inner = draw_popup_frame(frame, area);
    frame.render_widget(
        Paragraph::new(message).style(Style::default().fg(Color::Yellow).bg(POPUP_BG)),
        inner,
    );
}

fn draw_hover(frame: &mut Frame<'_>, editor: &Editor, text: &str) {
    let viewport = overlay_area(frame);
    let line_count = text.lines().count().max(1) as u16;
    let area = hover_popup_area(
        viewport,
        line_count,
        editor.split_buffers().is_some(),
        editor.focused_side(),
        caret_row(editor),
    );
    let inner = draw_popup_frame(frame, area);
    frame.render_widget(
        Paragraph::new(highlighted_hover_lines(text)).style(Style::default().bg(POPUP_BG)),
        inner,
    );
}

/// The caret's row within the text area, for popups that have to stay off it.
/// `None` while no file pane holds the caret (the shell, say).
fn caret_row(editor: &Editor) -> Option<u16> {
    let buffer = editor.active_buffer()?;
    let head = buffer
        .view
        .selections
        .primary()
        .head
        .0
        .min(buffer.text.len_chars());
    let line = buffer.text.char_to_line(head);
    Some(line.saturating_sub(buffer.view.scroll.top_line) as u16)
}

fn hover_popup_area(
    viewport: Rect,
    line_count: u16,
    split: bool,
    focused: crate::editor::Side,
    caret_row: Option<u16>,
) -> Rect {
    let target = if split {
        let (left, _, right) = split_panes(viewport);
        if focused == crate::editor::Side::Right {
            left
        } else {
            right
        }
    } else {
        viewport
    };
    let width = target.width.saturating_sub(2).clamp(1, 64);
    let wanted = line_count + 2;
    // A split draws the popup in the *other* pane, where the caret is not, so only
    // the single-pane case has a caret to dodge. There it goes into whichever half
    // of the pane has more room, leaving the line being edited — and its
    // diagnostic — readable underneath.
    let caret_row = if split { None } else { caret_row };
    let (y, height) = match caret_row.filter(|row| *row < target.height) {
        Some(row) => {
            let above = row;
            let below = target.height.saturating_sub(row + 1);
            if below >= above {
                let height = wanted.min(below).max(1);
                (target.y + row + 1, height)
            } else {
                let height = wanted.min(above).max(1);
                (target.y + row - height, height)
            }
        }
        None => (
            target.y + 1,
            wanted.min(target.height.saturating_sub(1).max(1)),
        ),
    };
    Rect {
        x: if split {
            if focused == crate::editor::Side::Right {
                target.right().saturating_sub(width + 1).max(target.x)
            } else {
                (target.x + 1).min(target.right().saturating_sub(width))
            }
        } else {
            target.right().saturating_sub(width + 2)
        },
        y,
        width,
        height,
    }
}

fn highlighted_hover_lines(text: &str) -> Vec<Line<'static>> {
    let syntax = hover_syntax_spans(text);
    let mut byte_base = 0;
    text.split('\n')
        .map(|line| {
            let diagnostic = line.starts_with("Diagnostic:");
            let mut spans = Vec::new();
            let mut run = String::new();
            let mut run_style = None;
            for (byte, character) in line.char_indices() {
                let kind = syntax
                    .iter()
                    .rev()
                    .find(|span| {
                        span.start_byte <= byte_base + byte && byte_base + byte < span.end_byte
                    })
                    .map(|span| span.kind.as_str());
                let style = if diagnostic {
                    Style::default()
                        .fg(Color::Rgb(0xe2, 0x78, 0x78))
                        .bg(POPUP_BG)
                } else {
                    Style::default().fg(highlight_color(kind)).bg(POPUP_BG)
                };
                if run_style.is_some_and(|current| current != style) {
                    spans.push(Span::styled(std::mem::take(&mut run), run_style.unwrap()));
                }
                run_style = Some(style);
                run.push(character);
            }
            if let Some(style) = run_style {
                spans.push(Span::styled(run, style));
            }
            byte_base += line.len() + 1;
            Line::from(spans)
        })
        .collect()
}

fn hover_syntax_spans(text: &str) -> Vec<crate::highlight::HighlightSpan> {
    let mut spans = crate::highlight::highlight("markdown", text);
    let mut offset = 0;
    let mut fence: Option<(String, usize, char)> = None;
    for line in text.split_inclusive('\n') {
        let trimmed = line.trim();
        let marker = trimmed
            .strip_prefix("```")
            .map(|language| ('`', language))
            .or_else(|| trimmed.strip_prefix("~~~").map(|language| ('~', language)));
        match (&fence, marker) {
            (None, Some((delimiter, language))) => {
                fence = Some((
                    hover_fence_language(language),
                    offset + line.len(),
                    delimiter,
                ));
            }
            (Some((language, start, delimiter)), Some((closing, _))) if *delimiter == closing => {
                for mut span in crate::highlight::highlight(language, &text[*start..offset]) {
                    span.start_byte += start;
                    span.end_byte += start;
                    spans.push(span);
                }
                fence = None;
            }
            _ => {}
        }
        if fence.is_none() && looks_like_rust_hover_line(trimmed) {
            for mut span in crate::highlight::highlight("rust", trimmed) {
                let indentation = line.len() - line.trim_start().len();
                span.start_byte += offset + indentation;
                span.end_byte += offset + indentation;
                spans.push(span);
            }
        }
        offset += line.len();
    }
    if let Some((language, start, _)) = fence {
        for mut span in crate::highlight::highlight(&language, &text[start..]) {
            span.start_byte += start;
            span.end_byte += start;
            spans.push(span);
        }
    }
    spans
}

fn hover_fence_language(marker: &str) -> String {
    let language = marker
        .trim()
        .trim_matches(|character| matches!(character, '{' | '}' | '.'))
        .split([',', ' ', '\t'])
        .next()
        .unwrap_or_default();
    match language {
        "" | "rs" => "rust".to_owned(),
        language => language.to_owned(),
    }
}

fn looks_like_rust_hover_line(line: &str) -> bool {
    let starts_like_code = [
        "pub ", "fn ", "let ", "use ", "impl ", "trait ", "struct ", "enum ", "type ", "const ",
        "static ", "match ", "if ", "for ", "while ", "loop ", "return ", "Ok(", "Err(", "Some(",
        "None",
    ]
    .iter()
    .any(|prefix| line.starts_with(prefix));
    starts_like_code
        || line.starts_with("std::")
        || line.starts_with("crate::")
        || line.ends_with(";")
        || line == "}"
}

fn draw_rename(frame: &mut Frame<'_>, value: &str) {
    let viewport = overlay_area(frame);
    let width = viewport.width.saturating_sub(4).clamp(1, 56);
    let area = Rect {
        x: viewport.x + (viewport.width.saturating_sub(width)) / 2,
        y: viewport.y + 2,
        width,
        height: 3.min(viewport.height.saturating_sub(2)),
    };
    let inner = draw_popup_frame(frame, area);
    frame.render_widget(
        Paragraph::new(format!("Rename  {value}")).style(Style::default().fg(FG).bg(POPUP_BG)),
        inner,
    );
}

fn draw_goto_line(frame: &mut Frame<'_>, value: &str) {
    let viewport = overlay_area(frame);
    let width = viewport.width.saturating_sub(4).clamp(1, 56);
    let area = Rect {
        x: viewport.x + (viewport.width.saturating_sub(width)) / 2,
        y: viewport.y + 2,
        width,
        height: 3.min(viewport.height.saturating_sub(2)),
    };
    let inner = draw_popup_frame(frame, area);
    frame.render_widget(
        Paragraph::new(format!("Go to line: {value}")).style(Style::default().fg(FG).bg(POPUP_BG)),
        inner,
    );
}

fn draw_completion(
    frame: &mut Frame<'_>,
    editor: &Editor,
    completion: &crate::editor::CompletionView,
) {
    let viewport = overlay_area(frame);
    let Some(cursor) = completion_anchor_position(editor, viewport, completion.anchor) else {
        return;
    };
    let Some(area) = completion_popup_area(viewport, cursor, completion.items.len()) else {
        return;
    };
    let inner = draw_popup_frame(frame, area);
    let lines = completion
        .items
        .iter()
        .enumerate()
        .map(|(index, item)| {
            Line::styled(
                item,
                if index == completion.selected {
                    Style::default()
                        .fg(Color::Rgb(0x16, 0x18, 0x21))
                        .bg(Color::Rgb(0x84, 0xa0, 0xc6))
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(FG).bg(POPUP_BG)
                },
            )
        })
        .collect::<Vec<_>>();
    frame.render_widget(
        Paragraph::new(lines).style(Style::default().bg(POPUP_BG)),
        inner,
    );
}

fn draw_signature_help(
    frame: &mut Frame<'_>,
    editor: &Editor,
    help: &crate::editor::SignatureHelpView<'_>,
) {
    let viewport = overlay_area(frame);
    let Some(cursor) = completion_anchor_position(editor, viewport, help.anchor) else {
        return;
    };
    let Some(area) = completion_popup_area(viewport, cursor, 1) else {
        return;
    };
    let inner = draw_popup_frame(frame, area);
    // The label is one line; fold any stray newline so byte offsets (which index
    // the original string) stay valid — '\n' and ' ' are both one byte.
    let label = help.label.replace('\n', " ");
    let dim = Style::default().fg(MUTED).bg(POPUP_BG);
    let spans = match help.active_parameter {
        Some((start, end)) if start <= end && end <= label.len() => vec![
            Span::styled(label[..start].to_string(), dim),
            Span::styled(
                label[start..end].to_string(),
                Style::default()
                    .fg(FG)
                    .bg(POPUP_BG)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(label[end..].to_string(), dim),
        ],
        _ => vec![Span::styled(label, Style::default().fg(FG).bg(POPUP_BG))],
    };
    frame.render_widget(
        Paragraph::new(Line::from(spans)).style(Style::default().bg(POPUP_BG)),
        inner,
    );
}

fn completion_anchor_position(
    editor: &Editor,
    viewport: Rect,
    anchor: crate::position::CharIdx,
) -> Option<(u16, u16)> {
    let buffer = editor.active_buffer()?;
    let mut pane = viewport;
    if editor.is_split() {
        let (left, _, right) = split_panes(viewport);
        pane = if editor.focused_side() == crate::editor::Side::Right {
            right
        } else {
            left
        };
    }
    let gutter_width = (buffer.text.len_lines().max(1).to_string().len().max(2) + 3)
        .min(usize::from(pane.width.saturating_sub(1)));
    let text_width = usize::from(pane.width.saturating_sub(gutter_width as u16)).max(1);
    let cursor = char_idx_to_display_pos(buffer.text, anchor, buffer.tab_size);
    if cursor.line < buffer.view.scroll.top_line {
        return None;
    }
    let visual_row = (buffer.view.scroll.top_line..cursor.line)
        .map(|line| wrapped_line_rows(buffer.text, line, text_width, buffer.tab_size))
        .sum::<usize>()
        + cursor.col / text_width;
    if visual_row < buffer.view.scroll.wrapped_row_offset {
        return None;
    }
    let row = visual_row - buffer.view.scroll.wrapped_row_offset;
    if row >= usize::from(pane.height) {
        return None;
    }
    Some((
        pane.x + gutter_width as u16 + (cursor.col % text_width) as u16,
        pane.y + row as u16,
    ))
}

fn completion_popup_area(viewport: Rect, cursor: (u16, u16), item_count: usize) -> Option<Rect> {
    let width = viewport.width.saturating_sub(2).clamp(1, 48);
    let desired_height = (item_count as u16 + 2).max(1);
    let space_above = cursor.1.saturating_sub(viewport.y);
    let space_below = viewport.bottom().saturating_sub(cursor.1.saturating_add(1));
    let below = space_below >= space_above;
    let available = if below { space_below } else { space_above };
    if available == 0 {
        return None;
    }
    let height = desired_height.min(available);
    let x = cursor
        .0
        .min(viewport.right().saturating_sub(width))
        .max(viewport.x);
    let y = if below {
        cursor.1 + 1
    } else {
        cursor.1 - height
    };
    Some(Rect::new(x, y, width, height))
}

fn draw_search_pane(frame: &mut Frame<'_>, area: Rect, search: &crate::editor::SearchView) {
    use crate::editor::{
        SEARCH_SCOPE_LABELS, SEARCH_TOGGLE_LABELS, SearchFilterField, SearchScope,
        search_pane_layout,
    };
    if area.width == 0 || area.height == 0 {
        return;
    }
    frame.render_widget(Block::default().style(Style::default().bg(POPUP_BG)), area);

    let directory = search.scope == SearchScope::Directory;
    let replace_enabled = search.replacement.is_some();
    let layout = search_pane_layout(directory, replace_enabled);
    let active_include = search.editing_filter == Some(SearchFilterField::Include);
    let active_exclude = search.editing_filter == Some(SearchFilterField::Exclude);
    let active_replace = search.editing_filter.is_none() && search.editing_replace;
    let active_query = !active_include && !active_exclude && !active_replace;
    let row_at = |offset: u16| area.y + offset;
    let visible = |offset: u16| row_at(offset) < area.bottom();
    fn line_at(frame: &mut Frame<'_>, area: Rect, offset: u16, line: Line<'static>) {
        frame.render_widget(
            Paragraph::new(line),
            Rect::new(area.x + 1, area.y + offset, area.width.saturating_sub(1), 1),
        );
    }

    // Scope tabs — the active one is highlighted prominently.
    if visible(layout.scope_row) {
        let scopes = [
            SearchScope::CurrentBuffer,
            SearchScope::AllBuffers,
            SearchScope::Directory,
        ];
        let spans = SEARCH_SCOPE_LABELS
            .iter()
            .zip(scopes)
            .map(|(label, scope)| {
                Span::styled(
                    (*label).to_owned(),
                    if search.scope == scope {
                        Style::default()
                            .fg(BG)
                            .bg(Color::Cyan)
                            .add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().fg(MUTED)
                    },
                )
            })
            .collect::<Vec<_>>();
        line_at(frame, area, layout.scope_row, Line::from(spans));
    }

    // Option toggles — labels are separated by two blanks; the gaps stay uncolored.
    if visible(layout.toggle_row) {
        let states = [
            search.options.case_sensitive,
            search.options.whole_word,
            search.options.regex,
        ];
        let mut spans = Vec::new();
        for (index, (label, on)) in SEARCH_TOGGLE_LABELS.iter().zip(states).enumerate() {
            if index > 0 {
                spans.push(Span::raw("  "));
            }
            spans.push(Span::styled(
                (*label).to_owned(),
                if on {
                    Style::default().fg(BG).bg(Color::Yellow)
                } else {
                    Style::default().fg(MUTED)
                },
            ));
        }
        line_at(frame, area, layout.toggle_row, Line::from(spans));
    }

    draw_search_field(
        frame,
        area,
        layout.find_top,
        "Find",
        &search.query,
        active_query,
        search.field_selection.as_ref(),
    );

    // Replace checkbox toggles the replacement field; the run button sits to its
    // right, and only while replace is enabled.
    if visible(layout.replace_checkbox_row) {
        let mark = if replace_enabled { "[x]" } else { "[ ]" };
        let mut spans = vec![Span::styled(
            format!("{mark} Replace"),
            Style::default().fg(if replace_enabled { FG } else { MUTED }),
        )];
        if replace_enabled {
            spans.push(Span::raw("  "));
            spans.push(Span::styled(
                crate::editor::SEARCH_RUN_BUTTON,
                Style::default()
                    .fg(BG)
                    .bg(Color::Green)
                    .add_modifier(Modifier::BOLD),
            ));
        }
        line_at(frame, area, layout.replace_checkbox_row, Line::from(spans));
    }
    if let Some(top) = layout.replace_top {
        draw_search_field(
            frame,
            area,
            top,
            "Replace",
            search.replacement.as_deref().unwrap_or(""),
            active_replace,
            search.field_selection.as_ref(),
        );
    }

    if let Some(top) = layout.include_top {
        draw_search_field(
            frame,
            area,
            top,
            "include (-name)",
            &search.include,
            active_include,
            search.field_selection.as_ref(),
        );
    }
    if let Some(top) = layout.exclude_top {
        draw_search_field(
            frame,
            area,
            top,
            "exclude (-name)",
            &search.exclude,
            active_exclude,
            search.field_selection.as_ref(),
        );
    }

    // Result list — scrollable, and each row opens its file on click.
    if visible(layout.results_top) {
        let results_area = Rect::new(
            area.x,
            row_at(layout.results_top),
            area.width,
            area.bottom() - row_at(layout.results_top),
        );
        let block = Block::default()
            .borders(Borders::TOP)
            .border_style(Style::default().fg(MUTED))
            .title(match &search.error {
                Some(error) => Span::styled(
                    format!(" {error} "),
                    Style::default().fg(Color::Rgb(0xd9, 0x7c, 0x7c)),
                ),
                None => Span::styled(
                    format!(" {} hits ", search.total),
                    Style::default().fg(MUTED),
                ),
            })
            // Results are a snapshot; this re-runs the search on demand.
            .title(
                Line::from(Span::styled(
                    crate::editor::SEARCH_RELOAD_BUTTON,
                    Style::default().fg(FG),
                ))
                .right_aligned(),
            );
        let inner = block.inner(results_area);
        frame.render_widget(block, results_area);
        let mut lines = search
            .items
            .iter()
            .skip(search.results_scroll)
            .take(usize::from(inner.height))
            .map(|item| match item.hit {
                Some(index) => search_result_line(item, search.current == Some(index), inner.width),
                None => search_heading_line(item),
            })
            .collect::<Vec<_>>();
        // Scrolled into the middle of a file's hits, its heading is pinned over
        // the top row, so which file the lines below belong to is never off
        // screen; it changes over as the next file's heading reaches the top.
        if let Some(pinned) = search.pinned_heading
            && let Some(first) = lines.first_mut()
        {
            *first = search_heading_line(&search.items[pinned])
                .patch_style(Style::default().add_modifier(Modifier::UNDERLINED));
        }
        frame.render_widget(
            Paragraph::new(lines).style(Style::default().bg(POPUP_BG)),
            inner,
        );
    }

    // Caret in the active input field.
    let field_top = if active_include {
        layout.include_top
    } else if active_exclude {
        layout.exclude_top
    } else if active_replace {
        layout.replace_top
    } else {
        Some(layout.find_top)
    };
    // Only while the pane holds focus — otherwise the caret would sit in the
    // query box while typing went to the buffer.
    if let Some(top) = field_top
        && search.focused
    {
        let cursor_x = area.x + 1 + search.field_cursor as u16;
        let cursor_y = row_at(top + 1);
        if cursor_x < area.right() && cursor_y < area.bottom() {
            frame.set_cursor_position((cursor_x, cursor_y));
        }
    }
}

/// One result row: the `path:line ┆ ` column dimmed, the line text in the normal
/// foreground, and the matched span picked out so the hit is findable at a glance.
/// A file heading in the result list: the path the hits below it are in, in the
/// colour paths get elsewhere and bold, so the list reads as files, each with
/// its lines, rather than as one run of rows.
fn search_heading_line(item: &crate::editor::SearchResultItem) -> Line<'static> {
    Line::from(Span::styled(
        item.text.clone(),
        Style::default()
            .fg(CODE_TYPE)
            .bg(POPUP_BG)
            .add_modifier(Modifier::BOLD),
    ))
}

fn search_result_line(
    item: &crate::editor::SearchResultItem,
    current: bool,
    width: u16,
) -> Line<'static> {
    let matched = item.matched.clone().unwrap_or(0..0);
    // The row the editor is parked on carries the selection background across its
    // full width, so a click has a visible anchor in the list as well as in the
    // buffer. The location column brightens with it to stay legible.
    let background = if current { SELECTION_STRONG } else { POPUP_BG };
    let prefix_fg = if current { FG } else { MUTED };
    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut run = String::new();
    let mut run_style = None;
    for (index, character) in item.text.chars().enumerate() {
        let style = if matched.contains(&index) {
            Style::default()
                .fg(SEARCH_MATCH_FG)
                .bg(SEARCH_MATCH_BG)
                .add_modifier(Modifier::BOLD)
        } else if index < item.prefix_len {
            Style::default().fg(prefix_fg).bg(background)
        } else {
            Style::default().fg(FG).bg(background)
        };
        if run_style != Some(style) {
            if let Some(previous) = run_style {
                spans.push(Span::styled(std::mem::take(&mut run), previous));
            }
            run_style = Some(style);
        }
        run.push(character);
    }
    if let Some(style) = run_style {
        spans.push(Span::styled(run, style));
    }
    // Carry the highlight to the pane edge rather than stopping at the text.
    if current {
        let used = item.text.chars().count() as u16;
        if used < width {
            spans.push(Span::styled(
                " ".repeat(usize::from(width - used)),
                Style::default().bg(background),
            ));
        }
    }
    Line::from(spans)
}

fn draw_search_field(
    frame: &mut Frame<'_>,
    pane: Rect,
    top: u16,
    title: &str,
    value: &str,
    active: bool,
    selection: Option<&std::ops::Range<usize>>,
) {
    let y = pane.y + top;
    if y >= pane.bottom() {
        return;
    }
    let area = Rect::new(pane.x, y, pane.width, 3.min(pane.bottom() - y));
    let color = if active { Color::Yellow } else { MUTED };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(color))
        .title(Span::styled(
            format!(" {title} "),
            Style::default().fg(color),
        ));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    // Selected text is filled, so Ctrl+A (and what Ctrl+C/Ctrl+X will take) is
    // visible rather than implied.
    let line = match selection {
        Some(range) if active && !range.is_empty() => {
            let styled = |text: String, selected: bool| {
                Span::styled(
                    text,
                    Style::default()
                        .fg(FG)
                        .bg(if selected { SELECTION_STRONG } else { POPUP_BG }),
                )
            };
            let take = |from: usize, to: usize| -> String {
                value
                    .chars()
                    .skip(from)
                    .take(to.saturating_sub(from))
                    .collect()
            };
            let end = value.chars().count();
            Line::from(vec![
                styled(take(0, range.start), false),
                styled(take(range.start, range.end), true),
                styled(take(range.end, end), false),
            ])
        }
        _ => Line::styled(value.to_owned(), Style::default().fg(FG).bg(POPUP_BG)),
    };
    frame.render_widget(
        Paragraph::new(line).style(Style::default().bg(POPUP_BG)),
        inner,
    );
}

fn draw_start_page(frame: &mut Frame<'_>, area: Rect) {
    let lines = vec![
        Line::styled("my_editor", Style::default().fg(FG)),
        Line::from(""),
        Line::styled("Ctrl+T  Open file", Style::default().fg(MUTED)),
        Line::styled("Ctrl+P  Search commands", Style::default().fg(MUTED)),
        Line::styled("F4      Quit", Style::default().fg(MUTED)),
    ];
    let y = area.y + area.height.saturating_sub(lines.len() as u16) / 3;
    frame.render_widget(
        Paragraph::new(lines)
            .alignment(ratatui::layout::Alignment::Center)
            .style(Style::default().bg(BG)),
        Rect { y, ..area },
    );
}

/// The file half beside a right pane — the find pane or the shell — with its
/// status line. A large file has no editable buffer, so both callers have to
/// fall through to the read-only reader; the shell used to skip that and left
/// the half blank while a 10MB log was open.
fn draw_file_half(frame: &mut Frame<'_>, area: Rect, status: Rect, editor: &Editor, focused: bool) {
    if let Some(buffer) = editor.active_buffer() {
        draw_buffer(frame, area, &buffer, focused);
        draw_segments(
            frame,
            status,
            file_status_segments(editor, &buffer, focused),
            focused,
        );
    } else if let Some(buffer) = editor.active_large_buffer() {
        draw_large_buffer(frame, area, &buffer);
        draw_large_status(frame, status, editor, &buffer);
    } else {
        draw_status_text(frame, status, editor.status().unwrap_or("Ready"));
    }
}

fn draw_large_buffer(frame: &mut Frame<'_>, area: Rect, buffer: &crate::editor::LargeBuffer<'_>) {
    let start = buffer.view.scroll.top_line;
    buffer
        .file
        .ensure_line(start + usize::from(area.height) + 1);
    // The reader's caret is a line, so a selection is the run of lines between
    // anchor and head — drawn whole, or a drag would only mark the line it
    // ended on while Ctrl+C copied the entire range.
    let selection = buffer.view.selections.primary();
    let selected =
        selection.anchor.0.min(selection.head.0)..=selection.anchor.0.max(selection.head.0);
    let mut lines = Vec::with_capacity(usize::from(area.height));
    for line_index in start..start + usize::from(area.height) {
        let Some(text) = buffer.file.line(line_index) else {
            break;
        };
        lines.push(Line::from(vec![
            Span::styled(
                format!("{:>6} ", line_index + 1),
                Style::default().fg(MUTED).bg(BG),
            ),
            Span::styled(
                text,
                Style::default()
                    .fg(FG)
                    .bg(if selected.contains(&line_index) {
                        SELECTION
                    } else {
                        BG
                    }),
            ),
        ]));
    }
    frame.render_widget(Paragraph::new(lines).style(Style::default().bg(BG)), area);
    let cursor_line = buffer.view.selections.primary().head.0;
    if cursor_line >= start && cursor_line < start + usize::from(area.height) {
        frame.set_cursor_position((
            area.x + 7.min(area.width.saturating_sub(1)),
            area.y + (cursor_line - start) as u16,
        ));
    }
}

/// Which count a click on an edge badge landed on. `Any` is the arrow itself,
/// which navigates to the nearest change of any kind.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum EdgeBadgeCategory {
    Error,
    Warning,
    Modified,
    Added,
    Any,
}

/// A click on an edge badge: whether it was the top (`above`) or bottom badge,
/// and which count segment the click landed on.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct EdgeBadgeHit {
    pub above: bool,
    pub category: EdgeBadgeCategory,
}

/// The count segments an edge badge draws, in render order. Shared by the
/// renderer and the hit-test so their geometry can never drift apart.
fn edge_badge_parts(
    errors: usize,
    warnings: usize,
    modified: usize,
    added: usize,
) -> Vec<(String, Color, EdgeBadgeCategory)> {
    let mut parts = Vec::new();
    if errors > 0 {
        parts.push((
            format!("E{errors}"),
            Color::Rgb(0xe2, 0x78, 0x78),
            EdgeBadgeCategory::Error,
        ));
    }
    if warnings > 0 {
        parts.push((
            format!("W{warnings}"),
            Color::Rgb(0xe2, 0xa4, 0x78),
            EdgeBadgeCategory::Warning,
        ));
    }
    if modified > 0 {
        parts.push((
            format!("M{modified}"),
            Color::Rgb(0x84, 0xa0, 0xc6),
            EdgeBadgeCategory::Modified,
        ));
    }
    if added > 0 {
        parts.push((
            format!("A{added}"),
            Color::Rgb(0xb4, 0xbe, 0x82),
            EdgeBadgeCategory::Added,
        ));
    }
    parts
}

/// The badge's rectangle: right-aligned, one row tall, pinned to the top of the
/// pane when `above` and the bottom otherwise.
fn edge_badge_rect(area: Rect, above: bool, parts_width: usize) -> Rect {
    let width = (parts_width).min(usize::from(area.width)) as u16;
    Rect {
        x: area.right().saturating_sub(width),
        y: if above { area.y } else { area.bottom() - 1 },
        width,
        height: 1,
    }
}

fn draw_edge_badge(
    frame: &mut Frame<'_>,
    area: Rect,
    above: bool,
    errors: usize,
    warnings: usize,
    modified: usize,
    added: usize,
) {
    if errors == 0 && warnings == 0 && modified == 0 && added == 0
        || area.width == 0
        || area.height == 0
    {
        return;
    }
    let arrow = if above { '↑' } else { '↓' };
    let parts = edge_badge_parts(errors, warnings, modified, added);
    let parts_width = 1 + parts
        .iter()
        .map(|(text, _, _)| 1 + text.chars().count())
        .sum::<usize>();
    let badge = edge_badge_rect(area, above, parts_width);
    let mut spans = vec![Span::styled(
        arrow.to_string(),
        Style::default().fg(Color::Yellow).bg(POPUP_BG),
    )];
    for (text, color, _) in parts {
        spans.push(Span::styled(" ", Style::default().bg(POPUP_BG)));
        spans.push(Span::styled(text, Style::default().fg(color).bg(POPUP_BG)));
    }
    frame.render_widget(Paragraph::new(Line::from(spans)), badge);
}

/// Which count segment of an edge badge the click at `(column, row)` landed on,
/// or `None` for anywhere else. Takes the pane geometry as plain columns so the
/// editor can hit-test without depending on ratatui's `Rect`, mirroring the
/// geometry `draw_edge_badge` uses exactly.
#[allow(clippy::too_many_arguments)]
pub fn edge_badge_hit(
    pane_x: u16,
    pane_width: u16,
    pane_height: u16,
    above: bool,
    errors: usize,
    warnings: usize,
    modified: usize,
    added: usize,
    column: u16,
    row: u16,
) -> Option<EdgeBadgeHit> {
    if errors == 0 && warnings == 0 && modified == 0 && added == 0
        || pane_width == 0
        || pane_height == 0
    {
        return None;
    }
    let parts = edge_badge_parts(errors, warnings, modified, added);
    let parts_width = 1 + parts
        .iter()
        .map(|(text, _, _)| 1 + text.chars().count())
        .sum::<usize>();
    let badge = edge_badge_rect(
        Rect::new(pane_x, 0, pane_width, pane_height),
        above,
        parts_width,
    );
    if row != badge.y || column < badge.x || column >= badge.x + badge.width {
        return None;
    }
    if column == badge.x {
        return Some(EdgeBadgeHit {
            above,
            category: EdgeBadgeCategory::Any,
        });
    }
    let mut cursor = badge.x + 1;
    for (text, _, category) in &parts {
        let segment = 1 + text.chars().count() as u16;
        if column >= cursor && column < cursor + segment {
            return Some(EdgeBadgeHit {
                above,
                category: *category,
            });
        }
        cursor += segment;
    }
    None
}

fn draw_picker(frame: &mut Frame<'_>, picker: &crate::editor::PickerView) {
    let viewport = overlay_area(frame);
    // 70 columns is the comfortable default, but a long path should not be cut
    // off when the terminal has room: grow to fit the widest row, up to the
    // viewport. `picker_item_line` measures in chars, so size in chars too.
    const PICKER_DEFAULT_WIDTH: u16 = 70;
    let widest = picker
        .items
        .iter()
        .map(|item| item.label.chars().count())
        .chain(std::iter::once(
            picker.title.chars().count() + picker.query.chars().count() + 2,
        ))
        .max()
        .unwrap_or(0);
    // +4 for the popup's left and right borders and a column of space inside
    // each: paths ran right up against the frame.
    let wanted = u16::try_from(widest.saturating_add(4)).unwrap_or(u16::MAX);
    let width = wanted
        .max(PICKER_DEFAULT_WIDTH)
        .clamp(1, viewport.width.saturating_sub(4).max(1));
    let available_height = viewport.height.saturating_sub(1).max(1);
    let ellipsis_rows = u16::from(picker.has_before) + u16::from(picker.has_after);
    let height = (picker.items.len() as u16 + 3 + ellipsis_rows)
        .min(available_height)
        .max(1);
    let area = Rect {
        x: viewport.x + (viewport.width.saturating_sub(width)) / 2,
        y: viewport.y + 1,
        width,
        height,
    };
    let framed = draw_popup_frame(frame, area);
    let inner = if framed.width > 2 {
        Rect {
            x: framed.x + 1,
            width: framed.width - 2,
            ..framed
        }
    } else {
        framed
    };
    let mut lines = vec![Line::from(vec![
        Span::styled(format!("{}  ", picker.title), Style::default().fg(MUTED)),
        Span::styled(&picker.query, Style::default().fg(FG)),
    ])];
    if picker.has_before {
        lines.push(Line::styled("…", Style::default().fg(MUTED).bg(POPUP_BG)));
    }
    for (index, item) in picker.items.iter().enumerate() {
        lines.push(picker_item_line(
            item,
            index == picker.selected,
            inner.width,
        ));
    }
    if picker.has_after {
        lines.push(Line::styled(
            format!("…  {} candidates", picker.total),
            Style::default().fg(MUTED).bg(POPUP_BG),
        ));
    }
    frame.render_widget(
        Paragraph::new(lines).style(Style::default().bg(POPUP_BG)),
        inner,
    );
}

fn picker_item_line(
    item: &crate::editor::PickerViewItem,
    selected: bool,
    width: u16,
) -> Line<'static> {
    let background = if selected { SELECTION_STRONG } else { POPUP_BG };
    let mut spans = item
        .label
        .chars()
        .enumerate()
        .map(|(index, character)| {
            let matched = item.matched.contains(&index);
            let style = Style::default()
                .fg(if matched {
                    Color::Yellow
                } else if selected {
                    Color::White
                } else {
                    FG
                })
                .bg(background)
                .add_modifier(if matched || selected {
                    Modifier::BOLD
                } else {
                    Modifier::empty()
                });
            Span::styled(character.to_string(), style)
        })
        .collect::<Vec<_>>();
    // Extend the highlight across the whole row so the selection is easy to spot.
    if selected {
        let used = item.label.chars().count() as u16;
        if used < width {
            spans.push(Span::styled(
                " ".repeat(usize::from(width - used)),
                Style::default().bg(background),
            ));
        }
    }
    Line::from(spans)
}

/// Where the diff view is looking: which side has the caret, the first visible
/// aligned row, and `(current, total)` for the hunk navigator.
struct DiffViewport {
    focused: crate::editor::Side,
    top_row: usize,
    hunks: Option<(usize, usize)>,
}

fn draw_diff(
    frame: &mut Frame<'_>,
    left_area: Rect,
    right_area: Rect,
    left: &ActiveBuffer<'_>,
    right: &ActiveBuffer<'_>,
    viewport: DiffViewport,
) {
    let DiffViewport {
        focused,
        top_row,
        hunks,
    } = viewport;
    let left_lines = rope_lines(left.text);
    let right_lines = rope_lines(right.text);
    let rows = aligned(&left_lines, &right_lines);
    let height = usize::from(left_area.height.min(right_area.height));
    let focused_line = match focused {
        crate::editor::Side::Left => {
            char_idx_to_display_pos(
                left.text,
                left.view.selections.primary().head,
                left.tab_size,
            )
            .line
        }
        crate::editor::Side::Right => {
            char_idx_to_display_pos(
                right.text,
                right.view.selections.primary().head,
                right.tab_size,
            )
            .line
        }
    };
    let cursor_row = rows.iter().position(|row| match focused {
        crate::editor::Side::Left => row
            .left
            .as_ref()
            .is_some_and(|(line, _)| *line == focused_line),
        crate::editor::Side::Right => row
            .right
            .as_ref()
            .is_some_and(|(line, _)| *line == focused_line),
    });
    // The view scrolls by aligned row. Scrolling already stops `top_row` at the
    // last screenful (see `Editor::scroll_diff`), but a resize or an edit since
    // then can shrink it, so clamp here too.
    let start = top_row.min(rows.len().saturating_sub(height));
    let mut rendered_left = Vec::new();
    let mut rendered_right = Vec::new();
    for row in rows.iter().skip(start).take(height) {
        let (background, marker) = match row.kind {
            DiffKind::Equal => (BG, " "),
            DiffKind::Added => (ADDED_BG, "+"),
            DiffKind::Removed => (REMOVED_BG, "-"),
            DiffKind::Changed => (CHANGED_BG, "~"),
        };
        // Only a changed row has both sides to compare within; added and
        // removed rows have no counterpart, so the whole line is the change.
        let (left_words, right_words) = match (row.kind, &row.left, &row.right) {
            (DiffKind::Changed, Some((_, before)), Some((_, after))) => {
                let (before, after) = word_segments(before, after);
                (Some(before), Some(after))
            }
            _ => (None, None),
        };
        rendered_left.push(diff_line(
            row.left.clone(),
            marker,
            background,
            left_words,
            WORD_REMOVED_BG,
        ));
        rendered_right.push(diff_line(
            row.right.clone(),
            marker,
            background,
            right_words,
            WORD_ADDED_BG,
        ));
    }
    frame.render_widget(
        Paragraph::new(rendered_left).style(Style::default().fg(FG).bg(BG)),
        left_area,
    );
    frame.render_widget(
        Paragraph::new(rendered_right).style(Style::default().fg(FG).bg(BG)),
        right_area,
    );
    if let Some((current, total)) = hunks {
        draw_diff_navigator(frame, right_area, current, total);
    }
    if let Some(row) = cursor_row.filter(|row| *row >= start && *row < start + height) {
        let (area, buffer) = match focused {
            crate::editor::Side::Left => (left_area, left),
            crate::editor::Side::Right => (right_area, right),
        };
        let position = char_idx_to_display_pos(
            buffer.text,
            buffer.view.selections.primary().head,
            buffer.tab_size,
        );
        let column = usize::from(crate::diff::GUTTER_WIDTH).saturating_add(position.col);
        if column < usize::from(area.width) {
            frame.set_cursor_position((area.x + column as u16, area.y + (row - start) as u16));
        }
    }
}

/// `▲ ▼ 3/12` pinned to the top-right of the diff pane. The arrows are click
/// targets; [`diff_navigator_hit`] maps a click back to a direction using the
/// same geometry.
fn draw_diff_navigator(frame: &mut Frame<'_>, pane: Rect, current: usize, total: usize) {
    let width = diff_navigator_label_width(current, total);
    if pane.width <= width || pane.height == 0 {
        return;
    }
    let area = Rect::new(pane.right() - width, pane.y, width, 1);
    frame.render_widget(Clear, area);
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(
                DIFF_NAV_PREV,
                Style::default().fg(if total == 0 { MUTED } else { FG }),
            ),
            Span::styled(
                DIFF_NAV_NEXT,
                Style::default().fg(if total == 0 { MUTED } else { FG }),
            ),
            Span::styled(format!(" {current}/{total} "), Style::default().fg(MUTED)),
        ]))
        .style(Style::default().bg(POPUP_BG)),
        area,
    );
}

const DIFF_NAV_PREV: &str = " ▲ ";
const DIFF_NAV_NEXT: &str = " ▼ ";

fn diff_navigator_label(current: usize, total: usize) -> String {
    format!("{DIFF_NAV_PREV}{DIFF_NAV_NEXT} {current}/{total} ")
}

pub fn diff_navigator_label_width(current: usize, total: usize) -> u16 {
    diff_navigator_label(current, total).chars().count() as u16
}

/// Which arrow a click landed on: `Some(true)` for next, `Some(false)` for
/// previous, `None` for anywhere else. Takes the pane geometry as plain columns
/// so the editor can hit-test without depending on ratatui's `Rect`.
pub fn diff_navigator_hit(
    pane_x: u16,
    pane_width: u16,
    current: usize,
    total: usize,
    column: u16,
    row: u16,
) -> Option<bool> {
    let width = diff_navigator_label_width(current, total);
    if pane_width <= width || row != 0 {
        return None;
    }
    let x = pane_x + pane_width - width;
    let prev_width = DIFF_NAV_PREV.chars().count() as u16;
    let next_width = DIFF_NAV_NEXT.chars().count() as u16;
    if column >= x && column < x + prev_width {
        return Some(false);
    }
    if column >= x + prev_width && column < x + prev_width + next_width {
        return Some(true);
    }
    None
}

/// One rendered diff row. `words` splits the text so the differing runs can be
/// tinted with `word_background`; without it the line is drawn in one piece.
fn diff_line(
    line: Option<(usize, String)>,
    marker: &str,
    background: Color,
    words: Option<Vec<Segment>>,
    word_background: Color,
) -> Line<'static> {
    let Some((number, text)) = line else {
        return Line::styled(
            format!(
                "{marker}{:width$}",
                "",
                width = crate::diff::LINE_NUMBER_WIDTH + 1
            ),
            Style::default().fg(MUTED).bg(background),
        );
    };
    let gutter = Span::styled(
        format!(
            "{marker}{:>width$} ",
            number + 1,
            width = crate::diff::LINE_NUMBER_WIDTH
        ),
        Style::default().fg(FG).bg(background),
    );
    let Some(words) = words else {
        return Line::from(vec![
            gutter,
            Span::styled(text, Style::default().fg(FG).bg(background)),
        ]);
    };
    let mut spans = vec![gutter];
    spans.extend(words.into_iter().map(|segment| {
        Span::styled(
            segment.text,
            Style::default().fg(FG).bg(if segment.changed {
                word_background
            } else {
                background
            }),
        )
    }));
    Line::from(spans)
}

fn draw_buffer(frame: &mut Frame<'_>, area: Rect, buffer: &ActiveBuffer<'_>, focused: bool) {
    let digits = buffer.text.len_lines().max(1).to_string().len().max(2);
    let gutter_width = (digits + 3).min(usize::from(area.width.saturating_sub(1)));
    let gutter_area = Rect::new(area.x, area.y, gutter_width as u16, area.height);
    let text_area = Rect::new(
        area.x + gutter_width as u16,
        area.y,
        area.width.saturating_sub(gutter_width as u16),
        area.height,
    );
    let text_width = usize::from(text_area.width).max(1);
    let start = buffer.view.scroll.top_line;
    let end = (start + usize::from(area.height) + buffer.view.scroll.wrapped_row_offset)
        .min(buffer.text.len_lines());
    let selections: Vec<_> = buffer
        .view
        .selections
        .iter()
        .map(|selection| selection.range())
        .collect();
    let occurrence_ranges = visible_occurrence_ranges(
        buffer.text,
        buffer.view.selections.primary().range(),
        start,
        end,
    );
    let matching_brackets =
        matching_bracket_indices(buffer.text, buffer.view.selections.primary().head.0);
    let caret_line = buffer.text.char_to_line(
        buffer
            .view
            .selections
            .primary()
            .head
            .0
            .min(buffer.text.len_chars()),
    );
    // Diagnostics already carry char-index ranges kept in sync with edits, so no
    // per-frame position conversion is needed.
    // The line the caret is on is mid-thought: `open: ` is a syntax error for as
    // long as it takes to type the type, and underlining it reads as a typo
    // rather than as unfinished work. The gutter mark and the message at the end
    // of the line still report it, and the underline returns once the caret
    // leaves the line.
    let editing_line = focused.then(|| {
        buffer.text.char_to_line(
            buffer
                .view
                .selections
                .primary()
                .head
                .0
                .min(buffer.text.len_chars()),
        )
    });
    // Hints are not underlined: they are the server's asides, not problems, and
    // some span far more than they are about — rust-analyzer's "not included in
    // the module tree" covers the whole file. The gutter mark and the message at
    // the end of the line are as loud as an aside needs to be.
    let diagnostic_ranges = buffer
        .diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.severity != crate::lsp::DiagnosticSeverity::Hint)
        .filter(|diagnostic| Some(diagnostic_line(buffer.text, diagnostic)) != editing_line)
        .map(|diagnostic| {
            (
                diagnostic.range.start.0..diagnostic.range.end.0,
                diagnostic.severity,
            )
        })
        .collect::<Vec<_>>();
    let mut gutter_lines = Vec::with_capacity(end.saturating_sub(start));
    let mut text_lines = Vec::with_capacity(end.saturating_sub(start));

    // One line, as its gutter and its wrapped rows — a closure so the lines
    // pinned over the top of the pane are drawn exactly as they are in place.
    let render_line = |line_index: usize| -> (Line<'static>, Vec<Vec<Span<'static>>>) {
        let line_diagnostic = buffer
            .diagnostics
            .iter()
            .filter(|diagnostic| diagnostic_line(buffer.text, diagnostic) == line_index)
            .min_by_key(|diagnostic| match diagnostic.severity {
                crate::lsp::DiagnosticSeverity::Error => 0,
                crate::lsp::DiagnosticSeverity::Warning => 1,
                crate::lsp::DiagnosticSeverity::Information => 2,
                crate::lsp::DiagnosticSeverity::Hint => 3,
            });
        let severity = line_diagnostic.map(|diagnostic| diagnostic.severity);
        let (marker, marker_color) = match severity {
            Some(crate::lsp::DiagnosticSeverity::Error) => ("×", Color::Rgb(0xe2, 0x78, 0x78)),
            Some(crate::lsp::DiagnosticSeverity::Warning) => ("▵", Color::Rgb(0xe2, 0xa4, 0x78)),
            Some(crate::lsp::DiagnosticSeverity::Information) => {
                ("i", Color::Rgb(0x89, 0xb8, 0xc2))
            }
            Some(crate::lsp::DiagnosticSeverity::Hint) => ("·", Color::Rgb(0x84, 0xa0, 0xc6)),
            _ => (" ", MUTED),
        };
        let (git_marker, git_color) = buffer
            .git_lines
            .iter()
            .find(|git| git.line == line_index)
            .map_or((" ", MUTED), |git| git_gutter_style(git.kind));
        let gutter_spans = vec![
            Span::styled(git_marker, Style::default().fg(git_color).bg(BG)),
            Span::styled(marker, Style::default().fg(marker_color).bg(BG)),
            Span::styled(
                format!("{:>digits$} ", line_index + 1),
                Style::default()
                    .fg(if line_index == caret_line {
                        CURRENT_LINE_NUMBER
                    } else {
                        MUTED
                    })
                    .bg(BG),
            ),
        ];
        // Wrap the line into fixed-width visual rows ourselves so the rendered
        // layout matches the caret/gutter/scroll math, which all assume a hard
        // wrap at exactly `text_width` display columns. Relying on ratatui's
        // word wrapping instead would drift whenever a wrapped line contains
        // spaces (e.g. tab-expanded indentation).
        let mut rows: Vec<Vec<Span>> = vec![Vec::new()];
        let line = buffer.text.line(line_index);
        let line_start = buffer.text.line_to_char(line_index);
        // Where the indentation ends and where the trailing blanks start. A line
        // that is nothing but blanks is all trailing: there is no indentation to
        // guide, only whitespace left behind.
        let blanks: Vec<bool> = line
            .chars()
            .take_while(|character| !matches!(character, '\r' | '\n'))
            .map(|character| matches!(character, ' ' | '\t'))
            .collect();
        let indent_end = blanks.iter().take_while(|blank| **blank).count();
        let trailing_start = blanks.len() - blanks.iter().rev().take_while(|b| **b).count();
        let mut display_col = 0;
        for (char_col, character) in line.chars().enumerate() {
            if matches!(character, '\r' | '\n') {
                break;
            }
            let next_col = display_col_after(display_col, character, buffer.tab_size);
            let index = line_start + char_col;
            let byte = buffer.text.char_to_byte(index);
            let semantic = buffer
                .semantic_spans
                .iter()
                .find(|span| span.start.0 <= index && index < span.end.0)
                .map(|span| span.token_kind.as_str());
            let syntax = buffer
                .syntax_spans
                .iter()
                .rev()
                .find(|span| span.start_byte <= byte && byte < span.end_byte)
                .map(|span| span.kind.as_str());
            let style = if selections
                .iter()
                .any(|selection| selection.contains(&index))
            {
                Style::default().fg(FG).bg(SELECTION)
            } else {
                let mut style = Style::default()
                    .fg(semantic.map_or_else(|| highlight_color(syntax), semantic_color))
                    .bg(
                        if occurrence_ranges
                            .iter()
                            .any(|occurrence| occurrence.contains(&index))
                        {
                            OCCURRENCE_BG
                        } else {
                            BG
                        },
                    );
                if matching_brackets.contains(&index) {
                    style = style.bg(MATCHING_BRACKET_BG).add_modifier(Modifier::BOLD);
                }
                if let Some((_, severity)) = diagnostic_ranges
                    .iter()
                    .find(|(range, _)| range.contains(&index))
                {
                    style = style
                        .underline_color(diagnostic_color(*severity))
                        .add_modifier(Modifier::UNDERLINED);
                }
                style
            };
            let leading = char_col < indent_end;
            // Not on the line being typed on: the blank after the word just
            // typed is about to be typed over, and dotting it reads as a
            // mistake the moment the space bar is pressed. The same reasoning
            // keeps the diagnostic underline off that line.
            let trailing = char_col >= trailing_start && editing_line != Some(line_index);
            if character == '\t' {
                for column in display_col..next_col {
                    let (glyph, cell) =
                        blank_cell(column, leading, trailing, buffer.tab_size, style);
                    push_cell(&mut rows, column / text_width, glyph, cell);
                }
            } else if character == ' ' {
                let (glyph, cell) =
                    blank_cell(display_col, leading, trailing, buffer.tab_size, style);
                push_cell(&mut rows, display_col / text_width, glyph, cell);
            } else {
                // Prose is written with an IME on, where ー and full-width
                // punctuation are the right characters; only code is flagged.
                let prose = [semantic, syntax]
                    .into_iter()
                    .flatten()
                    .any(|kind| kind.contains("comment") || kind.contains("string"));
                let style = if confusable_with_ascii(character) && !prose {
                    style.bg(CONFUSABLE_BG)
                } else {
                    style
                };
                // Keep a wide glyph whole: if it would straddle a wrap boundary,
                // place it on the row where it finishes.
                let target_row = next_col.saturating_sub(1) / text_width;
                push_cell(&mut rows, target_row, character.to_string(), style);
            }
            display_col = next_col;
        }
        if let Some(diagnostic) = line_diagnostic {
            let used = display_col % text_width;
            let available = if display_col > 0 && used == 0 {
                0
            } else {
                text_width - used
            };
            let text = truncate_virtual_diagnostic(&diagnostic.message, available);
            if !text.is_empty() {
                let color = diagnostic_color(diagnostic.severity);
                if let Some(last) = rows.last_mut() {
                    last.push(Span::styled(
                        text,
                        Style::default()
                            .fg(color)
                            .bg(BG)
                            .add_modifier(Modifier::ITALIC),
                    ));
                }
            }
        }
        // Keep the visual row count aligned with the caret/gutter math.
        let row_count = display_col.max(1).div_ceil(text_width);
        while rows.len() < row_count {
            rows.push(Vec::new());
        }
        (Line::from(gutter_spans), rows)
    };
    for line_index in start..end {
        let (gutter, rows) = render_line(line_index);
        gutter_lines.push(gutter);
        gutter_lines
            .extend(std::iter::repeat_with(Line::default).take(rows.len().saturating_sub(1)));
        text_lines.extend(rows.into_iter().map(Line::from));
    }
    frame.render_widget(
        Paragraph::new(gutter_lines)
            .style(Style::default().bg(BG))
            .scroll((
                buffer.view.scroll.wrapped_row_offset.min(u16::MAX as usize) as u16,
                0,
            )),
        gutter_area,
    );
    frame.render_widget(
        Paragraph::new(text_lines)
            .style(Style::default().bg(BG))
            .scroll((
                buffer.view.scroll.wrapped_row_offset.min(u16::MAX as usize) as u16,
                0,
            )),
        text_area,
    );

    let scroll_offset = buffer.view.scroll.wrapped_row_offset;
    for (_, selection) in buffer
        .view
        .selections
        .iter()
        .enumerate()
        .filter(|(index, _)| *index != buffer.view.selections.primary_index())
    {
        let caret = char_idx_to_display_pos(buffer.text, selection.head, buffer.tab_size);
        if caret.line < start {
            continue;
        }
        let rows_before = (start..caret.line)
            .map(|line| wrapped_line_rows(buffer.text, line, text_width, buffer.tab_size))
            .sum::<usize>();
        let absolute_row = rows_before + caret.col / text_width;
        if absolute_row < scroll_offset {
            continue;
        }
        let row = absolute_row - scroll_offset;
        let col = caret.col % text_width;
        if row < usize::from(text_area.height)
            && col < usize::from(text_area.width)
            && let Some(cell) = frame
                .buffer_mut()
                .cell_mut((text_area.x + col as u16, text_area.y + row as u16))
        {
            let symbol = format!("{}\u{20d2}", cell.symbol());
            cell.set_symbol(&symbol).set_fg(FG);
        }
    }

    // The lines opening the blocks the visible code is in, pinned over the top
    // rows as they are drawn in place — colours, numbers and all — on a tint
    // that sets them apart from the text scrolling underneath. Before the edge
    // badges, which stay on top of them.
    let tint = |line: Line<'static>| {
        Line::from(
            line.spans
                .into_iter()
                .map(|span| {
                    let mut style = span.style;
                    if style.bg.is_none_or(|background| background == BG) {
                        style.bg = Some(STICKY_BG);
                    }
                    Span::styled(span.content, style)
                })
                .collect::<Vec<_>>(),
        )
    };
    for (row, &line) in buffer.sticky_lines.iter().enumerate() {
        let Ok(row) = u16::try_from(row) else { break };
        if row >= area.height {
            break;
        }
        let (gutter, rows) = render_line(line);
        let first_row = Line::from(rows.into_iter().next().unwrap_or_default());
        let gutter_cell = Rect::new(gutter_area.x, area.y + row, gutter_area.width, 1);
        let text_cell = Rect::new(text_area.x, area.y + row, text_area.width, 1);
        // Cleared first: a paragraph only writes where it has text, and the line
        // scrolled underneath would otherwise show through past its end.
        frame.render_widget(Clear, gutter_cell);
        frame.render_widget(Clear, text_cell);
        frame.render_widget(
            Paragraph::new(tint(gutter)).style(Style::default().bg(STICKY_BG)),
            gutter_cell,
        );
        frame.render_widget(
            Paragraph::new(tint(first_row)).style(Style::default().bg(STICKY_BG)),
            text_cell,
        );
    }

    let above_errors = buffer
        .diagnostics
        .iter()
        .filter(|diagnostic| {
            diagnostic_line(buffer.text, diagnostic) < start
                && diagnostic.severity == crate::lsp::DiagnosticSeverity::Error
        })
        .count();
    let above_warnings = buffer
        .diagnostics
        .iter()
        .filter(|diagnostic| {
            diagnostic_line(buffer.text, diagnostic) < start
                && diagnostic.severity == crate::lsp::DiagnosticSeverity::Warning
        })
        .count();
    let below_errors = buffer
        .diagnostics
        .iter()
        .filter(|diagnostic| {
            diagnostic_line(buffer.text, diagnostic) >= end
                && diagnostic.severity == crate::lsp::DiagnosticSeverity::Error
        })
        .count();
    let below_warnings = buffer
        .diagnostics
        .iter()
        .filter(|diagnostic| {
            diagnostic_line(buffer.text, diagnostic) >= end
                && diagnostic.severity == crate::lsp::DiagnosticSeverity::Warning
        })
        .count();
    let above_modified = buffer
        .git_lines
        .iter()
        .filter(|git| git.line < start && git.kind == crate::editor::GitLineKind::Modified)
        .count();
    let above_added = buffer
        .git_lines
        .iter()
        .filter(|git| git.line < start && git.kind == crate::editor::GitLineKind::Added)
        .count();
    let below_modified = buffer
        .git_lines
        .iter()
        .filter(|git| git.line >= end && git.kind == crate::editor::GitLineKind::Modified)
        .count();
    let below_added = buffer
        .git_lines
        .iter()
        .filter(|git| git.line >= end && git.kind == crate::editor::GitLineKind::Added)
        .count();
    draw_edge_badge(
        frame,
        area,
        true,
        above_errors,
        above_warnings,
        above_modified,
        above_added,
    );
    draw_edge_badge(
        frame,
        area,
        false,
        below_errors,
        below_warnings,
        below_modified,
        below_added,
    );

    let cursor = char_idx_to_display_pos(
        buffer.text,
        buffer.view.selections.primary().head,
        buffer.tab_size,
    );
    let rows_before = (start..cursor.line)
        .map(|line| wrapped_line_rows(buffer.text, line, text_width, buffer.tab_size))
        .sum::<usize>();
    let cursor_row = rows_before + cursor.col / text_width;
    let cursor_row = cursor_row.saturating_sub(buffer.view.scroll.wrapped_row_offset);
    let cursor_col = cursor.col % text_width;
    if focused
        && cursor_row < usize::from(text_area.height)
        && cursor_col < usize::from(text_area.width)
    {
        frame.set_cursor_position((
            text_area.x + cursor_col as u16,
            text_area.y + cursor_row as u16,
        ));
    }
}

fn truncate_virtual_diagnostic(message: &str, available: usize) -> String {
    const PREFIX: &str = "    ● ";
    const PREFIX_WIDTH: usize = 6;
    if available <= PREFIX_WIDTH {
        return String::new();
    }
    let mut text = PREFIX.to_owned();
    text.extend(message.chars().take(available - PREFIX_WIDTH));
    text
}

/// The line a diagnostic starts on, derived from its (edit-tracked) char range.
fn diagnostic_line(text: &ropey::Rope, diagnostic: &crate::document::ActiveDiagnostic) -> usize {
    text.char_to_line(diagnostic.range.start.0.min(text.len_chars()))
}

fn diagnostic_color(severity: crate::lsp::DiagnosticSeverity) -> Color {
    match severity {
        crate::lsp::DiagnosticSeverity::Error => Color::Rgb(0xe2, 0x78, 0x78),
        crate::lsp::DiagnosticSeverity::Warning => Color::Rgb(0xe2, 0xa4, 0x78),
        crate::lsp::DiagnosticSeverity::Information => Color::Rgb(0x89, 0xb8, 0xc2),
        crate::lsp::DiagnosticSeverity::Hint => Color::Rgb(0x84, 0xa0, 0xc6),
    }
}

/// Visible ranges that match the current selection's text, for the "same text is
/// also here" highlight. Returns nothing for a bare caret — typing, arrow-key
/// navigation and a plain click leave an empty selection, and flashing the whole
/// file as the caret crosses each word is more distraction than help. The
/// highlight is opt-in: you get it once you actually select something (a
/// double-click word, a shift/drag range).
fn visible_occurrence_ranges(
    text: &ropey::Rope,
    selection: std::ops::Range<usize>,
    first_line: usize,
    end_line: usize,
) -> Vec<std::ops::Range<usize>> {
    if selection.is_empty() {
        return Vec::new();
    }
    let needle: Vec<char> = text.slice(selection).chars().collect();
    // Blank or multi-line selections match noise, not a term worth tracking.
    if needle.iter().all(|character| character.is_whitespace()) || needle.contains(&'\n') {
        return Vec::new();
    }
    let len = text.len_chars();
    let scan_start = text.line_to_char(first_line.min(text.len_lines()));
    let scan_end = if end_line < text.len_lines() {
        text.line_to_char(end_line)
    } else {
        len
    };
    let window: Vec<char> = text.slice(scan_start..scan_end).chars().collect();
    let mut ranges = Vec::new();
    if needle.is_empty() || needle.len() > window.len() {
        return ranges;
    }
    // A needle without a newline never spans a line break, so scanning the whole
    // visible window (newlines and all) can't produce a cross-line match.
    let mut index = 0;
    while index + needle.len() <= window.len() {
        if window[index..index + needle.len()] == needle[..] {
            let start = scan_start + index;
            ranges.push(start..start + needle.len());
            index += needle.len();
        } else {
            index += 1;
        }
    }
    ranges
}

fn matching_bracket_indices(text: &ropey::Rope, cursor: usize) -> Vec<usize> {
    let len = text.len_chars();
    let candidate = [cursor.min(len), cursor.saturating_sub(1)]
        .into_iter()
        .find(|index| {
            *index < len && matches!(text.char(*index), '(' | ')' | '[' | ']' | '{' | '}')
        });
    let Some(index) = candidate else {
        return Vec::new();
    };
    let bracket = text.char(index);
    let (opening, closing, forward) = match bracket {
        '(' => ('(', ')', true),
        '[' => ('[', ']', true),
        '{' => ('{', '}', true),
        ')' => ('(', ')', false),
        ']' => ('[', ']', false),
        '}' => ('{', '}', false),
        _ => return Vec::new(),
    };
    let mut depth = 0usize;
    if forward {
        for other in index + 1..len {
            match text.char(other) {
                character if character == opening => depth += 1,
                character if character == closing && depth == 0 => return vec![index, other],
                character if character == closing => depth -= 1,
                _ => {}
            }
        }
    } else {
        for other in (0..index).rev() {
            match text.char(other) {
                character if character == closing => depth += 1,
                character if character == opening && depth == 0 => return vec![other, index],
                character if character == opening => depth -= 1,
                _ => {}
            }
        }
    }
    Vec::new()
}

/// How a blank column is drawn: an indent guide at the start of each level of
/// the indentation, a dot in whitespace trailing the line, and an ordinary
/// space everywhere else — between words, where marking every blank would make
/// prose unreadable.
fn blank_cell(
    column: usize,
    leading: bool,
    trailing: bool,
    tab_size: usize,
    style: Style,
) -> (String, Style) {
    if trailing {
        return ("·".to_owned(), style.fg(TRAILING_WHITESPACE));
    }
    let tab_size = tab_size.max(1);
    if leading && column.is_multiple_of(tab_size) {
        let level = column / tab_size;
        return (
            "│".to_owned(),
            style.fg(INDENT_GUIDES[level % INDENT_GUIDES.len()]),
        );
    }
    (" ".to_owned(), style)
}

/// Characters that read as ASCII but are not, and are worth pointing out in
/// code: the invisible spaces, the full-width punctuation, the dashes and
/// quotes a Japanese IME leaves behind. Full-width letters and digits are left
/// alone — they are legible as themselves, and flagging them would light up
/// ordinary Japanese text.
fn confusable_with_ascii(character: char) -> bool {
    if matches!(
        character,
        '\u{3000}'                       // 全角スペース
            | '\u{00a0}'                 // NBSP
            | '\u{2000}'..='\u{200b}'    // その他の不可視スペース
            | '\u{2010}'..='\u{2015}'    // ‐ ‑ ‒ – — ―
            | '\u{2018}' | '\u{2019}'    // ' '
            | '\u{201c}' | '\u{201d}'    // " "
            | '\u{2212}'                 // 数学のマイナス
            | '\u{30fc}' // 長音符 ー
    ) {
        return true;
    }
    matches!(character, '\u{ff01}'..='\u{ff5e}') && !character.is_alphanumeric()
}

fn push_cell(rows: &mut Vec<Vec<Span<'static>>>, row: usize, text: String, style: Style) {
    while rows.len() <= row {
        rows.push(Vec::new());
    }
    rows[row].push(Span::styled(text, style));
}

fn wrapped_line_rows(text: &ropey::Rope, line: usize, width: usize, tab_size: usize) -> usize {
    let display_width = text
        .line(line.min(text.len_lines().saturating_sub(1)))
        .chars()
        .take_while(|character| !matches!(character, '\r' | '\n'))
        .fold(0, |column, character| {
            display_col_after(column, character, tab_size)
        });
    display_width.max(1).div_ceil(width.max(1))
}

fn git_gutter_style(kind: crate::editor::GitLineKind) -> (&'static str, Color) {
    match kind {
        crate::editor::GitLineKind::Added => ("▌", Color::Rgb(0xb4, 0xbe, 0x82)),
        crate::editor::GitLineKind::Modified => ("▌", Color::Rgb(0x84, 0xa0, 0xc6)),
        crate::editor::GitLineKind::Deleted => (" ", MUTED),
    }
}

fn semantic_color(token_kind: &str) -> Color {
    match token_kind {
        // Every type-category token rust-analyzer may emit. `builtinType` in
        // particular is what it reports for `usize`, `u8`, `bool`, `str`, … —
        // omitting it left builtin types uncoloured (falling through to FG) once
        // the semantic result replaced the tree-sitter guess, so a signature's
        // `String` stayed cyan while its `usize`s reverted to plain foreground.
        "namespace" | "type" | "class" | "enum" | "interface" | "struct" | "typeParameter"
        | "property" | "enumMember" | "builtinType" | "typeAlias" | "union" | "selfTypeKeyword" => {
            CODE_TYPE
        }
        "function" | "method" => CODE_FUNCTION,
        // Macros and lifetimes get their own accent so `println!`/`vec!` and
        // `'a` don't read as ordinary calls or punctuation.
        "macro" | "lifetime" | "label" => CODE_BUILTIN,
        "keyword" | "modifier" | "selfKeyword" => CODE_KEYWORD,
        // rust-analyzer emits the plain `operator`, but also finer arithmetic/
        // bitwise/comparison/logical variants when negotiated; colour them all
        // as operators so `%`, `==`, `&` stand apart from keywords and numbers.
        "operator" | "arithmetic" | "bitwise" | "comparison" | "logical" => CODE_OPERATOR,
        "string" | "regexp" | "character" | "escapeSequence" => CODE_STRING,
        "number" | "boolean" => CODE_NUMBER,
        "comment" => MUTED,
        "parameter" | "variable" | "const" | "static" | "constParameter" => FG,
        _ => FG,
    }
}

fn highlight_color(kind: Option<&str>) -> Color {
    match kind.unwrap_or_default() {
        kind if kind.contains("comment") => MUTED,
        kind if kind.contains("string") || kind.contains("character") => CODE_STRING,
        kind if kind.contains("boolean") => CODE_NUMBER,
        kind if kind.contains("number") || kind.contains("constant") => CODE_NUMBER,
        // Keep these aligned with `semantic_color`: a token the tree-sitter pass
        // colours must match the colour the LSP semantic pass gives it, or it
        // visibly flips (e.g. a keyword changing hue) when the debounced
        // semantic-tokens result lands a beat after each keystroke.
        kind if kind.contains("keyword") => CODE_KEYWORD,
        kind if kind.contains("operator") => CODE_OPERATOR,
        kind if kind.contains("macro") || kind.contains("lifetime") => CODE_BUILTIN,
        kind if kind.contains("function") => CODE_FUNCTION,
        kind if kind.contains("type") || kind.contains("property") => CODE_TYPE,
        kind if kind.contains("text.title") => CODE_FUNCTION,
        kind if kind.contains("text.literal") => CODE_STRING,
        kind if kind.contains("text.uri") || kind.contains("text.reference") => CODE_TYPE,
        kind if kind.contains("text.emphasis") || kind.contains("text.strong") => {
            Color::Rgb(0xa0, 0x93, 0xc7)
        }
        kind if kind.contains("punctuation") => MUTED,
        _ => FG,
    }
}

/// One block of a status bar, and what it gives up when the bar is narrower
/// than everything it would like to say.
struct StatusSegment {
    text: String,
    background: Color,
    fit: Fit,
}

#[derive(Clone, PartialEq)]
enum Fit {
    /// The pane's subject — a file's path, a folder. Always shown, shortened
    /// from the left when it must be (see [`ellipsize_path`]); `marker` (the
    /// modified and changed-on-disk dots) stays in front of it untouched.
    Name { marker: String },
    /// Kept to the last: the diagnostic counts, a tool's own name.
    Keep,
    /// Given up first when room runs short, lowest rank first.
    Drop(u8),
    /// The transient message: cut short at the end to whatever room is left.
    Message,
}

impl StatusSegment {
    fn new(text: impl Into<String>, background: Color, fit: Fit) -> Self {
        Self {
            text: text.into(),
            background,
            fit,
        }
    }

    fn shown(&self) -> String {
        match &self.fit {
            Fit::Name { marker } => format!("{marker}{}", self.text),
            _ => self.text.clone(),
        }
    }

    /// Columns on screen, padding included.
    fn width(&self) -> usize {
        unicode_width::UnicodeWidthStr::width(self.shown().as_str()) + 2
    }
}

/// Fit `segments` into `width` columns: drop what may be dropped, cut the
/// message short, and only then shorten the name — what the pane is showing
/// is the last thing to lose.
fn fit_status(mut segments: Vec<StatusSegment>, width: usize) -> Vec<StatusSegment> {
    let total =
        |segments: &[StatusSegment]| segments.iter().map(StatusSegment::width).sum::<usize>();
    while total(&segments) > width {
        let Some(index) = segments
            .iter()
            .enumerate()
            .filter_map(|(index, segment)| match segment.fit {
                Fit::Drop(rank) => Some((rank, index)),
                _ => None,
            })
            .min()
            .map(|(_, index)| index)
        else {
            break;
        };
        segments.remove(index);
    }
    if total(&segments) > width
        && let Some(index) = segments
            .iter()
            .position(|segment| segment.fit == Fit::Message)
    {
        let others = total(&segments) - segments[index].width();
        let room = width.saturating_sub(others + 2);
        // A message cut to a word or two says nothing; let the name have it.
        if room < 8 {
            segments.remove(index);
        } else {
            segments[index].text = truncate_end(&segments[index].text, room);
        }
    }
    if total(&segments) > width
        && let Some(index) = segments
            .iter()
            .position(|segment| matches!(segment.fit, Fit::Name { .. }))
    {
        let others = total(&segments) - segments[index].width();
        let marker = match &segments[index].fit {
            Fit::Name { marker } => unicode_width::UnicodeWidthStr::width(marker.as_str()),
            _ => 0,
        };
        let room = width.saturating_sub(others + 2 + marker).max(1);
        segments[index].text = ellipsize_path(&segments[index].text, room);
    }
    segments
}

/// `path` shortened to `room` columns from the left, as `…/folder/file.rs`:
/// the end of a path is what tells two files apart, so the file name and as
/// many folders right above it as fit are kept. Past that, the end of the name
/// itself, as `…le.rs`.
fn ellipsize_path(path: &str, room: usize) -> String {
    use unicode_width::UnicodeWidthStr;
    if path.width() <= room {
        return path.to_owned();
    }
    let parts: Vec<&str> = path.split('/').collect();
    for keep in (1..parts.len()).rev() {
        let candidate = format!("…/{}", parts[parts.len() - keep..].join("/"));
        if candidate.width() <= room {
            return candidate;
        }
    }
    let name = parts.last().copied().unwrap_or(path);
    let mut tail: Vec<char> = Vec::new();
    let mut used = 1;
    for character in name.chars().rev() {
        let width = unicode_width::UnicodeWidthChar::width(character).unwrap_or(0);
        if used + width > room {
            break;
        }
        used += width;
        tail.push(character);
    }
    tail.reverse();
    format!("…{}", tail.into_iter().collect::<String>())
}

/// `text` cut to `room` columns, ending in `…` when anything was cut.
fn truncate_end(text: &str, room: usize) -> String {
    if unicode_width::UnicodeWidthStr::width(text) <= room {
        return text.to_owned();
    }
    let mut kept = String::new();
    let mut used = 1;
    for character in text.chars() {
        let width = unicode_width::UnicodeWidthChar::width(character).unwrap_or(0);
        if used + width > room {
            break;
        }
        used += width;
        kept.push(character);
    }
    kept.push('…');
    kept
}

/// The pane the other half of a split status row belongs to is drawn in one
/// dim shade, so the focused one is the bar that reads as the bar.
const STATUS_UNFOCUSED_BG: Color = Color::Rgb(0x23, 0x27, 0x37);

/// Draw one status bar — a whole row, or one pane's half of it.
fn draw_segments(frame: &mut Frame<'_>, area: Rect, segments: Vec<StatusSegment>, focused: bool) {
    frame.render_widget(
        Paragraph::new(status_line(segments, usize::from(area.width), focused))
            .style(Style::default().bg(STATUS_BG)),
        area,
    );
}

/// The segments, fitted to `width`, as distinct colour blocks. The change of
/// background between blocks is the only divider — there is no separator
/// glyph — so the bar renders the same on any terminal and needs no
/// Powerline/Nerd font (the old U+E0B0 separator lives in the Private Use Area
/// and shows as tofu without one).
fn status_line(segments: Vec<StatusSegment>, width: usize, focused: bool) -> Line<'static> {
    Line::from(
        fit_status(segments, width)
            .into_iter()
            .map(|segment| {
                let (foreground, background) = if focused {
                    (Color::White, segment.background)
                } else {
                    (MUTED, STATUS_UNFOCUSED_BG)
                };
                Span::styled(
                    format!(" {} ", segment.shown()),
                    Style::default().fg(foreground).bg(background),
                )
            })
            .collect::<Vec<_>>(),
    )
}

/// What a file pane's bar says. The focused one says everything; the other
/// names its file and its diagnostic count, which is what tells the two apart
/// and what is worth noticing from across the split.
fn file_status_segments(
    editor: &Editor,
    buffer: &ActiveBuffer<'_>,
    focused: bool,
) -> Vec<StatusSegment> {
    let marker = if buffer.modified { "● " } else { "" };
    let external = if buffer.external_changed { "⚠ " } else { "" };
    let errors = buffer
        .diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.severity == crate::lsp::DiagnosticSeverity::Error)
        .count();
    let warnings = buffer
        .diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.severity == crate::lsp::DiagnosticSeverity::Warning)
        .count();
    let mut segments = vec![StatusSegment::new(
        buffer.name.clone(),
        Color::Rgb(0x35, 0x4f, 0x7a),
        Fit::Name {
            marker: format!("{external}{marker}"),
        },
    )];
    if focused {
        segments.push(StatusSegment::new(
            buffer.language_status.clone(),
            Color::Rgb(0x35, 0x65, 0x70),
            Fit::Drop(0),
        ));
        if let Some(git) = git_status_label(buffer.git_branch, buffer.git_status) {
            segments.push(StatusSegment::new(
                git,
                Color::Rgb(0x3f, 0x64, 0x53),
                Fit::Drop(1),
            ));
        }
    }
    segments.push(StatusSegment::new(
        format!("E:{errors} W:{warnings}"),
        if errors > 0 {
            Color::Rgb(0x8f, 0x3f, 0x4d)
        } else if warnings > 0 {
            Color::Rgb(0x8a, 0x63, 0x35)
        } else {
            Color::Rgb(0x3b, 0x4a, 0x62)
        },
        Fit::Keep,
    ));
    if focused {
        segments.extend(message_segment(editor));
    }
    segments
}

/// The transient message, on whichever bar is the focused one.
fn message_segment(editor: &Editor) -> Option<StatusSegment> {
    editor
        .status()
        .map(|status| StatusSegment::new(status, Color::Rgb(0x4b, 0x4f, 0x61), Fit::Message))
}

/// A whole-row bar for a lone file pane.
fn draw_status(frame: &mut Frame<'_>, area: Rect, editor: &Editor, buffer: &ActiveBuffer<'_>) {
    draw_segments(
        frame,
        area,
        file_status_segments(editor, buffer, true),
        true,
    );
}

/// The status row under a split: each pane's bar sits under that pane, so the
/// file that is not focused is named somewhere too, and the focused one's bar
/// is under the pane it describes rather than always on the left.
fn split_status_areas(frame: &mut Frame<'_>, area: Rect) -> (Rect, Rect) {
    frame.render_widget(Block::default().style(Style::default().bg(STATUS_BG)), area);
    let (left, _, right) = split_panes(area);
    (left, right)
}

/// Two file panes side by side: each one's bar under it, the focused one in
/// full and the other dimmed.
fn draw_split_status(
    frame: &mut Frame<'_>,
    area: Rect,
    editor: &Editor,
    left: &ActiveBuffer<'_>,
    right: &ActiveBuffer<'_>,
) {
    let right_focused = editor.focused_side() == crate::editor::Side::Right;
    let (left_area, right_area) = split_status_areas(frame, area);
    draw_segments(
        frame,
        left_area,
        file_status_segments(editor, left, !right_focused),
        !right_focused,
    );
    draw_segments(
        frame,
        right_area,
        file_status_segments(editor, right, right_focused),
        right_focused,
    );
}

/// What a tool in the right pane is, in a word or two.
fn tool_status_segments(editor: &Editor, focused: bool) -> Vec<StatusSegment> {
    let label = |text: &str| StatusSegment::new(text, Color::Rgb(0x35, 0x4f, 0x7a), Fit::Keep);
    let detail = |text: String| {
        StatusSegment::new(
            text,
            Color::Rgb(0x3b, 0x4a, 0x62),
            Fit::Name {
                marker: String::new(),
            },
        )
    };
    let mut segments = if let Some(search) = editor.search_view() {
        let scope = match search.scope {
            crate::editor::SearchScope::CurrentBuffer => "file",
            crate::editor::SearchScope::AllBuffers => "buffers",
            crate::editor::SearchScope::Directory => "dir",
        };
        vec![
            label("find"),
            StatusSegment::new(
                format!("{scope} · {} hits", search.total),
                Color::Rgb(0x3b, 0x4a, 0x62),
                Fit::Keep,
            ),
        ]
    } else if let Some(tree) = editor.tree_view() {
        vec![label("tree"), detail(home_relative(&tree.root))]
    } else if editor.shell_visible() {
        let mut segments = vec![label("terminal")];
        if let Some(cwd) = editor.terminal_cwd() {
            segments.push(detail(home_relative(&cwd.display().to_string())));
        }
        segments
    } else {
        Vec::new()
    };
    if focused {
        segments.extend(message_segment(editor));
    }
    segments
}

/// `path` with the home directory written as `~`, the way a shell prompt says
/// it — shorter, and the part that would be cut first anyway.
fn home_relative(path: &str) -> String {
    match std::env::var("HOME") {
        Ok(home) if !home.is_empty() && path.starts_with(&home) => {
            format!("~{}", &path[home.len()..])
        }
        _ => path.to_owned(),
    }
}

/// The reader's own status line. It cannot reuse [`draw_status`], which reports
/// on an editable buffer, so it says what the reader is and why it opened: the
/// file, that it is read only, and the size that made it so.
fn draw_large_status(
    frame: &mut Frame<'_>,
    area: Rect,
    editor: &Editor,
    buffer: &crate::editor::LargeBuffer<'_>,
) {
    // The same slots and colors as any other buffer. The language slot says what
    // this pane is instead of which grammar it uses, and the diagnostic counts —
    // nothing analyses a file this big — give their slot to the size, which is
    // the reason it opened read only.
    let mut segments = vec![
        StatusSegment::new(
            buffer.name.clone(),
            Color::Rgb(0x35, 0x4f, 0x7a),
            Fit::Name {
                marker: String::new(),
            },
        ),
        // Kept: it is what the pane is and why nothing in it can be edited.
        StatusSegment::new(LARGE_FILE_STATUS, Color::Rgb(0x35, 0x65, 0x70), Fit::Keep),
        StatusSegment::new(
            human_bytes(buffer.file.len_bytes()),
            Color::Rgb(0x3b, 0x4a, 0x62),
            Fit::Keep,
        ),
    ];
    segments.extend(message_segment(editor));
    draw_segments(frame, area, segments, true);
}

/// Sizes in the unit a reader would say out loud: 12.0MB, not 12582958 bytes.
fn human_bytes(bytes: usize) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut size = bytes as f64;
    let mut unit = 0;
    while size >= 1024.0 && unit + 1 < UNITS.len() {
        size /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes}B")
    } else {
        format!("{size:.1}{}", UNITS[unit])
    }
}

fn git_status_label(branch: Option<&str>, status: Option<&str>) -> Option<String> {
    let branch = branch?;
    Some(status.map_or_else(
        || format!("<git> clean @{branch}"),
        |status| format!("<git> {status} @{branch}"),
    ))
}

fn draw_status_text(frame: &mut Frame<'_>, area: Rect, status: &str) {
    frame.render_widget(
        Paragraph::new(status).style(Style::default().fg(FG).bg(STATUS_BG)),
        area,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{Terminal, backend::TestBackend};

    #[test]
    fn terminal_cells_preserve_ansi_colors_and_attributes() {
        let mut parser = vt100::Parser::new(2, 10, 0);
        parser.process(b"\x1b[31;44;1mR\x1b[0mN");

        let lines = terminal_lines(parser.screen(), 1, 10, None);
        let colored = &lines[0].spans[0];

        assert_eq!(colored.content.as_ref(), "R");
        assert_eq!(colored.style.fg, Some(Color::Indexed(1)));
        assert_eq!(colored.style.bg, Some(Color::Indexed(4)));
        assert!(colored.style.add_modifier.contains(Modifier::BOLD));
    }

    #[test]
    fn terminal_selection_is_rendered_without_changing_its_text() {
        let mut parser = vt100::Parser::new(2, 10, 0);
        parser.process(b"hello");
        let lines = terminal_lines(
            parser.screen(),
            1,
            10,
            Some(crate::editor::TerminalSelectionView {
                start: (0, 1),
                end: (0, 3),
            }),
        );

        assert_eq!(
            lines[0]
                .spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect::<String>(),
            "hello     "
        );
        assert!(lines[0].spans.iter().any(|span| {
            span.style.add_modifier.contains(Modifier::REVERSED) && span.content.contains("ell")
        }));
    }

    #[test]
    fn popup_frame_draws_visible_line_borders() {
        let backend = TestBackend::new(20, 8);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                draw_popup_frame(
                    frame,
                    Rect {
                        x: 2,
                        y: 1,
                        width: 10,
                        height: 4,
                    },
                );
            })
            .unwrap();
        let buffer = terminal.backend().buffer();

        assert_eq!(buffer[(2, 1)].symbol(), "┌");
        assert_eq!(buffer[(11, 1)].symbol(), "┐");
        assert_eq!(buffer[(2, 4)].symbol(), "└");
        assert_eq!(buffer[(11, 4)].symbol(), "┘");
    }

    #[test]
    fn git_gutter_uses_colored_bars_and_hides_deletions() {
        let (added, added_color) = git_gutter_style(crate::editor::GitLineKind::Added);
        let (modified, modified_color) = git_gutter_style(crate::editor::GitLineKind::Modified);
        let (deleted, _) = git_gutter_style(crate::editor::GitLineKind::Deleted);

        assert_eq!(added, "▌");
        assert_eq!(added_color, Color::Rgb(0xb4, 0xbe, 0x82));
        assert_eq!(modified, "▌");
        assert_eq!(modified_color, Color::Rgb(0x84, 0xa0, 0xc6));
        assert_eq!(deleted, " ");
    }

    #[test]
    fn semantic_color_fallback_stays_readable() {
        assert_eq!(semantic_color("unresolvedReference"), FG);
        assert_eq!(semantic_color("unknown"), FG);
    }

    #[test]
    fn builtin_types_are_coloured_like_other_types() {
        // rust-analyzer reports `usize`/`u8`/`bool`/`str` as `builtinType`; it must
        // read as a type, not fall through to plain foreground.
        assert_eq!(semantic_color("builtinType"), CODE_TYPE);
        assert_eq!(semantic_color("struct"), CODE_TYPE);
        assert_eq!(semantic_color("builtinType"), semantic_color("struct"));
    }

    #[test]
    fn keywords_operators_and_numbers_are_distinct_hues() {
        // `fn`, `%` and `2` sharing one colour was the readability complaint; the
        // three categories must stay visually separable in both highlight passes.
        let keyword = semantic_color("keyword");
        let operator = semantic_color("operator");
        let number = semantic_color("number");
        assert_ne!(keyword, operator);
        assert_ne!(operator, number);
        assert_ne!(keyword, number);
        // The tree-sitter fallback must agree so nothing flickers between passes.
        assert_eq!(highlight_color(Some("keyword")), keyword);
        assert_eq!(highlight_color(Some("operator")), operator);
        assert_eq!(highlight_color(Some("number")), number);
    }

    #[test]
    fn git_and_diagnostic_markers_use_separate_gutter_columns() {
        let backend = TestBackend::new(20, 4);
        let mut terminal = Terminal::new(backend).unwrap();
        let text = ropey::Rope::from_str("value");
        let view = crate::view::View::new(crate::document::DocumentId(0));
        let diagnostics = vec![crate::document::ActiveDiagnostic {
            range: crate::position::CharIdx(0)..crate::position::CharIdx(1),
            severity: crate::lsp::DiagnosticSeverity::Error,
            message: "error".to_owned(),
        }];
        let git_lines = vec![crate::editor::GitLine {
            line: 0,
            kind: crate::editor::GitLineKind::Modified,
        }];
        let buffer = crate::editor::ActiveBuffer {
            name: "file.rs".to_owned(),
            text: &text,
            view: &view,
            modified: false,
            external_changed: false,
            language: Some("rust"),
            tab_size: 4,
            language_status: "<lsp> rust: ready".to_owned(),
            diagnostics: &diagnostics,
            git_lines: &git_lines,
            git_branch: Some("main"),
            git_status: Some("M"),
            semantic_spans: &[],
            syntax_spans: &[],
            sticky_lines: Vec::new(),
        };

        terminal
            .draw(|frame| draw_buffer(frame, Rect::new(0, 0, 20, 3), &buffer, true))
            .unwrap();

        let rendered = terminal.backend().buffer();
        assert_eq!(rendered[(0, 0)].symbol(), "▌");
        assert_eq!(rendered[(1, 0)].symbol(), "×");
    }

    #[test]
    fn selected_text_occurrences_are_subtly_highlighted() {
        use crate::editor::{Command, Direction, Unit};
        let backend = TestBackend::new(30, 3);
        let mut terminal = Terminal::new(backend).unwrap();
        let mut editor = Editor::default();
        editor.update(crate::editor::AppEvent::TextPaste("foo bar foo".to_owned()));
        // Select the first "foo" (chars 0..3).
        editor.update(
            Command::Move {
                direction: Direction::Left,
                unit: Unit::Document,
                extend: false,
            }
            .into(),
        );
        for _ in 0..3 {
            editor.update(
                Command::Move {
                    direction: Direction::Right,
                    unit: Unit::Character,
                    extend: true,
                }
                .into(),
            );
        }

        terminal.draw(|frame| draw(frame, &editor)).unwrap();

        let rendered = terminal.backend().buffer();
        // The selected instance keeps the selection colour; the other "foo" gets
        // the occurrence highlight; "bar" is untouched.
        assert_eq!(rendered[(5, 0)].bg, SELECTION);
        assert_eq!(rendered[(13, 0)].bg, OCCURRENCE_BG);
        assert_eq!(rendered[(9, 0)].bg, BG);
    }

    #[test]
    fn a_bare_caret_does_not_highlight_occurrences() {
        let backend = TestBackend::new(30, 3);
        let mut terminal = Terminal::new(backend).unwrap();
        let mut editor = Editor::default();
        editor.update(crate::editor::AppEvent::TextPaste("foo bar foo".to_owned()));

        // No selection — typing/arrow navigation must not flash the whole file.
        terminal.draw(|frame| draw(frame, &editor)).unwrap();

        let rendered = terminal.backend().buffer();
        assert_eq!(rendered[(5, 0)].bg, BG);
        assert_eq!(rendered[(13, 0)].bg, BG);
    }

    #[test]
    fn matching_brackets_next_to_the_caret_are_highlighted() {
        let backend = TestBackend::new(20, 3);
        let mut terminal = Terminal::new(backend).unwrap();
        let mut editor = Editor::default();
        editor.update(crate::editor::AppEvent::TextPaste("(x)".to_owned()));

        terminal.draw(|frame| draw(frame, &editor)).unwrap();

        let rendered = terminal.backend().buffer();
        assert_eq!(rendered[(5, 0)].bg, MATCHING_BRACKET_BG);
        assert_eq!(rendered[(7, 0)].bg, MATCHING_BRACKET_BG);
        assert!(rendered[(5, 0)].modifier.contains(Modifier::BOLD));
    }

    #[test]
    fn edge_badge_separates_error_warning_modified_and_added_counts() {
        let backend = TestBackend::new(30, 3);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                draw_edge_badge(frame, Rect::new(0, 0, 30, 3), false, 2, 3, 4, 5);
            })
            .unwrap();

        let buffer = terminal.backend().buffer();
        let row = (0..30)
            .map(|column| buffer[(column, 2)].symbol())
            .collect::<String>();
        assert!(row.ends_with("↓ E2 W3 M4 A5"));
        assert_eq!(buffer[(19, 2)].fg, Color::Rgb(0xe2, 0x78, 0x78));
        assert_eq!(buffer[(22, 2)].fg, Color::Rgb(0xe2, 0xa4, 0x78));
        assert_eq!(buffer[(25, 2)].fg, Color::Rgb(0x84, 0xa0, 0xc6));
        assert_eq!(buffer[(28, 2)].fg, Color::Rgb(0xb4, 0xbe, 0x82));
    }

    #[test]
    fn edge_badge_hit_maps_columns_to_the_segment_drawn_there() {
        // Same layout as the draw test above: within a width-30 pane the bottom
        // badge renders "↓ E2 W3 M4 A5" right-aligned, so its arrow sits at
        // column 17 and each count follows.
        let hit = |column| edge_badge_hit(0, 30, 3, false, 2, 3, 4, 5, column, 2);

        assert_eq!(
            hit(17),
            Some(EdgeBadgeHit {
                above: false,
                category: EdgeBadgeCategory::Any,
            })
        );
        assert_eq!(hit(19).unwrap().category, EdgeBadgeCategory::Error);
        assert_eq!(hit(22).unwrap().category, EdgeBadgeCategory::Warning);
        assert_eq!(hit(25).unwrap().category, EdgeBadgeCategory::Modified);
        assert_eq!(hit(28).unwrap().category, EdgeBadgeCategory::Added);
        // Left of the badge, and on the top row where only an above-badge lives.
        assert_eq!(hit(16), None);
        assert_eq!(edge_badge_hit(0, 30, 3, false, 2, 3, 4, 5, 19, 0), None);
    }

    #[test]
    fn edge_badge_hit_skips_absent_counts() {
        // With only warnings and modified the badge is "↓ W3 M4" right-aligned in
        // the width-30 pane, so its arrow is at column 23 and the segments follow
        // with no gap left for the absent error count.
        let hit = |column| edge_badge_hit(0, 30, 3, false, 0, 3, 4, 0, column, 2);
        assert_eq!(hit(23).unwrap().category, EdgeBadgeCategory::Any);
        assert_eq!(hit(25).unwrap().category, EdgeBadgeCategory::Warning);
        assert_eq!(hit(28).unwrap().category, EdgeBadgeCategory::Modified);
    }

    #[test]
    fn a_long_path_keeps_its_end_when_shortened() {
        let path = "src/editor/very/deep/folder/mod.rs";
        // Room for all of it: untouched.
        assert_eq!(ellipsize_path(path, 80), path);
        // Short of that: the file and as many folders above it as fit.
        assert_eq!(ellipsize_path(path, 18), "…/folder/mod.rs");
        assert_eq!(ellipsize_path(path, 10), "…/mod.rs");
        // Not even `…/name`: the end of the name itself.
        assert_eq!(ellipsize_path(path, 5), "…d.rs");
    }

    /// Each column of `row` as text, so a half of the status row can be read.
    fn row_text(
        terminal: &Terminal<TestBackend>,
        row: u16,
        columns: std::ops::Range<u16>,
    ) -> String {
        let buffer = terminal.backend().buffer();
        columns
            .map(|column| buffer[(column, row)].symbol())
            .collect()
    }

    #[test]
    fn a_split_names_both_files_each_under_its_own_pane() {
        let mut editor = Editor::default();
        editor.update(crate::editor::AppEvent::Resize { cols: 100, rows: 6 });
        editor.open_paths([
            std::path::PathBuf::from("left.rs"),
            std::path::PathBuf::from("right.rs"),
        ]);
        for id in [1, 2] {
            editor.update(crate::editor::AppEvent::Io(
                crate::editor::IoEvent::FileLoaded {
                    id: crate::document::DocumentId(id),
                    result: Ok(String::new()),
                },
            ));
        }
        // right.rs is active; the split brings left.rs up on the right and the
        // focus with it, leaving right.rs on the left, unfocused.
        editor.update(crate::editor::Command::ToggleSplit.into());
        let mut terminal = Terminal::new(TestBackend::new(100, 6)).unwrap();

        terminal.draw(|frame| draw(frame, &editor)).unwrap();

        // The status row is split at the panes' divider (column 50).
        let left = row_text(&terminal, 5, 0..50);
        let right = row_text(&terminal, 5, 51..100);
        assert!(left.contains("right.rs"), "{left}");
        assert!(right.contains("left.rs"), "{right}");
        // The focused side says everything; the other only its name and count,
        // dimmed.
        assert!(right.contains("<lsp> rust"), "{right}");
        assert!(!left.contains("<lsp>"), "{left}");
        assert!(left.contains("E:0"), "{left}");
        assert_eq!(terminal.backend().buffer()[(1, 5)].fg, MUTED);
    }

    #[test]
    fn a_narrow_bar_gives_up_details_before_the_files_name() {
        let mut editor = Editor::default();
        editor.update(crate::editor::AppEvent::Resize { cols: 30, rows: 4 });
        editor.open_paths([std::path::PathBuf::from(
            "src/editor/very/deep/folder/mod.rs",
        )]);
        editor.update(crate::editor::AppEvent::Io(
            crate::editor::IoEvent::FileLoaded {
                id: crate::document::DocumentId(1),
                result: Ok(String::new()),
            },
        ));
        let mut terminal = Terminal::new(TestBackend::new(30, 4)).unwrap();

        terminal.draw(|frame| draw(frame, &editor)).unwrap();

        let bar = row_text(&terminal, 3, 0..30);
        // The language went first; the counts stay; the path keeps its end.
        assert!(!bar.contains("<syntax>"), "{bar}");
        assert!(bar.contains("E:0 W:0"), "{bar}");
        assert!(bar.contains("…/") && bar.contains("mod.rs"), "{bar}");
    }

    #[test]
    fn a_tool_in_the_right_pane_says_what_it_is() {
        let mut editor = Editor::default();
        editor.update(crate::editor::AppEvent::Resize { cols: 100, rows: 6 });
        let token = match editor
            .update(crate::editor::Command::ToggleShell.into())
            .as_slice()
        {
            [crate::editor::Effect::SpawnShell { token, .. }] => *token,
            other => panic!("expected a shell spawn, got {other:?}"),
        };
        // Where the shell is comes from its own report, as it does live.
        editor.update(crate::editor::AppEvent::Terminal(
            crate::editor::TerminalEvent::Output {
                token,
                bytes: b"\x1b]7;file://host/srv/project\x07".to_vec(),
            },
        ));
        let mut terminal = Terminal::new(TestBackend::new(100, 6)).unwrap();

        terminal.draw(|frame| draw(frame, &editor)).unwrap();

        let right = row_text(&terminal, 5, 51..100);
        assert!(right.contains("terminal"), "{right}");
        assert!(right.contains("/srv/project"), "{right}");

        // The find pane: what it searches and how many hits.
        editor.update(crate::editor::Command::OpenSearch.into());
        terminal.draw(|frame| draw(frame, &editor)).unwrap();
        let right = row_text(&terminal, 5, 51..100);
        assert!(right.contains("find"), "{right}");
        assert!(right.contains("file · 0 hits"), "{right}");
    }

    #[test]
    fn statusline_segments_are_distinct_color_blocks_without_a_separator_glyph() {
        let first = Color::Rgb(1, 2, 3);
        let second = Color::Rgb(4, 5, 6);
        let line = status_line(
            vec![
                StatusSegment::new("file.rs", first, Fit::Keep),
                StatusSegment::new("<git> M @main", second, Fit::Keep),
            ],
            80,
            true,
        );

        // One span per segment and no separator span: the background color
        // change is the only divider, so the bar needs no Powerline/Nerd font.
        assert_eq!(line.spans.len(), 2);
        assert_eq!(line.spans[0].content.as_ref(), " file.rs ");
        assert_eq!(line.spans[0].style.bg, Some(first));
        assert_eq!(line.spans[1].content.as_ref(), " <git> M @main ");
        assert_eq!(line.spans[1].style.bg, Some(second));
    }

    #[test]
    fn git_status_label_shows_branch_and_porcelain_state() {
        assert_eq!(
            git_status_label(Some("main"), Some("M")),
            Some("<git> M @main".to_owned())
        );
        assert_eq!(
            git_status_label(Some("main"), None),
            Some("<git> clean @main".to_owned())
        );
        assert_eq!(git_status_label(None, Some("M")), None);
    }

    #[test]
    fn picker_item_highlights_fuzzy_matched_characters() {
        let item = crate::editor::PickerViewItem {
            label: "diff".to_owned(),
            matched: vec![0, 2],
        };

        let line = picker_item_line(&item, false, 20);

        assert_eq!(line.spans[0].style.fg, Some(Color::Yellow));
        assert_eq!(line.spans[1].style.fg, Some(FG));
        assert_eq!(line.spans[2].style.fg, Some(Color::Yellow));
        assert!(line.spans[0].style.add_modifier.contains(Modifier::BOLD));
    }

    #[test]
    fn long_logical_lines_count_as_multiple_soft_wrapped_rows() {
        let text = ropey::Rope::from_str("abcdefghij");

        assert_eq!(wrapped_line_rows(&text, 0, 5, 4), 2);
        assert_eq!(wrapped_line_rows(&text, 0, 20, 4), 1);
    }

    #[test]
    fn soft_wrap_continuations_stay_to_the_right_of_the_gutter() {
        let backend = TestBackend::new(10, 5);
        let mut terminal = Terminal::new(backend).unwrap();
        let mut editor = Editor::default();
        editor.update(crate::editor::AppEvent::Resize { cols: 10, rows: 5 });
        editor.update(crate::editor::AppEvent::TextPaste("abcdefghij".to_owned()));

        terminal.draw(|frame| draw(frame, &editor)).unwrap();

        let buffer = terminal.backend().buffer();
        assert!((0..5).all(|column| buffer[(column, 1)].symbol() == " "));
        assert_eq!(buffer[(5, 1)].symbol(), "f");
    }

    #[test]
    fn tab_expanded_lines_wrap_at_a_fixed_width_so_the_caret_stays_aligned() {
        let backend = TestBackend::new(10, 5);
        let mut terminal = Terminal::new(backend).unwrap();
        let mut editor = Editor::default();
        editor.update(crate::editor::AppEvent::Resize { cols: 10, rows: 5 });
        // A leading tab expands to spaces (word-break opportunities); the display
        // string "    abcdef" is 10 columns wide and must wrap at exactly text_width
        // (5) rather than at the whitespace, or the caret math drifts from the text.
        editor.update(crate::editor::AppEvent::TextPaste("\tabcdef".to_owned()));

        terminal.draw(|frame| draw(frame, &editor)).unwrap();

        let buffer = terminal.backend().buffer();
        // gutter is 5 wide, so text begins at column 5: row 0 shows "    a", the
        // first column of the indentation carrying its guide.
        assert_eq!(buffer[(5, 0)].symbol(), "│");
        assert!((6..9).all(|column| buffer[(column, 0)].symbol() == " "));
        assert_eq!(buffer[(9, 0)].symbol(), "a");
        // The continuation row resumes with the very next character, "bcdef".
        assert_eq!(buffer[(5, 1)].symbol(), "b");
        assert_eq!(buffer[(6, 1)].symbol(), "c");
    }

    #[test]
    fn indentation_trailing_blanks_and_look_alikes_are_all_visible() {
        let backend = TestBackend::new(24, 6);
        let mut terminal = Terminal::new(backend).unwrap();
        let mut editor = Editor::default();
        editor.update(crate::editor::AppEvent::Resize { cols: 24, rows: 6 });
        editor.update(crate::editor::AppEvent::TextPaste(
            "if a {\n    b\n        c  \n}\n\u{3000}x".to_owned(),
        ));

        terminal.draw(|frame| draw(frame, &editor)).unwrap();

        let buffer = terminal.backend().buffer();
        // The gutter is 5 wide, so the text starts at column 5.
        // One indent: a guide at the start of the level, then plain blanks.
        assert_eq!(buffer[(5, 1)].symbol(), "│");
        assert_eq!(buffer[(5, 1)].fg, INDENT_GUIDES[0]);
        assert!((6..9).all(|column| buffer[(column, 1)].symbol() == " "));
        assert_eq!(buffer[(9, 1)].symbol(), "b");

        // Two indents: the second level takes the next colour along.
        assert_eq!(buffer[(9, 2)].symbol(), "│");
        assert_eq!(buffer[(9, 2)].fg, INDENT_GUIDES[1]);
        // Blanks left at the end of the line are dotted rather than guided.
        assert_eq!(buffer[(14, 2)].symbol(), "·");
        assert_eq!(buffer[(14, 2)].fg, TRAILING_WHITESPACE);

        // A full-width space has no glyph to colour, so the block shows instead.
        assert_eq!(buffer[(5, 4)].bg, CONFUSABLE_BG);
        assert_eq!(buffer[(7, 4)].symbol(), "x");
    }

    #[test]
    fn the_file_tree_hangs_each_level_from_a_guide() {
        use crate::editor::{AppEvent, Command, IoEvent, TreeEntry};
        let root = std::path::PathBuf::from("/ws");
        let mut editor = Editor::default();
        editor.set_workspace_root(root.clone());
        editor.update(AppEvent::Resize { cols: 80, rows: 8 });
        editor.open_paths([root.join("src/editor/mod.rs")]);
        editor.update(Command::ToggleTree.into());
        let entry = |path: &str, is_dir| TreeEntry {
            name: path.rsplit('/').next().unwrap().to_owned(),
            path: root.join(path),
            is_dir,
        };
        for (folder, entries) in [
            ("", vec![entry("src", true)]),
            ("src", vec![entry("src/editor", true)]),
            ("src/editor", vec![entry("src/editor/mod.rs", false)]),
        ] {
            let path = if folder.is_empty() {
                root.clone()
            } else {
                root.join(folder)
            };
            editor.update(AppEvent::Io(IoEvent::DirectoryListed {
                path,
                result: Ok(entries),
            }));
        }
        let mut terminal = Terminal::new(TestBackend::new(80, 8)).unwrap();

        terminal.draw(|frame| draw(frame, &editor)).unwrap();

        // The tree pane starts at column 41; row 0 is the root heading, then
        // `src` (depth 0), `editor` (depth 1), `mod.rs` (depth 2).
        let buffer = terminal.backend().buffer();
        assert_eq!(buffer[(41, 1)].symbol(), "▾");
        // Each deeper row hangs from a guide straight under its folder's ▾,
        // one colour per level as in the editor's indentation.
        assert_eq!(buffer[(41, 2)].symbol(), "│");
        assert_eq!(buffer[(41, 2)].fg, INDENT_GUIDES[0]);
        assert_eq!(buffer[(43, 2)].symbol(), "▾");
        assert_eq!(buffer[(41, 3)].symbol(), "│");
        assert_eq!(buffer[(43, 3)].symbol(), "│");
        assert_eq!(buffer[(43, 3)].fg, INDENT_GUIDES[1]);
    }

    #[test]
    fn the_lines_a_scrolled_function_sits_in_are_drawn_over_the_top() {
        let mut editor = Editor::default();
        editor.update(crate::editor::AppEvent::Resize { cols: 40, rows: 12 });
        let mut source = vec!["impl Thing {".to_owned(), "    fn work() {".to_owned()];
        source.extend((0..30).map(|step| format!("        step{step}();")));
        source.extend(["    }".to_owned(), "}".to_owned()]);
        editor.update(crate::editor::AppEvent::TextPaste(source.join("\n")));
        editor.update(
            crate::editor::Command::Move {
                direction: crate::editor::Direction::Left,
                unit: crate::editor::Unit::Document,
                extend: false,
            }
            .into(),
        );
        editor.update(crate::editor::AppEvent::Mouse(crate::editor::MouseInput {
            event: crossterm::event::MouseEvent {
                kind: crossterm::event::MouseEventKind::ScrollDown,
                column: 10,
                row: 5,
                modifiers: crossterm::event::KeyModifiers::NONE,
            },
            clicks: 1,
        }));
        let mut terminal = Terminal::new(TestBackend::new(40, 12)).unwrap();

        terminal.draw(|frame| draw(frame, &editor)).unwrap();

        // The top two rows are the pinned lines, numbered as they are in the
        // file, on the header's tint; the row under them is where the scroll
        // actually is.
        let row = |terminal: &Terminal<TestBackend>, row: u16| {
            let buffer = terminal.backend().buffer();
            (0..40)
                .map(|column| buffer[(column, row)].symbol())
                .collect::<String>()
        };
        assert!(
            row(&terminal, 0).contains("1 impl Thing {"),
            "{}",
            row(&terminal, 0)
        );
        assert!(
            row(&terminal, 1).contains("2 │   fn work() {"),
            "{}",
            row(&terminal, 1)
        );
        assert!(row(&terminal, 2).contains("step"), "{}", row(&terminal, 2));
        assert_eq!(terminal.backend().buffer()[(20, 0)].bg, STICKY_BG);
        // Nothing of the line underneath shows past the pinned one's end.
        assert!(
            row(&terminal, 0).trim_end().ends_with("impl Thing {"),
            "{}",
            row(&terminal, 0)
        );
    }

    #[test]
    fn find_and_replace_opens_as_a_right_pane_with_scope_tabs_and_results() {
        let backend = TestBackend::new(40, 12);
        let mut terminal = Terminal::new(backend).unwrap();
        let mut editor = Editor::default();
        editor.update(crate::editor::AppEvent::Resize { cols: 40, rows: 12 });
        editor.update(crate::editor::AppEvent::TextPaste("foo bar foo".to_owned()));
        editor.update(crate::editor::Command::OpenReplace.into());
        for character in "foo".chars() {
            editor.update(crate::editor::AppEvent::TextInput(character));
        }

        terminal.draw(|frame| draw(frame, &editor)).unwrap();

        let buffer = terminal.backend().buffer();
        let screen: String = (0..12)
            .flat_map(|row| (0..40).map(move |column| (column, row)))
            .map(|(column, row)| buffer[(column, row)].symbol().to_owned())
            .collect();
        assert!(screen.contains("Find"), "find box missing: {screen:?}");
        assert!(
            screen.contains("Replace"),
            "replace box missing: {screen:?}"
        );
        assert!(screen.contains("file"), "scope tabs missing: {screen:?}");
        // "foo" occurs twice in the current buffer.
        assert!(
            screen.contains("2 hits"),
            "result count missing: {screen:?}"
        );
    }

    #[test]
    fn a_find_result_fills_the_match_and_dims_the_location_column() {
        let backend = TestBackend::new(40, 12);
        let mut terminal = Terminal::new(backend).unwrap();
        let mut editor = Editor::default();
        editor.update(crate::editor::AppEvent::Resize { cols: 40, rows: 12 });
        editor.update(crate::editor::AppEvent::TextPaste("bar foo".to_owned()));
        editor.update(crate::editor::Command::OpenSearch.into());
        for character in "foo".chars() {
            editor.update(crate::editor::AppEvent::TextInput(character));
        }

        terminal.draw(|frame| draw(frame, &editor)).unwrap();
        let buffer = terminal.backend().buffer();

        // The result row is the one carrying the dashed column separator — the
        // editor pane also shows "bar foo", so match on the separator instead.
        let separator_glyph = crate::editor::SEARCH_COLUMN_SEPARATOR.trim();
        let row = (0..12)
            .find(|row| {
                (0..40)
                    .map(|column| buffer[(column, *row)].symbol())
                    .collect::<String>()
                    .contains(separator_glyph)
            })
            .expect("result row missing");
        let line: String = (0..40)
            .map(|column| buffer[(column, row)].symbol())
            .collect();
        // `┆` is multi-byte, so convert byte offsets to screen columns.
        let column_of = |needle: &str| -> u16 {
            let byte = line
                .find(needle)
                .unwrap_or_else(|| panic!("{needle} missing"));
            line[..byte].chars().count() as u16
        };
        let match_column = column_of("foo");

        // The match is a filled block, not a bare tint, so it reads against the
        // lighter popup background.
        assert_eq!(buffer[(match_column, row)].bg, SEARCH_MATCH_BG);
        assert_eq!(buffer[(match_column, row)].fg, SEARCH_MATCH_FG);
        // The text before it is ordinary foreground, and the location column dim.
        let before = column_of("bar");
        assert_eq!(buffer[(before, row)].bg, POPUP_BG);
        assert_eq!(buffer[(before, row)].fg, FG);
        let separator = column_of(separator_glyph);
        assert_eq!(buffer[(separator, row)].fg, MUTED);
    }

    #[test]
    fn the_caret_follows_focus_between_the_document_and_the_find_pane() {
        let backend = TestBackend::new(40, 14);
        let mut terminal = Terminal::new(backend).unwrap();
        let mut editor = Editor::default();
        editor.update(crate::editor::AppEvent::Resize { cols: 40, rows: 14 });
        editor.update(crate::editor::AppEvent::TextPaste("foo".to_owned()));
        editor.update(crate::editor::Command::OpenSearch.into());
        for character in "foo".chars() {
            editor.update(crate::editor::AppEvent::TextInput(character));
        }

        // The pane has focus: the caret sits in its query box, right of centre.
        terminal.draw(|frame| draw(frame, &editor)).unwrap();
        let in_pane = ratatui::backend::Backend::get_cursor_position(terminal.backend_mut())
            .expect("no caret");
        let (pane_x, _, _, _) = editor.search_pane_rect();
        assert!(in_pane.x >= pane_x, "caret was not in the find pane");

        // Click the document; the caret has to move there, not vanish.
        editor.update(crate::editor::AppEvent::Mouse(crate::editor::MouseInput {
            event: crossterm::event::MouseEvent {
                kind: crossterm::event::MouseEventKind::Down(crossterm::event::MouseButton::Left),
                column: 2,
                row: 0,
                modifiers: crossterm::event::KeyModifiers::NONE,
            },
            clicks: 1,
        }));
        terminal.draw(|frame| draw(frame, &editor)).unwrap();
        let in_document = ratatui::backend::Backend::get_cursor_position(terminal.backend_mut())
            .expect("no caret");
        assert!(
            in_document.x < pane_x,
            "caret stayed out of the document: {in_document:?}"
        );
    }

    #[test]
    fn the_reload_button_is_drawn_where_the_click_handler_looks_for_it() {
        let backend = TestBackend::new(40, 14);
        let mut terminal = Terminal::new(backend).unwrap();
        let mut editor = Editor::default();
        editor.update(crate::editor::AppEvent::Resize { cols: 40, rows: 14 });
        editor.update(crate::editor::AppEvent::TextPaste("foo".to_owned()));
        editor.update(crate::editor::Command::OpenSearch.into());
        for character in "foo".chars() {
            editor.update(crate::editor::AppEvent::TextInput(character));
        }

        terminal.draw(|frame| draw(frame, &editor)).unwrap();
        let buffer = terminal.backend().buffer();

        let (pane_x, pane_y, pane_width, _) = editor.search_pane_rect();
        let layout = crate::editor::search_pane_layout(false, false);
        let (start, end) = crate::editor::search_reload_button_range(pane_x, pane_width);
        let drawn: String = (start..end)
            .map(|column| buffer[(column, pane_y + layout.results_top)].symbol())
            .collect();
        assert_eq!(drawn, crate::editor::SEARCH_RELOAD_BUTTON);
    }

    #[test]
    fn the_opened_result_row_carries_the_selection_background() {
        let backend = TestBackend::new(40, 12);
        let mut terminal = Terminal::new(backend).unwrap();
        let mut editor = Editor::default();
        editor.update(crate::editor::AppEvent::Resize { cols: 40, rows: 12 });
        editor.update(crate::editor::AppEvent::TextPaste("bar foo".to_owned()));
        editor.update(crate::editor::Command::OpenSearch.into());
        for character in "foo".chars() {
            editor.update(crate::editor::AppEvent::TextInput(character));
        }
        editor.open_search_hit(0);

        terminal.draw(|frame| draw(frame, &editor)).unwrap();
        let buffer = terminal.backend().buffer();

        let separator_glyph = crate::editor::SEARCH_COLUMN_SEPARATOR.trim();
        let row = (0..12)
            .find(|row| {
                (0..40)
                    .map(|column| buffer[(column, *row)].symbol())
                    .collect::<String>()
                    .contains(separator_glyph)
            })
            .expect("result row missing");
        let line: String = (0..40)
            .map(|column| buffer[(column, row)].symbol())
            .collect();
        let byte = line.find("bar").expect("line text missing");
        let text_column = line[..byte].chars().count() as u16;

        // The clicked row is filled to the pane edge, so it reads as focused.
        assert_eq!(buffer[(text_column, row)].bg, SELECTION_STRONG);
        let last = (0..40)
            .rev()
            .find(|column| buffer[(*column, row)].bg == SELECTION_STRONG)
            .expect("row highlight missing");
        assert!(last > text_column, "highlight stops at the text: {line:?}");
    }

    #[test]
    fn secondary_cursors_are_vertical_bars() {
        let backend = TestBackend::new(20, 5);
        let mut terminal = Terminal::new(backend).unwrap();
        let mut editor = Editor::default();
        editor.update(crate::editor::AppEvent::Resize { cols: 20, rows: 5 });
        editor.update(crate::editor::AppEvent::TextPaste("ab\ncd".to_owned()));
        editor.update(
            crate::editor::Command::Move {
                direction: crate::editor::Direction::Left,
                unit: crate::editor::Unit::Character,
                extend: false,
            }
            .into(),
        );
        editor.update(
            crate::editor::Command::AddCursor {
                direction: crate::editor::VerticalDirection::Up,
            }
            .into(),
        );

        terminal.draw(|frame| draw(frame, &editor)).unwrap();

        let buffer = terminal.backend().buffer();
        assert!(buffer[(6, 1)].symbol().contains('d'));
        assert!(buffer[(6, 1)].symbol().contains('\u{20d2}'));
        assert_eq!(buffer[(7, 1)].symbol(), " ");
    }

    #[test]
    fn completion_popup_never_covers_the_cursor_row() {
        let viewport = Rect::new(0, 0, 80, 20);
        let below = completion_popup_area(viewport, (20, 4), 5).unwrap();
        assert!(below.y > 4);

        let above = completion_popup_area(viewport, (20, 18), 12).unwrap();
        assert!(above.bottom() <= 18);
    }

    #[test]
    fn only_the_differing_run_of_a_changed_line_is_tinted() {
        let backend = TestBackend::new(80, 4);
        let mut terminal = Terminal::new(backend).unwrap();
        let mut editor = Editor::default();
        editor.update(crate::editor::AppEvent::Resize { cols: 80, rows: 4 });
        editor.open_paths([
            std::path::PathBuf::from("a.txt"),
            std::path::PathBuf::from("b.txt"),
        ]);
        editor.update(crate::editor::AppEvent::Io(
            crate::editor::IoEvent::FileLoaded {
                id: crate::document::DocumentId(1),
                result: Ok("let total = 1;".to_owned()),
            },
        ));
        editor.update(crate::editor::AppEvent::Io(
            crate::editor::IoEvent::FileLoaded {
                id: crate::document::DocumentId(2),
                result: Ok("let total = 2;".to_owned()),
            },
        ));
        editor.update(crate::editor::Command::OpenDiffPicker.into());
        editor.update(crate::editor::Command::PickerConfirm.into());

        terminal.draw(|frame| draw(frame, &editor)).unwrap();

        // Both panes draw "~   1 let total = N;". Only the digit that differs
        // may carry the strong tint; everything else keeps the row background.
        let buffer = terminal.backend().buffer();
        let tinted = |columns: std::ops::Range<u16>, background: Color| -> Vec<String> {
            columns
                .filter(|column| buffer[(*column, 0)].bg == background)
                .map(|column| buffer[(column, 0)].symbol().to_owned())
                .collect()
        };

        assert_eq!(tinted(0..39, WORD_REMOVED_BG), vec!["2"]);
        assert_eq!(tinted(41..68, WORD_ADDED_BG), vec!["1"]);
        // The unchanged remainder is still marked as a changed row.
        assert!(
            (0..39).any(|column| buffer[(column, 0)].symbol() == "l"
                && buffer[(column, 0)].bg == CHANGED_BG)
        );
    }

    #[test]
    fn split_layout_reserves_a_visible_divider_column() {
        let backend = TestBackend::new(21, 5);
        let mut terminal = Terminal::new(backend).unwrap();
        let mut editor = Editor::default();
        editor.update(crate::editor::AppEvent::Resize { cols: 21, rows: 5 });
        editor.update(crate::editor::AppEvent::TextInput('x'));
        editor.update(crate::editor::Command::ToggleSplit.into());

        terminal.draw(|frame| draw(frame, &editor)).unwrap();

        let buffer = terminal.backend().buffer();
        assert!((0..4).all(|row| buffer[(10, row)].symbol() == "│"));
    }

    #[test]
    fn split_hover_is_rendered_in_the_opposite_editor_pane() {
        let viewport = Rect::new(0, 0, 180, 20);

        let from_right = hover_popup_area(viewport, 5, true, crate::editor::Side::Right, Some(3));
        assert!(from_right.right() <= 90);
        assert!(from_right.x > 1);

        let from_left = hover_popup_area(viewport, 5, true, crate::editor::Side::Left, Some(3));
        assert!(from_left.x > 90);
    }

    #[test]
    fn hover_keeps_clear_of_the_caret_row() {
        let viewport = Rect::new(0, 0, 100, 20);
        let covers = |area: Rect, row: u16| row >= area.y && row < area.bottom();

        // Caret near the top: the popup drops below it, into the free space.
        let below = hover_popup_area(viewport, 6, false, crate::editor::Side::Left, Some(2));
        assert!(!covers(below, 2));
        assert!(below.y > 2);

        // Caret near the bottom: it goes above instead of running off the pane.
        let above = hover_popup_area(viewport, 6, false, crate::editor::Side::Left, Some(17));
        assert!(!covers(above, 17));
        assert!(above.bottom() <= 17);

        // A popup taller than the room left is trimmed, never wrapped onto the
        // caret.
        let tall = hover_popup_area(viewport, 40, false, crate::editor::Side::Left, Some(15));
        assert!(!covers(tall, 15));
        assert!(tall.bottom() <= viewport.bottom());
    }

    #[test]
    fn the_large_file_reader_stays_on_screen_beside_the_shell() {
        let path =
            std::env::temp_dir().join(format!("my_editor_render_large_{}.log", std::process::id()));
        std::fs::write(&path, b"aaa\nbbb\nccc\n").unwrap();
        let mut editor = Editor::default();
        editor.update(crate::editor::AppEvent::Resize { cols: 100, rows: 6 });
        editor.open_paths([path.clone()]);
        editor.update(crate::editor::AppEvent::Io(
            crate::editor::IoEvent::LargeFileLoaded {
                id: crate::document::DocumentId(1),
                result: crate::document::LargeFile::open(&path),
            },
        ));
        editor.update(crate::editor::Command::ToggleShell.into());
        let mut terminal = Terminal::new(TestBackend::new(100, 6)).unwrap();

        terminal.draw(|frame| draw(frame, &editor)).unwrap();

        // The shell half used to blank the reader: only an editable buffer was
        // drawn beside it, and a large file has none.
        let rendered: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(ratatui::buffer::Cell::symbol)
            .collect();
        assert!(rendered.contains("aaa"), "{rendered}");
        assert!(rendered.contains("ccc"), "{rendered}");
        // The status line names the file, says it is a reader, and gives the
        // size that sent it there.
        assert!(rendered.contains("<read only>"), "{rendered}");
        assert!(rendered.contains("12B"), "{rendered}");
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn the_line_being_edited_is_not_underlined() {
        let backend = TestBackend::new(40, 6);
        let mut terminal = Terminal::new(backend).unwrap();
        let mut editor = Editor::default();
        let path = std::path::PathBuf::from("/tmp/underline.rs");
        editor.open_paths([path.clone()]);
        editor.update(crate::editor::AppEvent::Io(
            crate::editor::IoEvent::FileLoaded {
                id: crate::document::DocumentId(1),
                result: Ok("open: \nsecond".to_owned()),
            },
        ));
        editor.update(crate::editor::AppEvent::Lsp(
            crate::lsp::LspEvent::Diagnostics {
                uri: format!("file://{}", path.display()),
                diagnostics: vec![crate::lsp::Diagnostic {
                    line: 0,
                    character: 0,
                    end_line: 0,
                    end_character: 6,
                    severity: crate::lsp::DiagnosticSeverity::Error,
                    message: "expected type".to_owned(),
                }],
            },
        ));

        let underlined = |terminal: &Terminal<TestBackend>, row: u16| {
            let buffer = terminal.backend().buffer();
            (0..40).any(|column| {
                buffer[(column, row)]
                    .modifier
                    .contains(ratatui::style::Modifier::UNDERLINED)
            })
        };

        // The caret sits on line 0, where the error is: no underline while the
        // line is being typed.
        terminal.draw(|frame| draw(frame, &editor)).unwrap();
        assert!(!underlined(&terminal, 0));

        // Moving off the line brings it back.
        editor.update(
            crate::editor::Command::Move {
                direction: crate::editor::Direction::Down,
                unit: crate::editor::Unit::Line,
                extend: false,
            }
            .into(),
        );
        terminal.draw(|frame| draw(frame, &editor)).unwrap();
        assert!(underlined(&terminal, 0));
    }

    #[test]
    fn hints_are_not_underlined_but_problems_inside_them_are() {
        let backend = TestBackend::new(40, 6);
        let mut terminal = Terminal::new(backend).unwrap();
        let mut editor = Editor::default();
        let path = std::path::PathBuf::from("/tmp/hint.rs");
        editor.open_paths([path.clone()]);
        editor.update(crate::editor::AppEvent::Io(
            crate::editor::IoEvent::FileLoaded {
                id: crate::document::DocumentId(1),
                result: Ok("first\nsecond\nthird".to_owned()),
            },
        ));
        let diagnostic = |line, end_line, end_character, severity| crate::lsp::Diagnostic {
            line,
            character: 0,
            end_line,
            end_character,
            severity,
            message: String::new(),
        };
        editor.update(crate::editor::AppEvent::Lsp(
            crate::lsp::LspEvent::Diagnostics {
                uri: format!("file://{}", path.display()),
                // rust-analyzer's "not included in the module tree" is a hint
                // over the whole file.
                diagnostics: vec![
                    diagnostic(0, 2, 5, crate::lsp::DiagnosticSeverity::Hint),
                    diagnostic(1, 1, 6, crate::lsp::DiagnosticSeverity::Warning),
                ],
            },
        ));
        // Off both diagnostics' first lines, so neither is held back as the line
        // being typed on.
        for _ in 0..2 {
            editor.update(
                crate::editor::Command::Move {
                    direction: crate::editor::Direction::Down,
                    unit: crate::editor::Unit::Line,
                    extend: false,
                }
                .into(),
            );
        }
        terminal.draw(|frame| draw(frame, &editor)).unwrap();

        let buffer = terminal.backend().buffer();
        let underlined = |row: u16| {
            (0..40).find(|column| {
                buffer[(*column, row)]
                    .modifier
                    .contains(ratatui::style::Modifier::UNDERLINED)
            })
        };
        assert_eq!(underlined(0), None);
        let column = underlined(1).expect("the warning is underlined");
        assert_eq!(
            buffer[(column, 1)].underline_color,
            diagnostic_color(crate::lsp::DiagnosticSeverity::Warning)
        );
    }

    #[test]
    fn look_alikes_are_flagged_in_code_but_not_in_comments() {
        let backend = TestBackend::new(30, 4);
        let mut terminal = Terminal::new(backend).unwrap();
        let mut editor = Editor::default();
        editor.open_paths([std::path::PathBuf::from("/tmp/prose.rs")]);
        editor.update(crate::editor::AppEvent::Io(
            crate::editor::IoEvent::FileLoaded {
                id: crate::document::DocumentId(1),
                result: Ok("// トークン\nlet a = 1ー2;".to_owned()),
            },
        ));
        terminal.draw(|frame| draw(frame, &editor)).unwrap();

        let buffer = terminal.backend().buffer();
        let dash = |row: u16| {
            (0..30)
                .find(|column| buffer[(*column, row)].symbol() == "ー")
                .map(|column| buffer[(column, row)].bg)
        };
        assert_ne!(dash(0), Some(CONFUSABLE_BG));
        assert_eq!(dash(1), Some(CONFUSABLE_BG));
    }

    #[test]
    fn diagnostics_render_as_colored_non_editable_virtual_text() {
        let backend = TestBackend::new(40, 5);
        let mut terminal = Terminal::new(backend).unwrap();
        let mut editor = Editor::default();
        let path = std::path::PathBuf::from("/tmp/virtual.rs");
        editor.open_paths([path.clone()]);
        editor.update(crate::editor::AppEvent::Io(
            crate::editor::IoEvent::FileLoaded {
                id: crate::document::DocumentId(1),
                result: Ok("let x".to_owned()),
            },
        ));
        editor.update(crate::editor::AppEvent::Lsp(
            crate::lsp::LspEvent::Diagnostics {
                uri: format!("file://{}", path.display()),
                diagnostics: vec![crate::lsp::Diagnostic {
                    line: 0,
                    character: 0,
                    end_line: 0,
                    end_character: 3,
                    severity: crate::lsp::DiagnosticSeverity::Error,
                    message: "bad value".to_owned(),
                }],
            },
        ));
        editor.update(crate::editor::AppEvent::Resize { cols: 40, rows: 5 });

        terminal.draw(|frame| draw(frame, &editor)).unwrap();

        let cell = &terminal.backend().buffer()[(16, 0)];
        assert_eq!(cell.symbol(), "b");
        assert_eq!(cell.fg, Color::Rgb(0xe2, 0x78, 0x78));
        assert!(cell.modifier.contains(Modifier::ITALIC));
        // The underline over the code itself is covered by
        // `the_line_being_edited_is_not_underlined`, which needs a caret parked
        // off the diagnosed line — impossible in this one-line buffer.

        editor.update(crate::editor::AppEvent::Mouse(crate::editor::MouseInput {
            event: crossterm::event::MouseEvent {
                kind: crossterm::event::MouseEventKind::Down(crossterm::event::MouseButton::Left),
                column: 20,
                row: 0,
                modifiers: crossterm::event::KeyModifiers::NONE,
            },
            clicks: 1,
        }));
        assert_eq!(
            editor
                .active_buffer()
                .unwrap()
                .view
                .selections
                .primary()
                .head,
            crate::position::CharIdx(5)
        );
    }

    #[test]
    fn hover_markdown_uses_syntax_colors() {
        let lines = highlighted_hover_lines("# Heading\n\n```rust\nfn main() {}\n```");

        assert!(
            lines
                .iter()
                .flat_map(|line| &line.spans)
                .any(|span| { span.style.fg.is_some_and(|color| color != FG) })
        );
        assert_eq!(lines[3].spans[0].content.as_ref(), "fn");
        // `fn` is a keyword, coloured to match the editor's semantic keyword hue.
        assert_eq!(lines[3].spans[0].style.fg, Some(CODE_KEYWORD));
    }

    #[test]
    fn hover_plain_rust_signatures_and_examples_use_syntax_colors() {
        let lines = highlighted_hover_lines(
            "std::env\n\npub fn current_dir() -> std::io::Result<PathBuf>\n\nReturns a path.\n\nfn main() {\n    let path = std::env::current_dir();\n}",
        );

        assert!(lines[2].spans.iter().any(|span| span.style.fg != Some(FG)));
        assert!(lines[6].spans.iter().any(|span| span.style.fg != Some(FG)));
        assert!(lines[7].spans.iter().any(|span| span.style.fg != Some(FG)));
    }

    #[test]
    fn overlays_do_not_cover_the_status_bar() {
        let backend = TestBackend::new(40, 8);
        let mut terminal = Terminal::new(backend).unwrap();
        let mut editor = Editor::default();
        editor.update(crate::editor::Command::OpenCommandPalette.into());

        terminal.draw(|frame| draw(frame, &editor)).unwrap();

        let buffer = terminal.backend().buffer();
        assert!((0..40).all(|column| {
            !matches!(
                buffer[(column, 7)].symbol(),
                "┌" | "┐" | "└" | "┘" | "│" | "─"
            )
        }));
    }
}
