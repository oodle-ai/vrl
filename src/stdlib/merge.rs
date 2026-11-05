use crate::compiler::prelude::*;
use crate::compiler::expression::Expr;
use crate::path::OwnedTargetPath;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug)]
pub struct Merge;

impl Function for Merge {
    fn identifier(&self) -> &'static str {
        "merge"
    }

    fn parameters(&self) -> &'static [Parameter] {
        &[
            Parameter {
                keyword: "to",
                kind: kind::OBJECT,
                required: false,
            },
            Parameter {
                keyword: "from",
                kind: kind::OBJECT,
                required: true,
            },
            Parameter {
                keyword: "deep",
                kind: kind::BOOLEAN,
                required: false,
            },
        ]
    }

    fn examples(&self) -> &'static [Example] {
        &[Example {
            title: "merge objects",
            source: r#"merge({ "a": 1, "b": 2 }, { "b": 3, "c": 4 })"#,
            result: Ok(r#"{ "a": 1, "b": 3, "c": 4 }"#),
        }]
    }

    fn compile(
        &self,
        _state: &state::TypeState,
        _ctx: &mut FunctionCompileContext,
        arguments: ArgumentList,
    ) -> Compiled {
        // `. = merge(x, .)` can take the event instead of a copy of it, but only when no
        // argument resolved after `from` reads the event: `deep` must be a literal.
        let from_is_root = matches!(
            arguments.required_expr("from"),
            Expr::Query(query) if query.external_path() == Some(OwnedTargetPath::event_root())
        );
        let deep_literal = match arguments.optional_expr("deep") {
            None => Some(false),
            Some(Expr::Literal(literal)) => literal.resolve_constant(&state::TypeState::default()).and_then(|v| v.as_boolean()),
            Some(_) => None,
        };
        let to = arguments.required("to");
        let from = arguments.required("from");
        let deep = arguments.optional("deep").unwrap_or_else(|| expr!(false));

        Ok(MergeFn {
            to,
            from,
            deep,
            into_root_deep: if from_is_root { deep_literal } else { None },
        }
        .as_expr())
    }
}

#[derive(Debug, Clone)]
pub(crate) struct MergeFn {
    to: Box<dyn Expression>,
    from: Box<dyn Expression>,
    deep: Box<dyn Expression>,
    /// `Some(deep)` when `from` is the event root and `deep` is a literal: then the statement
    /// `. = merge(to, .)` can take the event instead of a copy of it.
    into_root_deep: Option<bool>,
}

impl FunctionExpression for MergeFn {
    fn resolve(&self, ctx: &mut Context) -> Resolved {
        let mut to_value = self.to.resolve(ctx)?.try_object()?;
        let from_value = self.from.resolve(ctx)?.try_object()?;
        let deep = self.deep.resolve(ctx)?.try_boolean()?;

        if crate::compiler::expression::no_copy_enabled() {
            return Ok(merge_owned(to_value, from_value, deep).into());
        }
        merge_maps(&mut to_value, &from_value, deep);

        Ok(to_value.into())
    }

    fn resolve_into_root(&self, ctx: &mut Context) -> Option<Result<(), ExpressionError>> {
        let deep = self.into_root_deep?;
        if !ctx.target().can_take_event_root() {
            return None;
        }
        // The root must be an object, or `resolve` reports the error.
        let root_is_object = matches!(
            ctx.target().target_get(&OwnedTargetPath::event_root()),
            Ok(Some(Value::Object(_)))
        );
        if !root_is_object {
            return None;
        }
        // `to` can read the event, so it is resolved before the event is taken.
        let to_value = match self.to.resolve(ctx).and_then(|v| v.try_object().map_err(Into::into)) {
            Ok(v) => v,
            Err(err) => return Some(Err(err)),
        };
        let root = OwnedTargetPath::event_root();
        let taken = match ctx.target_mut().target_get_mut(&root) {
            Ok(Some(value)) if value.is_object() => {
                std::mem::replace(value, Value::Object(ObjectMap::new()))
            }
            _ => Value::Null,
        };
        let from_value = match taken {
            Value::Object(map) => map,
            // Resolving `to` changed the root. `to` has run once, so finish as `resolve` does.
            _ => match self.from.resolve(ctx).and_then(|v| v.try_object().map_err(Into::into)) {
                Ok(map) => map,
                Err(err) => return Some(Err(err)),
            },
        };
        let merged = merge_owned(to_value, from_value, deep);
        // The assignment ignores a failed write, and so does this: the target allows the
        // write of the root, so it does not fail.
        drop(ctx.target_mut().target_insert(&root, Value::Object(merged)));
        #[cfg(test)]
        crate::compiler::expression::ROOT_TAKES.with(|n| n.set(n.get() + 1));
        Some(Ok(()))
    }

    fn type_def(&self, state: &state::TypeState) -> TypeDef {
        // TODO: this has a known bug when deep is true
        // see: https://github.com/vectordotdev/vector/issues/13597
        self.to
            .type_def(state)
            .restrict_object()
            .merge_overwrite(self.from.type_def(state).restrict_object())
    }
}

/// Merges two `BTreeMaps` of Symbol’s value as variable is void: Values. The
/// second map is merged into the first one.
///
/// If Symbol’s value as variable is void: deep is true, only the top level
/// values are merged in. If both maps contain a field with the same name, the
/// field from the first is overwritten with the field from the second.
///
/// If Symbol’s value as variable is void: deep is false, should both maps
/// contain a field with the same name, and both those fields are also maps, the
/// function will recurse and will merge the child fields from the second into
/// the child fields from the first.
///
/// Note, this does recurse, so there is the theoretical possibility that it
/// could blow up the stack. From quick tests on a sample project I was able to
/// merge maps with a depth of 3,500 before encountering issues. So I think that
/// is likely to be within acceptable limits. If it becomes a problem, we can
/// unroll this function, but that will come at a cost of extra code complexity.
/// The result of `merge_maps(to, from)`, built from the owned maps without copying values.
///
/// The rule is the one of `merge_maps`: a key only in one map keeps its value; a key in both
/// keeps the value of `from`, except that with `deep` two objects are merged by the same rule.
/// Both directions below follow it, so the walk goes over the smaller map: a merge of a large
/// map with a small one then costs the small one, as `merge_maps` does when `from` is small.
fn merge_owned<K>(to: BTreeMap<K, Value>, from: BTreeMap<K, Value>, deep: bool) -> BTreeMap<K, Value>
where
    K: std::cmp::Ord + Clone,
{
    if to.len() > from.len() {
        merge_from_into_to(to, from, deep)
    } else {
        merge_to_into_from(to, from, deep)
    }
}

/// Moves the keys of `to` into `from`: a key that `from` has keeps its value.
fn merge_to_into_from<K>(
    to: BTreeMap<K, Value>,
    from: BTreeMap<K, Value>,
    deep: bool,
) -> BTreeMap<K, Value>
where
    K: std::cmp::Ord + Clone,
{
    let mut result = from;
    for (key, to_value) in to {
        match result.get_mut(&key) {
            None => {
                result.insert(key, to_value);
            }
            Some(from_value) => {
                if deep {
                    if let (Value::Object(to_child), Value::Object(from_child)) =
                        (to_value, &mut *from_value)
                    {
                        let from_child = std::mem::take(from_child);
                        *from_value = Value::Object(merge_owned(to_child, from_child, deep));
                    }
                }
            }
        }
    }
    result
}

/// Moves the keys of `from` into `to`: a key that both have takes the value of `from`.
fn merge_from_into_to<K>(
    to: BTreeMap<K, Value>,
    from: BTreeMap<K, Value>,
    deep: bool,
) -> BTreeMap<K, Value>
where
    K: std::cmp::Ord + Clone,
{
    let mut result = to;
    for (key, from_value) in from {
        match result.get_mut(&key) {
            None => {
                result.insert(key, from_value);
            }
            Some(to_value) => {
                *to_value = match (std::mem::replace(to_value, Value::Null), from_value) {
                    (Value::Object(to_child), Value::Object(from_child)) if deep => {
                        Value::Object(merge_owned(to_child, from_child, deep))
                    }
                    (_, from_value) => from_value,
                };
            }
        }
    }
    result
}

fn merge_maps<K>(map1: &mut BTreeMap<K, Value>, map2: &BTreeMap<K, Value>, deep: bool)
where
    K: std::cmp::Ord + Clone,
{
    for (key2, value2) in map2 {
        match (deep, map1.get_mut(key2), value2) {
            (true, Some(Value::Object(ref mut child1)), Value::Object(ref child2)) => {
                // We are doing a deep merge and both fields are maps.
                merge_maps(child1, child2, deep);
            }
            _ => {
                map1.insert(key2.clone(), value2.clone());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{btreemap, value};

    test_function! [
        merge => Merge;

        simple {
            args: func_args![
                to: value!({ key1: "val1" }),
                from: value!({ key2: "val2" })
            ],
            want: Ok(value!({ key1: "val1", key2: "val2" })),
            tdef: TypeDef::object(btreemap! {
                Field::from("key1") => Kind::bytes(),
                Field::from("key2") => Kind::bytes(),
            }),
        }

        shallow {
            args: func_args![
                to: value!({
                    key1: "val1",
                    child: { grandchild1: "val1" },
                }),
                from: value!({
                    key2: "val2",
                    child: { grandchild2: true },
                })
            ],
            want: Ok(value!({
                key1: "val1",
                key2: "val2",
                child: { grandchild2: true },
            })),
            tdef: TypeDef::object(btreemap! {
                Field::from("key1") => Kind::bytes(),
                Field::from("key2") => Kind::bytes(),
                Field::from("child") => TypeDef::object(btreemap! {
                    Field::from("grandchild2") => Kind::boolean(),
                }),
            }),
        }

        deep {
            args: func_args![
                to: value!({
                    key1: "val1",
                    child: { grandchild1: "val1" },
                }),
                from: value!({
                    key2: "val2",
                    child: { grandchild2: true },
                }),
                deep: true,
            ],
            want: Ok(value!({
                key1: "val1",
                key2: "val2",
                child: {
                    grandchild1: "val1",
                    grandchild2: true,
                },
            })),
            tdef: TypeDef::object(btreemap! {
                Field::from("key1") => Kind::bytes(),
                Field::from("key2") => Kind::bytes(),
                Field::from("child") => TypeDef::object(btreemap! {
                    Field::from("grandchild2") => Kind::boolean(),
                }),
            }),

        }
    ];
}
