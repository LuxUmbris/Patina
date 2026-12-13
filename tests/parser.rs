use patinac::compiler::error::ErrorBuffer;
use patinac::compiler::parser::{AstNode, ParsedFile, Parser, ast};
use patinac::compiler::tokenizer::RustEdition;

fn parse(source: &str, edition: RustEdition) -> ParsedFile<'_> {
    let mut errors = ErrorBuffer::new();
    Parser::new(source, "fixture", &mut errors)
        .with_rust_edition(edition)
        .parse()
        .unwrap_or_else(|| {
            panic!(
                "{}",
                errors
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join("\n")
            )
        })
}

#[test]
fn readme_example_parses_with_named_results_and_contracts() {
    let source = include_str!("../README.md")
        .split("```")
        .nth(1)
        .unwrap()
        .split_once('\n')
        .unwrap()
        .1;
    let file = parse(source, RustEdition::E2024);
    assert_eq!(file.contracts.len(), 2);
    let divide = &file.contracts[0];
    let result = divide.result.as_ref().unwrap();
    assert_eq!(&source[result.name.clone()], "result");
    assert_eq!(&source[result.ty.clone()], "f32");
    assert_eq!(&source[divide.requires[0].span.clone()], "y != 0.0");
    assert!(matches!(divide.requires[0].expr, ast::Expr::BinExpr(_)));
    assert_eq!(&source[divide.ensures[0].span.clone()], "result != 0.0");
    assert!(divide.function.body().is_some());
}

#[test]
fn rust_input_keeps_real_syntax_and_macro_token_trees() {
    let source = include_str!("fixtures/parser_compat.rs");
    let file = parse(source, RustEdition::E2024);
    assert_eq!(file.rust.syntax().text().to_string(), source);
    assert!(file.contracts.is_empty());
    assert!(file.newtypes.is_empty());
    assert!(file.ensures.is_empty());
    assert!(
        file.rust
            .syntax()
            .descendants()
            .any(|node| ast::ExternBlock::cast(node).is_some())
    );
    parse("fn async() { let dyn = 1; }", RustEdition::E2015);
    let bom_script = "\u{feff}#!/usr/bin/env rustx\r\n#![allow(dead_code)]\r\nfn main() {}\r\n";
    let file = parse(bom_script, RustEdition::E2024);
    let function = file
        .rust
        .syntax()
        .descendants()
        .find_map(ast::Fn::cast)
        .unwrap();
    let start = usize::from(function.fn_token().unwrap().text_range().start());
    assert_eq!(&bom_script[start..start + 2], "fn");
}

#[test]
fn extensions_compose_with_rust_items_types_expressions_and_scopes() {
    let source = r#"
mod inner {
    pub newtype Count<T> = Option<Vec<T>>;
    pub type Alias = u32;
    macro_rules! inert { () => { newtype Hidden = (); ensure: hidden; fn ghost() -> r: bool {} }; }
    struct Ordinary { ensure: bool }
    impl Ordinary {
        fn check<T: Fn() -> bool>(&self, f: T) -> r#type: Result<bool, ()>
        requires: f(), pred::<u8, u16>(|x, y| (x, y)),
        ensures: if self.ensure { true } else { false },
        where T: Copy
        {
            let normal = Ordinary { ensure: true };
            if normal.ensure { ensure: pred::<u8, u16>(|x, y| (x, y)); }
            Ok(f())
        }
    }
}
"#;
    let file = parse(source, RustEdition::E2024);
    assert_eq!(file.newtypes.len(), 1);
    assert!(
        file.rust
            .syntax()
            .text()
            .to_string()
            .contains("newtype Hidden = (); ensure: hidden; fn ghost() -> r: bool")
    );
    assert_eq!(
        &source[file.newtypes[0].span.clone()],
        "newtype Count<T> = Option<Vec<T>>;"
    );
    assert_eq!(file.contracts.len(), 1);
    let contract = &file.contracts[0];
    let result = contract.result.as_ref().unwrap();
    assert_eq!(&source[result.name.clone()], "r#type");
    assert_eq!(&source[result.ty.clone()], "Result<bool, ()>");
    assert_eq!(contract.requires.len(), 2);
    assert_eq!(
        &source[contract.requires[1].span.clone()],
        "pred::<u8, u16>(|x, y| (x, y))"
    );
    assert!(matches!(contract.ensures[0].expr, ast::Expr::IfExpr(_)));
    assert_eq!(file.ensures.len(), 1);
    let ensure = &file.ensures[0];
    assert_eq!(
        &source[ensure.span.clone()],
        "ensure: pred::<u8, u16>(|x, y| (x, y));"
    );
    assert!(matches!(ensure.predicate.expr, ast::Expr::CallExpr(_)));
}

#[test]
fn contracts_preserve_const_generic_types_and_block_predicates() {
    let source =
        "fn f() -> Array<{3}> requires: { let café = true; café }, { value() }\nconst C: u8 = 0;";
    let file = parse(source, RustEdition::E2024);
    let contract = &file.contracts[0];
    assert!(contract.result.is_none());
    assert_eq!(contract.requires.len(), 1);
    assert!(matches!(contract.requires[0].expr, ast::Expr::BlockExpr(_)));
    assert_eq!(
        &source[contract.requires[0].span.clone()],
        "{ let café = true; café }"
    );
    assert!(contract.function.body().is_some());
}

#[test]
fn parser_previews_original_source_and_points_to_eof() {
    let source = String::from("fn f()\r\n\trequires: true, requires: true,\r\n{}");
    let mut errors = ErrorBuffer::new();
    assert!(
        Parser::new(&source, "contract.patina", &mut errors)
            .parse()
            .is_none()
    );
    drop(source); // Diagnostics can be displayed after the source has been released.
    let rendered = errors.iter().next().unwrap().to_string();
    assert_eq!(
        rendered,
        "error: duplicate contract clause\n --> contract.patina:2:18\n  |\n2 |     requires: true, requires: true,\n  |                     ^^^^^^^^"
    );

    let mut errors = ErrorBuffer::new();
    assert!(
        Parser::new("fn f() {\n    let x =", "eof.rs", &mut errors)
            .parse()
            .is_none()
    );
    let expected_preview = "\n --> eof.rs:2:12\n  |\n2 |     let x =\n  |            ^";
    let rendered: Vec<_> = errors.iter().map(ToString::to_string).collect();
    assert!(
        rendered
            .iter()
            .any(|error| error.ends_with(expected_preview)),
        "{rendered:?}"
    );
}

#[test]
fn malformed_extensions_and_rust_are_rejected_with_original_locations() {
    for (source, message) in [
        ("fn f()\nrequires: true\n{}", "comma"),
        ("fn f()\nrequires: {}", "predicate"),
        ("fn f()\nensures: true, requires: true, {}", "order"),
        ("fn f()\nrequires: true, requires: true, {}", "duplicate"),
        ("fn f()\n-> x: {}", "type"),
        ("\nnewtype A;", "type"),
        ("fn f() {\nensure: true\n}", "`;`"),
        ("fn f() {\nensure: value else { return };\n}", "`else`"),
        ("fn f() {\nlet _ = ;\n}", "expression"),
    ] {
        let mut errors = ErrorBuffer::new();
        assert!(
            Parser::new(source, "fixture", &mut errors)
                .parse()
                .is_none(),
            "accepted {source}"
        );
        let errors = errors.iter().map(ToString::to_string).collect::<Vec<_>>();
        assert!(
            errors
                .iter()
                .any(|e| e.contains(message)
                    && (e.contains("fixture:2:") || e.contains("fixture:3:"))),
            "{source}: {errors:?}"
        );
    }
}
