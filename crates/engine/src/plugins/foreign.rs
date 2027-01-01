//! What a session keeps of a plug-in of somebody else. It is the same whether the
//! plug-in is on this computer or not.
use serde::{Deserialize, Deserializer, Serialize, Serializer, de, ser};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashSet},
    fmt,
    sync::Arc,
};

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
    /// It sounds the notes of its track in place of audio.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub instrument: bool,
    /// Where its controls stand that were set.
    #[serde(default, skip_serializing_if = "Values::is_empty")]
    pub values: Values,
    /// The controls that are enabled for automation, as they were then. What moves them is
    /// kept without the plug-in too, and its points are in `Insert::moves`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub automated: BTreeMap<u32, Control>,
    /// What it wants to be given back, byte for byte.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<State>,
}
/// What is known of a control that is automated. The points go from its least value to its
/// most, which the plug-in itself may have changed by the time it plays.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Control {
    pub name: String,
    #[serde(with = "exact")]
    pub least: f64,
    #[serde(with = "exact")]
    pub most: f64,
    /// It has whole numbers alone.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub steps: bool,
    /// Behind its numbers, such as dB.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub unit: String,
    /// What some of its values are called, by the values as text.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub names: BTreeMap<String, String>,
}
impl Control {
    /// A place in words.
    pub fn reads(&self, spot: f32) -> String {
        let value = self.at(spot);
        // Such a control has its values in single precision.
        let same = |text: &str| text.parse::<f64>().is_ok_and(|v| v as f32 == value as f32);
        if let Some((_, name)) = self.names.iter().find(|n| same(n.0)) {
            return name.clone();
        }
        let number = match self.steps {
            true => value.to_string(),
            false => format!("{value:.2}"),
        };
        format!("{number} {}", self.unit).trim_end().to_owned()
    }
    /// Where this value lies, from zero to one.
    pub fn spot(&self, value: f64) -> f32 {
        // Halves can be taken from each other, however large they are.
        let [least, most, value] = [self.least, self.most, value].map(|x| x / 2.);
        match most > least {
            true => ((value - least) / (most - least)).clamp(0., 1.) as f32,
            false => 0.,
        }
    }
    /// The value there.
    pub fn at(&self, spot: f32) -> f64 {
        at(self.least, self.most, self.steps, spot)
    }
}
/// The value at a place between two others.
pub fn at(least: f64, most: f64, steps: bool, spot: f32) -> f64 {
    let spot = f64::from(spot);
    let value = least * (1. - spot) + most * spot;
    if steps { value.round() } else { value }.clamp(least, most)
}
/// Numbers as text, as in `Values`.
mod exact {
    use super::*;
    pub fn serialize<S: Serializer>(value: &f64, to: S) -> Result<S::Ok, S::Error> {
        to.serialize_str(&value.to_string())
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(from: D) -> Result<f64, D::Error> {
        let value = String::deserialize(from)?.parse::<f64>();
        let value = value.ok().filter(|v| v.is_finite());
        value.ok_or_else(|| de::Error::custom("a control of a plug-in has no number"))
    }
}
/// Settings of such a plug-in in a file of their own. All of it has to be there. A
/// plug-in without a state has none by name.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    pub version: u32,
    pub format: String,
    pub id: String,
    /// Its name, for people who read the file.
    pub plugin: String,
    pub values: Values,
    #[serde(deserialize_with = "Option::deserialize")]
    pub state: Option<State>,
    /// Nothing may replace or delete the file.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub locked: bool,
}
impl Foreign {
    pub fn settings(&self) -> Settings {
        Settings {
            version: 1,
            format: self.format.clone(),
            id: self.id.clone(),
            plugin: self.name.clone(),
            values: self.values.clone(),
            state: self.state.clone(),
            locked: false,
        }
    }
    /// The same text for no other kind of plug-in, fit for the name of a folder.
    pub fn key(&self) -> String {
        let mut hash = Sha256::new();
        for part in [&self.format, &self.id] {
            hash.update((part.len() as u64).to_le_bytes());
            hash.update(part);
        }
        hash.finalize().iter().map(|b| format!("{b:02x}")).collect()
    }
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
/// Controls by their numbers, in the order in which they were set last. One can move
/// others, as the choice of a program does, so they are set again in that order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Values(Vec<(u32, f64)>);
impl Values {
    pub fn get(&self, id: u32) -> Option<f64> {
        self.0.iter().find(|v| v.0 == id).map(|v| v.1)
    }
    /// Sets one, which makes it the last.
    pub fn insert(&mut self, id: u32, value: f64) {
        self.remove(id);
        self.0.push((id, value));
    }
    /// Notes where one stood all the time. All that were set came later.
    pub fn found(&mut self, id: u32, value: f64) {
        if self.get(id).is_none() {
            self.0.insert(0, (id, value));
        }
    }
    /// Changes one without setting it anew, as the plug-in did that by itself.
    pub fn moved(&mut self, id: u32, value: f64) -> bool {
        let own = self.0.iter_mut().find(|v| v.0 == id);
        let new = own.filter(|v| v.1 != value);
        new.map(|v| v.1 = value).is_some()
    }
    pub fn remove(&mut self, id: u32) {
        self.0.retain(|v| v.0 != id);
    }
    pub fn all(&self) -> &[(u32, f64)] {
        &self.0
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    /// Whether a file gives each back as it is.
    pub fn are_sound(&self) -> bool {
        let mut seen = HashSet::new();
        self.0.iter().all(|v| v.1.is_finite() && seen.insert(v.0))
    }
}
impl FromIterator<(u32, f64)> for Values {
    fn from_iter<T: IntoIterator<Item = (u32, f64)>>(all: T) -> Self {
        Self(all.into_iter().collect())
    }
}
impl<const N: usize> From<[(u32, f64); N]> for Values {
    fn from(all: [(u32, f64); N]) -> Self {
        Self(all.into())
    }
}
/// The numbers are text, since a file gives every number back exactly only that way.
impl Serialize for Values {
    fn serialize<S: Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
        if !self.are_sound() {
            return Err(ser::Error::custom("a control of a plug-in has no number"));
        }
        to.collect_map(self.0.iter().map(|(id, value)| (id, value.to_string())))
    }
}
impl<'de> Deserialize<'de> for Values {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        struct Map;
        impl<'de> de::Visitor<'de> for Map {
            type Value = Values;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("the controls of a plug-in")
            }
            fn visit_map<A: de::MapAccess<'de>>(self, mut map: A) -> Result<Values, A::Error> {
                let mut all = Values::default();
                while let Some((id, text)) = map.next_entry::<u32, String>()? {
                    let wrong = || de::Error::custom("a control of a plug-in has no number");
                    all.0.push((id, text.parse().map_err(|_| wrong())?));
                }
                match all.are_sound() {
                    true => Ok(all),
                    false => Err(de::Error::custom("a control of a plug-in has no number")),
                }
            }
        }
        from.deserialize_map(Map)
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
        for (now, was) in back.values.all().iter().zip(own.values.all()) {
            assert_eq!((now.0, now.1.to_bits()), (was.0, was.1.to_bits()));
        }
        // Read from a file it takes another way.
        assert_eq!(
            serde_json::from_reader::<_, Foreign>(&text[..]).unwrap(),
            own
        );
    }
    #[test]
    fn controls_keep_the_order_in_which_they_were_set() {
        let mut own = Values::from([(20, 1.), (7, 0.5)]);
        own.insert(20, 2.);
        own.insert(3, 0.);
        assert!(own.moved(7, 0.75) && !own.moved(7, 0.75) && !own.moved(8, 1.));
        own.found(9, 4.);
        own.found(3, 4.);
        let all = [(9, 4.), (7, 0.75), (20, 2.), (3, 0.)];
        assert_eq!(own.all(), all);
        let text = serde_json::to_string(&own).unwrap();
        assert_eq!(text, r#"{"9":"4","7":"0.75","20":"2","3":"0"}"#);
        assert_eq!(serde_json::from_str::<Values>(&text).unwrap(), own);
    }
    #[test]
    fn what_could_not_be_read_again_is_not_written() {
        for wrong in [f64::NAN, f64::INFINITY] {
            let own = Values::from([(1, 0.), (2, wrong)]);
            assert!(serde_json::to_string(&own).is_err());
        }
        assert!(serde_json::to_string(&Values::from([(1, 0.), (1, 1.)])).is_err());
        assert!(serde_json::from_str::<Values>(r#"{"1":"0","1":"1"}"#).is_err());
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
