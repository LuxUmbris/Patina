use std::{
    collections::{HashMap, HashSet},
    fs, io,
    path::{Path, PathBuf},
};

use super::{
    error::{Diagnostic, ErrorBuffer, LocatedDiagnostic},
    parser::{self, ModuleDecl},
    tokenizer::Tokenizer,
};

#[derive(Default)]
pub(super) struct Sources {
    pub files: Vec<SourceFile>,
    inputs: HashSet<PathBuf>,
}

pub(super) struct SourceFile {
    path: PathBuf,
    text: String,
    pub namespace: String,
    pub parent: Option<usize>,
    pub public: bool,
    pub rust: bool,
    pub functions: Vec<parser::Function>,
    pub c_imports: Vec<parser::CImport>,
    pub constants: Vec<parser::ConstDecl>,
    pub children: HashMap<String, usize>,
}

impl Sources {
    pub fn load(root: &Path) -> Result<Self, String> {
        let canonical = root.canonicalize().map_err(|e| read_error(root, e))?;
        let mut sources = Self::default();
        let dir = root.parent().unwrap_or_else(|| Path::new(""));
        sources.load_file(root.to_owned(), canonical, dir, None, None, 0)?;
        Ok(sources)
    }

    fn load_file(
        &mut self,
        path: PathBuf,
        canonical: PathBuf,
        dir: &Path,
        parent: Option<usize>,
        declaration: Option<&ModuleDecl>,
        depth: usize,
    ) -> Result<usize, String> {
        let name = path.to_string_lossy();
        let rust = match path.extension().and_then(|ext| ext.to_str()) {
            Some("rs") => true,
            Some("ptn") => false,
            _ => {
                return Err(format!(
                    "patinac: {name}: expected a `.ptn` or `.rs` source file"
                ));
            }
        };
        let text = fs::read_to_string(&canonical).map_err(|e| read_error(&path, e))?;
        let mut errors = ErrorBuffer::new();
        let tokens = Tokenizer::new(&text, name.as_ref(), &mut errors).tokenize();
        if !errors.is_empty() {
            return Err(errors
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("\n"));
        }
        let ast =
            parser::parse(&text, &tokens, rust).map_err(|d| d.display(&text, &name).to_string())?;
        let namespace = match (parent, declaration) {
            (Some(parent), Some(decl)) => self.qualify(parent, &decl.name.text),
            _ => String::new(),
        };
        let id = self.files.len();
        self.inputs.insert(canonical);
        self.files.push(SourceFile {
            path,
            text,
            namespace,
            parent,
            rust,
            public: declaration.is_some_and(|decl| decl.public),
            functions: ast.functions,
            c_imports: ast.c_imports,
            constants: ast.constants,
            children: HashMap::new(),
        });
        for decl in ast.modules {
            let segment = &decl.name.text;
            let fail = |message| Diagnostic::new(decl.name.span.clone(), message).in_file(id);
            if self.files[id].children.contains_key(segment) {
                return Err(self.render(fail(format!("duplicate module `{segment}`"))));
            }
            if depth == 64 {
                return Err(self.render(fail("module nesting limit exceeded".into())));
            }
            let child_dir = dir.join(segment);
            let child_file = |ext| dir.join(format!("{segment}.{ext}"));
            let candidates = [
                child_file("ptn"),
                child_file("rs"),
                child_dir.join("mod.ptn"),
                child_dir.join("mod.rs"),
            ];
            let mut found = Vec::new();
            for path in &candidates {
                match path.canonicalize() {
                    Ok(canonical) => found.push((path.clone(), canonical)),
                    Err(e)
                        if matches!(
                            e.kind(),
                            io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                        ) => {}
                    Err(e) => return Err(self.render(fail(read_error(path, e)))),
                }
            }
            let (child_path, canonical) = match found.len() {
                0 => {
                    return Err(self.render(fail(format!(
                        "cannot find source for module `{segment}`; tried {}",
                        paths(&candidates)
                    ))));
                }
                1 => found.pop().unwrap(),
                _ => {
                    return Err(self.render(fail(format!(
                        "ambiguous module `{segment}`: {}",
                        paths(found.iter().map(|(p, _)| p))
                    ))));
                }
            };
            if self.inputs.contains(&canonical) {
                return Err(self.render(fail(format!(
                    "module `{segment}` reuses an already loaded source file"
                ))));
            }
            let child = self.load_file(
                child_path,
                canonical,
                &child_dir,
                Some(id),
                Some(&decl),
                depth + 1,
            )?;
            self.files[id].children.insert(segment.clone(), child);
        }
        Ok(id)
    }

    pub fn resolve_item_path<'a>(
        &self,
        viewer: usize,
        path: &'a parser::ItemPath,
        span: &parser::Span,
    ) -> Result<(usize, &'a parser::Name), Diagnostic> {
        use parser::PathRoot;
        let (item, modules) = path
            .segments
            .split_last()
            .expect("an item path is nonempty");
        let mut owner = match path.root {
            PathRoot::Package => 0,
            PathRoot::Relative | PathRoot::Parent(_) => viewer,
        };
        if let PathRoot::Parent(count) = path.root {
            for _ in 0..count {
                owner = self.files[owner].parent.ok_or_else(|| {
                    Diagnostic::new(span.clone(), "`super` goes above the package root")
                })?;
            }
        }
        for segment in modules {
            let child = self.files[owner]
                .children
                .get(&segment.text)
                .copied()
                .ok_or_else(|| {
                    Diagnostic::new(
                        segment.span.clone(),
                        format!("unknown module `{}`", self.qualify(owner, &segment.text)),
                    )
                })?;
            if !self.visible(self.files[child].public, owner, viewer) {
                return Err(Diagnostic::new(
                    segment.span.clone(),
                    format!("module `{}` is private", self.files[child].namespace),
                ));
            }
            owner = child;
        }
        Ok((owner, item))
    }

    pub fn qualify(&self, module: usize, name: &str) -> String {
        let namespace = &self.files[module].namespace;
        if namespace.is_empty() {
            name.to_owned()
        } else {
            format!("{namespace}::{name}")
        }
    }

    pub fn visible(&self, public: bool, owner: usize, mut viewer: usize) -> bool {
        if public {
            return true;
        }
        loop {
            if viewer == owner {
                return true;
            }
            let Some(parent) = self.files[viewer].parent else {
                return false;
            };
            viewer = parent;
        }
    }

    pub fn render(&self, error: LocatedDiagnostic) -> String {
        let source = &self.files[error.file];
        error
            .diagnostic
            .display(&source.text, &source.path.to_string_lossy())
            .to_string()
    }

    pub fn writes_input(&self, output: &Path) -> bool {
        output
            .canonicalize()
            .is_ok_and(|path| self.inputs.contains(&path))
    }
}

fn paths<'a>(paths: impl IntoIterator<Item = &'a PathBuf>) -> String {
    paths
        .into_iter()
        .map(|path| path.display().to_string())
        .collect::<Vec<_>>()
        .join(", ")
}

fn read_error(path: &Path, error: io::Error) -> String {
    format!("patinac: {}: {error}", path.display())
}
