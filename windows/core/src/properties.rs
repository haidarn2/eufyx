//! Raw cloud params (`param_type` → `param_value` string) → named primitive properties, exactly as the SDK's
//! `Device.applyParams` + the web server's `primitiveProps` produce them (Kotlin `Properties.kt`).

use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::sync::OnceLock;

use crate::api::PropValue;
use crate::json as j;
use crate::param_tables::{DICTIONARY, MODELS};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum ParamType { Bool, Number, Str }

/// Value decoders of the SDK's capability members that are not a plain type coercion.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Decode { None, NightVision, Charging, PowerSource, Locked, RadarWd }

pub(crate) struct ParamDef { pub name: &'static str, pub ty: ParamType, pub encoding: Option<&'static str> }
pub(crate) struct Alias { pub param_type: i32, pub invert: bool }
pub(crate) struct PropSpec {
    pub name: &'static str,
    pub param_type: i32,
    pub ty: ParamType,
    pub invert: bool,
    pub aliases: &'static [Alias],
    pub decode: Decode,
    pub raw: bool,
    #[allow(dead_code)]
    pub writable: bool,
}

pub(crate) struct ModelSpecsDef {
    pub model: &'static str,
    pub codec: &'static str,
    pub capabilities: &'static [&'static str],
    pub withheld: &'static [i32],
    pub specs: &'static [PropSpec],
}

impl ModelSpecsDef {
    /// param id → (spec, inversion) for the primary param and every read alias; first claim wins (SDK `resolveInto`).
    pub fn by_param(&'static self) -> &'static HashMap<i32, (&'static PropSpec, bool)> {
        static CACHE: OnceLock<Vec<HashMap<i32, (&'static PropSpec, bool)>>> = OnceLock::new();
        let all = CACHE.get_or_init(|| MODELS.iter().map(|m| {
            let mut map = HashMap::new();
            for p in m.specs {
                map.entry(p.param_type).or_insert((p, p.invert));
                for a in p.aliases { map.entry(a.param_type).or_insert((p, a.invert)); }
            }
            map
        }).collect());
        let idx = MODELS.iter().position(|m| std::ptr::eq(m, self)).unwrap();
        &all[idx]
    }
}

pub(crate) fn specs_for(model: &str) -> Option<&'static ModelSpecsDef> {
    let m = model.trim().to_uppercase();
    MODELS.iter().find(|s| s.model == m)
}

pub(crate) fn dictionary(id: i32) -> Option<&'static ParamDef> {
    DICTIONARY.binary_search_by_key(&id, |(k, _)| *k).ok().map(|i| &DICTIONARY[i].1)
}

pub(crate) fn resolve(model: &str, params: &BTreeMap<i32, String>) -> BTreeMap<String, PropValue> {
    let specs = specs_for(model);
    let by = specs.map(|s| s.by_param());
    let mut out = BTreeMap::new();
    for (&pt, raw) in params { // JS iterates integer keys ascending; BTreeMap does too
        let hit = by.and_then(|b| b.get(&pt)).copied();
        let def = if specs.map(|s| s.withheld.contains(&pt)).unwrap_or(false) { None } else { dictionary(pt) };
        let Some(name) = hit.map(|h| h.0.name).or(def.map(|d| d.name)) else { continue };
        let value: Option<PropValue> = if let Some(enc) = def.and_then(|d| d.encoding) {
            decode_encoded(raw, enc)
        } else if let Some((spec, inv)) = hit {
            Some(coerce(spec, raw, inv))
        } else {
            Some(coerce_by_type(def.unwrap().ty, raw))
        };
        match value {
            Some(v) => { out.insert(name.to_string(), v); }
            None => { out.remove(name); } // a structured value replaced an earlier primitive under the same name
        }
    }
    out
}

/// A JSON-encoded param: its primitive value, or None when it decodes to an object/array.
fn decode_encoded(raw: &str, encoding: &str) -> Option<PropValue> {
    let text = if encoding == "base64+json" { crate::bytes::b64_decode(raw).map(|b| String::from_utf8_lossy(&b).into_owned()) } else { Some(raw.to_string()) };
    match text.as_deref().and_then(j::parse) {
        Some(Value::Object(_)) | Some(Value::Array(_)) => None,
        Some(v) => Some(prim(&v)),
        None => Some(PropValue::Str(raw.to_string())),
    }
}

fn prim(v: &Value) -> PropValue {
    match v {
        Value::Null => PropValue::Null,
        Value::Bool(b) => PropValue::Bool(*b),
        Value::Number(n) => n.as_i64().map(PropValue::Int).unwrap_or_else(|| num(n.as_f64().unwrap_or(f64::NAN))),
        Value::String(s) => PropValue::Str(s.clone()),
        other => PropValue::Str(other.to_string()),
    }
}

/// JS `Number(raw)`: "" is 0, junk is NaN (None here).
pub(crate) fn js_number(raw: &str) -> Option<f64> {
    let t = raw.trim();
    if t.is_empty() { return Some(0.0); }
    if t == "true" { return None; }
    t.parse::<f64>().ok().filter(|f| f.is_finite())
}

pub(crate) fn num(d: f64) -> PropValue {
    if d.is_finite() && d == d.round() && d.abs() < 9e15 { PropValue::Int(d as i64) } else { PropValue::Float(d) }
}

pub(crate) fn coerce_by_type(ty: ParamType, raw: &str) -> PropValue {
    match ty {
        ParamType::Bool => PropValue::Bool(raw == "1" || raw == "true"),
        ParamType::Number => js_number(raw).map(num).unwrap_or_else(|| PropValue::Str(raw.to_string())),
        ParamType::Str => PropValue::Str(raw.to_string()),
    }
}

fn coerce(spec: &PropSpec, raw: &str, invert: bool) -> PropValue {
    match spec.decode {
        Decode::NightVision => return if raw == "true" { PropValue::Int(1) } else if raw == "false" { PropValue::Int(0) } else {
            raw.trim().parse::<f64>().map(num).unwrap_or(PropValue::Float(f64::NAN))
        },
        Decode::Charging => return PropValue::Bool(js_number(raw).map(|n| n != 0.0 && n != 2.0).unwrap_or(true)),
        Decode::PowerSource => {
            if raw.trim().starts_with('{') {
                return j::parse(raw).and_then(|v| j::d(v.get("power_source"))).map(num).unwrap_or_else(|| PropValue::Str(raw.to_string()));
            }
            return js_number(raw).map(num).unwrap_or_else(|| PropValue::Str(raw.to_string()));
        }
        Decode::Locked => return PropValue::Bool(raw.trim() == "4"),
        Decode::RadarWd => {
            if raw.is_empty() { return PropValue::Null; }
            let s = raw.trim();
            if s.starts_with('{') {
                return j::parse(s).and_then(|v| v.get("radar_wd_switch").cloned()).map(|v| match &v {
                    Value::Bool(b) => PropValue::Bool(*b),
                    Value::Number(n) => PropValue::Bool(n.as_f64().unwrap_or(0.0) != 0.0),
                    Value::String(x) => PropValue::Bool(x == "1" || x == "true"),
                    _ => PropValue::Bool(false),
                }).unwrap_or(PropValue::Null);
            }
            return PropValue::Bool(s == "1" || s == "true");
        }
        Decode::None => {}
    }
    if spec.raw && spec.ty == ParamType::Bool && !matches!(raw, "0" | "1" | "true" | "false") { return PropValue::Str(raw.to_string()); }
    let v = coerce_by_type(spec.ty, raw);
    if spec.ty == ParamType::Bool && invert { if let PropValue::Bool(b) = v { return PropValue::Bool(!b); } }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn untested_models_from_the_sdk() {
        // Pan/tilt where the SDK grants it, the S4's dual lens nowhere else.
        for m in ["T8416", "T8410", "T8411", "T8417", "T8423", "T8425", "T8170", "T8171"] {
            assert!(specs_for(m).unwrap().capabilities.contains(&"ptz"), "{m}");
        }
        for m in ["T8161", "T8162", "T8400", "T8424", "T8210", "T8214"] {
            let s = specs_for(m).unwrap();
            assert_eq!(s.codec, "camera", "{m}");
            assert!(s.capabilities.contains(&"video") && !s.capabilities.contains(&"ptz"), "{m}");
        }
        assert_eq!(specs_for("T8010").map(|s| s.codec), Some("station"));
        // An indoor camera reports "camera off" as 1035 (a disable bit) or 2001 (an enable bit).
        let p: BTreeMap<i32, String> = [(1035, "0".to_string())].into_iter().collect();
        assert_eq!(resolve("T8416", &p).get("enabled"), Some(&PropValue::Bool(true)));
        let p: BTreeMap<i32, String> = [(2001, "0".to_string())].into_iter().collect();
        assert_eq!(resolve("T8416", &p).get("enabled"), Some(&PropValue::Bool(false)));
    }

    #[test]
    fn tables_load() {
        assert!(specs_for("t8172").is_some());
        assert_eq!(specs_for("T8030").map(|s| s.codec), Some("station"));
        assert_eq!(dictionary(1101).unwrap().name, "battery");
        let mut p = BTreeMap::new();
        p.insert(1101, "87".to_string());
        p.insert(1142, "-60".to_string());
        let props = resolve("T8160", &p);
        assert_eq!(props.get("battery"), Some(&PropValue::Int(87)));
        assert_eq!(props.get("wifiRssi"), Some(&PropValue::Int(-60)));
    }
}
