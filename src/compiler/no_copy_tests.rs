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
