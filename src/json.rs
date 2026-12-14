//! Shared JSON reader for build metadata.
pub(crate) enum Json {
    Str(String),
    Arr(Vec<Json>),
    Obj(Vec<(String, Json)>),
    Bool(bool),
    Null,
    Other,
}

struct Reader<'a> {
    b: &'a [u8],
    p: usize,
}

impl Reader<'_> {
    fn ws(&mut self) {
        while self.p < self.b.len() && self.b[self.p].is_ascii_whitespace() {
            self.p += 1;
        }
    }

    fn fail<T>(&self, what: &str) -> Result<T, String> {
        let line = 1 + self.b[..self.p.min(self.b.len())]
            .iter()
            .filter(|&&c| c == b'\n')
            .count();
        Err(format!("line {line}: {what}"))
    }

    fn eat(&mut self, c: u8) -> bool {
        self.ws();
        if self.b.get(self.p) == Some(&c) {
            self.p += 1;
            true
        } else {
            false
        }
    }

    fn value(&mut self, depth: u32) -> Result<Json, String> {
        if depth > 64 {
            return self.fail("nested too deeply");
        }
        self.ws();
        match self.b.get(self.p) {
            Some(b'"') => Ok(Json::Str(self.string()?)),
            Some(b'[') => {
                self.p += 1;
                let mut v = Vec::new();
                if self.eat(b']') {
                    return Ok(Json::Arr(v));
                }
                loop {
                    v.push(self.value(depth + 1)?);
                    if self.eat(b']') {
                        return Ok(Json::Arr(v));
                    }
                    if !self.eat(b',') {
                        return self.fail("',' or ']' expected");
                    }
                }
            }
            Some(b'{') => {
                self.p += 1;
                let mut v = Vec::new();
                if self.eat(b'}') {
                    return Ok(Json::Obj(v));
                }
                loop {
                    self.ws();
                    if self.b.get(self.p) != Some(&b'"') {
                        return self.fail("member name expected");
                    }
                    let k = self.string()?;
                    if !self.eat(b':') {
                        return self.fail("':' expected");
                    }
                    v.push((k, self.value(depth + 1)?));
                    if self.eat(b'}') {
                        return Ok(Json::Obj(v));
                    }
                    if !self.eat(b',') {
                        return self.fail("',' or '}' expected");
                    }
                }
            }
            Some(c) if c.is_ascii_alphanumeric() || *c == b'-' => {
                let start = self.p;
                while self
                    .b
                    .get(self.p)
                    .is_some_and(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'+' | b'.'))
                {
                    self.p += 1;
                }
                Ok(match &self.b[start..self.p] {
                    b"true" => Json::Bool(true),
                    b"false" => Json::Bool(false),
                    b"null" => Json::Null,
                    _ => Json::Other,
                })
            }
            _ => self.fail("value expected"),
        }
    }

    fn hex4(&mut self) -> Result<u32, String> {
        let h = self.b.get(self.p..self.p + 4).and_then(|h| std::str::from_utf8(h).ok());
        let Some(v) = h.and_then(|h| u32::from_str_radix(h, 16).ok()) else {
            return self.fail("bad \\u escape");
        };
        self.p += 4;
        Ok(v)
    }

    fn string(&mut self) -> Result<String, String> {
        self.p += 1;
        let mut out: Vec<u8> = Vec::new();
        loop {
            let Some(&c) = self.b.get(self.p) else {
                return self.fail("unterminated string");
            };
            self.p += 1;
            match c {
                b'"' => return String::from_utf8(out).or_else(|_| self.fail("string is not UTF-8")),
                b'\\' => {
                    let Some(&e) = self.b.get(self.p) else {
                        return self.fail("unterminated string");
                    };
                    self.p += 1;
                    let ch = match e {
                        b'"' => '"',
                        b'\\' => '\\',
                        b'/' => '/',
                        b'b' => '\u{8}',
                        b'f' => '\u{c}',
                        b'n' => '\n',
                        b'r' => '\r',
                        b't' => '\t',
                        b'u' => {
                            let mut v = self.hex4()?;
                            if (0xd800..0xdc00).contains(&v) && self.b.get(self.p..self.p + 2) == Some(b"\\u") {
                                self.p += 2;
                                let lo = self.hex4()?;
                                v = 0x10000 + ((v - 0xd800) << 10) + (lo.wrapping_sub(0xdc00) & 0x3ff);
                            }
                            char::from_u32(v).unwrap_or('\u{fffd}')
                        }
                        _ => return self.fail("bad escape"),
                    };
                    let mut buf = [0u8; 4];
                    out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
                }
                _ => out.push(c),
            }
        }
    }
}

pub(crate) fn parse(text: &str) -> Result<Json, String> {
    let mut r = Reader {
        b: text.as_bytes(),
        p: 0,
    };
    let v = r.value(0)?;
    r.ws();
    if r.p != r.b.len() {
        return r.fail("text after JSON value");
    }
    Ok(v)
}
