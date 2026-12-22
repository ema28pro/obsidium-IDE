//! Valores del IPC de VS Code (`serialize`/`deserialize` de `ipc.ts`).

use std::fmt;

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Undefined,
    String(String),
    /// `Uint8Array` nativo.
    Buffer(Vec<u8>),
    /// `VSBuffer`.
    VsBuffer(Vec<u8>),
    Array(Vec<Value>),
    /// Entero de 32 bits (VQL).
    Int(i32),
    /// Todo lo demas viaja como JSON: objetos, null, booleanos, decimales.
    Json(serde_json::Value),
}

/// Error de decodificacion del formato de cable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DecodeError(pub &'static str);

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for DecodeError {}

impl Value {
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::String(s) => Some(s),
            Value::Json(serde_json::Value::String(s)) => Some(s),
            _ => None,
        }
    }

    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Value::Int(i) => Some(*i as i64),
            Value::Json(serde_json::Value::Number(n)) => {
                n.as_i64().or_else(|| n.as_u64().and_then(|v| i64::try_from(v).ok()))
            }
            _ => None,
        }
    }

    pub fn as_bytes(&self) -> Option<&[u8]> {
        match self {
            Value::Buffer(b) | Value::VsBuffer(b) => Some(b),
            _ => None,
        }
    }

    pub fn as_array(&self) -> Option<&[Value]> {
        match self {
            Value::Array(a) => Some(a),
            _ => None,
        }
    }

    pub fn as_json(&self) -> Option<&serde_json::Value> {
        match self {
            Value::Json(j) => Some(j),
            _ => None,
        }
    }

    pub fn into_json(self) -> serde_json::Value {
        match self {
            Value::Undefined | Value::Buffer(_) | Value::VsBuffer(_) => serde_json::Value::Null,
            Value::String(s) => serde_json::Value::String(s),
            Value::Int(i) => serde_json::Value::Number(serde_json::Number::from(i)),
            Value::Array(a) => {
                serde_json::Value::Array(a.into_iter().map(Value::into_json).collect())
            }
            Value::Json(j) => j,
        }
    }
}

const DATA_UNDEFINED: u8 = 0;
const DATA_STRING: u8 = 1;
const DATA_BUFFER: u8 = 2;
const DATA_VSBUFFER: u8 = 3;
const DATA_ARRAY: u8 = 4;
const DATA_OBJECT: u8 = 5;
const DATA_INT: u8 = 6;

const MAX_ARRAY_NESTING: usize = 64;

/// `writeInt32VQL`: logica de 32 bits sin signo (`>>> 7` en JS).
fn write_vql(mut value: u32, out: &mut Vec<u8>) {
    if value == 0 {
        out.push(0);
        return;
    }
    loop {
        let byte = (value & 0x7f) as u8;
        value >>= 7;
        if value != 0 {
            out.push(byte | 0x80);
        } else {
            out.push(byte);
            break;
        }
    }
}

/// `readIntVQL`: maximo 5 bytes (un entero de 32 bits).
fn read_vql(input: &mut &[u8]) -> Result<i32, DecodeError> {
    let mut value: u32 = 0;
    for i in 0..5 {
        let (&byte, rest) = input
            .split_first()
            .ok_or(DecodeError("unexpected end of input"))?;
        *input = rest;
        let part = (byte & 0x7f) as u32;
        value |= part << (i * 7);
        if byte & 0x80 == 0 {
            return Ok(value as i32);
        }
    }
    Err(DecodeError("invalid varint"))
}

fn read_len(input: &mut &[u8]) -> Result<usize, DecodeError> {
    let len = read_vql(input)?;
    if len < 0 {
        return Err(DecodeError("negative length"));
    }
    Ok(len as usize)
}

fn read_bytes<'a>(input: &mut &'a [u8]) -> Result<&'a [u8], DecodeError> {
    let len = read_len(input)?;
    if len > input.len() {
        return Err(DecodeError("length exceeds remaining input"));
    }
    let (bytes, rest) = input.split_at(len);
    *input = rest;
    Ok(bytes)
}

/// Serializa un valor al formato de cable de `ipc.ts`.
pub fn encode(value: &Value, out: &mut Vec<u8>) {
    match value {
        Value::Undefined => out.push(DATA_UNDEFINED),
        Value::String(s) => {
            out.push(DATA_STRING);
            write_vql(s.len() as u32, out);
            out.extend_from_slice(s.as_bytes());
        }
        Value::Buffer(b) => {
            out.push(DATA_BUFFER);
            write_vql(b.len() as u32, out);
            out.extend_from_slice(b);
        }
        Value::VsBuffer(b) => {
            out.push(DATA_VSBUFFER);
            write_vql(b.len() as u32, out);
            out.extend_from_slice(b);
        }
        Value::Array(items) => {
            out.push(DATA_ARRAY);
            write_vql(items.len() as u32, out);
            for item in items {
                encode(item, out);
            }
        }
        Value::Int(i) => {
            out.push(DATA_INT);
            write_vql(*i as u32, out);
        }
        Value::Json(j) => {
            let text = serde_json::to_string(j).unwrap_or_else(|_| "null".to_string());
            out.push(DATA_OBJECT);
            write_vql(text.len() as u32, out);
            out.extend_from_slice(text.as_bytes());
        }
    }
}

/// Deserializa un valor del formato de cable, avanzando `input`.
pub fn decode(input: &mut &[u8]) -> Result<Value, DecodeError> {
    decode_inner(input, 0)
}

fn decode_inner(input: &mut &[u8], depth: usize) -> Result<Value, DecodeError> {
    let (&tag, rest) = input
        .split_first()
        .ok_or(DecodeError("unexpected end of input"))?;
    *input = rest;

    match tag {
        DATA_UNDEFINED => Ok(Value::Undefined),
        DATA_STRING => {
            let bytes = read_bytes(input)?;
            Ok(Value::String(
                String::from_utf8_lossy(bytes).into_owned(),
            ))
        }
        DATA_BUFFER => Ok(Value::Buffer(read_bytes(input)?.to_vec())),
        DATA_VSBUFFER => Ok(Value::VsBuffer(read_bytes(input)?.to_vec())),
        DATA_ARRAY => {
            if depth >= MAX_ARRAY_NESTING {
                return Err(DecodeError("array nesting too deep"));
            }
            let len = read_len(input)?;
            // Cada elemento ocupa al menos un byte (su etiqueta).
            if len > input.len() {
                return Err(DecodeError("array length exceeds remaining input"));
            }
            let mut items = Vec::with_capacity(len.min(1024));
            for _ in 0..len {
                items.push(decode_inner(input, depth + 1)?);
            }
            Ok(Value::Array(items))
        }
        DATA_OBJECT => {
            let bytes = read_bytes(input)?;
            let text = String::from_utf8_lossy(bytes);
            let value = serde_json::from_str(&text).map_err(|_| DecodeError("invalid json"))?;
            Ok(Value::Json(value))
        }
        DATA_INT => Ok(Value::Int(read_vql(input)?)),
        _ => Err(DecodeError("unknown value type")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn enc(value: &Value) -> Vec<u8> {
        let mut out = Vec::new();
        encode(value, &mut out);
        out
    }

    fn dec(bytes: &[u8]) -> Result<Value, DecodeError> {
        let mut input = bytes;
        decode(&mut input)
    }

    #[test]
    fn golden_undefined_string_and_buffers() {
        assert_eq!(enc(&Value::Undefined), vec![0x00]);
        assert_eq!(enc(&Value::String("hi".into())), vec![0x01, 0x02, 0x68, 0x69]);
        assert_eq!(enc(&Value::String(String::new())), vec![0x01, 0x00]);
        assert_eq!(enc(&Value::Buffer(vec![1, 2, 3])), vec![0x02, 0x03, 1, 2, 3]);
        assert_eq!(enc(&Value::VsBuffer(vec![0xAA])), vec![0x03, 0x01, 0xAA]);
    }

    #[test]
    fn golden_ints_match_vql() {
        assert_eq!(enc(&Value::Int(0)), vec![0x06, 0x00]);
        assert_eq!(enc(&Value::Int(1)), vec![0x06, 0x01]);
        assert_eq!(enc(&Value::Int(127)), vec![0x06, 0x7F]);
        assert_eq!(enc(&Value::Int(128)), vec![0x06, 0x80, 0x01]);
        assert_eq!(enc(&Value::Int(300)), vec![0x06, 0xAC, 0x02]);
        assert_eq!(
            enc(&Value::Int(i32::MAX)),
            vec![0x06, 0xFF, 0xFF, 0xFF, 0xFF, 0x07]
        );
        // Negativos: `>>>` de 32 bits, 5 bytes.
        assert_eq!(
            enc(&Value::Int(-1)),
            vec![0x06, 0xFF, 0xFF, 0xFF, 0xFF, 0x0F]
        );
        assert_eq!(
            enc(&Value::Int(-2)),
            vec![0x06, 0xFE, 0xFF, 0xFF, 0xFF, 0x0F]
        );
        assert_eq!(
            enc(&Value::Int(i32::MIN)),
            vec![0x06, 0x80, 0x80, 0x80, 0x80, 0x08]
        );
    }

    #[test]
    fn golden_array_and_json() {
        let array = Value::Array(vec![Value::Int(1), Value::String("a".into())]);
        assert_eq!(
            enc(&array),
            vec![0x04, 0x02, 0x06, 0x01, 0x01, 0x01, 0x61]
        );
        assert_eq!(
            enc(&Value::Json(json!({"a": 1}))),
            vec![0x05, 0x07, b'{', b'"', b'a', b'"', b':', b'1', b'}']
        );
        assert_eq!(
            enc(&Value::Json(serde_json::Value::Null)),
            vec![0x05, 0x04, b'n', b'u', b'l', b'l']
        );
    }

    #[test]
    fn round_trips() {
        let values = vec![
            Value::Undefined,
            Value::String("hola ñandú".into()),
            Value::Buffer(vec![0, 1, 2, 255]),
            Value::VsBuffer(vec![9, 8, 7]),
            Value::Int(0),
            Value::Int(-1),
            Value::Int(i32::MIN),
            Value::Int(i32::MAX),
            Value::Json(json!({"k": [1, true, null, "x"], "f": 1.5})),
            Value::Array(vec![
                Value::Undefined,
                Value::Int(-300),
                Value::String("s".into()),
                Value::Array(vec![Value::Buffer(vec![42])]),
                Value::Json(json!([1, 2, 3])),
            ]),
        ];
        for value in values {
            let bytes = enc(&value);
            let mut input = bytes.as_slice();
            let decoded = decode(&mut input).unwrap();
            assert_eq!(decoded, value);
            assert!(input.is_empty());
        }
    }

    #[test]
    fn decode_advances_slice_with_multiple_values() {
        let mut bytes = Vec::new();
        encode(&Value::Int(5), &mut bytes);
        encode(&Value::String("x".into()), &mut bytes);
        encode(&Value::Json(json!({"a": 1})), &mut bytes);
        let mut input = bytes.as_slice();
        assert_eq!(decode(&mut input).unwrap(), Value::Int(5));
        assert_eq!(decode(&mut input).unwrap(), Value::String("x".into()));
        assert_eq!(decode(&mut input).unwrap(), Value::Json(json!({"a": 1})));
        assert!(input.is_empty());
    }

    #[test]
    fn truncated_at_every_byte_offset() {
        let values = vec![
            Value::Undefined,
            Value::String("abcdef".into()),
            Value::Buffer(vec![1, 2, 3, 4, 5]),
            Value::VsBuffer(vec![1, 2, 3]),
            Value::Array(vec![
                Value::Int(-1),
                Value::String("xyz".into()),
                Value::Json(json!({"a": [1, 2]})),
            ]),
            Value::Int(-2147483648),
            Value::Json(json!({"nested": {"x": true}})),
        ];
        for value in values {
            let bytes = enc(&value);
            for cut in 0..bytes.len() {
                let prefix = &bytes[..cut];
                assert!(
                    dec(prefix).is_err(),
                    "prefix {cut} of {value:?} should be truncated"
                );
            }
        }
    }

    #[test]
    fn hostile_lengths_do_not_allocate_or_panic() {
        // Array declares 2^31-1 elements with nothing after it.
        assert!(dec(&[0x04, 0xFF, 0xFF, 0xFF, 0xFF, 0x07]).is_err());
        // String declares huge length.
        assert!(dec(&[0x01, 0xFF, 0xFF, 0xFF, 0xFF, 0x07]).is_err());
        // Negative length.
        assert!(dec(&[0x01, 0xFF, 0xFF, 0xFF, 0xFF, 0x7F]).is_err());
        // Varint with continuation in the 5th byte.
        assert!(dec(&[0x06, 0x80, 0x80, 0x80, 0x80, 0x80, 0x00]).is_err());
        // Invalid JSON.
        assert!(dec(&[0x05, 0x01, b'{']).is_err());
        // Unknown tag.
        assert!(dec(&[0x07]).is_err());
    }

    #[test]
    fn array_nesting_limit() {
        // 64 nested arrays around Undefined is accepted.
        let mut nested = Vec::new();
        for _ in 0..64 {
            nested.extend_from_slice(&[0x04, 0x01]);
        }
        nested.push(0x00);
        assert!(dec(&nested).is_ok());
        // 65 nested arrays is rejected.
        let mut too_deep = Vec::new();
        for _ in 0..65 {
            too_deep.extend_from_slice(&[0x04, 0x01]);
        }
        too_deep.push(0x00);
        assert!(dec(&too_deep).is_err());
    }

    #[test]
    fn helpers() {
        assert_eq!(Value::String("a".into()).as_str(), Some("a"));
        assert_eq!(Value::Int(7).as_str(), None);
        assert_eq!(Value::Int(-3).as_i64(), Some(-3));
        assert_eq!(Value::Json(json!(42)).as_i64(), Some(42));
        assert_eq!(Value::Json(json!(1.5)).as_i64(), None);
        assert_eq!(Value::Buffer(vec![1]).as_bytes(), Some(&[1u8][..]));
        assert_eq!(Value::VsBuffer(vec![2]).as_bytes(), Some(&[2u8][..]));
        assert_eq!(Value::Array(vec![Value::Int(1)]).as_array().unwrap().len(), 1);
        assert_eq!(Value::Json(json!({"a": 1})).as_json(), Some(&json!({"a": 1})));
        assert!(Value::Undefined.as_json().is_none());

        assert_eq!(Value::Undefined.into_json(), json!(null));
        assert_eq!(Value::Buffer(vec![1]).into_json(), json!(null));
        assert_eq!(Value::VsBuffer(vec![1]).into_json(), json!(null));
        assert_eq!(Value::Int(5).into_json(), json!(5));
        assert_eq!(Value::String("s".into()).into_json(), json!("s"));
        assert_eq!(
            Value::Array(vec![Value::Int(1), Value::Undefined, Value::String("a".into())])
                .into_json(),
            json!([1, null, "a"])
        );
    }
}
