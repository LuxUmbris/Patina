use super::{
    error::{Diagnostic, LocatedDiagnostic},
    mir::{BlockId, BorrowKind, Function, Instruction, Module, Terminator},
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Init {
    Never,
    Always,
    Maybe,
}

#[derive(Clone, Copy)]
struct PlaceState {
    init: Init,
    loans: Loans,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Loans {
    Shared(usize),
    Exclusive(usize),
}

pub(super) fn check(program: &Module) -> Result<(), LocatedDiagnostic> {
    for function in &program.functions {
        check_function(function).map_err(|error| error.in_file(function.file))?;
    }
    Ok(())
}

fn check_function(function: &Function) -> Result<(), Diagnostic> {
    if function.locals.is_empty() {
        return Ok(());
    }
    let mut incoming = vec![None; function.blocks.len()];
    incoming[0] = Some(vec![
        PlaceState {
            init: Init::Never,
            loans: Loans::Shared(0),
        };
        function.locals.len()
    ]);
    // MIR numbers every predecessor before its successors in this acyclic slice.
    for (index, block) in function.blocks.iter().enumerate() {
        let Some(mut state) = incoming[index].take() else {
            continue;
        };
        for instruction in &block.instructions {
            match instruction {
                Instruction::Load(_, access, span) => {
                    let slot = state[access.place.0];
                    let name = &function.locals[access.place.0].name;
                    if slot.init != Init::Always {
                        return Err(Diagnostic::new(
                            span.clone(),
                            format!("binding `{name}` may be uninitialized"),
                        ));
                    }
                    match access.loan {
                        None if matches!(slot.loans, Loans::Exclusive(_)) => {
                            return Err(Diagnostic::new(
                                span.clone(),
                                format!("cannot read `{name}` while it is mutably borrowed"),
                            ));
                        }
                        Some(loan) if matches!(slot.loans, Loans::Exclusive(active) if active != loan.id) =>
                        {
                            return Err(Diagnostic::new(
                                span.clone(),
                                format!("cannot access `{name}` through a suspended loan"),
                            ));
                        }
                        _ => {}
                    }
                }
                Instruction::Borrow(source, loan, span) => {
                    let place = source.place;
                    let slot = &mut state[place.0];
                    let name = &function.locals[place.0].name;
                    if slot.init != Init::Always {
                        return Err(Diagnostic::new(
                            span.clone(),
                            format!("binding `{name}` may be uninitialized"),
                        ));
                    }
                    if let Some(parent) = source.loan {
                        if slot.loans != Loans::Exclusive(parent.id) {
                            return Err(Diagnostic::new(
                                span.clone(),
                                format!("cannot reborrow `{name}` through a suspended loan"),
                            ));
                        }
                        slot.loans = Loans::Exclusive(loan.id);
                        continue;
                    }
                    slot.loans = match (slot.loans, loan.kind) {
                        (Loans::Exclusive(_), _) => {
                            return Err(Diagnostic::new(
                                span.clone(),
                                format!("cannot borrow `{name}` while it is mutably borrowed"),
                            ));
                        }
                        (Loans::Shared(n), BorrowKind::Shared) => Loans::Shared(n + 1),
                        (Loans::Shared(0), BorrowKind::Mutable) => Loans::Exclusive(loan.id),
                        (Loans::Shared(_), BorrowKind::Mutable) => {
                            return Err(Diagnostic::new(
                                span.clone(),
                                format!(
                                    "cannot mutably borrow `{name}` while it is shared-borrowed"
                                ),
                            ));
                        }
                    };
                }
                Instruction::EndBorrow(source, loan) => {
                    let loans = &mut state[source.place.0].loans;
                    *loans = match (*loans, source.loan) {
                        (Loans::Exclusive(id), parent) if id == loan.id => {
                            parent.map_or(Loans::Shared(0), |p| Loans::Exclusive(p.id))
                        }
                        (Loans::Shared(n), None) if n != 0 && loan.kind == BorrowKind::Shared => {
                            Loans::Shared(n - 1)
                        }
                        _ => unreachable!("loan end must match an active loan"),
                    };
                }
                Instruction::Store(access, _, span) => {
                    let local = &function.locals[access.place.0];
                    let slot = &mut state[access.place.0];
                    if let Some(loan) = access.loan {
                        if slot.loans != Loans::Exclusive(loan.id) {
                            return Err(Diagnostic::new(
                                span.clone(),
                                format!("cannot access `{}` through a suspended loan", local.name),
                            ));
                        }
                    } else {
                        assert!(
                            access.loan.is_none(),
                            "shared loans never grant write access"
                        );
                        let conflict = match slot.loans {
                            Loans::Exclusive(_) => Some("mutably borrowed"),
                            Loans::Shared(0) => None,
                            Loans::Shared(_) => Some("shared-borrowed"),
                        };
                        if let Some(conflict) = conflict {
                            return Err(Diagnostic::new(
                                span.clone(),
                                format!("cannot assign to `{}` while it is {conflict}", local.name),
                            ));
                        }
                    }
                    if !local.mutable && slot.init != Init::Never {
                        return Err(Diagnostic::new(
                            span.clone(),
                            format!("cannot assign twice to immutable binding `{}`", local.name),
                        ));
                    }
                    slot.init = Init::Always;
                }
                _ => {}
            }
        }
        let mut propagate = |target: BlockId, state: Vec<PlaceState>| {
            assert!(
                target.0 > index,
                "initialization analysis needs topologically ordered MIR"
            );
            match &mut incoming[target.0] {
                Some(joined) => {
                    for (left, right) in joined.iter_mut().zip(state) {
                        // Branch-local loans end before the join, leaving only enclosing loans.
                        assert_eq!(left.loans, right.loans);
                        if left.init != right.init {
                            left.init = Init::Maybe;
                        }
                    }
                }
                slot @ None => *slot = Some(state),
            }
        };
        match block.terminator {
            Terminator::Branch(_, yes, no) => {
                propagate(yes, state.clone());
                propagate(no, state);
            }
            Terminator::Goto(target, _) => propagate(target, state),
            Terminator::Return(..) => {}
        }
    }
    Ok(())
}
