//! Minimal JSON-RPC 2.0 message construction.

use serde_json::{json, Value};

pub const PARSE_ERROR: i64 = -32700;
pub const INVALID_REQUEST: i64 = -32600;
pub const METHOD_NOT_FOUND: i64 = -32601;
pub const INVALID_PARAMS: i64 = -32602;
pub const INTERNAL_ERROR: i64 = -32603;
pub const SESSION_NOT_INITIALIZED: i64 = -32001;
pub const UNSUPPORTED_PROTOCOL_VERSION: i64 = -32022;

pub fn success(id: Value, result: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result,
    })
}

pub fn error(id: Value, code: i64, message: impl Into<String>) -> Value {
    let message: String = message.into();
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": message,
        },
    })
}

pub fn error_with_data(id: Value, code: i64, message: impl Into<String>, data: Value) -> Value {
    let message: String = message.into();
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": message,
            "data": data,
        },
    })
}

pub fn parse_error() -> Value {
    error(Value::Null, PARSE_ERROR, "Parse error")
}
