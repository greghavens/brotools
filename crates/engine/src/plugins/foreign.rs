//! What a session keeps of a plug-in of somebody else. It is the same whether the
//! plug-in is on this computer or not.
use serde::{Deserialize, Deserializer, Serialize, Serializer, de};
use std::{collections::BTreeMap, fmt, sync::Arc};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Foreign {
    /// The kind of plug-in, as `clap`.
    pub format: String,
    /// What it is found by, on any computer.
    pub id: String,
    pub name: String,
    /// Tells it from others of the same kind in the session. Zero if nobody has
    /// numbered it yet.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub instance: u64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub vendor: String,
    /// The version that was used last.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub version: String,
    /// Where its controls stand that were set, by their numbers.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty", with = "exact")]
    pub values: BTreeMap<u32, f64>,
    /// What it wants to be given back, byte for byte.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<State>,
}
fn is_zero(n: &u64) -> bool {
    *n == 0
}
/// The state of a plug-in, which only the plug-in itself understands. Copies of a
/// session share it. In a file it is hexadecimal.
#[derive(Clone, PartialEq, Eq)]
pub struct State(pub Arc<[u8]>);
impl fmt::Debug for State {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "State({} bytes)", self.0.len())
    }
}
impl Serialize for State {
    fn serialize<S: Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
        let digit = |n: u8| char::from(b"0123456789abcdef"[usize::from(n)]);
        let mut text = String::with_capacity(self.0.len() * 2);
        for byte in &*self.0 {
            text.extend([digit(byte >> 4), digit(byte & 15)]);
        }
        to.serialize_str(&text)
    }
}
impl<'de> Deserialize<'de> for State {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        struct Text;
        impl de::Visitor<'_> for Text {
            type Value = State;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("the state of a plug-in in hexadecimal")
            }
            fn visit_str<E: de::Error>(self, text: &str) -> Result<State, E> {
                let digit = |b: u8| char::from(b).to_digit(16).map(|n| n as u8);
                let (pairs, rest) = text.as_bytes().as_chunks::<2>();
                let byte = |[a, b]: &[u8; 2]| Some(digit(*a)? << 4 | digit(*b)?);
                let all = pairs.iter().map(byte).collect::<Option<Vec<_>>>();
                match all.filter(|_| rest.is_empty()) {
                    Some(all) => Ok(State(all.into())),
                    None => Err(E::custom("the state of a plug-in is damaged")),
                }
            }
        }
        from.deserialize_str(Text)
    }
}
/// Numbers as text, since a file gives every number back exactly only that way.
mod exact {
    use super::*;

    pub fn serialize<S: Serializer>(all: &BTreeMap<u32, f64>, to: S) -> Result<S::Ok, S::Error> {
        to.collect_map(all.iter().map(|(id, value)| (id, value.to_string())))
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(from: D) -> Result<BTreeMap<u32, f64>, D::Error> {
        let all = BTreeMap::<u32, String>::deserialize(from)?;
        let number = |(id, text): (u32, String)| match text.parse::<f64>() {
            Ok(value) if value.is_finite() => Ok((id, value)),
            _ => Err(de::Error::custom("a control of a plug-in has no number")),
        };
        all.into_iter().map(number).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_of_it_comes_back_as_it_was() {
        let mut own = Foreign {
            format: "clap".into(),
            id: "org.a.b".into(),
            name: "B".into(),
            ..Foreign::default()
        };
        let plain = r#"{"format":"clap","id":"org.a.b","name":"B"}"#;
        assert_eq!(serde_json::to_string(&own).unwrap(), plain);
        // Hard for numbers in JSON: long, tiny, huge and negative zero.
        let hard = [
            0.1 + 0.2,
            1.0715660467111e-311,
            f64::MAX,
            -0.,
            1. / 3.,
            5e-324,
        ];
        own.values = (0..).zip(hard).collect();
        own.values.insert(u32::MAX, 2.);
        own.state = Some(State((0..=255).collect()));
        let text = serde_json::to_vec_pretty(&own).unwrap();
        let back = serde_json::from_slice::<Foreign>(&text).unwrap();
        assert_eq!(back, own);
        for (id, value) in &own.values {
            assert_eq!(back.values[id].to_bits(), value.to_bits());
        }
        // Read from a file it takes another way.
        assert_eq!(
            serde_json::from_reader::<_, Foreign>(&text[..]).unwrap(),
            own
        );
    }
    #[test]
    fn a_damaged_state_is_refused() {
        for wrong in ["\"0\"", "\"0g\"", "\"+1\"", "\"ä\"", "7", "null"] {
            assert!(serde_json::from_str::<State>(wrong).is_err(), "{wrong}");
        }
        let empty = serde_json::from_str::<State>("\"\"").unwrap();
        assert!(empty.0.is_empty());
        for wrong in ["NaN", "inf", "", "a"] {
            let text =
                format!(r#"{{"format":"a","id":"a","name":"a","values":{{"1":"{wrong}"}}}}"#);
            assert!(serde_json::from_str::<Foreign>(&text).is_err(), "{wrong}");
        }
    }
}
