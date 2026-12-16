use std::fmt;

use super::{contracts::Contract, hir, parser::Span};
pub(super) use hir::{Access, BorrowKind, Callee, Comparison, Loan, Local, Ty};

impl fmt::Display for Access {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.loan.is_some() {
            write!(out, "*")?;
        }
        write!(out, "p{}", self.place.0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct ValueId(pub usize);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct BlockId(pub usize);

#[derive(Clone, Debug)]
pub(super) enum Operand {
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
    /// Untyped/unsuffixed integer literal before coercion or type resolution.
    Integer(i128),
    /// SSA/block-parameter value produced earlier in the function.
    Value(ValueId),
}

impl Operand {
    /// Returns the `ValueId` if this operand is a computed/parameter value.
    pub(super) fn as_value(&self) -> Option<ValueId> {
        match *self {
            Self::Value(id) => Some(id),
            _ => None,
        }
    }

    /// Extracts an integer constant value when present, including literals.
    /// Excludes `U128` because values above `i128::MAX` do not fit in `i128`.
    pub(super) fn as_i128(&self) -> Option<i128> {
        match *self {
            Self::I8(v) => Some(v.into()),
            Self::I16(v) => Some(v.into()),
            Self::I32(v) => Some(v.into()),
            Self::I64(v) => Some(v.into()),
            Self::I128(v) | Self::Integer(v) => Some(v),
            Self::U8(v) => Some(v.into()),
            Self::U16(v) => Some(v.into()),
            Self::U32(v) => Some(v.into()),
            Self::U64(v) => Some(v.into()),
            _ => None,
        }
    }
}

impl fmt::Display for Operand {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unit => write!(out, "()"),
            Self::Bool(value) => write!(out, "{value}"),
            Self::I8(value) => write!(out, "{value}i8"),
            Self::I16(value) => write!(out, "{value}i16"),
            Self::I32(value) => write!(out, "{value}"),
            Self::I64(value) => write!(out, "{value}i64"),
            Self::I128(value) => write!(out, "{value}i128"),
            Self::U8(value) => write!(out, "{value}u8"),
            Self::U16(value) => write!(out, "{value}u16"),
            Self::U32(value) => write!(out, "{value}u32"),
            Self::U64(value) => write!(out, "{value}u64"),
            Self::U128(value) => write!(out, "{value}u128"),
            Self::F32(value) => write!(out, "{value:?}f32"),
            Self::F64(value) => write!(out, "{value:?}f64"),
            Self::Integer(value) => write!(out, "{value}"),
            Self::Value(id) => write!(out, "%{}", id.0),
        }
    }
}

#[derive(Debug)]
pub(super) struct Module {
    pub functions: Vec<Function>,
    pub c_imports: Vec<hir::CImport>,
    pub main: Option<usize>,
}

pub(super) struct Function {
    pub name: String,
    pub file: usize,
    pub c_export: Option<String>,
    pub params: Vec<Ty>,
    pub result: Ty,
    pub contract: Contract,
    pub locals: Vec<Local>,
    pub blocks: Vec<Block>,
    pub value_count: usize,
}

#[derive(Debug)]
pub(super) struct Block {
    pub parameter: Option<(ValueId, Ty)>,
    pub instructions: Vec<Instruction>,
    pub terminator: Terminator,
}

pub(super) enum Instruction {
    Load(Option<ValueId>, Access, Span),
    Store(Access, Operand, Span),
    Borrow(Access, Loan, Span),
    EndBorrow(Access, Loan),
    Compare(ValueId, Comparison, Operand, Operand),
    DivideF32(ValueId, Operand, Operand),
    DivideI32(ValueId, Operand, Operand, Span),
    Call(Option<(ValueId, Ty)>, Callee, Vec<Operand>, Span),
}

#[derive(Debug)]
pub(super) enum Terminator {
    Branch(Operand, BlockId, BlockId),
    Goto(BlockId, Operand),
    Return(Operand, Option<Span>),
}

pub(super) fn lower(program: hir::Module) -> Module {
    Module {
        main: program.main,
        c_imports: program.c_imports,
        functions: program.functions.into_iter().map(lower_function).collect(),
    }
}

fn lower_function(function: hir::Function) -> Function {
    let mut builder = Builder {
        blocks: Vec::new(),
        value_count: function.params.len(),
    };
    let mut entry = builder.new_block(None);
    if let Some(result) = builder.block(&function.body, &mut entry) {
        builder.terminate(entry, Terminator::Return(result, None));
    }

    let blocks = builder
        .blocks
        .into_iter()
        .map(|block| Block {
            parameter: block.parameter,
            instructions: block.instructions,
            terminator: block
                .terminator
                .expect("each lowered MIR block must have a terminator")
                .finish(),
        })
        .collect();

    Function {
        name: function.name,
        file: function.file,
        c_export: function.c_export,
        params: function.params,
        result: function.result,
        contract: function.contract,
        locals: function.locals,
        blocks,
        value_count: builder.value_count,
    }
}

#[derive(Default, Debug)]
struct OpenBlock {
    parameter: Option<(ValueId, Ty)>,
    instructions: Vec<Instruction>,
    terminator: Option<OpenTerminator>,
}

#[derive(Debug)]
enum OpenTerminator {
    Complete(Terminator),
    Branch(Operand, [Option<BlockId>; 2]),
}

impl OpenTerminator {
    fn finish(self) -> Terminator {
        match self {
            Self::Complete(terminator) => terminator,
            Self::Branch(condition, [no, yes]) => Terminator::Branch(
                condition,
                yes.expect("true edge must be connected"),
                no.expect("false edge must be connected"),
            ),
        }
    }
}

struct Builder {
    blocks: Vec<OpenBlock>,
    value_count: usize,
}

impl Builder {
    fn new_block(&mut self, parameter: Option<(ValueId, Ty)>) -> BlockId {
        let id = BlockId(self.blocks.len());
        self.blocks.push(OpenBlock {
            parameter,
            ..OpenBlock::default()
        });
        id
    }

    fn emit(&mut self, block: BlockId, inst: Instruction) {
        self.blocks[block.0].instructions.push(inst);
    }

    fn terminate(&mut self, block: BlockId, end: Terminator) {
        let previous = self.blocks[block.0]
            .terminator
            .replace(OpenTerminator::Complete(end));
        debug_assert!(previous.is_none());
    }

    fn value(&mut self) -> ValueId {
        let id = ValueId(self.value_count);
        self.value_count += 1;
        id
    }

    fn block(&mut self, body: &hir::Block, cursor: &mut BlockId) -> Option<Operand> {
        let mut loans = Vec::new();
        for statement in &body.statements {
            match statement {
                hir::Statement::Store(id, expression, span) => {
                    let operand = self.expression(expression, cursor)?;
                    self.emit(*cursor, Instruction::Store(*id, operand, span.clone()));
                }
                hir::Statement::Effect(expression) => {
                    self.expression(expression, cursor)?;
                }
                hir::Statement::Borrow(place, kind, span) => {
                    self.emit(*cursor, Instruction::Borrow(*place, *kind, span.clone()));
                    loans.push((*place, *kind));
                }
            }
        }

        let result = body
            .tail
            .as_ref()
            .map_or(Some(Operand::Unit), |expression| {
                self.expression(expression, cursor)
            })?;

        // A return has no continuation. On fallthrough, end loans after evaluating the tail.
        for (place, kind) in loans.into_iter().rev() {
            self.emit(*cursor, Instruction::EndBorrow(place, kind));
        }

        Some(result)
    }

    fn join(
        &mut self,
        exits: &[(BlockId, Operand)],
        ty: Ty,
        cursor: &mut BlockId,
    ) -> Option<Operand> {
        match exits {
            [] => return None,
            &[(exit, result)] => {
                *cursor = exit;
                return Some(result);
            }
            _ => {}
        }

        // IDs stay topological: only arms that reach the continuation feed its join.
        let parameter = (ty != Ty::Unit).then(|| (self.value(), ty));
        let join = self.new_block(parameter);
        for &(exit, result) in exits {
            self.terminate(exit, Terminator::Goto(join, result));
        }
        *cursor = join;
        Some(parameter.map_or(Operand::Unit, |(id, _)| Operand::Value(id)))
    }

    fn connect(&mut self, edges: Vec<BlockId>, taken: bool) -> Option<BlockId> {
        if edges.is_empty() {
            return None;
        }
        let target = self.new_block(None);
        for from in edges {
            let Some(OpenTerminator::Branch(_, targets)) = &mut self.blocks[from.0].terminator
            else {
                unreachable!("pending edge must come from a conditional branch");
            };
            let previous = targets[usize::from(taken)].replace(target);
            debug_assert!(previous.is_none());
        }
        Some(target)
    }

    fn condition(&mut self, expr: &hir::Expr, mut entry: BlockId) -> [Vec<BlockId>; 2] {
        use hir::{ExprKind, Logical};

        if let ExprKind::Logical(op, operands) = &expr.kind {
            let continuing = matches!(op, Logical::And);
            let mut short_circuit = Vec::new();
            let mut operands = operands.iter().peekable();
            while let Some(operand) = operands.next() {
                let [mut no, mut yes] = self.condition(operand, entry);
                let (skipped, next) = if continuing {
                    (&mut no, yes)
                } else {
                    (&mut yes, no)
                };
                short_circuit.append(skipped);
                if operands.peek().is_none() {
                    return if continuing {
                        [short_circuit, next]
                    } else {
                        [next, short_circuit]
                    };
                }
                let Some(next) = self.connect(next, continuing) else {
                    break;
                };
                entry = next;
            }
            return if continuing {
                [short_circuit, Vec::new()]
            } else {
                [Vec::new(), short_circuit]
            };
        }

        if let Some(value) = self.expression(expr, &mut entry) {
            let previous = self.blocks[entry.0]
                .terminator
                .replace(OpenTerminator::Branch(value, [None; 2]));
            debug_assert!(previous.is_none());
            [vec![entry], vec![entry]]
        } else {
            [Vec::new(), Vec::new()]
        }
    }

    fn select(
        &mut self,
        condition: &hir::Expr,
        ty: Ty,
        cursor: &mut BlockId,
        yes: impl FnOnce(&mut Self, &mut BlockId) -> Option<Operand>,
        no: impl FnOnce(&mut Self, &mut BlockId) -> Option<Operand>,
    ) -> Option<Operand> {
        // Keep true and false paths distinct until the consuming arms have run.
        let [false_edges, true_edges] = self.condition(condition, *cursor);
        let mut exits = Vec::with_capacity(2);
        if let Some(mut entry) = self.connect(true_edges, true)
            && let Some(value) = yes(self, &mut entry)
        {
            exits.push((entry, value));
        }
        if let Some(mut entry) = self.connect(false_edges, false)
            && let Some(value) = no(self, &mut entry)
        {
            exits.push((entry, value));
        }
        self.join(&exits, ty, cursor)
    }

    fn lower_match(
        &mut self,
        subject: &hir::Expr,
        cases: &[(hir::MatchLiteral, hir::Expr)],
        fallback: &hir::Expr,
        ty: Ty,
        cursor: &mut BlockId,
    ) -> Option<Operand> {
        if let [(hir::MatchLiteral::Bool(expected), body)] = cases {
            let (yes, no) = if *expected {
                (body, fallback)
            } else {
                (fallback, body)
            };
            return self.select(
                subject,
                ty,
                cursor,
                |this, cursor| this.expression(yes, cursor),
                |this, cursor| this.expression(no, cursor),
            );
        }

        let value = self.expression(subject, cursor)?;
        if cases.is_empty() {
            return self.expression(fallback, cursor);
        }

        let mut exits = Vec::with_capacity(cases.len() + 1);
        for (literal, body) in cases {
            let (condition, when_true) = match *literal {
                // Branch directly to retain any predicate that produced the boolean.
                hir::MatchLiteral::Bool(expected) => (value, expected),
                hir::MatchLiteral::I32(n) => {
                    let test = self.value();
                    self.emit(
                        *cursor,
                        Instruction::Compare(test, Comparison::Eq, value, Operand::I32(n)),
                    );
                    (Operand::Value(test), true)
                }
            };
            let arm = self.new_block(None);
            let mut arm_exit = arm;
            if let Some(result) = self.expression(body, &mut arm_exit) {
                exits.push((arm_exit, result));
            }
            let next = self.new_block(None);
            let (yes, no) = if when_true { (arm, next) } else { (next, arm) };
            self.terminate(*cursor, Terminator::Branch(condition, yes, no));
            *cursor = next;
        }

        if let Some(result) = self.expression(fallback, cursor) {
            exits.push((*cursor, result));
        }
        self.join(&exits, ty, cursor)
    }

    fn expression(&mut self, expression: &hir::Expr, cursor: &mut BlockId) -> Option<Operand> {
        use hir::ExprKind;

        Some(match &expression.kind {
            ExprKind::Unit => Operand::Unit,
            ExprKind::Bool(value) => Operand::Bool(*value),
            ExprKind::I8(value) => Operand::I8(*value),
            ExprKind::I16(value) => Operand::I16(*value),
            ExprKind::I32(value) => Operand::I32(*value),
            ExprKind::I64(value) => Operand::I64(*value),
            ExprKind::I128(value) => Operand::I128(*value),
            ExprKind::U8(value) => Operand::U8(*value),
            ExprKind::U16(value) => Operand::U16(*value),
            ExprKind::U32(value) => Operand::U32(*value),
            ExprKind::U64(value) => Operand::U64(*value),
            ExprKind::U128(value) => Operand::U128(*value),
            ExprKind::F32(value) => Operand::F32(*value),
            ExprKind::F64(value) => Operand::F64(*value),
            ExprKind::Integer(value) => Operand::Integer(*value),
            ExprKind::Parameter(id) => Operand::Value(ValueId(*id)),
            ExprKind::Load(place, span) => {
                let result = (expression.ty != Ty::Unit).then(|| self.value());
                self.emit(*cursor, Instruction::Load(result, *place, span.clone()));
                result.map_or(Operand::Unit, Operand::Value)
            }
            ExprKind::Block(body) => return self.block(body, cursor),
            ExprKind::Return(operand, span) => {
                let result = self.expression(operand, cursor)?;
                self.terminate(*cursor, Terminator::Return(result, Some(span.clone())));
                return None;
            }
            ExprKind::Match {
                subject,
                cases,
                fallback,
            } => return self.lower_match(subject, cases, fallback, expression.ty, cursor),
            ExprKind::Compare(op, lhs, rhs) => {
                let lhs = self.expression(lhs, cursor)?;
                let rhs = self.expression(rhs, cursor)?;
                let id = self.value();
                self.emit(*cursor, Instruction::Compare(id, *op, lhs, rhs));
                Operand::Value(id)
            }
            ExprKind::Divide(lhs, rhs, span) => {
                let lhs = self.expression(lhs, cursor)?;
                let rhs = self.expression(rhs, cursor)?;
                let id = self.value();
                let division = match expression.ty {
                    Ty::I32 => Instruction::DivideI32(id, lhs, rhs, span.clone()),
                    Ty::F32 => Instruction::DivideF32(id, lhs, rhs),
                    _ => unreachable!("type checker restricts returning division to i32 or f32"),
                };
                self.emit(*cursor, division);
                Operand::Value(id)
            }
            ExprKind::Call(callee, args, span) => {
                let args = args
                    .iter()
                    .map(|expr| self.expression(expr, cursor))
                    .collect::<Option<Vec<_>>>()?;
                let result = (expression.ty != Ty::Unit).then(|| (self.value(), expression.ty));
                self.emit(
                    *cursor,
                    Instruction::Call(result, *callee, args, span.clone()),
                );
                result.map_or(Operand::Unit, |(id, _)| Operand::Value(id))
            }
            ExprKind::If(condition, yes, no) => {
                return self.select(
                    condition,
                    expression.ty,
                    cursor,
                    |this, cursor| this.block(yes, cursor),
                    |this, cursor| this.block(no, cursor),
                );
            }
            ExprKind::Logical(..) => {
                return self.select(
                    expression,
                    expression.ty,
                    cursor,
                    |_, _| Some(Operand::Bool(true)),
                    |_, _| Some(Operand::Bool(false)),
                );
            }
            ExprKind::EnumVariant { name, value, span } => {
                let value = self.expression(value, cursor)?;
                let id = self.value();
                self.emit(
                    *cursor,
                    Instruction::Call(
                        Some((id, expression.ty)),
                        Callee::Defined(hir::FunctionId::EnumVariant(name.clone())),
                        vec![value],
                        span.clone(),
                    ),
                );
                Operand::Value(id)
            }
            ExprKind::Struct(path, fields) => {
                let mut args = Vec::with_capacity(fields.len());
                for field in fields {
                    let value = self.expression(&field.value, cursor)?;
                    args.push(value);
                }
                let id = self.value();
                self.emit(
                    *cursor,
                    Instruction::Call(
                        Some((id, expression.ty)),
                        Callee::Defined(hir::FunctionId::Struct(path.clone())),
                        args,
                        expression.span.clone(),
                    ),
                );
                Operand::Value(id)
            }
            ExprKind::Field(base, field) => {
                let base = self.expression(base, cursor)?;
                let id = self.value();
                self.emit(
                    *cursor,
                    Instruction::Call(
                        Some((id, expression.ty)),
                        Callee::Defined(hir::FunctionId::Field(field.clone())),
                        vec![base],
                        expression.span.clone(),
                    ),
                );
                Operand::Value(id)
            }
            ExprKind::Index(base, index) => {
                let base = self.expression(base, cursor)?;
                let index = self.expression(index, cursor)?;
                let id = self.value();
                self.emit(
                    *cursor,
                    Instruction::Call(
                        Some((id, expression.ty)),
                        Callee::Defined(hir::FunctionId::Index),
                        vec![base, index],
                        expression.span.clone(),
                    ),
                );
                Operand::Value(id)
            }
            ExprKind::Cast(value, _) => {
                let value = self.expression(value, cursor)?;
                let id = self.value();
                self.emit(
                    *cursor,
                    Instruction::Call(
                        Some((id, expression.ty)),
                        Callee::Defined(hir::FunctionId::Cast(expression.ty)),
                        vec![value],
                        expression.span.clone(),
                    ),
                );
                Operand::Value(id)
            }
        })
    }
}

fn comparison_mnemonic(op: Comparison) -> &'static str {
    match op {
        Comparison::Eq => "eq",
        Comparison::Ne => "ne",
        Comparison::Lt => "lt",
        Comparison::Le => "le",
        Comparison::Gt => "gt",
        Comparison::Ge => "ge",
    }
}

impl fmt::Display for Module {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        for item in &self.c_imports {
            write!(out, "import \"C\" {}(", item.symbol)?;
            for (index, ty) in item.params.iter().enumerate() {
                if index != 0 {
                    write!(out, ", ")?;
                }
                write!(out, "{}", ty.name())?;
            }
            writeln!(out, ") -> {}", item.result.name())?;
        }

        for (fn_index, function) in self.functions.iter().enumerate() {
            if let Some(symbol) = &function.c_export {
                writeln!(out, "export \"C\" {symbol} = @{fn_index}")?;
            }
            write!(out, "fn @{fn_index} {}(", function.name)?;
            for (id, ty) in function.params.iter().enumerate() {
                if id != 0 {
                    write!(out, ", ")?;
                }
                write!(out, "%{id}: {}", ty.name())?;
            }
            writeln!(out, ") -> {} {{", function.result.name())?;

            for (id, local) in function.locals.iter().enumerate() {
                let modifier = if local.mutable { "mut " } else { "" };
                writeln!(
                    out,
                    "  let {modifier}p{id} {}: {}",
                    local.name,
                    local.ty.name()
                )?;
            }

            for (bb_index, block) in function.blocks.iter().enumerate() {
                write!(out, "  bb{bb_index}")?;
                if let Some((id, ty)) = block.parameter {
                    write!(out, "(%{}: {})", id.0, ty.name())?;
                }
                writeln!(out, ":")?;

                for instruction in &block.instructions {
                    match instruction {
                        Instruction::Load(result, access, _) => {
                            write!(out, "    ")?;
                            if let Some(id) = result {
                                write!(
                                    out,
                                    "%{}: {} = ",
                                    id.0,
                                    function.locals[access.place.0].ty.name()
                                )?;
                            }
                            writeln!(out, "load {access}")?;
                        }
                        Instruction::Store(access, value, _) => {
                            writeln!(out, "    store {value}, {access}")?;
                        }
                        Instruction::Borrow(source, loan, _) => {
                            let kind = match loan.kind {
                                BorrowKind::Shared => "shared",
                                BorrowKind::Mutable => "mut",
                            };
                            writeln!(out, "    borrow.{kind} {source}")?;
                        }
                        Instruction::EndBorrow(source, _) => {
                            writeln!(out, "    end_borrow {source}")?;
                        }
                        Instruction::Compare(id, op, lhs, rhs) => {
                            writeln!(
                                out,
                                "    %{}: bool = {} {lhs}, {rhs}",
                                id.0,
                                comparison_mnemonic(*op)
                            )?;
                        }
                        Instruction::DivideF32(id, lhs, rhs) => {
                            writeln!(out, "    %{}: f32 = div {lhs}, {rhs}", id.0)?;
                        }
                        Instruction::DivideI32(id, lhs, rhs, _) => {
                            writeln!(out, "    %{}: i32 = sdiv {lhs}, {rhs}", id.0)?;
                        }
                        Instruction::Call(result, callee, args, _) => {
                            write!(out, "    ")?;
                            if let Some((id, ty)) = result {
                                write!(out, "%{}: {} = ", id.0, ty.name())?;
                            }
                            match callee {
                                Callee::Defined(id) => write!(out, "call @{id}(")?,
                                Callee::CImport(id) => {
                                    write!(out, "call \"C\" {}(", self.c_imports[*id].symbol)?
                                }
                            }
                            for (index, arg) in args.iter().enumerate() {
                                if index != 0 {
                                    write!(out, ", ")?;
                                }
                                write!(out, "{arg}")?;
                            }
                            writeln!(out, ")")?;
                        }
                    }
                }

                match block.terminator {
                    Terminator::Branch(ref value, yes, no) => {
                        writeln!(out, "    branch {value} -> bb{}, bb{}", yes.0, no.0)?;
                    }
                    Terminator::Goto(target, Operand::Unit) => {
                        writeln!(out, "    goto bb{}", target.0)?;
                    }
                    Terminator::Goto(target, ref value) => {
                        writeln!(out, "    goto bb{}({value})", target.0)?;
                    }
                    Terminator::Return(ref value, _) => writeln!(out, "    return {value}")?,
                }
            }
            writeln!(out, "}}")?;
        }
        Ok(())
    }
}
