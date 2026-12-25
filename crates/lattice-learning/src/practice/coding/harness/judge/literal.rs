//! Reads Python literals: a case's expected value, which `ast.literal_eval` used to read inside the sandbox,
//! and the value a run reports, which `checks.py` writes in the same syntax with two additions of its own:
//! `<>` for an object no literal can spell, and `1/2` for an exact fraction.

use super::value::Value;
use num_bigint::BigInt;
use num_rational::BigRational;
use num_traits::Zero;

/// How deep a value may nest. A run's report is untrusted and this reader is recursive, so without a bound a
/// line of brackets would overflow this process's stack. CPython's own parser refuses literals nested past
/// 200, so every expected value fits; `checks.py` writes nothing deeper (its `MAX_DEPTH`).
const MAX_DEPTH: usize = 256;

/// An expected value, or `None` when it is not a literal the judge reads.
pub fn expected(source: &str) -> Option<Value> {
    read(source, false)
}

/// A value a run reported, or `None` when it is not one `checks.py` writes.
pub fn reported(source: &str) -> Option<Value> {
    read(source, true)
}

fn read(source: &str, report: bool) -> Option<Value> {
    let mut reader = Reader {
        rest: source,
        report,
    };
    let value = reader.value(0)?;
    reader.space();
    reader.rest.is_empty().then_some(value)
}

struct Reader<'a> {
    rest: &'a str,
    report: bool,
}

/// A number without its sign.
enum Magnitude {
    Int(BigInt),
    Float(f64),
    Imaginary(f64),
}

impl<'a> Reader<'a> {
    fn space(&mut self) {
        self.rest = self.rest.trim_start();
    }

    fn eat(&mut self, text: &str) -> bool {
        match self.rest.strip_prefix(text) {
            Some(rest) => {
                self.rest = rest;
                true
            }
            None => false,
        }
    }

    /// `text` after any space.
    fn next(&mut self, text: &str) -> bool {
        self.space();
        self.eat(text)
    }

    fn take_while(&mut self, matches: impl Fn(char) -> bool) -> &'a str {
        let end = self
            .rest
            .find(|character| !matches(character))
            .unwrap_or(self.rest.len());
        let (taken, rest) = self.rest.split_at(end);
        self.rest = rest;
        taken
    }

    fn value(&mut self, depth: usize) -> Option<Value> {
        if depth > MAX_DEPTH {
            return None;
        }
        self.space();
        if self.eat("[") {
            return Some(Value::List(self.items("]", depth)?.0));
        }
        if self.eat("(") {
            let (mut items, comma) = self.items(")", depth)?;
            // Parentheses alone only group: `(1)` is the integer.
            return if items.len() == 1 && !comma {
                items.pop()
            } else {
                Some(Value::Tuple(items))
            };
        }
        if self.eat("{") {
            return self.braces(depth);
        }
        if self.report && self.eat("<>") {
            return Some(Value::Other);
        }
        if self
            .rest
            .starts_with(|c: char| c.is_ascii_digit() || matches!(c, '.' | '-' | '+'))
        {
            return self.number();
        }
        self.word(depth)
    }

    /// The items up to `close`, and whether a comma was among them.
    fn items(&mut self, close: &str, depth: usize) -> Option<(Vec<Value>, bool)> {
        let mut items = Vec::new();
        let mut comma = false;
        while !self.next(close) {
            items.push(self.value(depth + 1)?);
            if !self.next(",") {
                return self.next(close).then_some((items, comma));
            }
            comma = true;
        }
        Some((items, comma))
    }

    /// The rest of a `{...}`: a dict when its entries are `key: value` pairs, a set when none is.
    fn braces(&mut self, depth: usize) -> Option<Value> {
        let mut pairs = Vec::new();
        let mut members = Vec::new();
        while !self.next("}") {
            let entry = self.value(depth + 1)?;
            if self.next(":") {
                pairs.push((entry, self.value(depth + 1)?));
            } else {
                members.push(entry);
            }
            if !self.next(",") {
                if self.next("}") {
                    break;
                }
                return None;
            }
        }
        match (pairs.is_empty(), members.is_empty()) {
            (_, true) => Some(Value::Dict(pairs)),
            (true, false) => Some(Value::Set(members)),
            (false, false) => None,
        }
    }

    /// A constant, a `set(...)` call, or a text with its prefix.
    fn word(&mut self, depth: usize) -> Option<Value> {
        let word = self.take_while(|c| c.is_ascii_alphanumeric() || c == '_');
        if self.rest.starts_with(['\'', '"']) {
            return self.text(word);
        }
        match word {
            "None" => Some(Value::None),
            "True" => Some(Value::Bool(true)),
            "False" => Some(Value::Bool(false)),
            "inf" => Some(Value::Float(f64::INFINITY)),
            "nan" => Some(Value::Float(f64::NAN)),
            "set" | "frozenset" => {
                if !self.next("(") {
                    return None;
                }
                let (mut arguments, _) = self.items(")", depth)?;
                match (arguments.pop(), arguments.is_empty()) {
                    (None, _) => Some(Value::Set(Vec::new())),
                    (Some(Value::List(items) | Value::Tuple(items) | Value::Set(items)), true) => {
                        Some(Value::Set(items))
                    }
                    _ => None,
                }
            }
            _ => None,
        }
    }

    fn number(&mut self) -> Option<Value> {
        let negative = self.eat("-");
        if !negative {
            self.eat("+");
        }
        let signed = |value: f64| if negative { -value } else { value };
        if self.eat("inf") {
            return Some(Value::Float(signed(f64::INFINITY)));
        }
        let (value, real) = match self.magnitude()? {
            Magnitude::Imaginary(value) => return Some(Value::Complex(0.0, signed(value))),
            Magnitude::Float(value) => (Value::Float(signed(value)), signed(value)),
            Magnitude::Int(value) => {
                let value = if negative { -value } else { value };
                let value = Value::Int(value);
                let real = value.approximate()?;
                (value, real)
            }
        };
        if self.report && self.eat("/") {
            let Value::Int(numerator) = value else {
                return None;
            };
            let denominator: BigInt = self.take_while(|c| c.is_ascii_digit()).parse().ok()?;
            return (!denominator.is_zero())
                .then(|| Value::Ratio(BigRational::new(numerator, denominator)));
        }
        let before = self.rest;
        self.space();
        let minus = self.eat("-");
        if !minus && !self.eat("+") {
            self.rest = before;
            return Some(value);
        }
        self.space();
        match self.magnitude()? {
            Magnitude::Imaginary(value) => {
                Some(Value::Complex(real, if minus { -value } else { value }))
            }
            _ => None,
        }
    }

    fn magnitude(&mut self) -> Option<Magnitude> {
        for (prefixes, radix) in [(["0x", "0X"], 16), (["0o", "0O"], 8), (["0b", "0B"], 2)] {
            if prefixes.iter().any(|prefix| self.eat(prefix)) {
                self.eat("_");
                let digits = self.digits(radix)?;
                self.ends_number()?;
                return BigInt::parse_bytes(digits.as_bytes(), radix).map(Magnitude::Int);
            }
        }
        let mut token = String::new();
        if self.at_digits() {
            token.push_str(&self.digits(10)?);
        }
        let mut float = self.eat(".");
        if float {
            token.push('.');
            if self.at_digits() {
                token.push_str(&self.digits(10)?);
            }
        }
        if matches!(token.as_str(), "" | ".") {
            return None;
        }
        if self.eat("e") || self.eat("E") {
            float = true;
            token.push('e');
            if self.eat("-") {
                token.push('-');
            } else {
                self.eat("+");
            }
            token.push_str(&self.digits(10)?);
        }
        if self.eat("j") || self.eat("J") {
            self.ends_number()?;
            return token.parse().ok().map(Magnitude::Imaginary);
        }
        self.ends_number()?;
        if float {
            token.parse().ok().map(Magnitude::Float)
        } else {
            token.parse().ok().map(Magnitude::Int)
        }
    }

    fn at_digits(&self) -> bool {
        self.rest
            .starts_with(|c: char| c.is_ascii_digit() || c == '_')
    }

    /// Digits with Python's separators, which stand between two of them: `1_000`.
    fn digits(&mut self, radix: u32) -> Option<String> {
        let taken = self.take_while(|c| c.is_digit(radix) || c == '_');
        let misplaced = taken.starts_with('_') || taken.ends_with('_') || taken.contains("__");
        (!taken.is_empty() && !misplaced).then(|| taken.replace('_', ""))
    }

    fn ends_number(&self) -> Option<()> {
        let runs_on = |c: char| c.is_alphanumeric() || matches!(c, '_' | '.');
        (!self.rest.starts_with(runs_on)).then_some(())
    }

    /// A string or bytes literal whose `prefix` was read. Literals side by side are one text.
    fn text(&mut self, prefix: &str) -> Option<Value> {
        let bytes = is_bytes(prefix)?;
        let mut units = self.quoted(prefix)?;
        loop {
            let before = self.rest;
            self.space();
            let prefix = self.take_while(|c| c.is_ascii_alphabetic());
            if !self.rest.starts_with(['\'', '"']) {
                self.rest = before;
                break;
            }
            if is_bytes(prefix)? != bytes {
                return None;
            }
            units.extend(self.quoted(prefix)?);
        }
        if bytes {
            let bytes = units.into_iter().map(|unit| u8::try_from(unit).ok());
            bytes.collect::<Option<Vec<_>>>().map(Value::Bytes)
        } else {
            // A lone surrogate is no character here, so a text holding one is not read.
            let text = units.into_iter().map(char::from_u32);
            text.collect::<Option<String>>().map(Value::Str)
        }
    }

    /// The code points, or byte values, of one quoted text.
    fn quoted(&mut self, prefix: &str) -> Option<Vec<u32>> {
        let raw = prefix.contains(['r', 'R']);
        let bytes = prefix.contains(['b', 'B']);
        let quote = ["'''", "\"\"\"", "'", "\""]
            .into_iter()
            .find(|quote| self.eat(quote))?;
        let mut units = Vec::new();
        while !self.eat(quote) {
            let character = self.character()?;
            let one_line = quote.len() == 1;
            if (character == '\n' && one_line) || (bytes && !character.is_ascii()) {
                return None;
            }
            if character != '\\' {
                units.push(u32::from(character));
            } else if raw {
                units.push(u32::from('\\'));
                units.push(u32::from(self.character()?));
            } else {
                self.escape(bytes, &mut units)?;
            }
        }
        Some(units)
    }

    fn character(&mut self) -> Option<char> {
        let mut characters = self.rest.chars();
        let character = characters.next()?;
        self.rest = characters.as_str();
        Some(character)
    }

    /// The escape after a backslash. One Python does not know stays as written.
    fn escape(&mut self, bytes: bool, units: &mut Vec<u32>) -> Option<()> {
        let character = self.character()?;
        let unit = match character {
            '\n' => return Some(()),
            '\r' => {
                self.eat("\n");
                return Some(());
            }
            '\\' | '\'' | '"' => u32::from(character),
            'a' => 0x07,
            'b' => 0x08,
            't' => 0x09,
            'n' => 0x0a,
            'v' => 0x0b,
            'f' => 0x0c,
            'r' => 0x0d,
            '0'..='7' => {
                let mut value = character.to_digit(8)?;
                for _ in 0..2 {
                    let Some(digit) = self.rest.chars().next().and_then(|c| c.to_digit(8)) else {
                        break;
                    };
                    self.character();
                    value = value * 8 + digit;
                }
                // A byte keeps the low eight bits of `\400` and up.
                if bytes {
                    value & 0xff
                } else {
                    value
                }
            }
            'x' => self.hex(2)?,
            'u' if !bytes => self.hex(4)?,
            'U' if !bytes => self.hex(8)?,
            // A character by its Unicode name, which nothing here can look up.
            'N' if !bytes => return None,
            other if bytes && !other.is_ascii() => return None,
            other => {
                units.push(u32::from('\\'));
                u32::from(other)
            }
        };
        units.push(unit);
        Some(())
    }

    fn hex(&mut self, digits: usize) -> Option<u32> {
        (0..digits).try_fold(0u32, |value, _| {
            let digit = self.character()?.to_digit(16)?;
            value.checked_mul(16)?.checked_add(digit)
        })
    }
}

/// Whether a text with this prefix is bytes, or `None` when Python has no such prefix.
fn is_bytes(prefix: &str) -> Option<bool> {
    match prefix.to_ascii_lowercase().as_str() {
        "" | "r" | "u" => Some(false),
        "b" | "br" | "rb" => Some(true),
        _ => None,
    }
}
