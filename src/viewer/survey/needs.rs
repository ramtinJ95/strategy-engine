//! What the buildings use up: the marks over their roofs, the rows on their
//! card and the words for a lack. Goods and sites are the delivery's data.
use super::{GOLD, INK, MUTED, Survey, Ui, controls::Control, controls::Stage, egui};
use crate::{
    TICK_HZ,
    traffic::{
        Schedule, Uses,
        needs::{Cause, MissRow, Use},
    },
};
use egui::{Color32, Pos2, Rect, Stroke, Vec2};
use std::collections::BTreeMap;

/// Periods to choose from, in ticks.
const PERIODS: [u32; 7] = [600, 1200, 1800, 3600, 7200, 10800, 21600];
/// What a good is used up at when it is first set.
const FIRST: Schedule = Schedule {
    units: 1,
    ticks: 1800,
};
/// Units drawn over a roof before they are only counted as many.
const PIPS: u32 = 5;
const PIP: f32 = 4.;
const HELD: Color32 = Color32::from_rgb(232, 206, 158);

/// Ticks as a player reads them, at normal speed.
pub(super) fn time(ticks: u64) -> String {
    let seconds = ticks.div_ceil(u64::from(TICK_HZ));
    match (seconds / 60, seconds % 60) {
        (0, s) => format!("{s} s"),
        (m, 0) => format!("{m} min"),
        (m, s) => format!("{m} min {s} s"),
    }
}

/// What a missing good waits for now, or waited for when it was missed, with
/// each site by its name.
pub(in crate::viewer) fn cause(
    miss: &MissRow<'_>,
    now: bool,
    name: impl Fn(&str) -> String,
) -> String {
    let (good, site) = (
        miss.cause_good,
        miss.cause_site.map_or(String::new(), &name),
    );
    let (is, waits) = match now {
        true => ("is", "waits"),
        false => ("was", "waited"),
    };
    match miss.cause {
        Cause::NothingComing => format!("no {good} {is} coming to {site}"),
        Cause::NoCarrier => format!("{good} at {site} {waits} for a carrier"),
        Cause::OnTheWay => format!("{good} {is} on the way to {site}"),
        Cause::Making => format!("{site} {is} making {good}"),
        Cause::NoWay => match miss.shut_by.filter(|_| now) {
            Some(gate) => format!("no way for {good} from {site} · {} is shut", name(gate)),
            None => format!("there {is} no way for {good} from {site}"),
        },
        Cause::NoHome => format!("nobody brings {good} to whoever has no house"),
        Cause::NoWorker => format!("{site} {waits} for someone to make {good}"),
    }
}

/// How many are in a building, and what it holds of the goods it uses up if
/// it uses up any.
#[derive(Clone, Copy)]
pub(super) struct Roof {
    people: u32,
    larder: Option<Larder>,
}

#[derive(Clone, Copy)]
pub(super) struct Larder {
    units: u32,
    short: bool,
}

impl Roof {
    pub fn size(self) -> Vec2 {
        let people = self.people.min(PIPS) as f32 * 2.5 * PIP;
        let larder = self.larder.map_or(PIP + 4., |l| l.size().x);
        Vec2::new(people + larder, 2. * PIP + 8.)
    }

    /// One small figure for each who is in, and then the goods.
    pub fn paint(self, p: &egui::Painter, plate: Rect) {
        let larder = self.larder.map_or(0., |l| l.size().x);
        p.rect_filled(plate, plate.height() * 0.5, INK);
        if let Some(larder) = self.larder {
            let size = Vec2::new(larder.size().x, plate.height());
            let at = Rect::from_min_size(plate.right_top() - Vec2::new(size.x, 0.), size);
            larder.paint(p, at);
        }
        let n = self.people.min(PIPS);
        let middle = plate.center() - Vec2::new(0.5 * larder, 0.);
        for i in 0..n {
            let x = (i as f32 - 0.5 * (n - 1) as f32) * 2.5 * PIP;
            let at: Pos2 = middle + Vec2::new(x, 0.);
            let body =
                Rect::from_center_size(at + Vec2::new(0., 0.6 * PIP), Vec2::new(1.5, 1.4) * PIP);
            p.rect_filled(body, 0.5 * PIP, Color32::WHITE);
            p.circle_filled(at - Vec2::new(0., 0.8 * PIP), 0.6 * PIP, Color32::WHITE);
        }
    }
}

impl Larder {
    pub fn size(self) -> Vec2 {
        let n = self.units.clamp(1, PIPS) as f32;
        Vec2::new(n * 2.5 * PIP + PIP + 4., 2. * PIP + 8.)
    }

    /// One filled pip for each unit there, an empty one for none, and a
    /// gold edge when the site went short.
    pub fn paint(self, p: &egui::Painter, plate: Rect) {
        p.rect_filled(plate, plate.height() * 0.5, INK);
        if self.short {
            let edge = Stroke::new(2., GOLD);
            p.rect_stroke(plate, plate.height() * 0.5, edge, egui::StrokeKind::Outside);
        }
        let n = self.units.clamp(1, PIPS);
        for i in 0..n {
            let x = (i as f32 - 0.5 * (n - 1) as f32) * 2.5 * PIP;
            let at: Pos2 = plate.center() + Vec2::new(x, 0.);
            if self.units == 0 {
                let color = if self.short { GOLD } else { MUTED };
                p.circle_stroke(at, PIP, Stroke::new(1.5, color));
            } else {
                p.circle_filled(at, PIP, HELD);
            }
        }
    }
}

/// The lacks of a delivery in a driver reply.
#[derive(serde::Serialize)]
pub(in crate::viewer) struct Unmet<'a> {
    /// How many came before the latest.
    older: u64,
    latest: Vec<MissRow<'a>>,
}

impl Survey {
    fn board(&self) -> Option<&crate::traffic::Supply> {
        self.live.cache.hauling()?.supply.as_deref()
    }

    /// The good a site went short of and still lacks.
    pub(super) fn short_of(&self, id: &str) -> Option<&str> {
        let mut uses = self.board()?.uses(id);
        uses.find(|u| u.short).map(|u| u.need.good.as_str())
    }

    /// Who is in each building now, at home or at work.
    pub fn indoors(&self) -> BTreeMap<String, u32> {
        let mut inside = BTreeMap::new();
        for at in self.live.cache.whereabouts() {
            if let crate::people::At::Site(site) = at {
                *inside.entry(site).or_default() += 1;
            }
        }
        inside
    }

    /// What the roof of a building says, if anything.
    pub(super) fn roof(&self, id: &str, indoors: &BTreeMap<String, u32>) -> Option<Roof> {
        let people = indoors.get(id).copied().unwrap_or(0);
        let larder = self.larder(id);
        (people > 0 || larder.is_some()).then_some(Roof { people, larder })
    }

    /// What a site holds of all it uses up, if it uses up anything.
    fn larder(&self, id: &str) -> Option<Larder> {
        (self.board()?.uses(id)).fold(None, |sum, u| {
            let sum = sum.unwrap_or(Larder {
                units: 0,
                short: false,
            });
            Some(Larder {
                units: sum.units.saturating_add(u.units),
                short: sum.short || u.short,
            })
        })
    }

    pub fn unmet(&self) -> Option<Unmet<'_>> {
        let (older, latest) = self.board()?.miss_rows(8);
        (!latest.is_empty()).then_some(Unmet { older, latest })
    }

    /// What a short need lacks and what that waits for, both as of now.
    fn lack(&self, need: &Use) -> Option<String> {
        let t = self.live.cache.delivery()?;
        let (row, coming) = t.supply.as_deref()?.lack(t, need);
        let row = t.stopped(row);
        let ordered = match coming {
            0 => String::new(),
            n => format!("{n} on order · "),
        };
        let why = match row.order {
            None if row.cause_site == Some(&*need.site) && row.cause == Cause::NothingComing => {
                "no order brings any".into()
            }
            _ => cause(&row, true, |id| self.site_name(id)),
        };
        Some(format!("short of {} · {ordered}{why}", need.good))
    }

    /// Every need that went short and still lacks.
    pub(super) fn short(&self) -> Vec<&Use> {
        let Some(board) = self.board() else {
            return Vec::new();
        };
        let short = |n: &&Use| {
            let mut uses = board.uses(&n.site);
            uses.any(|u| u.short && u.need.good == n.good)
        };
        board.needs.iter().filter(short).collect()
    }

    /// How many use up a good that no order brings them.
    pub(super) fn unserved(&self) -> Option<String> {
        let good = &self.board()?.unserved().next()?.good;
        let of = |n: &&Use| n.good == *good;
        Some(match self.board()?.unserved().filter(of).count() {
            1 => format!("1 building uses up {good} · No order brings any"),
            n => format!("{n} buildings use up {good} · No order brings any"),
        })
    }

    /// Who is short and what the first of them waits for. Several short of
    /// one good are counted.
    pub(super) fn shortfall(&self) -> Option<String> {
        let short = self.short();
        let unhoused: Vec<_> = self.board()?.unhoused().collect();
        let need = short.first();
        let good = need.map_or_else(|| unhoused.first().map(|e| &e.good), |n| Some(&n.good))?;
        let sites = short.iter().filter(|n| n.good == *good).count();
        let people = unhoused.iter().filter(|e| e.good == *good).count();
        let site = need.map(|need| match sites {
            1 => self.site_name(&need.site).to_string(),
            n => format!("{n} buildings"),
        });
        let person = (people != 0).then(|| match people {
            1 => "1 person without a house".into(),
            n => format!("{n} people without a house"),
        });
        let who = Vec::from_iter(site.into_iter().chain(person)).join(" and ");
        let are = if sites + people == 1 { "is" } else { "are" };
        let lack = need.map_or_else(|| Some(format!("short of {good}")), |n| self.lack(n))?;
        Some(format!("{who} {are} {lack}"))
    }

    /// What a building loses with its road, its role or itself, as a line of
    /// its own, if the delivery has to do with it. Its goods stay unless it
    /// `goes`.
    pub(super) fn loses(&self, id: &str, goes: bool) -> &'static str {
        match (self.live.cache.delivery()).is_some_and(|t| t.references_site(id)) {
            true if goes => "\nIts goods and orders go with it",
            true => "\nIts orders go with it · Its goods stay",
            false => "",
        }
    }

    /// What a building does by its role, and why it does not. Returns whether
    /// it could have a part in the work under way and has none.
    pub(super) fn work_card(&self, ui: &mut Ui, id: &str) -> bool {
        let Some(role) = self.live.role(id) else {
            return false;
        };
        let role = role.entry();
        if let Some(makes) = &role.makes {
            let list = |amounts: &[crate::traffic::Amount]| {
                let each = amounts.iter().map(|a| format!("{} {}", a.units, a.good));
                each.collect::<Vec<_>>().join(" and ")
            };
            let workers = match makes.workers {
                0 => String::new(),
                1 => " · 1 worker".into(),
                n => format!(" · {n} workers"),
            };
            ui.colored_label(
                Color32::WHITE,
                format!(
                    "Makes {} from {} in {}{workers}",
                    list(std::slice::from_ref(&makes.output)),
                    list(&makes.inputs),
                    time(makes.ticks.into()),
                ),
            );
            if let Some(t) = self.live.cache.delivery()
                && let Some(board) = &t.supply
                && let Some(job) = super::super::playback::station_at(id, t)
            {
                ui.label(super::super::playback::station_state(job, board, t, |id| {
                    self.person_name(id)
                }));
            }
        }
        if !role.keeps.is_empty() {
            let keeps = role.keeps.join(" and ");
            ui.colored_label(Color32::WHITE, format!("Keeps {keeps}"));
        }
        let unsupplied = self.live.cache.unsupplied(id);
        if let Some(good) = unsupplied {
            let why = format!("No other building makes {} or has any", good.id);
            ui.colored_label(GOLD, why);
        }
        let idle = role.makes.is_none()
            && role.keeps.is_empty()
            && role.uses.is_empty()
            && !self.live.role(id).is_some_and(crate::Role::houses);
        let Some(board) = self.board() else {
            return false;
        };
        // A need the player set gives nobody work: who makes something has a
        // process. What another keeps, or uses up though nobody makes it, is
        // all the part it can have.
        let part = if role.makes.is_some() {
            (board.production.iter()).any(|job| job.process.site == id)
        } else {
            (board.requests.iter()).any(|r| !r.closed && (r.demand.from == id || r.demand.to == id))
                || !role.keeps.is_empty()
                    && (board.stock.iter()).any(|bin| bin.site == id && bin.units != 0)
                || unsupplied.is_some_and(|good| board.uses(id).any(|u| u.need.good == good.id))
        };
        let reaches = self.live.roads.reaches.get(id).is_some_and(|&n| n > 0);
        if idle || !reaches || part {
            return false;
        }
        // Work may well start again without a store: others are nearer.
        let why = match role.keeps.is_empty() {
            true => "Not part of the work under way",
            false => "No order brings or takes anything here",
        };
        ui.colored_label(GOLD, why);
        true
    }

    /// What somebody uses up and how they fared, as rows of their card.
    pub(super) fn needs_rows(&self, person: &crate::PersonId) -> Vec<(&'static str, String)> {
        let Some(t) = self.live.cache.delivery() else {
            return Vec::new();
        };
        let rows = t.needs_of(person).map(|e| {
            let every = e.schedule.map_or(String::new(), |s| time(s.ticks.into()));
            let units = e.schedule.map_or(0, |s| s.units);
            let Some(short) = e.short else {
                return ("Needs", format!("{units} {} every {every}", e.good));
            };
            let ago = time(t.tick - short);
            let why = if e.at.is_none() {
                " · Has no house"
            } else {
                ""
            };
            (
                "Went without",
                format!("{} at tick {short}, {ago} ago{why}", e.good),
            )
        });
        rows.collect()
    }

    /// What a building uses up, with the controls to change it.
    pub(super) fn needs_card(&self, ui: &mut Ui, id: &str) -> Option<Control> {
        let t = self.live.cache.hauling()?;
        let board = t.supply.as_deref()?;
        let mut chosen = None;
        let mut order = None;
        let mut set = |good: &str, schedule: Option<Schedule>| {
            chosen = Some(Control::SetNeed {
                site: id.into(),
                good: good.into(),
                schedule,
            });
        };
        for Uses {
            need,
            people,
            each,
            asks,
            units,
            short,
        } in board.uses(id)
        {
            let good = &need.good;
            let every = |s: Schedule| format!("{} {good} every {}", s.units, time(s.ticks.into()));
            let takes = match (people, each) {
                (None, each) => format!("Uses up {}", each.map_or(good.clone(), every)),
                (Some(1), Some(each)) => format!("1 person uses up {}", every(each)),
                (Some(n), Some(each)) => format!("{n} people each use up {}", every(each)),
                (Some(n), None) => format!("{n} people use up {good}, each by their own needs"),
            };
            ui.colored_label(
                Color32::WHITE,
                format!("{takes} · {units} here, asks for {asks}"),
            );
            // Where they differ, the controls start from what one takes.
            let Schedule {
                units: takes,
                ticks,
            } = each.or(need.schedule).unwrap_or(FIRST);
            let next = time(need.due - t.tick);
            let count = format!("Had it {} times, went without {}", need.met, need.missed);
            if short && let Some(lack) = self.lack(need) {
                ui.colored_label(GOLD, format!("Now {lack}"));
                let rows = board.miss_rows(usize::MAX).1;
                let last = (rows.iter().rev()).find(|m| m.site == Some(id) && m.good == *good);
                let who = |miss: &MissRow<'_>| match miss.person {
                    Some(person) => format!("{} went", self.person_name(person)),
                    None => "Went".into(),
                };
                if let Some(miss) = last {
                    let why = cause(miss, false, |id| self.site_name(id));
                    let from = miss.order.map_or("no order brought it".into(), |i| {
                        let from = &board.requests[i].demand.from;
                        format!("request {i} from {}", self.site_name(from))
                    });
                    ui.colored_label(
                        MUTED,
                        format!("{} short at tick {} · {from} · {why}", who(miss), miss.tick),
                    );
                }
            }
            ui.colored_label(MUTED, format!("{count} · next in {next}"));
            ui.horizontal(|ui| {
                if ui
                    .button(format!("Order +1 {good}"))
                    .on_hover_text("Have one more brought here, from whoever has it or makes it")
                    .clicked()
                {
                    order = Some(Control::OrderGood {
                        site: id.into(),
                        good: good.clone(),
                        units: 1,
                    });
                }
                let less = egui::Button::new(format!("Less {good}"));
                if ui.add_enabled(takes > 1, less).clicked() {
                    set(
                        good,
                        Some(Schedule {
                            units: takes - 1,
                            ticks,
                        }),
                    );
                }
                if ui.button(format!("More {good}")).clicked() {
                    set(
                        good,
                        Some(Schedule {
                            units: takes.saturating_add(1),
                            ticks,
                        }),
                    );
                }
                ui.menu_button("How often", |ui| {
                    for ticks in PERIODS {
                        if ui.button(format!("Every {}", time(ticks.into()))).clicked() {
                            set(
                                good,
                                Some(Schedule {
                                    units: takes,
                                    ticks,
                                }),
                            );
                            ui.close();
                        }
                    }
                });
                if ui
                    .button("Stop")
                    .on_hover_text(format!("No longer use up {good}"))
                    .clicked()
                {
                    set(good, None);
                }
            });
        }
        let mut goods: Vec<_> = crate::roles::goods()
            .iter()
            .map(|g| g.id.as_str())
            .collect();
        goods.retain(|good| board.uses(id).all(|u| u.need.good != *good));
        if !goods.is_empty() {
            ui.menu_button("Use up…", |ui| {
                for good in goods {
                    if ui.button(good).clicked() {
                        // What those who live there need of it by their kind.
                        let lives = t.agents.iter().filter(|a| a.home.as_deref() == Some(id));
                        let mut needs = lives.flat_map(|a| a.kind.needs());
                        let theirs = needs.find(|need| need.good == good);
                        set(good, Some(theirs.map_or(FIRST, |need| need.schedule())));
                        ui.close();
                    }
                }
            })
            .response
            .on_hover_text("Use up a good here from now on · In a house, each who lives there");
        }
        order.or(chosen)
    }
}
