use super::Query;
use crate::compiler::{
    error::ErrorBuffer,
    lowering::{Lowered, LoweringError, lower_parsed},
    parser::{AstNode, ParseError, Parser, Span, ast},
    tokenizer,
};
use lsp_server::ErrorCode;
use lsp_types as lsp;
use ra_ap_ide::{
    Analysis, FileId, FilePosition, FileRange, FileStructureConfig, GotoDefinitionConfig,
    HoverConfig, HoverDocFormat, NavigationTarget, RaFixtureConfig, StructureNode,
    StructureNodeKind, SubstTyLen, SymbolKind, TextRange, TextSize,
};
use ra_ap_syntax::{Edition, SourceFile};
use std::{collections::HashMap, path::Path};

pub(super) struct Document {
    text: String,
    version: i32,
    patina: bool,
    lines: Lines,
    analysis: Option<(Analysis, FileId)>,
    projection: Option<String>,
    lowered: Option<Lowered>,
    signatures: HashMap<TextRange, String>,
}

impl Document {
    pub(super) fn new(text: String, version: i32, patina: bool) -> (Self, Vec<lsp::Diagnostic>) {
        let mut doc = Self {
            lines: Lines::new(&text),
            text,
            version,
            patina,
            analysis: None,
            projection: None,
            lowered: None,
            signatures: HashMap::new(),
        };
        let diagnostics = doc.analyze_syntax();
        (doc, diagnostics)
    }

    pub(super) fn change(
        &mut self,
        version: i32,
        changes: Vec<lsp::TextDocumentContentChangeEvent>,
    ) -> Option<Vec<lsp::Diagnostic>> {
        if version <= self.version {
            return None;
        }
        // Commit the entire batch or none of it. Each edit is relative to the
        // text produced by the preceding edit, not the original snapshot.
        let mut text = self.text.clone();
        for change in changes {
            if let Some(range) = change.range {
                let lines = Lines::new(&text);
                let start = lines.offset(&text, range.start)?;
                let end = lines.offset(&text, range.end)?;
                if start > end {
                    return None;
                }
                text.replace_range(start..end, &change.text);
            } else {
                text = change.text;
            }
        }
        let (doc, diagnostics) = Self::new(text, version, self.patina);
        *self = doc;
        Some(diagnostics)
    }

    fn analyze_syntax(&mut self) -> Vec<lsp::Diagnostic> {
        if u32::try_from(self.text.len()).is_err() {
            return vec![diagnostic(
                lsp::Range::default(),
                "source is too large to analyze",
                "patina",
            )];
        }
        if !self.patina {
            // rust-analyzer does not strip the BOM. Pad it and any adjacent
            // shebang instead so analysis byte offsets still match the buffer.
            self.projection = self.text.strip_prefix('\u{feff}').map(|rest| {
                let shebang = rust_lexer::strip_shebang(rest).unwrap_or(0);
                " ".repeat(3 + shebang) + &rest[shebang..]
            });
            // Use rust-analyzer's Rust syntax diagnostics, not Patina's contextual forms.
            return SourceFile::parse(self.projected_text(), Edition::Edition2024)
                .errors()
                .into_iter()
                .map(|error| {
                    diagnostic(
                        self.range(error.range()),
                        error.to_string(),
                        "rust-analyzer",
                    )
                })
                .collect();
        }

        let mut errors = ErrorBuffer::new();
        if let Some(file) = Parser::new(&self.text, "editor buffer", &mut errors).parse() {
            for decl in &file.newtypes {
                if let Some(name) = ast::HasName::name(&decl.declaration) {
                    let start = decl.declaration.syntax().text_range().start();
                    let start = decl
                        .declaration
                        .type_token()
                        .map(|keyword| {
                            // Start at the visibility/keyword, not doc comments or attributes.
                            let start = ast::HasVisibility::visibility(&decl.declaration)
                                .map_or(keyword.text_range().start(), |vis| {
                                    vis.syntax().text_range().start()
                                });
                            usize::from(start)
                        })
                        .unwrap_or(usize::from(start));
                    self.signatures.insert(
                        name.syntax().text_range(),
                        self.text[start..decl.span.end].into(),
                    );
                }
            }
            for contract in &file.contracts {
                let function = &contract.function;
                let Some(name) = ast::HasName::name(function) else {
                    continue;
                };
                // Take the original source through, but not including, the body or `;`.
                let start = ast::HasVisibility::visibility(function)
                    .map(|vis| vis.syntax().text_range().start())
                    .or_else(|| {
                        function
                            .syntax()
                            .children_with_tokens()
                            .filter_map(|el| el.into_token())
                            .find(|token| !token.kind().is_trivia())
                            .map(|token| token.text_range().start())
                    });
                let end = function
                    .body()
                    .map(|body| body.syntax().text_range().start())
                    .or_else(|| {
                        function
                            .semicolon_token()
                            .map(|token| token.text_range().start())
                    });
                if let Some((start, end)) = start.zip(end) {
                    let signature = self.text[usize::from(start)..usize::from(end)]
                        .trim_end()
                        .to_owned();
                    self.signatures
                        .insert(name.syntax().text_range(), signature);
                }
            }
            let fallback = file.rust.syntax().clone();
            match lower_parsed(file, "editor buffer") {
                Ok(lowered) => self.lowered = Some(lowered),
                Err(lowering) => {
                    self.projection = Some(fallback.text().to_string());
                    return lowering
                        .iter()
                        .filter_map(|error| error.downcast_ref::<LoweringError>())
                        .map(|error| {
                            diagnostic(self.span(error.span.clone()), &error.message, "patina")
                        })
                        .collect();
                }
            }
        }
        errors
            .iter()
            .filter_map(|error| {
                let (span, message) = if let Some(error) = error.downcast_ref::<ParseError>() {
                    (error.span.clone(), error.message.as_str())
                } else if let Some(error) = error.downcast_ref::<tokenizer::Error>() {
                    (error.span(), error.message())
                } else {
                    return None;
                };
                Some(diagnostic(self.span(span), message, "patina"))
            })
            .collect()
    }

    fn projected_text(&self) -> &str {
        self.lowered
            .as_ref()
            .map(Lowered::text)
            .or(self.projection.as_deref())
            .unwrap_or(&self.text)
    }

    fn prepare(&mut self, cwd: &Path) -> Query<()> {
        if u32::try_from(self.projected_text().len()).is_err() {
            return Err(ErrorCode::RequestFailed);
        }
        if self.analysis.is_none() {
            let cwd = cwd
                .to_str()
                .ok_or(ErrorCode::InternalError)?
                .try_into()
                .map_err(|_| ErrorCode::InternalError)?;
            self.analysis = Some(Analysis::from_single_file(
                self.projected_text().to_owned(),
                triomphe::Arc::new(cwd),
            ));
        }
        Ok(())
    }

    fn span(&self, span: Span) -> lsp::Range {
        lsp::Range::new(
            self.lines.position(&self.text, span.start),
            self.lines.position(&self.text, span.end),
        )
    }

    fn range(&self, range: TextRange) -> lsp::Range {
        self.span(self.source_span(range).unwrap_or_else(|| {
            let anchor = self
                .lowered
                .as_ref()
                .unwrap()
                .original_offset(usize::from(range.start()));
            anchor..anchor
        }))
    }

    fn source_span(&self, range: TextRange) -> Option<Span> {
        let span = usize::from(range.start())..usize::from(range.end());
        match &self.lowered {
            Some(lowered) => lowered.original_span(span),
            None => Some(span),
        }
    }

    fn signature(&self, range: TextRange) -> Option<&String> {
        let span = self.source_span(range)?;
        self.signatures.get(&TextRange::new(
            span.start.try_into().ok()?,
            span.end.try_into().ok()?,
        ))
    }

    fn offset(&self, pos: lsp::Position) -> Query<Option<TextSize>> {
        let offset = self
            .lines
            .offset(&self.text, pos)
            .ok_or(ErrorCode::InvalidParams)?;
        self.lowered
            .as_ref()
            .map_or(Some(offset), |l| l.generated_offset(offset))
            .map(TextSize::try_from)
            .transpose()
            .map_err(|_| ErrorCode::RequestFailed)
    }

    pub(super) fn hover(
        &mut self,
        cwd: &Path,
        pos: lsp::Position,
        markdown: bool,
    ) -> Query<Option<lsp::Hover>> {
        let Some(offset) = self.offset(pos)? else {
            return Ok(None);
        };
        self.prepare(cwd)?;
        let (analysis, file_id) = self.analysis.as_ref().unwrap();
        let config = HoverConfig {
            links_in_hover: false,
            memory_layout: None,
            documentation: true,
            keywords: false,
            format: if markdown {
                HoverDocFormat::Markdown
            } else {
                HoverDocFormat::PlainText
            },
            max_trait_assoc_items_count: Some(5),
            max_fields_count: Some(5),
            max_enum_variants_count: Some(5),
            max_subst_ty_len: SubstTyLen::LimitTo(64),
            show_drop_glue: false,
            ra_fixture: fixture_config(),
        };
        let range = TextRange::empty(offset);
        let Some(info) = analysis
            .hover(
                &config,
                FileRange {
                    file_id: *file_id,
                    range,
                },
            )
            .map_err(|_| ErrorCode::RequestFailed)?
        else {
            return Ok(None);
        };
        let mut value = info.info.markup.to_string();
        // Preserve rust-analyzer's documentation, adding the original Patina
        // declaration when analysis resolves to an extension site.
        let signature = self.signature(info.range).cloned().or_else(|| {
            if self.signatures.is_empty() {
                return None;
            }
            targets(analysis, *file_id, offset)
                .ok()?
                .into_iter()
                .find_map(|target| {
                    let range = target.focus_range?;
                    (target.file_id == *file_id)
                        .then(|| self.signature(range).cloned())
                        .flatten()
                })
        });
        if let Some(signature) = signature {
            if markdown {
                // Indented code avoids interpreting backticks in a user-authored signature.
                let header = signature
                    .lines()
                    .map(|line| format!("    {line}\n"))
                    .collect::<String>();
                value = format!("{header}\n{value}");
            } else {
                value = format!("{signature}\n\n{value}");
            }
        }
        Ok(Some(lsp::Hover {
            contents: lsp::HoverContents::Markup(lsp::MarkupContent {
                kind: if markdown {
                    lsp::MarkupKind::Markdown
                } else {
                    lsp::MarkupKind::PlainText
                },
                value,
            }),
            range: Some(self.range(info.range)),
        }))
    }

    pub(super) fn definition(
        &mut self,
        cwd: &Path,
        pos: lsp::Position,
        uri: lsp::Uri,
    ) -> Query<Option<lsp::GotoDefinitionResponse>> {
        let Some(offset) = self.offset(pos)? else {
            return Ok(None);
        };
        self.prepare(cwd)?;
        let (analysis, file_id) = self.analysis.as_ref().unwrap();
        let locations: Vec<_> = targets(analysis, *file_id, offset)?
            .into_iter()
            .filter(|target| target.file_id == *file_id)
            .filter_map(|target| {
                let focus = target.focus_range.unwrap_or(target.full_range);
                self.source_span(focus)
                    .map(|span| lsp::Location::new(uri.clone(), self.span(span)))
            })
            .collect();
        Ok((!locations.is_empty()).then_some(lsp::GotoDefinitionResponse::Array(locations)))
    }

    pub(super) fn symbols(
        &mut self,
        cwd: &Path,
        uri: lsp::Uri,
        hierarchical: bool,
    ) -> Query<lsp::DocumentSymbolResponse> {
        self.prepare(cwd)?;
        let (analysis, file_id) = self.analysis.as_ref().unwrap();
        let nodes = analysis
            .file_structure(
                &FileStructureConfig {
                    exclude_locals: true,
                },
                *file_id,
            )
            .map_err(|_| ErrorCode::RequestFailed)?;
        Ok(if hierarchical {
            lsp::DocumentSymbolResponse::Nested(self.hierarchy(nodes))
        } else {
            #[allow(deprecated)]
            let symbols = nodes
                .iter()
                .filter(|node| self.source_span(node.navigation_range).is_some())
                .map(|node| lsp::SymbolInformation {
                    name: node.label.clone(),
                    kind: symbol_kind(node.kind),
                    tags: None,
                    deprecated: node.deprecated.then_some(true),
                    location: lsp::Location::new(uri.clone(), self.range(node.navigation_range)),
                    container_name: node.parent.map(|index| nodes[index].label.clone()),
                })
                .collect();
            lsp::DocumentSymbolResponse::Flat(symbols)
        })
    }

    fn hierarchy(&self, nodes: Vec<StructureNode>) -> Vec<lsp::DocumentSymbol> {
        // rust-analyzer returns preorder. Attach children in reverse to avoid
        // recursively walking and rebuilding the symbol tree.
        let mut nested: Vec<Vec<lsp::DocumentSymbol>> =
            (0..nodes.len()).map(|_| Vec::new()).collect();
        let mut roots = Vec::new();
        for (index, node) in nodes.into_iter().enumerate().rev() {
            let mut children = std::mem::take(&mut nested[index]);
            if self.source_span(node.navigation_range).is_none() {
                continue;
            }
            children.reverse();
            #[allow(deprecated)]
            let symbol = lsp::DocumentSymbol {
                name: node.label,
                detail: self
                    .signature(node.navigation_range)
                    .cloned()
                    .or(node.detail),
                kind: symbol_kind(node.kind),
                deprecated: node.deprecated.then_some(true),
                tags: None,
                range: self.range(node.node_range),
                selection_range: self.range(node.navigation_range),
                children: (!children.is_empty()).then_some(children),
            };
            match node.parent {
                Some(parent) => nested[parent].push(symbol),
                None => roots.push(symbol),
            }
        }
        roots.reverse();
        roots
    }
}

fn fixture_config() -> RaFixtureConfig<'static> {
    // Do not interpret embedded rust-analyzer test-fixture strings as documents.
    let mut config = RaFixtureConfig::default();
    config.disable_ra_fixture = true;
    config
}

fn targets(analysis: &Analysis, file_id: FileId, offset: TextSize) -> Query<Vec<NavigationTarget>> {
    analysis
        .goto_definition(
            FilePosition { file_id, offset },
            &GotoDefinitionConfig {
                ra_fixture: fixture_config(),
            },
        )
        .map(|info| info.map_or_else(Vec::new, |info| info.info))
        .map_err(|_| ErrorCode::RequestFailed)
}

fn diagnostic(range: lsp::Range, message: impl Into<String>, source: &str) -> lsp::Diagnostic {
    lsp::Diagnostic {
        range,
        message: message.into(),
        severity: Some(lsp::DiagnosticSeverity::ERROR),
        source: Some(source.into()),
        ..Default::default()
    }
}

fn symbol_kind(kind: StructureNodeKind) -> lsp::SymbolKind {
    use SymbolKind::*;
    use lsp::SymbolKind as L;
    match kind {
        StructureNodeKind::ExternBlock | StructureNodeKind::Region => L::NAMESPACE,
        StructureNodeKind::SymbolKind(kind) => match kind {
            Function | Macro | ProcMacro | Derive => L::FUNCTION,
            Method => L::METHOD,
            Struct | Union => L::STRUCT,
            Enum => L::ENUM,
            Variant => L::ENUM_MEMBER,
            Field => L::FIELD,
            Module | ToolModule | CrateRoot => L::MODULE,
            Trait => L::INTERFACE,
            TypeAlias | TypeParam | SelfType | LifetimeParam => L::TYPE_PARAMETER,
            Const | ConstParam => L::CONSTANT,
            Impl => L::OBJECT,
            Static | Local | ValueParam | SelfParam => L::VARIABLE,
            Attribute | BuiltinAttr | DeriveHelper | InlineAsmRegOrRegClass | Label => L::KEY,
        },
    }
}

// UTF-8 byte boundaries for each logical line. Keep the end before CRLF so
// requests cannot split the line ending, but count a trailing empty line.
struct Lines(Vec<(usize, usize)>);

impl Lines {
    fn new(text: &str) -> Self {
        let mut lines = Vec::new();
        let mut start = 0;
        let mut bytes = text.bytes().enumerate().peekable();
        while let Some((offset, byte)) = bytes.next() {
            if matches!(byte, b'\r' | b'\n') {
                lines.push((start, offset));
                start = if byte == b'\r' && bytes.peek().is_some_and(|(_, next)| *next == b'\n') {
                    bytes.next();
                    offset + 2
                } else {
                    offset + 1
                };
            }
        }
        lines.push((start, text.len()));
        Self(lines)
    }

    fn offset(&self, text: &str, position: lsp::Position) -> Option<usize> {
        let &(start, end) = self.0.get(position.line as usize)?;
        let mut column = 0;
        for (offset, ch) in text[start..end].char_indices() {
            if column == position.character {
                return Some(start + offset);
            }
            column += ch.len_utf16() as u32;
            if column > position.character {
                return None;
            }
        }
        // LSP clamps positions past the end of a line to the end of the line.
        Some(end)
    }

    fn position(&self, text: &str, offset: usize) -> lsp::Position {
        let line = self.0.partition_point(|&(start, _)| start <= offset) - 1;
        let (start, end) = self.0[line];
        let offset = text.floor_char_boundary(offset.min(end));
        lsp::Position::new(
            line as u32,
            text[start..offset].encode_utf16().count() as u32,
        )
    }
}
