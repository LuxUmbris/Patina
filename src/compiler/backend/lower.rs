use inkwell::{
    FloatPredicate, IntPredicate,
    builder::{Builder, BuilderError},
    context::Context,
    module::{Linkage, Module as LlvmModule},
    types::{BasicType, BasicTypeEnum},
    values::{BasicValueEnum, FunctionValue},
};

use crate::compiler::mir::{
    self, Callee, Comparison, Instruction, Module, Operand, Terminator, Ty,
};

// Unit is represented by the absence of an SSA value, not by an LLVM integer.
type Scalar<'ctx> = Option<BasicValueEnum<'ctx>>;

fn scalar_type(context: &Context, ty: Ty) -> Option<BasicTypeEnum<'_>> {
    match ty {
        Ty::Unit | Ty::Never => None,
        Ty::Bool => Some(context.bool_type().into()),
        Ty::I8 => Some(context.i8_type().into()),
        Ty::I16 => Some(context.i16_type().into()),
        Ty::I32 => Some(context.i32_type().into()),
        Ty::I64 => Some(context.i64_type().into()),
        Ty::I128 => Some(context.i128_type().into()),
        Ty::U8 => Some(context.i8_type().into()),
        Ty::U16 => Some(context.i16_type().into()),
        Ty::U32 => Some(context.i32_type().into()),
        Ty::U64 => Some(context.i64_type().into()),
        Ty::U128 => Some(context.i128_type().into()),
        Ty::F32 => Some(context.f32_type().into()),
        Ty::F64 => Some(context.f64_type().into()),
    }
}

fn required_value(value: Scalar<'_>) -> Result<BasicValueEnum<'_>, String> {
    value.ok_or_else(|| "expected a scalar value in MIR, found unit".into())
}

fn build_error(error: BuilderError) -> String {
    format!("LLVM instruction emission failed: {error}")
}

pub(super) fn lower<'ctx>(
    context: &'ctx Context,
    module: &LlvmModule<'ctx>,
    program: &Module,
) -> Result<(), String> {
    // Declare the complete call graph before building any bodies. The private
    // names cannot collide with each other or the process entry symbol.
    let mut functions = Vec::with_capacity(program.functions.len());
    for (id, function) in program.functions.iter().enumerate() {
        let params = function
            .params
            .iter()
            .map(|&ty| {
                scalar_type(context, ty)
                    .map(Into::into)
                    .ok_or_else(|| "unit parameter in MIR".to_owned())
            })
            .collect::<Result<Vec<_>, _>>()?;
        let ty = match scalar_type(context, function.result) {
            Some(ty) => ty.fn_type(&params, false),
            None => context.void_type().fn_type(&params, false),
        };
        functions.push(module.add_function(
            &format!("__patina_fn_{id}"),
            ty,
            Some(Linkage::Internal),
        ));
    }

    let c_imports = program
        .c_imports
        .iter()
        .map(|item| {
            let params = vec![context.i32_type().into(); item.params.len()];
            let ty = match item.result {
                Ty::I32 => context.i32_type().fn_type(&params, false),
                Ty::Unit => context.void_type().fn_type(&params, false),
                _ => unreachable!("checked C result type"),
            };
            module.add_function(&item.symbol, ty, Some(Linkage::External))
        })
        .collect::<Vec<_>>();
    let builder = context.create_builder();
    for (&function, body) in functions.iter().zip(&program.functions) {
        lower_body(context, &builder, &functions, &c_imports, function, body)?;
        if let Some(symbol) = &body.c_export {
            // Only foreign callers use the public symbol; Patina calls remain local.
            let export = module.add_function(symbol, function.get_type(), Some(Linkage::External));
            builder.position_at_end(context.append_basic_block(export, "entry"));
            let args = export.get_param_iter().map(Into::into).collect::<Vec<_>>();
            let call = builder
                .build_call(function, &args, "")
                .map_err(build_error)?;
            let result = call.try_as_basic_value().basic();
            builder
                .build_return(
                    result
                        .as_ref()
                        .map(|value| value as &dyn inkwell::values::BasicValue),
                )
                .map_err(build_error)?;
        }
    }

    if let Some(id) = program.main {
        let main = program
            .functions
            .get(id)
            .ok_or_else(|| "invalid main function ID in MIR".to_owned())?;
        if !main.params.is_empty() || !matches!(main.result, Ty::Unit | Ty::I32) {
            return Err("`main` must take no arguments and return `()` or `i32`".into());
        }
        let i32_type = context.i32_type();
        let entry = module.add_function("main", i32_type.fn_type(&[], false), None);
        builder.position_at_end(context.append_basic_block(entry, "entry"));
        let callee = functions[id];
        let result = if main.result == Ty::Unit {
            builder.build_call(callee, &[], "").map_err(build_error)?;
            i32_type.const_zero()
        } else {
            let call = builder
                .build_call(callee, &[], "status")
                .map_err(build_error)?;
            let value = call
                .try_as_basic_value()
                .basic()
                .ok_or_else(|| "expected `i32` from the Patina main function".to_owned())?;
            value.into_int_value()
        };
        builder.build_return(Some(&result)).map_err(build_error)?;
    }
    Ok(())
}

fn lower_body<'ctx>(
    context: &'ctx Context,
    builder: &Builder<'ctx>,
    functions: &[FunctionValue<'ctx>],
    c_imports: &[FunctionValue<'ctx>],
    function: FunctionValue<'ctx>,
    body: &mir::Function,
) -> Result<(), String> {
    let mut values = vec![None; body.value_count];
    for (id, value) in function.get_param_iter().enumerate() {
        values[id] = Some(value);
    }
    let blocks: Vec<_> = (0..body.blocks.len())
        .map(|id| context.append_basic_block(function, &format!("bb{id}")))
        .collect();
    builder.position_at_end(blocks[0]);
    let locals = body
        .locals
        .iter()
        .enumerate()
        .map(|(index, local)| {
            scalar_type(context, local.ty)
                .map(|ty| {
                    builder
                        .build_alloca(ty, &format!("p{index}"))
                        .map(|ptr| (ty, ptr))
                })
                .transpose()
        })
        .collect::<Result<Vec<_>, _>>()
        .map_err(build_error)?;
    let mut phis = vec![None; blocks.len()];
    for (index, block) in body.blocks.iter().enumerate() {
        if let Some((id, ty)) = block.parameter {
            builder.position_at_end(blocks[index]);
            let ty = scalar_type(context, ty).ok_or("unit block parameter in MIR")?;
            let phi = builder.build_phi(ty, "join").map_err(build_error)?;
            values[id.0] = Some(phi.as_basic_value());
            phis[index] = Some(phi);
        }
    }

    for (index, block) in body.blocks.iter().enumerate() {
        let current = blocks[index];
        builder.position_at_end(current);
        for instruction in &block.instructions {
            let read = |operand| required_value(operand_value(context, &values, operand)?);
            match instruction {
                Instruction::Load(result, access, _) => match (result, locals[access.place.0]) {
                    (Some(id), Some((ty, ptr))) => {
                        let value = builder.build_load(ty, ptr, "load").map_err(build_error)?;
                        values[id.0] = Some(value);
                    }
                    (None, None) => {}
                    _ => return Err("MIR load does not match local storage".into()),
                },
                Instruction::Store(access, operand, _) => {
                    match (
                        locals[access.place.0],
                        operand_value(context, &values, *operand)?,
                    ) {
                        (Some((_, ptr)), Some(value)) => {
                            builder.build_store(ptr, value).map_err(build_error)?;
                        }
                        (None, None) => {}
                        _ => return Err("MIR store does not match local storage".into()),
                    }
                }
                Instruction::Borrow(..) | Instruction::EndBorrow(..) => {}
                Instruction::Compare(id, op, lhs, rhs) => {
                    let value = match (read(*lhs)?, read(*rhs)?) {
                        (BasicValueEnum::IntValue(lhs), BasicValueEnum::IntValue(rhs)) => {
                            let predicate = match op {
                                Comparison::Eq => IntPredicate::EQ,
                                Comparison::Ne => IntPredicate::NE,
                                Comparison::Lt => IntPredicate::SLT,
                                Comparison::Le => IntPredicate::SLE,
                                Comparison::Gt => IntPredicate::SGT,
                                Comparison::Ge => IntPredicate::SGE,
                            };
                            builder.build_int_compare(predicate, lhs, rhs, "cmp")
                        }
                        (BasicValueEnum::FloatValue(lhs), BasicValueEnum::FloatValue(rhs)) => {
                            let predicate = match op {
                                Comparison::Eq => FloatPredicate::OEQ,
                                Comparison::Ne => FloatPredicate::UNE,
                                Comparison::Lt => FloatPredicate::OLT,
                                Comparison::Le => FloatPredicate::OLE,
                                Comparison::Gt => FloatPredicate::OGT,
                                Comparison::Ge => FloatPredicate::OGE,
                            };
                            builder.build_float_compare(predicate, lhs, rhs, "cmp")
                        }
                        _ => return Err("invalid MIR comparison operand types".into()),
                    };
                    values[id.0] = Some(value.map_err(build_error)?.into());
                }
                Instruction::DivideF32(id, lhs, rhs) => {
                    let value = builder
                        .build_float_div(
                            read(*lhs)?.into_float_value(),
                            read(*rhs)?.into_float_value(),
                            "divide",
                        )
                        .map_err(build_error)?;
                    values[id.0] = Some(value.into());
                }
                Instruction::DivideI32(id, lhs, rhs, _) => {
                    let value = builder
                        .build_int_signed_div(
                            read(*lhs)?.into_int_value(),
                            read(*rhs)?.into_int_value(),
                            "divide",
                        )
                        .map_err(build_error)?;
                    values[id.0] = Some(value.into());
                }
                Instruction::Call(result, callee, args, _) => {
                    let args = args
                        .iter()
                        .map(|&arg| read(arg).map(Into::into))
                        .collect::<Result<Vec<_>, _>>()?;
                    let name = if result.is_some() { "call" } else { "" };
                    let target = match callee {
                        Callee::Defined(id) => functions[*id],
                        Callee::CImport(id) => c_imports[*id],
                    };
                    let call = builder
                        .build_call(target, &args, name)
                        .map_err(build_error)?;
                    if let Some((id, _)) = result {
                        let Some(value) = call.try_as_basic_value().basic() else {
                            return Err("expected a scalar result from MIR call".into());
                        };
                        values[id.0] = Some(value);
                    }
                }
            }
        }
        let read = |operand| operand_value(context, &values, operand);
        match block.terminator {
            Terminator::Branch(condition, yes, no) => builder.build_conditional_branch(
                required_value(read(condition)?)?.into_int_value(),
                blocks[yes.0],
                blocks[no.0],
            ),
            Terminator::Goto(target, operand) => {
                match (phis[target.0], read(operand)?) {
                    (Some(phi), Some(value)) => phi.add_incoming(&[(&value, current)]),
                    (None, None) => {}
                    _ => return Err("MIR edge does not match its block parameter".into()),
                }
                builder.build_unconditional_branch(blocks[target.0])
            }
            Terminator::Return(operand, _) => match read(operand)? {
                Some(value) => builder.build_return(Some(&value)),
                None => builder.build_return(None),
            },
        }
        .map_err(build_error)?;
    }
    Ok(())
}

fn operand_value<'ctx>(
    context: &'ctx Context,
    values: &[Scalar<'ctx>],
    operand: Operand,
) -> Result<Scalar<'ctx>, String> {
    Ok(match operand {
        Operand::Unit => None,
        Operand::Bool(value) => Some(
            context
                .bool_type()
                .const_int(u64::from(value), false)
                .into(),
        ),
        Operand::I8(value) => Some(
            context
                .i8_type()
                .const_int(value as u8 as u64, false)
                .into(),
        ),
        Operand::I16(value) => Some(
            context
                .i16_type()
                .const_int(value as u16 as u64, false)
                .into(),
        ),
        Operand::I32(value) => Some(
            context
                .i32_type()
                .const_int(value as u32 as u64, false)
                .into(),
        ),
        Operand::I64(value) => Some(context.i64_type().const_int(value as u64, false).into()),
        Operand::I128(value) => Some(
            context
                .i128_type()
                .const_int(value as u128 as u64, false)
                .into(),
        ),
        Operand::U8(value) => Some(context.i8_type().const_int(value as u64, false).into()),
        Operand::U16(value) => Some(context.i16_type().const_int(value as u64, false).into()),
        Operand::U32(value) => Some(context.i32_type().const_int(value as u64, false).into()),
        Operand::U64(value) => Some(context.i64_type().const_int(value as u64, false).into()),
        Operand::U128(value) => Some(
            context
                .i128_type()
                .const_int(value as u128 as u64, false)
                .into(),
        ),
        Operand::Integer(value) => Some(
            context
                .i128_type()
                .const_int(value as u128 as u64, false)
                .into(),
        ),
        Operand::F32(value) => Some(context.f32_type().const_float(f64::from(value)).into()),
        Operand::F64(value) => Some(context.f64_type().const_float(value).into()),
        Operand::Value(id) => {
            Some(values[id.0].ok_or_else(|| format!("undefined MIR value %{}", id.0))?)
        }
    })
}
