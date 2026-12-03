// RainDesk Oracle 数据库驱动：实现 db-drivers/README.md 约定的 C ABI。
// 运行时需要本机已安装 Oracle Instant Client（或完整客户端），并配置好 PATH / TNS_ADMIN。
use std::collections::HashMap;
use std::ffi::{CStr, CString, c_char};
use std::panic::{self, AssertUnwindSafe};
use std::sync::{Mutex, OnceLock};

use oracle::{Connection, Row};
use oracle::sql_type::ToSql;
use serde_json::{Value, json};

const API_VERSION: u32 = 1;

static CONNS: OnceLock<Mutex<HashMap<String, Connection>>> = OnceLock::new();
static NEXT_ID: OnceLock<Mutex<u64>> = OnceLock::new();

fn conns() -> &'static Mutex<HashMap<String, Connection>> {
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
    Ok(format!("oracle_{}", *guard))
}

/// Oracle 用 :p1 / :p2 绑定，把统一占位符 ? 转写，跳过引号内的问号。
fn convert_placeholders(sql: &str) -> String {
    let mut out = String::with_capacity(sql.len() + 8);
    let mut quote: Option<char> = None;
    let mut index = 0usize;
    for ch in sql.chars() {
        match ch {
            '\'' | '"' => {
                if quote == Some(ch) {
                    quote = None;
                } else if quote.is_none() {
                    quote = Some(ch);
                }
                out.push(ch);
            }
            '?' if quote.is_none() => {
                index += 1;
                out.push_str(&format!(":p{index}"));
            }
            _ => out.push(ch),
        }
    }
    out
}

fn oracle_params(raw: &str) -> Vec<Option<String>> {
    let parsed: Vec<Value> = serde_json::from_str(raw).unwrap_or_default();
    parsed
        .into_iter()
        .map(|v| match v {
            Value::Null => None,
            Value::String(s) => Some(s),
            other => Some(other.to_string()),
        })
        .collect()
}

#[no_mangle]
pub extern "C" fn raindesk_db_info() -> *mut c_char {
    to_raw(json!({
        "apiVersion": API_VERSION,
        "name": "oracle",
        "displayName": "Oracle",
        "description": "Oracle 数据库驱动，需要本机 Oracle Instant Client，支持查询导出"
    }))
}

#[no_mangle]
pub extern "C" fn raindesk_db_connect(config: *const c_char) -> *mut c_char {
    let result = panic::catch_unwind(AssertUnwindSafe(|| -> Result<String, String> {
        let raw = read_c(config);
        let cfg: Value = serde_json::from_str(&raw).map_err(|e| format!("连接参数 JSON 无效：{e}"))?;
        let user = cfg
            .get("user")
            .and_then(Value::as_str)
            .ok_or_else(|| "缺少 user".to_string())?;
        let password = cfg
            .get("password")
            .and_then(Value::as_str)
            .ok_or_else(|| "缺少 password".to_string())?;
        let connect_string = cfg
            .get("connectString")
            .and_then(Value::as_str)
            .map(str::to_string)
            .or_else(|| {
                let host = cfg.get("host").and_then(Value::as_str)?;
                let port = cfg.get("port").and_then(Value::as_u64).unwrap_or(1521);
                let service = cfg.get("serviceName").and_then(Value::as_str)?;
                Some(format!("{host}:{port}/{service}"))
            })
            .ok_or_else(|| "缺少 connectString，或 host + serviceName".to_string())?;

        let conn = Connection::connect(user, password, &connect_string)
            .map_err(|e| format!("连接 Oracle 失败：{e}；请确认已安装 Oracle Instant Client 且连接串正确"))?;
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
        let statement = convert_placeholders(&read_c(sql));
        let owned = oracle_params(&read_c(params));
        let values: Vec<&dyn ToSql> = owned.iter().map(|v| v as &dyn ToSql).collect();
        let mut guard = conns().lock().map_err(|e| e.to_string())?;
        let conn = guard
            .get_mut(&key)
            .ok_or_else(|| format!("连接句柄 {key} 不存在，请重新连接"))?;
        let stmt = conn
            .execute(&statement, values.as_slice())
            .map_err(|e| format!("执行 SQL 失败：{e}"))?;
        let affected = stmt.row_count().unwrap_or(0);
        Ok(json!({ "ok": true, "affected": affected }))
    }));
    match result {
        Ok(Ok(value)) => to_raw(value),
        Ok(Err(e)) => fail(e),
        Err(_) => fail("驱动内部异常"),
    }
}

/// Oracle 值转字符串：NULL 为空串；无法直接转字符串时再尝试 String，最后留空。
fn oracle_value_text(row: &Row, index: usize) -> String {
    match row.get::<usize, Option<String>>(index) {
        Ok(Some(text)) => text,
        Ok(None) => String::new(),
        Err(_) => row.get::<usize, String>(index).unwrap_or_default(),
    }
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
        let statement = convert_placeholders(&read_c(sql));
        let owned = oracle_params(&read_c(params));
        let values: Vec<&dyn ToSql> = owned.iter().map(|v| v as &dyn ToSql).collect();
        let mut guard = conns().lock().map_err(|e| e.to_string())?;
        let conn = guard
            .get_mut(&key)
            .ok_or_else(|| format!("连接句柄 {key} 不存在，请重新连接"))?;
        // 先取 ResultSet 的列元数据，零结果行时也能导出表头。
        let mut result = conn
            .query(&statement, values.as_slice())
            .map_err(|e| format!("执行查询失败：{e}"))?;
        let columns: Vec<String> = result
            .column_info()
            .iter()
            .map(|info| info.name().to_string())
            .collect();
        let rows: Vec<Row> = result
            .by_ref()
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("读取查询结果失败：{e}"))?;
        let width = columns.len();
        let out_rows: Vec<Vec<String>> = rows
            .iter()
            .map(|row| {
                (0..width)
                    .map(|i| oracle_value_text(row, i))
                    .collect()
            })
            .collect();
        Ok(json!({ "ok": true, "columns": columns, "rows": out_rows }))
    }));
    match result {
        Ok(Ok(value)) => to_raw(value),
        Ok(Err(e)) => fail(e),
        Err(_) => fail("驱动内部异常"),
    }
}

fn simple_tx(handle: *const c_char, commit: bool) -> *mut c_char {
    let result = panic::catch_unwind(AssertUnwindSafe(|| -> Result<(), String> {
        let key = read_c(handle);
        let mut guard = conns().lock().map_err(|e| e.to_string())?;
        let conn = guard
            .get_mut(&key)
            .ok_or_else(|| format!("连接句柄 {key} 不存在，请重新连接"))?;
        if commit {
            conn.commit().map_err(|e| format!("提交失败：{e}"))?;
        } else {
            conn.rollback().map_err(|e| format!("回滚失败：{e}"))?;
        }
        Ok(())
    }));
    match result {
        Ok(Ok(())) => to_raw(json!({ "ok": true })),
        Ok(Err(e)) => fail(e),
        Err(_) => fail("驱动内部异常"),
    }
}

#[no_mangle]
pub extern "C" fn raindesk_db_begin(handle: *const c_char) -> *mut c_char {
    // Oracle 的 DML 隐式开启事务，无需显式 begin。
    let key = read_c(handle);
    let exists = conns()
        .lock()
        .map(|guard| guard.contains_key(&key))
        .unwrap_or(false);
    if exists {
        to_raw(json!({ "ok": true }))
    } else {
        fail(format!("连接句柄 {key} 不存在，请重新连接"))
    }
}

#[no_mangle]
pub extern "C" fn raindesk_db_commit(handle: *const c_char) -> *mut c_char {
    simple_tx(handle, true)
}

#[no_mangle]
pub extern "C" fn raindesk_db_rollback(handle: *const c_char) -> *mut c_char {
    simple_tx(handle, false)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_placeholders() {
        assert_eq!(
            convert_placeholders("INSERT INTO t VALUES (?, ?)"),
            "INSERT INTO t VALUES (:p1, :p2)"
        );
    }

    #[test]
    fn ignores_question_marks_inside_quotes() {
        assert_eq!(
            convert_placeholders("SELECT '?' FROM t WHERE id = ?"),
            "SELECT '?' FROM t WHERE id = :p1"
        );
    }

    #[test]
    fn parses_params_with_null() {
        assert_eq!(
            oracle_params(r#"["1","tom",null]"#),
            vec![Some("1".to_string()), Some("tom".to_string()), None]
        );
    }
}
