//! serde_json tree helpers matching the Kotlin `Json.kt` accessors (`.str`, `.long`, `.int`, `.double`, `.bool`).
//! Objects keep insertion order (`preserve_order`), as the wire payloads did in Kotlin.

use serde_json::Value;

pub(crate) use serde_json::json;

/// `.str`: any primitive's content (numbers and booleans as text); null for null, objects and arrays.
pub(crate) fn s(v: Option<&Value>) -> Option<String> {
    match v? {
        Value::String(x) => Some(x.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

/// Borrowed string (only real JSON strings).
pub(crate) fn sr(v: Option<&Value>) -> Option<&str> { v?.as_str() }

/// `.long`: a number, or a numeric string.
pub(crate) fn l(v: Option<&Value>) -> Option<i64> {
    match v? {
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)),
        Value::String(x) => x.trim().parse::<f64>().ok().filter(|f| f.is_finite()).map(|f| f as i64),
        _ => None,
    }
}

pub(crate) fn i(v: Option<&Value>) -> Option<i32> { l(v).map(|x| x as i32) }

pub(crate) fn d(v: Option<&Value>) -> Option<f64> {
    match v? {
        Value::Number(n) => n.as_f64(),
        Value::String(x) => x.trim().parse::<f64>().ok(),
        _ => None,
    }
}

pub(crate) fn b(v: Option<&Value>) -> Option<bool> {
    match v? {
        Value::Bool(b) => Some(*b),
        Value::String(x) if x == "true" => Some(true),
        Value::String(x) if x == "false" => Some(false),
        _ => None,
    }
}

pub(crate) fn arr(v: Option<&Value>) -> Option<&Vec<Value>> { v?.as_array() }

/// `toPlain().toString()` for an id-like value: strings as is, whole numbers without a fraction.
pub(crate) fn plain_text(v: Option<&Value>) -> Option<String> {
    match v? {
        Value::Null => None,
        Value::String(x) => Some(x.clone()),
        Value::Number(n) => Some(if let Some(i) = n.as_i64() { i.to_string() } else if let Some(f) = n.as_f64() {
            if f.fract() == 0.0 && f.abs() < 9e15 { (f as i64).to_string() } else { f.to_string() }
        } else { n.to_string() }),
        Value::Bool(b) => Some(b.to_string()),
        other => Some(other.to_string()),
    }
}

pub(crate) fn parse(s: &str) -> Option<Value> { serde_json::from_str(s).ok() }

/// Path lookup: `get(v, &["a", "b"])`.
pub(crate) fn path<'a>(v: &'a Value, keys: &[&str]) -> Option<&'a Value> {
    let mut cur = v;
    for k in keys { cur = cur.get(*k)?; }
    Some(cur)
}
