//! One bounded, host-generated module on stdin. No filesystem resolver.
#![forbid(unsafe_code)]

use luck_type_checker::{CancellationToken, Checker, Config, Host};
use std::borrow::Cow;
use std::io::Read;
use std::num::NonZero;
use std::process::ExitCode;

const API: &str = "export type DispatchV1 = (number, number, number, number, number, number, number, number, boolean) -> number";
#[cfg(test)]
const GOOD: &str = "--!strict
local d: DispatchV1 = function(crew: number, capacity: number, request: number, source: number, target: number, free: number, unclaimed: number, delivered: number, last_eligible: boolean): number
if free <= unclaimed and free <= capacity then return free end
if capacity < unclaimed then return capacity end
return unclaimed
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
    let mut source = String::new();
    if !matches!(
        std::io::stdin().take(8193).read_to_string(&mut source),
        Ok(1..=8192)
    ) {
        return ExitCode::FAILURE;
    }
    match check(API, &source) {
        Ok(()) => {
            println!("dispatch-check/2 Luau 0.748 DispatchV1 ok");
            ExitCode::SUCCESS
        }
        Err(reason) => {
            eprintln!("dispatch-check refused: {reason}");
            ExitCode::from(2)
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
        let wrong = GOOD.replace("return unclaimed", "return 'two'");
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
