//! The canonical byte form of rows inside a chunk.
//!
//! Chunk ids are an HMAC of these bytes, so the encoding must be the same for the same data on every
//! machine and every day: columns are written in the manifest's column order (sorted by name, never
//! the table's physical order, which differs between a library created today and one that gained a
//! column by `ALTER TABLE`), integers as zigzag varints, text and blobs with a varint length.

use rusqlite::types::ValueRef;

use crate::error::{BackupError, Result};

const T_NULL: u8 = 0;
const T_INT: u8 = 1;
const T_REAL: u8 = 2;
const T_TEXT: u8 = 3;
const T_BLOB: u8 = 4;

pub(crate) fn put_varint(out: &mut Vec<u8>, mut v: u64) {
    while v >= 0x80 {
        out.push((v as u8 & 0x7f) | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

pub(crate) fn zigzag(v: i64) -> u64 {
    ((v << 1) ^ (v >> 63)) as u64
}

fn unzigzag(v: u64) -> i64 {
    ((v >> 1) as i64) ^ -((v & 1) as i64)
}

pub(crate) fn encode_value(out: &mut Vec<u8>, v: ValueRef<'_>) {
    match v {
        ValueRef::Null => out.push(T_NULL),
        ValueRef::Integer(i) => {
            out.push(T_INT);
            put_varint(out, zigzag(i));
        }
        ValueRef::Real(f) => {
            out.push(T_REAL);
            out.extend_from_slice(&f.to_bits().to_le_bytes());
        }
        ValueRef::Text(t) => {
            out.push(T_TEXT);
            put_varint(out, t.len() as u64);
            out.extend_from_slice(t);
        }
        ValueRef::Blob(b) => {
            out.push(T_BLOB);
            put_varint(out, b.len() as u64);
            out.extend_from_slice(b);
        }
    }
}

/// A decoded value, borrowing from the chunk.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Val<'a> {
    Null,
    Int(i64),
    Real(f64),
    Text(&'a [u8]),
    Blob(&'a [u8]),
}

impl rusqlite::ToSql for Val<'_> {
    fn to_sql(&self) -> rusqlite::Result<rusqlite::types::ToSqlOutput<'_>> {
        use rusqlite::types::{ToSqlOutput, Value};
        Ok(match self {
            Val::Null => ToSqlOutput::Owned(Value::Null),
            Val::Int(i) => ToSqlOutput::Owned(Value::Integer(*i)),
            Val::Real(f) => ToSqlOutput::Owned(Value::Real(*f)),
            // Text came from SQLite, so it is UTF-8; a chunk that says otherwise is damaged.
            Val::Text(t) => ToSqlOutput::Borrowed(ValueRef::Text(t)),
            Val::Blob(b) => ToSqlOutput::Borrowed(ValueRef::Blob(b)),
        })
    }
}

pub(crate) struct Reader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    pub fn new(buf: &'a [u8]) -> Self {
        Reader { buf, pos: 0 }
    }
    pub fn at_end(&self) -> bool {
        self.pos >= self.buf.len()
    }
    fn byte(&mut self) -> Result<u8> {
        let b = *self
            .buf
            .get(self.pos)
            .ok_or_else(|| BackupError::Format("chunk ends early".into()))?;
        self.pos += 1;
        Ok(b)
    }
    pub fn varint(&mut self) -> Result<u64> {
        let mut v = 0u64;
        for shift in (0..70).step_by(7) {
            let b = self.byte()?;
            v |= u64::from(b & 0x7f) << shift;
            if b & 0x80 == 0 {
                return Ok(v);
            }
        }
        Err(BackupError::Format("bad varint".into()))
    }
    fn take(&mut self, n: u64) -> Result<&'a [u8]> {
        let n = usize::try_from(n).map_err(|_| BackupError::TooLarge("value"))?;
        let end = self.pos.checked_add(n).filter(|e| *e <= self.buf.len());
        let end = end.ok_or_else(|| BackupError::Format("value runs past the chunk".into()))?;
        let s = &self.buf[self.pos..end];
        self.pos = end;
        Ok(s)
    }
    pub fn value(&mut self) -> Result<Val<'a>> {
        Ok(match self.byte()? {
            T_NULL => Val::Null,
            T_INT => Val::Int(unzigzag(self.varint()?)),
            T_REAL => {
                let b = self.take(8)?;
                Val::Real(f64::from_bits(u64::from_le_bytes(
                    b.try_into().expect("8 bytes"),
                )))
            }
            T_TEXT => {
                let n = self.varint()?;
                Val::Text(self.take(n)?)
            }
            T_BLOB => {
                let n = self.varint()?;
                Val::Blob(self.take(n)?)
            }
            _ => return Err(BackupError::Format("unknown value type".into())),
        })
    }
    pub fn bytes(&mut self, n: u64) -> Result<&'a [u8]> {
        self.take(n)
    }
}
