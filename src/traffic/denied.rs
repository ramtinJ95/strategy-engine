//! Why somebody cannot do as they are told. If it is because of somebody
//! else, who that is stays apart from the words: not all who give orders may
//! know of everybody, and words cannot be searched for a name.

use super::Agent;
use crate::people::PersonId;

/// There is no way from this to a string but `in_full` and `told`.
#[derive(Clone, Debug)]
pub(crate) struct Denied {
    why: String,
    other: Option<Other>,
}

#[derive(Clone, Debug)]
struct Other {
    who: PersonId,
    /// The same without them.
    unnamed: String,
}

impl Denied {
    /// Because of somebody.
    pub fn by(who: PersonId, why: String, unnamed: String) -> Self {
        let other = Some(Other { who, unnamed });
        Self { why, other }
    }

    /// The same in a sentence around it.
    pub fn within(self, say: impl Fn(String) -> String) -> Self {
        Self {
            why: say(self.why),
            other: self.other.map(|other| Other {
                unnamed: say(other.unnamed),
                ..other
            }),
        }
    }

    /// For the player, and for what goes no further.
    pub fn in_full(self) -> String {
        self.why
    }

    /// As a reply to the player has it.
    pub fn reply<S: serde::Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
        to.serialize_str(&self.why)
    }

    /// For whoever knows only some of the people.
    pub fn told(self, knows: impl FnOnce(&PersonId) -> bool) -> String {
        match self.other {
            Some(other) if !knows(&other.who) => other.unnamed,
            _ => self.why,
        }
    }
}

impl From<String> for Denied {
    fn from(why: String) -> Self {
        Self { why, other: None }
    }
}

impl From<&'static str> for Denied {
    fn from(why: &'static str) -> Self {
        why.to_string().into()
    }
}

impl Agent {
    /// Because of this one, who has this seat.
    pub(super) fn because(&self, seat: usize, say: impl Fn(&str) -> String) -> Denied {
        let why = say(&self.who(seat));
        match self.person.clone() {
            Some(who) => Denied::by(who, why, say("somebody")),
            None => why.into(),
        }
    }
}
