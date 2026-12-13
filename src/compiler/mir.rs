use std::fmt;

use super::{contracts::Contract, hir, parser::Span};
pub(super) use hir::{Access, BorrowKind, Callee, Comparison, Local, PlaceId, Ty};

impl fmt::Display for Access {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.loan.is_some() {
            write!(out, "*")?;
        }
        write!(out, "p{}", self.place.0)
    }
}

#[derive(Clone, Copy)]
pub(super) struct ValueId(pub usize);

#[derive(Clone, Copy)]
pub(super) struct BlockId(pub usize);

#[derive(Clone, Copy)]
pub(super) enum Operand {
    Unit,
    Bool(bool),
    I32(i32),
    F32(f32),
    Value(ValueId),
}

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

pub(super) struct Block {
    pub parameter: Option<(ValueId, Ty)>,
    pub instructions: Vec<Instruction>,
    pub terminator: Terminator,
}

pub(super) enum Instruction {
    Load(Option<ValueId>, Access, Span),
    Store(Access, Operand, Span),
    Borrow(PlaceId, BorrowKind, Span),
    EndBorrow(PlaceId, BorrowKind),
    Compare(ValueId, Comparison, Operand, Operand),
    DivideF32(ValueId, Operand, Operand),
    Call(Option<(ValueId, Ty)>, Callee, Vec<Operand>, Span),
}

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
    Function {
        name: function.name,
        file: function.file,
        c_export: function.c_export,
        params: function.params,
        result: function.result,
        contract: function.contract,
        locals: function.locals,
        blocks: builder
            .blocks
            .into_iter()
            .map(|block| Block {
                parameter: block.parameter,
                instructions: block.instructions,
                terminator: block
                    .terminator
                    .expect("each lowered MIR block must have a terminator"),
            })
            .collect(),
        value_count: builder.value_count,
    }
}

#[derive(Default)]
struct OpenBlock {
    parameter: Option<(ValueId, Ty)>,
    instructions: Vec<Instruction>,
    terminator: Option<Terminator>,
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

    fn terminate(&mut self, block: BlockId, end: Terminator) {
        let previous = self.blocks[block.0].terminator.replace(end);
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
                    self.blocks[cursor.0].instructions.push(Instruction::Store(
                        *id,
                        operand,
                        span.clone(),
                    ));
                }
                hir::Statement::Effect(expression) => {
                    self.expression(expression, cursor)?;
                }
                hir::Statement::Borrow(place, kind, span) => {
                    self.blocks[cursor.0].instructions.push(Instruction::Borrow(
                        *place,
                        *kind,
                        span.clone(),
                    ));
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
        self.blocks[cursor.0].instructions.extend(
            loans
                .into_iter()
                .rev()
                .map(|(place, kind)| Instruction::EndBorrow(place, kind)),
        );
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

    fn lower_match(
        &mut self,
        subject: &hir::Expr,
        cases: &[(hir::MatchLiteral, hir::Expr)],
        fallback: &hir::Expr,
        ty: Ty,
        cursor: &mut BlockId,
    ) -> Option<Operand> {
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
                    self.blocks[cursor.0]
                        .instructions
                        .push(Instruction::Compare(
                            test,
                            Comparison::Eq,
                            value,
                            Operand::I32(n),
                        ));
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
            ExprKind::I32(value) => Operand::I32(*value),
            ExprKind::F32(value) => Operand::F32(*value),
            ExprKind::Parameter(id) => Operand::Value(ValueId(*id)),
            ExprKind::Load(place, span) => {
                let result = (expression.ty != Ty::Unit).then(|| self.value());
                self.blocks[cursor.0].instructions.push(Instruction::Load(
                    result,
                    *place,
                    span.clone(),
                ));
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
                self.blocks[cursor.0]
                    .instructions
                    .push(Instruction::Compare(id, *op, lhs, rhs));
                Operand::Value(id)
            }
            ExprKind::Divide(lhs, rhs) => {
                let lhs = self.expression(lhs, cursor)?;
                let rhs = self.expression(rhs, cursor)?;
                let id = self.value();
                self.blocks[cursor.0]
                    .instructions
                    .push(Instruction::DivideF32(id, lhs, rhs));
                Operand::Value(id)
            }
            ExprKind::Call(callee, args, span) => {
                let args = args
                    .iter()
                    .map(|expr| self.expression(expr, cursor))
                    .collect::<Option<Vec<_>>>()?;
                let result = (expression.ty != Ty::Unit).then(|| (self.value(), expression.ty));
                self.blocks[cursor.0].instructions.push(Instruction::Call(
                    result,
                    *callee,
                    args,
                    span.clone(),
                ));
                result.map_or(Operand::Unit, |(id, _)| Operand::Value(id))
            }
            ExprKind::If(condition, yes, no) => {
                let condition = self.expression(condition, cursor)?;
                let yes_entry = self.new_block(None);
                let mut yes_exit = yes_entry;
                let yes_value = self.block(yes, &mut yes_exit);
                let no_entry = self.new_block(None);
                let mut no_exit = no_entry;
                let no_value = self.block(no, &mut no_exit);
                self.terminate(*cursor, Terminator::Branch(condition, yes_entry, no_entry));
                let exits = [(yes_exit, yes_value), (no_exit, no_value)]
                    .into_iter()
                    .filter_map(|(exit, value)| value.map(|value| (exit, value)))
                    .collect::<Vec<_>>();
                return self.join(&exits, expression.ty, cursor);
            }
        })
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
        for (index, function) in self.functions.iter().enumerate() {
            if let Some(symbol) = &function.c_export {
                writeln!(out, "export \"C\" {symbol} = @{index}")?;
            }
            write!(out, "fn @{index} {}(", function.name)?;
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
            for (index, block) in function.blocks.iter().enumerate() {
                write!(out, "  bb{index}")?;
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
                        Instruction::Borrow(place, kind, _) => {
                            let kind = match kind {
                                BorrowKind::Shared => "shared",
                                BorrowKind::Mutable => "mut",
                            };
                            writeln!(out, "    borrow.{kind} p{}", place.0)?
                        }
                        Instruction::EndBorrow(place, _) => {
                            writeln!(out, "    end_borrow p{}", place.0)?
                        }
                        Instruction::Compare(id, op, lhs, rhs) => {
                            let op = match op {
                                Comparison::Eq => "eq",
                                Comparison::Ne => "ne",
                                Comparison::Lt => "lt",
                                Comparison::Le => "le",
                                Comparison::Gt => "gt",
                                Comparison::Ge => "ge",
                            };
                            writeln!(out, "    %{}: bool = {op} {lhs}, {rhs}", id.0)?;
                        }
                        Instruction::DivideF32(id, lhs, rhs) => {
                            writeln!(out, "    %{}: f32 = div {lhs}, {rhs}", id.0)?;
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
                    Terminator::Branch(value, yes, no) => {
                        writeln!(out, "    branch {value} -> bb{}, bb{}", yes.0, no.0)?
                    }
                    Terminator::Goto(target, Operand::Unit) => {
                        writeln!(out, "    goto bb{}", target.0)?
                    }
                    Terminator::Goto(target, value) => {
                        writeln!(out, "    goto bb{}({value})", target.0)?
                    }
                    Terminator::Return(value, _) => writeln!(out, "    return {value}")?,
                }
            }
            writeln!(out, "}}")?;
        }
        Ok(())
    }
}

impl fmt::Display for Operand {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unit => write!(out, "()"),
            Self::Bool(value) => write!(out, "{value}"),
            Self::I32(value) => write!(out, "{value}"),
            Self::F32(value) => write!(out, "{value:?}f32"),
            Self::Value(id) => write!(out, "%{}", id.0),
        }
    }
}
