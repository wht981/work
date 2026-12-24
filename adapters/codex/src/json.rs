//! Minimal JSON model, parser and writer. Std-only: this crate must not add
//! dependencies, so the protocol codec cannot use serde. Integer numbers
//! only; non-integer numbers are rejected on parse (the simulated protocol
//! never produces them).

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    Int(i64),
    Str(String),
    Arr(Vec<Value>),
    Obj(Vec<(String, Value)>),
}

impl Value {
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Value::Obj(entries) => entries.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(s) => Some(s),
            _ => None,
        }
    }
    pub fn as_int(&self) -> Option<i64> {
        match self {
            Value::Int(n) => Some(*n),
            _ => None,
        }
    }
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Value::Bool(b) => Some(*b),
            _ => None,
        }
    }
    pub fn keys(&self) -> Vec<&str> {
        match self {
            Value::Obj(entries) => entries.iter().map(|(k, _)| k.as_str()).collect(),
            _ => Vec::new(),
        }
    }
}

impl From<&str> for Value {
    fn from(s: &str) -> Self {
        Value::Str(s.to_string())
    }
}
impl From<String> for Value {
    fn from(s: String) -> Self {
        Value::Str(s)
    }
}
impl From<bool> for Value {
    fn from(b: bool) -> Self {
        Value::Bool(b)
    }
}
impl From<i64> for Value {
    fn from(n: i64) -> Self {
        Value::Int(n)
    }
}
impl From<Vec<(&str, Value)>> for Value {
    fn from(entries: Vec<(&str, Value)>) -> Self {
        Value::Obj(entries.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParseError {
    pub offset: usize,
    pub reason: &'static str,
}

pub fn parse(input: &str) -> Result<Value, ParseError> {
    let mut p = Parser {
        bytes: input.as_bytes(),
        pos: 0,
    };
    p.ws();
    let value = p.value()?;
    p.ws();
    if p.pos != p.bytes.len() {
        return Err(p.err("trailing bytes"));
    }
    Ok(value)
}

pub fn write(value: &Value) -> String {
    let mut out = String::new();
    emit(value, &mut out);
    out
}

fn emit(value: &Value, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(true) => out.push_str("true"),
        Value::Bool(false) => out.push_str("false"),
        Value::Int(n) => out.push_str(&n.to_string()),
        Value::Str(s) => emit_str(s, out),
        Value::Arr(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                emit(item, out);
            }
            out.push(']');
        }
        Value::Obj(entries) => {
            out.push('{');
            for (i, (k, v)) in entries.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                emit_str(k, out);
                out.push(':');
                emit(v, out);
            }
            out.push('}');
        }
    }
}

fn emit_str(s: &str, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

struct Parser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Parser<'a> {
    fn err(&self, reason: &'static str) -> ParseError {
        ParseError {
            offset: self.pos,
            reason,
        }
    }
    fn ws(&mut self) {
        while matches!(self.bytes.get(self.pos), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.pos += 1;
        }
    }
    fn expect(&mut self, b: u8) -> Result<(), ParseError> {
        if self.bytes.get(self.pos) == Some(&b) {
            self.pos += 1;
            Ok(())
        } else {
            Err(self.err("unexpected byte"))
        }
    }
    fn value(&mut self) -> Result<Value, ParseError> {
        match self.bytes.get(self.pos) {
            Some(b'{') => self.object(),
            Some(b'[') => self.array(),
            Some(b'"') => Ok(Value::Str(self.string()?)),
            Some(b't') => self.keyword("true", Value::Bool(true)),
            Some(b'f') => self.keyword("false", Value::Bool(false)),
            Some(b'n') => self.keyword("null", Value::Null),
            Some(b'-' | b'0'..=b'9') => self.number(),
            _ => Err(self.err("unexpected byte")),
        }
    }
    fn keyword(&mut self, word: &str, value: Value) -> Result<Value, ParseError> {
        if self.bytes.len() >= self.pos + word.len() && &self.bytes[self.pos..self.pos + word.len()] == word.as_bytes() {
            self.pos += word.len();
            Ok(value)
        } else {
            Err(self.err("bad keyword"))
        }
    }
    fn number(&mut self) -> Result<Value, ParseError> {
        let start = self.pos;
        if self.bytes.get(self.pos) == Some(&b'-') {
            self.pos += 1;
        }
        while matches!(self.bytes.get(self.pos), Some(b'0'..=b'9')) {
            self.pos += 1;
        }
        if matches!(self.bytes.get(self.pos), Some(b'.' | b'e' | b'E')) {
            return Err(self.err("non-integer number"));
        }
        let text = std::str::from_utf8(&self.bytes[start..self.pos]).map_err(|_| self.err("utf8"))?;
        text.parse::<i64>()
            .map(Value::Int)
            .map_err(|_| self.err("integer out of range"))
    }
    fn string(&mut self) -> Result<String, ParseError> {
        self.expect(b'"')?;
        let mut out = String::new();
        loop {
            match self.bytes.get(self.pos) {
                None => return Err(self.err("unterminated string")),
                Some(b'"') => {
                    self.pos += 1;
                    return Ok(out);
                }
                Some(b'\\') => {
                    self.pos += 1;
                    out.push(self.escape()?);
                }
                Some(_) => {
                    // Copy one UTF-8 encoded char verbatim.
                    let rest = &self.bytes[self.pos..];
                    let s = std::str::from_utf8(rest).map_err(|_| self.err("utf8"))?;
                    let c = s.chars().next().ok_or_else(|| self.err("utf8"))?;
                    if (c as u32) < 0x20 {
                        return Err(self.err("raw control character"));
                    }
                    out.push(c);
                    self.pos += c.len_utf8();
                }
            }
        }
    }
    fn escape(&mut self) -> Result<char, ParseError> {
        let b = *self.bytes.get(self.pos).ok_or_else(|| self.err("bad escape"))?;
        self.pos += 1;
        Ok(match b {
            b'"' => '"',
            b'\\' => '\\',
            b'/' => '/',
            b'b' => '\u{8}',
            b'f' => '\u{c}',
            b'n' => '\n',
            b'r' => '\r',
            b't' => '\t',
            b'u' => {
                let first = self.hex4()?;
                if (0xD800..0xDC00).contains(&first) {
                    // High surrogate: combine with a following low surrogate.
                    if self.bytes.get(self.pos) == Some(&b'\\') {
                        self.pos += 1;
                        if self.bytes.get(self.pos) == Some(&b'u') {
                            self.pos += 1;
                            let second = self.hex4()?;
                            if (0xDC00..0xE000).contains(&second) {
                                let cp = 0x10000 + ((first - 0xD800) << 10) + (second - 0xDC00);
                                return char::from_u32(cp).ok_or_else(|| self.err("bad surrogate"));
                            }
                        }
                    }
                    return Err(self.err("lone surrogate"));
                }
                char::from_u32(first).ok_or_else(|| self.err("bad escape"))?
            }
            _ => return Err(self.err("bad escape")),
        })
    }
    fn hex4(&mut self) -> Result<u32, ParseError> {
        let mut v: u32 = 0;
        for _ in 0..4 {
            let b = *self.bytes.get(self.pos).ok_or_else(|| self.err("bad escape"))?;
            let digit = (b as char).to_digit(16).ok_or_else(|| self.err("bad escape"))?;
            v = v * 16 + digit;
            self.pos += 1;
        }
        Ok(v)
    }
    fn array(&mut self) -> Result<Value, ParseError> {
        self.expect(b'[')?;
        let mut items = Vec::new();
        self.ws();
        if self.bytes.get(self.pos) == Some(&b']') {
            self.pos += 1;
            return Ok(Value::Arr(items));
        }
        loop {
            self.ws();
            items.push(self.value()?);
            self.ws();
            match self.bytes.get(self.pos) {
                Some(b',') => self.pos += 1,
                Some(b']') => {
                    self.pos += 1;
                    return Ok(Value::Arr(items));
                }
                _ => return Err(self.err("expected , or ]")),
            }
        }
    }
    fn object(&mut self) -> Result<Value, ParseError> {
        self.expect(b'{')?;
        let mut entries = Vec::new();
        self.ws();
        if self.bytes.get(self.pos) == Some(&b'}') {
            self.pos += 1;
            return Ok(Value::Obj(entries));
        }
        loop {
            self.ws();
            let key = self.string()?;
            self.ws();
            self.expect(b':')?;
            self.ws();
            let value = self.value()?;
            entries.push((key, value));
            self.ws();
            match self.bytes.get(self.pos) {
                Some(b',') => self.pos += 1,
                Some(b'}') => {
                    self.pos += 1;
                    return Ok(Value::Obj(entries));
                }
                _ => return Err(self.err("expected , or }")),
            }
        }
    }
}

#[test]
fn round_trip_and_escapes() {
    let value = Value::from(vec![
        ("jsonrpc", "2.0".into()),
        ("id", "req-1".into()),
        (
            "params",
            Value::from(vec![
                ("text", "论文 \"引号\" \\ 换行\n表\t 한\u{1f600}".into()),
                ("n", Value::Int(-42)),
                ("ok", true.into()),
                ("nothing", Value::Null),
                ("list", Value::Arr(vec![1.into(), 2.into()])),
            ]),
        ),
    ]);
    let text = write(&value);
    let back = parse(&text).expect("round trip");
    assert_eq!(back, value);
    assert_eq!(back.get("params").unwrap().get("n").unwrap().as_int(), Some(-42));
}

#[test]
fn rejects_malformed_and_non_integer() {
    for bad in [
        "{\"a\":1.5}",
        "{\"a\":1e3}",
        "{\"a\":}",
        "[1,]",
        "\"unterminated",
        "{\"a\":01x}",
        "tru",
        "{\"a\":\"\\ud800\"}",
        "{\"a\":\"\\ud800\\ud800\"}",
    ] {
        assert!(parse(bad).is_err(), "{bad}");
    }
    let pair = parse("\"\\ud83d\\ude00\"").expect("surrogate pair");
    assert_eq!(pair.as_str(), Some("\u{1f600}"));
    assert!(parse("9223372036854775808").is_err());
}
