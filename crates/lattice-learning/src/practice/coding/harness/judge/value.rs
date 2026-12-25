//! Python values as the judge compares them, whichever side they came from: a case's expected literal or the
//! one the run reported. Nothing here calls learner code, so a returned object's own `__eq__` or `__repr__`
//! cannot decide a verdict.

use num_bigint::BigInt;
use num_rational::BigRational;
use num_traits::ToPrimitive;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    None,
    Bool(bool),
    Int(BigInt),
    Float(f64),
    /// A `Fraction` or a `Decimal`: an exact number that is neither an `int` nor a `float`.
    Ratio(BigRational),
    Complex(f64, f64),
    Str(String),
    Bytes(Vec<u8>),
    List(Vec<Value>),
    Tuple(Vec<Value>),
    /// A `set` or a `frozenset`, which Python compares by their members alone.
    Set(Vec<Value>),
    Dict(Vec<(Value, Value)>),
    /// Anything no literal can spell. It matches nothing.
    Other,
}

impl Value {
    /// Python's `==`, except that a NaN matches a NaN: a case that expects one can mean nothing else.
    pub fn equal(&self, expected: &Value) -> bool {
        self.key() == expected.key()
    }

    /// The same elements in any order, duplicates counted. Which kind of collection holds them does not matter;
    /// a dict or a text is one value, not a collection of its keys or letters.
    pub fn same_elements(&self, expected: &Value) -> bool {
        match (self.elements(), expected.elements()) {
            (Some(got), Some(want)) => got == want,
            _ => self.equal(expected),
        }
    }

    /// Numbers within `tolerance`, through nested lists and tuples; everything else by [`Value::equal`].
    pub fn close(&self, expected: &Value, tolerance: f64) -> bool {
        if let (Value::List(got) | Value::Tuple(got), Value::List(want) | Value::Tuple(want)) =
            (self, expected)
        {
            return got.len() == want.len()
                && got
                    .iter()
                    .zip(want)
                    .all(|(got, want)| got.close(want, tolerance));
        }
        self.equal(expected) || self.within(expected, tolerance)
    }

    /// Two exact numbers are subtracted exactly, however big; a float's distance is a float, as in Python.
    /// `True` is not a number here, so it is never merely close to one.
    fn within(&self, expected: &Value, tolerance: f64) -> bool {
        if let (Some(got), Some(want)) = (self.exact(), expected.exact()) {
            let distance = if got > want { got - want } else { want - got };
            return match BigRational::from_float(tolerance) {
                Some(tolerance) => distance <= tolerance,
                None => tolerance == f64::INFINITY,
            };
        }
        match (self.approximate(), expected.approximate()) {
            (Some(got), Some(want)) => (got - want).abs() <= tolerance,
            _ => false,
        }
    }

    fn exact(&self) -> Option<BigRational> {
        match self {
            Value::Int(value) => Some(BigRational::from_integer(value.clone())),
            Value::Ratio(value) => Some(value.clone()),
            _ => None,
        }
    }

    pub(super) fn approximate(&self) -> Option<f64> {
        match self {
            Value::Float(value) => Some(*value),
            Value::Int(value) => value.to_f64(),
            Value::Ratio(value) => value.to_f64(),
            _ => None,
        }
    }

    /// The keys of a collection's elements, sorted.
    fn elements(&self) -> Option<Vec<String>> {
        match self {
            Value::List(items) | Value::Tuple(items) => {
                let mut keys: Vec<String> = items.iter().map(Value::key).collect();
                keys.sort_unstable();
                Some(keys)
            }
            Value::Set(items) => Some(member_keys(items).into_iter().collect()),
            _ => None,
        }
    }

    /// A text two values share exactly when Python calls them equal. Every number is written as its exact value,
    /// so `1`, `1.0`, `True` and `1+0j` share one and `2**53 + 1` and `float(2**53)` do not.
    fn key(&self) -> String {
        match self {
            Value::None => "None".to_owned(),
            Value::Bool(value) => u8::from(*value).to_string(),
            Value::Int(value) => value.to_string(),
            Value::Float(value) => float_key(*value),
            Value::Ratio(value) => value.to_string(),
            Value::Complex(real, imaginary) if *imaginary == 0.0 => float_key(*real),
            Value::Complex(real, imaginary) => {
                format!("{}+{}j", float_key(*real), float_key(*imaginary))
            }
            Value::Str(text) => format!("{text:?}"),
            Value::Bytes(bytes) => format!("b{bytes:?}"),
            Value::List(items) => format!("[{}]", keys_of(items)),
            Value::Tuple(items) => format!("({})", keys_of(items)),
            Value::Set(items) => format!("{{{}}}", joined(member_keys(items))),
            Value::Dict(pairs) => {
                // The last value given for a key is the one a dict keeps.
                let pairs: BTreeMap<String, String> = pairs
                    .iter()
                    .map(|(key, value)| (key.key(), value.key()))
                    .collect();
                format!(
                    "dict{{{}}}",
                    joined(pairs.iter().map(|(key, value)| format!("{key}: {value}")))
                )
            }
            Value::Other => "<>".to_owned(),
        }
    }
}

fn float_key(value: f64) -> String {
    match BigRational::from_float(value) {
        Some(exact) => exact.to_string(),
        None if value.is_nan() => "nan".to_owned(),
        None if value > 0.0 => "inf".to_owned(),
        None => "-inf".to_owned(),
    }
}

/// A set holds equal members once.
fn member_keys(items: &[Value]) -> BTreeSet<String> {
    items.iter().map(Value::key).collect()
}

fn keys_of(items: &[Value]) -> String {
    joined(items.iter().map(Value::key))
}

fn joined(texts: impl IntoIterator<Item = String>) -> String {
    texts.into_iter().collect::<Vec<_>>().join(", ")
}
