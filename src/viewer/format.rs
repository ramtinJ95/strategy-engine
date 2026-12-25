//! Words for what people and stations do, shared by every panel, card and
//! driver reply that tells of them.
use crate::PersonId;
use crate::traffic::{
    Does, Station, Supply, Traffic,
    needs::{Cause, MissRow},
};

/// Of the processes at a site the one that says most about it: one that
/// waits for somebody, then one at work, then one short of a good.
pub(super) fn station_at<'a>(site: &str, t: &'a Traffic) -> Option<&'a Station> {
    let board = t.supply.as_ref()?;
    (board
        .production
        .iter()
        .filter(|job| job.process.site == site))
    .min_by_key(|job| {
        (
            t.waits_for(job).is_empty(),
            job.batch.is_none(),
            job.missing(&board.stock).is_none(),
        )
    })
}

/// Whom a process waits for, as `who` calls them, or who fell and leaves it
/// standing still.
pub(super) fn missing_hands(
    job: &Station,
    t: &Traffic,
    who: impl Fn(&PersonId) -> String,
) -> Option<String> {
    let names = |seats: &[usize]| {
        let name = |&i: &usize| {
            let a = &t.agents[i];
            a.person.as_ref().map_or_else(|| a.who(i), &who)
        };
        seats.iter().map(name).collect::<Vec<_>>().join(", ")
    };
    let missing = t.waits_for(job);
    if missing.iter().any(|&i| t.agents[i].person.is_none()) {
        return Some("stands still · nobody has the work".into());
    }
    let fallen = |i: &usize| t.agents[*i].fallen.is_some();
    let fallen: Vec<_> = missing.iter().copied().filter(fallen).collect();
    if !fallen.is_empty() {
        return Some(format!("stands still · {} fell", names(&fallen)));
    }
    (!missing.is_empty()).then(|| format!("waits for {}", names(&missing)))
}

/// What a station is doing, in the words every text about it uses.
pub(super) fn activity(
    job: &Station,
    board: &Supply,
    t: &Traffic,
    who: impl Fn(&PersonId) -> String,
) -> String {
    match job.does(&board.stock, &t.agents) {
        Does::WaitsForHands => missing_hands(job, t, who).expect("somebody is away"),
        Does::Works => "working".into(),
        Does::Lacks(bin) => format!("waits for {}", board.stock[bin].good),
        Does::Starts => "ready".into(),
        Does::Rests => "nothing asked".into(),
    }
}

/// One station's batch count and what it is doing, as every panel shows it.
pub(super) fn station_state(
    job: &Station,
    board: &Supply,
    t: &Traffic,
    who: impl Fn(&PersonId) -> String,
) -> String {
    let units = u64::from(job.process.output.units);
    let more = match u64::from(job.asked) * units {
        0 => String::new(),
        n => format!(" · {n} more to make"),
    };
    format!(
        "{} · {} made{more} · {}",
        job.process.output.good,
        u64::from(job.finished) * units,
        activity(job, board, t, who)
    )
}

/// What a missing good waits for now, or waited for when it was missed, with
/// each site by its name.
pub(super) fn cause(miss: &MissRow<'_>, now: bool, name: impl Fn(&str) -> String) -> String {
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

/// `wall12` as the player reads it: "Wall 12".
pub(super) fn title(id: &str) -> String {
    let name = id.trim_end_matches(|c: char| c.is_ascii_digit());
    let number = &id[name.len()..];
    let mut words: String = name.replace(['-', '_'], " ").trim().into();
    if let Some(first) = words.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    if number.is_empty() {
        words
    } else {
        format!("{words} {number}")
    }
}

/// A word at the start of a line.
pub(super) fn capital(word: &str) -> String {
    let mut rest = word.chars();
    let first = rest.next().map(|c| c.to_uppercase().to_string());
    first.unwrap_or_default() + rest.as_str()
}

pub(super) fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

/// All of these names, or the first of them and how many more.
pub(super) fn shortened(names: Vec<String>, most: usize) -> String {
    match names.len() {
        n if n > most + 1 => format!("{} and {} more", names[..most].join(", "), n - most),
        _ => names.join(", "),
    }
}
