//! Comments in a file of no known language: a `.txt`, a list, notes.
//!
//! Such files still often carry comments, and with no grammar to say so they
//! read as text like any other. A line whose first non-blank characters are `#`
//! or `//` is taken as one, which is how nano's default syntax and Vim's guess
//! for an unrecognised file read `#`, with `//` added for notes written in a C
//! habit. Only whole lines: a `#` further in is as likely to be `issue #12`.

use super::HighlightSpan;

/// The name a file of no known language is highlighted under.
pub const NAME: &str = "text";

pub fn highlight(source: &str) -> Vec<HighlightSpan> {
    let mut spans = Vec::new();
    let mut line_start = 0;
    for line in source.split_inclusive('\n') {
        let content = line.trim_end_matches(['\n', '\r']);
        let body = content.trim_start_matches([' ', '\t']);
        if body.starts_with('#') || body.starts_with("//") {
            spans.push(HighlightSpan {
                start_byte: line_start + content.len() - body.len(),
                end_byte: line_start + content.len(),
                kind: "comment".to_owned(),
            });
        }
        line_start += line.len();
    }
    spans
}
