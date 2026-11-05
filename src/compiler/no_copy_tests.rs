//! The interpreter skips copies of values when `no_copy_enabled()` is true. These tests run
//! programs in both modes and require the same result, the same event and the same
//! metadata, so that skipping a copy cannot change what a program does.

use crate::compiler::expression::set_no_copy_for_test;
use crate::compiler::{compile, runtime::Runtime, TargetValue, TimeZone};
use crate::value::{Secrets, Value};

const PROGRAMS: &[&str] = &[
    // Statement assignments, nested blocks, groups.
    r#".a = 1
       .b = .a
       if .a == 1 { .c = "x"; .d = .c } else { .e = 2 }
       (.f = .missing)
       .g.h.i = "deep""#,
    // Assignments whose value is used.
    r#".b = (.a = 5)
       .c = if .b == 5 { .d = "last" } else { 0 }
       .e = if false { 1 }
       x = { .z = 3 }
       .y = x"#,
    // Fallible assignments, both outcomes.
    r#"ok, err = parse_json(.message)
       .parsed = ok
       .err = err
       ok2, err2 = parse_json("{\"k\": 1}")
       .ok2 = ok2
       .err2 = err2"#,
    // Variables and paths read from them.
    r#"v = {"a": {"b": [1, {"c": "x"}]}, "s": "str"}
       .vb = v.a.b
       .vc = v.a.b[1].c
       .vmissing = v.a.nope
       .vs = v.s
       w = .
       .copy_of_message = w.message"#,
    // Type checks, length and is_empty on every kind of value.
    r#".t = [is_object(.obj), is_string(.obj), is_array(.arr), is_null(.missing),
             is_string(.message), is_boolean(.flag), is_integer(.num), is_float(.num),
             is_timestamp(.num), is_object(.arr)]
       .l = [length(.obj) ?? null, length(.arr) ?? null, length(.message) ?? null]
       .em = [is_empty(.obj) ?? null, is_empty(.arr) ?? null, is_empty(.message) ?? null,
              is_empty({}), is_empty("")]
       v = {"x": 1}
       .lv = length(v)
       .ov = is_object(v)"#,
    // Errors from length and is_empty on the wrong kind.
    r#"a, ea = length(.num)
       b, eb = is_empty(.num)
       .r = [a, ea, b, eb]"#,
    // Writes before an abort, deletes, and merges with the event itself.
    r#".before = 1
       del(.message)
       . = merge({"base": true, "flag": "overridden?"}, .)
       if (to_int(.num) ?? 0) > 100 { abort }"#,
    // Closures with assignments inside.
    r#"obj = object(.obj) ?? {}
       total = 0
       for_each(obj) -> |k, v| { total = total + 1; last = k }
       .total = total
       .mapped = map_values(obj) -> |v| { tmp = v; tmp }
       .keys_up = map_keys(obj) -> |k| { k2 = upcase(k); k2 }"#,
    // flatten of nested arrays, and of objects.
    r#".f1 = flatten([[1, [2, [3, [4]]]], [], [[]], {"a": [1]}, "s", [{"o": [9]}]])
       .f2 = flatten([.arr, [.obj], [[.message]]])
       .f3 = flatten({"a": {"b": {"c": 1}, "d": [1]}, "e": 2})
       .f4 = flatten({"a": {"b": 1}}, separator: "__")"#,
    // merge: shallow and deep, conflicts, nested objects, and the event itself.
    r#"a = {"k": 1, "both": "to", "n": {"x": 1, "y": {"z": 1}}, "only_to": [1]}
       b = {"k": 2, "both": "from", "n": {"y": {"w": 2}, "q": 3}, "only_from": true}
       .m1 = merge(a, b)
       .m2 = merge(a, b, deep: true)
       .m3 = merge(b, a, deep: true)
       .m4 = merge({}, a)
       .m5 = merge(a, {})
       .m6 = merge({"n": "scalar"}, b, deep: true)
       .m7 = merge(b, {"n": "scalar"}, deep: true)
       obj = object(.obj) ?? {}
       . = merge({"obj": "base", "extra": 1, "message": "base message"}, .)
       . = merge(., obj, deep: true)"#,
    // keys and get read a path or a variable in place.
    r#"v = {"b": 1, "a": {"c": [1, 2]}}
       .k1 = keys(.)
       .k2 = keys(v)
       .k3 = keys(.obj) ?? "not an object"
       .k4 = keys(.message) ?? "not an object"
       .k5 = keys({"lit": 1})
       .g1 = get!(., ["message"])
       .g2 = get!(., ["obj", "x"])
       .g3 = get!(., ["missing", "deeper"])
       .g4 = get!(v, ["a", "c", 1])
       .g5 = get(., ["arr", -1]) ?? "error"
       .g6 = get(., [1.5]) ?? "error"
       .g7 = get!(.obj, ["x"])"#,
    // The Kubernetes mapper shape: keys of the event, then get of each kept field.
    r#"kube = {}
       for_each(keys(.)) -> |_index, k| {
         if starts_with(k, "a") || starts_with(k, "m") {
           kube = set!(kube, [k], get!(., [k]))
         }
       }
       .kube = kube"#,
    // merge where `to` is the larger map, so the keys of `from` move into it.
    r#"big = {"a": 1, "b": {"x": 1, "y": {"z": 1}, "w": [1]}, "c": "c", "d": null, "e": {"k": 1}}
       .r1 = merge(big, {"b": {"y": {"q": 2}, "x": "from"}})
       .r2 = merge(big, {"b": {"y": {"q": 2}, "x": "from"}}, deep: true)
       .r3 = merge(big, {"e": "scalar", "new": true}, deep: true)
       .r4 = merge(big, {"a": {"o": 1}}, deep: true)
       .r5 = merge(big, {"b": {"y": "scalar", "n": {"m": 1}}}, deep: true)
       .raw_log = merge(., { "oodle_truncated": "true" })"#,
    // `. = merge(x, .)`, which takes the event instead of a copy of it.
    r#"k = del(.obj)
       . = merge(object(k) ?? {}, .)
       .after = .message"#,
    // `to` reads the event before the event is taken.
    r#". = merge({"m": .message, "n": .num, "whole": .}, .)"#,
    // deep as a literal, with nested conflicts.
    r#". = merge({"obj": {"x": 1, "y": {"z": 1}}, "message": "to"}, ., deep: true)
       . = merge({"obj": "scalar"}, ., deep: false)"#,
    // Shapes that must not take the event: `from` is not the root, `deep` is not a literal,
    // the target is not the root, the merge is nested, the result is used.
    r#"d = true
       . = merge(., {"k": 1})
       . = merge({"k": 2}, ., deep: d)
       .copy = merge({"k": 3}, .)
       . = merge(merge({"k": 4}, .), .)
       .x = (. = merge({"k": 5}, .))"#,
    // `to` that fails, and `to` that writes the event before the event is taken.
    r#". = merge(object!(.message), .)"#,
    r#". = merge({"w": (.written = "yes")}, .)
       .after = .written"#,
    // The last statement of the program, whose value is the result.
    r#". = merge({"last": true}, .)"#,
];

fn events() -> Vec<Value> {
    vec![
        crate::value!({"message": "{\"m\": 1}", "obj": {"x": 1, "y": {"z": [1, 2]}}, "arr": [1, 2, 3],
                       "flag": true, "num": 7}),
        crate::value!({"message": "not json", "obj": {}, "arr": [], "flag": false, "num": 500}),
        crate::value!({"message": "", "num": 1.5}),
        crate::value!({}),
    ]
}

fn run(source: &str, event: &Value) -> (Result<Value, String>, Value, Value) {
    let program = compile(source, &crate::stdlib::all())
        .unwrap_or_else(|e| panic!("compile {source}: {e:?}"))
        .program;
    let mut target = TargetValue {
        value: event.clone(),
        metadata: crate::value!({"meta": {"k": "v"}}),
        secrets: Secrets::default(),
    };
    let result = Runtime::default()
        .resolve(&mut target, &program, &TimeZone::default())
        .map_err(|e| e.to_string());
    (result, target.value, target.metadata)
}

#[test]
fn no_copy_mode_changes_nothing() {
    for source in PROGRAMS {
        for event in events() {
            let copying = {
                let _mode = set_no_copy_for_test(false);
                run(source, &event)
            };
            let no_copy = {
                let _mode = set_no_copy_for_test(true);
                run(source, &event)
            };
            assert_eq!(no_copy, copying, "program:\n{source}\nevent: {event:?}");
        }
    }
}

/// The statements that take the event, and the ones that must keep the copy.
#[test]
fn merge_into_root_takes_the_event_only_where_allowed() {
    use crate::compiler::expression::ROOT_TAKES;
    let guard = set_no_copy_for_test(true);
    let event = events().remove(0);
    let takes = |source: &str| {
        ROOT_TAKES.with(|n| n.set(0));
        let (result, _, _) = run(source, &event);
        assert!(result.is_ok(), "{source}: {result:?}");
        ROOT_TAKES.with(std::cell::Cell::get)
    };
    // Each `.done = true` keeps the merge from being the program's last statement, whose
    // value is the result and must be resolved.
    assert_eq!(takes(". = merge({\"k\": 1}, .)\n.done = true"), 1);
    assert_eq!(takes(". = merge({\"k\": 1}, ., deep: true)\n.done = true"), 1);
    assert_eq!(takes(". = merge({\"m\": .message}, .)\n.done = true"), 1);
    assert_eq!(takes(". = merge(., {\"k\": 1})\n.done = true"), 0);
    assert_eq!(takes("d = true\n. = merge({\"k\": 1}, ., deep: d)\n.done = true"), 0);
    assert_eq!(takes(".copy = merge({\"k\": 1}, .)\n.done = true"), 0);
    assert_eq!(takes(".x = (. = merge({\"k\": 1}, .))\n.done = true"), 0);
    assert_eq!(takes(". = merge({\"k\": 1}, .)"), 0);
    // The inner merge is an argument, so only the outer one takes the event.
    assert_eq!(takes(". = merge(merge({\"k\": 1}, .), .)\n.done = true"), 1);

    drop(guard);
    let _off = set_no_copy_for_test(false);
    assert_eq!(takes(". = merge({\"k\": 1}, .)\n.done = true"), 0);
}
