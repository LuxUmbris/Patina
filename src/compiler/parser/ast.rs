use std::ops::Range;

pub(crate) type Span = Range<usize>;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Comparison {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

#[derive(Clone)]
pub(crate) struct Name {
    pub text: String,
    pub span: Span,
}

pub(crate) enum TypeSyntax {
    Unit,
    Named(Name),
}

pub(crate) struct Function {
    pub name: Name,
    pub public: bool,
    pub c_export: bool,
    pub params: Vec<(Name, TypeSyntax)>,
    pub result: TypeSyntax,
    pub result_name: Option<Name>,
    pub requires: Vec<Expr>,
    pub ensures: Vec<Expr>,
    pub body: Block,
}

#[derive(Default)]
pub(crate) struct File {
    pub functions: Vec<Function>,
    pub c_imports: Vec<CImport>,
    pub modules: Vec<ModuleDecl>,
    pub constants: Vec<ConstDecl>,
}

pub(crate) struct CImport {
    pub name: Name,
    pub public: bool,
    pub params: Vec<(Name, TypeSyntax)>,
    pub result: TypeSyntax,
}

pub(crate) struct ConstDecl {
    pub name: Name,
    pub public: bool,
    pub ty: TypeSyntax,
    pub init: Expr,
}

pub(crate) struct ModuleDecl {
    pub name: Name,
    pub public: bool,
}

pub(crate) enum PathRoot {
    Relative,
    Package,
    Parent(usize),
}

pub(crate) struct ItemPath {
    pub root: PathRoot,
    pub qualified: bool,
    pub segments: Vec<Name>,
}

pub(crate) struct Block {
    pub statements: Vec<Statement>,
    pub tail: Option<Box<Expr>>,
    pub span: Span,
}

pub(crate) enum Statement {
    Let {
        name: Name,
        mutable: bool,
        ty: Option<TypeSyntax>,
        init: Option<Expr>,
    },
    Assign(Expr, Expr),
    Effect {
        value: Expr,
        semicolon: bool,
    },
}

pub(crate) struct Expr {
    pub kind: ExprKind,
    pub span: Span,
}

pub(crate) enum ExprKind {
    Unit,
    Integer {
        value: i128,
        suffixed: bool,
    },
    Float(f32),
    Bool(bool),
    Local(Name),
    Borrow {
        target: Name,
        kind: BorrowKind,
        through_loan: bool,
    },
    Deref(Name),
    Item(ItemPath),
    Call(ItemPath, Vec<Expr>),
    Return(Option<Box<Expr>>),
    Block(Block),
    Unsafe(Block),
    If(Box<Expr>, Block, Block),
    Match(Box<Expr>, Vec<MatchArm>),
    Logical(Logical, Vec<Expr>),
    Compare(Comparison, Box<Expr>, Box<Expr>),
    Divide(Box<Expr>, Box<Expr>),
    Struct(ItemPath, Vec<(Name, Expr)>),
    Field(Box<Expr>, Name),
    Index(Box<Expr>, Box<Expr>),
    Cast(Box<Expr>, TypeSyntax),
    UnaryMinus(Box<Expr>),
    UnaryNot(Box<Expr>),
    UnaryBitNot(Box<Expr>),
    EnumVariant(ItemPath, Name, Option<Box<Expr>>),
}

#[derive(Clone, Copy)]
pub(crate) enum Logical {
    And,
    Or,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum BorrowKind {
    Shared,
    Mutable,
}

pub(crate) struct MatchArm {
    pub pattern: Pattern,
    pub span: Span,
    pub body: Expr,
}

pub(crate) enum Pattern {
    Wildcard,
    Bool(bool),
    Integer(i128),
}
