//! Just enough protobuf for Google's check-in and MCS messages (Kotlin `Proto.kt`): no generated code.

use std::collections::HashMap;

#[derive(Default)]
pub(crate) struct ProtoWriter { out: Vec<u8> }

pub(crate) fn put_varint(out: &mut Vec<u8>, mut x: u64) {
    loop {
        if x & !0x7F == 0 {
            out.push(x as u8);
            return;
        }
        out.push(((x & 0x7F) | 0x80) as u8);
        x >>= 7;
    }
}

impl ProtoWriter {
    pub fn new() -> ProtoWriter { ProtoWriter::default() }
    fn tag(&mut self, field: u32, wire: u32) { put_varint(&mut self.out, ((field << 3) | wire) as u64) }
    pub fn int(&mut self, field: u32, v: i64) -> &mut Self {
        self.tag(field, 0);
        put_varint(&mut self.out, v as u64);
        self
    }
    pub fn bool(&mut self, field: u32, v: bool) -> &mut Self { self.int(field, v as i64) }
    pub fn bytes(&mut self, field: u32, b: &[u8]) -> &mut Self {
        self.tag(field, 2);
        put_varint(&mut self.out, b.len() as u64);
        self.out.extend_from_slice(b);
        self
    }
    pub fn string(&mut self, field: u32, s: &str) -> &mut Self { self.bytes(field, s.as_bytes()) }
    pub fn message(&mut self, field: u32, build: impl FnOnce(&mut ProtoWriter)) -> &mut Self {
        let mut w = ProtoWriter::new();
        build(&mut w);
        self.bytes(field, &w.out)
    }
    pub fn finish(&mut self) -> Vec<u8> { std::mem::take(&mut self.out) }
}

#[derive(Clone, Debug)]
enum Val {
    Num(u64),
    Bytes(Vec<u8>),
}

/// A decoded message: field number -> values (varints / fixed as numbers, length-delimited as bytes).
#[derive(Debug, Default)]
pub(crate) struct ProtoMessage { fields: HashMap<u32, Vec<Val>> }

impl ProtoMessage {
    pub fn parse(b: &[u8]) -> Result<ProtoMessage, String> {
        let mut m: HashMap<u32, Vec<Val>> = HashMap::new();
        let mut i = 0usize;
        let varint = |i: &mut usize| -> Result<u64, String> {
            let mut r = 0u64;
            let mut shift = 0;
            loop {
                let x = *b.get(*i).ok_or("truncated varint")?;
                *i += 1;
                r |= ((x & 0x7F) as u64) << shift;
                if x & 0x80 == 0 {
                    return Ok(r);
                }
                shift += 7;
                if shift >= 64 {
                    return Err("bad varint".into());
                }
            }
        };
        let fixed = |i: &mut usize, n: usize| -> Result<u64, String> {
            let s = b.get(*i..*i + n).ok_or("truncated fixed")?;
            *i += n;
            Ok(s.iter().rev().fold(0u64, |a, &x| (a << 8) | x as u64))
        };
        while i < b.len() {
            let key = varint(&mut i)?;
            let field = (key >> 3) as u32;
            let v = match key & 7 {
                0 => Val::Num(varint(&mut i)?),
                1 => Val::Num(fixed(&mut i, 8)?),
                2 => {
                    let n = varint(&mut i)? as usize;
                    let s = b.get(i..i.checked_add(n).ok_or("bad length")?).ok_or("bad length")?;
                    i += n;
                    Val::Bytes(s.to_vec())
                }
                5 => Val::Num(fixed(&mut i, 4)?),
                w => return Err(format!("unsupported wire type {w}")),
            };
            m.entry(field).or_default().push(v);
        }
        Ok(ProtoMessage { fields: m })
    }

    pub fn num(&self, f: u32) -> Option<u64> {
        match self.fields.get(&f)?.first()? {
            Val::Num(n) => Some(*n),
            _ => None,
        }
    }
    pub fn bytes(&self, f: u32) -> Option<&[u8]> {
        match self.fields.get(&f)?.first()? {
            Val::Bytes(b) => Some(b),
            _ => None,
        }
    }
    pub fn string(&self, f: u32) -> Option<String> { self.bytes(f).map(|b| String::from_utf8_lossy(b).into_owned()) }
    pub fn message(&self, f: u32) -> Option<ProtoMessage> { self.bytes(f).and_then(|b| ProtoMessage::parse(b).ok()) }
    pub fn messages(&self, f: u32) -> Vec<ProtoMessage> {
        self.fields.get(&f).map(|v| v.iter().filter_map(|x| if let Val::Bytes(b) = x { ProtoMessage::parse(b).ok() } else { None }).collect()).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        let b = ProtoWriter::new()
            .string(1, "chrome-63.0.3234.0")
            .int(3, 300)
            .int(4, -1)
            .bool(12, true)
            .message(8, |w| {
                w.string(1, "new_vc").string(2, "1");
            })
            .string(10, "a")
            .string(10, "b")
            .finish();
        let m = ProtoMessage::parse(&b).unwrap();
        assert_eq!(m.string(1).as_deref(), Some("chrome-63.0.3234.0"));
        assert_eq!(m.num(3), Some(300));
        assert_eq!(m.num(4), Some(u64::MAX));
        assert_eq!(m.num(12), Some(1));
        let s = m.message(8).unwrap();
        assert_eq!(s.string(1).as_deref(), Some("new_vc"));
        assert_eq!(m.fields[&10].len(), 2);
    }

    #[test]
    fn varint_encoding() {
        let mut v = vec![];
        put_varint(&mut v, 300);
        assert_eq!(v, [0xAC, 0x02]);
        let b = ProtoWriter::new().int(2, 0).finish();
        assert_eq!(b, [0x10, 0x00]);
    }

    #[test]
    fn fixed_fields() {
        // field 7 fixed64 = 0x0102030405060708, field 8 fixed32 = 5
        let mut b = vec![(7 << 3) | 1];
        b.extend_from_slice(&0x0102030405060708u64.to_le_bytes());
        b.push((8 << 3) | 5);
        b.extend_from_slice(&5u32.to_le_bytes());
        let m = ProtoMessage::parse(&b).unwrap();
        assert_eq!(m.num(7), Some(0x0102030405060708));
        assert_eq!(m.num(8), Some(5));
    }

    #[test]
    fn truncated_is_an_error() {
        assert!(ProtoMessage::parse(&[0x0A, 0x05, b'a']).is_err());
        assert!(ProtoMessage::parse(&[0x08, 0x80]).is_err());
    }
}
