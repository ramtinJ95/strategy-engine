//! Serde buffers internally tagged commands before visiting their fields.
//! Walk slot JSON without owning keys, values or lists first. The writer
//! emits only ASCII identifiers, field names, enum tags and hex digests.
use super::{MAX_EVENTS, MAX_STOPS};
use crate::{
    MAX_ID_LEN,
    traffic::{MAX_AGENTS, MAX_BINS, MAX_FLOWS},
};
use serde::de::{self, DeserializeSeed};

pub(super) fn check(bytes: &[u8]) -> Result<(), String> {
    if bytes.contains(&b'\\')
        || bytes
            .split(|&b| b == b'"')
            .skip(1)
            .step_by(2)
            .any(|s| s.len() > MAX_ID_LEN)
    {
        return Err("invalid slot journal string".into());
    }
    let mut json = serde_json::Deserializer::from_slice(bytes);
    Limit("root", 0)
        .deserialize(&mut json)
        .map_err(|e| e.to_string())
}

#[derive(Clone, Copy)]
struct Limit<'a>(&'a str, usize);

impl<'de> DeserializeSeed<'de> for Limit<'_> {
    type Value = ();
    fn deserialize<D: de::Deserializer<'de>>(self, d: D) -> Result<(), D::Error> {
        d.deserialize_any(self)
    }
}

impl<'de> de::Visitor<'de> for Limit<'_> {
    type Value = ();

    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("a slot journal value")
    }

    fn visit_map<A: de::MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
        while let Some(key) = map.next_key::<&str>()? {
            let max = match key {
                "events" => MAX_EVENTS,
                "checks" => 1 + MAX_EVENTS + MAX_STOPS,
                "flows" | "requests" | "crews" | "production" | "reordered" => MAX_FLOWS,
                "stock" | "restocked" => MAX_BINS,
                "orders" => MAX_AGENTS,
                "inputs" => 8,
                "wind_cm_s" => 2,
                "tail" => return Err(de::Error::custom("unsupported compact journal tail")),
                _ => 0,
            };
            map.next_value_seed(Limit(key, max))?;
        }
        Ok(())
    }

    fn visit_seq<A: de::SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
        for _ in 0..self.1 {
            // Only wind components may be signed. Weather checks their
            // exact count and range during typed decode.
            let end = if self.0 == "wind_cm_s" {
                seq.next_element::<i16>()?.is_none()
            } else {
                seq.next_element_seed(Limit(self.0, 0))?.is_none()
            };
            if end {
                return Ok(());
            }
        }
        if seq.next_element::<de::IgnoredAny>()?.is_some() {
            return Err(de::Error::custom(format_args!(
                "slot journal {} exceeds {} entries",
                self.0, self.1
            )));
        }
        Ok(())
    }

    fn visit_str<E: de::Error>(self, _: &str) -> Result<(), E> {
        Ok(())
    }
    fn visit_bool<E: de::Error>(self, _: bool) -> Result<(), E> {
        Ok(())
    }
    fn visit_unit<E: de::Error>(self) -> Result<(), E> {
        Ok(())
    }
    fn visit_u64<E: de::Error>(self, _: u64) -> Result<(), E> {
        Ok(())
    }
    fn visit_f64<E: de::Error>(self, _: f64) -> Result<(), E> {
        Ok(())
    }
}
