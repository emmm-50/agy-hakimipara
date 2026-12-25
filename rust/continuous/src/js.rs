//! Conversions used by the JSON message, configuration, and cursor fields.
use hakimi_bm25::receipt::MAX_SAFE_INTEGER;
use serde_json::Value;

pub(crate) fn js_trim(s: &str) -> &str {
    s.trim_matches(|c: char| c == '\u{feff}' || (c != '\u{85}' && c.is_whitespace()))
}

pub(crate) fn js_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        Value::String(s) => !s.is_empty(),
        _ => true,
    }
}

pub(crate) fn js_to_string(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => match n.as_f64() {
            Some(0.0) => "0".into(),
            Some(f) => f.to_string(),
            None => n.to_string(),
        },
        Value::Array(values) => values
            .iter()
            .map(js_to_string)
            .collect::<Vec<_>>()
            .join(","),
        Value::Object(_) => "[object Object]".into(),
    }
}

fn parse_number(raw: &str) -> f64 {
    let s = js_trim(raw);
    match s {
        "" => return 0.0,
        "Infinity" | "+Infinity" => return f64::INFINITY,
        "-Infinity" => return f64::NEG_INFINITY,
        _ => {}
    }
    if let [b'0', base, ..] = s.as_bytes() {
        let radix = match base {
            b'x' | b'X' => Some(16),
            b'o' | b'O' => Some(8),
            b'b' | b'B' => Some(2),
            _ => None,
        };
        if let Some(radix) = radix {
            return u64::from_str_radix(&s[2..], radix).map_or(f64::NAN, |n| n as f64);
        }
    }
    if s.bytes()
        .all(|b| matches!(b, b'0'..=b'9' | b'+' | b'-' | b'.' | b'e' | b'E'))
    {
        s.parse().unwrap_or(f64::NAN)
    } else {
        f64::NAN
    }
}

pub(crate) fn js_to_number(value: &Value) -> f64 {
    match value {
        Value::Null | Value::Bool(false) => 0.0,
        Value::Bool(true) => 1.0,
        Value::Number(n) => n.as_f64().unwrap_or(f64::NAN),
        Value::String(s) => parse_number(s),
        Value::Array(_) => parse_number(&js_to_string(value)),
        Value::Object(_) => f64::NAN,
    }
}

// Sequence IDs must be actual numbers, never coerced strings.
pub(crate) fn raw_number(value: Option<&Value>) -> f64 {
    value.and_then(Value::as_f64).unwrap_or(f64::NAN)
}

pub(crate) fn safe_seq_i64(value: Option<&Value>) -> Option<i64> {
    let n = value?.as_f64()?;
    (n.abs() <= MAX_SAFE_INTEGER && n.fract() == 0.0).then_some(n as i64)
}

#[derive(Eq, PartialEq, Hash)]
pub(crate) enum JsKey {
    Null,
    Bool(bool),
    Number(u64),
    String(String),
}

impl JsKey {
    pub(crate) fn from_value(value: &Value) -> Option<Self> {
        match value {
            Value::Null => Some(Self::Null),
            Value::Bool(b) => Some(Self::Bool(*b)),
            Value::Number(n) => n
                .as_f64()
                .map(|f| Self::Number(if f == 0.0 { 0 } else { f.to_bits() })),
            Value::String(s) => Some(Self::String(s.clone())),
            _ => None,
        }
    }
}

// Number(undefined) is NaN, while Number(null) is zero.
pub(crate) fn num(value: Option<&Value>) -> f64 {
    value.map_or(f64::NAN, js_to_number)
}

pub(crate) fn num_json(value: f64) -> Value {
    if value.fract() == 0.0 && value.abs() <= MAX_SAFE_INTEGER {
        Value::from(value as i64)
    } else {
        Value::from(value)
    }
}
