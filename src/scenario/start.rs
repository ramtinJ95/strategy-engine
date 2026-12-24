//! What a new game in the live valley starts on: a published revision, or
//! the valley that comes with the game. Both are read by the same rules.
use super::{Manifest, RULES, Rules, Scenario, VALLEY, VERSION, refused, rules, valley};
use crate::{Command, Recipe, Script, regions::identity, traffic::Dispatcher};

/// It exists only once its plan and its script have passed every check.
pub(crate) struct Start {
    pub name: String,
    /// What its land is called, whatever is played on it.
    pub land: String,
    pub recipe: Recipe,
    pub rule: Dispatcher,
}

fn river() -> Result<Command, String> {
    serde_json::from_str(include_str!("../../scenes/river.jsonl"))
        .map_err(|e| format!("bundled river: {e}"))
}

impl Start {
    /// The valley that comes with the game, by the name the player reads.
    pub const BUNDLED: &str = "Riverside Valley";

    fn checked(name: &str, plan: &Command, script: Option<String>) -> Result<Self, String> {
        let recipe = valley(plan).ok_or("a new game requires the recipe of a valley")?;
        let bundled = valley(&river()?).ok_or("bundled river requires a recipe")?;
        let same = identity::recipe_id(recipe)? == identity::recipe_id(bundled)?;
        Ok(Self {
            name: name.into(),
            land: if same { Self::BUNDLED } else { name }.into(),
            recipe,
            rule: Script::from(script).admit(None).map_err(refused)?,
        })
    }

    /// The valley that comes with the game. It has no script while a save
    /// has no place for one: every save there would be refused.
    pub fn bundled() -> Result<Self, String> {
        Self::checked(Self::BUNDLED, &river()?, None)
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
        let (plan, _) = super::load(&dir, Some(&manifest.source))?;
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
                if published.api != here.api {
                    return Err(refused(format!(
                        "written for version {} of the rules, and this is version {}",
                        published.api, here.api
                    )));
                }
            }
        }
        let start = Start::checked(revision, &plan, script)?;
        if identity::recipe_id(start.recipe)? != manifest.layout {
            return Err("plan layout mismatch".into());
        }
        Ok(start)
    }

    /// The revisions here that a new game can start on, by name. Whether
    /// each still passes its checks shows when one is started.
    #[cfg(feature = "viewer")]
    pub(crate) fn valleys(root: &std::path::Path) -> Vec<String> {
        let mut names: Vec<_> = (std::fs::read_dir(root).into_iter().flatten().flatten())
            .filter(|dir| Manifest::read(&dir.path()).is_ok_and(|m| m.format == VALLEY))
            .filter_map(|dir| dir.file_name().into_string().ok())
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
    assert_eq!(Scenario::valleys(&root.0), ["r"]);
    assert!(scenario.candidate("r").is_err());

    // From here on each is that revision with one thing wrong.
    let refused = || scenario.start("r").is_err();
    // A script the manifest does not know of is not passed over.
    write(RULES, "--!strict\nreturn { version = 1 }\n");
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
