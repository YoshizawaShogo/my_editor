//! Markdown beyond its blocks: the inline grammar (emphasis, code spans,
//! links) over each block's text, and each fenced code block coloured as the
//! language its fence names.
//!
//! The block grammar alone colours headings, fences and list markers, and
//! leaves the text inside a paragraph, and inside a code block, as plain text.
//! tree-sitter-md splits Markdown into two grammars for that reason, and its
//! block tree marks where the inline one applies.

use std::cell::RefCell;
use std::collections::HashMap;

use tree_sitter::{Node, Parser, Range, Tree};

use super::HighlightSpan;

/// The block tree's spans with the inline and code-block ones laid over them.
/// Sorted so that, among spans covering a byte, the innermost is the last: a
/// code block's own colour stays under the colours of the code in it.
pub fn spans(block_spans: Vec<HighlightSpan>, tree: &Tree, source: &str) -> Vec<HighlightSpan> {
    let mut inlines = Vec::new();
    let mut code_blocks = Vec::new();
    collect(tree.root_node(), &mut inlines, &mut code_blocks);

    let mut spans: Vec<_> = block_spans
        .into_iter()
        // The block query blanks a fence's contents (`@none`) so they do not
        // take the block's literal colour; that is decided per block below.
        .filter(|span| span.kind != "none")
        .collect();
    spans.extend(inline_spans(&inlines, source));
    for (language, content) in code_blocks {
        let code = &source[content.start_byte()..content.end_byte()];
        let Some(language) = language
            .and_then(|node| node.utf8_text(source.as_bytes()).ok())
            .and_then(editor_language)
        else {
            // No language, or none the editor colours: the block stays in the
            // literal colour it has as a whole, as a code span does.
            continue;
        };
        // Code left uncoloured by its own grammar reads as code, not literal.
        spans.push(HighlightSpan {
            start_byte: content.start_byte(),
            end_byte: content.end_byte(),
            kind: "none".to_owned(),
        });
        spans.extend(
            super::highlight(language, code)
                .into_iter()
                .map(|span| HighlightSpan {
                    start_byte: span.start_byte + content.start_byte(),
                    end_byte: span.end_byte + content.start_byte(),
                    kind: span.kind,
                }),
        );
    }
    spans.sort_by_key(|span| (span.start_byte, std::cmp::Reverse(span.end_byte)));
    spans
}

/// The `inline` nodes (paragraph, heading and table-cell text) and the fenced
/// code blocks, each with its language node and its contents.
fn collect<'tree>(
    node: Node<'tree>,
    inlines: &mut Vec<Node<'tree>>,
    code_blocks: &mut Vec<(Option<Node<'tree>>, Node<'tree>)>,
) {
    match node.kind() {
        "inline" | "pipe_table_cell" => inlines.push(node),
        "fenced_code_block" => {
            let mut cursor = node.walk();
            let children: Vec<_> = node.children(&mut cursor).collect();
            let language = children
                .iter()
                .find(|child| child.kind() == "info_string")
                .and_then(|info| {
                    let mut cursor = info.walk();
                    info.children(&mut cursor)
                        .find(|child| child.kind() == "language")
                });
            if let Some(content) = children
                .into_iter()
                .find(|child| child.kind() == "code_fence_content")
            {
                code_blocks.push((language, content));
            }
        }
        _ => {
            let mut cursor = node.walk();
            for child in node.children(&mut cursor) {
                collect(child, inlines, code_blocks);
            }
        }
    }
}

/// A paragraph's inline spans, relative to its start, by what determines
/// them: its text and the stretches of it that belong to the block (a `> `
/// continuing a quote onto the next line).
type InlineKey = (String, Vec<std::ops::Range<usize>>);

thread_local! {
    /// Each keystroke re-colours the whole document, but leaves all but one
    /// paragraph as it was: those are taken from here instead of parsed again.
    static INLINE_CACHE: RefCell<HashMap<InlineKey, Vec<HighlightSpan>>> =
        RefCell::new(HashMap::new());
}

/// The inline grammar over each `inline` node on its own, without the block
/// markers inside it, as tree-sitter-md's own `MarkdownParser` does.
fn inline_spans(inlines: &[Node], source: &str) -> Vec<HighlightSpan> {
    let language = tree_sitter_md_025::INLINE_LANGUAGE.into();
    let mut parser = Parser::new();
    if parser.set_language(&language).is_err() {
        return Vec::new();
    }
    let mut spans = Vec::new();
    INLINE_CACHE.with_borrow_mut(|cache| {
        // A bound, not an eviction policy: a session's documents fit well
        // within it, and starting over costs one full parse.
        if cache.len() > 20_000 {
            cache.clear();
        }
        for node in inlines {
            let base = node.start_byte();
            let mut cursor = node.walk();
            let markers: Vec<Range> = node
                .named_children(&mut cursor)
                .map(|child| child.range())
                .collect();
            let key = (
                source[base..node.end_byte()].to_owned(),
                markers
                    .iter()
                    .map(|marker| marker.start_byte - base..marker.end_byte - base)
                    .collect(),
            );
            let relative = cache.entry(key).or_insert_with(|| {
                parse_inline(&mut parser, &language, node.range(), &markers, source)
                    .into_iter()
                    .map(|span| HighlightSpan {
                        start_byte: span.start_byte - base,
                        end_byte: span.end_byte - base,
                        kind: span.kind,
                    })
                    .collect()
            });
            spans.extend(relative.iter().map(|span| HighlightSpan {
                start_byte: span.start_byte + base,
                end_byte: span.end_byte + base,
                kind: span.kind.clone(),
            }));
        }
    });
    spans
}

/// One `inline` node's spans: the node's range with its block markers cut out.
fn parse_inline(
    parser: &mut Parser,
    language: &tree_sitter::Language,
    whole: Range,
    markers: &[Range],
    source: &str,
) -> Vec<HighlightSpan> {
    let mut ranges = Vec::new();
    let mut start = (whole.start_byte, whole.start_point);
    for marker in markers {
        if marker.start_byte > start.0 {
            ranges.push(Range {
                start_byte: start.0,
                start_point: start.1,
                end_byte: marker.start_byte,
                end_point: marker.start_point,
            });
        }
        start = (marker.end_byte, marker.end_point);
    }
    if whole.end_byte > start.0 {
        ranges.push(Range {
            start_byte: start.0,
            start_point: start.1,
            end_byte: whole.end_byte,
            end_point: whole.end_point,
        });
    }
    if ranges.is_empty() || parser.set_included_ranges(&ranges).is_err() {
        return Vec::new();
    }
    let Some(tree) = parser.parse(source, None) else {
        return Vec::new();
    };
    super::query_spans(
        "markdown_inline",
        language,
        tree_sitter_md_025::HIGHLIGHT_QUERY_INLINE,
        &tree,
        source,
    )
}

/// The editor's language for a fence's info string, `rust` or `sh` or `py`.
fn editor_language(name: &str) -> Option<&'static str> {
    Some(match name.to_ascii_lowercase().as_str() {
        "rust" | "rs" => "rust",
        "python" | "py" | "python3" => "python",
        "bash" | "sh" | "shell" | "zsh" | "ksh" => "bash",
        "csh" | "tcsh" => "csh",
        "tcl" => "tcl",
        "json" | "jsonc" => "json",
        "toml" => "toml",
        "make" | "makefile" | "mk" => "make",
        _ => return None,
    })
}
