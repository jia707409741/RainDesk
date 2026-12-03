// 数据库导出文本小工具：执行 SELECT，把结果按字段分隔符写成 txt 文件。
// 与 txt2db（文本导入数据库）互为反向流程；数据库访问同样通过 db-drivers 下的驱动 DLL 完成。
// 遵循 RainDesk 插件 C ABI：info / init / invoke / free（apiVersion = 1），panic 不跨 FFI。
use std::ffi::{CStr, CString, c_char};
use std::fs;
use std::panic::{self, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

use libloading::{Library, Symbol};
use serde_json::{Value, json};

const API_VERSION: u32 = 1;

static DATA_DIR: OnceLock<String> = OnceLock::new();

type InfoFn = unsafe extern "C" fn() -> *mut c_char;
type ConnectFn = unsafe extern "C" fn(*const c_char) -> *mut c_char;
type QueryFn = unsafe extern "C" fn(*const c_char, *const c_char, *const c_char) -> *mut c_char;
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

    /// 调用驱动的查询扩展；旧驱动未实现 raindesk_db_query 时给出明确提示。
    fn query(&self, handle: &str, sql: &str, params: &[Value]) -> Result<Value, String> {
        let h = CString::new(handle).map_err(|e| e.to_string())?;
        let s = CString::new(sql).map_err(|e| e.to_string())?;
        let p = CString::new(Value::Array(params.to_vec()).to_string()).map_err(|e| e.to_string())?;
        unsafe {
            let query: Symbol<QueryFn> = self
                .lib
                .get(b"raindesk_db_query\0")
                .map_err(|_| "当前驱动不支持查询导出：请更新 raindesk_db_query 驱动 DLL（见 examples/db-drivers/README.md）".to_string())?;
            let value = self.take(query(h.as_ptr(), s.as_ptr(), p.as_ptr()))?;
            check_ok(&value)?;
            Ok(value)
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

/// 常规连接字段 -> 驱动协议要求的 JSON 配置；与 txt2db 保持一致。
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

fn string_array(value: &Value, key: &str) -> Vec<String> {
    value
        .get(key)
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .map(|v| v.as_str().unwrap_or("").to_string())
                .collect()
        })
        .unwrap_or_default()
}

fn row_arrays(value: &Value) -> Vec<Vec<String>> {
    value
        .get("rows")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .map(|row| {
                    row.as_array()
                        .map(|cells| {
                            cells
                                .iter()
                                .map(|v| v.as_str().unwrap_or("").to_string())
                                .collect()
                        })
                        .unwrap_or_default()
                })
                .collect()
        })
        .unwrap_or_default()
}

fn timestamp_name() -> String {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    format!("db_export_{millis}.txt")
}

/// 导出位置解析：优先 outputPath；否则「导出目录 + 文件名」，目录为空时回退到数据目录。
fn resolve_output(args: &Value) -> Result<PathBuf, String> {
    let explicit = str_arg(args, "outputPath", "").trim().to_string();
    let dir = str_arg(args, "outputDir", "").trim().to_string();
    let name = str_arg(args, "fileName", "").trim().to_string();

    let mut file = if !explicit.is_empty() {
        PathBuf::from(explicit)
    } else {
        let base = if dir.is_empty() {
            PathBuf::from(DATA_DIR.get().map(String::as_str).unwrap_or(""))
        } else {
            PathBuf::from(&dir)
        };
        base.join(if name.is_empty() { timestamp_name() } else { name })
    };
    if file.as_os_str().is_empty() {
        return Err("请设置导出文件名和位置".into());
    }
    if file.extension().is_none() {
        file.set_extension("txt");
    }
    if let Some(parent) = file.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|e| format!("创建导出目录失败：{e}"))?;
        }
    }
    Ok(file)
}

fn encode_text(text: &str, encoding: &str) -> Vec<u8> {
    if encoding.eq_ignore_ascii_case("gbk") || encoding.eq_ignore_ascii_case("gb2312") {
        let (bytes, _, _) = encoding_rs::GBK.encode(text);
        bytes.into_owned()
    } else {
        text.as_bytes().to_vec()
    }
}

fn render_text(columns: &[String], rows: &[Vec<String>], delimiter: &str, header: bool) -> String {
    let mut out = String::new();
    if header && !columns.is_empty() {
        out.push_str(&columns.join(delimiter));
        out.push('\n');
    }
    for row in rows {
        out.push_str(&row.join(delimiter));
        out.push('\n');
    }
    out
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

fn do_export(args: &Value) -> Result<Value, String> {
    let name = str_arg(args, "driver", "mysql");
    let config = build_config(args)?;
    let sql = str_arg(args, "sql", "");
    let delimiter = str_arg(args, "delimiter", "|+|");
    let encoding = str_arg(args, "encoding", "utf-8");
    let header = bool_arg(args, "withHeader", true);

    if sql.trim().is_empty() {
        return Err("请填写要执行的 SQL 查询语句（SELECT）".into());
    }
    if delimiter.is_empty() {
        return Err("字段分隔符不能为空".into());
    }
    // 前端 textarea 传 JSON 字符串；脚本/其他调用方也可能直接传数组，两种都接受。
    let params: Vec<Value> = match args.get("params") {
        Some(Value::Array(items)) => items.clone(),
        Some(Value::String(raw)) if !raw.trim().is_empty() => {
            match serde_json::from_str(raw) {
                Ok(Value::Array(items)) => items,
                Ok(_) => return Err("查询参数必须是 JSON 数组".into()),
                Err(e) => return Err(format!("查询参数 JSON 无效：{e}")),
            }
        }
        _ => Vec::new(),
    };

    // 先解析输出位置并建好父目录，SQL/连接失败时也不会留下半截文件。
    let path = resolve_output(args)?;
    let driver = DbDriver::open(&name)?;
    let handle = driver.connect(&config)?;
    let result = driver.query(&handle, sql.trim(), &params);
    driver.close(&handle);
    let result = result?;

    let columns = string_array(&result, "columns");
    let rows = row_arrays(&result);
    let text = render_text(&columns, &rows, &delimiter, header);
    let bytes = encode_text(&text, &encoding);
    fs::write(&path, &bytes).map_err(|e| format!("写入导出文件失败：{e}"))?;

    let risky = rows
        .iter()
        .flat_map(|row| row.iter())
        .filter(|cell| cell.contains(&delimiter) || cell.contains('\n') || cell.contains('\r'))
        .count();
    let preview: Vec<String> = text.lines().take(5).map(str::to_string).collect();
    let file = path.to_string_lossy().to_string();

    Ok(json!({
        "ok": true,
        "file": file,
        "rows": rows.len(),
        "columns": columns.len(),
        "bytes": bytes.len(),
        "delimiter": delimiter,
        "encoding": encoding,
        "header": header,
        "preview": preview,
        "riskyCells": risky
    }))
}

fn help() -> Value {
    json!({
        "ok": true,
        "title": "数据库导出文本 · 使用说明",
        "steps": [
            "1. 在「数据库连接」填驱动名、主机、账号密码，点「测试连接」验证（与文本导入数据库一致）",
            "2. 在「SQL 与导出设置」填写 SELECT 语句，可用 ? 占位符并在参数中传值（当前页面留空参数即可）",
            "3. 设置字段分隔符（默认 |+|）、编码、是否写表头、文件名与导出目录；目录可用「浏览」选择并保存为默认",
            "4. 点「导出到文本」，结果区会显示文件路径、行数、列数与前 5 行预览"
        ],
        "example": {
            "driver": "mysql",
            "host": "127.0.0.1",
            "port": "3306",
            "user": "root",
            "password": "123456",
            "database": "test",
            "sql": "SELECT id, name, age FROM user_info WHERE age >= ? ORDER BY id",
            "params": ["18"],
            "delimiter": "|+|",
            "encoding": "utf-8",
            "withHeader": true,
            "fileName": "user_info.txt",
            "outputDir": "E:/aiSpace/workBuddySpace/exports"
        },
        "fileExample": "id|+|name|+|age\n1|+|tom|+|20\n2|+|jerry|+|21",
        "rules": [
            "SQL 应为 SELECT / WITH 等返回结果集的语句；驱动需实现 raindesk_db_query（内置 MySQL / Oracle 已支持）",
            "每行一条记录，字段按分隔符拼接；开启表头时第一行为查询列名，可与「文本导入数据库」的「跳过第一行表头」配合",
            "NULL 导出为空字符串，数字/日期按数据库驱动的字符串表示导出",
            "若字段值本身包含分隔符或换行，导出的文本无法被文本导入工具无损还原，结果区会给出提示",
            "导出目录保存在应用设置里，可在导出页点「保存为默认」，也可在「设置 → 小工具导出目录」修改"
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

fn export_fields() -> Vec<Value> {
    let mut fields = connection_fields();
    fields.extend(vec![
        field("sql", "SQL 查询语句", "textarea", "", "SELECT id, name FROM t WHERE ...", "只执行返回结果集的语句"),
        field("params", "查询参数（JSON 数组，可选）", "textarea", "[]", "[] 或 [\"18\"]", "SQL 中的 ? 按顺序对应数组元素；留空则无参数"),
        field("delimiter", "字段分隔符", "text", "|+|", "默认 |+|", "按字面字符串拼接，不是正则"),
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
        field("withHeader", "写入列名表头", "checkbox", "true", "", "第一行写查询列名，方便导入时跳过表头"),
        field("fileName", "导出文件名", "text", "", "如 user_info.txt", "留空自动生成带时间戳的文件名"),
        field("outputDir", "导出目录", "text", "", "留空则导出到应用数据目录", "可在设置里配置为默认目录"),
    ]);
    fields
}

fn manifest() -> Value {
    json!({
        "apiVersion": API_VERSION,
        "id": "db2txt",
        "name": "数据库导出文本",
        "version": "0.1.0",
        "author": "RainDesk",
        "icon": "📤",
        "description": "执行 SQL 查询，把结果按自定义分隔符导出为 txt 文件，与文本导入数据库互为反向流程",
        "actions": [
            {
                "id": "help",
                "name": "使用说明",
                "description": "查看连接字段、导出规则与默认目录配置",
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
                "id": "export",
                "name": "导出到文本",
                "description": "执行 SELECT 并把结果写入指定文件",
                "fields": export_fields()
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
            "export" => do_export(&args),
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
    fn renders_header_and_rows() {
        let columns = vec!["id".to_string(), "name".to_string()];
        let rows = vec![
            vec!["1".to_string(), "tom".to_string()],
            vec!["2".to_string(), "jerry".to_string()],
        ];
        assert_eq!(
            render_text(&columns, &rows, "|+|", true),
            "id|+|name\n1|+|tom\n2|+|jerry\n"
        );
    }

    #[test]
    fn renders_without_header() {
        let rows = vec![vec!["1".to_string(), "".to_string(), "c".to_string()]];
        assert_eq!(render_text(&[], &rows, "|+|", false), "1|+||+|c\n");
    }

    #[test]
    fn parses_driver_rows() {
        let value = json!({ "rows": [["1", "tom"], ["2", null]] });
        assert_eq!(row_arrays(&value), vec![
            vec!["1".to_string(), "tom".to_string()],
            vec!["2".to_string(), "".to_string()],
        ]);
    }

    #[test]
    fn encodes_gbk() {
        let bytes = encode_text("中文", "gbk");
        assert_ne!(bytes, "中文".as_bytes().to_vec());
        let (text, _, _) = encoding_rs::GBK.decode(&bytes);
        assert_eq!(text.as_ref(), "中文");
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
        assert_eq!(cfg["database"], "demo");
    }

    #[test]
    fn builds_oracle_config_with_service_name() {
        let args = json!({
            "driver": "oracle", "host": "127.0.0.1",
            "user": "scott", "password": "tiger", "database": "orcl"
        });
        let cfg: Value = serde_json::from_str(&build_config(&args).unwrap()).unwrap();
        assert_eq!(cfg["port"], 1521);
        assert_eq!(cfg["serviceName"], "orcl");
    }

    #[test]
    fn manifest_declares_default_delimiter() {
        let info = manifest();
        let export = info["actions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["id"] == "export")
            .unwrap();
        let delimiter = export["fields"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["key"] == "delimiter")
            .unwrap();
        assert_eq!(delimiter["default"], "|+|");
    }
}
