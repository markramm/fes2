//! The JSON reader behind [`Json::parse`].

use crate::json::{Json, JsonError, Object};

/// Deeper than any answer needs to be, and shallow enough for the smallest main stack, 1 MB on Windows.
const MAX_DEPTH: usize = 350;

pub(crate) fn parse(text: &str) -> Result<Json, JsonError> {
    let mut reader = Reader { text, at: 0 };
    let value = reader.value(0)?;
    reader.skip_space();
    if reader.at == text.len() {
        Ok(value)
    } else {
        Err(reader.error("unexpected text after the JSON value"))
    }
}

struct Reader<'a> {
    text: &'a str,
    at: usize,
}

impl Reader<'_> {
    fn error(&self, message: &'static str) -> JsonError {
        JsonError {
            message,
            offset: self.at,
        }
    }

    fn rest(&self) -> &str {
        self.text.get(self.at..).unwrap_or_default()
    }

    fn peek(&self) -> Option<u8> {
        self.text.as_bytes().get(self.at).copied()
    }

    fn take(&mut self, token: &str) -> bool {
        let found = self.rest().starts_with(token);
        if found {
            self.at += token.len();
        }
        found
    }

    fn skip_space(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.at += 1;
        }
    }

    fn value(&mut self, depth: usize) -> Result<Json, JsonError> {
        if depth > MAX_DEPTH {
            return Err(self.error("nested too deeply"));
        }
        self.skip_space();
        match self.peek() {
            Some(b'{') => self.object(depth),
            Some(b'[') => self.array(depth),
            Some(b'"') => self.string().map(Json::Str),
            Some(b'-' | b'0'..=b'9') if !self.rest().starts_with("-I") => self.number(),
            _ => self.word(),
        }
    }

    fn word(&mut self) -> Result<Json, JsonError> {
        let words = [
            ("null", Json::Null),
            ("true", Json::Bool(true)),
            ("false", Json::Bool(false)),
            ("NaN", Json::Float(f64::NAN)),
            ("Infinity", Json::Float(f64::INFINITY)),
            ("-Infinity", Json::Float(f64::NEG_INFINITY)),
        ];
        for (word, value) in words {
            if self.take(word) {
                return Ok(value);
            }
        }
        Err(self.error("expected a JSON value"))
    }

    fn array(&mut self, depth: usize) -> Result<Json, JsonError> {
        self.at += 1;
        let mut items = Vec::new();
        self.skip_space();
        if self.take("]") {
            return Ok(Json::Array(items));
        }
        loop {
            items.push(self.value(depth + 1)?);
            self.skip_space();
            if self.take("]") {
                return Ok(Json::Array(items));
            }
            if !self.take(",") {
                return Err(self.error("expected `,` or `]`"));
            }
        }
    }

    fn object(&mut self, depth: usize) -> Result<Json, JsonError> {
        self.at += 1;
        let mut members = Object::new();
        self.skip_space();
        if self.take("}") {
            return Ok(Json::Object(members));
        }
        loop {
            self.skip_space();
            if self.peek() != Some(b'"') {
                return Err(self.error("expected a key in double quotes"));
            }
            let key = self.string()?;
            self.skip_space();
            if !self.take(":") {
                return Err(self.error("expected `:`"));
            }
            let value = self.value(depth + 1)?;
            members.insert(key, value);
            self.skip_space();
            if self.take("}") {
                return Ok(Json::Object(members));
            }
            if !self.take(",") {
                return Err(self.error("expected `,` or `}`"));
            }
        }
    }

    fn digits(&mut self) -> usize {
        let start = self.at;
        while matches!(self.peek(), Some(b'0'..=b'9')) {
            self.at += 1;
        }
        self.at - start
    }

    fn number(&mut self) -> Result<Json, JsonError> {
        let start = self.at;
        self.take("-");
        if !self.take("0") && self.digits() == 0 {
            return Err(self.error("expected a digit"));
        }
        let mut whole = true;
        if self.take(".") {
            whole = false;
            if self.digits() == 0 {
                return Err(self.error("expected a digit after the point"));
            }
        }
        if self.take("e") || self.take("E") {
            whole = false;
            if !self.take("+") {
                self.take("-");
            }
            if self.digits() == 0 {
                return Err(self.error("expected a digit in the exponent"));
            }
        }
        let text = self.text.get(start..self.at).unwrap_or_default();
        if whole {
            // An integer has no negative zero.
            let text = if text == "-0" { "0" } else { text };
            return Ok(Json::Int(text.to_owned()));
        }
        text.parse()
            .map(Json::Float)
            .map_err(|_| self.error("not a number"))
    }

    fn string(&mut self) -> Result<String, JsonError> {
        // Where the string starts, so that the message does not depend on how long the text is.
        let unclosed = self.error("a string that starts here has no closing quote");
        self.at += 1;
        let mut out = String::new();
        loop {
            let Some(c) = self.rest().chars().next() else {
                return Err(unclosed);
            };
            if c < ' ' {
                return Err(self.error("a control character in a string must be escaped"));
            }
            self.at += c.len_utf8();
            match c {
                '"' => return Ok(out),
                '\\' if self.rest().is_empty() => return Err(unclosed),
                '\\' => self.escape(&mut out)?,
                c => out.push(c),
            }
        }
    }

    fn escape(&mut self, out: &mut String) -> Result<(), JsonError> {
        let plain = match self.peek() {
            Some(b'"') => '"',
            Some(b'\\') => '\\',
            Some(b'/') => '/',
            Some(b'b') => '\u{8}',
            Some(b'f') => '\u{c}',
            Some(b'n') => '\n',
            Some(b'r') => '\r',
            Some(b't') => '\t',
            Some(b'u') => {
                self.at += 1;
                return self.unicode_escape(out);
            }
            _ => return Err(self.error("unknown escape")),
        };
        self.at += 1;
        out.push(plain);
        Ok(())
    }

    fn unicode_escape(&mut self, out: &mut String) -> Result<(), JsonError> {
        let first = self.hex4()?;
        let after = self.at;
        if (0xD800..0xDC00).contains(&first) && self.take("\\u") {
            let second = self.hex4()?;
            if (0xDC00..0xE000).contains(&second) {
                let pair = 0x10000 + ((first - 0xD800) << 10) + (second - 0xDC00);
                out.extend(char::from_u32(pair));
                return Ok(());
            }
            self.at = after;
        }
        match char::from_u32(first) {
            Some(c) => out.push(c),
            // Half of a surrogate pair is no character, so say which half it was.
            None => out.push_str(&format!("\u{fffd}{first:04x}")),
        }
        Ok(())
    }

    fn hex4(&mut self) -> Result<u32, JsonError> {
        let digits = self.text.get(self.at..self.at + 4).unwrap_or_default();
        if digits.len() != 4 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(self.error("expected four hexadecimal digits"));
        }
        self.at += 4;
        u32::from_str_radix(digits, 16).map_err(|_| self.error("expected hexadecimal digits"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(json: &str) -> String {
        parse(json).expect(json).to_string()
    }

    #[test]
    fn number_kinds_stay_apart() {
        let kinds = [
            "1", "1.0", "true", "\"1\"", "-0.0", "0", "10", "1e400", "NaN",
        ];
        for (i, a) in kinds.iter().enumerate() {
            for (j, b) in kinds.iter().enumerate() {
                assert_eq!(parse(a) == parse(b), i == j, "{a} and {b}");
                assert_eq!(text(a) == text(b), i == j, "{a} and {b}");
            }
        }
        assert_eq!(parse("1e1"), parse("10.0"));
        assert_eq!(parse("-0"), parse("0"));
        assert_eq!(
            text("123456789012345678901234567890"),
            "123456789012345678901234567890"
        );
    }

    #[test]
    fn what_is_not_one_json_value_is_refused() {
        for bad in [
            "",
            " ",
            "01",
            "1.",
            ".5",
            "+1",
            "-",
            "1e",
            "[1,]",
            "{\"a\":1,}",
            "{a:1}",
            "[1 2]",
            "'a'",
            "\"a",
            "\"\\",
            "\"\\x\"",
            "\"\\u12\"",
            "\"\n\"",
            "nul",
            "{} {}",
            "\u{feff}{}",
        ] {
            assert!(parse(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn half_a_surrogate_pair_is_kept_apart_from_the_other_half() {
        assert_eq!(text(r#""\ud83d\ude00""#), "\"\u{1f600}\"");
        assert_eq!(text(r#""\ud83dx\ude00""#), "\"\u{fffd}d83dx\u{fffd}de00\"");
        assert_eq!(text(r#""\ud83d\u0041""#), "\"\u{fffd}d83dA\"");
    }

    /// Half of the smallest stack is left for whoever calls.
    #[test]
    fn deep_nesting_is_read_to_a_limit_and_then_refused() {
        let small = std::thread::Builder::new().stack_size(600 * 1024);
        let checked = small.spawn(|| {
            let nested = |depth| format!("{}{}", "[".repeat(depth), "]".repeat(depth));
            let deep = parse(&nested(MAX_DEPTH)).expect("deep");
            assert_eq!(deep.clone().to_string(), nested(MAX_DEPTH));
            assert_eq!(parse(&nested(MAX_DEPTH)), Ok(deep));
            assert!(parse(&nested(100_000)).is_err());
        });
        checked.expect("a thread").join().expect("no overflow");
    }
}
