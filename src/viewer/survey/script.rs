//! The rule of the live valley: pick or edit a script, and apply it.
//! The check runs off the frame thread while play goes on; a frame then
//! switches rules between two ticks, or says why not. Text in the editor
//! is only text until then.
use super::super::playback::custody::facts;
use super::{GOLD, MUTED, Survey, Ui, controls::Control};
use crate::viewer::{egui, hud::SMALL};
use crate::{
    ClosureAction, PersonId, Rule, Script,
    environment::hour,
    regions::{Action, Cache},
    script::{self, Giver, News, Task},
    traffic::{
        Dispatcher,
        custody::Ordered,
        group::{CANNOT, GroupOrder, NEXT_REASON},
    },
    viewer::controls::Stage,
};
use schemars::JsonSchema;
use serde::Serialize;
use std::{sync::mpsc, time::Duration};

/// How tall the text may stand in the panel before it scrolls.
const EDITOR: f32 = 190.;

/// A script that was not applied, and what is wrong with it.
#[derive(JsonSchema, Serialize)]
pub(in crate::viewer) struct Refused {
    script: Script,
    reason: String,
}

/// The rule, for the offscreen driver.
#[derive(Serialize)]
pub(in crate::viewer) struct State<'a> {
    running: Rule,
    /// The revision or save this valley began from, with its rule then.
    #[serde(skip_serializing_if = "Option::is_none")]
    began: Option<&'a super::game::Began>,
    /// Whether the running rule is that one.
    as_began: bool,
    /// Whether a script is being checked.
    checking: bool,
    /// How long the running script has been at the news of this tick. The
    /// clock stands for it, and what the player orders comes after.
    #[serde(skip_serializing_if = "Option::is_none")]
    hearing_ms: Option<u64>,
    /// The latest orders that scripts gave in this delivery, oldest first.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    orders: Vec<Ordered<'a>>,
    /// The last orders of the running script that the engine refused, and
    /// why. It took none of them, and the script goes on.
    #[serde(skip_serializing_if = "Option::is_none")]
    order_refused: Option<&'a script::Refused>,
    /// The last script that failed, at what and why, until another rule is
    /// applied or a delivery starts. The rule before it runs again.
    #[serde(skip_serializing_if = "Option::is_none")]
    failed: Option<&'a script::Failed>,
    /// The last script asked for, when it was not applied.
    #[serde(skip_serializing_if = "Option::is_none")]
    refused: Option<&'a Refused>,
    /// The scripts of the loaded save that this engine refused, until another
    /// rule is applied.
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    unfit: &'a [script::Unfit],
    /// Why no script can be applied here at all.
    #[serde(skip_serializing_if = "Option::is_none")]
    unavailable: Option<String>,
}

type Admitted = Result<Dispatcher, String>;

pub(super) struct Scripts {
    /// The editor's text.
    text: String,
    /// What the game put there, the script that a new game or a save began
    /// with. The player has not touched it while it is the same.
    placed: Option<String>,
    checking: Option<(Script, mpsc::Receiver<Admitted>)>,
    refused: Option<Refused>,
    /// The failure the player was last told of.
    told: Option<script::Failure>,
    /// Which orders were refused and why, as the player was last told.
    told_refusal: Option<String>,
    /// The last news on which any were.
    refused_on: Option<News>,
    /// The last news on which a script gave orders, once they were told.
    told_orders: Option<Giver>,
}

impl Default for Scripts {
    fn default() -> Self {
        Self {
            text: script::LIBRARY[0].1.into(),
            placed: Some(script::LIBRARY[0].1.into()),
            checking: None,
            refused: None,
            told: None,
            told_refusal: None,
            refused_on: None,
            told_orders: None,
        }
    }
}

impl Scripts {
    /// The editor for a new game: it shows the script that runs, unless the
    /// player has written in it.
    pub fn carry(&mut self, runs: Option<String>) -> Self {
        let text = std::mem::take(&mut self.text);
        let shipped = script::LIBRARY.iter().any(|s| s.1 == text);
        let mut next = Self::default();
        if !shipped && self.placed.as_ref() != Some(&text) {
            next.text = text;
        } else if let Some(runs) = runs {
            next.text.clone_from(&runs);
            next.placed = Some(runs);
        } else if shipped {
            next.text = text;
        }
        next
    }

    /// The editor beside a loaded save, which has the script `saved`: what the
    /// player wrote, picked or had in force before stays in it. What came with
    /// the save is no news.
    fn beside(self, cache: &Cache, saved: Option<String>, before: Option<&str>) -> Self {
        let own = self.placed.as_deref() != Some(&*self.text) || before == Some(&*self.text);
        let (text, placed) = match saved {
            _ if own => (self.text, None),
            Some(saved) => (saved.clone(), Some(saved)),
            None => (self.text, self.placed),
        };
        Self {
            text,
            placed,
            checking: None,
            refused: None,
            told: cache.rule_failed().map(|f| f.failure.clone()),
            told_refusal: None,
            refused_on: cache.order_refused().map(|r| r.by.on.clone()),
            told_orders: cache.orders().rev().find_map(|o| o.by.cloned()),
        }
    }
}

/// A script's name as the panel shows it.
pub(super) fn label(name: &str) -> &str {
    match name {
        "built_in" => "Built-in rule",
        "full_loads" => "Full loads",
        "one_carrier" => "One carrier",
        "keep_stocked" => "Keep stocked",
        "feed_the_short" => "Feed the short",
        "lookout" => "Lookout",
        "stand_to" => "Stand to",
        "gatekeeper" => "Gatekeeper",
        "stand_in" => "Stand in",
        "muster" => "Muster",
        "breach" => "Breach",
        "siege_day" => "Siege day",
        "edited" => "Edited script",
        other => other,
    }
}

/// Whether somebody loses their job by this order. What was ordered says so.
fn loses(order: &Action, who: &PersonId) -> bool {
    matches!(order, Action::Employ { instead_of: Some(old), .. } if old == who)
}

/// What is wrong with a script, in the panel's words.
fn explain(reason: &str) -> String {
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

fn unfit_line(unfit: &script::Unfit) -> String {
    let whose = match unfit.in_force {
        true => "The saved rule",
        false => "The rule before the saved one",
    };
    let name = label(&unfit.text.name);
    match &unfit.reason {
        Some(why) => format!("{whose}, {name}, does not run here: {}", explain(why)),
        None => format!("{whose}, {name}, runs here again · Apply script puts it in force"),
    }
}

impl Survey {
    pub fn script_state(&self) -> State<'_> {
        State {
            running: self.live.cache.rule(),
            began: self.began.as_ref(),
            as_began: self.on_first_rule(),
            checking: self.scripts.checking.is_some(),
            hearing_ms: (self.live.cache.hearing_for()).map(|t| t.as_millis() as u64),
            orders: {
                let given = self.live.cache.orders().rev().filter(|o| o.by.is_some());
                let mut latest: Vec<_> = given.take(8).collect();
                latest.reverse();
                latest
            },
            order_refused: self.live.cache.order_refused(),
            failed: self.live.cache.rule_failed(),
            refused: self.scripts.refused.as_ref(),
            unfit: self.live.cache.rules_unfit(),
            unavailable: script::unavailable(),
        }
    }

    /// A save was loaded over a game that ran `before`. What to say of its
    /// rule.
    pub(super) fn loaded_rule(&mut self, before: &Rule) -> String {
        let cache = &self.live.cache;
        let rule = cache.rule();
        let unfit = cache.rules_unfit();
        let lost = unfit.iter().rev().find(|unfit| unfit.in_force);
        // What is out of force is what the player may want to put right.
        let out = (lost.map(|lost| &lost.text)).or(cache.rule_failed().map(|f| &f.text));
        let shown = out.map(|text| &text.source).or(rule.source.as_ref());
        let shown = shown.cloned();
        let scripts = std::mem::take(&mut self.scripts);
        self.scripts = scripts.beside(cache, shown, before.source.as_deref());
        let mut said: String = (unfit.iter())
            .map(|unfit| format!(" · {}", unfit_line(unfit)))
            .collect();
        if lost.is_some() || rule.identity != before.identity {
            said += &format!(" · Crews follow: {}", label(&rule.name));
        }
        said
    }

    pub(super) fn checking_script(&self) -> bool {
        self.scripts.checking.is_some()
    }

    pub(super) fn apply_script(&mut self, script: Script) -> Result<(), String> {
        if let Some(why) = self.live.locked {
            return Err(why.into());
        }
        if self.checking_script() {
            return Err("a script is being checked".into());
        }
        if self.live.committing() {
            return Err("checking routes".into());
        }
        let (tx, admitted) = mpsc::channel();
        let asked = script.clone();
        let jobs = self.live.cache.tryout();
        std::thread::Builder::new()
            .name("script".into())
            .spawn(move || {
                let _ = tx.send(script.admit(jobs));
            })
            .map_err(|e| format!("Cannot check the script: {e}"))?;
        self.scripts.refused = None;
        self.scripts.checking = Some((asked, admitted));
        Ok(())
    }

    /// Switch to a checked rule, or keep the one in force and the reason.
    /// Frames never wait; only the driver does.
    pub fn poll_script(&mut self, wait: Duration) {
        // A delivery being started, or land being tried, has the rule it
        // was asked with. The new one comes after, as it does while the rule
        // in force is still at the news of a tick.
        if self.live.committing() || self.live.hearing() || self.busy() {
            return;
        }
        let Some((_, admitted)) = &self.scripts.checking else {
            return;
        };
        let admitted = match admitted.recv_timeout(wait) {
            Ok(admitted) => admitted,
            Err(mpsc::RecvTimeoutError::Timeout) => return,
            Err(mpsc::RecvTimeoutError::Disconnected) => Err("the check stopped".into()),
        };
        let (script, _) = self.scripts.checking.take().expect("a script in check");
        match admitted {
            Ok(rule) => {
                let rule = self.live.cache.apply_rule(rule);
                self.live.error = None;
                let left = self.left_off();
                self.note(format!(
                    "Crews now follow: {}{left}",
                    self.rule_name(&rule.name, rule.identity.as_deref())
                ));
            }
            Err(reason) => {
                self.live.error = Some(format!("Script not applied: {}", explain(&reason)));
                self.scripts.refused = Some(Refused { script, reason });
            }
        }
    }

    /// Tell the player once when a script failed and another rule went on,
    /// or when the engine refuses its orders, once while it tries the same in
    /// vain.
    pub(super) fn tell_trouble(&mut self) {
        self.tell_orders();
        let refused = self.live.cache.order_refused();
        let on = refused.map(|r| r.by.on.clone());
        if on != self.scripts.refused_on {
            let tried = refused.map(|r| self.refusal(r));
            // Again for each report, which the player reads too. Not each time
            // that a script tries once more by itself.
            let again = matches!(on, Some(News::Sighting(_)));
            let news = again || tried != self.scripts.told_refusal;
            self.scripts.refused_on.clone_from(&on);
            self.scripts.told_refusal.clone_from(&tried);
            if let Some(tried) = tried.filter(|_| news) {
                let note = format!("{} · {tried}", self.running_rule());
                self.note_on(on.as_ref(), note);
            }
        }
        let failed = self.live.cache.rule_failed().map(|f| &f.failure);
        if failed == self.scripts.told.as_ref() {
            return;
        }
        self.scripts.told = failed.cloned();
        if let Some(failed) = &self.scripts.told {
            let note = format!(
                "{} failed · {} · Crews now follow: {}{}",
                label(&failed.name),
                self.with_names(&explain(&failed.reason)),
                self.running_rule(),
                self.left_off(),
            );
            let on = match &failed.at {
                Task::News(on) => Some(on.clone()),
                Task::Load(_) => None,
            };
            self.note_on(on.as_ref(), note);
        }
    }

    /// Say what a script did, below the news that it did it on.
    fn note_on(&mut self, on: Option<&News>, note: String) {
        self.note(match on.and_then(|on| self.said(on)) {
            Some(said) => format!("{said}\n{note}"),
            None => note,
        });
    }

    /// Tell the player whom the running script gave an order since they were
    /// last told, and which was the last that each of them had, and what work,
    /// gates and roads it gave one for. Orders that came with a save are no
    /// news.
    fn tell_orders(&mut self) {
        let cache = &self.live.cache;
        let running = cache.rule().identity;
        let told = self.scripts.told_orders.as_ref();
        let mut news: Vec<(Vec<&PersonId>, &Action, &Giver)> = Vec::new();
        let scripted = || (cache.orders().rev()).filter_map(|o| Some((o.order, o.by?)));
        for (order, by) in scripted().take_while(|(_, by)| Some(*by) != told) {
            if running.as_ref() != Some(&by.identity) {
                continue;
            }
            let mut who: Vec<_> = order.told();
            who.retain(|who| !news.iter().any(|n| n.0.contains(who)));
            let about = match order {
                Action::GateClosure { id, .. } | Action::RoadClosure { id, .. } => {
                    let later = |n: &(_, &Action, _)| n.1.closes() == Some(id);
                    !news.iter().any(later)
                }
                Action::OrderWork { .. } | Action::CancelWork { .. } => true,
                _ => !who.is_empty(),
            };
            if about {
                news.push((who, order, by));
            }
        }
        news.reverse();
        let note = news.first().map(|(.., by)| {
            // The news itself stands above.
            let alone = self.said(&by.on).is_none() && news.iter().all(|n| n.2 == *by);
            let mut note = match alone {
                true => self.giver(by),
                false => self.rule_name(&by.script, Some(&by.identity)),
            };
            // Those who were told the same stand together.
            let mut lines: Vec<(Vec<String>, String)> = Vec::new();
            for (who, order, _) in &news {
                let told = self.what(order);
                let who = who.iter().filter(|who| !loses(order, who));
                let who = who.map(|who| self.person_name(who));
                match lines.last_mut().filter(|line| line.1 == told) {
                    Some(line) => line.0.extend(who),
                    None => lines.push((who.collect(), told)),
                }
            }
            for (who, told) in lines {
                note += " · ";
                if !who.is_empty() {
                    note += &format!("{} ", who.join(", "));
                }
                note += &told;
            }
            (by.on.clone(), note)
        });
        self.scripts.told_orders = scripted().next().map(|(_, by)| by.clone());
        if let Some((on, note)) = note {
            self.note_on(Some(&on), note);
        }
    }

    /// What a script ordered in vain, and why, in the words of the player's own.
    fn refusal(&self, refused: &script::Refused) -> String {
        // Several can be refused on one piece of news. A group's names whom.
        let one = |no: &script::Untaken| {
            let why = match no.reason.contains(CANNOT) {
                true => self.with_names(&no.reason),
                false => self.blocker(&no.reason),
            };
            let order = no.order.as_ref().map(|order| self.command(order));
            format!("{} · refused: {why}", order.as_deref().unwrap_or("Order"))
        };
        let all: Vec<_> = refused.tried.iter().map(one).collect();
        all.join(NEXT_REASON)
    }

    /// A script, and the news on which it gave an order.
    fn giver(&self, by: &Giver) -> String {
        let on = match &by.on {
            News::Tick(on) => format!("at {}", hour(on.minute)),
            News::Arrival(on) => format!("as {} came to {}", on.good, self.site_name(&on.site)),
            News::UnmetNeed(on) => {
                let site = || {
                    on.site
                        .as_deref()
                        .map_or(String::new(), |id| self.site_name(id))
                };
                let who = (on.person.as_ref()).map_or_else(site, |id| self.person_name(id));
                format!("as {who} lacked {}", on.good)
            }
            News::Sighting(on) => {
                format!(
                    "as {} told of {}",
                    self.person_name(&on.by),
                    self.seen(&on.people)
                )
            }
            News::Strike(on) => format!(
                "as {} struck {}",
                self.person_name(&on.blow.by),
                self.target_name(&on.blow.target)
            ),
        };
        format!("{} {on}", self.rule_name(&by.script, Some(&by.identity)))
    }

    /// Who last took someone off the job, sent them or put them back.
    pub(super) fn told_by(&self, id: &PersonId) -> Option<String> {
        let last = self.live.cache.orders().rev();
        let last = { last }.find(|o| o.order.told().contains(&id))?;
        Some(self.teller(last.by))
    }

    /// Who ordered this work, by its place among all that was ordered.
    pub(super) fn work_told_by(&self, order: &str) -> Option<String> {
        let mut works = self.live.cache.delivery()?.builds().iter();
        let nth = works.position(|b| b.id == order)?;
        let orders = self.live.cache.orders();
        let mut orders = orders.filter(|o| matches!(o.order, Action::OrderWork { .. }));
        Some(self.teller(orders.nth(nth)?.by))
    }

    /// Who last closed or opened this gate or road.
    pub(super) fn closed_by(&self, id: &str) -> Option<String> {
        Some(self.teller(self.live.cache.turned_by(id)?))
    }

    fn teller(&self, by: Option<&Giver>) -> String {
        match by {
            None => "You".into(),
            Some(by) if self.runs(by) => self.giver(by),
            Some(by) => format!("{} · No longer runs", self.giver(by)),
        }
    }

    fn runs(&self, by: &Giver) -> bool {
        self.live.cache.rule().identity.as_ref() == Some(&by.identity)
    }

    /// Everyone still off the job by the order of a script that no longer
    /// runs, with what it is called. The game says who goes back, and the
    /// player can.
    pub(super) fn left_behind(&self) -> Vec<(String, PersonId)> {
        let Some(t) = self.live.cache.delivery() else {
            return Vec::new();
        };
        let off = (t.agents.iter().enumerate()).filter(|&(seat, _)| t.off_work(seat));
        off.filter(|(_, a)| a.fallen.is_none())
            .filter_map(|(_, a)| {
                let id = a.person.as_ref()?;
                let mut orders = self.live.cache.orders().rev();
                let by = orders.find(|o| o.order.told().contains(&id))?.by?;
                (!self.runs(by))
                    .then(|| (self.rule_name(&by.script, Some(&by.identity)), id.clone()))
            })
            .collect()
    }

    /// The same for the end of a notice.
    fn left_off(&self) -> String {
        let names: Vec<_> = (self.left_behind().iter())
            .map(|(_, id)| self.person_name(id))
            .collect();
        match names.is_empty() {
            true => String::new(),
            false => format!(" · Still off the job: {}", names.join(", ")),
        }
    }

    /// What an order for people, work, gates or roads tells them to do.
    fn what(&self, order: &Action) -> String {
        match order {
            Action::Send { to, .. }
            | Action::Group {
                order: GroupOrder::Go(to),
                ..
            } => format!("sent to {}", self.place_name(to)),
            Action::Group {
                order: GroupOrder::Hold,
                ..
            } => "told to hold".into(),
            Action::Group {
                order: GroupOrder::StandDown,
                ..
            } => "told to stand down".into(),
            Action::Strike {
                target: Some(target),
                ..
            } => format!("told to strike {}", self.target_name(target)),
            Action::Strike { target: None, .. } => "told to strike no more".into(),
            Action::TakeLoad { load, .. } => {
                format!("told to take up the load of {}", self.person_name(load))
            }
            Action::Duty { on: false, .. } => "taken off the job".into(),
            Action::Employ {
                site,
                makes,
                instead_of,
                ..
            } => {
                let work = self.job_words(site, makes.as_deref());
                let old = instead_of.as_ref().map(|old| self.person_name(old));
                let old = old.map_or(String::new(), |old| format!(" instead of {old}"));
                format!("given work: {work}{old}")
            }
            Action::OrderWork { work, .. } => format!("{} ordered", self.job_name(work)),
            Action::CancelWork { order } => {
                let work = self.work_name(order);
                let lost = self.lost_with(order);
                format!("{} called off{lost}", work.as_deref().unwrap_or(order))
            }
            Action::GateClosure { id, action } | Action::RoadClosure { id, action } => {
                let now = match action {
                    ClosureAction::Close => "closed",
                    ClosureAction::Open => "opened",
                };
                format!("{} {now}", self.road_name(id))
            }
            _ => "back to work".into(),
        }
    }

    /// An order as the player would say it.
    fn command(&self, order: &Action) -> String {
        if let Action::Reorder { request, units } = order
            && let Some(board) = self.live.cache.delivery().and_then(|t| t.supply.as_ref())
            && let Some(r) = board.requests.get(*request)
        {
            let site = self.site_name(&r.demand.to);
            return format!("{units} more {} to {site}", r.demand.good);
        }
        if let Action::OrderGood { site, good, units } = order {
            return format!("{units} more {good} to {}", self.site_name(site));
        }
        if let Action::SetNeed { .. } | Action::Reorder { .. } = order {
            return facts(order, &self.names());
        }
        let who: Vec<_> = (order.told().iter())
            .filter(|who| !loses(order, who))
            .map(|who| self.person_name(who))
            .collect();
        [who.join(", "), self.what(order)]
            .join(" ")
            .trim_start()
            .into()
    }

    pub(super) fn script_panel(&mut self, ui: &mut Ui) {
        ui.heading("Crew script");
        ui.colored_label(
            MUTED,
            "What crews take, and what is ordered when a load comes in, a need is not met, a blow lands, someone tells whom they saw or time has passed",
        );
        let running = self.live.cache.rule();
        ui.label(match running.tick {
            Some(tick) => format!("Running: {} · since tick {tick}", self.running_rule()),
            None => format!("Running: {}", self.running_rule()),
        });
        if let Some(origin) = self.rule_origin() {
            ui.colored_label(MUTED, origin);
        }
        let unfit = self.live.cache.rules_unfit().to_vec();
        for unfit in &unfit {
            ui.colored_label(GOLD, unfit_line(unfit));
        }
        let missing = script::unavailable();
        if running.source.as_ref() != Some(&self.scripts.text) {
            let hint = match missing {
                None => "The script below is not in force · Apply script puts it in force",
                Some(_) => "The script below is not in force",
            };
            ui.colored_label(MUTED, hint);
        }
        ui.separator();
        ui.horizontal(|ui| {
            for (name, text) in script::LIBRARY {
                let shown = self.scripts.text == text;
                if ui.selectable_label(shown, label(name)).clicked() {
                    self.scripts.text = text.into();
                }
            }
            // One that did not come with the game, or came with it when the
            // game was saved, can be read as well.
            let mut called = self.running_rule();
            if script::LIBRARY.iter().any(|s| s.0 == running.name) {
                called += " · as saved";
            }
            let failed = self.live.cache.rule_failed().map(|f| f.text.clone());
            let left = (unfit.iter())
                .map(|u| (&u.text, if u.in_force { "saved" } else { "before" }))
                .chain(failed.iter().map(|text| (text, "failed")))
                .map(|(t, why)| (&t.source, format!("{} · {why}", label(&t.name))));
            let runs = (running.source.as_ref()).map(|text| (text, called));
            for (text, name) in runs.into_iter().chain(left) {
                if script::LIBRARY.iter().any(|s| s.1 == text) {
                    continue;
                }
                let shown = self.scripts.text == *text;
                if ui.selectable_label(shown, name).clicked() {
                    self.scripts.text.clone_from(text);
                }
            }
        });
        let title = ui.colored_label(MUTED, "Script text");
        egui::ScrollArea::vertical()
            .id_salt("script text")
            .max_height(EDITOR)
            .show(ui, |ui| {
                let editor = egui::TextEdit::multiline(&mut self.scripts.text)
                    .code_editor()
                    .font(egui::FontId::monospace(SMALL))
                    .desired_rows(7)
                    .desired_width(f32::INFINITY);
                ui.add(editor).labelled_by(title.id);
            });
        if let Some(api) = script::api() {
            ui.collapsing("What a script can use", |ui| {
                ui.colored_label(
                    MUTED,
                    "No library: no math, string, table, os, print or error",
                );
                egui::ScrollArea::vertical()
                    .id_salt("script api")
                    .max_height(EDITOR)
                    .show(ui, |ui| {
                        let text = egui::RichText::new(api).monospace().size(SMALL);
                        ui.add(egui::Label::new(text).wrap());
                    });
            });
        }
        let checking = self.checking_script();
        let mut apply = None;
        ui.horizontal(|ui| {
            let ready = !checking && !self.busy() && !self.live.committing();
            let button = egui::Button::new("Apply script");
            if ui.add_enabled(ready && missing.is_none(), button).clicked() {
                apply = Some(Script::Source(self.scripts.text.clone()));
            }
            let button = egui::Button::new("Use built-in rule");
            let scripted = running.source.is_some();
            if ui.add_enabled(ready && scripted, button).clicked() {
                apply = Some(Script::BuiltIn);
            }
        });
        if checking {
            ui.colored_label(MUTED, "Checking…");
        } else if let Some(missing) = missing {
            ui.colored_label(GOLD, missing);
        } else if let Some(refused) = &self.scripts.refused {
            ui.colored_label(GOLD, format!("Not applied · {}", explain(&refused.reason)));
            ui.colored_label(MUTED, "Crews keep the running rule");
        }
        if let Some(script::Failed { failure, .. }) = self.live.cache.rule_failed() {
            let (name, why) = (label(&failure.name), explain(&failure.reason));
            ui.colored_label(
                GOLD,
                format!("{name} failed at tick {} · {why}", failure.tick),
            );
            ui.colored_label(MUTED, "Crews went on with the rule before it");
        }
        if let Some(order) = self.live.cache.orders().rev().find(|o| o.by.is_some()) {
            let command = self.command(order.order);
            ui.label(format!("Last order: {command} · tick {}", order.tick));
        }
        if let Some(refused) = self.live.cache.order_refused() {
            let tick = refused.by.on.tick();
            ui.colored_label(GOLD, format!("Tick {tick} · {}", self.refusal(refused)));
        }
        if let Some(script) = apply {
            self.control(Control::ApplyScript { script });
        }
    }
}
