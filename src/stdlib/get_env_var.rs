use crate::compiler::prelude::*;

/// Names the variables that `get_env_var` can read, separated by commas.
///
/// The environment of a process can hold secrets that a program must not
/// see. When this variable is not set, a program can read no variable, so
/// that a missing setting does not open the environment.
const ALLOW_LIST_VAR: &str = "VRL_ENV_VAR_ALLOW_LIST";

fn is_allowed(name: &str, allow_list: &str) -> bool {
    allow_list.split(',').any(|allowed| allowed.trim() == name)
}

fn get_env_var(value: &Value) -> Resolved {
    let name = value.try_bytes_utf8_lossy()?;
    // A list that is absent or is not valid text permits nothing.
    let allow_list = std::env::var(ALLOW_LIST_VAR).unwrap_or_default();
    if !is_allowed(&name, &allow_list) {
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
            title: "not on the allow list",
            source: r#"get_env_var!("HOME")"#,
            result: Err(
                r#"function call error for "get_env_var" at (0:20): environment variable not allowed"#,
            ),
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
        assert!(is_allowed("A", "A"));
        assert!(is_allowed("B", "A, B"));
        assert!(!is_allowed("C", "A,B"));
        assert!(!is_allowed("A", ""));
        assert!(!is_allowed("A", "AB"));
        assert!(!is_allowed("a", "A"));
    }

    test_function![
        get_env_var => GetEnvVar;

        before_each => {
            std::env::set_var("VAR2", "var");
            std::env::set_var("SECRET", "secret");
            std::env::set_var(ALLOW_LIST_VAR, "VAR1,VAR2,=,,a=b");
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

        not_allowed {
            args: func_args![name: "SECRET"],
            want: Err("environment variable not allowed"),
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
