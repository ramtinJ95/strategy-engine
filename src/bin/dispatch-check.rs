//! One bounded module on stdin, after the definitions it is checked against
//! and a zero byte. The engine writes both, so the two cannot disagree on
//! the API. No filesystem resolver.
#![forbid(unsafe_code)]

#[path = "../dispatch/abi.rs"]
#[allow(dead_code)]
mod abi;

use luck_type_checker::{CancellationToken, Checker, Config, Host, builtin_definitions};
use std::borrow::Cow;
use std::io::Read;
use std::num::NonZero;
use std::process::ExitCode;

struct Module<'a>(&'a str);

impl Host for Module<'_> {
    fn source(&self, name: &str) -> Option<Cow<'_, [u8]>> {
        (name == "rules").then_some(Cow::Borrowed(self.0.as_bytes()))
    }

    fn resolve(&self, _: &str, _: &str) -> Option<String> {
        None
    }

    fn config(&self, _: &str, _: &mut Config<'_>) {}
}

/// The VM opens no library, so no global of Luau's is there to use. Without
/// this a call of one would pass here and fail in play.
fn no_globals() -> String {
    let builtin = builtin_definitions();
    let declared = builtin.lines().filter_map(|line| {
        let rest = line
            .trim_start_matches("@checked ")
            .strip_prefix("declare ")?;
        let rest = rest.strip_prefix("function ").unwrap_or(rest);
        let end = rest.find(['(', '<', ':'])?;
        Some(rest[..end].trim())
    });
    // These Luau adds without a definition.
    (declared.chain(["next", "pairs", "string", "getmetatable", "setmetatable"]))
        .filter(|name| !name.contains(' '))
        .map(|name| format!("declare {name}: nil\n"))
        .collect()
}

fn check(api: &str, source: &str) -> Result<(), String> {
    let body = source.strip_prefix("--!strict\n").ok_or("mode")?;
    if body.contains("--!") {
        return Err("only --!strict on the first line".into());
    }
    let mut checker = Checker::new(Module(source));
    checker
        .load_definitions("api", &(no_globals() + api))
        .map_err(|wrong| format!("definitions: {wrong:?}"))?;
    let diagnostics = checker
        .check(&["rules"], NonZero::<usize>::MIN, &CancellationToken::new())
        .map_err(|e| format!("checker: {e:?}"))?;
    match diagnostics.as_slice() {
        [found] => match found.first() {
            None => Ok(()),
            Some(first) => {
                let line = first.span.map_or(0, |span| {
                    let before = &source.as_bytes()[..span.start as usize];
                    before.iter().filter(|b| **b == b'\n').count() + 1
                });
                let message = first.message.split_whitespace().collect::<Vec<_>>();
                Err(format!("line {line}: {}", message.join(" ")))
            }
        },
        // Luck 0.7 can return no list for an unserved root.
        _ => Err("missing module".into()),
    }
}

fn main() -> ExitCode {
    let mut input = String::new();
    let read = std::io::stdin().take(65537).read_to_string(&mut input);
    let Some((api, source)) = input
        .split_once('\0')
        .filter(|_| matches!(read, Ok(1..=65536)))
    else {
        return ExitCode::FAILURE;
    };
    match check(api, source) {
        Ok(()) => {
            println!("{}", abi::CHECKED);
            ExitCode::SUCCESS
        }
        Err(reason) => {
            println!("{reason}");
            ExitCode::from(2)
        }
    }
}
