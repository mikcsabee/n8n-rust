//! JS parsing and coercion semantics the flows rely on: `Number()` and
//! `String()` over the value ranges LLMs produce.

/// JS `Number(string)` for the value ranges the flows produce (LLM score
/// text, decision `noul` values). Unlike `str::parse`, an unparsable string
/// is `NaN`, not an error, and an empty or whitespace-only string is `0`.
pub fn js_number(text: &str) -> f64 {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return 0.0;
    }
    match trimmed {
        "Infinity" => return f64::INFINITY,
        "-Infinity" => return f64::NEG_INFINITY,
        "NaN" => return f64::NAN,
        _ => {}
    }
    // JS accepts decimal and exponent forms, optionally signed, plus the
    // bare forms Rust's parse rejects: "5.", ".5". Hex (0x10) is unlikely
    // from an LLM and stays NaN here.
    if let Ok(number) = trimmed.parse::<f64>() {
        return number;
    }
    js_number_lenient(trimmed)
}

/// "5." and ".5" forms: Rust's f64 parse rejects them, JS accepts them.
fn js_number_lenient(trimmed: &str) -> f64 {
    let (sign, unsigned) = match trimmed.strip_prefix('-') {
        Some(rest) => (-1.0, rest),
        None => (1.0, trimmed.strip_prefix('+').unwrap_or(trimmed)),
    };
    if unsigned.ends_with('.')
        && let Ok(number) = format!("{unsigned}0").parse::<f64>()
    {
        return sign * number;
    }
    if let Some(stripped) = unsigned.strip_prefix('.')
        && let Ok(number) = format!("0.{stripped}").parse::<f64>()
    {
        return sign * number;
    }
    f64::NAN
}

/// JS `String(number)`: integers print without a decimal point up to 1e21,
/// where the form switches to exponent notation (`1e+21`); `NaN` is
/// `"NaN"`; the infinities are named. Fractional values print in the
/// shortest round-trip form (Rust's `{}` matches JS there).
pub fn js_string(value: f64) -> String {
    if value.is_nan() {
        return "NaN".to_string();
    }
    // JS prints the named infinity; Rust's Display would give "inf".
    if value == f64::INFINITY {
        return "Infinity".to_string();
    }
    if value == f64::NEG_INFINITY {
        return "-Infinity".to_string();
    }
    if value == value.trunc() && value.is_finite() && value.abs() < 1e21 {
        // JS prints integral doubles without ".0" and in full digits up to
        // 1e21; an i64 cast would overflow past 2^63, so format the f64
        // and strip the ".0" Rust appends only when it appears.
        let text = format!("{value}");
        return text.strip_suffix(".0").map(str::to_string).unwrap_or(text);
    }
    if value.is_finite() {
        // >= 1e21 (or tiny < 1e-6): JS switches to exponent notation, and
        // its form is `1e+21`/`1e-7`, not Rust's `1e21`.
        let mantissa = value.abs();
        if mantissa >= 1e21 || (mantissa < 1e-6 && mantissa > 0.0) {
            let text = format!("{value:e}");
            let (number, exponent) = text.split_once('e').expect("exponent form");
            let exponent: i32 = exponent.parse().expect("integer exponent");
            let mantissa = number.trim_end_matches('0').trim_end_matches('.');
            return format!("{mantissa}e{exponent:+}");
        }
    }
    format!("{value}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn js_number_cases() {
        assert_eq!(js_number(""), 0.0);
        assert_eq!(js_number(" 42 "), 42.0);
        assert_eq!(js_number("97.5"), 97.5);
        assert_eq!(js_number("1e2"), 100.0);
        assert!(js_number("abc").is_nan());
        assert!(js_number("0x10").is_nan());
        assert_eq!(js_number("Infinity"), f64::INFINITY);
        assert_eq!(js_number("-Infinity"), f64::NEG_INFINITY);
        assert_eq!(js_number("5."), 5.0);
        assert_eq!(js_number(".5"), 0.5);
        assert_eq!(js_number("-3.25"), -3.25);
    }

    #[test]
    fn js_string_cases() {
        assert_eq!(js_string(22.0), "22");
        assert_eq!(js_string(0.0), "0");
        assert_eq!(js_string(-1.0), "-1");
        assert_eq!(js_string(f64::NAN), "NaN");
        assert_eq!(js_string(f64::INFINITY), "Infinity");
        assert_eq!(js_string(f64::NEG_INFINITY), "-Infinity");
        assert_eq!(js_string(97.5), "97.5");
        assert_eq!(js_string(0.1), "0.1");
    }
}

// -- JsVal: n8n expression values over JSON -----------------------------------

/// A value in the flow's expression space: JSON data, JavaScript's
/// `undefined`, or the **caught read-throw** — what an n8n expression
/// becomes when a member read walks past `undefined`/`null` and the
/// `expr()` wrapper catches the TypeError. A caught throw makes the whole
/// expression `undefined` *without evaluating the operators around it*,
/// which is why it stays distinct from a plain missing property:
/// `$json.a * 2` is `NaN`, but `$('X').item.json.stats.max * 2` is
/// `undefined` (coerced to `null` by the Set node).
#[derive(Debug, Clone, PartialEq)]
pub enum JsVal {
    Undefined,
    ThrowUndefined,
    Json(serde_json::Value),
}

impl JsVal {
    pub fn json(value: serde_json::Value) -> Self {
        JsVal::Json(value)
    }

    pub fn undefined() -> Self {
        JsVal::Undefined
    }

    /// `null`, `undefined` and a caught throw are all "absent" for the
    /// flows' checks.
    pub fn is_absent(&self) -> bool {
        matches!(
            self,
            JsVal::Undefined | JsVal::ThrowUndefined | JsVal::Json(serde_json::Value::Null)
        )
    }

    /// Whether this value is a caught throw (the operators skip
    /// themselves and hand it up).
    pub fn is_throw(&self) -> bool {
        matches!(self, JsVal::ThrowUndefined)
    }

    /// A path read. A missing key on an object/array gives `Undefined`
    /// (JS's no-throw absent property); a read **on** undefined/null —
    /// including walking past a missing key with segments left — is the
    /// caught throw, because n8n's member read throws there and `expr()`
    /// turns the whole expression `undefined`.
    pub fn path(&self, keys: &[&str]) -> JsVal {
        let mut current = self.clone();
        for key in keys {
            current = match current {
                JsVal::Json(serde_json::Value::Object(map)) => match map.get(*key) {
                    Some(value) => JsVal::Json(value.clone()),
                    None => JsVal::Undefined,
                },
                JsVal::Json(serde_json::Value::Array(items)) => match key.parse::<usize>() {
                    Ok(index) if index < items.len() => JsVal::Json(items[index].clone()),
                    _ => JsVal::Undefined,
                },
                // Reading anything on undefined, null or a caught throw
                // throws — the expr() wrapper's catch.
                _ => JsVal::ThrowUndefined,
            };
        }
        current
    }

    /// JS `Number(x)`. A caught throw reads as NaN only as a fallback —
    /// the operators short-circuit before reaching here.
    pub fn to_number(&self) -> f64 {
        match self {
            JsVal::Undefined | JsVal::ThrowUndefined => f64::NAN,
            JsVal::Json(value) => json_to_number(value),
        }
    }

    /// JS `String(x)`.
    pub fn to_js_string(&self) -> String {
        match self {
            JsVal::Undefined | JsVal::ThrowUndefined => "undefined".to_string(),
            JsVal::Json(value) => json_to_string(value),
        }
    }

    /// JS truthiness: `false`, `0`, `-0`, `NaN`, `""`, `null`, `undefined`.
    pub fn truthy(&self) -> bool {
        match self {
            JsVal::Undefined | JsVal::ThrowUndefined => false,
            JsVal::Json(value) => match value {
                serde_json::Value::Null => false,
                serde_json::Value::Bool(b) => *b,
                serde_json::Value::Number(n) => n.as_f64().unwrap_or(f64::NAN) != 0.0,
                serde_json::Value::String(s) => !s.is_empty(),
                serde_json::Value::Array(_) | serde_json::Value::Object(_) => true,
            },
        }
    }

    /// The JSON form of this value: `undefined` and a caught throw become
    /// `null` (the Set node coerces both to `null`, the NaN and infinity
    /// markers keep their marker objects).
    pub fn into_json(self) -> serde_json::Value {
        match self {
            JsVal::Undefined | JsVal::ThrowUndefined => serde_json::Value::Null,
            JsVal::Json(value) => value,
        }
    }

    /// The JSON form keeping `undefined` (and a caught throw) distinct:
    /// the undefined marker object, which number comparisons read as NaN
    /// and existence checks read as absent. The filter conditions need
    /// this — n8n compares `undefined < 0.65` as false but
    /// `null < 0.65` as true, so the null-collapsing [`Self::into_json`]
    /// would drift.
    pub fn into_json_strict(self) -> serde_json::Value {
        match self {
            JsVal::Undefined | JsVal::ThrowUndefined => {
                serde_json::json!({ "$undefined": true })
            }
            JsVal::Json(value) => value,
        }
    }

    /// A numeric JsVal, integral values as integers (JS prints 100, not
    /// 100.0). NaN and the infinities have no JSON number; they ride as
    /// marker objects every consumer decodes.
    pub fn number(value: f64) -> JsVal {
        if value.is_nan() {
            return JsVal::json(NAN_MARKER.clone());
        }
        if value == f64::INFINITY {
            return JsVal::json(serde_json::json!({ "$inf": 1 }));
        }
        if value == f64::NEG_INFINITY {
            return JsVal::json(serde_json::json!({ "$inf": -1 }));
        }
        if value.fract() == 0.0 && value.is_finite() && value.abs() < 9.007199254740992e15 {
            // Integral doubles within the exact-f64 integer range become
            // JSON integers; above that the f64 form (printed without ".0")
            // is the faithful JSON number.
            return JsVal::json(serde_json::Value::from(value as i64));
        }
        match serde_json::Number::from_f64(value) {
            Some(number) => JsVal::json(serde_json::Value::Number(number)),
            None => JsVal::Undefined,
        }
    }
}

/// NaN's JSON marker: the flows compare and stringify NaN, so it rides as
/// this object and `json_to_number`/`json_to_string` decode it.
pub static NAN_MARKER: std::sync::LazyLock<serde_json::Value> =
    std::sync::LazyLock::new(|| serde_json::json!({ "$nan": true }));

/// `undefined`'s JSON marker, where the distinction from `null` matters
/// (the filter conditions): number comparisons read it as NaN, existence
/// checks as absent, `String()` as "undefined".
pub static UNDEFINED_MARKER: std::sync::LazyLock<serde_json::Value> =
    std::sync::LazyLock::new(|| serde_json::json!({ "$undefined": true }));

/// JS `Number(json)`: strings parse (empty/whitespace is 0, unparsable is
/// NaN), booleans are 0/1, null is 0, arrays convert their single element
/// (empty is 0), objects are NaN.
pub fn json_to_number(value: &serde_json::Value) -> f64 {
    fn marker(value: &serde_json::Value, key: &str, expect: i64) -> bool {
        value.as_object().is_some_and(|map| {
            map.len() == 1 && map.get(key).and_then(serde_json::Value::as_i64) == Some(expect)
        })
    }
    match value {
        serde_json::Value::Null => 0.0,
        serde_json::Value::Bool(b) => {
            if *b {
                1.0
            } else {
                0.0
            }
        }
        serde_json::Value::Number(n) => n.as_f64().unwrap_or(f64::NAN),
        serde_json::Value::String(s) => js_number(s),
        serde_json::Value::Array(items) => match items.len() {
            0 => 0.0,
            1 => json_to_number(&items[0]),
            _ => f64::NAN,
        },
        serde_json::Value::Object(_) => {
            if *value == *NAN_MARKER || *value == *UNDEFINED_MARKER {
                f64::NAN
            } else if marker(value, "$inf", 1) {
                f64::INFINITY
            } else if marker(value, "$inf", -1) {
                f64::NEG_INFINITY
            } else {
                f64::NAN
            }
        }
    }
}

/// JS `String(json)`: numbers through `js_string`, arrays join with ",",
/// objects are "[object Object]".
pub fn json_to_string(value: &serde_json::Value) -> String {
    fn marker(value: &serde_json::Value, key: &str, expect: i64) -> bool {
        value.as_object().is_some_and(|map| {
            map.len() == 1 && map.get(key).and_then(serde_json::Value::as_i64) == Some(expect)
        })
    }
    match value {
        serde_json::Value::Null => "null".to_string(),
        serde_json::Value::Bool(b) => b.to_string(),
        serde_json::Value::Number(n) => js_string(n.as_f64().unwrap_or(f64::NAN)),
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Array(items) => items
            .iter()
            .map(|item| match item {
                serde_json::Value::Null => String::new(),
                other => json_to_string(other),
            })
            .collect::<Vec<_>>()
            .join(","),
        serde_json::Value::Object(_) => {
            if *value == *NAN_MARKER {
                "NaN".to_string()
            } else if *value == *UNDEFINED_MARKER {
                "undefined".to_string()
            } else if marker(value, "$inf", 1) {
                "Infinity".to_string()
            } else if marker(value, "$inf", -1) {
                "-Infinity".to_string()
            } else {
                "[object Object]".to_string()
            }
        }
    }
}

// -- Operators -----------------------------------------------------------------

/// JS `+`: string concat when either side's ToPrimitive is a string (a
/// string, an array, or an object — their valueOf is the wrapper, so the
/// string form wins), else numeric addition.
pub fn add(left: &JsVal, right: &JsVal) -> JsVal {
    if left.is_throw() || right.is_throw() {
        return JsVal::ThrowUndefined;
    }
    let primitive_is_string = |v: &JsVal| {
        matches!(
            v,
            JsVal::Json(serde_json::Value::String(_))
                | JsVal::Json(serde_json::Value::Array(_))
                | JsVal::Json(serde_json::Value::Object(_))
        )
    };
    if primitive_is_string(left) || primitive_is_string(right) {
        return JsVal::json(serde_json::Value::String(format!(
            "{}{}",
            left.to_js_string(),
            right.to_js_string()
        )));
    }
    JsVal::number(left.to_number() + right.to_number())
}

/// JS `-`, `*`, `/`, `%` — always numeric.
pub fn arithmetic(op: &str, left: &JsVal, right: &JsVal) -> JsVal {
    if left.is_throw() || right.is_throw() {
        return JsVal::ThrowUndefined;
    }
    let (l, r) = (left.to_number(), right.to_number());
    let out = match op {
        "-" => l - r,
        "*" => l * r,
        "/" => l / r,
        "%" => {
            if r == 0.0 {
                f64::NAN
            } else {
                // JS keeps the dividend's sign, like fmod.
                l % r
            }
        }
        _ => f64::NAN,
    };
    JsVal::number(out)
}

/// JS `===` / `!==`: same type, same value; NaN is not equal to itself and
/// two objects compare by identity (never equal across distinct parses).
pub fn strict_eq(left: &JsVal, right: &JsVal) -> bool {
    if matches!(left, JsVal::Json(serde_json::Value::Object(_)))
        && matches!(right, JsVal::Json(serde_json::Value::Object(_)))
    {
        return false;
    }
    match (left, right) {
        (JsVal::Undefined | JsVal::ThrowUndefined, JsVal::Undefined | JsVal::ThrowUndefined) => {
            true
        }
        (JsVal::Json(l), JsVal::Json(r)) => json_strict_eq(l, r),
        _ => false,
    }
}

fn json_strict_eq(left: &serde_json::Value, right: &serde_json::Value) -> bool {
    // NaN (the marker) is never equal to itself; the infinities are.
    if *left == *NAN_MARKER || *right == *NAN_MARKER {
        return false;
    }
    match (left, right) {
        (serde_json::Value::Number(l), serde_json::Value::Number(r)) => l.as_f64() == r.as_f64(),
        _ => left == right,
    }
}

/// JS `==` for the shapes the flows compare: null/undefined equal each
/// other, numbers and numeric strings coerce, boolean sides go numeric,
/// everything else is strict.
pub fn loose_eq(left: &JsVal, right: &JsVal) -> bool {
    let nullish = |v: &JsVal| {
        matches!(
            v,
            JsVal::Undefined | JsVal::ThrowUndefined | JsVal::Json(serde_json::Value::Null)
        )
    };
    if nullish(left) && nullish(right) {
        return true;
    }
    let number_side = |v: &JsVal| matches!(v, JsVal::Json(serde_json::Value::Number(_)));
    let string_side = |v: &JsVal| matches!(v, JsVal::Json(serde_json::Value::String(_)));
    if (number_side(left) && string_side(right)) || (string_side(left) && number_side(right)) {
        return left.to_number() == right.to_number();
    }
    let boolean_side = |v: &JsVal| matches!(v, JsVal::Json(serde_json::Value::Bool(_)));
    if boolean_side(left) || boolean_side(right) {
        return left.to_number() == right.to_number();
    }
    // Two objects compare by identity in JS — never equal unless the same
    // reference. Parsed literals are distinct references.
    if matches!(left, JsVal::Json(serde_json::Value::Object(_)))
        && matches!(right, JsVal::Json(serde_json::Value::Object(_)))
    {
        return false;
    }
    match (left, right) {
        (JsVal::Json(l), JsVal::Json(r)) => json_strict_eq(l, r),
        _ => false,
    }
}

/// JS comparison, all operators: `===`/`!==`/`==`/`!=` through the
/// equality rules, `<`/`>`/`<=`/`>=` relationally (two strings lexically,
/// everything else numerically; NaN compares false against everything).
/// A caught throw on either side skips the comparison — the whole
/// expression is undefined, like n8n's `expr()` catch.
pub fn compare(op: &str, left: &JsVal, right: &JsVal) -> JsVal {
    if left.is_throw() || right.is_throw() {
        return JsVal::ThrowUndefined;
    }
    let boolean = |value: bool| JsVal::json(serde_json::Value::Bool(value));
    match op {
        "===" => return boolean(strict_eq(left, right)),
        "!==" => return boolean(!strict_eq(left, right)),
        "==" => return boolean(loose_eq(left, right)),
        "!=" => return boolean(!loose_eq(left, right)),
        _ => {}
    }
    let string_of = |v: &JsVal| matches!(v, JsVal::Json(serde_json::Value::String(_)));
    let out = if string_of(left) && string_of(right) {
        let (l, r) = (left.to_js_string(), right.to_js_string());
        match op {
            "<" => l < r,
            ">" => l > r,
            "<=" => l <= r,
            ">=" => l >= r,
            _ => false,
        }
    } else {
        let (l, r) = (left.to_number(), right.to_number());
        match op {
            "<" => l < r,
            ">" => l > r,
            "<=" => l <= r,
            ">=" => l >= r,
            _ => false,
        }
    };
    JsVal::json(serde_json::Value::Bool(out))
}

/// JS `??`: the right side when the left is null or undefined.
pub fn nullish_or(left: &JsVal, right: &JsVal) -> JsVal {
    // A caught throw on either side is the throw — `??` does not catch.
    if left.is_throw() {
        return JsVal::ThrowUndefined;
    }
    if left.is_absent() {
        if right.is_throw() {
            return JsVal::ThrowUndefined;
        }
        right.clone()
    } else {
        left.clone()
    }
}

/// JS `!`.
pub fn not(value: &JsVal) -> JsVal {
    if value.is_throw() {
        return JsVal::ThrowUndefined;
    }
    JsVal::json(serde_json::Value::Bool(!value.truthy()))
}

// -- Globals -------------------------------------------------------------------

/// JS `JSON.stringify`: key order kept (preserve_order), `undefined` values
/// inside objects are dropped, NaN and the infinities serialize as null.
pub fn stringify(value: &JsVal) -> JsVal {
    let JsVal::Json(value) = value else {
        return JsVal::Undefined;
    };
    match stringify_value(value) {
        Some(text) => JsVal::json(serde_json::Value::String(text)),
        None => JsVal::Undefined,
    }
}

fn stringify_value(value: &serde_json::Value) -> Option<String> {
    match value {
        serde_json::Value::Null => Some("null".to_string()),
        serde_json::Value::Bool(b) => Some(b.to_string()),
        // JS stringify: -0 prints as "0", integers without a decimal point.
        serde_json::Value::Number(n) => match n.as_f64() {
            Some(0.0) => Some("0".to_string()),
            Some(f) => Some(js_string(f)),
            None => Some(n.to_string()),
        },
        serde_json::Value::String(s) => Some(serde_json::to_string(s).expect("string serializes")),
        serde_json::Value::Array(items) => {
            let parts: Vec<String> = items
                .iter()
                .map(|item| stringify_value(item).unwrap_or_else(|| "null".to_string()))
                .collect();
            Some(format!("[{}]", parts.join(",")))
        }
        serde_json::Value::Object(map) => {
            let mut parts = Vec::new();
            for (key, value) in map {
                if let Some(text) = stringify_value(value) {
                    parts.push(format!(
                        "{}:{}",
                        serde_json::to_string(key).expect("key serializes"),
                        text
                    ));
                }
            }
            Some(format!("{{{}}}", parts.join(",")))
        }
    }
}

/// JS `JSON.parse`: invalid JSON is an error the caller handles (the
/// try/catch idiom or the node error).
pub fn parse(text: &JsVal) -> Result<JsVal, String> {
    if text.is_throw() {
        return Ok(JsVal::ThrowUndefined);
    }
    let parsed: serde_json::Value = match text {
        JsVal::Json(value @ serde_json::Value::String(_)) => {
            serde_json::from_str(value.as_str().expect("checked")).map_err(|e| e.to_string())?
        }
        JsVal::Json(value) => value.clone(),
        JsVal::Undefined => return Err("undefined is not valid JSON".to_string()),
        JsVal::ThrowUndefined => return Ok(JsVal::ThrowUndefined),
    };
    Ok(JsVal::Json(parsed))
}

/// JS `Object.keys(x)` / `Object.values(x)`: non-objects give an empty
/// array, like `Object.keys(3)`.
pub fn object_keys(value: &JsVal) -> JsVal {
    if value.is_throw() {
        return JsVal::ThrowUndefined;
    }
    let JsVal::Json(serde_json::Value::Object(map)) = value else {
        return JsVal::json(serde_json::Value::Array(Vec::new()));
    };
    JsVal::json(serde_json::Value::Array(
        map.keys()
            .map(|k| serde_json::Value::String(k.clone()))
            .collect(),
    ))
}

pub fn object_values(value: &JsVal) -> JsVal {
    if value.is_throw() {
        return JsVal::ThrowUndefined;
    }
    let JsVal::Json(serde_json::Value::Object(map)) = value else {
        return JsVal::json(serde_json::Value::Array(Vec::new()));
    };
    JsVal::json(serde_json::Value::Array(map.values().cloned().collect()))
}

/// JS `.length`: strings count UTF-16 code units, arrays their items;
/// anything else is `Undefined`.
pub fn length(value: &JsVal) -> JsVal {
    if value.is_throw() {
        return JsVal::ThrowUndefined;
    }
    match value {
        JsVal::Json(serde_json::Value::String(s)) => {
            JsVal::json(serde_json::Value::from(s.encode_utf16().count()))
        }
        JsVal::Json(serde_json::Value::Array(items)) => {
            JsVal::json(serde_json::Value::from(items.len()))
        }
        _ => JsVal::Undefined,
    }
}

/// `({ ...item, [key]: value })`: a shallow object spread plus one field.
/// The item must be an object; anything else becomes a fresh object with
/// just the field, mirroring what the crypto node's spread produces on
/// odd inputs.
pub fn with_field(
    item: &serde_json::Value,
    key: &str,
    value: serde_json::Value,
) -> serde_json::Value {
    let mut out = match item {
        serde_json::Value::Object(map) => map.clone(),
        _ => serde_json::Map::new(),
    };
    out.insert(key.to_string(), value);
    serde_json::Value::Object(out)
}

/// JS `parseInt(x, 10)`: leading integer parse, NaN on no digits.
pub fn parse_int(value: &JsVal) -> f64 {
    if value.is_throw() {
        return f64::NAN;
    }
    let text = value.to_js_string();
    parse_leading(&text, |c| c.is_ascii_digit())
}

/// JS `parseFloat(x)`: leading number parse, NaN on no digits.
pub fn parse_float(value: &JsVal) -> f64 {
    if value.is_throw() {
        return f64::NAN;
    }
    let text = value.to_js_string();
    parse_leading(&text, |c| {
        c.is_ascii_digit() || c == '.' || c == 'e' || c == 'E' || c == '+' || c == '-'
    })
}

/// The longest leading run of `accepted` characters, parsed as a number;
/// NaN when there is none. "5." and ".5" are valid JS forms Rust's parse
/// rejects, so they are extended before parsing.
fn parse_leading(text: &str, accepted: impl Fn(char) -> bool) -> f64 {
    let trimmed = text.trim_start();
    let mut end = 0;
    for (index, ch) in trimmed.char_indices() {
        if !accepted(ch) {
            break;
        }
        end = index + ch.len_utf8();
    }
    let run = &trimmed[..end];
    for len in (1..=run.len()).rev() {
        // Walk back to a char boundary.
        if !run.is_char_boundary(len) {
            continue;
        }
        let prefix = &run[..len];
        let candidate = if prefix.ends_with('.') {
            format!("{prefix}0")
        } else if prefix.starts_with('.') {
            format!("0{prefix}")
        } else {
            prefix.to_string()
        };
        if let Ok(number) = candidate.parse::<f64>() {
            return number;
        }
    }
    f64::NAN
}

/// The allow-listed global calls (`Number`, `String`, `Boolean`,
/// `parseInt`, `parseFloat`, `isNaN`, `isFinite`), one entry point so a
/// caught throw skips the call the way n8n's `expr()` catch does.
pub fn global_call(name: &str, args: &[JsVal]) -> JsVal {
    if args.iter().any(JsVal::is_throw) {
        return JsVal::ThrowUndefined;
    }
    let first = args.first().cloned().unwrap_or(JsVal::Undefined);
    match name {
        "Number" => JsVal::number(first.to_number()),
        "String" => JsVal::json(serde_json::Value::String(first.to_js_string())),
        "Boolean" => JsVal::json(serde_json::Value::Bool(first.truthy())),
        "parseInt" => JsVal::number(parse_int(&first)),
        "parseFloat" => JsVal::number(parse_float(&first)),
        "isNaN" => JsVal::json(serde_json::Value::Bool(first.to_number().is_nan())),
        "isFinite" => JsVal::json(serde_json::Value::Bool(first.to_number().is_finite())),
        other => JsVal::json(serde_json::Value::String(other.to_string())),
    }
}

/// n8n's `tmpl(parts)`: the parts joined with "" — `null` and `undefined`
/// become the empty string, everything else its `String()` form.
pub fn tmpl(parts: &[JsVal]) -> String {
    parts
        .iter()
        .map(|part| match part {
            // JS Array#join blanks null and undefined — a caught throw's
            // undefined included.
            JsVal::Undefined | JsVal::ThrowUndefined | JsVal::Json(serde_json::Value::Null) => {
                String::new()
            }
            other => other.to_js_string(),
        })
        .collect()
}

/// JS `Math` for the ops the flows use. `round` is JS's half-up
/// (`Math.round(-2.5) == -2`), unlike Rust's half-away-from-zero.
pub fn math(op: &str, args: &[JsVal]) -> JsVal {
    if args.iter().any(JsVal::is_throw) {
        return JsVal::ThrowUndefined;
    }
    let first = args.first().map(JsVal::to_number).unwrap_or(f64::NAN);
    let out = match op {
        "round" => (first + 0.5).floor(),
        "floor" => first.floor(),
        "ceil" => first.ceil(),
        "abs" => first.abs(),
        "min" => args
            .iter()
            .map(JsVal::to_number)
            .fold(f64::INFINITY, f64::min),
        "max" => args
            .iter()
            .map(JsVal::to_number)
            .fold(f64::NEG_INFINITY, f64::max),
        _ => f64::NAN,
    };
    JsVal::number(out)
}
