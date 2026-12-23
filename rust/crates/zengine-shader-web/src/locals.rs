//! Eliminates non-constructible `LocalVariable` spills created by `naga::front::spv` when pointers, images, or
//! samplers cross control-flow blocks (e.g. a cbuffer property read after an early `return` or `if` branch).

use std::collections::{HashMap, HashSet};

use naga::proc::{ResolveContext, ResolveError, TypeResolution};
use naga::{
    Arena, AtomicFunction, Block, CooperativeData, Expression, Function, GatherMode, Handle, LocalVariable, Module,
    Range, RayPipelineFunction, RayQueryFunction, SampleLevel, Scalar, Span, Statement, Type, TypeInner, UniqueArena,
};

/// Whether `ty` may legally back a `LocalVariable` in Naga IR (`TypeFlags::CONSTRUCTIBLE`).
fn is_constructible(types: &UniqueArena<Type>, ty: Handle<Type>) -> bool {
    match &types[ty].inner {
        TypeInner::Scalar(_) | TypeInner::Vector { .. } | TypeInner::Matrix { .. } => true,
        TypeInner::Array { base, size: naga::ArraySize::Constant(_), .. } => is_constructible(types, *base),
        TypeInner::Struct { members, .. } => members.iter().all(|m| is_constructible(types, m.ty)),
        _ => false,
    }
}

/// Rewrites any function in `module` whose SPIR-V import spilled a pointer, image, or sampler into a `LocalVariable`.
pub(crate) fn fix_non_constructible_locals(module: &mut Module) {
    let any_bad = module
        .functions
        .iter()
        .map(|(_, f)| f)
        .chain(module.entry_points.iter().map(|e| &e.function))
        .any(|f| f.local_variables.iter().any(|(_, lv)| !is_constructible(&module.types, lv.ty)));
    if !any_bad {
        return;
    }

    let mut fn_plans = Vec::new();
    for (fh, f) in module.functions.iter() {
        if let Some(plan) = plan_function(module, f) {
            fn_plans.push((Some(fh), 0, plan));
        }
    }
    for (ei, e) in module.entry_points.iter().enumerate() {
        if let Some(plan) = plan_function(module, &e.function) {
            fn_plans.push((None, ei, plan));
        }
    }
    if fn_plans.is_empty() {
        return;
    }

    let u32_ty = module.types.insert(Type { name: None, inner: TypeInner::Scalar(Scalar::U32) }, Span::UNDEFINED);
    let mut scalar_types: HashMap<Scalar, Handle<Type>> = HashMap::new();
    scalar_types.insert(Scalar::U32, u32_ty);
    for (_, _, plan) in &fn_plans {
        for &(_, _, _, scalar) in &plan.dyn_indices {
            scalar_types.entry(scalar).or_insert_with(|| {
                module.types.insert(Type { name: None, inner: TypeInner::Scalar(scalar) }, Span::UNDEFINED)
            });
        }
    }

    for (fh, ei, plan) in fn_plans {
        let f = match fh {
            Some(h) => &mut module.functions[h],
            None => &mut module.entry_points[ei].function,
        };
        apply_plan(f, &plan, u32_ty, &scalar_types);
    }
}

type DynIndex = (Handle<LocalVariable>, Handle<Expression>, Handle<Expression>, Scalar);
type RootSpills = HashMap<Handle<LocalVariable>, Vec<(Handle<Expression>, Handle<Expression>)>>;

struct FnPlan {
    /// Eliminated local -> (originating root local whose Store block defines the chain, root expression handle).
    eliminated: HashMap<Handle<LocalVariable>, (Handle<LocalVariable>, Handle<Expression>)>,
    /// Dynamic `Access::index` values to spill into constructible locals:
    /// (originating root local, access expression handle, index expression handle, scalar type).
    dyn_indices: Vec<DynIndex>,
}

fn plan_function(module: &Module, f: &Function) -> Option<FnPlan> {
    let n_locals = f.local_variables.len();
    let mut is_bad = vec![false; n_locals];
    let mut bad_list = Vec::new();
    for (h, lv) in f.local_variables.iter() {
        if !is_constructible(&module.types, lv.ty) {
            is_bad[h.index()] = true;
            bad_list.push(h);
        }
    }
    if bad_list.is_empty() {
        return None;
    }

    // Record stores and check that bad locals are only used in Store.pointer / Load.pointer.
    let mut stores: HashMap<Handle<LocalVariable>, Vec<Handle<Expression>>> = HashMap::new();
    let mut forbidden = vec![false; n_locals];
    let local_of_ptr = |p: Handle<Expression>| match f.expressions[p] {
        Expression::LocalVariable(lv) if is_bad[lv.index()] => Some(lv),
        _ => None,
    };

    collect_stores(&f.body, &local_of_ptr, &mut stores);

    for (_, expr) in f.expressions.iter() {
        visit_expr_handles(expr, &mut |child| {
            if let Some(lv) = local_of_ptr(child)
                && !matches!(*expr, Expression::Load { pointer } if pointer == child)
            {
                forbidden[lv.index()] = true;
            }
        });
    }
    check_body_lv_uses(&f.body, &local_of_ptr, &mut forbidden);

    let candidates: HashMap<Handle<LocalVariable>, Handle<Expression>> = bad_list
        .iter()
        .copied()
        .filter(|lv| !forbidden[lv.index()] && stores.get(lv).is_some_and(|v| v.len() == 1))
        .map(|lv| (lv, stores[&lv][0]))
        .collect();
    if candidates.is_empty() {
        return None;
    }

    let mut resolved = HashMap::new();
    for &lv in candidates.keys() {
        let mut cur_lv = lv;
        let mut cur_val = candidates[&lv];
        let mut seen = HashSet::new();
        seen.insert(lv);
        let ok = loop {
            if let Expression::Load { pointer } = f.expressions[cur_val]
                && let Some(prev_lv) = local_of_ptr(pointer)
                && candidates.contains_key(&prev_lv)
                && seen.insert(prev_lv)
            {
                cur_lv = prev_lv;
                cur_val = candidates[&prev_lv];
                continue;
            }
            break is_rematerializable(&f.expressions, cur_val);
        };
        if ok {
            resolved.insert(lv, (cur_lv, cur_val));
        }
    }
    if resolved.is_empty() {
        return None;
    }

    let ctx = ResolveContext::with_locals(module, &f.local_variables, &f.arguments);
    let mut type_cache: Vec<Option<TypeResolution>> = vec![None; f.expressions.len()];
    let mut seen_dyn: HashSet<(Handle<LocalVariable>, Handle<Expression>)> = HashSet::new();
    let mut dyn_indices = Vec::new();

    for &(root_lv, root_expr) in resolved.values() {
        collect_dyn_indices(&f.expressions, root_expr, root_lv, &mut |lv, access_h, idx_h| {
            if !f.expressions[idx_h].needs_pre_emit() && seen_dyn.insert((lv, access_h)) {
                let scalar = resolve_scalar(&f.expressions, &ctx, &mut type_cache, idx_h).unwrap_or(Scalar::I32);
                dyn_indices.push((lv, access_h, idx_h, scalar));
            }
        });
    }

    Some(FnPlan { eliminated: resolved, dyn_indices })
}

fn collect_stores(
    block: &Block,
    local_of_ptr: &impl Fn(Handle<Expression>) -> Option<Handle<LocalVariable>>,
    stores: &mut HashMap<Handle<LocalVariable>, Vec<Handle<Expression>>>,
) {
    for stmt in block.iter() {
        match stmt {
            Statement::Block(b) => collect_stores(b, local_of_ptr, stores),
            Statement::If { accept, reject, .. } => {
                collect_stores(accept, local_of_ptr, stores);
                collect_stores(reject, local_of_ptr, stores);
            }
            Statement::Switch { cases, .. } => cases.iter().for_each(|c| collect_stores(&c.body, local_of_ptr, stores)),
            Statement::Loop { body, continuing, .. } => {
                collect_stores(body, local_of_ptr, stores);
                collect_stores(continuing, local_of_ptr, stores);
            }
            Statement::Store { pointer, value } => {
                if let Some(lv) = local_of_ptr(*pointer) {
                    stores.entry(lv).or_default().push(*value);
                }
            }
            _ => {}
        }
    }
}

fn check_body_lv_uses(
    block: &Block,
    local_of_ptr: &impl Fn(Handle<Expression>) -> Option<Handle<LocalVariable>>,
    forbidden: &mut [bool],
) {
    for stmt in block.iter() {
        match stmt {
            Statement::Block(b) => check_body_lv_uses(b, local_of_ptr, forbidden),
            Statement::If { condition, accept, reject } => {
                if let Some(lv) = local_of_ptr(*condition) {
                    forbidden[lv.index()] = true;
                }
                check_body_lv_uses(accept, local_of_ptr, forbidden);
                check_body_lv_uses(reject, local_of_ptr, forbidden);
            }
            Statement::Switch { selector, cases } => {
                if let Some(lv) = local_of_ptr(*selector) {
                    forbidden[lv.index()] = true;
                }
                cases.iter().for_each(|c| check_body_lv_uses(&c.body, local_of_ptr, forbidden));
            }
            Statement::Loop { body, continuing, break_if } => {
                if let Some(h) = *break_if
                    && let Some(lv) = local_of_ptr(h)
                {
                    forbidden[lv.index()] = true;
                }
                check_body_lv_uses(body, local_of_ptr, forbidden);
                check_body_lv_uses(continuing, local_of_ptr, forbidden);
            }
            Statement::Store { pointer: _, value } => {
                if let Some(lv) = local_of_ptr(*value) {
                    forbidden[lv.index()] = true;
                }
            }
            other => {
                visit_stmt_handles(other, &mut |h| {
                    if let Some(lv) = local_of_ptr(h) {
                        forbidden[lv.index()] = true;
                    }
                });
            }
        }
    }
}

fn is_rematerializable(exprs: &Arena<Expression>, h: Handle<Expression>) -> bool {
    match &exprs[h] {
        e if e.needs_pre_emit() => true,
        Expression::AccessIndex { base, .. } | Expression::Access { base, .. } => is_rematerializable(exprs, *base),
        Expression::Load { pointer } => is_rematerializable(exprs, *pointer),
        Expression::Swizzle { vector, .. } => is_rematerializable(exprs, *vector),
        _ => false,
    }
}

fn collect_dyn_indices(
    exprs: &Arena<Expression>,
    h: Handle<Expression>,
    root_lv: Handle<LocalVariable>,
    on_dyn: &mut impl FnMut(Handle<LocalVariable>, Handle<Expression>, Handle<Expression>),
) {
    match exprs[h] {
        Expression::AccessIndex { base, .. } => collect_dyn_indices(exprs, base, root_lv, on_dyn),
        Expression::Access { base, index } => {
            collect_dyn_indices(exprs, base, root_lv, on_dyn);
            on_dyn(root_lv, h, index);
        }
        Expression::Load { pointer } => collect_dyn_indices(exprs, pointer, root_lv, on_dyn),
        Expression::Swizzle { vector, .. } => collect_dyn_indices(exprs, vector, root_lv, on_dyn),
        _ => {}
    }
}

fn resolve_scalar(
    exprs: &Arena<Expression>,
    ctx: &ResolveContext<'_>,
    cache: &mut [Option<TypeResolution>],
    h: Handle<Expression>,
) -> Result<Scalar, ResolveError> {
    if cache[h.index()].is_none() {
        let mut children = Vec::new();
        visit_expr_handles(&exprs[h], &mut |c| children.push(c));
        for c in children {
            let _ = resolve_scalar(exprs, ctx, cache, c);
        }
        let res = ctx.resolve(&exprs[h], |c| cache[c.index()].as_ref().ok_or(ResolveError::InvalidScalar(c)))?;
        cache[h.index()] = Some(res);
    }
    let res = cache[h.index()].as_ref().ok_or(ResolveError::InvalidScalar(h))?;
    res.inner_with(ctx.types).scalar().ok_or(ResolveError::InvalidScalar(h))
}

fn apply_plan(f: &mut Function, plan: &FnPlan, u32_ty: Handle<Type>, scalar_types: &HashMap<Scalar, Handle<Type>>) {
    let orig_exprs = std::mem::take(&mut f.expressions);
    let mut new_exprs = Arena::new();

    // Allocate constructible spill locals for dynamic Access indices first (pre-emit LocalVariable handles).
    let mut idx_ptrs: HashMap<(Handle<LocalVariable>, Handle<Expression>), Handle<Expression>> = HashMap::new();
    let mut by_root_lv: RootSpills = HashMap::new();
    for &(root_lv, access_h, idx_h, scalar) in &plan.dyn_indices {
        let lv = f
            .local_variables
            .append(LocalVariable { name: None, ty: scalar_types[&scalar], init: None }, Span::default());
        let ptr = new_exprs.append(Expression::LocalVariable(lv), Span::default());
        idx_ptrs.insert((root_lv, access_h), ptr);
        by_root_lv.entry(root_lv).or_default().push((idx_h, ptr));
    }

    let mut old_to_new: Vec<Option<Handle<Expression>>> = vec![None; orig_exprs.len()];
    // Copy pre-emit expressions first so every rematerialized expression can point to them safely.
    for (old_h, expr) in orig_exprs.iter() {
        if expr.needs_pre_emit() {
            let nh = new_exprs.append(expr.clone(), orig_exprs.get_span(old_h));
            old_to_new[old_h.index()] = Some(nh);
        }
    }

    let mut emit_ranges: Vec<Option<std::ops::Range<u32>>> = vec![None; orig_exprs.len()];
    for (old_h, expr) in orig_exprs.iter() {
        if expr.needs_pre_emit() {
            continue;
        }
        if let Expression::Load { pointer } = *expr
            && let Expression::LocalVariable(lv) = orig_exprs[pointer]
            && let Some(&(root_lv, root_h)) = plan.eliminated.get(&lv)
        {
            if orig_exprs[root_h].needs_pre_emit() {
                old_to_new[old_h.index()] = old_to_new[root_h.index()];
                emit_ranges[old_h.index()] = None;
            } else {
                let start = new_exprs.len() as u32;
                let span = orig_exprs.get_span(old_h);
                let nh = materialize_chain(root_h, root_lv, &orig_exprs, &old_to_new, &idx_ptrs, &mut new_exprs, span);
                let end = new_exprs.len() as u32;
                old_to_new[old_h.index()] = Some(nh);
                emit_ranges[old_h.index()] = Some(start..end);
            }
        } else {
            let mut mapped = expr.clone();
            visit_expr_handles_mut(&mut mapped, &mut |h| *h = old_to_new[h.index()].expect("mapped expr"));
            let nh = new_exprs.append(mapped, orig_exprs.get_span(old_h));
            let pos = nh.index() as u32;
            old_to_new[old_h.index()] = Some(nh);
            emit_ranges[old_h.index()] = Some(pos..pos + 1);
        }
    }

    f.expressions = new_exprs;
    let old_named = std::mem::take(&mut f.named_expressions);
    for (h, name) in old_named {
        if let Some(nh) = old_to_new.get(h.index()).copied().flatten() {
            f.named_expressions.insert(nh, name);
        }
    }

    let body = std::mem::take(&mut f.body);
    f.body = rewrite_block(body, &orig_exprs, &f.expressions, plan, &by_root_lv, &old_to_new, &emit_ranges);

    for &lv in plan.eliminated.keys() {
        f.local_variables[lv].ty = u32_ty;
        f.local_variables[lv].init = None;
    }
}

fn materialize_chain(
    h: Handle<Expression>,
    root_lv: Handle<LocalVariable>,
    orig: &Arena<Expression>,
    old_to_new: &[Option<Handle<Expression>>],
    idx_ptrs: &HashMap<(Handle<LocalVariable>, Handle<Expression>), Handle<Expression>>,
    out: &mut Arena<Expression>,
    span: Span,
) -> Handle<Expression> {
    match &orig[h] {
        e if e.needs_pre_emit() => old_to_new[h.index()].expect("mapped pre-emit"),
        Expression::AccessIndex { base, index } => {
            let base = materialize_chain(*base, root_lv, orig, old_to_new, idx_ptrs, out, span);
            out.append(Expression::AccessIndex { base, index: *index }, span)
        }
        Expression::Access { base, index } => {
            let base = materialize_chain(*base, root_lv, orig, old_to_new, idx_ptrs, out, span);
            let index = if let Some(&ptr) = idx_ptrs.get(&(root_lv, h)) {
                out.append(Expression::Load { pointer: ptr }, span)
            } else {
                old_to_new[index.index()].expect("mapped index")
            };
            out.append(Expression::Access { base, index }, span)
        }
        Expression::Load { pointer } => {
            let pointer = materialize_chain(*pointer, root_lv, orig, old_to_new, idx_ptrs, out, span);
            out.append(Expression::Load { pointer }, span)
        }
        Expression::Swizzle { size, vector, pattern } => {
            let vector = materialize_chain(*vector, root_lv, orig, old_to_new, idx_ptrs, out, span);
            out.append(Expression::Swizzle { size: *size, vector, pattern: *pattern }, span)
        }
        _ => old_to_new[h.index()].expect("mapped expr"),
    }
}

fn rewrite_block(
    block: Block,
    orig_exprs: &Arena<Expression>,
    new_exprs: &Arena<Expression>,
    plan: &FnPlan,
    by_root_lv: &RootSpills,
    old_to_new: &[Option<Handle<Expression>>],
    emit_ranges: &[Option<std::ops::Range<u32>>],
) -> Block {
    let mut out = Block::new();
    let map = |h: Handle<Expression>| old_to_new[h.index()].expect("mapped expr");
    for (stmt, span) in block.span_into_iter() {
        match stmt {
            Statement::Emit(range) => {
                let mut cur: Option<std::ops::Range<u32>> = None;
                for h in range {
                    let Some(r) = emit_ranges[h.index()].clone() else { continue };
                    if r.is_empty() {
                        continue;
                    }
                    match &mut cur {
                        Some(prev) if prev.end == r.start => prev.end = r.end,
                        Some(prev) => {
                            let flushed = std::mem::replace(prev, r);
                            out.push(Statement::Emit(Range::from_index_range(flushed, new_exprs)), span);
                        }
                        None => cur = Some(r),
                    }
                }
                if let Some(r) = cur {
                    out.push(Statement::Emit(Range::from_index_range(r, new_exprs)), span);
                }
            }
            Statement::Store { pointer, value } => {
                if let Expression::LocalVariable(lv) = orig_exprs[pointer]
                    && plan.eliminated.contains_key(&lv)
                {
                    if let Some(spills) = by_root_lv.get(&lv) {
                        for &(idx_h, idx_ptr) in spills {
                            out.push(Statement::Store { pointer: idx_ptr, value: map(idx_h) }, span);
                        }
                    }
                } else {
                    out.push(Statement::Store { pointer: map(pointer), value: map(value) }, span);
                }
            }
            Statement::Block(b) => out.push(
                Statement::Block(rewrite_block(b, orig_exprs, new_exprs, plan, by_root_lv, old_to_new, emit_ranges)),
                span,
            ),
            Statement::If { condition, accept, reject } => out.push(
                Statement::If {
                    condition: map(condition),
                    accept: rewrite_block(accept, orig_exprs, new_exprs, plan, by_root_lv, old_to_new, emit_ranges),
                    reject: rewrite_block(reject, orig_exprs, new_exprs, plan, by_root_lv, old_to_new, emit_ranges),
                },
                span,
            ),
            Statement::Switch { selector, cases } => out.push(
                Statement::Switch {
                    selector: map(selector),
                    cases: cases
                        .into_iter()
                        .map(|mut c| {
                            c.body =
                                rewrite_block(c.body, orig_exprs, new_exprs, plan, by_root_lv, old_to_new, emit_ranges);
                            c
                        })
                        .collect(),
                },
                span,
            ),
            Statement::Loop { body, continuing, break_if } => out.push(
                Statement::Loop {
                    body: rewrite_block(body, orig_exprs, new_exprs, plan, by_root_lv, old_to_new, emit_ranges),
                    continuing: rewrite_block(
                        continuing,
                        orig_exprs,
                        new_exprs,
                        plan,
                        by_root_lv,
                        old_to_new,
                        emit_ranges,
                    ),
                    break_if: break_if.map(map),
                },
                span,
            ),
            mut other => {
                visit_stmt_handles_mut(&mut other, &mut |h| *h = map(*h));
                out.push(other, span);
            }
        }
    }
    out
}

fn visit_expr_handles(expr: &Expression, f: &mut impl FnMut(Handle<Expression>)) {
    match expr {
        Expression::Compose { components, .. } => components.iter().copied().for_each(&mut *f),
        Expression::Access { base, index } => {
            f(*base);
            f(*index);
        }
        Expression::AccessIndex { base, .. } | Expression::ArrayLength(base) => f(*base),
        Expression::Splat { value, .. } => f(*value),
        Expression::Swizzle { vector, .. } => f(*vector),
        Expression::Load { pointer } => f(*pointer),
        Expression::ImageSample { image, sampler, coordinate, array_index, offset, level, depth_ref, .. } => {
            f(*image);
            f(*sampler);
            f(*coordinate);
            array_index.iter().copied().for_each(&mut *f);
            offset.iter().copied().for_each(&mut *f);
            match level {
                SampleLevel::Exact(h) | SampleLevel::Bias(h) => f(*h),
                SampleLevel::Gradient { x, y } => {
                    f(*x);
                    f(*y);
                }
                SampleLevel::Auto | SampleLevel::Zero => {}
            }
            depth_ref.iter().copied().for_each(&mut *f);
        }
        Expression::ImageLoad { image, coordinate, array_index, sample, level } => {
            f(*image);
            f(*coordinate);
            array_index.iter().copied().for_each(&mut *f);
            sample.iter().copied().for_each(&mut *f);
            level.iter().copied().for_each(&mut *f);
        }
        Expression::ImageQuery { image, query } => {
            f(*image);
            if let naga::ImageQuery::Size { level: Some(h) } = query {
                f(*h);
            }
        }
        Expression::Unary { expr: e, .. } | Expression::Derivative { expr: e, .. } | Expression::As { expr: e, .. } => {
            f(*e);
        }
        Expression::Binary { left, right, .. } => {
            f(*left);
            f(*right);
        }
        Expression::Select { condition, accept, reject } => {
            f(*condition);
            f(*accept);
            f(*reject);
        }
        Expression::Relational { argument, .. } => f(*argument),
        Expression::Math { arg, arg1, arg2, arg3, .. } => {
            f(*arg);
            arg1.iter().copied().for_each(&mut *f);
            arg2.iter().copied().for_each(&mut *f);
            arg3.iter().copied().for_each(&mut *f);
        }
        Expression::RayQueryVertexPositions { query, .. } | Expression::RayQueryGetIntersection { query, .. } => {
            f(*query);
        }
        Expression::CooperativeLoad { data: CooperativeData { pointer, stride, .. }, .. } => {
            f(*pointer);
            f(*stride);
        }
        Expression::CooperativeMultiplyAdd { a, b, c } => {
            f(*a);
            f(*b);
            f(*c);
        }
        Expression::Literal(_)
        | Expression::Constant(_)
        | Expression::Override(_)
        | Expression::ZeroValue(_)
        | Expression::FunctionArgument(_)
        | Expression::GlobalVariable(_)
        | Expression::LocalVariable(_)
        | Expression::CallResult(_)
        | Expression::AtomicResult { .. }
        | Expression::WorkGroupUniformLoadResult { .. }
        | Expression::RayQueryProceedResult
        | Expression::SubgroupBallotResult
        | Expression::SubgroupOperationResult { .. } => {}
    }
}

fn visit_stmt_handles(stmt: &Statement, f: &mut impl FnMut(Handle<Expression>)) {
    match stmt {
        Statement::Return { value } => value.iter().copied().for_each(f),
        Statement::Store { pointer, value } => {
            f(*pointer);
            f(*value);
        }
        Statement::ImageStore { image, coordinate, array_index, value } => {
            f(*image);
            f(*coordinate);
            array_index.iter().copied().for_each(&mut *f);
            f(*value);
        }
        Statement::Atomic { pointer, fun, value, result } => {
            f(*pointer);
            if let AtomicFunction::Exchange { compare: Some(c) } = fun {
                f(*c);
            }
            f(*value);
            result.iter().copied().for_each(&mut *f);
        }
        Statement::ImageAtomic { image, coordinate, array_index, value, .. } => {
            f(*image);
            f(*coordinate);
            array_index.iter().copied().for_each(&mut *f);
            f(*value);
        }
        Statement::WorkGroupUniformLoad { pointer, result } => {
            f(*pointer);
            f(*result);
        }
        Statement::Call { arguments, result, .. } => {
            arguments.iter().copied().for_each(&mut *f);
            result.iter().copied().for_each(&mut *f);
        }
        Statement::RayQuery { query, fun } => {
            f(*query);
            match fun {
                RayQueryFunction::Initialize { acceleration_structure, descriptor } => {
                    f(*acceleration_structure);
                    f(*descriptor);
                }
                RayQueryFunction::Proceed { result } => f(*result),
                RayQueryFunction::GenerateIntersection { hit_t } => f(*hit_t),
                RayQueryFunction::ConfirmIntersection | RayQueryFunction::Terminate => {}
            }
        }
        Statement::RayPipelineFunction(RayPipelineFunction::TraceRay {
            acceleration_structure,
            descriptor,
            payload,
        }) => {
            f(*acceleration_structure);
            f(*descriptor);
            f(*payload);
        }
        Statement::SubgroupBallot { result, predicate } => {
            f(*result);
            predicate.iter().copied().for_each(&mut *f);
        }
        Statement::SubgroupGather { mode, argument, result } => {
            match mode {
                GatherMode::Broadcast(h)
                | GatherMode::Shuffle(h)
                | GatherMode::ShuffleDown(h)
                | GatherMode::ShuffleUp(h)
                | GatherMode::ShuffleXor(h)
                | GatherMode::QuadBroadcast(h) => f(*h),
                GatherMode::BroadcastFirst | GatherMode::QuadSwap(_) => {}
            }
            f(*argument);
            f(*result);
        }
        Statement::SubgroupCollectiveOperation { argument, result, .. } => {
            f(*argument);
            f(*result);
        }
        Statement::CooperativeStore { target, data: CooperativeData { pointer, stride, .. } } => {
            f(*target);
            f(*pointer);
            f(*stride);
        }
        Statement::Emit(_)
        | Statement::Block(_)
        | Statement::If { .. }
        | Statement::Switch { .. }
        | Statement::Loop { .. }
        | Statement::Break
        | Statement::Continue
        | Statement::Kill
        | Statement::ControlBarrier(_)
        | Statement::MemoryBarrier(_) => {}
    }
}

fn visit_expr_handles_mut(expr: &mut Expression, f: &mut impl FnMut(&mut Handle<Expression>)) {
    match expr {
        Expression::Compose { components, .. } => components.iter_mut().for_each(&mut *f),
        Expression::Access { base, index } => {
            f(base);
            f(index);
        }
        Expression::AccessIndex { base, .. } | Expression::ArrayLength(base) => f(base),
        Expression::Splat { value, .. } => f(value),
        Expression::Swizzle { vector, .. } => f(vector),
        Expression::Load { pointer } => f(pointer),
        Expression::ImageSample { image, sampler, coordinate, array_index, offset, level, depth_ref, .. } => {
            f(image);
            f(sampler);
            f(coordinate);
            array_index.iter_mut().for_each(&mut *f);
            offset.iter_mut().for_each(&mut *f);
            match level {
                SampleLevel::Exact(h) | SampleLevel::Bias(h) => f(h),
                SampleLevel::Gradient { x, y } => {
                    f(x);
                    f(y);
                }
                SampleLevel::Auto | SampleLevel::Zero => {}
            }
            depth_ref.iter_mut().for_each(&mut *f);
        }
        Expression::ImageLoad { image, coordinate, array_index, sample, level } => {
            f(image);
            f(coordinate);
            array_index.iter_mut().for_each(&mut *f);
            sample.iter_mut().for_each(&mut *f);
            level.iter_mut().for_each(&mut *f);
        }
        Expression::ImageQuery { image, query } => {
            f(image);
            if let naga::ImageQuery::Size { level: Some(h) } = query {
                f(h);
            }
        }
        Expression::Unary { expr: e, .. } | Expression::Derivative { expr: e, .. } | Expression::As { expr: e, .. } => {
            f(e);
        }
        Expression::Binary { left, right, .. } => {
            f(left);
            f(right);
        }
        Expression::Select { condition, accept, reject } => {
            f(condition);
            f(accept);
            f(reject);
        }
        Expression::Relational { argument, .. } => f(argument),
        Expression::Math { arg, arg1, arg2, arg3, .. } => {
            f(arg);
            arg1.iter_mut().for_each(&mut *f);
            arg2.iter_mut().for_each(&mut *f);
            arg3.iter_mut().for_each(&mut *f);
        }
        Expression::RayQueryVertexPositions { query, .. } | Expression::RayQueryGetIntersection { query, .. } => {
            f(query);
        }
        Expression::CooperativeLoad { data: CooperativeData { pointer, stride, .. }, .. } => {
            f(pointer);
            f(stride);
        }
        Expression::CooperativeMultiplyAdd { a, b, c } => {
            f(a);
            f(b);
            f(c);
        }
        Expression::Literal(_)
        | Expression::Constant(_)
        | Expression::Override(_)
        | Expression::ZeroValue(_)
        | Expression::FunctionArgument(_)
        | Expression::GlobalVariable(_)
        | Expression::LocalVariable(_)
        | Expression::CallResult(_)
        | Expression::AtomicResult { .. }
        | Expression::WorkGroupUniformLoadResult { .. }
        | Expression::RayQueryProceedResult
        | Expression::SubgroupBallotResult
        | Expression::SubgroupOperationResult { .. } => {}
    }
}

fn visit_stmt_handles_mut(stmt: &mut Statement, f: &mut impl FnMut(&mut Handle<Expression>)) {
    match stmt {
        Statement::Return { value } => value.iter_mut().for_each(f),
        Statement::Store { pointer, value } => {
            f(pointer);
            f(value);
        }
        Statement::ImageStore { image, coordinate, array_index, value } => {
            f(image);
            f(coordinate);
            array_index.iter_mut().for_each(&mut *f);
            f(value);
        }
        Statement::Atomic { pointer, fun, value, result } => {
            f(pointer);
            if let AtomicFunction::Exchange { compare: Some(c) } = fun {
                f(c);
            }
            f(value);
            result.iter_mut().for_each(&mut *f);
        }
        Statement::ImageAtomic { image, coordinate, array_index, value, .. } => {
            f(image);
            f(coordinate);
            array_index.iter_mut().for_each(&mut *f);
            f(value);
        }
        Statement::WorkGroupUniformLoad { pointer, result } => {
            f(pointer);
            f(result);
        }
        Statement::Call { arguments, result, .. } => {
            arguments.iter_mut().for_each(&mut *f);
            result.iter_mut().for_each(&mut *f);
        }
        Statement::RayQuery { query, fun } => {
            f(query);
            match fun {
                RayQueryFunction::Initialize { acceleration_structure, descriptor } => {
                    f(acceleration_structure);
                    f(descriptor);
                }
                RayQueryFunction::Proceed { result } => f(result),
                RayQueryFunction::GenerateIntersection { hit_t } => f(hit_t),
                RayQueryFunction::ConfirmIntersection | RayQueryFunction::Terminate => {}
            }
        }
        Statement::RayPipelineFunction(RayPipelineFunction::TraceRay {
            acceleration_structure,
            descriptor,
            payload,
        }) => {
            f(acceleration_structure);
            f(descriptor);
            f(payload);
        }
        Statement::SubgroupBallot { result, predicate } => {
            f(result);
            predicate.iter_mut().for_each(&mut *f);
        }
        Statement::SubgroupGather { mode, argument, result } => {
            match mode {
                GatherMode::Broadcast(h)
                | GatherMode::Shuffle(h)
                | GatherMode::ShuffleDown(h)
                | GatherMode::ShuffleUp(h)
                | GatherMode::ShuffleXor(h)
                | GatherMode::QuadBroadcast(h) => f(h),
                GatherMode::BroadcastFirst | GatherMode::QuadSwap(_) => {}
            }
            f(argument);
            f(result);
        }
        Statement::SubgroupCollectiveOperation { argument, result, .. } => {
            f(argument);
            f(result);
        }
        Statement::CooperativeStore { target, data: CooperativeData { pointer, stride, .. } } => {
            f(target);
            f(pointer);
            f(stride);
        }
        Statement::Emit(_)
        | Statement::Block(_)
        | Statement::If { .. }
        | Statement::Switch { .. }
        | Statement::Loop { .. }
        | Statement::Break
        | Statement::Continue
        | Statement::Kill
        | Statement::ControlBarrier(_)
        | Statement::MemoryBarrier(_) => {}
    }
}

#[cfg(test)]
mod tests {
    use naga::valid::{Capabilities, ValidationFlags, Validator};
    use naga::{
        AddressSpace, Binding, EntryPoint, Expression, GlobalVariable, Handle, Literal, LocalVariable, Module,
        ResourceBinding, ShaderStage, Span, Statement, StructMember, Type, TypeInner, VectorSize,
    };

    use super::*;

    #[test]
    fn eliminates_spilled_pointer_local_across_branch() {
        let mut m = Module::default();
        let f32_ty = m.types.insert(Type { name: None, inner: TypeInner::Scalar(Scalar::F32) }, Span::UNDEFINED);
        let u32_ty = m.types.insert(Type { name: None, inner: TypeInner::Scalar(Scalar::U32) }, Span::UNDEFINED);
        let bool_ty = m.types.insert(Type { name: None, inner: TypeInner::Scalar(Scalar::BOOL) }, Span::UNDEFINED);
        let vec4_ty = m.types.insert(
            Type { name: None, inner: TypeInner::Vector { size: VectorSize::Quad, scalar: Scalar::F32 } },
            Span::UNDEFINED,
        );
        let arr_len = std::num::NonZeroU32::new(4).unwrap();
        let arr_ty = m.types.insert(
            Type {
                name: None,
                inner: TypeInner::Array { base: vec4_ty, size: naga::ArraySize::Constant(arr_len), stride: 16 },
            },
            Span::UNDEFINED,
        );
        let cbuf_ty = m.types.insert(
            Type {
                name: Some("Props".into()),
                inner: TypeInner::Struct {
                    members: vec![StructMember { name: Some("pal".into()), ty: arr_ty, binding: None, offset: 0 }],
                    span: 64,
                },
            },
            Span::UNDEFINED,
        );
        let ptr_vec4_ty = m.types.insert(
            Type { name: None, inner: TypeInner::Pointer { base: vec4_ty, space: AddressSpace::Uniform } },
            Span::UNDEFINED,
        );

        let g_cbuf: Handle<GlobalVariable> = m.global_variables.append(
            GlobalVariable {
                name: Some("props".into()),
                space: AddressSpace::Uniform,
                binding: Some(ResourceBinding { group: 0, binding: 0 }),
                ty: cbuf_ty,
                init: None,
                memory_decorations: naga::MemoryDecorations::empty(),
            },
            Span::UNDEFINED,
        );

        let mut f = Function {
            result: Some(naga::FunctionResult {
                ty: vec4_ty,
                binding: Some(Binding::Location {
                    location: 0,
                    interpolation: None,
                    sampling: None,
                    blend_src: None,
                    per_primitive: false,
                }),
            }),
            ..Default::default()
        };

        let spill_lv =
            f.local_variables.append(LocalVariable { name: None, ty: ptr_vec4_ty, init: None }, Span::UNDEFINED);
        let out_lv = f.local_variables.append(LocalVariable { name: None, ty: vec4_ty, init: None }, Span::UNDEFINED);
        let _ = (f32_ty, u32_ty);

        let g_expr = f.expressions.append(Expression::GlobalVariable(g_cbuf), Span::UNDEFINED);
        let spill_ptr = f.expressions.append(Expression::LocalVariable(spill_lv), Span::UNDEFINED);
        let out_ptr = f.expressions.append(Expression::LocalVariable(out_lv), Span::UNDEFINED);
        let cond = f.expressions.append(Expression::Literal(Literal::Bool(true)), Span::UNDEFINED);
        let one = f.expressions.append(Expression::Literal(Literal::U32(1)), Span::UNDEFINED);
        let two = f.expressions.append(Expression::Literal(Literal::U32(2)), Span::UNDEFINED);
        let zero_vec = f.expressions.append(Expression::ZeroValue(vec4_ty), Span::UNDEFINED);

        // Compute dynamic index (1 + 2), AccessIndex -> Access, and spill the Pointer into `spill_lv`.
        let dyn_idx = f
            .expressions
            .append(Expression::Binary { op: naga::BinaryOperator::Add, left: one, right: two }, Span::UNDEFINED);
        let arr_ptr = f.expressions.append(Expression::AccessIndex { base: g_expr, index: 0 }, Span::UNDEFINED);
        let elem_ptr = f.expressions.append(Expression::Access { base: arr_ptr, index: dyn_idx }, Span::UNDEFINED);

        let load_spill = f.expressions.append(Expression::Load { pointer: spill_ptr }, Span::UNDEFINED);
        let val_expr = f.expressions.append(Expression::Load { pointer: load_spill }, Span::UNDEFINED);
        let ret_val = f.expressions.append(Expression::Load { pointer: out_ptr }, Span::UNDEFINED);

        let mut accept = Block::new();
        accept.push(Statement::Emit(Range::new_from_bounds(load_spill, val_expr)), Span::UNDEFINED);
        accept.push(Statement::Store { pointer: out_ptr, value: val_expr }, Span::UNDEFINED);

        let mut reject = Block::new();
        reject.push(Statement::Store { pointer: out_ptr, value: zero_vec }, Span::UNDEFINED);

        f.body.push(Statement::Emit(Range::new_from_bounds(dyn_idx, elem_ptr)), Span::UNDEFINED);
        f.body.push(Statement::Store { pointer: spill_ptr, value: elem_ptr }, Span::UNDEFINED);
        f.body.push(Statement::If { condition: cond, accept, reject }, Span::UNDEFINED);
        f.body.push(Statement::Emit(Range::new_from_bounds(ret_val, ret_val)), Span::UNDEFINED);
        f.body.push(Statement::Return { value: Some(ret_val) }, Span::UNDEFINED);
        let _ = bool_ty;

        m.entry_points.push(EntryPoint {
            name: "PSMain".into(),
            stage: ShaderStage::Fragment,
            early_depth_test: None,
            workgroup_size: [0; 3],
            workgroup_size_overrides: None,
            function: f,
            mesh_info: None,
            task_payload: None,
            incoming_ray_payload: None,
        });

        let err = Validator::new(ValidationFlags::all(), Capabilities::empty()).validate(&m).unwrap_err().into_inner();
        let causes: Vec<_> = std::iter::successors(Some(&err as &dyn std::error::Error), |e| e.source())
            .map(ToString::to_string)
            .collect();
        let msg = causes.join(": ");
        assert!(msg.contains("Local variable") && msg.contains("can't be stored"), "{msg}");

        fix_non_constructible_locals(&mut m);
        Validator::new(ValidationFlags::all(), Capabilities::empty()).validate(&m).unwrap();
    }
}
