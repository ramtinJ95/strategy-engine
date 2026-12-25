//! What a save holds of a live struct, said once, beside the struct. Each
//! field is one of three, and one that nobody listed does not compile:
//!
//! - `kept` is written and read by its name. `field = value` is what a save
//!   from before the field gets.
//! - `made` is made again from what is kept, by the expression named with it.
//! - `passing` is an answer still awaited. A save waits until there is none.
//!
//! What another thread has is `held`: it is fetched for a save and given back
//! by a load, see `Held`.
//!
//! A field that is dropped is named as `gone` for as long as older saves may
//! still have it. None of this raises a save's `format`.
use serde::{Deserialize, de};
use serde_json::{Map, Value};

pub(crate) trait Saved: Sized {
    fn write(&self) -> Result<Value, String>;
    fn read(from: Value) -> Result<Self, String>;
}

/// Whoever knows the way to state that another thread has.
pub(crate) trait Held {
    type State: Saved;
    fn fetch(&self) -> Result<Self::State, String>;
    fn give_back(&mut self, state: Self::State) -> Result<(), String>;
    /// To read by the type it has.
    fn read(&self, from: Value) -> Result<Self::State, String> {
        Self::State::read(from)
    }
}

/// Something a save waits for.
pub(crate) trait Passing {
    fn over(&self) -> bool;
}

impl<T> Passing for Option<T> {
    fn over(&self) -> bool {
        self.is_none()
    }
}

impl<T> Passing for Vec<T> {
    fn over(&self) -> bool {
        self.is_empty()
    }
}

impl Passing for bool {
    fn over(&self) -> bool {
        !self
    }
}

/// The fields of one struct, by name.
#[derive(Default)]
pub(crate) struct Fields(Map<String, Value>);

/// Say where it went wrong: `prepared.trial.lanes.2.leg: ...`.
fn within(name: impl std::fmt::Display, why: String) -> String {
    let nested = why
        .split_once(": ")
        .is_some_and(|(at, _)| !at.contains(' '));
    format!("{name}{}{why}", if nested { "." } else { ": " })
}

impl Fields {
    pub fn of(from: Value) -> Result<Self, String> {
        match from {
            Value::Object(fields) => Ok(Self(fields)),
            _ => Err("is not what it was".into()),
        }
    }

    pub fn put(&mut self, name: &str, value: &impl Saved) -> Result<(), String> {
        let value = value.write().map_err(|e| within(name, e))?;
        self.0.insert(name.into(), value);
        Ok(())
    }

    /// The field, or what a save from before it gets.
    pub fn take<T: Saved>(&mut self, name: &str, older: Option<T>) -> Result<T, String> {
        match self.0.remove(name) {
            Some(value) => T::read(value).map_err(|e| within(name, e)),
            None => older.ok_or_else(|| within(name, "is missing".into())),
        }
    }

    /// The same, of the type that field has.
    pub fn field<S, T: Saved>(
        &mut self,
        _: fn(&S) -> &T,
        name: &str,
        older: Option<T>,
    ) -> Result<T, String> {
        self.take(name, older)
    }

    /// The same for a field that is there already.
    pub fn like<T: Saved>(&mut self, _: &T, name: &str, older: Option<T>) -> Result<T, String> {
        self.take(name, older)
    }

    /// What another thread is to have again, if the save has it.
    pub fn held<T: Held>(&mut self, held: &T, name: &str) -> Result<Option<T::State>, String> {
        let from = self.0.remove(name);
        from.map(|from| held.read(from).map_err(|e| within(name, e)))
            .transpose()
    }

    /// Whatever is left has no place here.
    pub fn end(self, gone: &[&str]) -> Result<(), String> {
        match self.0.keys().find(|name| !gone.contains(&name.as_str())) {
            Some(name) => Err(within(name, "is not known here".into())),
            None => Ok(()),
        }
    }

    pub fn done(self) -> Value {
        Value::Object(self.0)
    }
}

pub(crate) fn passed(name: &str, value: &impl Passing) -> Result<(), String> {
    (value.over().then_some(())).ok_or_else(|| within(name, "is still awaited".into()))
}

macro_rules! state {
    (@older) => { None };
    (@older $older:expr) => { Some($older) };

    // The session: read over one that has its land already. A save from
    // before something was `held` leaves it as it is there.
    (over $ty:ty {
        kept: $($kept:ident $(= $older:expr)?),+;
        held: $($name:ident by $held:ident),+;
        made: $($(#[$cfg:meta])* $made:ident),+;
        passing: $($passing:ident),+;
        $(gone: $($gone:ident),+;)?
    }) => {
        impl $ty {
            /// Everything a save holds of this.
            fn write_state(&self) -> std::result::Result<serde_json::Value, String> {
                let Self { $($kept,)+ $($held,)+ $($(#[$cfg])* $made: _,)+ $($passing,)+ } = self;
                $($crate::state::passed(stringify!($passing), $passing)?;)+
                let mut out = $crate::state::Fields::default();
                $(out.put(stringify!($kept), $kept)?;)+
                $(out.put(stringify!($name), &$crate::state::Held::fetch($held)?)?;)+
                Ok(out.done())
            }

            /// What was written, read and written once more.
            fn write_again(&self, from: serde_json::Value) -> std::result::Result<serde_json::Value, String> {
                let mut from = $crate::state::Fields::of(from)?;
                let mut out = $crate::state::Fields::default();
                $(
                    let older = $crate::state::state!(@older $($older)?);
                    out.put(stringify!($kept), &from.like(&self.$kept, stringify!($kept), older)?)?;
                )+
                $(out.put(stringify!($name), &from.held(&self.$held, stringify!($name))?)?;)+
                from.end(&[$($(stringify!($gone)),+)?])?;
                Ok(out.done())
            }

            fn read_state(&mut self, from: serde_json::Value) -> std::result::Result<(), String> {
                let mut from = $crate::state::Fields::of(from)?;
                $(
                    let older = $crate::state::state!(@older $($older)?);
                    self.$kept = from.like(&self.$kept, stringify!($kept), older)?;
                )+
                $(if let Some(state) = from.held(&self.$held, stringify!($name))? {
                    $crate::state::Held::give_back(&mut self.$held, state)?;
                })+
                from.end(&[$($(stringify!($gone)),+)?])
            }
        }
    };

    // A struct around one value is written as that value.
    (around $($ty:ident),+) => {$(
        impl $crate::state::Saved for $ty {
            fn write(&self) -> std::result::Result<serde_json::Value, String> {
                self.0.write()
            }
            fn read(from: serde_json::Value) -> std::result::Result<Self, String> {
                $crate::state::Saved::read(from).map(Self)
            }
        }
    )+};

    // Exact in serde already. Never a type with a skipped field.
    (plain $($ty:ty),+) => {$(
        impl $crate::state::Saved for $ty {
            fn write(&self) -> std::result::Result<serde_json::Value, String> {
                serde_json::to_value(self).map_err(|e| e.to_string())
            }
            fn read(from: serde_json::Value) -> std::result::Result<Self, String> {
                serde_json::from_value(from).map_err(|e| e.to_string())
            }
        }
    )+};

    ($ty:ty {
        kept: $($kept:ident $(= $older:expr)?),+;
        $(made: $($(#[$cfg:meta])* $made:ident = $make:expr),+;)?
        $(passing: $($passing:ident),+;)?
        $(gone: $($gone:ident),+;)?
        $(then: $then:path;)?
    }) => {
        impl $crate::state::Saved for $ty {
            fn write(&self) -> std::result::Result<serde_json::Value, String> {
                let Self { $($kept,)+ $($($(#[$cfg])* $made: _,)+)? $($($passing,)+)? } = self;
                $($($crate::state::passed(stringify!($passing), $passing)?;)+)?
                let mut out = $crate::state::Fields::default();
                $(out.put(stringify!($kept), $kept)?;)+
                Ok(out.done())
            }
            fn read(from: serde_json::Value) -> std::result::Result<Self, String> {
                let mut from = $crate::state::Fields::of(from)?;
                $(let $kept = from.field(
                    |all: &Self| &all.$kept,
                    stringify!($kept),
                    $crate::state::state!(@older $($older)?),
                )?;)+
                from.end(&[$($(stringify!($gone)),+)?])?;
                #[allow(unused_mut)]
                let mut all = Self {
                    $($($(#[$cfg])* $made: $make,)+)?
                    $($kept,)+
                    $($($passing: Default::default(),)+)?
                };
                $($then(&mut all)?;)?
                Ok(all)
            }
        }
    };

    ($ty:ty {
        kept: $($kept:ident $(= $older:expr)?),+;
        made: $($made:ident),+ by $by:expr;
    }) => {
        impl $crate::state::Saved for $ty {
            fn write(&self) -> std::result::Result<serde_json::Value, String> {
                let Self { $($kept,)+ $($made: _,)+ } = self;
                let mut out = $crate::state::Fields::default();
                $(out.put(stringify!($kept), $kept)?;)+
                Ok(out.done())
            }
            fn read(from: serde_json::Value) -> std::result::Result<Self, String> {
                let mut from = $crate::state::Fields::of(from)?;
                $(let $kept = from.field(
                    |all: &Self| &all.$kept,
                    stringify!($kept),
                    $crate::state::state!(@older $($older)?),
                )?;)+
                from.end(&[])?;
                $by
            }
        }
    };
}
pub(crate) use state;

state!(plain u16, u32, u64, usize, bool, f64, String);
state!(plain [String; 2], [i32; 2], [f64; 2], [glam::DVec2; 2]);
state!(plain std::collections::BTreeSet<String>, std::num::NonZeroU32);
state!(plain glam::DVec2, glam::DVec3, std::time::Duration);

// Domain types owned outside the simulation core. Each line moves beside its
// type once the module that owns it takes it.
state!(plain crate::Environment, crate::Kind, crate::regions::Action, crate::Hit);
state!(plain crate::routes::Ribbon, crate::Road, crate::Bench, crate::spatial::Bounds);

/// One value after the other, each by its place.
fn list<'a, T: Saved + 'a>(all: impl IntoIterator<Item = &'a T>) -> Result<Value, String> {
    (all.into_iter().enumerate())
        .map(|(n, one)| one.write().map_err(|e| within(n, e)))
        .collect()
}

fn read_list<T: Saved>(from: Value) -> Result<Vec<T>, String> {
    let Value::Array(all) = from else {
        return Err("is no list".into());
    };
    (all.into_iter().enumerate())
        .map(|(n, one)| T::read(one).map_err(|e| within(n, e)))
        .collect()
}

macro_rules! lists {
    ($($ty:ty: $from:expr),+ $(,)?) => {$(
        impl<T: Saved> Saved for $ty {
            fn write(&self) -> Result<Value, String> {
                list(self.iter())
            }
            fn read(from: Value) -> Result<Self, String> {
                Ok($from(read_list(from)?))
            }
        }
    )+};
}
lists!(
    Vec<T>: std::convert::identity,
    Box<[T]>: Vec::into_boxed_slice,
    std::sync::Arc<[T]>: Vec::into,
    std::collections::VecDeque<T>: Vec::into,
);

impl<T: Saved, const N: usize> Saved for arrayvec::ArrayVec<T, N> {
    fn write(&self) -> Result<Value, String> {
        list(self)
    }
    fn read(from: Value) -> Result<Self, String> {
        let all = read_list(from)?;
        if all.len() > N {
            return Err(format!("is a list of more than {N}"));
        }
        Ok(all.into_iter().collect())
    }
}

impl<T: Saved> Saved for Option<T> {
    fn write(&self) -> Result<Value, String> {
        self.as_ref().map_or(Ok(Value::Null), T::write)
    }
    fn read(from: Value) -> Result<Self, String> {
        (!from.is_null()).then(|| T::read(from)).transpose()
    }
}

macro_rules! behind {
    ($($ty:ident),+) => {$(
        impl<T: Saved> Saved for $ty<T> {
            fn write(&self) -> Result<Value, String> {
                (**self).write()
            }
            fn read(from: Value) -> Result<Self, String> {
                T::read(from).map(Self::new)
            }
        }
    )+};
}
use std::sync::Arc;
behind!(Box, Arc);

macro_rules! tuples {
    ($(($($part:ident $n:tt),+)),+) => {$(
        impl<$($part: Saved),+> Saved for ($($part,)+) {
            fn write(&self) -> Result<Value, String> {
                Ok(Value::Array(vec![$(self.$n.write().map_err(|e| within($n, e))?),+]))
            }
            fn read(from: Value) -> Result<Self, String> {
                let mut parts = read_list::<Raw>(from)?.into_iter();
                let all = ($({
                    let Raw(part) = parts.next().ok_or("is too short")?;
                    $part::read(part).map_err(|e| within($n, e))?
                },)+);
                (parts.next().is_none().then_some(all)).ok_or_else(|| "is too long".into())
            }
        }
    )+};
}

struct Raw(Value);

impl Saved for Raw {
    fn write(&self) -> Result<Value, String> {
        Ok(self.0.clone())
    }
    fn read(from: Value) -> Result<Self, String> {
        Ok(Self(from))
    }
}
tuples!((A 0, B 1), (A 0, B 1, C 2));

impl<K: Saved + Ord, V: Saved> Saved for std::collections::BTreeMap<K, V> {
    fn write(&self) -> Result<Value, String> {
        (self.iter())
            .map(|(key, value)| {
                let key = key.write()?;
                let value = value.write().map_err(|e| within(&key, e))?;
                Ok(Value::Array(vec![key, value]))
            })
            .collect()
    }
    fn read(from: Value) -> Result<Self, String> {
        Ok(read_list(from)?.into_iter().collect())
    }
}

// Don't reserve based on an untrusted count or decode an extra element.
pub(crate) fn bounded<'de, D, T, const N: usize>(d: D) -> Result<Vec<T>, D::Error>
where
    D: de::Deserializer<'de>,
    T: Deserialize<'de>,
{
    bounded_named::<_, _, N>(d, "journal entries")
}

pub(crate) fn bounded_named<'de, D, T, const N: usize>(
    d: D,
    name: &'static str,
) -> Result<Vec<T>, D::Error>
where
    D: de::Deserializer<'de>,
    T: Deserialize<'de>,
{
    struct List<T, const N: usize>(&'static str, std::marker::PhantomData<T>);
    impl<'de, T: Deserialize<'de>, const N: usize> de::Visitor<'de> for List<T, N> {
        type Value = Vec<T>;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            write!(f, "at most {N} {}", self.0)
        }
        fn visit_seq<A: de::SeqAccess<'de>>(self, mut seq: A) -> Result<Vec<T>, A::Error> {
            let mut rows = Vec::new();
            while rows.len() < N {
                let Some(row) = seq.next_element()? else {
                    return Ok(rows);
                };
                rows.push(row);
            }
            if seq.next_element::<de::IgnoredAny>()?.is_some() {
                return Err(de::Error::invalid_length(N + 1, &self));
            }
            Ok(rows)
        }
    }
    d.deserialize_seq(List::<T, N>(name, std::marker::PhantomData))
}
