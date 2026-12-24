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

use std::fmt;

use serde::de::{
    DeserializeSeed, Deserializer, EnumAccess, IgnoredAny, MapAccess, SeqAccess, VariantAccess,
    Visitor,
};
use serde::ser::Error as _;
use serde_norway::value::{Tag, TaggedValue};
use serde_norway::{Error, Mapping, Value};

/// What the tag of a mark starts with. The space keeps it apart from the
/// tags people write: YAML has none in a tag, unless it is escaped.
const MARK: &str = "!as written ";

/// Reads YAML text, keeping how its numbers and booleans are written.
pub(crate) fn parse(text: &str) -> Result<Value, Error> {
    let value: Value = serde_norway::from_str(text)?;
    if !holds_number_or_boolean(&value) {
        return Ok(value);
    }
    AsWritten(value).deserialize(serde_norway::Deserializer::from_str(text))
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
/// again, and a marked boolean the boolean.
pub(crate) fn without_marks(value: &Value) -> Value {
    value_with(value, &mut |written, plain| match plain {
        Value::Bool(flag) => Value::Bool(*flag),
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
    let quoted = with_marks(document, &mut |text, _| {
        written.push(text.to_owned());
        Value::String(text.to_owned())
    });
    let quoted = serde_norway::to_string(&quoted)?;
    if written.is_empty() {
        return Ok(quoted);
    }
    // The YAML library writes no text of ours as it is. So it writes a word
    // that is nowhere else in the file in its place, to be replaced.
    let word = (0..)
        .map(|n| format!("written{n}n"))
        .find(|word| !quoted.contains(word.as_str()))
        .expect("a text holds finitely many words");
    let mut index = 0;
    let held = with_marks(document, &mut |_, _| {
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

/// What a mark becomes, from the text written and the value it holds.
type Replace<'a> = dyn FnMut(&str, &Value) -> Value + 'a;

/// `document` with each mark replaced by what `replace` gives for it.
fn with_marks(document: &Mapping, replace: &mut Replace<'_>) -> Mapping {
    document
        .iter()
        .map(|(key, value)| (value_with(key, replace), value_with(value, replace)))
        .collect()
}

/// `value` with each mark in it replaced by what `replace` gives for it.
fn value_with(value: &Value, replace: &mut Replace<'_>) -> Value {
    match value {
        Value::Sequence(items) => {
            Value::Sequence(items.iter().map(|item| value_with(item, replace)).collect())
        }
        Value::Mapping(entries) => Value::Mapping(with_marks(entries, replace)),
        Value::Tagged(tagged) => match marked(value) {
            Some((written, plain)) => replace(&written, plain),
            None => Value::Tagged(Box::new(TaggedValue {
                tag: tagged.tag.clone(),
                value: value_with(&tagged.value, replace),
            })),
        },
        value => value.clone(),
    }
}

/// Reads the text a value came from again, and gives the value with its
/// marks.
struct AsWritten(Value);

impl<'de> DeserializeSeed<'de> for AsWritten {
    type Value = Value;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Value, D::Error> {
        match self.0 {
            Value::Number(_) | Value::Bool(_) => deserializer.deserialize_str(self),
            Value::Sequence(_) => deserializer.deserialize_seq(self),
            Value::Mapping(_) => deserializer.deserialize_map(self),
            Value::Tagged(_) => deserializer.deserialize_any(self),
            Value::Null | Value::String(_) => {
                deserializer.deserialize_ignored_any(IgnoredAny)?;
                Ok(self.0)
            }
        }
    }
}

impl<'de> Visitor<'de> for AsWritten {
    type Value = Value;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("the value read before")
    }

    fn visit_str<E>(self, written: &str) -> Result<Value, E> {
        if scalar_text(&self.0).as_deref() == Some(written) {
            return Ok(self.0);
        }
        // `!!float 5` is 5.0 only by its tag: without it, `5` is another
        // value, so there is no text to keep.
        if !serde_norway::from_str::<Value>(written).is_ok_and(|alone| alone == self.0) {
            return Ok(self.0);
        }
        Ok(Value::Tagged(Box::new(TaggedValue {
            tag: Tag::new(format!("{MARK}{written}")),
            value: self.0,
        })))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut read: A) -> Result<Value, A::Error> {
        let Value::Sequence(items) = self.0 else {
            return Ok(self.0);
        };
        let mut marked = Vec::with_capacity(items.len());
        for item in items {
            marked.extend(read.next_element_seed(AsWritten(item))?);
        }
        Ok(Value::Sequence(marked))
    }

    /// A value under a tag of the file's own.
    fn visit_enum<A: EnumAccess<'de>>(self, read: A) -> Result<Value, A::Error> {
        let Value::Tagged(tagged) = self.0 else {
            return Ok(self.0);
        };
        let (IgnoredAny, content) = read.variant()?;
        Ok(Value::Tagged(Box::new(TaggedValue {
            tag: tagged.tag,
            value: content.newtype_variant_seed(AsWritten(tagged.value))?,
        })))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut read: A) -> Result<Value, A::Error> {
        let Value::Mapping(entries) = self.0 else {
            return Ok(self.0);
        };
        let mut marked = Mapping::with_capacity(entries.len());
        for (key, value) in entries {
            if let Some(key) = read.next_key_seed(AsWritten(key))? {
                marked.insert(key, read.next_value_seed(AsWritten(value))?);
            }
        }
        Ok(Value::Mapping(marked))
    }
}
