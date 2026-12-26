//! Rules in Luau. A module is one table: the version of the API it is
//! written for, and a function for each thing it decides or hears. `api`
//! lists them, `vm` runs them and `check` holds a script to their types.
//!
//! A script is all of strict Luau with no library, so there is no clock, no
//! randomness and no file to reach. The module starts afresh for each call:
//! it keeps nothing, and a rule that has to remember needs a place in the
//! engine. Its own handlers speak for the valley, and each of its `voices` for
//! people of other kinds: what one is told the others never hear. A valley's published revision has a script (`scenario::Start`), and
//! a save has the one in force (`script::Slot`); journals do not yet.
#[cfg(test)]
use crate::script::Dispatcher;
use crate::{
    script::{Answered, Ask, Host, LIBRARY, MAX_SOURCE, News, Orders, Untaken, Voice},
    traffic::{Denied, Job, Reason, group},
};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::ffi::CStr;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

mod api;
mod check;
mod vm;
use check::abi;

pub(crate) const API: u32 = api::VERSION;
#[cfg(feature = "viewer")]
pub(crate) use api::definitions;

const STEPS_PER_TICK: u64 = 32_768;
const CAP: usize = 1 << 20;

/// Wrap source in a function returning `Rules` for type checking while
/// preserving line numbers. The VM compiled the script first so it cannot
/// end this function early.
fn typed(source: &str) -> Result<String, &'static str> {
    let body = (source.strip_prefix("--!strict"))
        .and_then(|rest| rest.strip_prefix("\r\n").or(rest.strip_prefix('\n')))
        .ok_or("expected --!strict")?;
    Ok(format!(
        "--!strict\nlocal function rules(): Rules {body}\nend\nreturn rules\n"
    ))
}

fn module(source: &str) -> Result<String, String> {
    if source.len() > MAX_SOURCE {
        return Err(format!("longer than {MAX_SOURCE} bytes"));
    }
    if vm::version() != Some(abi::LUAU) {
        return Err("VM version mismatch".into());
    }
    Ok(typed(source)?)
}

fn strict(module: &str) -> Result<(), String> {
    let bin = checker().map_err(|e| e.reason())?;
    let input = format!("{}\0{module}", api::definitions());
    if std::env::var_os(NAMED).is_some() {
        return check::check(&mut Command::new(&bin), &input, Duration::from_secs(10));
    }
    type StrictCache = Mutex<HashMap<[u8; 32], Result<(), String>>>;
    static CACHE: OnceLock<StrictCache> = OnceLock::new();
    let meta = std::fs::metadata(&bin).map_err(|_| "checker unavailable")?;
    let mut hasher = Sha256::new();
    hasher.update(bin.as_os_str().as_encoded_bytes());
    hasher.update(b"\0");
    hasher.update(meta.len().to_le_bytes());
    if let Ok(Ok(mtime)) = meta
        .modified()
        .map(|t| t.duration_since(std::time::UNIX_EPOCH))
    {
        hasher.update([1]);
        hasher.update(mtime.as_secs().to_le_bytes());
        hasher.update(mtime.subsec_nanos().to_le_bytes());
    } else {
        hasher.update([0]);
    }
    hasher.update(b"\0");
    hasher.update(abi::CHECKED.as_bytes());
    hasher.update(b"\0");
    hasher.update(input.as_bytes());
    let key: [u8; 32] = hasher.finalize().into();
    let cache = CACHE.get_or_init(Default::default);
    if let Some(cached) = cache.lock().unwrap().get(&key) {
        return cached.clone();
    }
    let disk_entry = std::env::var_os(DISK_CACHE)
        .map(PathBuf::from)
        .filter(|dir| dir.is_dir())
        .map(|dir| {
            let mut hex = String::with_capacity(64);
            for byte in key {
                use std::fmt::Write;
                let _ = write!(&mut hex, "{byte:02x}");
            }
            (dir, hex)
        });
    if let Some((dir, hex)) = &disk_entry
        && let Ok(text) = std::fs::read_to_string(dir.join(hex))
    {
        let cached = if text == "ok" {
            Some(Ok(()))
        } else {
            text.strip_prefix("err:").map(|msg| Err(msg.to_owned()))
        };
        if let Some(cached) = cached {
            cache.lock().unwrap().insert(key, cached.clone());
            return cached;
        }
    }
    let result = check::check(&mut Command::new(&bin), &input, Duration::from_secs(10));
    if result.as_ref().map_err(String::as_str) != Err("checker timed out") {
        cache.lock().unwrap().insert(key, result.clone());
        if let Some((dir, hex)) = &disk_entry {
            static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let payload = match &result {
                Ok(()) => "ok".to_owned(),
                Err(msg) => format!("err:{msg}"),
            };
            let tmp = dir.join(format!(
                "{hex}.tmp.{}.{}",
                std::process::id(),
                SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            ));
            if std::fs::write(&tmp, payload).is_ok()
                && std::fs::rename(&tmp, dir.join(hex)).is_err()
            {
                let _ = std::fs::remove_file(&tmp);
            }
        }
    }
    result
}

/// Names a checker to use instead of the one beside the engine.
const NAMED: &str = "STRATEGY_DISPATCH_CHECK";
/// Optional directory for sharing strict-checker outcomes across subprocesses.
const DISK_CACHE: &str = "STRATEGY_DISPATCH_CACHE";

/// Why there is no strict checker to run.
pub(crate) enum NoChecker {
    /// The environment names a path that is not an absolute path to a file.
    Named { path: PathBuf },
    /// None is named, and none stands beside the engine.
    Missing,
}

impl NoChecker {
    fn reason(&self) -> &'static str {
        match self {
            Self::Named { path } if !path.is_absolute() => {
                "STRATEGY_DISPATCH_CHECK must be an absolute path"
            }
            _ => "checker unavailable",
        }
    }

    /// What a player is told to do about it.
    #[cfg(feature = "viewer")]
    pub(crate) fn remedy(&self) -> String {
        match self {
            Self::Named { path } => format!(
                "{NAMED} is {path:?}, not the full path of a script checker · Correct it or unset it"
            ),
            Self::Missing => "The script checker is missing · Run cargo build to make it".into(),
        }
    }
}

/// The strict checker: a program of its own, named by the environment or
/// found beside this one.
pub(crate) fn checker() -> Result<PathBuf, NoChecker> {
    if let Some(named) = std::env::var_os(NAMED) {
        let path = PathBuf::from(named);
        return match path.is_absolute() && path.is_file() {
            true => Ok(path),
            false => Err(NoChecker::Named { path }),
        };
    }
    let name = format!("dispatch-check{}", std::env::consts::EXE_SUFFIX);
    std::env::current_exe()
        .ok()
        .map(|exe| exe.with_file_name(name))
        .filter(|beside| beside.is_file())
        .ok_or(NoChecker::Missing)
}

const EVERY: u32 = crate::TICK_HZ;
const VOICES: usize = 4;

#[derive(Clone)]
struct Speaker {
    voice: Voice,
    handlers: Vec<&'static CStr>,
    spent: u64,
}

impl Speaker {
    fn name(&self) -> String {
        match self.voice.others() {
            [] => "the valley's handlers".into(),
            kinds => {
                let kinds: Vec<_> = kinds.iter().map(|kind| kind.name()).collect();
                format!("the voice for {}", kinds.join(" and "))
            }
        }
    }

    /// Take a named function for a handler, if it is one.
    fn declare(&mut self, name: &str) -> Result<(), String> {
        let mut known = api::HANDLERS.iter();
        let known = known
            .find(|h| h.name.to_str() == Ok(name))
            .ok_or_else(|| format!("no handler is named {name}"))?;
        if !self.voice.others().is_empty() && !known.anyone {
            return Err(format!(
                "{name} is told to the valley alone, not to a voice"
            ));
        }
        self.handlers.push(known.name);
        Ok(())
    }
}

pub(crate) struct Draft {
    pub(crate) path: Option<PathBuf>,
    pub(crate) name: String,
    source: String,
    bytecode: Arc<[u8]>,
    vm: Option<vm::Vm>,
    speakers: Vec<Speaker>,
    every: Option<u32>,
    loads: vm::Budget,
    news: vm::Budget,
    pub(crate) rejected: Option<String>,
    pub(crate) decided: bool,
    #[cfg(test)]
    pub(crate) attempts: usize,
}

fn full() -> vm::Budget {
    vm::Budget {
        steps: STEPS_PER_TICK,
        collect: true,
    }
}

impl Draft {
    /// A rule from this text, or why it is none.
    pub(crate) fn admit(source: String) -> Result<Self, String> {
        let module = module(&source)?;
        // Its own compiler and shape first: they need no other program.
        let draft = Self::prepare(source)?;
        strict(&module)?;
        Ok(draft)
    }

    /// The rule of a save, by its own compiler and shape. It is in force only
    /// once it has passed `check_again` too.
    pub(crate) fn saved(name: String, source: String, decided: bool) -> Result<Self, String> {
        Ok(Self {
            name,
            decided,
            ..Self::prepare(source)?
        })
    }

    /// Hold it to the types of this engine's API once more. Takes as long as
    /// the checker does.
    pub(crate) fn check_again(&self) -> Result<(), String> {
        // The checker stands beside the built engine, not beside a unit test.
        if cfg!(test) {
            return Ok(());
        }
        strict(&module(&self.source)?)
    }

    pub(crate) fn stage(path: &Path, text: &str) -> Result<Self, String> {
        let draft = Self::admit(text.to_owned())?;
        // A resident scene has no command log to put a script's orders in.
        if draft.listens() {
            return Err("a draft session has only the load handler".into());
        }
        Ok(Self {
            path: Some(path.to_owned()),
            ..draft
        })
    }

    fn fresh_copy(&self, vm: vm::Vm) -> Self {
        let mut speakers = self.speakers.clone();
        for s in &mut speakers {
            s.spent = 0;
        }
        Self {
            path: None,
            name: self.name.clone(),
            source: self.source.clone(),
            bytecode: Arc::clone(&self.bytecode),
            vm: Some(vm),
            speakers,
            every: self.every,
            loads: full(),
            news: full(),
            rejected: None,
            decided: self.decided,
            #[cfg(test)]
            attempts: 0,
        }
    }

    /// The same checked module in a VM of its own, loaded from cached bytecode.
    pub(crate) fn again(&self) -> Result<Self, String> {
        let vm = vm::Vm::load_bytecode(CAP, &self.bytecode)?;
        Ok(self.fresh_copy(vm))
    }

    /// Move the live VM into a hearing copy while keeping metadata intact here.
    /// If the hearing is cancelled before returning, the next call reloads from
    /// the cached bytecode.
    pub(crate) fn lend(&mut self) -> Result<Self, String> {
        let vm = match self.vm.take() {
            Some(vm) => vm,
            None => vm::Vm::load_bytecode(CAP, &self.bytecode)?,
        };
        Ok(self.fresh_copy(vm))
    }

    fn prepare(source: String) -> Result<Self, String> {
        let (mut vm, bytecode) = vm::Vm::compile_and_load(CAP, &source)?;
        let mut version = None;
        let mut every = None;
        let mut voices = 0;
        let mut own = Speaker {
            voice: Voice::valley(),
            handlers: Vec::new(),
            spent: 0,
        };
        let mut steps = full();
        vm.entries(0, &mut steps, &mut |_, entry, _| {
            match *entry {
                [vm::Value::Text("version"), vm::Value::Number(n)] => version = Some(n),
                [vm::Value::Text("every"), vm::Value::Number(n)] => {
                    let ticks = api::whole(n).ok().filter(|n| *n >= EVERY);
                    let bad = || format!("every must be a whole number of ticks from {EVERY}");
                    every = Some(ticks.ok_or_else(bad)?);
                }
                [vm::Value::Text("voices"), vm::Value::List(list)] => {
                    if list.len() > VOICES {
                        return Err(format!("a module has at most {VOICES} voices"));
                    }
                    voices = list.len();
                }
                [vm::Value::Text(name), vm::Value::Function] => own.declare(name)?,
                [vm::Value::Text(name), _] => {
                    return Err(format!("{name} is neither the version nor a handler"));
                }
                _ => return Err("a module has only named entries".into()),
            }
            Ok(vm::Answer::Nil)
        })?;
        let mut speakers = vec![own];
        for n in 1..=voices {
            let voice = Self::voice(&mut vm, n, &mut steps)?;
            let mut kinds = voice.voice.others().iter();
            if let Some(kind) = kinds.find(|k| speakers.iter().any(|s| s.voice.speaks_for(**k))) {
                return Err(format!("two voices speak for a {kind}"));
            }
            speakers.push(voice);
        }
        if speakers.iter().any(|s| s.handlers.contains(&api::TICK)) != every.is_some() {
            return Err(
                "tick and every go together: every says how many ticks lie between two".into(),
            );
        }
        match version {
            Some(n) if n == f64::from(api::VERSION) => {}
            Some(n) => {
                return Err(format!(
                    "written for version {n} of the rules, and this is version {}",
                    api::VERSION
                ));
            }
            None => return Err(format!("it needs version = {}", api::VERSION)),
        }
        let shipped = LIBRARY.iter().find(|s| s.1 == source);
        Ok(Self {
            path: None,
            name: shipped.map_or("edited", |s| s.0).into(),
            source,
            bytecode,
            vm: Some(vm),
            speakers,
            every,
            loads: full(),
            news: full(),
            rejected: None,
            decided: false,
            #[cfg(test)]
            attempts: 0,
        })
    }

    /// What one of the module's voices declares.
    fn voice(vm: &mut vm::Vm, n: usize, steps: &mut vm::Budget) -> Result<Speaker, String> {
        let mut kinds = Vec::new();
        let mut handlers = Vec::new();
        vm.entries(n, steps, &mut |_, entry, _| {
            match *entry {
                [vm::Value::Text("kinds"), vm::Value::List(list)] => {
                    for kind in list {
                        let vm::Value::Text(kind) = kind else {
                            return Err("kinds is a list of names".into());
                        };
                        kinds.push((*kind).to_owned());
                    }
                }
                [vm::Value::Text(name), vm::Value::Function] => handlers.push(name.to_owned()),
                _ => return Err("a voice has kinds and handlers, and nothing else".into()),
            }
            Ok(vm::Answer::Nil)
        })?;
        let kinds: Vec<_> = kinds.iter().map(String::as_str).collect();
        let mut speaker = Speaker {
            voice: Voice::of(&kinds)?,
            handlers: Vec::new(),
            spent: 0,
        };
        handlers.iter().try_for_each(|name| speaker.declare(name))?;
        Ok(speaker)
    }

    /// A script without the checker's pass, also for faults it would refuse.
    #[cfg(test)]
    pub(crate) fn fixture(source: &str) -> Dispatcher {
        Dispatcher::Luau(Box::new(Self::prepare(source.into()).unwrap()))
    }

    /// A script that comes with the game, without the checker's pass.
    #[cfg(test)]
    pub(crate) fn shipped(name: &str) -> Dispatcher {
        Self::fixture((LIBRARY.iter()).find(|s| s.0 == name).unwrap().1)
    }

    pub(crate) fn source(&self) -> &str {
        &self.source
    }

    pub(crate) fn loads(&self) -> bool {
        self.speakers[0].handlers.contains(&api::LOAD)
    }

    pub(crate) fn listens(&self) -> bool {
        let mut handlers = self.speakers.iter().flat_map(|s| &s.handlers);
        handlers.any(|h| *h != api::LOAD)
    }

    pub(crate) fn every(&self) -> Option<u32> {
        self.every
    }

    pub(crate) fn hears(&self, news: &News) -> bool {
        let due = match news {
            News::Tick(now) => (self.every).is_some_and(|n| now.tick.is_multiple_of(n.into())),
            _ => true,
        };
        let handler = api::handler(news);
        due && self.speakers.iter().any(|s| s.handlers.contains(&handler))
    }

    pub(crate) fn begin_loads(&mut self) {
        self.loads = full();
    }

    pub(crate) fn decide(&mut self, job: &Job<'_>) -> Result<u32, Reason> {
        #[cfg(test)]
        {
            self.attempts += 1;
        }
        let ask = vm::Ask {
            handler: api::LOAD,
            voice: 0,
            facts: &job.facts(),
            questions: &[],
            orders: &[],
        };
        let none = &mut |_: usize, _: &[vm::Value<'_>], _: &mut u64| {
            unreachable!("no host function was given")
        };
        if self.vm.is_none() {
            self.vm = Some(vm::Vm::load_bytecode(CAP, &self.bytecode)?);
        }
        let vm = self.vm.as_mut().expect("just loaded");
        let n = (vm.call(&ask, &mut self.loads, none)?).ok_or("expected one number")?;
        // Reject fractions, negatives, infinities, NaN and overflow before
        // the ordinary stock, demand, capacity and skip checks.
        Ok(api::whole(n).map_err(|_| "expected a u32 load")?)
    }

    /// Tell the handler for this news, if there is one, and after it that of
    /// each voice whose news it is. The orders of each are tried
    /// in turn on a copy of the delivery and none is taken here. A group order
    /// that somebody cannot follow is given to nobody, work that no longer fits
    /// in the tick is left for a later one, and the script goes on;
    /// any other refusal drops all that this voice ordered. An error is
    /// the script's own: it stopped, or ran over its budget. The `first` news
    /// of a tick starts that tick's budget, whether or not it wants to hear it.
    /// All voices spend that one.
    pub(crate) fn hear<H: Host>(
        &mut self,
        valley: &H,
        news: &News,
        first: bool,
    ) -> Result<Answered<H::Tried>, String> {
        if first {
            self.news = full();
            self.speakers.iter_mut().for_each(|s| s.spent = 0);
        }
        if !self.hears(news) {
            return Ok(Answered::default());
        }
        if self.vm.is_none() {
            self.vm = Some(vm::Vm::load_bytecode(CAP, &self.bytecode)?);
        }
        let handler = api::handler(news);
        let questions = &*api::QUESTION_NAMES;
        let orders = &*api::ORDER_NAMES;
        let mut all = Answered::default();
        for voice in 0..self.speakers.len() {
            let speaker = &self.speakers[voice];
            let asker = valley.ask(&speaker.voice);
            if !speaker.handlers.contains(&handler) || !asker.hears(news) {
                continue;
            }
            let ask = vm::Ask {
                handler,
                voice,
                facts: &api::told(news, &asker),
                questions,
                orders,
            };
            let mut refusals = Vec::new();
            let mut copy = None;
            let mut given = Ok(Vec::new());
            let had = self.news.steps;
            let vm = self.vm.as_mut().expect("just loaded");
            let called = vm.call(&ask, &mut self.news, &mut |row, args, left| {
                let Some(order) = row.checked_sub(api::QUESTIONS.len()) else {
                    let question = &api::QUESTIONS[row];
                    api::charge(left, (question.steps)(args))?;
                    return (question.run)(&asker, args);
                };
                let row = &api::ORDERS[order];
                let no = |order, reason| Untaken { order, reason };
                let answer = |refused: &[group::Refused]| match row.name {
                    api::GROUP => api::cannot(refused),
                    _ => vm::Answer::Nil,
                };
                // Whether it is an order, and theirs to give, comes before the
                // steps that are left: else the script reads from what follows
                // how many another voice took.
                let mut refuse = |order, why| {
                    api::charge(left, api::REFUSED)?;
                    if given.is_ok() {
                        given = Err(no(order, why));
                    }
                    Ok(answer(&[]))
                };
                let mut order = match (row.run)(args) {
                    Ok(order) => order,
                    Err(why) => return refuse(None, why),
                };
                if let Err(why) = asker.may_give(&order) {
                    return refuse(Some(order), why);
                }
                let steps = (row.steps)(args);
                if api::work_later(row, steps, *left) {
                    let said = |no: &Untaken| no.reason == api::WORK_LATER;
                    if given.is_ok() && !refusals.iter().any(said) {
                        refusals.push(no(Some(order), api::WORK_LATER.into()));
                    }
                    return Ok(answer(&[]));
                }
                api::charge(left, steps)?;
                let mut refused = Vec::new();
                if let Ok(orders) = &mut given {
                    let copy = copy.get_or_insert_with(|| {
                        (all.after.clone()).unwrap_or_else(|| valley.copy())
                    });
                    match valley.take(&speaker.voice, copy, &mut order) {
                        Ok(cannot) if cannot.is_empty() => orders.push(order),
                        Ok(cannot) => {
                            let each = |say: &dyn Fn(Denied) -> String| -> Vec<_> {
                                let cannot = cannot.iter().cloned();
                                cannot
                                    .map(|(resident, why)| group::Refused {
                                        resident,
                                        why: say(why),
                                    })
                                    .collect()
                            };
                            let reason = group::refusal(&each(&Denied::in_full));
                            refusals.push(no(Some(order), reason));
                            refused = each(&|why| asker.told(why));
                        }
                        // No script hears why, only the player.
                        Err(why) => given = Err(no(Some(order), why.in_full())),
                    }
                }
                Ok(answer(&refused))
            });
            if let Err(why) = called {
                let most = self.speakers.iter().max_by_key(|s| s.spent);
                let most = most.filter(|s| s.spent > 0 && vm::overran(&why));
                let before = most.map_or(String::new(), |s| {
                    format!(" · {} took {} steps of that before", s.name(), s.spent)
                });
                return Err(match speaker.voice.others() {
                    [] => why + &before,
                    _ => format!("{}: {why}{before}", speaker.name()),
                });
            }
            let taken = match given {
                Ok(orders) => {
                    all.after = copy.or(all.after);
                    orders
                }
                Err(no) => {
                    refusals.push(no);
                    Vec::new()
                }
            };
            all.orders.push(Orders {
                voice: speaker.voice.others().to_vec(),
                taken,
                refused: refusals,
            });
            drop(asker);
            self.speakers[voice].spent += had - self.news.steps;
        }
        self.decided = true;
        Ok(all)
    }
}

#[test]
fn a_module_states_its_version_and_only_known_handlers() {
    let refusal = |body: &str| Draft::prepare(body.into()).err();
    assert_eq!(refusal("return { version = 2 }"), None);
    let ticks = "return { version = 2, every = 600, tick = function() end }";
    assert_eq!(refusal(ticks), None);
    let voice = |of: &str| format!("return {{ version = 2, every = 60, voices = {{ {of} }} }}");
    let raid = "{ kinds = { 'stranger' }, tick = function() end }";
    assert_eq!(refusal(&voice(raid)), None);
    for of in [
        "{ tick = function() end }",
        "{ kinds = { 'villager' }, tick = function() end }",
        "{ kinds = { 'nobody' }, tick = function() end }",
        "{ kinds = { 'stranger' }, tick = function() end, sighting = function() end }",
        &format!("{raid}, {raid}"),
        "7",
    ] {
        assert!(refusal(&voice(of)).is_some(), "{of}");
    }
    for body in [
        "return { version = 1 }",
        "return {}",
        "return { version = 2, arival = function() end }",
        "return { version = 2, every = 600 }",
        "return { version = 2, tick = function() end }",
        "return { version = 2, every = 1, tick = function() end }",
        "return 1",
        "x = 1 return { version = 2 }",
        "while true do end",
    ] {
        assert!(refusal(body).is_some(), "{body}");
    }
}
