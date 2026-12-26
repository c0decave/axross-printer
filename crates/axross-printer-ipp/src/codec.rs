//! The IPP binary encoding (RFC 8010): messages, attribute groups, values
//! and collections. The decoder is lenient where that is safe (unknown value
//! tags and odd lengths become [`Value::Unknown`]) and bounded everywhere:
//! sizes, counts and nesting have hard limits, nothing is allocated from a
//! length before it is checked against the bytes that are really there.

use axross_printer_core::{Error, Result};

pub mod tag {
    pub const OPERATION: u8 = 0x01;
    pub const JOB: u8 = 0x02;
    pub const END: u8 = 0x03;
    pub const PRINTER: u8 = 0x04;
    pub const UNSUPPORTED: u8 = 0x05;
    pub const INTEGER: u8 = 0x21;
    pub const BOOLEAN: u8 = 0x22;
    pub const ENUM: u8 = 0x23;
    pub const OCTET: u8 = 0x30;
    pub const DATETIME: u8 = 0x31;
    pub const RESOLUTION: u8 = 0x32;
    pub const RANGE: u8 = 0x33;
    pub const BEGCOLL: u8 = 0x34;
    pub const TEXTLANG: u8 = 0x35;
    pub const NAMELANG: u8 = 0x36;
    pub const ENDCOLL: u8 = 0x37;
    pub const TEXT: u8 = 0x41;
    pub const NAME: u8 = 0x42;
    pub const KEYWORD: u8 = 0x44;
    pub const URI: u8 = 0x45;
    pub const URISCHEME: u8 = 0x46;
    pub const CHARSET: u8 = 0x47;
    pub const NATLANG: u8 = 0x48;
    pub const MIME: u8 = 0x49;
    pub const MEMBERNAME: u8 = 0x4a;
}

/// Hard limits of the decoder.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub max_attributes: usize,
    pub max_values: usize,
    pub max_depth: usize,
    pub max_value_len: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits { max_attributes: 4096, max_values: 1024, max_depth: 8, max_value_len: 65535 }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Integer(i32),
    Boolean(bool),
    Enum(i32),
    Text(String),
    Name(String),
    Keyword(String),
    Uri(String),
    UriScheme(String),
    Charset(String),
    NaturalLanguage(String),
    MimeType(String),
    Octets(Vec<u8>),
    DateTime([u8; 11]),
    /// cross-feed, feed, units (3 = dpi, 4 = dpcm)
    Resolution(i32, i32, u8),
    Range(i32, i32),
    Collection(Vec<(String, Vec<Value>)>),
    /// unsupported (0x10), unknown (0x11), no-value (0x12), ... : the tag.
    OutOfBand(u8),
    /// A tag or length we do not understand, kept so the rest still parses.
    Unknown(u8, Vec<u8>),
}

impl Value {
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Text(s)
            | Value::Name(s)
            | Value::Keyword(s)
            | Value::Uri(s)
            | Value::UriScheme(s)
            | Value::Charset(s)
            | Value::NaturalLanguage(s)
            | Value::MimeType(s) => Some(s),
            _ => None,
        }
    }
    pub fn as_int(&self) -> Option<i32> {
        match self {
            Value::Integer(i) | Value::Enum(i) => Some(*i),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Attribute {
    pub name: String,
    pub values: Vec<Value>,
}

impl Attribute {
    pub fn new(name: &str, v: Value) -> Attribute {
        Attribute { name: name.to_string(), values: vec![v] }
    }
    pub fn set(name: &str, values: Vec<Value>) -> Attribute {
        Attribute { name: name.to_string(), values }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    pub tag: u8,
    pub attrs: Vec<Attribute>,
}

impl Group {
    pub fn new(tag: u8) -> Group {
        Group { tag, attrs: Vec::new() }
    }
    pub fn get(&self, name: &str) -> Option<&Attribute> {
        self.attrs.iter().find(|a| a.name == name)
    }
    pub fn values(&self, name: &str) -> &[Value] {
        self.get(name).map(|a| a.values.as_slice()).unwrap_or(&[])
    }
    pub fn str(&self, name: &str) -> Option<&str> {
        self.values(name).iter().find_map(Value::as_str)
    }
    pub fn int(&self, name: &str) -> Option<i32> {
        self.values(name).iter().find_map(Value::as_int)
    }
    pub fn bool(&self, name: &str) -> Option<bool> {
        self.values(name).iter().find_map(|v| if let Value::Boolean(b) = v { Some(*b) } else { None })
    }
    pub fn strings(&self, name: &str) -> Vec<String> {
        self.values(name).iter().filter_map(|v| v.as_str().map(str::to_string)).collect()
    }
    pub fn ints(&self, name: &str) -> Vec<i32> {
        self.values(name).iter().filter_map(Value::as_int).collect()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Message {
    pub version: (u8, u8),
    /// Operation id (request) or status code (response).
    pub code: u16,
    pub request_id: u32,
    pub groups: Vec<Group>,
    /// Bytes after end-of-attributes (the document of a Print-Job request).
    pub data: Vec<u8>,
}

impl Message {
    pub fn group(&self, tag: u8) -> Option<&Group> {
        self.groups.iter().find(|g| g.tag == tag)
    }
    pub fn groups_of(&self, tag: u8) -> impl Iterator<Item = &Group> {
        self.groups.iter().filter(move |g| g.tag == tag)
    }
}

// ---------------------------------------------------------------- encoding

fn put_u16(out: &mut Vec<u8>, v: usize) -> Result<()> {
    let v = u16::try_from(v).map_err(|_| Error::Protocol("IPP value longer than 65535 bytes".into()))?;
    out.extend_from_slice(&v.to_be_bytes());
    Ok(())
}

fn put_tag_name_value(out: &mut Vec<u8>, tag: u8, name: &str, value: &[u8]) -> Result<()> {
    out.push(tag);
    put_u16(out, name.len())?;
    out.extend_from_slice(name.as_bytes());
    put_u16(out, value.len())?;
    out.extend_from_slice(value);
    Ok(())
}

fn encode_value(out: &mut Vec<u8>, name: &str, v: &Value) -> Result<()> {
    match v {
        Value::Integer(i) => put_tag_name_value(out, tag::INTEGER, name, &i.to_be_bytes()),
        Value::Enum(i) => put_tag_name_value(out, tag::ENUM, name, &i.to_be_bytes()),
        Value::Boolean(b) => put_tag_name_value(out, tag::BOOLEAN, name, &[*b as u8]),
        Value::Text(s) => put_tag_name_value(out, tag::TEXT, name, s.as_bytes()),
        Value::Name(s) => put_tag_name_value(out, tag::NAME, name, s.as_bytes()),
        Value::Keyword(s) => put_tag_name_value(out, tag::KEYWORD, name, s.as_bytes()),
        Value::Uri(s) => put_tag_name_value(out, tag::URI, name, s.as_bytes()),
        Value::UriScheme(s) => put_tag_name_value(out, tag::URISCHEME, name, s.as_bytes()),
        Value::Charset(s) => put_tag_name_value(out, tag::CHARSET, name, s.as_bytes()),
        Value::NaturalLanguage(s) => put_tag_name_value(out, tag::NATLANG, name, s.as_bytes()),
        Value::MimeType(s) => put_tag_name_value(out, tag::MIME, name, s.as_bytes()),
        Value::Octets(b) => put_tag_name_value(out, tag::OCTET, name, b),
        Value::DateTime(d) => put_tag_name_value(out, tag::DATETIME, name, d),
        Value::Resolution(x, y, u) => {
            let mut b = Vec::with_capacity(9);
            b.extend_from_slice(&x.to_be_bytes());
            b.extend_from_slice(&y.to_be_bytes());
            b.push(*u);
            put_tag_name_value(out, tag::RESOLUTION, name, &b)
        }
        Value::Range(a, b) => {
            let mut v = Vec::with_capacity(8);
            v.extend_from_slice(&a.to_be_bytes());
            v.extend_from_slice(&b.to_be_bytes());
            put_tag_name_value(out, tag::RANGE, name, &v)
        }
        Value::OutOfBand(t) => put_tag_name_value(out, *t, name, &[]),
        Value::Unknown(t, b) => put_tag_name_value(out, *t, name, b),
        Value::Collection(members) => {
            put_tag_name_value(out, tag::BEGCOLL, name, &[])?;
            for (mname, vals) in members {
                put_tag_name_value(out, tag::MEMBERNAME, "", mname.as_bytes())?;
                for v in vals {
                    encode_value(out, "", v)?;
                }
            }
            put_tag_name_value(out, tag::ENDCOLL, "", &[])
        }
    }
}

pub fn encode(m: &Message) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(256 + m.data.len());
    out.extend_from_slice(&[m.version.0, m.version.1]);
    out.extend_from_slice(&m.code.to_be_bytes());
    out.extend_from_slice(&m.request_id.to_be_bytes());
    for g in &m.groups {
        out.push(g.tag);
        for a in &g.attrs {
            for (i, v) in a.values.iter().enumerate() {
                encode_value(&mut out, if i == 0 { &a.name } else { "" }, v)?;
            }
        }
    }
    out.push(tag::END);
    out.extend_from_slice(&m.data);
    Ok(out)
}

// ---------------------------------------------------------------- decoding

struct Reader<'a> {
    b: &'a [u8],
    pos: usize,
    lim: Limits,
    attrs: usize,
}

impl<'a> Reader<'a> {
    fn need(&self, n: usize) -> Result<()> {
        if self.b.len() - self.pos < n { Err(Error::Protocol("IPP message truncated".into())) } else { Ok(()) }
    }
    fn u8(&mut self) -> Result<u8> {
        self.need(1)?;
        self.pos += 1;
        Ok(self.b[self.pos - 1])
    }
    fn u16(&mut self) -> Result<usize> {
        self.need(2)?;
        let v = u16::from_be_bytes([self.b[self.pos], self.b[self.pos + 1]]);
        self.pos += 2;
        Ok(v as usize)
    }
    fn bytes(&mut self, n: usize) -> Result<&'a [u8]> {
        if n > self.lim.max_value_len {
            return Err(Error::Protocol("IPP value too long".into()));
        }
        self.need(n)?;
        self.pos += n;
        Ok(&self.b[self.pos - n..self.pos])
    }
}

fn s(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

fn i32be(b: &[u8]) -> i32 {
    i32::from_be_bytes([b[0], b[1], b[2], b[3]])
}

fn decode_value(t: u8, v: &[u8], r: &mut Reader, depth: usize) -> Result<Value> {
    Ok(match (t, v.len()) {
        (tag::INTEGER, 4) => Value::Integer(i32be(v)),
        (tag::ENUM, 4) => Value::Enum(i32be(v)),
        (tag::BOOLEAN, 1) => Value::Boolean(v[0] != 0),
        (tag::OCTET, _) => Value::Octets(v.to_vec()),
        (tag::DATETIME, 11) => {
            let mut d = [0u8; 11];
            d.copy_from_slice(v);
            Value::DateTime(d)
        }
        (tag::RESOLUTION, 9) => Value::Resolution(i32be(&v[0..4]), i32be(&v[4..8]), v[8]),
        (tag::RANGE, 8) => Value::Range(i32be(&v[0..4]), i32be(&v[4..8])),
        (tag::TEXT, _) => Value::Text(s(v)),
        (tag::NAME, _) => Value::Name(s(v)),
        (tag::KEYWORD, _) => Value::Keyword(s(v)),
        (tag::URI, _) => Value::Uri(s(v)),
        (tag::URISCHEME, _) => Value::UriScheme(s(v)),
        (tag::CHARSET, _) => Value::Charset(s(v)),
        (tag::NATLANG, _) => Value::NaturalLanguage(s(v)),
        (tag::MIME, _) => Value::MimeType(s(v)),
        // text/name with language: lang length, lang, text length, text
        (tag::TEXTLANG | tag::NAMELANG, n) if n >= 4 => {
            let ll = u16::from_be_bytes([v[0], v[1]]) as usize;
            if 2 + ll + 2 <= n {
                let tl = u16::from_be_bytes([v[2 + ll], v[3 + ll]]) as usize;
                let body = v.get(4 + ll..4 + ll + tl).unwrap_or(&[]);
                if t == tag::TEXTLANG { Value::Text(s(body)) } else { Value::Name(s(body)) }
            } else {
                Value::Unknown(t, v.to_vec())
            }
        }
        (tag::BEGCOLL, _) => Value::Collection(decode_collection(r, depth + 1)?),
        (0x10..=0x1f, _) => Value::OutOfBand(t),
        _ => Value::Unknown(t, v.to_vec()),
    })
}

fn decode_collection(r: &mut Reader, depth: usize) -> Result<Vec<(String, Vec<Value>)>> {
    if depth > r.lim.max_depth {
        return Err(Error::Protocol("IPP collection nested too deep".into()));
    }
    let mut members: Vec<(String, Vec<Value>)> = Vec::new();
    let mut count = 0usize;
    loop {
        let t = r.u8()?;
        let nl = r.u16()?;
        let name = r.bytes(nl)?;
        let vl = r.u16()?;
        let val = r.bytes(vl)?;
        match t {
            tag::ENDCOLL => return Ok(members),
            tag::MEMBERNAME => members.push((s(val), Vec::new())),
            _ => {
                count += 1;
                r.attrs += 1;
                if count > r.lim.max_values * 4 || r.attrs > r.lim.max_attributes * 4 {
                    return Err(Error::Protocol("IPP collection has too many members".into()));
                }
                let v = decode_value(t, val, r, depth)?;
                match members.last_mut() {
                    Some((_, vs)) if name.is_empty() => {
                        if vs.len() >= r.lim.max_values {
                            return Err(Error::Protocol("IPP member has too many values".into()));
                        }
                        vs.push(v)
                    }
                    // a value without a member name: lenient, keep it
                    _ => members.push((String::new(), vec![v])),
                }
            }
        }
    }
}

pub fn decode(b: &[u8]) -> Result<Message> {
    decode_with(b, Limits::default())
}

pub fn decode_with(b: &[u8], lim: Limits) -> Result<Message> {
    let mut r = Reader { b, pos: 0, lim, attrs: 0 };
    r.need(8)?;
    let version = (b[0], b[1]);
    if version.0 == 0 || version.0 > 2 {
        return Err(Error::Protocol(format!("IPP version {}.{} not understood", version.0, version.1)));
    }
    let code = u16::from_be_bytes([b[2], b[3]]);
    let request_id = u32::from_be_bytes([b[4], b[5], b[6], b[7]]);
    r.pos = 8;
    let mut groups: Vec<Group> = Vec::new();
    let mut skip_cont = false;
    loop {
        let t = r.u8()?;
        if t == tag::END {
            break;
        }
        if t < 0x10 {
            if groups.len() >= 64 {
                return Err(Error::Protocol("too many IPP groups".into()));
            }
            groups.push(Group::new(t));
            continue;
        }
        // an attribute outside any group: tolerate by opening an operation group
        if groups.is_empty() {
            groups.push(Group::new(tag::OPERATION));
        }
        let nl = r.u16()?;
        let name = r.bytes(nl)?;
        let vl = r.u16()?;
        let val = r.bytes(vl)?;
        r.attrs += 1;
        if r.attrs > lim.max_attributes {
            return Err(Error::Protocol("too many IPP attributes".into()));
        }
        let v = decode_value(t, val, &mut r, 0)?;
        let g = groups.last_mut().expect("group exists");
        if name.is_empty() {
            // the further values of an attribute that was skipped as a duplicate
            // belong to the skipped one, not to the attribute before it
            if skip_cont {
                continue;
            }
            match g.attrs.last_mut() {
                Some(a) => {
                    if a.values.len() >= lim.max_values {
                        return Err(Error::Protocol("IPP attribute has too many values".into()));
                    }
                    a.values.push(v)
                }
                None => return Err(Error::Protocol("IPP value without an attribute name".into())),
            }
        } else {
            // a printer repeating an attribute name: the first one wins
            let n = s(name);
            skip_cont = g.attrs.iter().any(|a| a.name == n);
            if skip_cont {
                continue;
            }
            g.attrs.push(Attribute { name: n, values: vec![v] });
        }
    }
    Ok(Message { version, code, request_id, groups, data: b[r.pos..].to_vec() })
}

/// IPP status codes: the name, for messages.
pub fn status_name(code: u16) -> &'static str {
    match code {
        0x0000 => "successful-ok",
        0x0001 => "successful-ok-ignored-or-substituted-attributes",
        0x0002 => "successful-ok-conflicting-attributes",
        0x0400 => "client-error-bad-request",
        0x0401 => "client-error-forbidden",
        0x0402 => "client-error-not-authenticated",
        0x0403 => "client-error-not-authorized",
        0x0404 => "client-error-not-possible",
        0x0405 => "client-error-timeout",
        0x0406 => "client-error-not-found",
        0x0407 => "client-error-gone",
        0x0408 => "client-error-request-entity-too-large",
        0x0409 => "client-error-request-value-too-long",
        0x040a => "client-error-document-format-not-supported",
        0x040b => "client-error-attributes-or-values-not-supported",
        0x040c => "client-error-uri-scheme-not-supported",
        0x040d => "client-error-charset-not-supported",
        0x040e => "client-error-conflicting-attributes",
        0x040f => "client-error-compression-not-supported",
        0x0410 => "client-error-compression-error",
        0x0411 => "client-error-document-format-error",
        0x0412 => "client-error-document-access-error",
        0x0500 => "server-error-internal-error",
        0x0501 => "server-error-operation-not-supported",
        0x0502 => "server-error-service-unavailable",
        0x0503 => "server-error-version-not-supported",
        0x0504 => "server-error-device-error",
        0x0505 => "server-error-temporary-error",
        0x0506 => "server-error-not-accepting-jobs",
        0x0507 => "server-error-busy",
        0x0508 => "server-error-job-canceled",
        _ => "unknown-status",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Message {
        let mut op = Group::new(tag::OPERATION);
        op.attrs.push(Attribute::new("attributes-charset", Value::Charset("utf-8".into())));
        op.attrs.push(Attribute::new("attributes-natural-language", Value::NaturalLanguage("en".into())));
        op.attrs.push(Attribute::new("printer-uri", Value::Uri("ipp://h/ipp/print".into())));
        op.attrs.push(Attribute::set(
            "requested-attributes",
            vec![Value::Keyword("printer-state".into()), Value::Keyword("media-col-database".into())],
        ));
        let mut job = Group::new(tag::JOB);
        job.attrs.push(Attribute::new("copies", Value::Integer(2)));
        job.attrs.push(Attribute::new("page-ranges", Value::Range(1, 3)));
        job.attrs.push(Attribute::new("printer-resolution", Value::Resolution(600, 600, 3)));
        job.attrs.push(Attribute::new(
            "media-col",
            Value::Collection(vec![
                (
                    "media-size".into(),
                    vec![Value::Collection(vec![
                        ("x-dimension".into(), vec![Value::Integer(21000)]),
                        ("y-dimension".into(), vec![Value::Integer(29700)]),
                    ])],
                ),
                ("media-type".into(), vec![Value::Keyword("stationery".into())]),
            ]),
        ));
        job.attrs.push(Attribute::new("flag", Value::Boolean(true)));
        Message { version: (2, 0), code: 0x000b, request_id: 7, groups: vec![op, job], data: b"DATA".to_vec() }
    }

    #[test]
    fn round_trip() {
        let m = sample();
        let b = encode(&m).unwrap();
        assert_eq!(decode(&b).unwrap(), m);
    }

    #[test]
    fn known_bytes() {
        // Get-Printer-Attributes header: version 2.0, op 0x000B, request id 1, op group, end
        let m = Message {
            version: (2, 0),
            code: 0x000b,
            request_id: 1,
            groups: vec![Group::new(tag::OPERATION)],
            data: vec![],
        };
        assert_eq!(encode(&m).unwrap(), [2, 0, 0, 0x0b, 0, 0, 0, 1, 1, 3]);
    }

    #[test]
    fn truncation_is_an_error_not_a_panic() {
        let b = encode(&sample()).unwrap();
        for n in 0..b.len() - 4 {
            let _ = decode(&b[..n]);
        }
    }

    #[test]
    fn deep_collections_are_refused() {
        let mut b = vec![2, 0, 0, 0, 0, 0, 0, 1, 1];
        b.extend_from_slice(&[tag::BEGCOLL, 0, 1, b'a', 0, 0]);
        for _ in 0..40 {
            b.extend_from_slice(&[tag::MEMBERNAME, 0, 0, 0, 1, b'm']);
            b.extend_from_slice(&[tag::BEGCOLL, 0, 0, 0, 0]);
        }
        assert!(decode(&b).is_err());
    }

    #[test]
    fn lenient_odd_values() {
        // an integer with 2 bytes becomes Unknown, the next attribute still parses
        let mut b = vec![2, 0, 0, 0, 0, 0, 0, 1, 4];
        b.extend_from_slice(&[tag::INTEGER, 0, 1, b'a', 0, 2, 1, 2]);
        b.extend_from_slice(&[tag::INTEGER, 0, 1, b'b', 0, 4, 0, 0, 0, 5, 3]);
        let m = decode(&b).unwrap();
        let g = m.group(tag::PRINTER).unwrap();
        assert_eq!(g.get("a").unwrap().values[0], Value::Unknown(tag::INTEGER, vec![1, 2]));
        assert_eq!(g.int("b"), Some(5));
    }

    #[test]
    fn values_of_a_skipped_duplicate_are_not_given_to_the_attribute_before() {
        // a=1, then `a` again with two values (the 2nd one name-less), then b=9
        let mut b = vec![2, 0, 0, 0, 0, 0, 0, 1, 4];
        b.extend_from_slice(&[tag::INTEGER, 0, 1, b'a', 0, 4, 0, 0, 0, 1]);
        b.extend_from_slice(&[tag::INTEGER, 0, 1, b'a', 0, 4, 0, 0, 0, 2]);
        b.extend_from_slice(&[tag::INTEGER, 0, 0, 0, 4, 0, 0, 0, 3]);
        b.extend_from_slice(&[tag::INTEGER, 0, 1, b'b', 0, 4, 0, 0, 0, 9, 3]);
        let m = decode(&b).unwrap();
        let g = m.group(tag::PRINTER).unwrap();
        let a = g.attrs.iter().find(|a| a.name == "a").unwrap();
        assert_eq!(a.values.len(), 1, "{a:?}");
        assert_eq!(g.int("b"), Some(9));
    }

    #[test]
    fn duplicate_attribute_first_wins() {
        let mut b = vec![2, 0, 0, 0, 0, 0, 0, 1, 4];
        b.extend_from_slice(&[tag::INTEGER, 0, 1, b'a', 0, 4, 0, 0, 0, 1]);
        b.extend_from_slice(&[tag::INTEGER, 0, 1, b'a', 0, 4, 0, 0, 0, 2, 3]);
        let m = decode(&b).unwrap();
        assert_eq!(m.group(tag::PRINTER).unwrap().int("a"), Some(1));
    }

    #[test]
    fn mutation_never_panics() {
        let b = encode(&sample()).unwrap();
        let mut seed = 0x1234_5678u32;
        let mut rnd = || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed
        };
        let start = std::time::Instant::now();
        for _ in 0..20000 {
            let mut m = b.clone();
            for _ in 0..(1 + rnd() % 4) {
                let i = rnd() as usize % m.len();
                m[i] = rnd() as u8;
            }
            if rnd() % 3 == 0 {
                m.truncate(rnd() as usize % m.len());
            }
            let _ = decode(&m);
        }
        assert!(start.elapsed().as_secs() < 20);
    }

    #[test]
    fn value_too_long_to_encode() {
        let m = Message {
            version: (2, 0),
            code: 2,
            request_id: 1,
            groups: vec![Group { tag: 1, attrs: vec![Attribute::new("a", Value::Text("x".repeat(70000)))] }],
            data: vec![],
        };
        assert!(encode(&m).is_err());
    }
}
