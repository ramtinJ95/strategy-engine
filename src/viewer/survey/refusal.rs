//! Engine refusals in the player's words. Every rule the engine names in
//! English is read here, once, with the names the player knows.
use super::{Survey, controls::Stage as _, works::NOT_BUILT};
use crate::regions::{WallEdit, view::SiteTool};
use crate::traffic::{
    build::ORDER,
    group::{CANNOT, NEXT_REASON, Refused},
};
use crate::viewer::hud::{APPLY, ROTATE};
use crate::wall::line_of;

/// What the player calls each id a refusal names: walls, gates and people
/// by their cards, roads and buildings by theirs. Inside the refusal of an
/// edit, all but ordered work is the edited thing.
struct DisplayNames<'a> {
    survey: &'a Survey,
    edited: Option<String>,
}

impl DisplayNames<'_> {
    fn of(&self, id: &str) -> String {
        let survey = self.survey;
        match &self.edited {
            Some(edited) if !id.starts_with(ORDER) => edited.clone(),
            // Walls, gates and people have their names by now.
            _ if id.contains(' ') => id.into(),
            // Or lie where nothing is loaded.
            _ if line_of(id).1.is_some() => survey.barrier_name(id),
            _ if survey.live.roads.lines.contains_key(id) => survey.road_name(id),
            _ => survey.site_name(id),
        }
    }
}

impl Survey {
    pub(in crate::viewer) fn blocker(&self, reason: &str) -> String {
        if let Some(why) = reason.strip_prefix("cannot undo: ") {
            return format!("Not undone · {}", self.blocker(why));
        }
        if reason.contains(CANNOT) {
            return self.group_blocker(reason);
        }
        let edit = (reason.strip_prefix("cannot edit ")).and_then(|rest| rest.split_once(": "));
        let new = |id| {
            self.live.cache.loaded_site(id).is_none() && !self.live.roads.lines.contains_key(id)
        };
        if let Some((_, why)) = edit.filter(|e| new(e.0)) {
            return format!("{NOT_BUILT} · {}", self.blocker(why));
        }
        let reason = self.with_names(reason);
        let reason = reason.as_str();
        let named = (reason.strip_prefix("road ")).and_then(|r| r.split_once(": "));
        let reason = named.map_or(reason, |(_, why)| why);
        let names = DisplayNames {
            survey: self,
            edited: None,
        };
        if let Some(words) = rule(reason, &names) {
            return words;
        }
        if let Some(id) = reason.strip_prefix("road would cross site ") {
            return format!("Road overlaps the {}", self.site_name(id));
        }
        if let Some(id) = reason
            .strip_prefix("new approach would disconnect ")
            .and_then(|s| s.strip_suffix(" from its road"))
        {
            return format!("Would cut off the {}", self.site_name(id));
        }
        if let Some((what, id)) = reason.split_once(crate::regions::SHUT_BY) {
            return format!("{what}{} is in the way", names.of(id));
        }
        if let Some(id) = reason.strip_prefix("sites require 1.5 m of clearance from ") {
            return format!("Too close to {} · 1.5\u{a0}m gap", self.site_name(id));
        }
        if let Some(id) = reason.strip_prefix("building would block the approach to ") {
            return format!("Blocks the path to the {}", self.site_name(id));
        }
        for (prefix, words) in [
            ("building would cover the end of road ", "Covers the end of"),
            (
                "building would cover a junction of road ",
                "Covers a junction of",
            ),
            ("no way round the building for road ", "No room to bend"),
        ] {
            if let Some(id) = reason.strip_prefix(prefix) {
                return format!("{words} {}", self.road_name(id));
            }
        }
        if let Some((from, to)) = reason
            .strip_prefix("no road connection from ")
            .or_else(|| reason.strip_prefix("no open way from "))
            .and_then(|route| route.split_once(" to "))
        {
            return format!(
                "No way from the {} to the {}",
                self.site_name(from),
                self.site_name(to)
            );
        }
        match reason {
            _ if reason.starts_with("gate ") && reason.ends_with("up to 2 m wide") => {
                "Too wide for the gate · 2\u{a0}m at most"
            }
            _ if reason.ends_with("out of its gate") => "The road must stay in its gate",
            _ if reason.ends_with("is still part of the current trial") => {
                "Still assigned to a delivery"
            }
            _ if named.is_some() && reason.contains("too steep") => "Too steep for a road",
            _ if reason.contains("would not meet the bank before the road turns") => {
                "Bridge needs a longer run · Click farther from the water"
            }
            _ if reason.contains("deck would stand in the deck of road") => {
                "A bridge stands here · Join its road past either end"
            }
            _ if reason.contains("deck would span") || reason.contains("wider than its kit's") => {
                "Too wide to bridge here"
            }
            _ if reason.contains("too much of the river with its piers") => {
                "Piers would block the river · Try timber"
            }
            _ if reason.contains("too narrow a stream for an arch") => {
                "Too narrow for an arch · Try timber"
            }
            _ if reason.contains("seat would rest on") => "Bank too steep for a bridge",
            _ if reason.contains("has no water to cross") => "Too close to the water",
            _ if reason.contains("walking footprint meets a deck") => {
                "Meets the bridge off its ends"
            }
            _ if reason.contains("cart road exceeds 10% grade") => "Too steep for carts",
            "door steps overlap the road" => "Steps on the road · Move back",
            _ if reason.contains("the race of site") => "Too close to the millrace",
            "site too steep for a level foundation" => "Too steep · Find gentler ground",
            "door needs too many steps" => {
                return format!("Too steep at the door · Try {} to turn it", ROTATE.name());
            }
            "path would cross water" | "walking footprint crosses water; no bridge or ford" => {
                "Path crosses water · Move inland"
            }
            "path to the road is too steep"
            | "native road too steep for full-width foot clearance" => {
                return format!("Path too steep · Try {} to turn the door", ROTATE.name());
            }
            _ if reason.starts_with("tree would intersect")
                || reason.ends_with("would intersect a tree") =>
            {
                "Too close to a tree"
            }
            "road would enter an ungraded relief band" => "Too steep for a road",
            "road would intersect a site or its setback" => "Road too close to a building or tree",
            "road would cross water" => "Road crosses water",
            "a road can cross a wall only straight through a gate" => {
                "Go straight through the gate"
            }
            "road segments must be at least 0.01 m long" => "Move farther from the last point",
            "a streamed road needs 2..32 points" => {
                return format!("Road full · Finish with {}", APPLY.name());
            }
            "at most 16 streamed roads" => "No more roads fit in the valley",
            "at most 16 streamed buildings" => "Town full · Vacate a building first",
            _ if reason.starts_with("at most 16 streamed buildings,") => {
                "Town full with what is ordered · Call a building off or vacate one first"
            }
            "site footprint would enter the river" => "In the water · Move inland",
            "building would stand on a retaining wall" => "On the terrace wall · Move clear",
            "the path to the road would cross a retaining wall" => {
                return format!("Door path meets a wall · Try {}", ROTATE.name());
            }
            "no road approach for this building" => {
                return format!(
                    "No path to the road · Try {} to turn the door",
                    ROTATE.name()
                );
            }
            "building needs a nearby road" => "Too far from a road",
            "point outside baked terrain" => "Outside the valley",
            _ if reason.starts_with("site would overlap a road") => "Too close to the road",
            _ if reason.starts_with("loaded approach") => "Not enough space for a delivery",
            _ => return self.with_sites(reason),
        }
        .to_owned()
    }

    /// A wall refusal in the player's words. The tool knows which line it
    /// draws, so a line in its own way reads differently from a neighbour.
    pub(super) fn wall_blocker(&self, edit: &WallEdit, reason: &str) -> String {
        if let (WallEdit::Wall { id, .. }, Some(other)) = (
            edit,
            reason.strip_prefix("sites require 1.5 m of clearance from "),
        ) && line_of(other).0 == id
        {
            return "Doubles back · Go on or turn at the tower".into();
        }
        if reason.contains("wall crosses road")
            && !reason.contains("too wide for a gate")
            && matches!(
                self.live.roads.tool,
                Some(SiteTool::Wall { gates: true, .. })
            )
        {
            return "No gate fits this crossing · Try a straight, square stretch".into();
        }
        self.blocker(reason)
    }

    /// The same from the engine's text of a refused order.
    pub(super) fn group_blocker(&self, text: &str) -> String {
        format!("Nobody was ordered\n{}", self.refused(&refusals(text)))
    }
}

/// A refusal over someone in the way, by the name on their card.
fn in_the_way(reason: &str) -> Option<String> {
    let rest = reason.rsplit(": ").next()?;
    let rest = rest.strip_prefix("wait for ").unwrap_or(rest);
    // A name can hold a space.
    [
        (" to pass", "has to pass first · Try again soon"),
        (" to clear the crossing", "is in the way · Try again soon"),
        (" to clear the gate", "is under it · Try again soon"),
        (
            " stands in the way",
            "stands in the way · Send them on first",
        ),
        (
            " is to stand there",
            "is on the way there · Send them elsewhere first",
        ),
        (" stands there", "waits there · Send them on first"),
        (" lies there", "fell there"),
        (
            " is still on the old route there",
            "is still on the way through · Try again soon",
        ),
    ]
    .iter()
    .find_map(|(what, says)| Some(format!("{} {says}", rest.strip_suffix(what)?)))
}

/// Refusals of the wall and work rules in the player's words, or None for
/// a rule that is not about walls.
fn rule(reason: &str, names: &DisplayNames) -> Option<String> {
    let has = |text: &str| reason.contains(text);
    if let Some((id, why)) =
        (reason.strip_prefix("cannot edit ")).and_then(|rest| rest.split_once(": "))
    {
        let edited = names.of(id);
        // All it can say more is what work it bars.
        let named = DisplayNames {
            survey: names.survey,
            edited: Some(edited.clone()),
        };
        let why = rule(why, &named)?;
        return Some(format!("{edited} unchanged · {why}"));
    }
    if has(" is ordered · ") {
        return Some(reason.into());
    }
    if let Some(words) = in_the_way(reason) {
        return Some(words);
    }
    if let Some(id) = reason
        .strip_prefix("the leaves of gate ")
        .and_then(|rest| rest.strip_suffix(" are off their hinges"))
    {
        return Some(format!("{} cannot close · A leaf is down", names.of(id)));
    }
    for (before, after, says) in [
        (
            "gate ",
            " is already in that position",
            " stands that way already",
        ),
        ("road ", " is already closed", " is closed already"),
        (
            "",
            " takes no more than it needs",
            " takes no more than it needs",
        ),
    ] {
        let id = (reason.strip_prefix(before)).and_then(|rest| rest.strip_suffix(after));
        if let Some(id) = id {
            return Some(names.of(id) + says);
        }
    }
    if let Some(id) = (reason.strip_prefix("unknown authored road "))
        .or_else(|| reason.strip_prefix("unknown gate "))
    {
        return Some(format!("There is no {id} here"));
    }
    if let Some((_, id)) = reason.split_once(" would block the approach to ") {
        return Some(format!("Blocks the path to the {}", names.of(id)));
    }
    if let Some((id, _)) = reason
        .strip_prefix("would cut ")
        .and_then(|rest| rest.split_once(" off from its road"))
        .or_else(|| reason.split_once(" needs a road approach;"))
    {
        return Some(format!("Cuts off the {}", names.of(id)));
    }
    if (has("no road connection from ") || has("no open way from "))
        && let Some(order) = reason.split(' ').find(|word| word.starts_with(ORDER))
    {
        let when = match names.survey.goods_come(order) {
            true => "once its goods have come",
            false => "first",
        };
        return Some(format!(
            "Goods come this way for {} · Call it off {when}",
            names.of(order)
        ));
    }
    let words = if has("too wide for a gate") {
        "Too wide for a gate · Repave the road to 2 m first"
    } else if has("wall crosses road") {
        "Crosses the road · Needs a gate"
    } else if has("gate ") && has(" is on too steep a slope:") {
        "Too steep for a gate · Find a level stretch"
    } else if has("tower ") && has(" is on too steep a slope:") {
        "Too steep for a tower · Set it on flatter ground"
    } else if has(" is on too steep a slope for a ") {
        "Too steep for this wall · Go round the slope"
    } else if has(" would stand on a retaining wall") {
        "On the terrace wall · Move clear"
    } else if has(" would stand on a bridge or stairs") {
        "On a bridge or stairs · Move clear"
    } else if has("needs level ground") {
        "Too near a slope · This wall needs level ground"
    } else if has(" would enter the river") {
        "In the water · Move inland"
    } else if has("wall arms must be cardinal") {
        "Keep 4–82 m from the tower"
    } else if has("of panel or meet the opening flush") {
        "Gate too near a tower, gate or wall end · Leave 2 m of wall"
    } else if has("openings on one arm must be") {
        "Too close to the next gate"
    } else if has("an opening must lie on an arm") {
        "Too close to the tower or wall end"
    } else if has(" already has an opening at ") {
        "There is a gate here already"
    } else if has("is not the tower of a laid line") || has("was edited piece by piece") {
        "This wall has gaps · Remove it and draw it again"
    } else if has(" before taking it down") {
        "Reopen the gate first"
    } else if has("no road connection from ") || has("no open way from ") {
        "A delivery needs this way"
    } else if has("is broken and cannot be laid again") {
        "The wall is broken here · Remove the broken piece first"
    } else if has("is broken and cannot be built anew") {
        "The building is broken · Undo the break or vacate it first"
    } else {
        return None;
    };
    Some(words.into())
}

/// Who cannot follow an order, from the engine's text of its refusal.
pub(super) fn refusals(text: &str) -> Vec<Refused> {
    let mut refused: Vec<Refused> = Vec::new();
    for part in text.split(NEXT_REASON) {
        match (part.split_once(CANNOT), refused.last_mut()) {
            (Some((who, why)), _) => {
                let who = who.split(", ").filter_map(|id| id.parse().ok());
                refused.extend(who.map(|resident| Refused {
                    resident,
                    why: why.into(),
                }));
            }
            (None, Some(last)) => last.why += &format!("{NEXT_REASON}{part}"),
            (None, None) => {}
        }
    }
    refused
}

/// What is wrong with a script, in the panel's words.
pub(super) fn explain(reason: &str) -> String {
    let said = match reason {
        "expected --!strict" => "The first line must be --!strict",
        "step budget" => "Too many steps in one tick · Does a loop never end?",
        "VM memory" => "It needs too much memory",
        "expected one number" | "expected a u32 load" => "A load must be one whole number",
        "load exceeds stock, demand or crew capacity" => {
            "It asks for more than the crew, the stock or the order has"
        }
        "cannot skip the last eligible request" => "It returned 0 with no other job left to take",
        "checker unavailable" => "The script checker is missing or cannot run",
        other => return other.replace("step budget", "too many steps in one tick"),
    };
    said.into()
}

/// Why a land of another seed was not taken, in the panel's words.
pub(super) fn unfit_seed(error: &str, draft: impl std::fmt::Display) -> String {
    if error.starts_with("spillway cannot sustain") {
        format!(
            "The river cannot flow safely downhill on seed {draft}. Valley unchanged. Try Next or lower the peak."
        )
    } else if error.starts_with("session edit ") || error.starts_with("a saved change") {
        format!("Your changes don’t fit seed {draft}. Valley unchanged. Try Next.")
    } else {
        format!(
            "Couldn’t fit the river and town on seed {draft}. Valley unchanged. Try Next or adjust the land."
        )
    }
}
