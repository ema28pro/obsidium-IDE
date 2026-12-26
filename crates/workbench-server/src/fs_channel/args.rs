//! Lectura de los argumentos de cada llamada.

use super::*;

pub(super) fn as_args(arg: &Value) -> Result<&[Value], IpcError> {
    match arg {
        Value::Array(items) => Ok(items.as_slice()),
        _ => Err(fs_error(FsErrorCode::Unknown, "Expected array arguments")),
    }
}

pub(super) fn arg_at<'a>(args: &'a [Value], idx: usize) -> Result<&'a Value, IpcError> {
    args.get(idx)
        .ok_or_else(|| fs_error(FsErrorCode::Unknown, format!("Missing argument at index {idx}")))
}

pub(super) fn opt_json_object(args: &[Value], idx: usize) -> Option<&JsonMap<String, JsonValue>> {
    match args.get(idx) {
        Some(Value::Json(JsonValue::Object(map))) => Some(map),
        _ => None,
    }
}

pub(super) fn value_as_string(val: &Value) -> Result<String, IpcError> {
    match val {
        Value::String(s) => Ok(s.clone()),
        Value::Json(JsonValue::String(s)) => Ok(s.clone()),
        _ => Err(fs_error(FsErrorCode::Unknown, "Expected string argument")),
    }
}

pub(super) fn value_as_id_string(val: &Value) -> Result<String, IpcError> {
    match val {
        Value::String(s) => Ok(s.clone()),
        Value::Int(n) => Ok(n.to_string()),
        Value::Json(JsonValue::String(s)) => Ok(s.clone()),
        Value::Json(JsonValue::Number(n)) => Ok(n.to_string()),
        _ => Err(fs_error(FsErrorCode::Unknown, "Expected string or number ID")),
    }
}

pub(super) fn value_as_i32(val: &Value) -> Result<i32, IpcError> {
    match val {
        Value::Int(n) => Ok(*n),
        Value::Json(JsonValue::Number(n)) => n
            .as_i64()
            .and_then(|v| i32::try_from(v).ok())
            .ok_or_else(|| fs_error(FsErrorCode::Unknown, "Integer out of i32 range")),
        _ => Err(fs_error(FsErrorCode::Unknown, "Expected integer argument")),
    }
}

pub(super) fn value_as_u64(val: &Value) -> Result<u64, IpcError> {
    match val {
        Value::Int(n) if *n >= 0 => Ok(*n as u64),
        Value::Json(JsonValue::Number(n)) => n
            .as_u64()
            .or_else(|| n.as_f64().filter(|f| *f >= 0.0 && f.fract() == 0.0).map(|f| f as u64))
            .ok_or_else(|| fs_error(FsErrorCode::Unknown, "Expected non-negative integer")),
        _ => Err(fs_error(
            FsErrorCode::Unknown,
            "Expected non-negative integer argument",
        )),
    }
}

pub(super) fn value_as_bytes(val: &Value) -> Result<&[u8], IpcError> {
    match val {
        Value::VsBuffer(b) | Value::Buffer(b) => Ok(b.as_slice()),
        _ => Err(fs_error(FsErrorCode::Unknown, "Expected buffer argument")),
    }
}

pub(super) fn json_bool(map: Option<&JsonMap<String, JsonValue>>, key: &str, default: bool) -> bool {
    map.and_then(|m| m.get(key))
        .and_then(|v| v.as_bool())
        .unwrap_or(default)
}

pub(super) fn json_u64(map: Option<&JsonMap<String, JsonValue>>, key: &str) -> Option<u64> {
    map.and_then(|m| m.get(key)).and_then(|v| {
        v.as_u64()
            .or_else(|| v.as_f64().filter(|f| *f >= 0.0 && f.fract() == 0.0).map(|f| f as u64))
    })
}

pub(super) fn json_atomic_postfix(map: Option<&JsonMap<String, JsonValue>>) -> Result<Option<String>, IpcError> {
    let Some(val) = map.and_then(|m| m.get("atomic")) else {
        return Ok(None);
    };
    match val {
        JsonValue::Bool(false) | JsonValue::Null => Ok(None),
        JsonValue::Object(atomic_obj) => {
            let Some(postfix) = atomic_obj.get("postfix").and_then(|v| v.as_str()) else {
                return Ok(None);
            };
            if postfix.is_empty() {
                return Ok(None);
            }
            if postfix.contains('/') || postfix.contains('\\') || postfix.contains('\0') {
                return Err(fs_error(
                    FsErrorCode::Unknown,
                    "Invalid atomic postfix",
                ));
            }
            Ok(Some(postfix.to_string()))
        }
        _ => Ok(None),
    }
}
