// RainDesk MySQL 数据库驱动：实现 db-drivers/README.md 约定的 C ABI。
// 遵循 CString::into_raw 分配 / raindesk_db_free 释放的内存约定，panic 不跨 FFI。
use std::collections::HashMap;
use std::ffi::{CStr, CString, c_char};
use std::panic::{self, AssertUnwindSafe};
use std::sync::{Mutex, OnceLock};

use mysql::prelude::{Protocol, Queryable};
use mysql::{OptsBuilder, PooledConn, Value as MyValue, params::Params};
use serde_json::{Value, json};

const API_VERSION: u32 = 1;

static CONNS: OnceLock<Mutex<HashMap<String, PooledConn>>> = OnceLock::new();
static NEXT_ID: OnceLock<Mutex<u64>> = OnceLock::new();

fn conns() -> &'static Mutex<HashMap<String, PooledConn>> {
    CONNS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn to_raw(value: Value) -> *mut c_char {
    let text = value.to_string();
    CString::new(text)
        .unwrap_or_else(|_| CString::new(r#"{"ok":false,"error":"结果包含 NUL 字符"}"#).unwrap())
        .into_raw()
}

fn fail(error: impl Into<String>) -> *mut c_char {
    to_raw(json!({ "ok": false, "error": error.into() }))
}

fn read_c(ptr: *const c_char) -> String {
    if ptr.is_null() {
        String::new()
    } else {
        unsafe { CStr::from_ptr(ptr) }.to_string_lossy().into_owned()
    }
}

fn next_handle() -> Result<String, String> {
    let mut guard = NEXT_ID
        .get_or_init(|| Mutex::new(0))
        .lock()
        .map_err(|e| e.to_string())?;
    *guard += 1;
    Ok(format!("mysql_{}", *guard))
}

/// SQL 参数统一为字符串或 null，按位置绑定。
fn to_mysql_params(raw: &str) -> Vec<MyValue> {
    let parsed: Vec<Value> = serde_json::from_str(raw).unwrap_or_default();
    parsed
        .into_iter()
        .map(|v| match v {
            Value::Null => MyValue::NULL,
            Value::String(s) => MyValue::Bytes(s.into_bytes()),
            other => MyValue::Bytes(other.to_string().into_bytes()),
        })
        .collect()
}

/// 查询结果统一转成字符串：NULL 为空串，二进制按 UTF-8 宽松解码。
fn value_to_text(value: &MyValue) -> String {
    match value {
        MyValue::NULL => String::new(),
        MyValue::Bytes(bytes) => String::from_utf8_lossy(bytes).into_owned(),
        MyValue::Int(v) => v.to_string(),
        MyValue::UInt(v) => v.to_string(),
        MyValue::Float(v) => v.to_string(),
        MyValue::Double(v) => v.to_string(),
        MyValue::Date(y, mo, d, h, mi, s, us) => {
            if *h == 0 && *mi == 0 && *s == 0 && *us == 0 {
                format!("{y:04}-{mo:02}-{d:02}")
            } else {
                format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}:{s:02}.{us:06}")
            }
        }
        MyValue::Time(neg, days, h, mi, s, us) => format!(
            "{}{days} {h:02}:{mi:02}:{s:02}.{us:06}",
            if *neg { "-" } else { "" }
        ),
    }
}

#[no_mangle]
pub extern "C" fn raindesk_db_info() -> *mut c_char {
    to_raw(json!({
        "apiVersion": API_VERSION,
        "name": "mysql",
        "displayName": "MySQL",
        "description": "MySQL 数据库驱动，支持连接参数、占位符绑定、事务与查询导出"
    }))
}

#[no_mangle]
pub extern "C" fn raindesk_db_connect(config: *const c_char) -> *mut c_char {
    let result = panic::catch_unwind(AssertUnwindSafe(|| -> Result<String, String> {
        let raw = read_c(config);
        let cfg: Value = serde_json::from_str(&raw).map_err(|e| format!("连接参数 JSON 无效：{e}"))?;
        let host = cfg.get("host").and_then(Value::as_str).unwrap_or("127.0.0.1");
        let port = cfg.get("port").and_then(Value::as_u64).unwrap_or(3306) as u16;
        let mut builder = OptsBuilder::new().ip_or_hostname(Some(host)).tcp_port(port);
        if let Some(v) = cfg.get("database").and_then(Value::as_str) {
            builder = builder.db_name(Some(v));
        }
        if let Some(v) = cfg.get("user").and_then(Value::as_str) {
            builder = builder.user(Some(v));
        }
        if let Some(v) = cfg.get("password").and_then(Value::as_str) {
            builder = builder.pass(Some(v));
        }
        let pool = mysql::Pool::new(builder).map_err(|e| format!("创建连接池失败：{e}"))?;
        let conn = pool.get_conn().map_err(|e| format!("连接 MySQL 失败：{e}"))?;
        let handle = next_handle()?;
        conns()
            .lock()
            .map_err(|e| e.to_string())?
            .insert(handle.clone(), conn);
        Ok(handle)
    }));
    match result {
        Ok(Ok(handle)) => to_raw(json!({ "ok": true, "handle": handle })),
        Ok(Err(e)) => fail(e),
        Err(_) => fail("驱动内部异常"),
    }
}

#[no_mangle]
pub extern "C" fn raindesk_db_exec(
    handle: *const c_char,
    sql: *const c_char,
    params: *const c_char,
) -> *mut c_char {
    let result = panic::catch_unwind(AssertUnwindSafe(|| -> Result<Value, String> {
        let key = read_c(handle);
        let statement = read_c(sql);
        let values = to_mysql_params(&read_c(params));
        let mut guard = conns().lock().map_err(|e| e.to_string())?;
        let conn = guard
            .get_mut(&key)
            .ok_or_else(|| format!("连接句柄 {key} 不存在，请重新连接"))?;
        // USE / CREATE / SET 等语句不支持预编译协议，无参数时直接执行。
        if values.is_empty() {
            conn.query_drop(statement)
                .map_err(|e| format!("执行 SQL 失败：{e}"))?;
        } else {
            conn.exec_drop(statement, Params::Positional(values))
                .map_err(|e| format!("执行 SQL 失败：{e}"))?;
        }
        let affected = conn.affected_rows();
        Ok(json!({ "ok": true, "affected": affected }))
    }));
    match result {
        Ok(Ok(value)) => to_raw(value),
        Ok(Err(e)) => fail(e),
        Err(_) => fail("驱动内部异常"),
    }
}

/// 从 QueryResult 提取列名与结果行；零结果行时列元数据依然可用。
fn collect_query<T: Protocol>(
    result: &mut mysql::QueryResult<'_, '_, '_, T>,
) -> Result<(Vec<String>, Vec<Vec<String>>), String> {
    let columns: Vec<String> = result
        .columns()
        .as_ref()
        .iter()
        .map(|col| col.name_str().into_owned())
        .collect();
    let rows: Vec<Vec<String>> = result
        .by_ref()
        .map(|row| {
            let row = row.map_err(|e| format!("读取查询结果失败：{e}"))?;
            Ok((0..row.len())
                .map(|i| row.as_ref(i).map(value_to_text).unwrap_or_default())
                .collect())
        })
        .collect::<Result<Vec<Vec<String>>, String>>()?;
    Ok((columns, rows))
}

/// 执行 SELECT 并返回列名与字符串化的结果行，供「数据库导出文本」使用。
#[no_mangle]
pub extern "C" fn raindesk_db_query(
    handle: *const c_char,
    sql: *const c_char,
    params: *const c_char,
) -> *mut c_char {
    let result = panic::catch_unwind(AssertUnwindSafe(|| -> Result<Value, String> {
        let key = read_c(handle);
        let statement = read_c(sql);
        let values = to_mysql_params(&read_c(params));
        let mut guard = conns().lock().map_err(|e| e.to_string())?;
        let conn = guard
            .get_mut(&key)
            .ok_or_else(|| format!("连接句柄 {key} 不存在，请重新连接"))?;
        // 用 query_iter/exec_iter 可在零结果行时仍拿到列元数据，导出空结果也能写出表头。
        let (columns, out_rows) = if values.is_empty() {
            collect_query(
                &mut conn
                    .query_iter(&statement)
                    .map_err(|e| format!("执行查询失败：{e}"))?,
            )?
        } else {
            collect_query(
                &mut conn
                    .exec_iter(&statement, Params::Positional(values))
                    .map_err(|e| format!("执行查询失败：{e}"))?,
            )?
        };
        Ok(json!({ "ok": true, "columns": columns, "rows": out_rows }))
    }));
    match result {
        Ok(Ok(value)) => to_raw(value),
        Ok(Err(e)) => fail(e),
        Err(_) => fail("驱动内部异常"),
    }
}

fn exec_simple(handle: *const c_char, sql: &str) -> *mut c_char {
    let result = panic::catch_unwind(AssertUnwindSafe(|| -> Result<(), String> {
        let key = read_c(handle);
        let mut guard = conns().lock().map_err(|e| e.to_string())?;
        let conn = guard
            .get_mut(&key)
            .ok_or_else(|| format!("连接句柄 {key} 不存在，请重新连接"))?;
        conn.query_drop(sql).map_err(|e| format!("{sql} 失败：{e}"))
    }));
    match result {
        Ok(Ok(())) => to_raw(json!({ "ok": true })),
        Ok(Err(e)) => fail(e),
        Err(_) => fail("驱动内部异常"),
    }
}

#[no_mangle]
pub extern "C" fn raindesk_db_begin(handle: *const c_char) -> *mut c_char {
    exec_simple(handle, "START TRANSACTION")
}

#[no_mangle]
pub extern "C" fn raindesk_db_commit(handle: *const c_char) -> *mut c_char {
    exec_simple(handle, "COMMIT")
}

#[no_mangle]
pub extern "C" fn raindesk_db_rollback(handle: *const c_char) -> *mut c_char {
    exec_simple(handle, "ROLLBACK")
}

#[no_mangle]
pub extern "C" fn raindesk_db_close(handle: *const c_char) -> i32 {
    let key = read_c(handle);
    match conns().lock() {
        Ok(mut guard) => {
            guard.remove(&key);
            0
        }
        Err(_) => 1,
    }
}

#[no_mangle]
pub unsafe extern "C" fn raindesk_db_free(ptr: *mut c_char) {
    if !ptr.is_null() {
        drop(CString::from_raw(ptr));
    }
}
