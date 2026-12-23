//! Checked Luau rules. Published revisions, journals and saves have no
//! script identity yet.
use crate::{Session, scenario::read_regular, traffic::Dispatcher};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

mod check;
mod vm;

pub(crate) const CALLS_PER_TICK: u32 = 1024;
const STEPS_PER_CALL: u32 = 32;
const CAP: usize = 1 << 20;
const MAX_SOURCE: usize = 4096;
const HEADER: &str = "--!strict
local d: DispatchV1 = function(crew: number, capacity: number, request: number, source: number, target: number, free: number, unclaimed: number, delivered: number, last_eligible: boolean): number
";

// A line is an early return or the final return. Individual tokens cannot
// introduce a directive, call, capture, assignment, new scope or expression
// with side effects. Luck still has to check every predicate and result.
fn atom(token: &str) -> bool {
    matches!(
        token,
        "crew"
            | "capacity"
            | "request"
            | "source"
            | "target"
            | "free"
            | "unclaimed"
            | "delivered"
            | "last_eligible"
            | "true"
            | "false"
    ) || (token.bytes().all(|b| b.is_ascii_digit()) && token.parse::<u32>().is_ok())
}

fn module(text: &str) -> Result<String, &'static str> {
    let mut lines = text.lines().filter(|l| !l.trim().is_empty());
    if lines.next() != Some("--!strict") {
        return Err("expected --!strict");
    }
    let mut lines = lines.peekable();
    let mut module = HEADER.to_owned();
    while let Some(line) = lines.next() {
        let tokens: Vec<_> = line.split_ascii_whitespace().collect();
        match tokens.as_slice() {
            ["return", value] if atom(value) && lines.peek().is_none() => {
                module.push_str(&format!("return {value}\nend\nreturn d\n"));
                return Ok(module);
            }
            ["if", predicate @ .., "then", "return", value, "end"]
                if atom(value)
                    && !predicate.is_empty()
                    && predicate.iter().all(|t| {
                        atom(t)
                            || matches!(
                                *t,
                                "and" | "or" | "not" | "==" | "~=" | ">" | "<" | ">=" | "<="
                            )
                    }) =>
            {
                module.push_str(&tokens.join(" "));
                module.push('\n');
            }
            _ => return Err("expected a scalar DispatchV1 return or guard"),
        }
    }
    Err("missing final return")
}

/// Names a checker to use instead of the one beside the engine.
pub(crate) const NAMED: &str = "STRATEGY_DISPATCH_CHECK";

/// The strict checker: a program of its own, named by the environment or
/// found beside this one.
pub(crate) fn checker() -> Result<PathBuf, &'static str> {
    if let Some(named) = std::env::var_os(NAMED) {
        let named = PathBuf::from(named);
        if !named.is_absolute() {
            return Err("STRATEGY_DISPATCH_CHECK must be an absolute path");
        }
        return (named.is_file().then_some(named)).ok_or("checker unavailable");
    }
    let name = format!("dispatch-check{}", std::env::consts::EXE_SUFFIX);
    std::env::current_exe()
        .ok()
        .map(|exe| exe.with_file_name(name))
        .filter(|beside| beside.is_file())
        .ok_or("checker unavailable")
}

pub(crate) struct Draft {
    /// The file a draft session rereads.
    path: Option<PathBuf>,
    source: String,
    module: String,
    vm: vm::Vm,
    pub(crate) rejected: Option<String>,
    /// Whether it has made a decision.
    pub(crate) decided: bool,
    #[cfg(test)]
    pub(crate) attempts: usize,
}

impl Draft {
    /// A rule from this text, or why it is none.
    pub(crate) fn admit(source: String) -> Result<Self, &'static str> {
        if source.len() > MAX_SOURCE {
            return Err("longer than 4096 bytes");
        }
        if vm::version() != Some("0.748") {
            return Err("VM version mismatch");
        }
        let module = module(&source)?;
        let helper = checker()?;
        check::check(&mut Command::new(helper), &module, Duration::from_secs(10))?;
        Self::prepare(source, module)
    }

    fn stage(path: &Path, text: &str) -> Result<Self, &'static str> {
        Ok(Self {
            path: Some(path.to_owned()),
            ..Self::admit(text.to_owned())?
        })
    }

    /// The same checked module in a VM of its own.
    pub(crate) fn again(&self) -> Result<Self, &'static str> {
        Ok(Self {
            decided: self.decided,
            ..Self::prepare(self.source.clone(), self.module.clone())?
        })
    }

    fn prepare(source: String, module: String) -> Result<Self, &'static str> {
        let mut vm = vm::Vm::load(CAP, &module)?;
        // Prewarm before publishing. Only numeric loads and branches are
        // admitted, so the stack size cannot depend on the taken path.
        vm.call([0.; 8], false, STEPS_PER_CALL)?;
        Ok(Self {
            path: None,
            source,
            module,
            vm,
            rejected: None,
            decided: false,
            #[cfg(test)]
            attempts: 0,
        })
    }

    /// Fault injection after admission, including VM errors unreachable in the grammar.
    #[cfg(test)]
    pub(crate) fn fixture(body: &str) -> Dispatcher {
        let module = format!("{HEADER}{body}\nend\nreturn d\n");
        Dispatcher::Luau(Box::new(Self::prepare(body.into(), module).unwrap()))
    }

    /// A script that comes with the game, without the checker's pass.
    #[cfg(test)]
    pub(crate) fn shipped(name: &str) -> Dispatcher {
        let (_, text) = *(crate::script::LIBRARY.iter())
            .find(|s| s.0 == name)
            .unwrap();
        Dispatcher::Luau(Box::new(
            Self::prepare(text.into(), module(text).unwrap()).unwrap(),
        ))
    }

    pub(crate) fn source(&self) -> &str {
        &self.source
    }

    pub(crate) fn identity(&self) -> &str {
        &self.module
    }

    pub(crate) fn decide(
        &mut self,
        row: [f64; 8],
        last: bool,
        calls: &mut u32,
    ) -> Result<u32, &'static str> {
        *calls = calls.checked_sub(1).ok_or("dispatch call budget")?;
        #[cfg(test)]
        {
            self.attempts += 1;
        }
        // Keep the 1 MiB cap even on faults. A protected call may need to
        // allocate its error text; don't turn a script error into false OOM.
        let before = self.vm.requests();
        let n = self.vm.call(row, last, STEPS_PER_CALL)?;
        if self.vm.requests() != before {
            return Err("dispatch allocated");
        }
        // Reject fractions, negatives, infinities, NaN and overflow before
        // the ordinary stock, demand, capacity and skip checks.
        let load = n as u32;
        if f64::from(load) != n {
            return Err("expected a u32 load");
        }
        Ok(load)
    }
}

impl Session {
    /// Explicitly select a trusted local draft, with no recording or save path.
    /// The caller replays the adjacent .jsonl in this fresh session.
    pub fn dispatch_draft(path: &Path) -> Result<Self, String> {
        if path.extension().is_none_or(|s| s != "luau") {
            return Err("select a .luau draft beside its .jsonl scene".into());
        }
        let source = read_regular(path, "dispatch script", MAX_SOURCE as u64)?;
        let draft = Draft::stage(path, &source).map_err(|why| rejected(path, why, &source))?;
        Ok(Self {
            dispatcher: Dispatcher::Luau(Box::new(draft)),
            ..Self::default()
        })
    }

    /// The only reread. At this command boundary no tick or VM call is active.
    pub fn reapply_dispatch(&mut self) -> Result<(), String> {
        let Dispatcher::Luau(current) = &mut self.dispatcher else {
            return Err("no dispatch draft".into());
        };
        let path = current.path.clone().ok_or("no dispatch draft")?;
        current.rejected = None;
        let source = read_regular(&path, "dispatch script", MAX_SOURCE as u64)?;
        match Draft::stage(&path, &source) {
            Ok(next) => {
                **current = next;
                Ok(())
            }
            Err(why) => {
                let error = rejected(&path, why, &source);
                current.rejected = Some(source);
                Err(error)
            }
        }
    }
}

fn rejected(path: &Path, reason: &str, source: &str) -> String {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    format!(
        "{} rejected: {reason}: {source:?}",
        name.chars().take(64).collect::<String>()
    )
}

#[test]
fn dispatch_cap_and_zero_row_step_boundary_are_fixed() {
    assert_eq!(CAP, 1_048_576);
    let warm = |count| {
        let guards = "if delivered == 1 then return 2 end\n".repeat(count);
        let source = format!("--!strict\n{guards}return 1\n");
        Draft::prepare(source.clone(), module(&source).unwrap()).map(|_| ())
    };
    // This boundary fails at O0. O2 is step-equivalent for the admitted
    // cases tested; the step count alone cannot pin the bytecode.
    assert_eq!(warm(30), Ok(()));
    assert_eq!(warm(31), Err("step budget"));
}
