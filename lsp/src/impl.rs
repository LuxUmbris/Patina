//! Patina's stdio adapter. Editor queries operate only on live, open documents;
//! no Cargo commands, project build scripts, or external analyzers are launched.
use super::document;

use document::Document;
use lsp_server::{ErrorCode, Message, Notification, Request, Response};
use lsp_types::{
    self as lsp,
    notification::{self as note, Notification as _},
    request::{self as req, Request as _},
};
use std::{
    collections::HashMap,
    io::{self, BufRead, Write},
    path::PathBuf,
};

#[derive(PartialEq, Eq)]
enum Phase {
    AwaitInitialize,
    AwaitInitialized,
    Running,
    Shutdown,
}

/// Returns true only for a normal shutdown followed by exit.
pub fn run(mut input: impl BufRead, mut output: impl Write) -> io::Result<bool> {
    let mut server = Server {
        phase: Phase::AwaitInitialize,
        documents: HashMap::new(),
        cwd: std::env::current_dir()?,
        markdown: false,
        hierarchical_symbols: false,
    };
    while let Some(message) = Message::read(&mut input)? {
        let reply = match message {
            Message::Request(request) => Some(server.request(request).into()),
            Message::Notification(note) if note.method == note::Exit::METHOD => {
                return Ok(server.phase == Phase::Shutdown);
            }
            Message::Notification(note) => server.notification(note).map(Message::from),
            Message::Response(_) => None,
        };
        if let Some(reply) = reply {
            reply.write(&mut output)?;
        }
    }
    Ok(false)
}

struct Server {
    phase: Phase,
    documents: HashMap<lsp::Uri, Document>,
    cwd: PathBuf,
    markdown: bool,
    hierarchical_symbols: bool,
}

type Query<T> = Result<T, ErrorCode>;

impl Server {
    fn request(&mut self, r: Request) -> Response {
        use Phase::*;
        match (&self.phase, r.method.as_str()) {
            (AwaitInitialize, req::Initialize::METHOD) => reply::<req::Initialize>(r, |params| {
                let caps = params.capabilities.text_document.unwrap_or_default();
                self.markdown = caps
                    .hover
                    .and_then(|hover| hover.content_format)
                    .and_then(|formats| formats.into_iter().next())
                    .is_some_and(|format| format == lsp::MarkupKind::Markdown);
                self.hierarchical_symbols = caps
                    .document_symbol
                    .and_then(|symbols| symbols.hierarchical_document_symbol_support)
                    .unwrap_or(false);
                self.phase = AwaitInitialized;
                Ok(lsp::InitializeResult {
                    capabilities: lsp::ServerCapabilities {
                        position_encoding: Some(lsp::PositionEncodingKind::UTF16),
                        text_document_sync: Some(lsp::TextDocumentSyncCapability::Options(
                            lsp::TextDocumentSyncOptions {
                                open_close: Some(true),
                                change: Some(lsp::TextDocumentSyncKind::INCREMENTAL),
                                ..Default::default()
                            },
                        )),
                        hover_provider: Some(lsp::HoverProviderCapability::Simple(true)),
                        definition_provider: Some(lsp::OneOf::Left(true)),
                        document_symbol_provider: Some(lsp::OneOf::Left(true)),
                        ..Default::default()
                    },
                    server_info: Some(lsp::ServerInfo {
                        name: "patina-lsp".into(),
                        version: Some(env!("CARGO_PKG_VERSION").into()),
                    }),
                })
            }),
            (AwaitInitialize | AwaitInitialized, _) => {
                fail(r, ErrorCode::ServerNotInitialized, "server not initialized")
            }
            (Shutdown, _) | (Running, req::Initialize::METHOD) => fail(
                r,
                ErrorCode::InvalidRequest,
                "invalid server state for request",
            ),
            (Running, req::Shutdown::METHOD) => reply::<req::Shutdown>(r, |()| {
                self.phase = Shutdown;
                Ok(())
            }),
            (Running, req::HoverRequest::METHOD) => reply::<req::HoverRequest>(r, |params| {
                let pos = params.text_document_position_params;
                let Some(doc) = self.documents.get_mut(&pos.text_document.uri) else {
                    return Ok(None);
                };
                doc.hover(&self.cwd, pos.position, self.markdown)
            }),
            (Running, req::GotoDefinition::METHOD) => reply::<req::GotoDefinition>(r, |params| {
                let pos = params.text_document_position_params;
                let Some(doc) = self.documents.get_mut(&pos.text_document.uri) else {
                    return Ok(None);
                };
                doc.definition(&self.cwd, pos.position, pos.text_document.uri)
            }),
            (Running, req::DocumentSymbolRequest::METHOD) => {
                reply::<req::DocumentSymbolRequest>(r, |params| {
                    let uri = params.text_document.uri;
                    let Some(doc) = self.documents.get_mut(&uri) else {
                        return Ok(None);
                    };
                    doc.symbols(&self.cwd, uri, self.hierarchical_symbols)
                        .map(Some)
                })
            }
            (Running, _) => fail(r, ErrorCode::MethodNotFound, "method not supported"),
        }
    }

    fn notification(&mut self, note: Notification) -> Option<Notification> {
        if self.phase == Phase::AwaitInitialized && note.method == note::Initialized::METHOD {
            self.phase = Phase::Running;
            return None;
        }
        if self.phase != Phase::Running {
            return None;
        }
        let publication = match note.method.as_str() {
            note::DidOpenTextDocument::METHOD => {
                let item = params::<note::DidOpenTextDocument>(note)?.text_document;
                let (doc, diagnostics) =
                    Document::new(item.text, item.version, item.language_id != "rust");
                self.documents.insert(item.uri.clone(), doc);
                lsp::PublishDiagnosticsParams::new(item.uri, diagnostics, Some(item.version))
            }
            note::DidChangeTextDocument::METHOD => {
                let params = params::<note::DidChangeTextDocument>(note)?;
                let id = params.text_document;
                let doc = self.documents.get_mut(&id.uri)?;
                let diagnostics = doc.change(id.version, params.content_changes)?;
                lsp::PublishDiagnosticsParams::new(id.uri, diagnostics, Some(id.version))
            }
            note::DidCloseTextDocument::METHOD => {
                let uri = params::<note::DidCloseTextDocument>(note)?
                    .text_document
                    .uri;
                self.documents.remove(&uri)?;
                lsp::PublishDiagnosticsParams::new(uri, vec![], None)
            }
            _ => return None,
        };
        Some(Notification::new(
            note::PublishDiagnostics::METHOD.into(),
            publication,
        ))
    }
}

fn params<N: note::Notification>(note: Notification) -> Option<N::Params> {
    note.extract(N::METHOD).ok()
}

fn reply<R: req::Request>(
    r: Request,
    query: impl FnOnce(R::Params) -> Query<R::Result>,
) -> Response {
    let id = r.id.clone();
    match r.extract::<R::Params>(R::METHOD) {
        Ok((_, params)) => match query(params) {
            Ok(result) => Response::new_ok(id, result),
            Err(code) => Response::new_err(id, code as i32, "editor query failed".into()),
        },
        Err(error) => Response::new_err(id, ErrorCode::InvalidParams as i32, error.to_string()),
    }
}

fn fail(r: Request, code: ErrorCode, message: &str) -> Response {
    Response::new_err(r.id, code as i32, message.into())
}
