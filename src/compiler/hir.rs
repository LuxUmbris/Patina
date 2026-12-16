use std::collections::{HashMap, HashSet};

use super::{
    contracts::{self, Contract},
    error::{Diagnostic, LocatedDiagnostic},
    parser as ast,
    source::Sources,
};
pub(crate) use ast::{BorrowKind, Comparison, Logical};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Ty {
    Never,
    Unit,
    Bool,
    I8,
    I16,
    I32,
    I64,
    I128,
    U8,
    U16,
    U32,
    U64,
    U128,
    F32,
    F64,
}

impl Ty {
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Never => "!",
            Self::Unit => "()",
            Self::Bool => "bool",
            Self::I8 => "i8",
            Self::I16 => "i16",
            Self::I32 => "i32",
            Self::I64 => "i64",
            Self::I128 => "i128",
            Self::U8 => "u8",
            Self::U16 => "u16",
            Self::U32 => "u32",
            Self::U64 => "u64",
            Self::U128 => "u128",
            Self::F32 => "f32",
            Self::F64 => "f64",
        }
    }

    pub(crate) fn is_borrowable_scalar(self) -> bool {
        matches!(self, Self::Bool | Self::I32 | Self::F32)
    }
}

pub(crate) struct Module {
    pub functions: Vec<Function>,
    pub c_imports: Vec<CImport>,
    pub main: Option<usize>,
}

#[derive(Debug)]
pub(super) struct CImport {
    pub symbol: String,
    pub params: Vec<Ty>,
    pub result: Ty,
}

#[derive(Clone, Copy, Debug)]
pub(super) enum Callee {
    Defined(usize),
    CImport(usize),
}

pub(crate) struct Function {
    pub name: String,
    pub file: usize,
    pub c_export: Option<String>,
    pub pure: bool,
    pub has_requires: bool,
    pub params: Vec<Ty>,
    pub result: Ty,
    pub contract: Contract,
    pub locals: Vec<Local>,
    pub body: Block,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct PlaceId(pub usize);

#[derive(Clone, Copy)]
pub(super) struct Loan {
    pub id: usize,
    pub kind: BorrowKind,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Access {
    pub place: PlaceId,
    pub loan: Option<Loan>,
}

impl Access {
    fn direct(place: PlaceId) -> Self {
        Self { place, loan: None }
    }
}

#[derive(Debug)]
pub(super) struct Local {
    pub name: String,
    pub ty: Ty,
    pub mutable: bool,
}

#[derive(Debug)]
pub(crate) struct Block {
    pub statements: Vec<Statement>,
    pub tail: Option<Box<Expr>>,
    pub ty: Ty,
}

#[derive(Debug)]
pub(crate) enum Statement {
    Store(Access, Expr, ast::Span),
    Borrow(Access, Loan, ast::Span),
    Effect(Expr),
}

#[derive(Debug)]
pub(crate) struct Expr {
    pub kind: ExprKind,
    pub ty: Ty,
}

#[derive(Debug)]
pub(crate) enum ExprKind {
    Unit,
    Bool(bool),
    I8(i8),
    I16(i16),
    I32(i32),
    I64(i64),
    I128(i128),
    U8(u8),
    U16(u16),
    U32(u32),
    U64(u64),
    U128(u128),
    F32(f32),
    F64(f64),
    Integer(i128),
    Parameter(usize),
    Load(Access, ast::Span),
    Call(Callee, Vec<Expr>, ast::Span),
    Return(Box<Expr>, ast::Span),
    Block(Block),
    If(Box<Expr>, Block, Block),
    Match {
        subject: Box<Expr>,
        cases: Vec<(MatchLiteral, Expr)>,
        fallback: Box<Expr>,
    },
    Logical(Logical, Vec<Expr>),
    Compare(Comparison, Box<Expr>, Box<Expr>),
    Struct(&ItemPath, HashMap<&str, Expr, RandomState, Global>),
    EnumVariant {
        name: String,
        value: Box<Expr>,
        span: ast::Span,
    },
    UnaryMinus(Box<Expr>, ast::Span),
    UnaryNot(Box<Expr>, ast::Span),
    UnaryBitNot(Box<Expr>, ast::Span),
    Divide(Box<Expr>, Box<Expr>, ast::Span),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum MatchLiteral {
    Bool(bool),
    I32(i32),
}

struct Signature {
    callee: Callee,
    public: bool,
    params: Vec<Ty>,
    result: Ty,
}

#[derive(Clone, Copy, Debug)]
pub(super) enum Scalar {
    Bool(bool),
    I8(i8),
    I16(i16),
    I32(i32),
    I64(i64),
    I128(i128),
    U8(u8),
    U16(u16),
    U32(u32),
    U64(u64),
    U128(u128),
    F32(f32),
    F64(f64),
    Integer(i128),
}

impl Scalar {
    fn from_literal(expr: &ast::Expr) -> Result<Option<Self>, Diagnostic> {
        Ok(Some(match &expr.kind {
            ast::ExprKind::Integer { value, .. } => Self::Integer(*value),
            ast::ExprKind::Float(value) => Self::F32(*value),
            ast::ExprKind::Bool(value) => Self::Bool(*value),
            _ => return Ok(None),
        }))
    }

    pub fn ty(self) -> Ty {
        match self {
            Self::Bool(_) => Ty::Bool,
            Self::I8(_) => Ty::I8,
            Self::I16(_) => Ty::I16,
            Self::I32(_) | Self::Integer(_) => Ty::I32,
            Self::I64(_) => Ty::I64,
            Self::I128(_) => Ty::I128,
            Self::U8(_) => Ty::U8,
            Self::U16(_) => Ty::U16,
            Self::U32(_) => Ty::U32,
            Self::U64(_) => Ty::U64,
            Self::U128(_) => Ty::U128,
            Self::F32(_) => Ty::F32,
            Self::F64(_) => Ty::F64,
        }
    }

    fn expression(self) -> Expr {
        let kind = match self {
            Self::Bool(value) => ExprKind::Bool(value),
            Self::I8(value) => ExprKind::I8(value),
            Self::I16(value) => ExprKind::I16(value),
            Self::I32(value) => ExprKind::I32(value),
            Self::I64(value) => ExprKind::I64(value),
            Self::I128(value) => ExprKind::I128(value),
            Self::U8(value) => ExprKind::U8(value),
            Self::U16(value) => ExprKind::U16(value),
            Self::U32(value) => ExprKind::U32(value),
            Self::U64(value) => ExprKind::U64(value),
            Self::U128(value) => ExprKind::U128(value),
            Self::F32(value) => ExprKind::F32(value),
            Self::F64(value) => ExprKind::F64(value),
            Self::Integer(value) => ExprKind::Integer(value),
        };
        Expr {
            kind,
            ty: self.ty(),
        }
    }
}

struct Constant {
    value: Scalar,
    public: bool,
}

fn check_constant(decl: &ast::ConstDecl) -> Result<Constant, Diagnostic> {
    let ty = resolve_type(&decl.ty)?;
    let raw = Scalar::from_literal(&decl.init)?.ok_or_else(|| {
        Diagnostic::new(
            decl.init.span.clone(),
            "constant initializer must be a scalar literal (`bool`, `i32`, or `f32`)",
        )
    })?;
    let value = match (ty, raw) {
        (Ty::I32, Scalar::Integer(v)) => {
            let n = i32::try_from(v).map_err(|_| {
                Diagnostic::new(decl.init.span.clone(), "integer literal does not fit i32")
            })?;
            Scalar::I32(n)
        }
        _ => {
            expect_type(ty, raw.ty(), &decl.init.span)?;
            raw
        }
    };
    Ok(Constant {
        value,
        public: decl.public,
    })
}

pub(super) fn check(sources: &Sources) -> Result<Module, LocatedDiagnostic> {
    let items = sources.files.iter().enumerate().flat_map(|(file, source)| {
        source
            .functions
            .iter()
            .map(move |function| (file, function))
    });
    let mut signatures: Vec<_> = (0..sources.files.len()).map(|_| HashMap::new()).collect();
    let mut c_symbols = HashSet::new();
    let mut main = None;
    for (id, (file, function)) in items.clone().enumerate() {
        let signature = signature(id, function, file == 0, sources.files[file].rust)
            .map_err(|error| error.in_file(file))?;
        if file == 0 && function.name.text == "main" {
            main = Some(id);
        }
        if signatures[file]
            .insert(function.name.text.as_str(), signature)
            .is_some()
        {
            return Err(Diagnostic::new(
                function.name.span.clone(),
                format!("duplicate function `{}`", function.name.text),
            )
            .in_file(file));
        }
        if function.c_export && !c_symbols.insert(function.name.text.as_str()) {
            return Err(Diagnostic::new(
                function.name.span.clone(),
                format!("duplicate C export `{}`", function.name.text),
            )
            .in_file(file));
        }
    }
    let mut c_imports = Vec::new();
    for (file, source) in sources.files.iter().enumerate() {
        for item in &source.c_imports {
            let name = &item.name;
            let error = |message| Diagnostic::new(name.span.clone(), message).in_file(file);
            if signatures[file].contains_key(name.text.as_str()) {
                return Err(error(format!("duplicate value item `{}`", name.text)));
            }
            if !c_symbols.insert(name.text.as_str()) {
                return Err(error(format!("duplicate C symbol `{}`", name.text)));
            }
            let (params, result) = c_signature(name, &item.params, &item.result, "import")
                .map_err(|error| error.in_file(file))?;
            let callee = Callee::CImport(c_imports.len());
            signatures[file].insert(
                &name.text,
                Signature {
                    callee,
                    public: item.public,
                    params: params.clone(),
                    result,
                },
            );
            c_imports.push(CImport {
                symbol: name.text.clone(),
                params,
                result,
            });
        }
    }
    let mut constants = Vec::with_capacity(sources.files.len());
    for (file, source) in sources.files.iter().enumerate() {
        let mut table = HashMap::new();
        for decl in &source.constants {
            let name = decl.name.text.as_str();
            if table.contains_key(name) || signatures[file].contains_key(name) {
                return Err(Diagnostic::new(
                    decl.name.span.clone(),
                    format!("duplicate value item `{name}`"),
                )
                .in_file(file));
            }
            table.insert(
                name,
                check_constant(decl).map_err(|error| error.in_file(file))?,
            );
        }
        constants.push(table);
    }
    let (mut functions, calls): (Vec<_>, Vec<_>) = items
        .clone()
        .map(|(file, function)| {
            check_body(sources, &signatures, &constants, file, function)
                .map_err(|error| error.in_file(file))
        })
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .unzip();
    infer_purity(&mut functions, &calls);
    for (id, (file, function)) in items.enumerate() {
        let checker = Checker {
            signatures: &signatures,
            constants: &constants,
            sources,
            file,
            scopes: Vec::new(),
            result: functions[id].result,
            locals: Vec::new(),
            next_loan: 0,
            in_unsafe: false,
            pure: true,
            calls: Vec::new(),
        };
        let contract = contracts::resolve(
            id,
            function,
            &functions[id],
            &functions,
            |term| checker.constant_operand(term),
            |path, span| Ok(checker.resolve_call(path, span)?.callee),
        )
        .map_err(|error| error.in_file(file))?;
        functions[id].contract = contract;
    }
    Ok(Module {
        functions,
        c_imports,
        main,
    })
}

fn infer_purity(functions: &mut [Function], calls: &[Vec<usize>]) {
    let mut callers = vec![Vec::new(); functions.len()];
    for (caller, callees) in calls.iter().enumerate() {
        for &callee in callees {
            callers[callee].push(caller);
        }
    }
    let mut impure: Vec<_> = (0..functions.len())
        .filter(|&id| !functions[id].pure)
        .collect();
    while let Some(callee) = impure.pop() {
        for &caller in &callers[callee] {
            if functions[caller].pure {
                functions[caller].pure = false;
                impure.push(caller);
            }
        }
    }
}

fn c_signature(
    name: &ast::Name,
    params: &[(ast::Name, ast::TypeSyntax)],
    result: &ast::TypeSyntax,
    direction: &str,
) -> Result<(Vec<Ty>, Ty), Diagnostic> {
    if name.text == "main" || name.text.starts_with('_') {
        return Err(Diagnostic::new(
            name.span.clone(),
            format!("reserved C {direction} name `{}`", name.text),
        ));
    }
    if !name.text.is_ascii() {
        return Err(Diagnostic::new(
            name.span.clone(),
            format!("C {direction} names must be ASCII"),
        ));
    }
    let mut seen = HashSet::new();
    let params = params
        .iter()
        .map(|(name, ty)| {
            if !seen.insert(name.text.as_str()) {
                return Err(Diagnostic::new(
                    name.span.clone(),
                    format!("duplicate parameter `{}`", name.text),
                ));
            }
            let ty = resolve_type(ty)?;
            if ty != Ty::I32 {
                return Err(Diagnostic::new(
                    name.span.clone(),
                    format!("C {direction}s only support i32 parameters"),
                ));
            }
            Ok(ty)
        })
        .collect::<Result<Vec<_>, _>>()?;
    let ty = resolve_type(result)?;
    if !matches!(ty, Ty::Unit | Ty::I32) {
        let ast::TypeSyntax::Named(result) = result else {
            unreachable!()
        };
        return Err(Diagnostic::new(
            result.span.clone(),
            format!("C {direction}s only support i32 or () results"),
        ));
    }
    Ok((params, ty))
}

fn signature(
    id: usize,
    function: &ast::Function,
    root: bool,
    rust: bool,
) -> Result<Signature, Diagnostic> {
    let callee = Callee::Defined(id);
    if function.c_export {
        let (params, result) =
            c_signature(&function.name, &function.params, &function.result, "export")?;
        if let Some(clause) = function.requires.first() {
            return Err(Diagnostic::new(
                clause.span.clone(),
                "C exports cannot have `requires` clauses",
            ));
        }
        return Ok(Signature {
            callee,
            params,
            result,
            public: function.public,
        });
    }
    let params = function
        .params
        .iter()
        .map(|(name, ty)| {
            let ty = resolve_type(ty)?;
            if ty == Ty::Unit {
                return Err(Diagnostic::new(
                    name.span.clone(),
                    "unit parameters are not supported yet",
                ));
            }
            Ok(ty)
        })
        .collect::<Result<Vec<_>, _>>()?;
    let result = resolve_type(&function.result)?;
    let name = &function.name;
    if root && name.text == "main" {
        if !params.is_empty()
            || !matches!(result, Ty::Unit | Ty::I32)
            || (rust && result != Ty::Unit)
        {
            let expected = if rust {
                "expected `fn main()`"
            } else {
                "expected `fn main()` or `fn main() -> i32`"
            };
            return Err(Diagnostic::new(
                name.span.clone(),
                format!("invalid entry point: {expected}"),
            ));
        }
    }
    Ok(Signature {
        callee,
        params,
        result,
        public: function.public,
    })
}

fn check_body<'a>(
    sources: &Sources,
    signatures: &[HashMap<&'a str, Signature>],
    constants: &[HashMap<&'a str, Constant>],
    file: usize,
    function: &'a ast::Function,
) -> Result<(Function, Vec<usize>), Diagnostic> {
    let signature = &signatures[file][function.name.text.as_str()];
    let mut params = HashMap::new();
    for (index, ((name, _), &ty)) in function.params.iter().zip(&signature.params).enumerate() {
        check_binding_name(sources.files[file].rust, &constants[file], name)?;
        if params
            .insert(name.text.as_str(), (Binding::Parameter(index), ty))
            .is_some()
        {
            return Err(Diagnostic::new(
                name.span.clone(),
                format!("duplicate parameter `{}`", name.text),
            ));
        }
    }
    let mut checker = Checker {
        signatures,
        constants,
        sources,
        file,
        scopes: vec![params],
        result: signature.result,
        locals: Vec::new(),
        next_loan: 0,
        in_unsafe: false,
        pure: true,
        calls: Vec::new(),
    };
    let body = checker.block(&function.body)?;
    expect_type(signature.result, body.ty, block_value_span(&function.body))?;
    Ok((
        Function {
            name: sources.qualify(file, &function.name.text),
            file,
            c_export: function.c_export.then(|| function.name.text.clone()),
            pure: checker.pure,
            has_requires: !function.requires.is_empty(),
            params: signature.params.clone(),
            result: signature.result,
            contract: Contract::default(),
            locals: checker.locals,
            body,
        },
        checker.calls,
    ))
}

fn resolve_type(ty: &ast::TypeSyntax) -> Result<Ty, Diagnostic> {
    match ty {
        ast::TypeSyntax::Unit => Ok(Ty::Unit),
        ast::TypeSyntax::Named(name) => match name.text.as_str() {
            "bool" => Ok(Ty::Bool),
            "i8" => Ok(Ty::I8),
            "i16" => Ok(Ty::I16),
            "i32" => Ok(Ty::I32),
            "i64" => Ok(Ty::I64),
            "i128" => Ok(Ty::I128),
            "u8" => Ok(Ty::U8),
            "u16" => Ok(Ty::U16),
            "u32" => Ok(Ty::U32),
            "u64" => Ok(Ty::U64),
            "u128" => Ok(Ty::U128),
            "f32" => Ok(Ty::F32),
            "f64" => Ok(Ty::F64),
            _ => Err(Diagnostic::new(
                name.span.clone(),
                format!("unsupported type `{}`", name.text),
            )),
        },
    }
}

fn expect_type(expected: Ty, found: Ty, span: &ast::Span) -> Result<(), Diagnostic> {
    if expected == found || found == Ty::Never {
        Ok(())
    } else {
        Err(Diagnostic::new(
            span.clone(),
            format!("expected {}, found {}", expected.name(), found.name()),
        ))
    }
}

fn block_value_span(block: &ast::Block) -> &ast::Span {
    block.tail.as_ref().map_or(&block.span, |value| &value.span)
}

fn check_binding_name(
    rust: bool,
    constants: &HashMap<&str, Constant>,
    name: &ast::Name,
) -> Result<(), Diagnostic> {
    if rust && constants.contains_key(name.text.as_str()) {
        return Err(Diagnostic::new(
            name.span.clone(),
            format!(
                "constant patterns and bindings shadowing constant `{}` are unsupported in Rust source",
                name.text
            ),
        ));
    }
    Ok(())
}

#[derive(Clone, Copy, Debug)]
enum Binding {
    Parameter(usize),
    Place(PlaceId),
    Borrowed(PlaceId, Loan),
}

struct Checker<'a, 'program> {
    signatures: &'program [HashMap<&'a str, Signature>],
    constants: &'program [HashMap<&'a str, Constant>],
    sources: &'program Sources,
    file: usize,
    scopes: Vec<HashMap<&'a str, (Binding, Ty)>>,
    result: Ty,
    locals: Vec<Local>,
    next_loan: usize,
    in_unsafe: bool,
    pure: bool,
    calls: Vec<usize>,
}

impl<'a, 'program> Checker<'a, 'program> {
    fn resolve_call(
        &self,
        path: &ast::ItemPath,
        span: &ast::Span,
    ) -> Result<&'program Signature, Diagnostic> {
        let (owner, function) = self.sources.resolve_item_path(self.file, path, span)?;
        if !path.qualified && self.lookup(&function.text).is_some() {
            return Err(Diagnostic::new(
                function.span.clone(),
                format!("binding `{}` is not callable", function.text),
            ));
        }
        let signature = self.signatures[owner]
            .get(function.text.as_str())
            .ok_or_else(|| {
                Diagnostic::new(
                    function.span.clone(),
                    format!(
                        "unknown function `{}`",
                        self.sources.qualify(owner, &function.text)
                    ),
                )
            })?;
        if !self.sources.visible(signature.public, owner, self.file) {
            return Err(Diagnostic::new(
                function.span.clone(),
                format!(
                    "function `{}` is private",
                    self.sources.qualify(owner, &function.text)
                ),
            ));
        }
        Ok(signature)
    }

    fn constant_operand(&self, term: &ast::Expr) -> Result<Option<Scalar>, Diagnostic> {
        match &term.kind {
            ast::ExprKind::Local(name) => Ok(self.constants[self.file]
                .get(name.text.as_str())
                .map(|decl| decl.value)),
            ast::ExprKind::Item(path) => {
                let (owner, name) = self
                    .sources
                    .resolve_item_path(self.file, path, &term.span)?;
                let qualified = || self.sources.qualify(owner, &name.text);
                let constant = self.constants[owner]
                    .get(name.text.as_str())
                    .ok_or_else(|| {
                        Diagnostic::new(
                            name.span.clone(),
                            format!("unknown constant `{}`", qualified()),
                        )
                    })?;
                if !self.sources.visible(constant.public, owner, self.file) {
                    return Err(Diagnostic::new(
                        name.span.clone(),
                        format!("constant `{}` is private", qualified()),
                    ));
                }
                Ok(Some(constant.value))
            }
            _ => Scalar::from_literal(term),
        }
    }

    fn block(&mut self, input: &'a ast::Block) -> Result<Block, Diagnostic> {
        self.scopes.push(HashMap::new());
        let mut statements = Vec::new();
        for statement in &input.statements {
            match statement {
                ast::Statement::Let {
                    name,
                    mutable,
                    ty,
                    init,
                } => {
                    check_binding_name(
                        self.sources.files[self.file].rust,
                        &self.constants[self.file],
                        name,
                    )?;
                    if let Some(ast::Expr {
                        kind:
                            ast::ExprKind::Borrow {
                                target,
                                kind,
                                through_loan,
                            },
                        span,
                    }) = init
                    {
                        if *mutable || ty.is_some() {
                            return Err(Diagnostic::new(
                                name.span.clone(),
                                "a local borrow needs an immutable binding with inferred type",
                            ));
                        }
                        let (source, ty) =
                            self.borrow_source(target, span, *kind, *through_loan)?;
                        let loan = Loan {
                            id: self.next_loan,
                            kind: *kind,
                        };
                        self.next_loan += 1;
                        self.scopes
                            .last_mut()
                            .unwrap()
                            .insert(&name.text, (Binding::Borrowed(source.place, loan), ty));
                        statements.push(Statement::Borrow(source, loan, span.clone()));
                        continue;
                    }
                    let value = init.as_ref().map(|init| self.expr(init)).transpose()?;
                    let ty = match (ty, &value) {
                        (Some(ty), _) => resolve_type(ty)?,
                        (None, Some(value)) => value.ty,
                        (None, None) => unreachable!("parser requires a type or initializer"),
                    };
                    let id = PlaceId(self.locals.len());
                    self.locals.push(Local {
                        name: name.text.clone(),
                        ty,
                        mutable: *mutable,
                    });
                    self.scopes
                        .last_mut()
                        .unwrap()
                        .insert(&name.text, (Binding::Place(id), ty));
                    if let (Some(init), Some(value)) = (init, value) {
                        expect_type(ty, value.ty, &init.span)?;
                        statements.push(Statement::Store(
                            Access::direct(id),
                            value,
                            name.span.clone(),
                        ));
                    }
                }
                ast::Statement::Assign(target, rhs) => {
                    let (access, ty) = self.assignment_target(target)?;
                    let value = self.expr(rhs)?;
                    expect_type(ty, value.ty, &rhs.span)?;
                    statements.push(Statement::Store(access, value, target.span.clone()));
                }
                ast::Statement::Effect { value, semicolon } => {
                    let expression = self.expr(value)?;
                    if !semicolon {
                        expect_type(Ty::Unit, expression.ty, &value.span)?;
                    }
                    statements.push(Statement::Effect(expression));
                }
            }
        }
        let tail = input
            .tail
            .as_ref()
            .map(|expr| self.expr(expr).map(Box::new))
            .transpose()?;
        self.scopes.pop();
        let diverges = statements.iter().any(|statement| match statement {
            Statement::Store(_, value, _) | Statement::Effect(value) => value.ty == Ty::Never,
            Statement::Borrow(..) => false,
        });
        let ty = if diverges {
            Ty::Never
        } else {
            tail.as_ref().map_or(Ty::Unit, |expr| expr.ty)
        };
        Ok(Block {
            statements,
            tail,
            ty,
        })
    }

    fn lookup(&self, name: &str) -> Option<(Binding, Ty)> {
        self.scopes
            .iter()
            .rev()
            .find_map(|scope| scope.get(name).copied())
    }

    fn resolve_binding(&self, name: &ast::Name) -> Result<(Binding, Ty), Diagnostic> {
        self.lookup(&name.text).ok_or_else(|| {
            let message = if self.constants[self.file].contains_key(name.text.as_str()) {
                format!("cannot assign to constant `{}`", name.text)
            } else {
                format!("unknown binding `{}`", name.text)
            };
            Diagnostic::new(name.span.clone(), message)
        })
    }

    fn borrow_source(
        &self,
        name: &ast::Name,
        span: &ast::Span,
        kind: BorrowKind,
        through_loan: bool,
    ) -> Result<(Access, Ty), Diagnostic> {
        if through_loan {
            let (access, ty) = self.dereference(name, span)?;
            if !matches!(
                access.loan,
                Some(Loan {
                    kind: BorrowKind::Mutable,
                    ..
                })
            ) {
                return Err(Diagnostic::new(
                    span.clone(),
                    "reborrow requires a mutable parent loan",
                ));
            }
            return Ok((access, ty));
        }
        let Some((Binding::Place(place), ty)) = self.lookup(&name.text) else {
            return Err(Diagnostic::new(span.clone(), "a borrow requires a local"));
        };
        if !ty.is_borrowable_scalar() {
            return Err(Diagnostic::new(
                span.clone(),
                "a borrow requires a scalar local",
            ));
        }
        if kind == BorrowKind::Mutable && !self.locals[place.0].mutable {
            return Err(Diagnostic::new(
                span.clone(),
                format!("cannot mutably borrow immutable binding `{}`", name.text),
            ));
        }
        Ok((Access::direct(place), ty))
    }

    fn dereference(&self, name: &ast::Name, span: &ast::Span) -> Result<(Access, Ty), Diagnostic> {
        let Some((Binding::Borrowed(place, loan), ty)) = self.lookup(&name.text) else {
            return Err(Diagnostic::new(
                span.clone(),
                "dereference requires a local borrow binding",
            ));
        };
        Ok((
            Access {
                place,
                loan: Some(loan),
            },
            ty,
        ))
    }

    fn assignment_target(&self, target: &ast::Expr) -> Result<(Access, Ty), Diagnostic> {
        match &target.kind {
            ast::ExprKind::Local(name) => {
                let (binding, ty) = self.resolve_binding(name)?;
                let kind = match binding {
                    Binding::Place(place) => return Ok((Access::direct(place), ty)),
                    Binding::Parameter(_) => "parameter",
                    Binding::Borrowed(..) => "borrow binding",
                };
                Err(Diagnostic::new(
                    name.span.clone(),
                    format!("cannot assign to {kind} `{}`", name.text),
                ))
            }
            ast::ExprKind::Deref(name) => {
                let (access, ty) = self.dereference(name, &target.span)?;
                if matches!(
                    access.loan,
                    Some(Loan {
                        kind: BorrowKind::Shared,
                        ..
                    })
                ) {
                    return Err(Diagnostic::new(
                        target.span.clone(),
                        format!("cannot assign through shared borrow `{}`", name.text),
                    ));
                }
                Ok((access, ty))
            }
            _ => unreachable!("parser checks assignment target"),
        }
    }

    fn check_match(
        &mut self,
        subject: &'a ast::Expr,
        arms: &'a [ast::MatchArm],
        span: &ast::Span,
    ) -> Result<Expr, Diagnostic> {
        let value = self.expr(subject)?;
        if !matches!(value.ty, Ty::I32 | Ty::Bool) {
            return Err(Diagnostic::new(
                subject.span.clone(),
                "match subjects must be `i32` or `bool`",
            ));
        }

        let mut seen = HashSet::new();
        let mut cases = Vec::new();
        let mut fallback = None;
        let mut result_ty = None;
        for arm in arms {
            if fallback.is_some() {
                return Err(Diagnostic::new(
                    arm.span.clone(),
                    "unreachable arm after an exhaustive match",
                ));
            }
            let literal = match arm.pattern {
                ast::Pattern::Wildcard => None,
                ast::Pattern::Bool(b) => {
                    expect_type(value.ty, Ty::Bool, &arm.span)?;
                    Some(MatchLiteral::Bool(b))
                }
                ast::Pattern::Integer(n) => {
                    expect_type(value.ty, Ty::I32, &arm.span)?;
                    let n = i32::try_from(n).map_err(|_| {
                        Diagnostic::new(arm.span.clone(), "integer pattern does not fit i32")
                    })?;
                    Some(MatchLiteral::I32(n))
                }
            };
            if let Some(literal) = literal
                && !seen.insert(literal)
            {
                return Err(Diagnostic::new(arm.span.clone(), "duplicate match pattern"));
            }
            let body = self.expr(&arm.body)?;
            if body.ty != Ty::Never {
                expect_type(*result_ty.get_or_insert(body.ty), body.ty, &arm.body.span)?;
            }
            match literal {
                Some(literal) if value.ty == Ty::I32 || seen.len() < 2 => {
                    cases.push((literal, body))
                }
                _ => fallback = Some(Box::new(body)),
            }
        }
        let fallback = fallback.ok_or_else(|| {
            Diagnostic::new(
                span.clone(),
                if value.ty == Ty::Bool {
                    "non-exhaustive match: cover `true` and `false` or add a final `_` arm"
                } else {
                    "non-exhaustive match: add a final `_` arm"
                },
            )
        })?;
        Ok(Expr {
            ty: result_ty.unwrap_or(Ty::Never),
            kind: ExprKind::Match {
                subject: Box::new(value),
                cases,
                fallback,
            },
        })
    }

    fn expr(&mut self, input: &'a ast::Expr) -> Result<Expr, Diagnostic> {
        use ast::ExprKind as A;
        let (kind, ty) = match &input.kind {
            A::Unit => (ExprKind::Unit, Ty::Unit),
            A::Integer { .. } | A::Float(_) | A::Bool(_) | A::Item(_) => {
                return Ok(self
                    .constant_operand(input)?
                    .expect("literal or resolved constant")
                    .expression());
            }
            A::Local(name) => {
                let Some((binding, ty)) = self.lookup(&name.text) else {
                    return self
                        .constant_operand(input)?
                        .map(Scalar::expression)
                        .ok_or_else(|| {
                            Diagnostic::new(
                                name.span.clone(),
                                format!("unknown binding `{}`", name.text),
                            )
                        });
                };
                let kind = match binding {
                    Binding::Parameter(id) => ExprKind::Parameter(id),
                    Binding::Place(id) => ExprKind::Load(Access::direct(id), name.span.clone()),
                    Binding::Borrowed(..) => {
                        return Err(Diagnostic::new(
                            input.span.clone(),
                            "a local borrow can only be used through dereference",
                        ));
                    }
                };
                (kind, ty)
            }
            A::Borrow { .. } => {
                return Err(Diagnostic::new(
                    input.span.clone(),
                    "a borrow must initialize a local binding",
                ));
            }
            A::Deref(name) => {
                let (access, ty) = self.dereference(name, &input.span)?;
                (ExprKind::Load(access, input.span.clone()), ty)
            }
            A::Call(path, args) => {
                let signature = self.resolve_call(path, &input.span)?;
                if matches!(signature.callee, Callee::CImport(_)) && !self.in_unsafe {
                    return Err(Diagnostic::new(
                        input.span.clone(),
                        "calling a C import requires an `unsafe` block",
                    ));
                }
                if signature.params.len() != args.len() {
                    return Err(Diagnostic::new(
                        input.span.clone(),
                        format!(
                            "expected {} arguments, found {}",
                            signature.params.len(),
                            args.len()
                        ),
                    ));
                }
                let mut checked = Vec::new();
                for (&param, arg) in signature.params.iter().zip(args) {
                    let value = self.expr(arg)?;
                    expect_type(param, value.ty, &arg.span)?;
                    checked.push(value);
                }
                match signature.callee {
                    Callee::Defined(id) => self.calls.push(id),
                    Callee::CImport(_) => self.pure = false,
                }
                let ty = if checked.iter().any(|arg| arg.ty == Ty::Never) {
                    Ty::Never
                } else {
                    signature.result
                };
                (
                    ExprKind::Call(signature.callee, checked, input.span.clone()),
                    ty,
                )
            }
            A::Return(value) => {
                let operand = match value {
                    Some(expr) => self.expr(expr)?,
                    None => Expr {
                        kind: ExprKind::Unit,
                        ty: Ty::Unit,
                    },
                };
                let span = value.as_ref().map_or(&input.span, |expr| &expr.span);
                expect_type(self.result, operand.ty, span)?;
                (
                    ExprKind::Return(Box::new(operand), input.span.clone()),
                    Ty::Never,
                )
            }
            A::Block(input) => {
                let block = self.block(input)?;
                let ty = block.ty;
                (ExprKind::Block(block), ty)
            }
            A::Unsafe(input) => {
                self.pure = false;
                let outer = std::mem::replace(&mut self.in_unsafe, true);
                let block = self.block(input);
                self.in_unsafe = outer;
                let block = block?;
                let ty = block.ty;
                (ExprKind::Block(block), ty)
            }
            A::If(cond, then, otherwise) => {
                let test = self.expr(cond)?;
                expect_type(Ty::Bool, test.ty, &cond.span)?;
                let then = self.block(then)?;
                let other = self.block(otherwise)?;
                let ty = if then.ty == Ty::Never {
                    other.ty
                } else {
                    expect_type(then.ty, other.ty, block_value_span(otherwise))?;
                    then.ty
                };
                let ty = if test.ty == Ty::Never { Ty::Never } else { ty };
                (ExprKind::If(Box::new(test), then, other), ty)
            }
            A::Match(subject, arms) => return self.check_match(subject, arms, &input.span),
            A::Logical(op, values) => {
                let mut operands = Vec::with_capacity(values.len());
                for value in values {
                    let operand = self.expr(value)?;
                    expect_type(Ty::Bool, operand.ty, &value.span)?;
                    operands.push(operand);
                }
                let ty = if operands[0].ty == Ty::Never {
                    Ty::Never
                } else {
                    Ty::Bool
                };
                (ExprKind::Logical(*op, operands), ty)
            }
            A::Compare(op, lhs, rhs) => {
                let left = self.expr(lhs)?;
                let right = self.expr(rhs)?;
                let operand_ty = if left.ty == Ty::Never {
                    right.ty
                } else {
                    left.ty
                };
                if operand_ty == Ty::Unit
                    || (operand_ty == Ty::Bool && !matches!(op, Comparison::Eq | Comparison::Ne))
                {
                    return Err(Diagnostic::new(
                        lhs.span.clone(),
                        "invalid operand type for comparison",
                    ));
                }
                expect_type(operand_ty, right.ty, &rhs.span)?;
                let ty = if left.ty == Ty::Never || right.ty == Ty::Never {
                    Ty::Never
                } else {
                    Ty::Bool
                };
                (ExprKind::Compare(*op, Box::new(left), Box::new(right)), ty)
            }
            A::UnaryMinus(expr) => {
                let operand = self.expr(expr)?;
                if !matches!(operand.ty, Ty::I32 | Ty::F32 | Ty::Never) {
                    return Err(Diagnostic::new(
                        expr.span.clone(),
                        "unary minus requires an `i32` or `f32` operand",
                    ));
                }
                let ty = if operand.ty == Ty::Never {
                    Ty::Never
                } else {
                    operand.ty
                };
                (
                    ExprKind::UnaryMinus(Box::new(operand), input.span.clone()),
                    ty,
                )
            }
            A::UnaryNot(expr) => {
                let operand = self.expr(expr)?;
                expect_type(Ty::Bool, operand.ty, &expr.span)?;
                let ty = if operand.ty == Ty::Never {
                    Ty::Never
                } else {
                    Ty::Bool
                };
                (
                    ExprKind::UnaryNot(Box::new(operand), input.span.clone()),
                    ty,
                )
            }
            A::UnaryBitNot(expr) => {
                let operand = self.expr(expr)?;
                expect_type(Ty::I32, operand.ty, &expr.span)?;
                let ty = if operand.ty == Ty::Never {
                    Ty::Never
                } else {
                    Ty::I32
                };
                (
                    ExprKind::UnaryBitNot(Box::new(operand), input.span.clone()),
                    ty,
                )
            }
            A::Struct(qualified, fields) => {
                let struct_decl = self.constants[self.file]
                    .get(qualified.text.as_str())
                    .ok_or_else(|| {
                        Diagnostic::new(
                            qualified.span.clone(),
                            format!("unknown struct `{}`", qualified.text),
                        )
                    })?;
                let mut checked = HashMap::new();
                for (field, value) in fields {
                    let field_ty =
                        struct_decl.fields.get(field.text.as_str()).ok_or_else(|| {
                            Diagnostic::new(
                                field.span.clone(),
                                format!(
                                    "struct `{}` has no field `{}`",
                                    qualified.text, field.text
                                ),
                            )
                        })?;
                    let value = self.expr(value)?;
                    expect_type(*field_ty, value.ty, &value.span)?;
                    if checked.insert(field.text.as_str(), value).is_some() {
                        return Err(Diagnostic::new(
                            field.span.clone(),
                            format!("duplicate field `{}`", field.text),
                        ));
                    }
                }
                for (field, _) in &struct_decl.fields {
                    if !checked.contains_key(field.as_str()) {
                        return Err(Diagnostic::new(
                            qualified.span.clone(),
                            format!("missing field `{}`", field),
                        ));
                    }
                }
                (
                    ExprKind::Struct(qualified.clone(), checked),
                    Ty::Struct(qualified.clone()),
                )
            }
            A::Field(qualified, field) => {
                let struct_decl =
                    self.constants[owner]
                        .get(name.text.as_str())
                        .ok_or_else(|| {
                            Diagnostic::new(
                                name.span.clone(),
                                format!("unknown struct `{}`", qualified),
                            )
                        })?;
                let field_ty = struct_decl.fields.get(field.text.as_str()).ok_or_else(|| {
                    Diagnostic::new(
                        field.span.clone(),
                        format!("struct `{}` has no field `{}`", qualified, field.text),
                    )
                })?;
                (ExprKind::Field(qualified, field), *field_ty)
            }
            A::Cast(lhs, rhs) => {
                let left = self.expr(lhs)?;
                let right = match rhs {
                    ast::TypeSyntax::Unit => Expr {
                        kind: ExprKind::Unit,
                        ty: Ty::Unit,
                    },
                    ast::TypeSyntax::Named(name) => {
                        let ty = resolve_type(rhs)?;
                        Expr {
                            kind: ExprKind::Type(ty),
                            ty,
                        }
                    }
                };
                if !matches!(left.ty, Ty::I32 | Ty::F32 | Ty::Never)
                    || !matches!(right.ty, Ty::I32 | Ty::F32 | Ty::Never)
                {
                    return Err(Diagnostic::new(
                        input.span.clone(),
                        "cast requires an `i32` or `f32` operand and an `i32` or `f32` target type",
                    ));
                }
                let ty = if left.ty == Ty::Never || right.ty == Ty::Never {
                    Ty::Never
                } else {
                    right.ty
                };
                (
                    ExprKind::Cast(Box::new(left), Box::new(right), input.span.clone()),
                    ty,
                )
            }
            A::Index(lhs, rhs) => {
                let left = self.expr(lhs)?;
                let right = self.expr(rhs)?;
                expect_type(Ty::I32, right.ty, &rhs.span)?;
                let ty = if left.ty == Ty::Never || right.ty == Ty::Never {
                    Ty::Never
                } else {
                    left.ty
                };
                (
                    ExprKind::Index(Box::new(left), Box::new(right), input.span.clone()),
                    ty,
                )
            }
            A::EnumVariant(path, variant, payload) => {
                let signature = self.resolve_call(path, &input.span)?;
                if signature.params.len() > 1 {
                    return Err(Diagnostic::new(
                        input.span.clone(),
                        "enum variants can have at most one payload",
                    ));
                }
                let payload_ty = signature.params.get(0).copied().unwrap_or(Ty::Unit);
                let payload_expr = match (payload, payload_ty) {
                    (Some(expr), Ty::Unit) => {
                        return Err(Diagnostic::new(
                            expr.span.clone(),
                            "enum variant has no payload",
                        ));
                    }
                    (None, Ty::Unit) => None,
                    (Some(expr), _) => {
                        let value = self.expr(expr)?;
                        expect_type(payload_ty, value.ty, &expr.span)?;
                        Some(Box::new(value))
                    }
                    (None, _) => {
                        return Err(Diagnostic::new(
                            input.span.clone(),
                            "enum variant requires a payload",
                        ));
                    }
                };
                let ty = if payload_expr
                    .as_ref()
                    .map_or(false, |expr| expr.ty == Ty::Never)
                {
                    Ty::Never
                } else {
                    signature.result
                };
                (
                    ExprKind::EnumVariant(path.clone(), variant.clone(), payload_expr),
                    ty,
                )
            }
            A::Divide(lhs, rhs) => {
                let left = self.expr(lhs)?;
                let right = self.expr(rhs)?;
                let operand_ty = if left.ty == Ty::Never {
                    right.ty
                } else {
                    left.ty
                };
                if !matches!(operand_ty, Ty::I32 | Ty::F32 | Ty::Never) {
                    return Err(Diagnostic::new(
                        input.span.clone(),
                        "division requires two `i32` or two `f32` operands",
                    ));
                }
                expect_type(operand_ty, right.ty, &rhs.span)?;
                let ty = if left.ty == Ty::Never || right.ty == Ty::Never {
                    Ty::Never
                } else {
                    operand_ty
                };
                (
                    ExprKind::Divide(Box::new(left), Box::new(right), input.span.clone()),
                    ty,
                )
            }
        };
        Ok(Expr { kind, ty })
    }
}
