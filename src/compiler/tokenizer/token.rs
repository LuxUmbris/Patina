pub enum Keyword {
    /// Declarations
    Fn,
    Requires,
    Ensures,
    Extern,
    Struct,
    Enum,
    Let,
    Const,
    Dyn,
    Trait,
    Impl,
    Pub,
    Static,
    Unsafe,
    Where,

    /// Control flow
    If,
    Else,
    While,
    For,
    Break,
    Continue,
    In,
    Match,
    Case,
    Loop,
    Move,

    /// Types
    As,
    Ref,
    SelfType,
    Type,
    Newtype,

    /// Access
    SelfAccess,
    Crate,
    Super,
    Use,

    /// Litarals
    True,
    False,

    /// Async
    Async,
    Await,

    /// Weak
    MacroRules,
    Raw,
    Safe,
    Union,
}

pub enum Operator {
    /// Arithmetic
    Add,
    Sub,
    Mul,
    Div,
    Mod,

    /// Boolean
    Equal,
    NotEqual,
    LessThan,
    GreaterThan,
    LessEqual,
    GreaterEqual,

    /// Logic
    LogicalAnd,
    LogicalOr,
    LogicalNot,

    /// Bitwise
    BitwiseAnd,
    BitwiseOr,
    BitwiseXor,
    BitwiseNot,

    LeftShift,
    RightShift,

    /// == Assignment ==
    Assign,

    /// Arithmetic assignment
    AddAssign,
    SubAssign,
    MulAssign,
    DivAssign,

    /// Bitwise Assignment
    AndAssign,
    OrAssign,
    XorAssign,
    NotAssign,

    LeftShiftAssign,
    RightShiftAssign,

    /// Pointer/Reference
    Borrow,
    MutBorrow,
    Deref,

    /// Special/Structure
    MemberAccess,
    PathAccess,
    ErrorProp,
    ExRange,
    InRange,
    FatArrow,
    At,
    Wildcard,
}

pub enum TokenType {
    Operator(Operator),
    Keyword(Keyword),
    Identifier(String),
    UintLiteral(u128),
    IntLiteral(i128),
    FloatLiteral(f64),
    StringLiteral(String),
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Token {
    pub r#type: TokenType,
    pub pos: u64,
}

impl Token {
    pub fn new(value: str) -> Self {
        match value {
            _ => panic!(),
        }
    }
}
