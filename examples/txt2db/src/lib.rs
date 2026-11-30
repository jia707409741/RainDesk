// 文本导入数据库小工具：按 |+| 分割 txt 行，按自定义列逐行入库。
// 数据库访问全部通过 db-drivers 目录下的驱动 DLL 完成，可切换 MySQL / Oracle / 自定义驱动。
// 遵循 RainDesk 插件 C ABI：info / invoke / free（apiVersion = 1），panic 不跨 FFI。
use std::ffi::{CStr, CString, c_char};
use std::fs;
use std::panic::{self, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use libloading::{Library, Symbol};
use serde_json::{Value, json};

const API_VERSION: u32 = 1;

static DATA_DIR: OnceLock<String> = OnceLock::new();

type InfoFn = unsafe extern "C" fn() -> *mut c_char;
type ConnectFn = unsafe extern "C" fn(*const c_char) -> *mut c_char;
type ExecFn = unsafe extern "C" fn(*const c_char, *const c_char, *const c_char) -> *mut c_char;
type TxFn = unsafe extern "C" fn(*const c_char) -> *mut c_char;
type CloseFn = unsafe extern "C" fn(*const c_char) -> i32;
type FreeFn = unsafe extern "C" fn(*mut c_char);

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

fn driver_dir() -> PathBuf {
    Path::new(DATA_DIR.get().map(String::as_str).unwrap_or("")).join("db-drivers")
}

fn is_library(path: &Path) -> bool {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    matches!(ext.as_str(), "dll" | "so" | "dylib")
}

fn library_files() -> Result<Vec<PathBuf>, String> {
    let dir = driver_dir();
    let entries = fs::read_dir(&dir)
        .map_err(|e| format!("无法读取驱动目录 {}：{e}", dir.display()))?;
    let mut files: Vec<PathBuf> = entries
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_file() && is_library(p))
        .collect();
    files.sort();
    Ok(files)
}

/// 读取驱动返回的字符串并调用驱动的 free 释放，然后解析为 JSON。
unsafe fn take_raw(lib: &Library, ptr: *mut c_char) -> Result<Value, String> {
    if ptr.is_null() {
        return Err("驱动返回空指针".into());
    }
    let text = CStr::from_ptr(ptr).to_string_lossy().into_owned();
    if let Ok(free) = lib.get::<FreeFn>(b"raindesk_db_free\0") {
        free(ptr);
    }
    serde_json::from_str(&text)
        .map_err(|e| format!("驱动返回内容不是有效 JSON：{e}（原文：{text}）"))
}

fn check_ok(value: &Value) -> Result<(), String> {
    if value.get("ok").and_then(Value::as_bool) == Some(true) {
        Ok(())
    } else {
        Err(value
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("驱动返回未知错误")
            .to_string())
    }
}

struct DbDriver {
    lib: Library,
}

impl DbDriver {
    fn open(name: &str) -> Result<Self, String> {
        for path in library_files()? {
            if let Ok(lib) = unsafe { Library::new(&path) } {
                if let Ok(info) = unsafe { lib.get::<InfoFn>(b"raindesk_db_info\0") } {
                    let ptr = unsafe { info() };
                    if let Ok(meta) = unsafe { take_raw(&lib, ptr) } {
                        if meta.get("name").and_then(Value::as_str) == Some(name) {
                            return Ok(Self { lib });
                        }
                    }
                }
            }
        }
        Err(format!(
            "未找到数据库驱动「{name}」。请把驱动 DLL 放到 {}（点「列出驱动」可查看可用名称）",
            driver_dir().display()
        ))
    }

    fn take(&self, ptr: *mut c_char) -> Result<Value, String> {
        unsafe { take_raw(&self.lib, ptr) }
    }

    fn connect(&self, config: &str) -> Result<String, String> {
        let cfg = CString::new(config).map_err(|e| format!("连接参数含 NUL：{e}"))?;
        unsafe {
            let connect: Symbol<ConnectFn> = self
                .lib
                .get(b"raindesk_db_connect\0")
                .map_err(|e| format!("驱动缺少 raindesk_db_connect：{e}"))?;
            let value = self.take(connect(cfg.as_ptr()))?;
            check_ok(&value)?;
            value
                .get("handle")
                .and_then(Value::as_str)
                .map(str::to_string)
                .ok_or_else(|| "驱动未返回连接句柄".into())
        }
    }

    fn exec(&self, handle: &str, sql: &str, params: &[Value]) -> Result<Value, String> {
        let h = CString::new(handle).map_err(|e| e.to_string())?;
        let s = CString::new(sql).map_err(|e| e.to_string())?;
        let p = CString::new(Value::Array(params.to_vec()).to_string()).map_err(|e| e.to_string())?;
        unsafe {
            let exec: Symbol<ExecFn> = self
                .lib
                .get(b"raindesk_db_exec\0")
                .map_err(|e| format!("驱动缺少 raindesk_db_exec：{e}"))?;
            let value = self.take(exec(h.as_ptr(), s.as_ptr(), p.as_ptr()))?;
            check_ok(&value)?;
            Ok(value)
        }
    }

    fn tx(&self, handle: &str, kind: &str) -> Result<(), String> {
        let h = CString::new(handle).map_err(|e| e.to_string())?;
        let symbol: &[u8] = match kind {
            "begin" => b"raindesk_db_begin\0",
            "commit" => b"raindesk_db_commit\0",
            "rollback" => b"raindesk_db_rollback\0",
            _ => return Err(format!("未知事务操作：{kind}")),
        };
        unsafe {
            let f: Symbol<TxFn> = self
                .lib
                .get(symbol)
                .map_err(|e| format!("驱动缺少事务函数：{e}"))?;
            let value = self.take(f(h.as_ptr()))?;
            check_ok(&value)
        }
    }

    fn close(&self, handle: &str) {
        if let Ok(h) = CString::new(handle) {
            unsafe {
                if let Ok(f) = self.lib.get::<CloseFn>(b"raindesk_db_close\0") {
                    f(h.as_ptr());
                }
            }
        }
    }
}

fn str_arg(args: &Value, key: &str, default: &str) -> String {
    args.get(key)
        .and_then(Value::as_str)
        .unwrap_or(default)
        .to_string()
}

fn bool_arg(args: &Value, key: &str, default: bool) -> bool {
    args.get(key).and_then(Value::as_bool).unwrap_or(default)
}

/// 把可选的附加 JSON 合并进基础连接配置，同名字段以附加配置为准。
fn merge_extra_config(base: &mut Value, raw: &str) -> Result<(), String> {
    let text = raw.trim();
    if text.is_empty() {
        return Ok(());
    }
    let extra: Value = serde_json::from_str(text)
        .map_err(|e| format!("附加配置 JSON 无效：{e}"))?;
    let map = extra.as_object()
        .ok_or_else(|| "附加配置必须是 JSON 对象，例如 {\"option\":true}".to_string())?;
    let base_map = base.as_object_mut()
        .ok_or_else(|| "连接配置内部错误：基础配置不是对象".to_string())?;
    for (key, value) in map {
        base_map.insert(key.clone(), value.clone());
    }
    Ok(())
}

fn parse_port(raw: &str, default: u16) -> Result<u16, String> {
    let text = raw.trim();
    if text.is_empty() {
        return Ok(default);
    }
    text.parse::<u16>()
        .map_err(|_| format!("端口不合法：{text}，应为 1-65535 的整数"))
}

/// 常规连接字段 -> 驱动协议要求的 JSON 配置。
/// 旧调用方直接传 config 时仍优先使用，保证已有脚本不中断。
fn build_config(args: &Value) -> Result<String, String> {
    let legacy = str_arg(args, "config", "").trim().to_string();
    if !legacy.is_empty() && legacy != "{}" {
        return Ok(legacy);
    }

    let driver = str_arg(args, "driver", "mysql");
    let host = str_arg(args, "host", "127.0.0.1");
    let port_raw = str_arg(args, "port", "");
    let user = {
        let direct = str_arg(args, "user", "");
        if direct.trim().is_empty() { str_arg(args, "username", "") } else { direct }
    };
    let password = str_arg(args, "password", "");
    let database = str_arg(args, "database", "");
    let service_name = {
        let direct = str_arg(args, "serviceName", "");
        if direct.trim().is_empty() { database.clone() } else { direct }
    };
    let connect_string = str_arg(args, "connectString", "");

    let is_oracle = driver.eq_ignore_ascii_case("oracle");
    let is_mysql = driver.eq_ignore_ascii_case("mysql");
    let default_port = if is_oracle { 1521 } else { 3306 };
    let port = if port_raw.trim().is_empty() {
        if is_mysql || is_oracle { Some(default_port) } else { None }
    } else {
        Some(parse_port(&port_raw, default_port)?)
    };

    if is_oracle && connect_string.trim().is_empty() && service_name.trim().is_empty() {
        return Err("Oracle 请填写「数据库名 / 服务名」，或在「连接串」中指定".into());
    }

    let mut cfg = json!({
        "host": host,
        "user": user,
        "password": password,
        "database": database,
        "serviceName": service_name,
    });
    if let Some(port) = port {
        cfg["port"] = json!(port);
    }
    if !connect_string.trim().is_empty() {
        cfg["connectString"] = json!(connect_string);
    }
    merge_extra_config(&mut cfg, &str_arg(args, "extraConfig", "{}"))?;
    Ok(cfg.to_string())
}

fn valid_ident(text: &str) -> bool {
    !text.is_empty()
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$' || c == '.')
}

fn read_text(path: &str, encoding: &str) -> Result<String, String> {
    let bytes = fs::read(path).map_err(|e| format!("读取文件失败：{e}"))?;
    let decoded = if encoding.eq_ignore_ascii_case("gbk") || encoding.eq_ignore_ascii_case("gb2312") {
        encoding_rs::GBK.decode(&bytes).0
    } else {
        encoding_rs::UTF_8.decode(&bytes).0
    };
    Ok(decoded.into_owned())
}

fn build_insert(table: &str, columns: &[String]) -> String {
    let cols = columns.join(", ");
    let marks = vec!["?"; columns.len()].join(", ");
    format!("INSERT INTO {table} ({cols}) VALUES ({marks})")
}

fn split_line(line: &str, delimiter: &str) -> Vec<String> {
    line.split(delimiter).map(|s| s.trim().to_string()).collect()
}

fn list_drivers() -> Result<Value, String> {
    let mut drivers = Vec::new();
    for path in library_files()? {
        if let Ok(lib) = unsafe { Library::new(&path) } {
            if let Ok(info) = unsafe { lib.get::<InfoFn>(b"raindesk_db_info\0") } {
                let ptr = unsafe { info() };
                if let Ok(meta) = unsafe { take_raw(&lib, ptr) } {
                    drivers.push(json!({
                        "name": meta.get("name").and_then(Value::as_str).unwrap_or(""),
                        "displayName": meta.get("displayName").and_then(Value::as_str).unwrap_or(""),
                        "description": meta.get("description").and_then(Value::as_str).unwrap_or(""),
                        "file": path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(),
                    }));
                }
            }
        }
    }
    Ok(json!({
        "ok": true,
        "dir": driver_dir().to_string_lossy().to_string(),
        "drivers": drivers
    }))
}

fn test_connection(args: &Value) -> Result<Value, String> {
    let name = str_arg(args, "driver", "mysql");
    let config = build_config(args)?;
    let driver = DbDriver::open(&name)?;
    let handle = driver.connect(&config)?;
    driver.close(&handle);
    Ok(json!({ "ok": true, "message": format!("驱动「{name}」连接成功") }))
}

fn do_import(args: &Value, rollback_on_error: bool) -> Result<Value, String> {
    let name = str_arg(args, "driver", "mysql");
    let config = build_config(args)?;
    let file = str_arg(args, "file", "");
    let table = str_arg(args, "table", "");
    let columns_raw = str_arg(args, "columns", "");
    let delimiter = str_arg(args, "delimiter", "|+|");
    let encoding = str_arg(args, "encoding", "utf-8");
    let skip_header = bool_arg(args, "skipHeader", false);

    if file.trim().is_empty() {
        return Err("请选择要导入的 txt 文件".into());
    }
    if table.trim().is_empty() {
        return Err("请填写目标表名".into());
    }
    if delimiter.is_empty() {
        return Err("分隔符不能为空".into());
    }
    if !valid_ident(&table) {
        return Err(format!("表名不合法：{table}，仅允许字母、数字、下划线和点"));
    }
    let columns: Vec<String> = columns_raw
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    if columns.is_empty() {
        return Err("请填写列名，多个列用逗号分隔".into());
    }
    for column in &columns {
        if !valid_ident(column) {
            return Err(format!("列名不合法：{column}，仅允许字母、数字、下划线和点"));
        }
    }

    let text = read_text(&file, &encoding)?;
    let lines: Vec<&str> = text.lines().map(str::trim_end).collect();

    let driver = DbDriver::open(&name)?;
    let handle = driver.connect(&config)?;
    if let Err(e) = driver.tx(&handle, "begin") {
        driver.close(&handle);
        return Err(format!("开启事务失败：{e}"));
    }

    let sql = build_insert(&table, &columns);
    let mut imported = 0usize;
    let mut skipped = 0usize;
    let mut failures: Vec<Value> = Vec::new();

    for (index, line) in lines.iter().enumerate().skip(if skip_header { 1 } else { 0 }) {
        if line.trim().is_empty() {
            continue;
        }
        let line_no = index + 1;
        let values = split_line(line, &delimiter);
        if values.len() != columns.len() {
            let message = format!(
                "第 {line_no} 行字段数 {} 与列数 {} 不一致",
                values.len(),
                columns.len()
            );
            if rollback_on_error {
                let _ = driver.tx(&handle, "rollback");
                driver.close(&handle);
                return Err(format!("{message}，已回滚"));
            }
            skipped += 1;
            failures.push(json!({ "line": line_no, "error": message }));
            continue;
        }

        let params: Vec<Value> = values.into_iter().map(Value::String).collect();
        match driver.exec(&handle, &sql, &params) {
            Ok(_) => imported += 1,
            Err(e) => {
                if rollback_on_error {
                    let _ = driver.tx(&handle, "rollback");
                    driver.close(&handle);
                    return Err(format!("第 {line_no} 行导入失败：{e}，已全部回滚"));
                }
                skipped += 1;
                failures.push(json!({ "line": line_no, "error": e }));
            }
        }
    }

    if let Err(e) = driver.tx(&handle, "commit") {
        let _ = driver.tx(&handle, "rollback");
        driver.close(&handle);
        return Err(format!("提交事务失败：{e}，已回滚"));
    }
    driver.close(&handle);

    Ok(json!({
        "ok": true,
        "mode": if rollback_on_error { "rollback" } else { "skip" },
        "table": table,
        "columnCount": columns.len(),
        "imported": imported,
        "failed": skipped,
        "failures": failures
    }))
}

fn help() -> Value {
    json!({
        "ok": true,
        "title": "文本导入数据库 · 使用说明",
        "steps": [
            "1. 在「数据库驱动」填 mysql / oracle 或自定义驱动名，点「列出驱动」可查看已安装驱动",
            "2. 填写主机、端口、用户名、密码、库名/服务名，点「测试连接」验证；端口留空时 MySQL 用 3306、Oracle 用 1521",
            "3. 选择 txt 文件，填写目标表名与逗号分隔的列名",
            "4. 确认分隔符（默认 |+|）与编码，点「导入（遇错回滚）」或「导入（跳过错误行）」"
        ],
        "example": {
            "driver": "mysql",
            "host": "127.0.0.1",
            "port": "3306",
            "user": "root",
            "password": "123456",
            "database": "test",
            "table": "user_info",
            "columns": "id,name,age",
            "delimiter": "|+|",
            "encoding": "utf-8",
            "skipHeader": false,
            "file": "C:/data/user.txt"
        },
        "fileExample": "1|+|tom|+|20\n2|+|jerry|+|21",
        "rules": [
            "每行一条数据，按分隔符切分后与列一一对应",
            "列以英文逗号分隔，表名和列名只允许字母、数字、下划线和点",
            "遇错回滚：整批一个事务，任一行失败全部撤销；跳过错误行：记录失败明细后继续",
            "Oracle 请填服务名（SERVICE_NAME）或连接串；本机需安装 Oracle Instant Client",
            "自定义驱动放到数据目录的 db-drivers 下，可在「附加配置」补 JSON 参数，协议见 examples/db-drivers/README.md"
        ]
    })
}

fn field(key: &str, label: &str, kind: &str, default: &str, placeholder: &str, help_text: &str) -> Value {
    json!({
        "key": key,
        "label": label,
        "type": kind,
        "default": default,
        "placeholder": placeholder,
        "help": help_text
    })
}

fn connection_fields() -> Vec<Value> {
    vec![
        field("driver", "数据库驱动", "text", "mysql", "mysql / oracle / 自定义驱动名", "驱动 DLL 放在数据目录的 db-drivers 下"),
        field("host", "主机 / IP", "text", "127.0.0.1", "如 127.0.0.1", "数据库服务器地址"),
        field("port", "端口", "text", "", "MySQL 默认 3306，Oracle 默认 1521", "留空时使用内置驱动默认端口"),
        field("user", "用户名", "text", "", "如 root / scott", "连接数据库的用户名"),
        field("password", "密码", "password", "", "数据库密码", ""),
        field("database", "数据库名 / Oracle 服务名", "text", "", "MySQL 填库名；Oracle 填 SERVICE_NAME", ""),
        field("connectString", "连接串（可选）", "text", "", "Oracle TNS 或自定义连接串", "Oracle 填写后优先使用"),
        field("extraConfig", "附加配置（JSON，可选）", "textarea", "{}", "{}", "自定义驱动可补充私有参数，会覆盖同名字段"),
    ]
}

fn import_fields() -> Vec<Value> {
    let mut fields = connection_fields();
    fields.extend(vec![
        field("file", "文本文件路径", "file", "", "选择 txt 文件", "每行一条数据"),
        field("table", "目标表名", "text", "", "如 user_info", "仅允许字母、数字、下划线和点"),
        field("columns", "列名（逗号分隔）", "text", "", "如 id,name,age", "列数需与每行字段数一致"),
        field("delimiter", "字段分隔符", "text", "|+|", "默认 |+|", "按字面字符串切分，不是正则"),
        json!({
            "key": "encoding",
            "label": "文件编码",
            "type": "select",
            "default": "utf-8",
            "options": [
                { "label": "UTF-8", "value": "utf-8" },
                { "label": "GBK / GB2312", "value": "gbk" }
            ]
        }),
        field("skipHeader", "跳过第一行表头", "checkbox", "false", "", ""),
    ]);
    fields
}

fn manifest() -> Value {
    json!({
        "apiVersion": API_VERSION,
        "id": "txt2db",
        "name": "文本导入数据库",
        "version": "0.1.0",
        "author": "RainDesk",
        "icon": "🗄️",
        "description": "按 |+| 分割文本行，按自定义列导入 MySQL / Oracle / 自定义驱动数据库",
        "actions": [
            {
                "id": "help",
                "name": "使用说明",
                "description": "查看常规连接字段与导入规则",
                "fields": []
            },
            {
                "id": "drivers",
                "name": "列出驱动",
                "description": "查看 db-drivers 目录下可用的数据库驱动",
                "fields": []
            },
            {
                "id": "test",
                "name": "测试连接",
                "description": "用当前驱动与常规连接字段试连一次",
                "fields": connection_fields()
            },
            {
                "id": "import_rollback",
                "name": "导入（遇错回滚）",
                "description": "整批一个事务，任一行失败全部撤销",
                "fields": import_fields()
            },
            {
                "id": "import_skip",
                "name": "导入（跳过错误行）",
                "description": "失败行记录到结果里，其余继续导入",
                "fields": import_fields()
            }
        ]
    })
}

#[no_mangle]
pub extern "C" fn raindesk_plugin_info() -> *mut c_char {
    to_raw(manifest())
}

#[no_mangle]
pub extern "C" fn raindesk_plugin_init(ctx: *const c_char) -> i32 {
    if let Ok(value) = serde_json::from_str::<Value>(&read_c(ctx)) {
        if let Some(dir) = value.get("dataDir").and_then(Value::as_str) {
            let _ = DATA_DIR.set(dir.to_string());
        }
    }
    0
}

#[no_mangle]
pub extern "C" fn raindesk_plugin_invoke(action: *const c_char, args: *const c_char) -> *mut c_char {
    let result = panic::catch_unwind(AssertUnwindSafe(|| -> Result<Value, String> {
        let action = read_c(action);
        let args: Value = serde_json::from_str(&read_c(args)).unwrap_or_else(|_| json!({}));
        match action.as_str() {
            "help" => Ok(help()),
            "drivers" => list_drivers(),
            "test" => test_connection(&args),
            "import_rollback" => do_import(&args, true),
            "import_skip" => do_import(&args, false),
            _ => Err(format!("未知动作：{action}")),
        }
    }));
    match result {
        Ok(Ok(value)) => to_raw(value),
        Ok(Err(e)) => fail(e),
        Err(_) => fail("插件内部异常"),
    }
}

#[no_mangle]
pub unsafe extern "C" fn raindesk_plugin_free(ptr: *mut c_char) {
    if !ptr.is_null() {
        drop(CString::from_raw(ptr));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_default_delimiter() {
        assert_eq!(split_line("1|+|tom|+|20", "|+|"), vec!["1", "tom", "20"]);
    }

    #[test]
    fn trims_values_and_keeps_empty_fields() {
        assert_eq!(split_line(" a |+| |+| c ", "|+|"), vec!["a", "", "c"]);
    }

    #[test]
    fn builds_insert_statement() {
        let columns = vec!["id".to_string(), "name".to_string(), "age".to_string()];
        assert_eq!(
            build_insert("user_info", &columns),
            "INSERT INTO user_info (id, name, age) VALUES (?, ?, ?)"
        );
    }

    #[test]
    fn validates_identifiers() {
        assert!(valid_ident("user_info"));
        assert!(valid_ident("schema.table"));
        assert!(!valid_ident("user info"));
        assert!(!valid_ident("user'; DROP TABLE x--"));
    }

    #[test]
    fn parses_args_with_defaults() {
        let args = json!({ "skipHeader": true, "driver": "oracle" });
        assert!(bool_arg(&args, "skipHeader", false));
        assert_eq!(str_arg(&args, "driver", "mysql"), "oracle");
        assert_eq!(str_arg(&args, "missing", "fallback"), "fallback");
    }

    #[test]
    fn builds_mysql_config_from_regular_fields() {
        let args = json!({
            "driver": "mysql", "host": "db.local", "port": "3307",
            "user": "root", "password": "secret", "database": "demo"
        });
        let cfg: Value = serde_json::from_str(&build_config(&args).unwrap()).unwrap();
        assert_eq!(cfg["host"], "db.local");
        assert_eq!(cfg["port"], 3307);
        assert_eq!(cfg["user"], "root");
        assert_eq!(cfg["password"], "secret");
        assert_eq!(cfg["database"], "demo");
    }

    #[test]
    fn builds_oracle_config_with_default_port() {
        let args = json!({
            "driver": "oracle", "host": "127.0.0.1",
            "user": "scott", "password": "tiger", "database": "orcl"
        });
        let cfg: Value = serde_json::from_str(&build_config(&args).unwrap()).unwrap();
        assert_eq!(cfg["port"], 1521);
        assert_eq!(cfg["serviceName"], "orcl");
        assert!(cfg.get("connectString").is_none());
    }

    #[test]
    fn uses_oracle_connect_string_when_provided() {
        let args = json!({
            "driver": "oracle", "host": "127.0.0.1", "user": "scott",
            "password": "tiger", "database": "orcl",
            "connectString": "192.168.1.9:1522/prod"
        });
        let cfg: Value = serde_json::from_str(&build_config(&args).unwrap()).unwrap();
        assert_eq!(cfg["connectString"], "192.168.1.9:1522/prod");
        assert_eq!(cfg["port"], 1521);
    }

    #[test]
    fn extra_config_overrides_common_fields() {
        let args = json!({
            "driver": "custom", "host": "127.0.0.1", "port": "9000",
            "user": "u", "extraConfig": "{\"user\":\"v\",\"option\":true}"
        });
        let cfg: Value = serde_json::from_str(&build_config(&args).unwrap()).unwrap();
        assert_eq!(cfg["user"], "v");
        assert_eq!(cfg["option"], true);
        assert_eq!(cfg["port"], 9000);
    }

    #[test]
    fn keeps_legacy_config_for_compat() {
        let raw = r#"{"host":"legacy","port":3306}"#;
        let args = json!({ "config": raw, "host": "ignored" });
        assert_eq!(build_config(&args).unwrap(), raw);
    }

    #[test]
    fn rejects_bad_port_and_missing_oracle_service() {
        let bad_port = json!({ "driver": "mysql", "port": "abc" });
        assert!(build_config(&bad_port).is_err());
        let missing = json!({ "driver": "oracle", "user": "scott", "password": "tiger" });
        assert!(build_config(&missing).is_err());
    }
}
