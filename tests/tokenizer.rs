use patinac::compiler::error::ErrorBuffer;
use patinac::compiler::tokenizer::{Keyword, Operator, RustEdition, Token, TokenType, Tokenizer};

fn lex(source: &str) -> (Vec<Token>, ErrorBuffer) {
    let mut errors = ErrorBuffer::new();
    let tokens = Tokenizer::new(source, "fixture.rs", &mut errors).tokenize();
    (tokens, errors)
}

fn spellings<'a>(source: &'a str, tokens: &[Token]) -> Vec<&'a str> {
    tokens
        .iter()
        .map(|token| &source[token.pos as usize..(token.pos + token.length) as usize])
        .collect()
}

#[test]
fn rust_identifiers_preserve_source_spans() {
    let source = "café r#type _値 cafe\u{301}";
    let (tokens, errors) = lex(source);
    assert!(errors.is_empty());
    assert_eq!(
        spellings(source, &tokens),
        ["café", "r#type", "_値", "cafe\u{301}"]
    );
    assert_eq!(tokens[0].tok_type, TokenType::Identifier("café".into()));
    assert_eq!(tokens[1].tok_type, TokenType::RawIdentifier("type".into()));
    assert_eq!(tokens[2].tok_type, TokenType::Identifier("_値".into()));
    assert_eq!(tokens[3].tok_type, tokens[0].tok_type);
}

#[test]
fn rust_numbers_keep_suffixes_and_do_not_eat_ranges_or_fields() {
    let source = "0xff_u8 0o17 0b10_01 1_000 42f32 1. 1.2e-3f64 -3i16 0..=2 3.abs()";
    let (tokens, errors) = lex(source);
    assert!(errors.is_empty());
    assert_eq!(
        spellings(source, &tokens),
        [
            "0xff_u8",
            "0o17",
            "0b10_01",
            "1_000",
            "42f32",
            "1.",
            "1.2e-3f64",
            "-",
            "3i16",
            "0",
            "..=",
            "2",
            "3",
            ".",
            "abs",
            "(",
            ")",
        ]
    );
    assert_eq!(tokens[0].tok_type, TokenType::UintLiteral(255));
    assert_eq!(tokens[1].tok_type, TokenType::UintLiteral(15));
    assert_eq!(tokens[2].tok_type, TokenType::UintLiteral(9));
    assert_eq!(tokens[3].tok_type, TokenType::UintLiteral(1_000));
    assert_eq!(tokens[4].tok_type, TokenType::FloatLiteral(42.0));
    assert_eq!(tokens[5].tok_type, TokenType::FloatLiteral(1.0));
    assert_eq!(tokens[6].tok_type, TokenType::FloatLiteral(0.0012));
    assert_eq!(tokens[7].tok_type, TokenType::Operator(Operator::Minus));
    assert_eq!(tokens[0].suffix.as_deref(), Some("u8"));
    assert_eq!(tokens[6].suffix.as_deref(), Some("f64"));
    assert_eq!(tokens[8].suffix.as_deref(), Some("i16"));
}

#[test]
fn rust_quoted_literals_and_lifetimes_have_distinct_boundaries() {
    let forms = [
        "'a",
        "'_",
        "'static",
        "'💡'",
        "b'\\xff'",
        r#""a\n\u{e9}""#,
        r##"r#"a\n"#"##,
        r#"b"a\xff""#,
        r##"br#"a\n"#"##,
        r#"c"é\xff""#,
        r##"cr#"é\n"#"##,
        "\"first\r\nsecond\"",
        "\"one\\\n  two\"",
        "'outer:",
    ];
    let source = forms.join(" ");
    let (tokens, errors) = lex(&source);
    assert!(errors.is_empty());
    assert_eq!(
        spellings(&source, &tokens),
        [&forms[..forms.len() - 1], &["'outer", ":"]].concat()
    );
    assert_eq!(tokens[5].tok_type, TokenType::StringLiteral("a\né".into()));
    assert_eq!(tokens[0].tok_type, TokenType::Lifetime("a".into()));
    assert_eq!(tokens[3].tok_type, TokenType::CharLiteral('💡'));
    assert_eq!(tokens[4].tok_type, TokenType::ByteLiteral(255));
    assert_eq!(tokens[6].tok_type, TokenType::StringLiteral(r"a\n".into()));
    assert_eq!(
        tokens[7].tok_type,
        TokenType::ByteStringLiteral(vec![b'a', 255])
    );
    assert_eq!(
        tokens[8].tok_type,
        TokenType::ByteStringLiteral(b"a\\n".to_vec())
    );
    assert_eq!(
        tokens[9].tok_type,
        TokenType::CStringLiteral(vec![0xc3, 0xa9, 255])
    );
    assert_eq!(
        tokens[10].tok_type,
        TokenType::CStringLiteral("é\\n".as_bytes().to_vec())
    );
    assert_eq!(
        tokens[11].tok_type,
        TokenType::StringLiteral("first\nsecond".into())
    );
    assert_eq!(
        tokens[12].tok_type,
        TokenType::StringLiteral("onetwo".into())
    );
}

#[test]
fn rust_macro_punctuation_and_patina_extensions_coexist() {
    let source = "#![no_std] macro_rules! m { ($x:expr) => {$x}; } mod m; fn f() -> ! { return; } x %= 2; 1...2; ? ? ~= requires ensures newtype crate payload";
    let (tokens, errors) = lex(source);
    assert!(errors.is_empty());
    let text = spellings(source, &tokens);
    for symbol in ["$", "=>", "->", "%=", "...", "~="] {
        assert!(text.contains(&symbol), "missing {symbol}");
    }
    for (text, keyword) in [
        ("mod", Keyword::Mod),
        ("return", Keyword::Return),
        ("requires", Keyword::Requires),
        ("ensures", Keyword::Ensures),
        ("newtype", Keyword::Newtype),
        ("crate", Keyword::Payload),
        ("payload", Keyword::Payload),
    ] {
        assert!(tokens.iter().any(
            |token| token.tok_type == TokenType::Keyword(keyword.clone())
                && &source[token.pos as usize..(token.pos + token.length) as usize] == text
        ));
    }
}

#[test]
fn rust_file_prefix_and_comments_preserve_documentation() {
    let source = "\u{feff}#!/usr/bin/env rustx\r\n//! inner\r\n//// not docs\n/// outer\n/* nested /* block */ */ /** block doc */ fn";
    let (tokens, errors) = lex(source);
    assert!(errors.is_empty());
    assert_eq!(
        spellings(source, &tokens),
        ["//! inner", "/// outer", "/** block doc */", "fn"]
    );
    assert_eq!(
        tokens[0].tok_type,
        TokenType::DocComment {
            inner: true,
            text: " inner".into()
        }
    );
}

#[test]
fn rust_lexical_errors_report_locations_and_recover() {
    let source = "// café\r\né 0b102 1e+ \"\\q\" § ok /* unclosed";
    let (tokens, errors) = lex(source);
    let errors: Vec<_> = errors.iter().map(ToString::to_string).collect();
    assert_eq!(errors.len(), 5, "{errors:?}");
    for (error, col) in errors.iter().zip([3, 9, 13, 18, 23]) {
        assert!(
            error
                .lines()
                .any(|line| line == format!(" --> fixture.rs:2:{col}")),
            "{error}"
        );
        assert!(
            error.contains("\n2 | é 0b102 1e+ \"\\q\" § ok /* unclosed\n"),
            "{error}"
        );
    }
    assert!(spellings(source, &tokens).contains(&"ok"));
}

#[test]
fn lexer_previews_align_carets_and_clip_multiline_spans() {
    let (_, errors) = lex("\u{feff}\tlet 東 = §;\r\n/* open\r\nstill open");
    let rendered: Vec<_> = errors.iter().map(ToString::to_string).collect();
    assert_eq!(rendered.len(), 2);
    assert_eq!(
        rendered[0],
        "error: Unexpected input: \"§\"\n --> fixture.rs:1:10\n  |\n1 |     let 東 = §;\n  |              ^"
    );
    assert_eq!(
        rendered[1],
        "error: Unterminated block comment\n --> fixture.rs:2:1\n  |\n2 | /* open\n  | ^^^^^^^"
    );
}

#[test]
fn older_rust_editions_keep_legacy_keywords_and_prefix_boundaries() {
    let source = "async await dyn try gen c\"x\" 'r#label ## #\"x\"";
    let mut errors = ErrorBuffer::new();
    let tokens = Tokenizer::new(source, "legacy.rs", &mut errors)
        .with_rust_edition(RustEdition::E2015)
        .tokenize();
    assert!(errors.is_empty());
    assert_eq!(
        spellings(source, &tokens),
        [
            "async", "await", "dyn", "try", "gen", "c", "\"x\"", "'r", "#", "label", "#", "#", "#",
            "\"x\""
        ]
    );
    assert!(
        tokens[..5]
            .iter()
            .all(|t| matches!(t.tok_type, TokenType::Identifier(_)))
    );

    let (tokens, errors) = lex(source);
    assert!(matches!(
        tokens[4].tok_type,
        TokenType::Keyword(Keyword::Reserved(_))
    ));
    assert_eq!(tokens[5].tok_type, TokenType::CStringLiteral(vec![b'x']));
    assert_eq!(tokens[6].tok_type, TokenType::RawLifetime("label".into()));
    assert_eq!(errors.iter().count(), 2);
}
