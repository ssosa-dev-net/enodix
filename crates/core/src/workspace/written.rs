//! Values without quotes, kept as they are written (#515).
//!
//! YAML reads `65000.10` as the number 65000.1 and `True` as `true`, and a
//! number no longer knows how it was written. In a workspace most values are
//! text to the user (an ASN, a software version, a phone number), so the
//! loss sent wrong commands, and a save wrote the changed value back.
//!
//! [`parse`] therefore reads a file twice: as any YAML, then once more
//! asking for the text of each number and boolean. One whose own text would
//! differ from what is written is kept in a mark: a tagged value that holds
//! the value, with what is written in the tag. Whoever wants text asks
//! [`scalar_text`], whoever wants the number or the boolean takes it from
//! [`plain`] (the `as_*` methods of [`Value`] see through the mark by
//! themselves), and [`to_text`] writes the value as it was.
//!
//! The Nornir and Ansible imports read their inventories the same way (#593).
//!
//! Marks never leave the documents read here: write a workspace file's with
//! [`to_text`], never with `serde_norway::to_string`, and pass a value on to
//! anything else that writes it through [`without_marks`].

use std::collections::HashSet;
use std::fmt;

use serde::de::Error as _;
use serde::de::{
    Deserialize, DeserializeSeed, Deserializer, EnumAccess, IgnoredAny, MapAccess, SeqAccess,
    VariantAccess, Visitor,
};
use serde_norway::value::{Tag, TaggedValue};
use serde_norway::{Error, Mapping, Value};

/// What the tag of a mark starts with. The space keeps it apart from the
/// tags people write: YAML has none in a tag, unless it is escaped.
const MARK: &str = "!as written ";

/// Reads YAML text, keeping how its numbers and booleans are written.
pub(crate) fn parse(text: &str) -> Result<Value, Error> {
    let read = match serde_norway::from_str::<Value>(text) {
        Ok(value) if !holds_number_or_boolean(&value) => return Ok(value),
        Ok(value) => Read::from(value),
        // Perhaps only for two keys that are the same number but are written
        // differently, `65000.1` and `65000.10` (#623).
        Err(_) => serde_norway::from_str(text)?,
    };
    AsWritten(read).deserialize(serde_norway::Deserializer::from_str(text))
}

/// A value as YAML reads it, with every entry of its mappings: whether two
/// keys are the same is known only once their text is.
enum Read {
    /// Anything that is no list, mapping or tagged value.
    Plain(Value),
    Sequence(Vec<Read>),
    Mapping(Vec<(Read, Read)>),
    Tagged(Tag, Box<Read>),
}

impl From<Value> for Read {
    fn from(value: Value) -> Self {
        match value {
            Value::Sequence(items) => Self::Sequence(items.into_iter().map(Self::from).collect()),
            Value::Mapping(entries) => Self::Mapping(
                entries
                    .into_iter()
                    .map(|(key, value)| (key.into(), value.into()))
                    .collect(),
            ),
            Value::Tagged(tagged) => Self::Tagged(tagged.tag, Box::new(tagged.value.into())),
            value => Self::Plain(value),
        }
    }
}

impl<'de> Deserialize<'de> for Read {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct AnyValue;

        impl<'de> Visitor<'de> for AnyValue {
            type Value = Read;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("any YAML value")
            }

            fn visit_bool<E>(self, flag: bool) -> Result<Read, E> {
                Ok(Read::Plain(flag.into()))
            }

            fn visit_i64<E>(self, number: i64) -> Result<Read, E> {
                Ok(Read::Plain(number.into()))
            }

            fn visit_u64<E>(self, number: u64) -> Result<Read, E> {
                Ok(Read::Plain(number.into()))
            }

            fn visit_f64<E>(self, number: f64) -> Result<Read, E> {
                Ok(Read::Plain(number.into()))
            }

            fn visit_str<E>(self, text: &str) -> Result<Read, E> {
                Ok(Read::Plain(text.into()))
            }

            fn visit_unit<E>(self) -> Result<Read, E> {
                Ok(Read::Plain(Value::Null))
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut read: A) -> Result<Read, A::Error> {
                let mut items = Vec::new();
                while let Some(item) = read.next_element()? {
                    items.push(item);
                }
                Ok(Read::Sequence(items))
            }

            fn visit_map<A: MapAccess<'de>>(self, mut read: A) -> Result<Read, A::Error> {
                let mut entries = Vec::new();
                while let Some(entry) = read.next_entry()? {
                    entries.push(entry);
                }
                Ok(Read::Mapping(entries))
            }

            fn visit_enum<A: EnumAccess<'de>>(self, read: A) -> Result<Read, A::Error> {
                let (tag, content) = read.variant::<String>()?;
                if tag.is_empty() {
                    return Err(A::Error::custom("empty YAML tag is not allowed"));
                }
                Ok(Read::Tagged(Tag::new(tag), content.newtype_variant()?))
            }
        }

        deserializer.deserialize_any(AnyValue)
    }
}

/// Whether `value` holds a number or a boolean, so that its text must be
/// looked up.
fn holds_number_or_boolean(value: &Value) -> bool {
    match value {
        Value::Number(_) | Value::Bool(_) => true,
        Value::Sequence(items) => items.iter().any(holds_number_or_boolean),
        Value::Mapping(entries) => entries
            .iter()
            .any(|(key, value)| holds_number_or_boolean(key) || holds_number_or_boolean(value)),
        Value::Tagged(tagged) => holds_number_or_boolean(&tagged.value),
        Value::Null | Value::String(_) => false,
    }
}

/// The text of a scalar value, a number or a boolean as it was written.
pub(crate) fn scalar_text(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(flag) => Some(flag.to_string()),
        Value::Tagged(_) => marked(value).map(|(written, _)| written),
        Value::Null | Value::Sequence(_) | Value::Mapping(_) => None,
    }
}

/// `value` itself, or the number or boolean a mark holds.
pub(crate) fn plain(value: &Value) -> &Value {
    marked(value).map_or(value, |(_, plain)| plain)
}

/// `value` for a writer that knows no marks (JSON, a message): a marked
/// number becomes the text that was written, since any number would lose it
/// again, and a marked boolean the boolean. A key is always the text: `True`
/// and `true` are two of them.
pub(crate) fn without_marks(value: &Value) -> Value {
    value_with(value, false, &mut |written, plain, is_key| match plain {
        Value::Bool(flag) if !is_key => Value::Bool(*flag),
        _ => Value::String(written.to_owned()),
    })
}

/// What a mark says was written, and the value it holds.
fn marked(value: &Value) -> Option<(String, &Value)> {
    let Value::Tagged(tagged) = value else {
        return None;
    };
    let written = tagged.tag.to_string().strip_prefix(MARK)?.to_owned();
    Some((written, &tagged.value))
}

/// `document` as YAML text, each marked value as it was written.
pub(super) fn to_text(document: &Mapping) -> Result<String, Error> {
    let mut written = Vec::new();
    let quoted = with_marks(document, &mut |text, _, _| {
        written.push(text.to_owned());
        Value::String(text.to_owned())
    });
    let quoted = serde_norway::to_string(&quoted)?;
    if written.is_empty() {
        return Ok(quoted);
    }
    // The YAML library writes no text of ours as it is. So it writes a word
    // that is nowhere else in the file in its place, to be replaced.
    let word = format!("written{}n", free_number(&quoted));
    let mut index = 0;
    let held = with_marks(document, &mut |_, _, _| {
        index += 1;
        Value::String(format!("{word}{}n", index - 1))
    });
    let held = serde_norway::to_string(&held)?;
    let mut parts = held.split(word.as_str());
    let mut text = parts.next().unwrap_or_default().to_owned();
    for (index, (written, part)) in written.iter().zip(parts).enumerate() {
        text.push_str(written);
        text.push_str(part.strip_prefix(&format!("{index}n")).unwrap_or(part));
    }
    // Refused rather than written changed. Only a tag that imitates a mark is
    // known to get here.
    match parse(&text)? {
        Value::Mapping(read) if read == *document => Ok(text),
        _ => Err(Error::custom("its values cannot be kept as written")),
    }
}

/// The first number `n` for which `written<n>n` is nowhere in `text`.
fn free_number(text: &str) -> u64 {
    let taken: HashSet<u64> = text
        .split("written")
        .skip(1)
        .filter_map(|after| {
            let digits = after.find(|c: char| !c.is_ascii_digit())?;
            after[digits..].starts_with('n').then_some(())?;
            after[..digits].parse().ok()
        })
        .collect();
    (0..)
        .find(|number| !taken.contains(number))
        .expect("a text holds finitely many words")
}

/// What a mark becomes, from the text written, the value it holds and
/// whether it is the key of a mapping.
type Replace<'a> = dyn FnMut(&str, &Value, bool) -> Value + 'a;

/// `document` with each mark replaced by what `replace` gives for it.
fn with_marks(document: &Mapping, replace: &mut Replace<'_>) -> Mapping {
    document
        .iter()
        .map(|(key, value)| {
            (
                value_with(key, true, replace),
                value_with(value, false, replace),
            )
        })
        .collect()
}

/// `value` with each mark in it replaced by what `replace` gives for it.
fn value_with(value: &Value, is_key: bool, replace: &mut Replace<'_>) -> Value {
    match value {
        Value::Sequence(items) => Value::Sequence(
            items
                .iter()
                .map(|item| value_with(item, false, replace))
                .collect(),
        ),
        Value::Mapping(entries) => Value::Mapping(with_marks(entries, replace)),
        Value::Tagged(tagged) => match marked(value) {
            Some((written, plain)) => replace(&written, plain, is_key),
            None => Value::Tagged(Box::new(TaggedValue {
                tag: tagged.tag.clone(),
                value: value_with(&tagged.value, is_key, replace),
            })),
        },
        value => value.clone(),
    }
}

/// Reads the text a value came from again, and gives the value with its
/// marks.
struct AsWritten(Read);

impl<'de> DeserializeSeed<'de> for AsWritten {
    type Value = Value;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Value, D::Error> {
        match self.0 {
            Read::Plain(Value::Number(_) | Value::Bool(_)) => deserializer.deserialize_str(self),
            Read::Sequence(_) => deserializer.deserialize_seq(self),
            Read::Mapping(_) => deserializer.deserialize_map(self),
            Read::Tagged(..) => deserializer.deserialize_any(self),
            Read::Plain(value) => {
                deserializer.deserialize_ignored_any(IgnoredAny)?;
                Ok(value)
            }
        }
    }
}

impl<'de> Visitor<'de> for AsWritten {
    type Value = Value;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("the value read before")
    }

    fn visit_str<E: serde::de::Error>(self, written: &str) -> Result<Value, E> {
        let Read::Plain(value) = self.0 else {
            return Err(changed());
        };
        if scalar_text(&value).as_deref() == Some(written) {
            return Ok(value);
        }
        // `!!float 5` is 5.0 only by its tag: without it, `5` is another
        // value, so there is no text to keep.
        if !serde_norway::from_str::<Value>(written).is_ok_and(|alone| alone == value) {
            return Ok(value);
        }
        Ok(Value::Tagged(Box::new(TaggedValue {
            tag: Tag::new(format!("{MARK}{written}")),
            value,
        })))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut read: A) -> Result<Value, A::Error> {
        let Read::Sequence(items) = self.0 else {
            return Err(changed());
        };
        let mut marked = Vec::with_capacity(items.len());
        for item in items {
            marked.extend(read.next_element_seed(AsWritten(item))?);
        }
        Ok(Value::Sequence(marked))
    }

    /// A value under a tag of the file's own.
    fn visit_enum<A: EnumAccess<'de>>(self, read: A) -> Result<Value, A::Error> {
        let Read::Tagged(tag, value) = self.0 else {
            return Err(changed());
        };
        let (IgnoredAny, content) = read.variant()?;
        Ok(Value::Tagged(Box::new(TaggedValue {
            tag,
            value: content.newtype_variant_seed(AsWritten(*value))?,
        })))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut read: A) -> Result<Value, A::Error> {
        let Read::Mapping(entries) = self.0 else {
            return Err(changed());
        };
        let mut marked = Mapping::with_capacity(entries.len());
        for (key, value) in entries {
            if let Some(key) = read.next_key_seed(AsWritten(key))? {
                if marked.contains_key(&key) {
                    return Err(A::Error::custom(duplicate(&key)));
                }
                marked.insert(key, read.next_value_seed(AsWritten(value))?);
            }
        }
        Ok(Value::Mapping(marked))
    }
}

/// The text read the second time is not that of the first: it always is.
fn changed<E: serde::de::Error>() -> E {
    E::custom("its values cannot be read twice")
}

/// Why a mapping with `key` twice is refused, in the words of the YAML
/// library, but with a number or a boolean as it was written.
fn duplicate(key: &Value) -> String {
    let name = match (key, scalar_text(key)) {
        (Value::Null, _) => "with null key".into(),
        (Value::String(text), _) => format!("with key {text:?}"),
        (_, Some(text)) if plain(key).is_bool() => format!("with key `{text}`"),
        (_, Some(text)) => format!("with key {text}"),
        _ => "in YAML map".into(),
    };
    format!("duplicate entry {name}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_word_that_is_nowhere_in_the_text_is_found_at_once() {
        assert_eq!(free_number("written, written1n, written0, 0n"), 0);
        assert_eq!(free_number("written0nwritten1n written3n"), 2);
        let all: String = (0..200_000).map(|n| format!("written{n}n")).collect();
        let began = std::time::Instant::now();
        assert_eq!(free_number(&all), 200_000);
        assert!(began.elapsed() < std::time::Duration::from_secs(5));
    }
}
