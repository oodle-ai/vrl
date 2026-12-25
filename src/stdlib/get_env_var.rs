use crate::compiler::prelude::*;

/// Names the variables that `get_env_var` can read, separated by commas.
///
/// The environment of a process can hold secrets that a program must not
/// see. When this variable is not set, a program can read all variables.
const ALLOW_LIST_VAR: &str = "VRL_ENV_VAR_ALLOW_LIST";

fn is_allowed(name: &str, allow_list: Option<&str>) -> bool {
    match allow_list {
        Some(list) => list.split(',').any(|allowed| allowed.trim() == name),
        None => true,
    }
}

fn get_env_var(value: &Value) -> Resolved {
    let name = value.try_bytes_utf8_lossy()?;
    // A list that is not valid text must not open all variables.
    let allow_list = std::env::var_os(ALLOW_LIST_VAR);
    let allow_list = allow_list.as_ref().map(|list| list.to_string_lossy());
    if !is_allowed(&name, allow_list.as_deref()) {
        return Err("environment variable not allowed".into());
    }
    std::env::var(name.as_ref())
        .map(Into::into)
        .map_err(|e| e.to_string().into())
}

#[derive(Clone, Copy, Debug)]
pub struct GetEnvVar;

impl Function for GetEnvVar {
    fn identifier(&self) -> &'static str {
        "get_env_var"
    }

    fn parameters(&self) -> &'static [Parameter] {
        &[Parameter {
            keyword: "name",
            kind: kind::BYTES,
            required: true,
        }]
    }

    fn examples(&self) -> &'static [Example] {
        &[Example {
            title: "home",
            source: r#"get_env_var!("HOME") != """#,
            result: Ok("true"),
        }]
    }

    fn compile(
        &self,
        _state: &state::TypeState,
        _ctx: &mut FunctionCompileContext,
        arguments: ArgumentList,
    ) -> Compiled {
        let name = arguments.required("name");

        Ok(GetEnvVarFn { name }.as_expr())
    }
}

#[derive(Debug, Clone)]
struct GetEnvVarFn {
    name: Box<dyn Expression>,
}

impl FunctionExpression for GetEnvVarFn {
    fn resolve(&self, ctx: &mut Context) -> Resolved {
        let value = self.name.resolve(ctx)?;
        get_env_var(&value)
    }

    fn type_def(&self, _: &state::TypeState) -> TypeDef {
        TypeDef::bytes().fallible()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::value;

    #[test]
    fn allow_list() {
        assert!(is_allowed("A", None));
        assert!(is_allowed("A", Some("A")));
        assert!(is_allowed("B", Some("A, B")));
        assert!(!is_allowed("C", Some("A,B")));
        assert!(!is_allowed("A", Some("")));
        assert!(!is_allowed("A", Some("AB")));
        assert!(!is_allowed("a", Some("A")));
    }

    test_function![
        get_env_var => GetEnvVar;

        before_each => {
            std::env::set_var("VAR2", "var");
        }

        doesnt_exist {
            args: func_args![name: "VAR1"],
            want: Err("environment variable not found"),
            tdef: TypeDef::bytes().fallible(),
        }

        exists {
            args: func_args![name: "VAR2"],
            want: Ok(value!("var")),
            tdef: TypeDef::bytes().fallible(),
        }

        invalid1 {
            args: func_args![name: "="],
            want: Err("environment variable not found"),
            tdef: TypeDef::bytes().fallible(),
        }

        invalid2 {
            args: func_args![name: ""],
            want: Err("environment variable not found"),
            tdef: TypeDef::bytes().fallible(),
        }

        invalid3 {
            args: func_args![name: "a=b"],
            want: Err("environment variable not found"),
            tdef: TypeDef::bytes().fallible(),
        }
    ];
}
