use std::collections::HashSet;

use crate::essential::StableVec;

use crate::compiler::{
    error::{Diagnostic, LocatedDiagnostic},
    mir::{Callee, Comparison, Function, Instruction, Module, Operand, Terminator, Ty, ValueId},
};

use super::{
    domain::{Domain, f32_rank, f64_rank, reverse},
    spec::{Predicate, Subject, Test},
};

#[derive(Clone)]
enum Input {
    Value(Operand),
    Rank(i64),
}

#[derive(Clone)]
struct Relation {
    lhs: Input,
    op: Comparison,
    rhs: Input,
    taken: bool,
}

impl Relation {
    fn instantiate(test: Test, params: &[Operand], result: Option<Operand>) -> Self {
        let input = |subject| match subject {
            Subject::Parameter(id) => Input::Value(params[id]),
            Subject::Result => Input::Value(result.expect("postcondition has a result")),
            Subject::Constant(n) => Input::Rank(n),
        };
        Self {
            lhs: input(test.subject),
            op: test.op,
            rhs: input(test.bound),
            taken: test.taken,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum Identity {
    Snapshot(usize),
    Rank(i64),
}

type RelationKey = (Identity, Comparison, Identity, bool);

pub(in crate::compiler) fn verify(program: &Module) -> Result<(), LocatedDiagnostic> {
    let functions = &program.functions;
    if functions.iter().all(|f| {
        f.contract.requires.is_empty()
            && f.contract.ensures.is_empty()
            && !f
                .blocks
                .iter()
                .flat_map(|b| &b.instructions)
                .any(|instruction| matches!(instruction, Instruction::DivideI32(..)))
    }) {
        return Ok(());
    }
    let calls = |f: &Function| {
        f.blocks
            .iter()
            .flat_map(|b| &b.instructions)
            .filter_map(|instruction| match instruction {
                Instruction::Call(_, Callee::Defined(callee), _, _)
                    if !functions[*callee].contract.ensures.is_empty() =>
                {
                    Some(*callee)
                }
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    // Only edges that consume a declared postcondition impose a proof order.
    let mut dependents = vec![Vec::new(); functions.len()];
    let mut remaining = vec![0; functions.len()];
    let mut ready = StableVec::new();
    let queue_error = |file, error| {
        Diagnostic::new(
            0..0,
            format!("could not allocate contract proof queue: {error}"),
        )
        .in_file(file)
    };
    for (caller, function) in functions.iter().enumerate() {
        for callee in calls(function) {
            dependents[callee].push(caller);
            remaining[caller] += 1;
        }
        if remaining[caller] == 0 {
            ready
                .push(caller)
                .map_err(|e| queue_error(function.file, e))?;
        }
    }
    let mut summaries = vec![None; functions.len()];
    while let Some(id) = ready.pop_front() {
        summaries[id] = Some(
            check_function(&functions[id], functions, &summaries)
                .map_err(|error| error.in_file(functions[id].file))?,
        );
        for &caller in &dependents[id] {
            remaining[caller] -= 1;
            if remaining[caller] == 0 {
                ready
                    .push(caller)
                    .map_err(|e| queue_error(functions[caller].file, e))?;
            }
        }
    }
    for (id, function) in functions.iter().enumerate() {
        if remaining[id] == 0 {
            continue;
        }
        for instruction in function.blocks.iter().flat_map(|block| &block.instructions) {
            if let Instruction::Call(_, Callee::Defined(callee), _, span) = instruction
                && !functions[*callee].contract.ensures.is_empty()
                && remaining[*callee] != 0
            {
                return Err(Diagnostic::new(
                    span.clone(),
                    "recursive contract summary dependency cannot be proved",
                )
                .in_file(function.file));
            }
        }
    }
    Ok(())
}

#[derive(Clone)]
struct Fact {
    domain: Domain,
    origin: Option<usize>,
}

impl Fact {
    fn known(n: i64) -> Self {
        Self {
            domain: Domain::constant(n),
            origin: None,
        }
    }

    fn defined(id: ValueId, domain: Domain) -> Self {
        Self {
            domain,
            origin: Some(id.0),
        }
    }
}

#[derive(Clone)]
struct State {
    values: Vec<Option<Fact>>,
    locals: Vec<Option<Fact>>,
    relations: HashSet<RelationKey>,
}

impl State {
    fn input_fact(&self, input: Input) -> Fact {
        match input {
            Input::Value(operand) => self.fact(operand),
            Input::Rank(rank) => Fact::known(rank),
        }
    }

    fn relation_key(&self, relation: Relation) -> Option<RelationKey> {
        let identity = |input| {
            let fact = self.input_fact(input);
            fact.origin
                .map(Identity::Snapshot)
                .or_else(|| fact.domain.singleton().map(Identity::Rank))
        };
        let (lhs, rhs) = (identity(relation.lhs)?, identity(relation.rhs)?);
        let op = relation.op;
        Some(if lhs <= rhs {
            (lhs, op, rhs, relation.taken)
        } else {
            (rhs, reverse(op), lhs, relation.taken)
        })
    }

    fn proves(&self, relation: Relation) -> bool {
        let left = self.input_fact(relation.lhs);
        let right = self.input_fact(relation.rhs);
        if left.origin.is_some()
            && left.origin == right.origin
            && let Some(outcome) = left.domain.self_comparison(relation.op)
        {
            return outcome == relation.taken;
        }
        let (left, right) = (left.domain, right.domain);
        let bound = if let Some(n) = right.singleton() {
            Some((left, relation.op, n))
        } else {
            left.singleton().map(|n| (right, reverse(relation.op), n))
        };
        bound.is_some_and(|(domain, op, n)| domain.restricted(op, n, !relation.taken).is_none())
            || self
                .relation_key(relation)
                .is_some_and(|key| self.relations.contains(&key))
    }

    fn proves_predicate(
        &self,
        predicate: &Predicate,
        params: &[Operand],
        result: Option<Operand>,
    ) -> bool {
        match predicate {
            Predicate::Test(test) => self.proves(Relation::instantiate(*test, params, result)),
            Predicate::And(values) => values
                .iter()
                .all(|value| self.proves_predicate(value, params, result)),
            Predicate::Or(values) => values
                .iter()
                .any(|value| self.proves_predicate(value, params, result)),
        }
    }

    fn assume(&mut self, relation: Relation) -> Option<()> {
        let Relation {
            lhs,
            op,
            rhs,
            taken,
        } = relation;
        if self.proves(Relation {
            taken: !taken,
            ..relation
        }) {
            return None;
        }
        if let (Input::Value(operand), Some(n)) = (lhs, self.input_fact(rhs).domain.singleton()) {
            self.refine(operand, op, n, taken)?;
        }
        if let (Input::Value(operand), Some(n)) = (rhs, self.input_fact(lhs).domain.singleton()) {
            self.refine(operand, reverse(op), n, taken)?;
        }
        if let Some(key) = self.relation_key(relation) {
            self.relations.insert(key);
        }
        Some(())
    }

    fn assume_predicate(
        &mut self,
        predicate: &Predicate,
        params: &[Operand],
        result: Option<Operand>,
        budget: &mut usize,
    ) -> Option<()> {
        *budget = budget.saturating_sub(1);
        if *budget == 0 {
            return Some(());
        }
        match predicate {
            Predicate::Test(test) => self.assume(Relation::instantiate(*test, params, result)),
            Predicate::And(values) => {
                for value in values {
                    self.assume_predicate(value, params, result, budget)?;
                }
                Some(())
            }
            Predicate::Or(values) => {
                let mut alternatives: Option<Self> = None;
                for value in values {
                    let mut branch = self.clone();
                    if branch
                        .assume_predicate(value, params, result, budget)
                        .is_some()
                    {
                        branch.merge_into(&mut alternatives);
                    }
                }
                let alternatives = alternatives?;
                *self = alternatives;
                Some(())
            }
        }
    }

    fn fact(&self, operand: Operand) -> Fact {
        match operand {
            Operand::Unit => Fact::known(0),
            Operand::Bool(b) => Fact::known(i64::from(b)),
            Operand::I8(n) => Fact::known(i64::from(n)),
            Operand::I16(n) => Fact::known(i64::from(n)),
            Operand::I64(n) => Fact::known(n),
            Operand::U8(n) => Fact::known(i64::from(n)),
            Operand::U16(n) => Fact::known(i64::from(n)),
            Operand::U32(n) => Fact::known(i64::from(n)),
            Operand::U64(n) => Fact::known(
                i64::try_from(n).unwrap_or_else(|_| panic!("`u64` value {n} exceeds `i64::MAX`")),
            ),
            Operand::I128(n) => Fact::known(
                i64::try_from(n).unwrap_or_else(|_| panic!("`i128` value {n} exceeds `i64::MAX`")),
            ),
            Operand::U128(n) => Fact::known(
                i64::try_from(n).unwrap_or_else(|_| panic!("`u128` value {n} exceeds `i64::MAX`")),
            ),
            Operand::Integer(n) => Fact::known(
                i64::try_from(n)
                    .unwrap_or_else(|_| panic!("`Integer` value {n} exceeds `i64::MAX`")),
            ),
            Operand::F64(n) => Fact::known(f64_rank(n)),
            Operand::Value(id) => self.values[id.0]
                .as_ref()
                .expect("MIR value defined along this path")
                .clone(),
            Operand::I32(n) => Fact::known(n.into()),
            Operand::F32(n) => Fact::known(f32_rank(n)),
            Operand::Value(id) => self.values[id.0]
                .as_ref()
                .expect("MIR value defined along this path")
                .clone(),
        }
    }

    fn refine(&mut self, operand: Operand, op: Comparison, n: i64, taken: bool) -> Option<()> {
        let fact = self.fact(operand);
        let domain = fact.domain.restricted(op, n, taken)?;
        if let Some(origin) = fact.origin {
            for alias in self.values.iter_mut().chain(&mut self.locals).flatten() {
                if alias.origin == Some(origin) {
                    alias.domain = domain.clone();
                }
            }
        } else if let Operand::Value(id) = operand {
            self.values[id.0] = Some(Fact {
                domain,
                origin: None,
            });
        }
        Some(())
    }

    fn branch(
        &mut self,
        condition: Operand,
        taken: bool,
        comparisons: &[Option<Relation>],
    ) -> Option<()> {
        let origin = self.fact(condition).origin;
        self.refine(condition, Comparison::Eq, i64::from(taken), true)?;
        if let Some(relation) = origin.and_then(|id| comparisons[id]) {
            self.assume(Relation {
                taken: taken == relation.taken,
                ..relation
            })?;
        }
        Some(())
    }

    fn merge_into(self, incoming: &mut Option<Self>) {
        let Some(other) = incoming else {
            *incoming = Some(self);
            return;
        };
        other.relations.retain(|key| self.relations.contains(key));
        for (left, right) in other
            .values
            .iter_mut()
            .chain(&mut other.locals)
            .zip(self.values.into_iter().chain(self.locals))
        {
            if let (Some(a), Some(b)) = (left.as_mut(), right) {
                a.domain.join(b.domain);
                if a.origin != b.origin {
                    a.origin = None;
                }
            } else {
                *left = None;
            }
        }
    }
}

fn check_function(
    function: &Function,
    functions: &[Function],
    summaries: &[Option<Domain>],
) -> Result<Domain, Diagnostic> {
    let mut entry = State {
        values: vec![None; function.value_count],
        locals: vec![None; function.locals.len()],
        relations: HashSet::new(),
    };
    let params: Vec<_> = (0..function.params.len())
        .map(|id| Operand::Value(ValueId(id)))
        .collect();
    for (id, &ty) in function.params.iter().enumerate() {
        entry.values[id] = Some(Fact::defined(ValueId(id), Domain::any(ty)));
    }
    for clause in &function.contract.requires {
        let mut budget = 512;
        if entry
            .assume_predicate(&clause.predicate, &params, None, &mut budget)
            .is_none()
        {
            return Err(Diagnostic::new(
                clause.span.clone(),
                format!("contradictory `requires` clauses of `{}`", function.name),
            ));
        }
    }

    let mut comparisons = vec![None; function.value_count];
    let mut incoming = vec![None; function.blocks.len()];
    incoming[0] = Some(entry);
    for (index, block) in function.blocks.iter().enumerate() {
        let Some(mut state) = incoming[index].take() else {
            continue;
        };
        for instruction in &block.instructions {
            match instruction {
                Instruction::Load(Some(id), access, _) => {
                    let local = state.locals[access.place.0]
                        .as_mut()
                        .expect("initialization pass checked this load");
                    // A join may lose the prior identity. Give this snapshot and the current
                    // store a fresh identity, so later loads share facts only until reassignment.
                    local.origin.get_or_insert(id.0);
                    state.values[id.0] = Some(local.clone());
                }
                Instruction::Load(None, _, _)
                | Instruction::Borrow(..)
                | Instruction::EndBorrow(..) => {}
                Instruction::Store(access, operand, _) => {
                    state.locals[access.place.0] = Some(state.fact(*operand))
                }
                Instruction::Compare(id, op, lhs, rhs) => {
                    let left = state.fact(*lhs).domain;
                    let right = state.fact(*rhs).domain;
                    let domain = if let Some(n) = right.singleton() {
                        comparison(&left, *op, n)
                    } else if let Some(n) = left.singleton() {
                        comparison(&right, reverse(*op), n)
                    } else {
                        Domain::any(Ty::Bool)
                    };
                    state.values[id.0] = Some(Fact::defined(*id, domain));
                    comparisons[id.0] = Some(Relation {
                        lhs: Input::Value(*lhs),
                        op: *op,
                        rhs: Input::Value(*rhs),
                        taken: true,
                    });
                }
                Instruction::DivideF32(id, _, _) => {
                    state.values[id.0] = Some(Fact::defined(*id, Domain::any(Ty::F32)));
                }
                Instruction::DivideI32(id, lhs, rhs, span) => {
                    let dividend = state.fact(*lhs).domain;
                    let divisor = state.fact(*rhs).domain;
                    if !divisor.proves(Comparison::Ne, 0) {
                        return Err(Diagnostic::new(
                            span.clone(),
                            "cannot prove `i32` divisor is nonzero",
                        ));
                    }
                    if !divisor.proves(Comparison::Ne, -1)
                        && !dividend.proves(Comparison::Ne, i64::from(i32::MIN))
                    {
                        return Err(Diagnostic::new(
                            span.clone(),
                            "cannot prove `i32` division will not overflow (`-2147483648 / -1`)",
                        ));
                    }
                    let result = match (dividend.singleton(), divisor.singleton()) {
                        (Some(n), Some(d)) => Domain::constant(n / d),
                        _ => Domain::any(Ty::I32),
                    };
                    state.values[id.0] = Some(Fact::defined(*id, result));
                }
                Instruction::Call(result, Callee::CImport(_), _, _) => {
                    // Foreign code provides no verified summary; each call is a fresh value.
                    if let Some((id, ty)) = result {
                        state.values[id.0] = Some(Fact::defined(*id, Domain::any(*ty)));
                    }
                }
                Instruction::Call(result, Callee::Defined(callee), args, span) => {
                    let target = &functions[*callee];
                    for clause in &target.contract.requires {
                        if !state.proves_predicate(&clause.predicate, args, None) {
                            return Err(Diagnostic::new(
                                span.clone(),
                                format!(
                                    "cannot prove `requires` of `{}` at this call",
                                    target.name
                                ),
                            ));
                        }
                    }
                    if let Some((id, ty)) = result {
                        comparisons[id.0] = target
                            .contract
                            .predicate
                            .map(|test| Relation::instantiate(test, args, None));
                        let domain = if target.contract.ensures.is_empty() {
                            Domain::any(*ty)
                        } else {
                            summaries[*callee]
                                .as_ref()
                                .expect("callee verified before use")
                                .clone()
                        };
                        state.values[id.0] = Some(Fact::defined(*id, domain));
                    }
                }
            }
        }
        match block.terminator {
            Terminator::Branch(condition, yes, no) => {
                for (target, taken) in [(yes, true), (no, false)] {
                    assert!(
                        target.0 > index,
                        "contract analysis needs topologically ordered MIR"
                    );
                    let mut edge = state.clone();
                    if edge.branch(condition, taken, &comparisons).is_some() {
                        edge.merge_into(&mut incoming[target.0]);
                    }
                }
            }
            Terminator::Goto(target, operand) => {
                assert!(
                    target.0 > index,
                    "contract analysis needs topologically ordered MIR"
                );
                if let Some((id, _)) = function.blocks[target.0].parameter {
                    state.values[id.0] = Some(state.fact(operand));
                }
                state.merge_into(&mut incoming[target.0]);
            }
            Terminator::Return(operand, ref span) => {
                for clause in &function.contract.ensures {
                    if !state.proves_predicate(&clause.predicate, &[], Some(operand)) {
                        return Err(Diagnostic::new(
                            span.as_ref().unwrap_or(&clause.span).clone(),
                            format!("cannot prove `ensures` of `{}` at return", function.name),
                        ));
                    }
                }
            }
        }
    }

    let mut summary = Domain::any(function.result);
    for clause in &function.contract.ensures {
        summary = restrict_predicate(summary, &clause.predicate).ok_or_else(|| {
            Diagnostic::new(
                clause.span.clone(),
                format!("contradictory `ensures` clauses of `{}`", function.name),
            )
        })?;
    }
    Ok(summary)
}

fn restrict_predicate(mut domain: Domain, predicate: &Predicate) -> Option<Domain> {
    match predicate {
        Predicate::Test(test) => match (test.subject, test.bound) {
            (Subject::Constant(n), Subject::Constant(bound)) => Domain::constant(n)
                .restricted(test.op, bound, test.taken)
                .map(|_| domain),
            (Subject::Result, Subject::Constant(bound)) => {
                domain.restricted(test.op, bound, test.taken)
            }
            (Subject::Constant(n), Subject::Result) => {
                domain.restricted(reverse(test.op), n, test.taken)
            }
            (Subject::Result, Subject::Result) => {
                let valid = Domain::any(Ty::F32).self_comparison(test.op);
                valid
                    .is_some_and(|value| value == test.taken)
                    .then_some(domain)
            }
            _ => unreachable!("resolved postcondition operands"),
        },
        Predicate::And(values) => {
            for value in values {
                domain = restrict_predicate(domain, value)?;
            }
            Some(domain)
        }
        Predicate::Or(values) => {
            let mut alternatives: Option<Domain> = None;
            for value in values {
                if let Some(branch) = restrict_predicate(domain.clone(), value) {
                    if let Some(joined) = &mut alternatives {
                        joined.join(branch);
                    } else {
                        alternatives = Some(branch);
                    }
                }
            }
            alternatives
        }
    }
}

fn comparison(domain: &Domain, op: Comparison, n: i64) -> Domain {
    if domain.proves(op, n) {
        Domain::constant(1)
    } else if domain.restricted(op, n, true).is_none() {
        Domain::constant(0)
    } else {
        Domain::any(Ty::Bool)
    }
}
