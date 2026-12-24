//! Why somebody cannot do as they are told. If it is because of somebody
//! else, who that is stays apart from the words: not all who give orders may
//! know of everybody, and words cannot be searched for a name.

use crate::people::PersonId;

/// There is no way from this to a string but the two below.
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

    /// For the player, and for what goes no further.
    pub fn in_full(self) -> String {
        self.why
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

impl From<&str> for Denied {
    fn from(why: &str) -> Self {
        why.to_string().into()
    }
}
