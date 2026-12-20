//! Self-check only: one trusted in-memory module and no filesystem resolver.
#![forbid(unsafe_code)]

use luck_type_checker::{CancellationToken, Checker, Config, Host};
use std::borrow::Cow;
use std::num::NonZero;
use std::process::ExitCode;

const API: &str = "export type DispatchV1 = (number, number, number) -> number";
const GOOD: &str = "--!strict
local d: DispatchV1 = function(free: number, demand: number, capacity: number): number
    if free < demand then demand = free end
    if capacity < demand then return capacity end
    return demand
end
return d";

struct Module<'a>(&'a str);

impl Host for Module<'_> {
    fn source(&self, name: &str) -> Option<Cow<'_, [u8]>> {
        (name == "dispatch").then_some(Cow::Borrowed(self.0.as_bytes()))
    }

    fn resolve(&self, _: &str, _: &str) -> Option<String> {
        None
    }

    fn config(&self, _: &str, _: &mut Config<'_>) {}
}

fn check(api: &str, source: &str) -> Result<(), &'static str> {
    let body = source.strip_prefix("--!strict\n").ok_or("mode")?;
    if body.contains("--!") {
        return Err("mode");
    }
    let mut checker = Checker::new(Module(source));
    checker
        .load_definitions("fixture", api)
        .map_err(|_| "definitions")?;
    let diagnostics = checker
        .check(
            &["dispatch"],
            NonZero::<usize>::MIN,
            &CancellationToken::new(),
        )
        .map_err(|_| "checker")?;
    match diagnostics.as_slice() {
        [one] if one.is_empty() => Ok(()),
        [one] => Err(one[0].code),
        _ => Err("missing module"),
    }
}

fn main() -> ExitCode {
    match check(API, GOOD) {
        Ok(()) => {
            println!("dispatch-check/1 Luau 0.748 ok");
            ExitCode::SUCCESS
        }
        Err(reason) => {
            eprintln!("dispatch-check refused: {reason}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_scalar_requires_its_definition() {
        assert_eq!(check(API, GOOD), Ok(()));
        assert_eq!(check("", GOOD), Err("E015"));
        assert_eq!(check("export type DispatchV1 =", GOOD), Err("definitions"));
    }

    #[test]
    fn strict_checks_arguments_and_returns() {
        // Replace the parameter type in the API only: the function body
        // is still well typed in isolation.
        let wrong = API.replacen("number", "string", 1);
        assert_eq!(check(&wrong, GOOD), Err("E015"));
        let wrong = GOOD.replace("return demand", "return 'two'");
        assert_eq!(check(API, &wrong), Err("E015"));
    }

    #[test]
    fn a_module_cannot_opt_out_of_strict_checking() {
        assert_eq!(
            check(API, &GOOD.replace("--!strict", "--!nocheck")),
            Err("mode")
        );
        assert_eq!(
            check(API, &format!("--!strict\n--!nocheck\n{GOOD}")),
            Err("mode")
        );
    }
}
