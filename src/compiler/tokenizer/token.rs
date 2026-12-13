#[derive(Clone, Debug, PartialEq)]
pub enum Keyword {
    /// declarations
    Fn,
    Requires,
    Ensures,
    Extern,
    Struct,
    Enum,
    Let,
    Mut,
    Const,
    Dyn,
    Trait,
    Impl,
    Pub,
    Static,
    Unsafe,
    Where,
    Mod,

    /// control flow
    If,
    Else,
    While,
    For,
    Break,
    Continue,
    In,
    Match,
    Loop,
    Move,
    Return,

    /// types
    As,
    Ref,
    SelfType,
    Type,
    Newtype,

    /// access
    SelfAccess,
    Payload,
    Super,
    Use,

    /// literals
    True,
    False,

    /// async
    Async,
    Await,

    /// weak
    MacroRules,
    Raw,
    Safe,
    Union,

    /// Reserved Rust spellings (including `gen` in Rust 2024).
    Reserved(String),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Operator {
    /// Arithmetic
    Plus,
    Minus,
    Asterisk,
    Slash,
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
    PlusAssign,
    MinusAssign,
    AsteriskAssign,
    SlashAssign,
    ModAssign,

    /// Bitwise Assignment
    AndAssign,
    OrAssign,
    XorAssign,
    NotAssign,

    LeftShiftAssign,
    RightShiftAssign,

    /// Special/Structure
    PathAccess,
    ErrorProp,
    ExRange,
    InRange,
    FatArrow,
    ThinArrow,
    LegacyInRange,
    Dollar,
    At,
    Wildcard,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Delimiter {
    Octothorp,
    LeftParen,
    RightParen,
    LeftBracket,
    RightBracket,
    LeftBrace,
    RightBrace,
    Semicolon,
    Colon,
    Dot,
    Comma,
}

#[derive(Clone, Debug, PartialEq)]
pub enum TokenType {
    Operator(Operator),
    Keyword(Keyword),
    Delimiter(Delimiter),
    Identifier(String),
    RawIdentifier(String),
    Lifetime(String),
    RawLifetime(String),
    UintLiteral(u128),
    /// The spelling of an integer whose magnitude exceeds u128.
    BigUintLiteral(String),
    IntLiteral(i128),
    FloatLiteral(f64),
    StringLiteral(String),
    CharLiteral(char),
    ByteLiteral(u8),
    ByteStringLiteral(Vec<u8>),
    /// Payload bytes, excluding the implicit terminating NUL.
    CStringLiteral(Vec<u8>),
    DocComment {
        inner: bool,
        text: String,
    },
    Invalid,
}

#[derive(Clone, Debug, PartialEq)]
#[allow(clippy::len_without_is_empty)]
pub struct Token {
    pub tok_type: TokenType,
    pub pos: u64,
    pub length: u64,
    pub suffix: Option<String>,
}

impl Token {
    pub fn kw_op_or_ident(value: &str, pos: u64) -> Self {
        use self::Delimiter::*;
        use self::Keyword::*;
        use self::Operator::*;
        use TokenType::*;

        let tok_type = match value {
            // === Keywords ===
            // Declarations
            "fn" => Keyword(Fn),
            "requires" => Keyword(Requires),
            "ensures" => Keyword(Ensures),
            "extern" => Keyword(Extern),
            "struct" => Keyword(Struct),
            "enum" => Keyword(Enum),
            "let" => Keyword(Let),
            "mut" => Keyword(Mut),
            "const" => Keyword(Const),
            "dyn" => Keyword(Dyn),
            "trait" => Keyword(Trait),
            "impl" => Keyword(Impl),
            "pub" => Keyword(Pub),
            "static" => Keyword(Static),
            "unsafe" => Keyword(Unsafe),
            "where" => Keyword(Where),
            "mod" => Keyword(self::Keyword::Mod),

            // control flow
            "if" => Keyword(If),
            "else" => Keyword(Else),
            "while" => Keyword(While),
            "for" => Keyword(For),
            "break" => Keyword(Break),
            "continue" => Keyword(Continue),
            "in" => Keyword(In),
            "match" => Keyword(Match),
            "loop" => Keyword(Loop),
            "move" => Keyword(Move),
            "return" => Keyword(Return),

            // types
            "as" => Keyword(As),
            "ref" => Keyword(Ref),
            "Self" => Keyword(SelfType),
            "type" => Keyword(Type),
            "newtype" => Keyword(Newtype),

            // Access
            "self" => Keyword(SelfAccess),
            "payload" | "crate" => Keyword(Payload), // crate becomes payload for backwards compat with Rust
            "super" => Keyword(Super),
            "use" => Keyword(Use),

            // literals
            "true" => Keyword(True),
            "false" => Keyword(False),

            // async
            "async" => Keyword(Async),
            "await" => Keyword(Await),

            "abstract" | "become" | "box" | "do" | "final" | "gen" | "macro" | "override"
            | "priv" | "try" | "typeof" | "unsized" | "virtual" | "yield" => {
                Keyword(Reserved(value.into()))
            }
            // Contextual Rust keywords are identifiers until the parser uses them.

            // === Operators ===
            // arithmetic
            "+" => Operator(Plus),
            "-" => Operator(Minus),
            "*" => Operator(Asterisk),
            "/" => Operator(Slash),
            "%" => Operator(self::Operator::Mod),

            // boolean
            "==" => Operator(Equal),
            "!=" => Operator(NotEqual),
            "<" => Operator(LessThan),
            ">" => Operator(GreaterThan),
            "<=" => Operator(LessEqual),
            ">=" => Operator(GreaterEqual),

            // logic
            "&&" => Operator(LogicalAnd),
            "||" => Operator(LogicalOr),
            "!" => Operator(LogicalNot),

            // bitwise
            "&" => Operator(BitwiseAnd),
            "|" => Operator(BitwiseOr),
            "^" => Operator(BitwiseXor),
            "~" => Operator(BitwiseNot),

            "<<" => Operator(LeftShift),
            ">>" => Operator(RightShift),

            // -- assignment --
            "=" => Operator(Assign),

            // arithmetic
            "+=" => Operator(PlusAssign),
            "-=" => Operator(MinusAssign),
            "*=" => Operator(AsteriskAssign),
            "/=" => Operator(SlashAssign),
            "%=" => Operator(ModAssign),

            // bitwise
            "&=" => Operator(AndAssign),
            "|=" => Operator(OrAssign),
            "^=" => Operator(XorAssign),
            "~=" => Operator(NotAssign),

            "<<=" => Operator(LeftShiftAssign),
            ">>=" => Operator(RightShiftAssign),

            // special & structure
            "." => Delimiter(Dot),
            "::" => Operator(PathAccess),
            "?" => Operator(ErrorProp),
            ".." => Operator(ExRange),
            "..=" => Operator(InRange),
            "=>" => Operator(FatArrow),
            "->" => Operator(ThinArrow),
            "..." => Operator(LegacyInRange),
            "$" => Operator(Dollar),
            "@" => Operator(At),
            "_" => Operator(Wildcard),

            "#" => Delimiter(Octothorp),
            "(" => Delimiter(LeftParen),
            ")" => Delimiter(RightParen),
            "[" => Delimiter(LeftBracket),
            "]" => Delimiter(RightBracket),
            "{" => Delimiter(LeftBrace),
            "}" => Delimiter(RightBrace),

            ";" => Delimiter(Semicolon),
            ":" => Delimiter(Colon),
            "," => Delimiter(Comma),

            // === Identifier ===
            _ => Identifier(value.into()),
        };
        Self {
            tok_type,
            pos,
            length: value.len() as u64,
            suffix: None,
        }
    }

    pub fn len(&self) -> u64 {
        self.length
    }
}
