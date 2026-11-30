// MyBatis SQL 还原插件：把 MyBatis 日志中的 Preparing SQL 与 Parameters 还原成可执行 SQL。
// 遵循 RainDesk 插件 C ABI：info / invoke / free，apiVersion = 1。
use std::ffi::{CStr, CString, c_char};
use std::panic::{self, AssertUnwindSafe};

use serde_json::{Value, json};

const API_VERSION: u32 = 1;

#[derive(Debug, Clone)]
struct Statement {
    sql: String,
    params: Option<String>,
}

fn to_raw(value: Value) -> *mut c_char {
    let text = value.to_string();
    CString::new(text)
        .unwrap_or_else(|_| CString::new(r#"{"ok":false,"error":"结果包含 NUL 字符"}"#).unwrap())
        .into_raw()
}

fn read_c_string(ptr: *const c_char, default: &str) -> String {
    if ptr.is_null() {
        default.to_string()
    } else {
        unsafe { CStr::from_ptr(ptr) }.to_string_lossy().into_owned()
    }
}

fn find_marker(line: &str, marker: &str) -> Option<usize> {
    line.to_ascii_lowercase().find(&marker.to_ascii_lowercase())
}

fn looks_like_log_line(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    line.starts_with("==>")
        || line.starts_with("<==")
        || line.starts_with('[')
        || lower.starts_with("debug")
        || lower.starts_with("info")
        || lower.starts_with("warn")
        || lower.starts_with("error")
}

/// 从 MyBatis 日志中抽出一组或多组 Preparing / Parameters。
fn extract_statements(log: &str) -> Vec<Statement> {
    let normalized = log.replace("\r\n", "\n").replace('\r', "\n");
    let mut statements: Vec<Statement> = Vec::new();
    let mut current: Option<Statement> = None;

    for raw_line in normalized.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }

        if let Some(pos) = find_marker(line, "preparing:") {
            if let Some(prev) = current.take() {
                statements.push(prev);
            }
            current = Some(Statement {
                sql: line[pos + "preparing:".len()..].trim().to_string(),
                params: None,
            });
            continue;
        }

        if let Some(pos) = find_marker(line, "parameters:") {
            if let Some(stmt) = current.as_mut() {
                stmt.params = Some(line[pos + "parameters:".len()..].trim().to_string());
                statements.push(current.take().unwrap());
            }
            continue;
        }

        // Preparing 后可能被日志框架折行，把非日志前缀的行继续拼回 SQL。
        if let Some(stmt) = current.as_mut() {
            if stmt.params.is_none() && !looks_like_log_line(line) {
                if !stmt.sql.is_empty() {
                    stmt.sql.push('\n');
                }
                stmt.sql.push_str(line);
            }
        }
    }

    if let Some(stmt) = current.take() {
        statements.push(stmt);
    }

    statements
}

/// 按逗号切分参数，但忽略括号/方括号及引号内部的逗号。
fn split_parameters(text: &str) -> Vec<String> {
    let text = text.trim();
    if text.is_empty() {
        return Vec::new();
    }

    let mut parts = Vec::new();
    let mut start = 0usize;
    let mut depth = 0i32;
    let mut quote: Option<char> = None;

    for (idx, ch) in text.char_indices() {
        match ch {
            '\'' | '"' => {
                if quote == Some(ch) {
                    quote = None;
                } else if quote.is_none() {
                    quote = Some(ch);
                }
            }
            '(' | '[' => {
                if quote.is_none() {
                    depth += 1;
                }
            }
            ')' | ']' => {
                if quote.is_none() && depth > 0 {
                    depth -= 1;
                }
            }
            ',' if quote.is_none() && depth == 0 => {
                parts.push(text[start..idx].trim().to_string());
                start = idx + 1;
            }
            _ => {}
        }
    }
    parts.push(text[start..].trim().to_string());

    parts.into_iter().filter(|p| !p.is_empty()).collect()
}

fn looks_numeric(value: &str) -> bool {
    value.parse::<f64>().is_ok()
}

fn looks_boolean(value: &str) -> bool {
    matches!(value.to_ascii_lowercase().as_str(), "true" | "false")
}

/// 把 `1(Integer)` 拆成值 `1` 和类型 `Integer`；没有类型时做简单推断。
fn parse_parameter(token: &str) -> (String, String) {
    let token = token.trim();
    if let Some(idx) = token.rfind('(') {
        if token.ends_with(')') && idx + 1 < token.len() {
            let value = token[..idx].trim();
            let type_name = token[idx + 1..token.len() - 1].trim();
            if !type_name.is_empty() {
                return (value.to_string(), type_name.to_string());
            }
        }
    }

    let value = token.to_string();
    let inferred = if value.eq_ignore_ascii_case("null") {
        "null"
    } else if looks_numeric(&value) {
        "number"
    } else if looks_boolean(&value) {
        "boolean"
    } else {
        "string"
    };
    (value, inferred.to_string())
}

fn is_numeric_type(t: &str) -> bool {
    matches!(
        t,
        "byte"
            | "short"
            | "int"
            | "integer"
            | "long"
            | "float"
            | "double"
            | "decimal"
            | "bigdecimal"
            | "biginteger"
            | "number"
            | "atomicinteger"
            | "atomiclong"
    )
}

fn is_boolean_type(t: &str) -> bool {
    matches!(t, "bool" | "boolean")
}

fn is_quoted_type(t: &str) -> bool {
    t == "string"
        || t == "char"
        || t == "character"
        || t == "uuid"
        || t == "enum"
        || t == "clob"
        || t == "blob"
        || t == "binary"
        || t.contains("date")
        || t.contains("time")
        || t.contains("[]")
}

fn quote_literal(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

/// 按类型把参数值转换成 SQL 字面量。
fn literal_for(value: &str, type_name: &str) -> String {
    let value = value.trim();
    let type_name = type_name.trim();

    if value.is_empty() || value.eq_ignore_ascii_case("null") || type_name.eq_ignore_ascii_case("null") {
        return "null".to_string();
    }

    let t = type_name.to_ascii_lowercase();
    if is_numeric_type(&t) || (t.is_empty() && looks_numeric(value)) {
        return value.to_string();
    }
    if is_boolean_type(&t) || (t.is_empty() && looks_boolean(value)) {
        return value.to_ascii_lowercase();
    }
    if is_quoted_type(&t) || !looks_numeric(value) {
        return quote_literal(value);
    }

    value.to_string()
}

/// 替换 SQL 中不在单引号字符串里的 `?`。
fn restore_sql(sql: &str, literals: &[String]) -> (String, usize, usize) {
    let chars: Vec<char> = sql.chars().collect();
    let mut out = String::with_capacity(sql.len());
    let mut in_quote = false;
    let mut placeholder_count = 0usize;
    let mut replaced = 0usize;
    let mut i = 0usize;

    while i < chars.len() {
        let ch = chars[i];
        if ch == '\'' {
            out.push(ch);
            if in_quote && i + 1 < chars.len() && chars[i + 1] == '\'' {
                out.push(chars[i + 1]);
                i += 2;
                continue;
            }
            in_quote = !in_quote;
            i += 1;
            continue;
        }
        if ch == '?' && !in_quote {
            placeholder_count += 1;
            if replaced < literals.len() {
                out.push_str(&literals[replaced]);
                replaced += 1;
            } else {
                out.push(ch);
            }
            i += 1;
            continue;
        }
        out.push(ch);
        i += 1;
    }

    (out, placeholder_count, replaced)
}

fn restore_statement(stmt: &Statement) -> Value {
    let tokens = split_parameters(stmt.params.as_deref().unwrap_or(""));
    let literals: Vec<String> = tokens
        .iter()
        .map(|token| {
            let (value, type_name) = parse_parameter(token);
            literal_for(&value, &type_name)
        })
        .collect();

    let (sql, placeholder_count, restored) = restore_sql(&stmt.sql, &literals);
    let warning = if placeholder_count != tokens.len() {
        Some(format!(
            "占位符 {} 个、参数 {} 个，已还原 {} 个；请检查日志是否完整",
            placeholder_count,
            tokens.len(),
            restored
        ))
    } else {
        None
    };

    json!({
        "sql": sql,
        "originalSql": stmt.sql,
        "placeholderCount": placeholder_count,
        "parameterCount": tokens.len(),
        "restored": restored,
        "warning": warning,
    })
}

fn help_value() -> Value {
    json!({
        "ok": true,
        "message": "把 MyBatis 的 Preparing/Parameters 日志粘进 log 字段；也可直接传 sql + parameters。支持一次粘多条日志。",
        "example": {
            "log": "==>  Preparing: SELECT * FROM user WHERE id = ? AND name = ?\n==> Parameters: 1(Integer), tom(String)\n<==      Total: 1"
        },
        "alternative": {
            "sql": "SELECT * FROM user WHERE id = ? AND name = ?",
            "parameters": "1(Integer), tom(String)"
        },
        "rules": [
            "数字/布尔类型不加引号，字符串/日期/时间/UUID 加单引号并转义内部单引号",
            "null 还原为 null",
            "字符串字面量中的 ? 不会被误替换",
            "占位符与参数数量不一致时会返回 warning"
        ]
    })
}

fn handle_action(action: &str, args_text: &str) -> Value {
    let parsed: Value = serde_json::from_str(args_text).unwrap_or(Value::Null);

    match action {
        "restore" | "restore_sql" => {
            let statements = if let Some(log) = parsed.get("log").and_then(Value::as_str) {
                extract_statements(log)
            } else {
                let sql = parsed.get("sql").and_then(Value::as_str).unwrap_or("");
                let params = parsed
                    .get("parameters")
                    .or_else(|| parsed.get("params"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                if sql.trim().is_empty() {
                    return json!({ "ok": false, "error": "请提供 log，或同时提供 sql 与 parameters" });
                }
                vec![Statement {
                    sql: sql.to_string(),
                    params: Some(params.to_string()),
                }]
            };

            if statements.is_empty() {
                return json!({
                    "ok": false,
                    "error": "未从日志中找到 Preparing / Parameters 行，可参考“使用说明”动作",
                });
            }

            let restored: Vec<Value> = statements.iter().map(restore_statement).collect();
            let first_sql = restored
                .first()
                .and_then(|item| item.get("sql"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let warnings: Vec<String> = restored
                .iter()
                .filter_map(|item| item.get("warning").and_then(Value::as_str).map(str::to_string))
                .collect();

            json!({
                "ok": true,
                "sql": first_sql,
                "count": restored.len(),
                "statements": restored,
                "warnings": warnings,
            })
        }
        "help" => help_value(),
        _ => json!({ "ok": false, "error": format!("未知动作: {action}") }),
    }
}

#[no_mangle]
pub extern "C" fn raindesk_plugin_info() -> *mut c_char {
    let manifest = json!({
        "id": "mybatis-sql-restorer",
        "name": "mybatis还原sql",
        "version": "1.0.0",
        "description": "把 MyBatis 日志里的 Preparing SQL 与 Parameters 还原为可执行 SQL，支持一次还原多条日志。",
        "author": "RainDesk",
        "icon": "🗃️",
        "apiVersion": API_VERSION,
        "actions": [
            { "id": "restore", "name": "还原 SQL", "description": "从日志还原 SQL；参数可用 log，或 sql + parameters" },
            { "id": "help", "name": "使用说明", "description": "查看输入示例与类型转换规则" }
        ]
    });
    to_raw(manifest)
}

#[no_mangle]
pub extern "C" fn raindesk_plugin_init(_ctx: *const c_char) -> i32 {
    0
}

#[no_mangle]
pub extern "C" fn raindesk_plugin_invoke(
    action: *const c_char,
    args: *const c_char,
) -> *mut c_char {
    let action_text = read_c_string(action, "");
    let args_text = read_c_string(args, "{}");

    let result = panic::catch_unwind(AssertUnwindSafe(|| handle_action(&action_text, &args_text)))
        .unwrap_or_else(|_| json!({ "ok": false, "error": "插件内部发生 panic" }));

    to_raw(result)
}

#[no_mangle]
pub unsafe extern "C" fn raindesk_plugin_free(ptr: *mut c_char) {
    if !ptr.is_null() {
        drop(CString::from_raw(ptr));
    }
}

#[no_mangle]
pub extern "C" fn raindesk_plugin_shutdown() {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_and_restores_typical_log() {
        let log = "==>  Preparing: SELECT * FROM user WHERE id = ? AND name = ?\n==> Parameters: 1(Integer), tom(String)\n<==      Total: 1";
        let statements = extract_statements(log);
        assert_eq!(statements.len(), 1);
        let result = restore_statement(&statements[0]);
        assert_eq!(result["sql"], "SELECT * FROM user WHERE id = 1 AND name = 'tom'");
        assert_eq!(result["parameterCount"], 2);
        assert_eq!(result["placeholderCount"], 2);
    }

    #[test]
    fn skips_question_mark_inside_string_literal() {
        let (sql, placeholders, replaced) =
            restore_sql("SELECT * FROM t WHERE title = 'what?' AND id = ?", &["7".into()]);
        assert_eq!(sql, "SELECT * FROM t WHERE title = 'what?' AND id = 7");
        assert_eq!(placeholders, 1);
        assert_eq!(replaced, 1);
    }

    #[test]
    fn splits_parameters_with_comma_inside_brackets() {
        let parts = split_parameters("[1, 2](Integer[]), abc(String)");
        assert_eq!(parts, vec!["[1, 2](Integer[])", "abc(String)"]);
    }

    #[test]
    fn converts_literals_by_type() {
        assert_eq!(literal_for("null", "null"), "null");
        assert_eq!(literal_for("o'brien", "String"), "'o''brien'");
        assert_eq!(
            literal_for("2024-01-01 10:00:00.0", "Timestamp"),
            "'2024-01-01 10:00:00.0'"
        );
        assert_eq!(literal_for("42", "Long"), "42");
        assert_eq!(literal_for("true", "Boolean"), "true");
    }

    #[test]
    fn extracts_multiple_statements() {
        let log = "==> Preparing: SELECT ?\n==> Parameters: 1(Integer)\n==> Preparing: UPDATE t SET a=?\n==> Parameters: x(String)\n";
        let statements = extract_statements(log);
        assert_eq!(statements.len(), 2);
        assert_eq!(restore_statement(&statements[0])["sql"], "SELECT 1");
        assert_eq!(restore_statement(&statements[1])["sql"], "UPDATE t SET a='x'");
    }
}
