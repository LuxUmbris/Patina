//! Source-mapped lowering from Patina syntax to Rust source IR.
#[path = "lowering/operators.rs"]
mod operators;
#[path = "lowering/purity.rs"]
mod purity;

use super::error::{ErrorBuffer, SourceLines, SourcePreview};
use super::parser::{AstNode, FunctionContract, NewtypeDecl, Parser, Predicate, Span, ast};
use super::tokenizer::RustEdition;
use ast::{HasAttrs, HasGenericParams, HasName};
use std::fmt;

#[derive(Debug)]
pub struct LoweringError {
    pub span: Span,
    pub message: String,
    pub file: String,
    preview: SourcePreview,
}

impl fmt::Display for LoweringError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.preview.render(f, &self.file, &self.message)
    }
}
impl std::error::Error for LoweringError {}

#[derive(Debug)]
pub struct Lowered {
    text: String,
    segments: Vec<Segment>,
    original_len: usize,
}

#[derive(Debug)]
struct Segment {
    generated: Span,
    original: usize,
    copied: bool,
}

impl Lowered {
    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn original_offset(&self, generated: usize) -> usize {
        let n = self
            .segments
            .partition_point(|s| s.generated.end <= generated);
        self.segments.get(n).map_or(self.original_len, |s| {
            s.original
                + if s.copied {
                    generated - s.generated.start
                } else {
                    0
                }
        })
    }

    pub fn generated_offset(&self, original: usize) -> Option<usize> {
        if original == self.original_len {
            return Some(self.text.len());
        }
        self.segments.iter().find_map(|s| {
            (s.copied && (s.original..s.original + s.generated.len()).contains(&original))
                .then(|| s.generated.start + (original - s.original))
        })
    }

    /// Map the copied portion of a generated range, excluding scaffolding.
    pub fn original_span(&self, generated: Span) -> Option<Span> {
        let first = self
            .segments
            .partition_point(|s| s.generated.end <= generated.start);
        let mut min = usize::MAX;
        let mut max = 0;
        for s in &self.segments[first..] {
            if s.generated.start >= generated.end {
                break;
            }
            if !s.copied {
                continue;
            }
            let start = generated.start.max(s.generated.start) - s.generated.start + s.original;
            let end = generated.end.min(s.generated.end) - s.generated.start + s.original;
            min = min.min(start);
            max = max.max(end);
        }
        (min < max).then_some(min..max)
    }

    pub fn is_identity(&self) -> bool {
        self.original_len == self.text.len()
            && self
                .segments
                .iter()
                .all(|s| s.copied && s.original == s.generated.start)
    }
}

#[derive(Default)]
struct Fragment(Vec<Piece>);

enum Piece {
    Source(Span),
    Text(String, usize),
}

impl Fragment {
    fn source(&mut self, span: Span) {
        if !span.is_empty() {
            self.0.push(Piece::Source(span));
        }
    }
    fn text(&mut self, text: impl Into<String>, anchor: usize) {
        self.0.push(Piece::Text(text.into(), anchor));
    }
}

struct Edit(Span, Fragment);

pub fn lower(source: &str, file: &str, edition: RustEdition) -> Result<Lowered, ErrorBuffer> {
    let mut errors = ErrorBuffer::new();
    let Some(parsed) = Parser::new(source, file, &mut errors)
        .with_rust_edition(edition)
        .parse()
    else {
        return Err(errors);
    };
    if !errors.is_empty() {
        return Err(errors);
    }
    lower_parsed(parsed, file)
}

pub(crate) fn lower_parsed(
    parsed: super::parser::ParsedFile<'_>,
    file: &str,
) -> Result<Lowered, ErrorBuffer> {
    let source = parsed.source;
    let mut errors = ErrorBuffer::new();
    let pure = purity::Pure::new(&parsed.rust);
    let mut edits = Vec::new();
    let mut lines = None;
    let mut report = |span: Span, message: &str| {
        let lines = lines.get_or_insert_with(|| SourceLines::new(source));
        errors.push(LoweringError {
            preview: lines.preview(span.clone()),
            span,
            message: message.into(),
            file: file.into(),
        });
    };
    for newtype in &parsed.newtypes {
        if let Err(message) = lower_newtype(newtype, &mut edits) {
            report(newtype.span.clone(), message);
        }
    }
    for contract in &parsed.contracts {
        if let Err((span, message)) = lower_contract(source, contract, &pure, &mut edits) {
            report(span, &message);
        }
    }
    for stmt in &parsed.ensures {
        let mut fragment = Fragment::default();
        match assertion(
            source,
            &stmt.predicate,
            "ensure condition failed",
            &pure,
            &mut fragment,
        ) {
            Ok(()) => edits.push(Edit(stmt.span.clone(), fragment)),
            Err((span, message)) => report(span, &message),
        }
    }
    edits.sort_by_key(|e| (e.0.start, e.0.end));
    let mut fragment = Fragment::default();
    let mut cursor = 0;
    for Edit(span, replacement) in edits {
        if span.start < cursor {
            report(
                span,
                "nested Patina constructs in this position cannot be lowered",
            );
            continue;
        }
        fragment.source(cursor..span.start);
        fragment.0.extend(replacement.0);
        cursor = span.end;
    }
    if !errors.is_empty() {
        return Err(errors);
    }
    fragment.source(cursor..source.len());
    let mut result = Lowered {
        text: String::with_capacity(source.len()),
        segments: Vec::new(),
        original_len: source.len(),
    };
    for piece in fragment.0 {
        let start = result.text.len();
        let (original, copied) = match piece {
            Piece::Source(span) => {
                result.text.push_str(&source[span.clone()]);
                (span.start, true)
            }
            Piece::Text(text, anchor) => {
                result.text.push_str(&text);
                (anchor, false)
            }
        };
        if result.text.len() > start {
            result.segments.push(Segment {
                generated: start..result.text.len(),
                original,
                copied,
            });
        }
    }
    Ok(result)
}

fn range(node: &impl AstNode) -> Span {
    let r = node.syntax().text_range();
    usize::from(r.start())..usize::from(r.end())
}

fn assertion(
    source: &str,
    pred: &Predicate,
    failure: &str,
    pure: &purity::Pure,
    out: &mut Fragment,
) -> Result<(), (Span, String)> {
    let calls = pure.calls(pred)?;
    pure.emit_signature_checks(&calls, out);
    let guards = operators::Guards::new(source, pred);
    guards.open(pred.span.start, out);
    out.text("\nif ", pred.span.start);
    guards.emit_predicate(pred, &calls, out);
    out.text(
        format!(" {{}} else {{ extern crate core as __patina_panic_core; __patina_panic_core::panic!({failure:?}); }};\n"),
        pred.span.end,
    );
    guards.close(pred.span.end, out);
    Ok(())
}

fn lower_contract(
    source: &str,
    contract: &FunctionContract,
    pure: &purity::Pure,
    edits: &mut Vec<Edit>,
) -> Result<(), (Span, String)> {
    let f = &contract.function;
    let site = range(f);
    let problem = |message: &str| (site.clone(), message.to_owned());
    if let Some(result) = &contract.result {
        edits.push(Edit(
            result.name.start..result.ty.start,
            Fragment::default(),
        ));
    }
    if contract.requires.is_empty() && contract.ensures.is_empty() {
        return Ok(());
    }
    let (Some(body), Some(params)) = (f.body().and_then(|b| b.stmt_list()), f.param_list()) else {
        return Err(problem("a contract needs a function body"));
    };
    let (Some(open), Some(close)) = (body.l_curly_token(), body.r_curly_token()) else {
        return Err(problem("invalid contract body"));
    };
    if !contract.ensures.is_empty()
        && (f.async_token().is_some()
            || f.const_token().is_some()
            || f.unsafe_token().is_some()
            || f.abi().is_some())
    {
        return Err(problem(
            "postconditions are not supported on async, const, unsafe, or extern functions",
        ));
    }
    let header_end = f
        .ret_type()
        .map_or_else(|| range(&params).end, |ty| range(&ty).end);
    let clauses_end = f.where_clause().map_or_else(
        || usize::from(open.text_range().start()),
        |w| range(&w).start,
    );
    let mut blank = Fragment::default();
    blank.text(" ", header_end);
    edits.push(Edit(header_end..clauses_end, blank));

    let entry = usize::from(open.text_range().end());
    let exit = usize::from(close.text_range().start());
    let mut before = Fragment::default();
    for pred in &contract.requires {
        assertion(source, pred, "precondition failed", pure, &mut before)?;
    }
    if !contract.ensures.is_empty() {
        let mut after = Fragment::default();
        // A closure catches ordinary `return` and `?` exits as well as a tail expression.
        // Put the result in a new scope so the named result can shadow a parameter.
        before.text("\n{ let ", entry);
        let result_name = contract.result.as_ref().map(|r| &source[r.name.clone()]);
        let mut internal = "__patina_result".to_owned();
        while source.contains(&internal) {
            internal.push('_');
        }
        if let Some(result) = &contract.result {
            before.source(result.name.clone());
        } else {
            before.text(&internal, entry);
        }
        before.text(" = (|| {", entry);
        after.text("\n})();\n", exit);
        for pred in &contract.ensures {
            assertion(source, pred, "postcondition failed", pure, &mut after)?;
        }
        after.text(
            format!("\n{}\n}}\n", result_name.unwrap_or(&internal)),
            exit,
        );
        edits.push(Edit(entry..entry, before));
        edits.push(Edit(exit..exit, after));
    } else {
        edits.push(Edit(entry..entry, before));
    }
    Ok(())
}

fn lower_newtype(newtype: &NewtypeDecl, edits: &mut Vec<Edit>) -> Result<(), &'static str> {
    let d = &newtype.declaration;
    let (Some(name), Some(keyword), Some(ty)) = (d.name(), d.type_token(), d.ty()) else {
        return Err("invalid newtype declaration");
    };
    if !d.syntax().parent().is_some_and(|p| {
        ast::ItemList::can_cast(p.kind())
            || ast::SourceFile::can_cast(p.kind())
            || ast::StmtList::can_cast(p.kind())
    }) {
        return Err("newtype must be declared in a module or block");
    }
    if d.attrs().any(|a| {
        a.simple_name()
            .as_deref()
            .is_some_and(|n| n == "cfg_attr" || n == "repr")
    }) {
        return Err(
            "newtypes have transparent layout; `repr` and `cfg_attr` are not supported on the declaration",
        );
    }
    let start = range(d).start;
    let end = newtype.span.end;

    // The projected `type` starts at the same byte as `newtype`.
    let kw_start = usize::from(keyword.text_range().start());
    let kw_end = kw_start + "newtype".len();
    let mut f = Fragment::default();
    f.text("#[repr(transparent)]\n", start);
    f.source(start..kw_start);
    f.text("struct", kw_start);
    let generics = d.generic_param_list();
    let header_end = generics
        .as_ref()
        .map_or_else(|| range(&name).end, |g| range(g).end);
    f.source(kw_end..header_end);
    f.text("(", header_end);
    f.source(range(&ty));
    f.text(") ", end);
    if let Some(w) = d.where_clause() {
        f.source(range(&w));
    }
    f.text(";\n", end);
    for attr in d
        .attrs()
        .filter(|a| a.simple_name().as_deref() == Some("cfg"))
    {
        f.source(range(&attr));
        f.text("\n", start);
    }
    f.text("impl", start);
    let mut args = Vec::new();
    if let Some(generics) = generics {
        f.text("<", start);
        for (i, param) in generics.generic_params().enumerate() {
            if i != 0 {
                f.text(", ", start);
            }
            let (name, default) = match &param {
                ast::GenericParam::TypeParam(p) => (p.name().map(|n| range(&n)), p.eq_token()),
                ast::GenericParam::ConstParam(p) => (p.name().map(|n| range(&n)), p.eq_token()),
                ast::GenericParam::LifetimeParam(p) => (p.lifetime().map(|n| range(&n)), None),
            };
            let Some(name) = name else {
                return Err("invalid newtype generic parameter");
            };
            args.push(name);
            let span = range(&param);
            f.source(
                span.start..default.map_or(span.end, |eq| usize::from(eq.text_range().start())),
            );
        }
        f.text(">", start);
    }
    f.text(" ", start);
    f.source(range(&name));
    if !args.is_empty() {
        f.text("<", start);
        for (i, arg) in args.into_iter().enumerate() {
            if i != 0 {
                f.text(", ", start);
            }
            f.source(arg);
        }
        f.text(">", start);
    }
    f.text(" ", start);
    if let Some(w) = d.where_clause() {
        f.source(range(&w));
    }
    f.text(" { pub fn new(value: ", start);
    f.source(range(&ty));
    f.text(
        ") -> Self { Self(value) } pub fn into_inner(self) -> ",
        start,
    );
    f.source(range(&ty));
    f.text(" { self.0 } pub fn as_inner(&self) -> &(", start);
    f.source(range(&ty));
    f.text(") { &self.0 } }\n", end);
    edits.push(Edit(start..end, f));
    Ok(())
}
