//! What a new game in the live valley starts on: a published revision, or
//! one of the starts that come with the game. All are read by the same rules.
use super::{
    Action, Manifest, Opening, RULES, Rules, Scenario, VALLEY, VERSION, refused, rules, valley,
    written,
};
use crate::{Command, Recipe, Script, regions::identity, traffic::Dispatcher, validate_id};
use serde::Deserialize;
use std::{collections::BTreeSet, path::Path, sync::LazyLock};

/// It exists only once its plan and its script have passed every check.
pub(crate) struct Start {
    pub name: String,
    pub recipe: Recipe,
    pub rule: Dispatcher,
    pub opening: Opening,
}

/// A start of `assets/starts.json`, on the valley that comes with the game.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Bundled {
    /// As the player reads it. A name that a revision could have is refused.
    name: String,
    /// The rule it starts on, as in `apply_script`.
    script: Script,
    #[serde(default)]
    opening: Opening,
}

static BUNDLED: LazyLock<Vec<Bundled>> = LazyLock::new(|| {
    bundled(include_str!("../../assets/starts.json"))
        .unwrap_or_else(|e| panic!("assets/starts.json: {e}"))
});

fn bundled(json: &str) -> Result<Vec<Bundled>, String> {
    let starts: Vec<Bundled> = serde_json::from_str(json).map_err(|e| e.to_string())?;
    if starts.is_empty() {
        return Err("a new game needs a start".into());
    }
    let mut names = BTreeSet::new();
    for Bundled { name, .. } in &starts {
        if validate_id(name).is_ok() {
            return Err(format!("{name:?} could be the id of a revision"));
        }
        if !names.insert(name) {
            return Err(format!("two starts are named {name:?}"));
        }
    }
    Ok(starts)
}

impl Start {
    /// The one that the game opens on.
    pub fn first() -> &'static str {
        &BUNDLED[0].name
    }

    /// Those that come with the game, then the revisions here.
    pub fn names(revisions: &Path) -> Vec<String> {
        let bundled = BUNDLED.iter().map(|start| start.name.clone());
        bundled.chain(Scenario::valleys(revisions)).collect()
    }

    /// Takes as long as the script's checker does.
    pub fn read(name: &str, revisions: &Path) -> Result<Self, String> {
        let Some(start) = BUNDLED.iter().find(|start| start.name == name) else {
            let scenario = Scenario::new(revisions).map_err(|e| e.to_string())?;
            return scenario.start(name);
        };
        let plan = serde_json::from_str(include_str!("../../scenes/river.jsonl"))
            .map_err(|e| format!("bundled river: {e}"))?;
        let rule = start.script.clone().admit(None::<()>)?;
        Self::checked(name, &plan, start.opening.clone(), rule)
    }

    fn checked(
        name: &str,
        plan: &Command,
        opening: Opening,
        rule: Dispatcher,
    ) -> Result<Self, String> {
        Ok(Self {
            name: name.into(),
            recipe: valley(plan).ok_or("a new game requires the recipe of a valley")?,
            rule,
            opening,
        })
    }
}

impl Opening {
    /// Give each order in turn, up to the first that is refused.
    pub fn run(self, mut give: impl FnMut(Action) -> Result<(), String>) -> Result<(), String> {
        self.0.into_iter().try_for_each(|order| {
            let what = written(&order);
            give(order).map_err(|e| format!("its opening stops at {what}: {e}"))
        })
    }
}

impl Scenario {
    /// A published valley, as it was when its manifest was written. Takes as
    /// long as the script's checker does.
    pub(crate) fn start(&self, revision: &str) -> Result<Start, String> {
        let dir = self.directory(revision)?;
        let manifest = Manifest::read(&dir)?;
        if manifest.format != VALLEY
            || manifest.fingerprint_version != VERSION
            || manifest.bake.is_some()
        {
            return Err("this revision is not a valley, or of another version of the game".into());
        }
        if manifest.revision != revision {
            return Err("scenario revision mismatch".into());
        }
        let (plan, opening, _) = super::load(&dir, Some(&manifest.source))?;
        let script = rules(&dir)?;
        match (&script, &manifest.script) {
            (None, None) => {}
            (Some(_), None) => return Err(format!("{RULES} is not in the manifest")),
            (None, Some(_)) => return Err(format!("{RULES} is missing")),
            (Some(text), Some(published)) => {
                let here = Rules::of(text)?;
                if published.digest != here.digest {
                    return Err(format!("{RULES} has changed since it was published"));
                }
                crate::script::same_api(published.api).map_err(refused)?;
            }
        }
        let rule = Script::from(script).admit(None::<()>).map_err(refused)?;
        let start = Start::checked(revision, &plan, opening, rule)?;
        if identity::recipe_id(start.recipe)? != manifest.layout {
            return Err("plan layout mismatch".into());
        }
        Ok(start)
    }

    /// The revisions here that a new game can start on, by name. A folder
    /// whose name is no id is none. Whether each still passes its checks shows
    /// when one is started.
    #[cfg(feature = "viewer")]
    pub(crate) fn valleys(root: &std::path::Path) -> Vec<String> {
        let mut names: Vec<_> = (std::fs::read_dir(root).into_iter().flatten().flatten())
            .filter(|dir| Manifest::read(&dir.path()).is_ok_and(|m| m.format == VALLEY))
            .filter_map(|dir| dir.file_name().into_string().ok())
            .filter(|name| validate_id(name).is_ok())
            .collect();
        names.sort();
        names
    }
}

#[cfg(all(test, feature = "viewer"))]
#[test]
fn a_revision_starts_on_its_script_or_not_at_all() {
    use super::TempDir;
    let root = TempDir::new("start");
    let dir = root.0.join("r");
    std::fs::create_dir(&dir).unwrap();
    let write = |name: &str, text: &str| std::fs::write(dir.join(name), text).unwrap();
    write("plan.jsonl", include_str!("../../scenes/river.jsonl"));
    let scenario = Scenario::new(&root.0).unwrap();
    let publish = |script: Option<&str>| {
        let mut manifest = scenario.describe("r").unwrap();
        // Another build of the engine published it.
        manifest.build = "0".repeat(64);
        manifest.script = script.map(|text| Rules::of(text).unwrap());
        write("manifest.json", &serde_json::to_string(&manifest).unwrap());
    };
    publish(None);
    assert!(scenario.start("r").unwrap().rule.built_in());
    // A copy under the name of a start that comes with the game is not offered.
    let copy = root.0.join(Start::first());
    std::fs::create_dir(&copy).unwrap();
    std::fs::copy(dir.join("manifest.json"), copy.join("manifest.json")).unwrap();
    assert_eq!(Scenario::valleys(&root.0), ["r"]);
    assert!(scenario.candidate("r").is_err());

    // Its opening is more lines of its plan, so the digest of that has it too.
    let opens = |line: &str| {
        let river = include_str!("../../scenes/river.jsonl");
        write("plan.jsonl", &format!("{river}\n{line}\n"));
    };
    opens(r#"{"op":"set_time","minute":1200}"#);
    assert!(scenario.start("r").is_err());
    publish(None);
    assert_eq!(scenario.start("r").unwrap().opening.0.len(), 1);
    // What is held to be looked at is no rule of a game.
    opens(r#"{"op":"hold","quantity":"rain","value":70}"#);
    assert!(scenario.describe("r").is_err());
    opens("");
    publish(None);
    // No revision can have the name of a start that comes with the game.
    assert!(bundled(r#"[{"name":"r","script":"built_in"}]"#).is_err());

    // From here on each is that revision with one thing wrong.
    let refused = || scenario.start("r").is_err();
    // A script the manifest does not know of is not passed over.
    write(RULES, "--!strict\nreturn { version = 2 }\n");
    assert!(refused());
    #[cfg(feature = "luau-dispatch")]
    {
        std::fs::remove_file(dir.join(RULES)).unwrap();
        let broken = "--!strict\nreturn last_eligible\n";
        publish(Some(broken));
        assert!(refused(), "its script is missing");
        write(RULES, broken);
        assert!(refused(), "its script is broken");
    }
}
