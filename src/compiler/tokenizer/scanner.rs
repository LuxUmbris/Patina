use super::RustEdition;
use std::str::Chars;
use unicode_ident::{is_xid_continue, is_xid_start};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Base {
    Binary = 2,
    Octal = 8,
    Decimal = 10,
    Hexadecimal = 16,
}

#[derive(Clone, Copy)]
pub(super) enum Quote {
    Char,
    Byte,
    Text,
    Bytes,
    C,
}

pub(super) enum Literal<'a> {
    Integer {
        base: Base,
        digits: bool,
    },
    Float {
        base: Base,
        exponent_valid: bool,
    },
    Quoted {
        quote: Quote,
        body: Option<&'a str>,
        raw: bool,
    },
}

pub(super) enum Kind<'a> {
    Whitespace,
    LineComment(Option<bool>),
    BlockComment { doc: Option<bool>, closed: bool },
    Ident,
    RawIdent,
    Lifetime,
    RawLifetime,
    InvalidLifetime,
    Literal { kind: Literal<'a>, suffix_at: usize },
    ReservedPrefix,
    GuardedString,
    Punctuation,
    Unknown,
}

pub(super) fn source_start(source: &str) -> usize {
    let body = source.strip_prefix('\u{feff}').unwrap_or(source);
    let bom = source.len() - body.len();
    let Some(tail) = body.strip_prefix("#!") else {
        return bom;
    };
    // `#!` followed by `[` through non-doc trivia is an inner attribute.
    let mut look = Scan::new(tail);
    loop {
        look.take_while(whitespace);
        let ordinary_comment = if look.rest().starts_with("//") {
            matches!(look.line_comment(), Kind::LineComment(None))
        } else if look.rest().starts_with("/*") {
            matches!(look.block_comment(), Kind::BlockComment { doc: None, .. })
        } else {
            break;
        };
        if !ordinary_comment {
            return bom + 2 + tail.lines().next().unwrap_or_default().len();
        }
    }
    if look.rest().starts_with('[') {
        bom
    } else {
        bom + 2 + tail.lines().next().unwrap_or_default().len()
    }
}

pub(super) fn next(source: &str, edition: RustEdition) -> (Kind<'_>, &str) {
    let mut scan = Scan::new(source);
    let kind = scan.token(edition);
    (kind, &source[..scan.offset()])
}

fn ident_start(c: char) -> bool {
    c == '_' || is_xid_start(c)
}

fn whitespace(c: char) -> bool {
    // Unicode Pattern_White_Space, not the larger White_Space property.
    matches!(
        c,
        '\t'..='\r' | ' ' | '\u{85}' | '\u{200e}' | '\u{200f}' | '\u{2028}' | '\u{2029}'
    )
}

struct Scan<'a> {
    source: &'a str,
    chars: Chars<'a>,
}

impl<'a> Scan<'a> {
    fn new(source: &'a str) -> Self {
        Self {
            source,
            chars: source.chars(),
        }
    }

    fn rest(&self) -> &'a str {
        self.chars.as_str()
    }

    fn offset(&self) -> usize {
        self.source.len() - self.rest().len()
    }

    fn skip(&mut self, n: usize) {
        self.chars = self.rest()[n..].chars();
    }

    fn take_while(&mut self, test: impl Fn(char) -> bool) {
        while self.chars.clone().next().is_some_and(&test) {
            self.chars.next();
        }
    }

    fn eat(&mut self, c: char) -> bool {
        if self.rest().starts_with(c) {
            self.skip(c.len_utf8());
            true
        } else {
            false
        }
    }

    fn token(&mut self, edition: RustEdition) -> Kind<'a> {
        let source = self.rest();
        if source.starts_with("//") {
            return self.line_comment();
        }
        if source.starts_with("/*") {
            return self.block_comment();
        }
        let Some(first) = self.chars.next() else {
            return Kind::Whitespace;
        };
        let modern_prefixes = edition >= RustEdition::E2021;
        let second = self.chars.clone().next();
        match (first, second) {
            (c, _) if whitespace(c) => {
                self.take_while(whitespace);
                Kind::Whitespace
            }
            ('r' | 'k', Some('#')) if source[2..].starts_with(ident_start) => {
                if first == 'k' && !modern_prefixes {
                    return Kind::Ident;
                }
                self.skip(1);
                self.take_while(is_xid_continue);
                if first == 'r' {
                    Kind::RawIdent
                } else {
                    Kind::Unknown
                }
            }
            ('r', Some('"' | '#')) => self.raw(Quote::Text),
            ('b', Some('\'')) => self.quoted(Quote::Byte, '\''),
            ('b', Some('"')) => self.quoted(Quote::Bytes, '"'),
            ('b' | 'c', Some('r')) if source[2..].starts_with(['"', '#']) => {
                self.skip(1);
                if first == 'b' {
                    self.raw(Quote::Bytes)
                } else if modern_prefixes {
                    self.raw(Quote::C)
                } else {
                    Kind::Ident
                }
            }
            ('c', Some('"')) if modern_prefixes => self.quoted(Quote::C, '"'),
            ('"', _) => {
                self.chars = source.chars();
                self.quoted(Quote::Text, '"')
            }
            ('\'', _) => self.apostrophe(modern_prefixes),
            ('0'..='9', _) => self.number(first),
            ('#', Some('#' | '"')) if edition >= RustEdition::E2024 => self.guarded(),
            (c, _) if ident_start(c) => {
                self.take_while(is_xid_continue);
                if modern_prefixes && self.rest().starts_with(['#', '\'', '"']) {
                    Kind::ReservedPrefix
                } else {
                    Kind::Ident
                }
            }
            (
                ';' | ',' | '.' | '(' | ')' | '{' | '}' | '[' | ']' | '@' | '#' | '~' | '?' | ':'
                | '$' | '=' | '!' | '<' | '>' | '-' | '&' | '|' | '+' | '*' | '^' | '%' | '/',
                _,
            ) => {
                // Match longest first; the token table assigns their semantic kinds.
                const COMPOUNDS: &[&str] = &[
                    "<<=", ">>=", "..=", "...", "<<", ">>", "..", "::", "->", "=>", "==", "!=",
                    "<=", ">=", "&&", "||", "+=", "-=", "*=", "/=", "%=", "&=", "|=", "^=", "~=",
                ];
                if let Some(op) = COMPOUNDS.iter().find(|op| source.starts_with(**op)) {
                    self.skip(op.len() - 1);
                }
                Kind::Punctuation
            }
            _ => Kind::Unknown,
        }
    }

    fn line_comment(&mut self) -> Kind<'a> {
        let source = self.rest();
        let doc = if source.starts_with("//!") {
            Some(true)
        } else if source.starts_with("///") && !source.starts_with("////") {
            Some(false)
        } else {
            None
        };
        self.skip(source.find('\n').unwrap_or(source.len()));
        Kind::LineComment(doc)
    }

    fn block_comment(&mut self) -> Kind<'a> {
        let source = self.rest();
        let doc = if source.starts_with("/*!") {
            Some(true)
        } else if source.starts_with("/**")
            && !source.starts_with("/***")
            && !source.starts_with("/**/")
        {
            Some(false)
        } else {
            None
        };
        self.skip(2);
        let mut depth = 1usize;
        while let Some(c) = self.chars.next() {
            if c == '/' && self.eat('*') {
                depth += 1;
            } else if c == '*' && self.eat('/') {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            }
        }
        Kind::BlockComment {
            doc,
            closed: depth == 0,
        }
    }

    fn number(&mut self, first: char) -> Kind<'a> {
        let base = if first == '0' {
            if self.eat('b') {
                Base::Binary
            } else if self.eat('o') {
                Base::Octal
            } else if self.eat('x') {
                Base::Hexadecimal
            } else {
                Base::Decimal
            }
        } else {
            Base::Decimal
        };
        // Binary and octal scan decimal digits too, so the decoder diagnoses the
        // whole malformed literal rather than accepting a shorter prefix.
        let extra_digits = self.digits(base == Base::Hexadecimal);
        let digits = base == Base::Decimal || extra_digits;
        let mut kind = Literal::Integer { base, digits };
        if digits {
            let mut fraction = false;
            let mut exponent_allowed = true;
            if let Some(after_dot) = self.rest().strip_prefix('.')
                && !after_dot.starts_with('.')
                && !after_dot.starts_with(ident_start)
            {
                self.skip(1);
                fraction = true;
                exponent_allowed = self.digits(false);
            }
            if exponent_allowed && (self.eat('e') || self.eat('E')) {
                if !self.eat('+') {
                    self.eat('-');
                }
                kind = Literal::Float {
                    base,
                    exponent_valid: self.digits(false),
                };
            } else if fraction {
                kind = Literal::Float {
                    base,
                    exponent_valid: true,
                };
            }
        }
        self.literal(kind, true)
    }

    fn digits(&mut self, hex: bool) -> bool {
        let mut found = false;
        while let Some(b) = self.rest().bytes().next() {
            if b.is_ascii_digit() || hex && b.is_ascii_hexdigit() {
                found = true;
            } else if b != b'_' {
                break;
            }
            self.skip(1);
        }
        found
    }

    fn apostrophe(&mut self, modern: bool) -> Kind<'a> {
        let rest = self.rest();
        let mut look = rest.chars();
        let first = look.next();
        if look.next() == Some('\'') || !first.is_some_and(|c| ident_start(c) || c.is_ascii_digit())
        {
            self.chars = self.source.chars();
            return self.quoted(Quote::Char, '\'');
        }
        if rest
            .strip_prefix("r#")
            .is_some_and(|r| r.starts_with(ident_start))
        {
            self.skip(if modern { 2 } else { 1 });
            if !modern {
                return Kind::Lifetime;
            }
            self.take_while(is_xid_continue);
            return Kind::RawLifetime;
        }
        let body_start = self.offset();
        self.take_while(is_xid_continue);
        let body = &self.source[body_start..self.offset()];
        if self.eat('\'') {
            // An identifier plus a closing quote is a malformed multi-character
            // literal; don't attach the following identifier as its suffix.
            self.literal(
                Literal::Quoted {
                    quote: Quote::Char,
                    body: Some(body),
                    raw: false,
                },
                false,
            )
        } else if first.is_some_and(|c| c.is_ascii_digit()) {
            Kind::InvalidLifetime
        } else if modern && self.rest().starts_with('#') {
            Kind::ReservedPrefix
        } else {
            Kind::Lifetime
        }
    }

    fn quoted(&mut self, quote: Quote, delimiter: char) -> Kind<'a> {
        self.skip(1); // Opening quote.
        let start = self.offset();
        let body = self
            .quoted_end(delimiter)
            .map(|end| &self.source[start..end]);
        self.literal(
            Literal::Quoted {
                quote,
                body,
                raw: false,
            },
            body.is_some(),
        )
    }

    fn quoted_end(&mut self, delimiter: char) -> Option<usize> {
        let single = delimiter == '\'';
        if single {
            let mut look = self.chars.clone();
            if let Some(c) = look.next()
                && c != '\\'
                && look.next() == Some(delimiter)
            {
                let end = self.offset() + c.len_utf8();
                self.skip(c.len_utf8() + 1);
                return Some(end);
            }
        }
        loop {
            let c = self.chars.clone().next()?;
            let offset = self.offset();
            if c == delimiter {
                self.skip(1);
                return Some(offset);
            }
            if single && (c == '/' || c == '\n' && !self.rest()[1..].starts_with(delimiter)) {
                return None;
            }
            self.chars.next();
            if c == '\\' && (single || self.rest().starts_with(['\\', '"'])) {
                self.chars.next();
            }
        }
    }

    fn raw(&mut self, quote: Quote) -> Kind<'a> {
        let hashes_start = self.offset();
        self.take_while(|c| c == '#');
        let hashes = self.offset() - hashes_start;
        let mut body = None;
        if self.chars.next() == Some('"') {
            let start = self.offset();
            loop {
                let Some(n) = self.rest().find('"') else {
                    self.skip(self.rest().len());
                    break;
                };
                let end = self.offset() + n;
                self.skip(n + 1);
                if self.closing_hashes(hashes) == hashes {
                    if hashes <= 255 {
                        body = Some(&self.source[start..end]);
                    }
                    break;
                }
            }
        }
        self.literal(
            Literal::Quoted {
                quote,
                body,
                raw: true,
            },
            body.is_some(),
        )
    }

    fn closing_hashes(&mut self, limit: usize) -> usize {
        let n = self
            .rest()
            .bytes()
            .take(limit)
            .take_while(|&b| b == b'#')
            .count();
        self.skip(n);
        n
    }

    fn guarded(&mut self) -> Kind<'a> {
        let hashes = 1 + self.closing_hashes(usize::MAX);
        if self.eat('"') && self.quoted_end('"').is_some() {
            self.closing_hashes(hashes);
            self.suffix();
        }
        Kind::GuardedString
    }

    fn suffix(&mut self) {
        if self.rest().starts_with(ident_start) {
            self.take_while(is_xid_continue);
        }
    }

    fn literal(&mut self, kind: Literal<'a>, allow_suffix: bool) -> Kind<'a> {
        let suffix_at = self.offset();
        if allow_suffix {
            self.suffix();
        }
        Kind::Literal { kind, suffix_at }
    }
}
