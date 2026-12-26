use super::super::playback::custody::facts;
use super::{GOLD, MUTED, Survey, Ui, controls::Control};
use crate::harm::Target;
use crate::viewer::{egui, hud::SMALL};
use crate::{
    ClosureAction, PersonId, Rule, Script,
    environment::hour,
    regions::{Action, Cache, Ordered},
    script::{self, Dispatcher, Giver, News, Task},
    traffic::group::{CANNOT, GroupOrder, NEXT_REASON},
    viewer::controls::Stage,
};
use schemars::JsonSchema;
use serde::Serialize;
use std::{sync::mpsc, time::Duration};

const EDITOR: f32 = 190.;

/// A script that was not applied, and what is wrong with it.
#[derive(JsonSchema, Serialize)]
pub(in crate::viewer) struct Refused {
    script: Script,
    reason: String,
}

#[derive(Serialize)]
pub(in crate::viewer) struct State<'a> {
    running: Rule,
    #[serde(skip_serializing_if = "Option::is_none")]
    began: Option<&'a super::game::Began>,
    as_began: bool,
    checking: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    hearing_ms: Option<u64>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    orders: Vec<Ordered<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    order_refused: Option<&'a script::Refused>,
    #[serde(skip_serializing_if = "Option::is_none")]
    failed: Option<&'a script::Failed>,
    #[serde(skip_serializing_if = "Option::is_none")]
    refused: Option<&'a Refused>,
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    unfit: &'a [script::Unfit],
    #[serde(skip_serializing_if = "Option::is_none")]
    unavailable: Option<String>,
}

type Admitted = Result<Dispatcher, String>;

pub(super) struct Scripts {
    text: String,
    placed: Option<String>,
    checking: Option<(Script, mpsc::Receiver<Admitted>)>,
    refused: Option<Refused>,
    told: Option<script::Failure>,
    told_refusal: Option<String>,
    refused_on: Option<News>,
    told_orders: Option<Giver>,
}

const FIRST: &str = "full_loads";

impl Default for Scripts {
    fn default() -> Self {
        let (_, first) = (script::LIBRARY.iter().find(|s| s.0 == FIRST)).expect("it is shipped");
        Self {
            text: (*first).into(),
            placed: Some((*first).into()),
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

pub(super) fn label(name: &str) -> String {
    match name {
        "built_in" => "Built-in rule".into(),
        "edited" => "Edited script".into(),
        _ => {
            let mut letters = name.chars();
            let first = letters.next().into_iter().flat_map(char::to_uppercase);
            first.chain(letters).collect::<String>().replace('_', " ")
        }
    }
}

fn loses(order: &Action, who: &PersonId) -> bool {
    matches!(order, Action::Employ { instead_of: Some(old), .. } if old == who)
}

fn unfit_line(unfit: &script::Unfit) -> String {
    let whose = match unfit.in_force {
        true => "The saved rule",
        false => "The rule before the saved one",
    };
    let name = label(&unfit.text.name);
    match &unfit.reason {
        Some(why) => format!(
            "{whose}, {name}, does not run here: {}",
            super::refusal::explain(why)
        ),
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
                self.live.bump_state();
                self.live.error = None;
                let left = self.left_off();
                self.note(format!(
                    "Crews now follow: {}{left}",
                    self.rule_name(&rule.name, rule.identity.as_deref())
                ));
            }
            Err(reason) => {
                self.live.error = Some(format!(
                    "Script not applied: {}",
                    super::refusal::explain(&reason)
                ));
                self.scripts.refused = Some(Refused { script, reason });
            }
        }
    }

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
                self.with_names(&super::refusal::explain(&failed.reason)),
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

    fn note_on(&mut self, on: Option<&News>, note: String) {
        self.note(match on.and_then(|on| self.said(on)) {
            Some(said) => format!("{said}\n{note}"),
            None => note,
        });
    }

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
            // Told to strike whom they see, they still go where they were sent.
            let goes = matches!(
                order,
                Action::Send { .. }
                    | Action::Group {
                        order: GroupOrder::Go(_),
                        ..
                    }
            );
            let stands = |later: &Action| {
                let target = match later {
                    Action::Strike { target, .. } => target.as_ref(),
                    _ => None,
                };
                goes && matches!(target, Some(Target::Kinds(_)))
            };
            who.retain(|who| !news.iter().any(|n| n.0.contains(who) && !stands(n.1)));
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
            let mut named = Vec::new();
            for (who, told) in lines {
                note += " · ";
                if !who.is_empty() && who != named {
                    note += &format!("{} ", who.join(", "));
                }
                note += &told;
                named = who;
            }
            (by.on.clone(), note)
        });
        self.scripts.told_orders = scripted().next().map(|(_, by)| by.clone());
        if let Some((on, note)) = note {
            self.note_on(Some(&on), note);
        }
    }

    fn refusal(&self, refused: &script::Refused) -> String {
        let one = |no: &script::Untaken| {
            let why = match no.reason.contains(CANNOT) {
                true => self.with_names(&no.reason),
                false => self.blocker(&no.reason),
            };
            let order = no
                .order
                .as_ref()
                .map(|order| self.command(&crate::regions::Action::from(order.clone())));
            format!("{} · refused: {why}", order.as_deref().unwrap_or("Order"))
        };
        let all: Vec<_> = refused.tried.iter().map(one).collect();
        all.join(NEXT_REASON)
    }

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

    pub(super) fn told_by(&self, id: &PersonId) -> Option<String> {
        let last = self.live.cache.orders().rev();
        let last = { last }.find(|o| o.order.told().contains(&id))?;
        Some(self.teller(last.by))
    }

    pub(super) fn work_told_by(&self, order: &str) -> Option<String> {
        let mut works = self.live.cache.delivery()?.builds().iter();
        let nth = works.position(|b| b.id == order)?;
        let orders = self.live.cache.orders();
        let mut orders = orders.filter(|o| matches!(o.order, Action::OrderWork { .. }));
        Some(self.teller(orders.nth(nth)?.by))
    }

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

    fn left_off(&self) -> String {
        let names: Vec<_> = (self.left_behind().iter())
            .map(|(_, id)| self.person_name(id))
            .collect();
        match names.is_empty() {
            true => String::new(),
            false => format!(" · Still off the job: {}", names.join(", ")),
        }
    }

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
        if let Action::Mark {
            mark,
            set,
            people,
            sites,
        } = order
        {
            let people = people.iter().map(|who| self.person_name(who));
            let on: Vec<_> = people
                .chain(sites.iter().map(|id| self.site_name(id)))
                .collect();
            let put = if *set { "put on" } else { "taken off" };
            return format!("{mark} {put} {}", on.join(", "));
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
        ui.horizontal_wrapped(|ui| {
            for &(name, text) in script::LIBRARY {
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
            ui.colored_label(
                GOLD,
                format!("Not applied · {}", super::refusal::explain(&refused.reason)),
            );
            ui.colored_label(MUTED, "Crews keep the running rule");
        }
        if let Some(script::Failed { failure, .. }) = self.live.cache.rule_failed() {
            let (name, why) = (
                label(&failure.name),
                super::refusal::explain(&failure.reason),
            );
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
