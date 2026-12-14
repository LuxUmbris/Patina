use crate::consts::BLUE;
use crate::consts::BOLD;
use crate::consts::RED;
use crate::consts::RESET;

use super::tokenizer::Token;
use std::error::Error;
use std::{fmt, ops::Range};
use unicode_width::UnicodeWidthStr;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ErrorPos {
    pub line: u64,
    pub col: u64,
    pub length: u64,
}

impl ErrorPos {
    pub fn from_tok(source: &str, tok: &Token) -> Self {
        let preview = SourceLines::new(source).preview(tok.pos as usize..tok.pos as usize);
        Self {
            line: preview.line as u64,
            col: preview.column as u64,
            length: tok.length,
        }
    }
}

pub(crate) struct Diagnostic {
    span: Range<usize>,
    message: String,
}

pub(crate) struct LocatedDiagnostic {
    pub file: usize,
    pub diagnostic: Diagnostic,
}

impl Diagnostic {
    pub(crate) fn in_file(self, file: usize) -> LocatedDiagnostic {
        LocatedDiagnostic {
            file,
            diagnostic: self,
        }
    }

    pub(crate) fn new(span: Range<usize>, message: impl Into<String>) -> Self {
        Self {
            span,
            message: message.into(),
        }
    }

    pub(crate) fn display(self, source: &str, file: &str) -> impl fmt::Display {
        struct Rendered<'a> {
            preview: SourcePreview,
            file: &'a str,
            message: String,
        }

        impl fmt::Display for Rendered<'_> {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                self.preview.render(f, self.file, &self.message)
            }
        }

        Rendered {
            preview: SourceLines::new(source).preview(self.span),
            file,
            message: self.message,
        }
    }
}

/// Index the original source once per failing file, regardless of error count.
pub(crate) struct SourceLines<'a> {
    source: &'a str,
    starts: Vec<usize>,
}

impl<'a> SourceLines<'a> {
    pub(crate) fn new(source: &'a str) -> Self {
        let starts = std::iter::once(0)
            .chain(source.match_indices('\n').map(|(offset, _)| offset + 1))
            .collect();
        Self { source, starts }
    }

    pub(crate) fn preview(&self, span: Range<usize>) -> SourcePreview {
        let source = self.source;
        let start = source.floor_char_boundary(span.start.min(source.len()));
        let line = self.starts.partition_point(|&offset| offset <= start);
        let mut line_start = self.starts[line - 1];
        if line == 1 && source.starts_with('\u{feff}') {
            line_start += '\u{feff}'.len_utf8();
        }
        let line_end = self.starts.get(line).map_or(source.len(), |&next| {
            let lf = next - 1;
            lf - usize::from(source[..lf].ends_with('\r'))
        });
        // A multiline span is marked only on its opening line.
        let start = start.clamp(line_start, line_end);
        let end = source.ceil_char_boundary(span.end.clamp(start, line_end));
        let prefix = &source[line_start..start];
        let mut text = String::new();
        push_preview_text(&mut text, prefix);
        let caret_start = text.width();
        push_preview_text(&mut text, &source[start..end]);
        let caret_width = text.width().saturating_sub(caret_start).max(1);
        push_preview_text(&mut text, &source[end..line_end]);
        SourcePreview {
            line,
            column: prefix.chars().count() + 1,
            caret_start,
            caret_width,
            text,
        }
    }
}

fn push_preview_text(output: &mut String, text: &str) {
    for ch in text.chars() {
        match ch {
            '\t' => output.push_str("    "),
            ch if ch.is_control() => output.push('\u{fffd}'),
            ch => output.push(ch),
        }
    }
}

/// Own only the excerpt so buffered diagnostics can outlive the source.
#[derive(Clone, Debug)]
pub(crate) struct SourcePreview {
    pub(crate) line: usize,
    pub(crate) column: usize,
    caret_start: usize,
    caret_width: usize,
    text: String,
}

impl SourcePreview {
    pub(crate) fn render(
        &self,
        f: &mut fmt::Formatter<'_>,
        file: &str,
        message: &str,
    ) -> fmt::Result {
        self.render_level(f, file, message, "error", "")
    }

    pub(crate) fn render_level(
        &self,
        f: &mut fmt::Formatter<'_>,
        file: &str,
        message: &str,
        level: &str,
        code: &str,
    ) -> fmt::Result {
        let Self {
            line,
            column,
            caret_start,
            caret_width,
            text,
        } = self;
        let gutter = line.ilog10() as usize + 1;
        writeln!(f, "{RED}{BOLD}{level}{code}{RESET}: {message}")?;
        writeln!(
            f,
            "{:gutter$}{BLUE}{BOLD}--> {RESET}{file}:{line}:{column}",
            ""
        )?;
        writeln!(f, "{:gutter$}{BLUE}{BOLD} |{RESET}", "")?;
        writeln!(f, "{BLUE}{BOLD}{line:>gutter$} |{RESET} {text}")?;
        write!(
            f,
            "{:gutter$}{BLUE}{BOLD} |{RED} {:caret_start$}{:^<caret_width$}{RESET}",
            "", "", ""
        )
    }
}

#[derive(Debug, Default)]
pub struct ErrorBuffer(Vec<Box<dyn Error>>);

impl ErrorBuffer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, error: impl Error + 'static) {
        self.0.push(Box::new(error));
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = &(dyn Error + 'static)> {
        self.0.iter().map(Box::as_ref)
    }

    pub fn flush(&mut self) {
        for err in self.0.drain(..) {
            println!("{}", err);
        }
    }
}
