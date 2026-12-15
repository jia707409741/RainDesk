//! RainDesk 压缩插件：打包压缩（zip / 7z / tar / tar.gz）+ 分卷。
//!
//! 遵循 RainDesk 插件 C ABI：info / invoke / free（apiVersion = 1），panic 不跨 FFI。
//!
//! 设计要点：
//! - 先把一个或多个文件/目录压缩成单个归档文件；
//! - 若指定分卷大小，再按字节把它切成 `.001 / .002 / ...` 多个分卷；
//! - 提供 merge 动作把分卷合并回原始归档，方便在没有 7-Zip 的机器上还原。

use std::ffi::{CStr, CString, c_char};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, Write};
use std::panic::{self, AssertUnwindSafe};
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use tar::Builder as TarBuilder;
use zip::CompressionMethod;
use zip::write::SimpleFileOptions;
use zip::ZipWriter;

const API_VERSION: u32 = 1;
const BUF_SIZE: usize = 1024 * 1024; // 分卷/复制时的缓冲块 1MB

// ---------------------------------------------------------------------------
// FFI 基础工具
// ---------------------------------------------------------------------------

fn to_raw(value: Value) -> *mut c_char {
    let text = value.to_string();
    CString::new(text)
        .unwrap_or_else(|_| CString::new(r#"{"ok":false,"error":"结果含 NUL 字符"}"#).unwrap())
        .into_raw()
}

fn read_c(ptr: *const c_char, default: &str) -> String {
    if ptr.is_null() {
        default.to_string()
    } else {
        unsafe { CStr::from_ptr(ptr) }.to_string_lossy().into_owned()
    }
}

fn fail(error: impl Into<String>) -> Value {
    json!({ "ok": false, "error": error.into() })
}

fn str_arg(args: &Value, key: &str, default: &str) -> String {
    args.get(key)
        .and_then(Value::as_str)
        .unwrap_or(default)
        .to_string()
}

// ---------------------------------------------------------------------------
// 格式与参数解析
// ---------------------------------------------------------------------------

/// 归一化格式名，返回内部标识与默认扩展名。
fn normalize_format(raw: &str) -> Option<(&'static str, &'static str)> {
    let f = raw.trim().trim_start_matches('.').to_ascii_lowercase();
    match f.as_str() {
        "zip" => Some(("zip", "zip")),
        "7z" | "7zip" | "sevenz" => Some(("7z", "7z")),
        "tar" => Some(("tar", "tar")),
        "tar.gz" | "tgz" | "gz" => Some(("tar.gz", "tar.gz")),
        _ => None,
    }
}

/// 解析分卷大小字符串。支持 B/KB/MB/GB 后缀（大小写不敏感），纯数字按 MB。
/// 返回 0 表示不分卷。
fn parse_volume_size(raw: &str) -> Result<u64, String> {
    let s = raw.trim();
    if s.is_empty() {
        return Ok(0);
    }
    let lower = s.to_ascii_lowercase();
    let (num_text, multiplier) = if lower.ends_with("gb") {
        (&s[..s.len() - 2], 1024u64 * 1024 * 1024)
    } else if lower.ends_with("mb") {
        (&s[..s.len() - 2], 1024u64 * 1024)
    } else if lower.ends_with("kb") {
        (&s[..s.len() - 2], 1024u64)
    } else if lower.ends_with('b') {
        (&s[..s.len() - 1], 1u64)
    } else if lower.ends_with('g') {
        (&s[..s.len() - 1], 1024u64 * 1024 * 1024)
    } else if lower.ends_with('m') {
        (&s[..s.len() - 1], 1024u64 * 1024)
    } else if lower.ends_with('k') {
        (&s[..s.len() - 1], 1024u64)
    } else {
        (s, 1024u64 * 1024) // 纯数字默认 MB
    };
    let n: f64 = num_text
        .trim()
        .parse()
        .map_err(|_| format!("分卷大小不合法：{raw}"))?;
    if n <= 0.0 {
        return Ok(0);
    }
    let bytes = (n * multiplier as f64) as u64;
    if bytes > 0 && bytes < 1024 {
        return Err("分卷大小不能小于 1KB".into());
    }
    Ok(bytes)
}

/// 把多行文本解析成来源路径列表。
fn parse_sources(raw: &str) -> Vec<PathBuf> {
    raw.lines()
        .map(|line| line.trim().trim_matches('"').trim())
        .filter(|line| !line.is_empty())
        .map(PathBuf::from)
        .collect()
}

/// 计算某个来源在归档内的顶层名称。
fn entry_name_of(path: &Path) -> String {
    path.file_stem()
        .or_else(|| path.file_name())
        .map(|n| n.to_string_lossy().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "archive".to_string())
}

/// 自动推断输出路径：放在第一个来源的同级目录，用其文件名作主名。
fn auto_output(sources: &[PathBuf], ext: &str) -> PathBuf {
    let first = &sources[0];
    let parent = first.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let stem = first
        .file_stem()
        .or_else(|| first.file_name())
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "archive".to_string());
    parent.join(format!("{stem}.{ext}"))
}

/// 若输出路径没带期望后缀则补上。
fn ensure_extension(path: PathBuf, ext: &str) -> PathBuf {
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let wanted = format!(".{ext}");
    if name.to_ascii_lowercase().ends_with(&wanted) {
        return path;
    }
    let parent = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    parent.join(format!("{name}.{ext}"))
}

fn ensure_parent(path: &Path) -> Result<(), String> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent).map_err(|e| format!("创建输出目录失败：{e}"))?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// 各格式压缩
// ---------------------------------------------------------------------------

fn zip_options(level: u8) -> SimpleFileOptions {
    let lvl = (level.min(9)) as i64;
    SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .compression_level(Some(lvl))
        .large_file(true)
}

/// 递归把文件或目录加入 zip，entry 名统一用 `/` 分隔。
fn zip_add_path<W: Write + Seek>(
    zip: &mut ZipWriter<W>,
    path: &Path,
    entry: &str,
    options: SimpleFileOptions,
) -> Result<(), String> {
    if path.is_dir() {
        if !entry.is_empty() {
            zip.add_directory(format!("{entry}/"), options)
                .map_err(|e| format!("写入目录条目失败：{e}"))?;
        }
        let mut children: Vec<PathBuf> = fs::read_dir(path)
            .map_err(|e| format!("读取目录失败 {}：{e}", path.display()))?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .collect();
        children.sort();
        for child in children {
            let file_name = child
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            let child_entry = if entry.is_empty() {
                file_name
            } else {
                format!("{entry}/{file_name}")
            };
            zip_add_path(zip, &child, &child_entry, options)?;
        }
    } else {
        zip.start_file(entry, options)
            .map_err(|e| format!("写入文件条目失败：{e}"))?;
        let mut f = File::open(path).map_err(|e| format!("打开文件失败 {}：{e}", path.display()))?;
        io::copy(&mut f, zip).map_err(|e| format!("压缩失败：{e}"))?;
    }
    Ok(())
}

fn compress_zip(output: &Path, sources: &[PathBuf], level: u8) -> Result<(), String> {
    let file = File::create(output).map_err(|e| format!("创建 zip 失败：{e}"))?;
    let mut zip = ZipWriter::new(file);
    let options = zip_options(level);
    for source in sources {
        let name = entry_name_of(source);
        zip_add_path(&mut zip, source, &name, options)?;
    }
    zip.finish().map_err(|e| format!("完成 zip 失败：{e}"))?;
    Ok(())
}

fn compress_7z(output: &Path, sources: &[PathBuf]) -> Result<(), String> {
    let mut writer = sevenz_rust::SevenZWriter::create(output)
        .map_err(|e| format!("创建 7z 失败：{e}"))?;
    for source in sources {
        writer
            .push_source_path(source, |_| true)
            .map_err(|e| format!("写入 7z 失败 {}：{e}", source.display()))?;
    }
    writer.finish().map_err(|e| format!("完成 7z 失败：{e}"))?;
    Ok(())
}

/// 把来源填充进 tar builder。entry 用 source 的文件名作顶层目录。
fn tar_fill<B: Write>(builder: &mut TarBuilder<B>, sources: &[PathBuf]) -> Result<(), String> {
    for source in sources {
        let name = entry_name_of(source);
        if source.is_dir() {
            builder
                .append_dir_all(&name, source)
                .map_err(|e| format!("加入目录失败 {}：{e}", source.display()))?;
        } else {
            builder
                .append_path_with_name(source, &name)
                .map_err(|e| format!("加入文件失败 {}：{e}", source.display()))?;
        }
    }
    Ok(())
}

fn compress_tar(output: &Path, sources: &[PathBuf]) -> Result<(), String> {
    let file = File::create(output).map_err(|e| format!("创建 tar 失败：{e}"))?;
    let mut builder = TarBuilder::new(file);
    tar_fill(&mut builder, sources)?;
    builder.into_inner().map_err(|e| format!("完成 tar 失败：{e}"))?;
    Ok(())
}

fn compress_tar_gz(output: &Path, sources: &[PathBuf], level: u8) -> Result<(), String> {
    let file = File::create(output).map_err(|e| format!("创建 tar.gz 失败：{e}"))?;
    let encoder = flate2::write::GzEncoder::new(file, flate2::Compression::new(level.min(9) as u32));
    let mut builder = TarBuilder::new(encoder);
    tar_fill(&mut builder, sources)?;
    let encoder = builder.into_inner().map_err(|e| format!("完成 tar 打包失败：{e}"))?;
    encoder.finish().map_err(|e| format!("完成 gzip 压缩失败：{e}"))?;
    Ok(())
}

fn compress_archive(format: &str, output: &Path, sources: &[PathBuf], level: u8) -> Result<(), String> {
    match format {
        "zip" => compress_zip(output, sources, level),
        "7z" => compress_7z(output, sources),
        "tar" => compress_tar(output, sources),
        "tar.gz" => compress_tar_gz(output, sources, level),
        _ => Err(format!("不支持的格式：{format}")),
    }
}

// ---------------------------------------------------------------------------
// 分卷切分与合并
// ---------------------------------------------------------------------------

/// 生成第 index 个分卷路径：base.001 / base.002 ...
fn part_path(base: &Path, index: usize) -> PathBuf {
    let name = base.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let parent = base.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    parent.join(format!("{name}.{index:03}"))
}

/// 按字节把单个归档切成多个分卷，返回分卷路径列表。
fn split_archive(base: &Path, part_size: u64) -> Result<Vec<PathBuf>, String> {
    let total = fs::metadata(base).map_err(|e| format!("读取归档大小失败：{e}"))?.len();
    let mut input = File::open(base).map_err(|e| format!("打开归档失败：{e}"))?;
    let mut buf = vec![0u8; BUF_SIZE];
    let mut parts: Vec<PathBuf> = Vec::new();
    let mut current: Option<File> = None;
    let mut current_index = 0usize;
    let mut filled_in_current = 0u64;
    let mut consumed = 0u64;

    while consumed < total {
        if current.is_none() {
            current_index += 1;
            let p = part_path(base, current_index);
            let f = OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(true)
                .open(&p)
                .map_err(|e| format!("创建分卷失败 {}：{e}", p.display()))?;
            parts.push(p);
            current = Some(f);
            filled_in_current = 0;
        }
        let want = std::cmp::min(buf.len() as u64, part_size - filled_in_current) as usize;
        let n = input.read(&mut buf[..want]).map_err(|e| format!("读取归档失败：{e}"))?;
        if n == 0 {
            break;
        }
        let f = current.as_mut().unwrap();
        f.write_all(&buf[..n]).map_err(|e| format!("写分卷失败：{e}"))?;
        filled_in_current += n as u64;
        consumed += n as u64;
        if filled_in_current >= part_size {
            // 关闭当前分卷，下一轮开新卷。drop 确保刷盘
            current.take();
        }
    }
    drop(current.take());
    Ok(parts)
}

/// 从传入的 base 或任意分卷路径推断基本文件名。
fn resolve_base(input: &str) -> PathBuf {
    let p = PathBuf::from(input.trim().trim_matches('"'));
    let name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    // 若以 .数字 结尾（形如 xxx.001），剥掉该后缀
    let digits = name.rsplit_once('.').map(|(_, tail)| tail.to_string()).unwrap_or_default();
    if !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit()) {
        let cut = name.len() - digits.len() - 1;
        let parent = p.parent().filter(|x| !x.as_os_str().is_empty()).unwrap_or(Path::new("."));
        return parent.join(&name[..cut]);
    }
    p
}

fn merge_parts(input: &str) -> Result<Value, String> {
    let base = resolve_base(input);
    if base.as_os_str().is_empty() {
        return Err("请填写分卷的基本文件名或第一个分卷路径".into());
    }
    let mut parts: Vec<PathBuf> = Vec::new();
    let mut index = 1usize;
    loop {
        let p = part_path(&base, index);
        if p.exists() {
            parts.push(p);
            index += 1;
            if index > 100000 {
                return Err("分卷数量异常，已停止".into());
            }
        } else {
            break;
        }
    }
    if parts.is_empty() {
        return Err(format!("未找到分卷文件（期望 {} 开始）", part_path(&base, 1).display()));
    }

    ensure_parent(&base)?;
    let mut out = File::create(&base).map_err(|e| format!("创建合并文件失败：{e}"))?;
    let mut buf = vec![0u8; BUF_SIZE];
    let mut total = 0u64;
    for part in &parts {
        let mut f = File::open(part).map_err(|e| format!("打开分卷失败 {}：{e}", part.display()))?;
        loop {
            let n = f.read(&mut buf).map_err(|e| format!("读取分卷失败：{e}"))?;
            if n == 0 {
                break;
            }
            out.write_all(&buf[..n]).map_err(|e| format!("合并写入失败：{e}"))?;
            total += n as u64;
        }
    }
    out.flush().map_err(|e| format!("刷新合并文件失败：{e}"))?;
    let names: Vec<String> = parts
        .iter()
        .map(|p| p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default())
        .collect();
    Ok(json!({
        "ok": true,
        "action": "merge",
        "output": base.to_string_lossy().to_string(),
        "partCount": parts.len(),
        "parts": names,
        "bytes": total,
        "message": format!("已合并 {} 个分卷，共 {} 字节，输出：{}", parts.len(), total, base.display())
    }))
}

// ---------------------------------------------------------------------------
// 业务动作
// ---------------------------------------------------------------------------

fn do_compress(args: &Value) -> Result<Value, String> {
    let sources = parse_sources(&str_arg(args, "sources", ""));
    if sources.is_empty() {
        return Err("请填写至少一个要压缩的文件或文件夹路径（每行一个）".into());
    }
    for source in &sources {
        if !source.exists() {
            return Err(format!("路径不存在：{}", source.display()));
        }
    }

    let (format, ext) = normalize_format(&str_arg(args, "format", "zip"))
        .ok_or_else(|| "不支持的格式，请在「压缩格式」中选择".to_string())?;

    let output_raw = str_arg(args, "output", "");
    let base = if output_raw.trim().is_empty() {
        auto_output(&sources, ext)
    } else {
        ensure_extension(PathBuf::from(output_raw.trim().trim_matches('"')), ext)
    };
    ensure_parent(&base)?;

    let level = str_arg(args, "level", "6").parse::<u8>().unwrap_or(6).min(9);
    let part_size = parse_volume_size(&str_arg(args, "volumeSize", "0"))?;

    let mut uncompressed = 0u64;
    for source in &sources {
        if source.is_file() {
            uncompressed += fs::metadata(source).map(|m| m.len()).unwrap_or(0);
        } else {
            fn walk(dir: &Path, acc: &mut u64) {
                if let Ok(entries) = fs::read_dir(dir) {
                    for e in entries.filter_map(|e| e.ok()) {
                        let p = e.path();
                        if p.is_dir() {
                            walk(&p, acc);
                        } else if p.is_file() {
                            *acc += fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
                        }
                    }
                }
            }
            walk(source, &mut uncompressed);
        }
    }

    // 先生成完整归档
    compress_archive(format, &base, &sources, level)?;
    let archive_bytes = fs::metadata(&base).map(|m| m.len()).unwrap_or(0);

    // 需要分卷：归档大于分卷大小时才切
    let mut split = false;
    let mut parts: Vec<String> = Vec::new();
    if part_size > 0 && archive_bytes > part_size {
        let part_paths = split_archive(&base, part_size)?;
        // 删除单个完整归档，只保留分卷
        let _ = fs::remove_file(&base);
        split = true;
        parts = part_paths
            .iter()
            .map(|p| p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default())
            .collect();
    }

    let mut result = json!({
        "ok": true,
        "action": "compress",
        "format": format,
        "output": base.to_string_lossy().to_string(),
        "split": split,
        "sourceCount": sources.len(),
        "uncompressedBytes": uncompressed,
        "archiveBytes": archive_bytes,
        "volumeSize": part_size
    });
    if split {
        result["partCount"] = json!(parts.len());
        result["parts"] = json!(parts);
        result["message"] = json!(format!(
            "压缩完成并分成 {} 个分卷（每卷 {} 字节）。合并可点「合并分卷」，或在命令行用 copy /B {}.001+{}.002 … 还原。",
            parts.len(),
            part_size,
            base.display(),
            base.display()
        ));
    } else {
        result["message"] = json!(format!("压缩完成：{}（{} 字节）", base.display(), archive_bytes));
    }
    Ok(result)
}

fn help() -> Value {
    json!({
        "ok": true,
        "title": "压缩与分卷 · 使用说明",
        "steps": [
            "1. 在「要压缩的文件/文件夹」里每行填一个完整路径，支持同时打包多个文件和文件夹",
            "2. 选择压缩格式：zip / 7z / tar / tar.gz（tar.gz 就是 tar 包再 gzip 压缩）",
            "3. 填写输出路径，如 E:/backup/data.tar.gz；留空则自动保存在第一个来源的同级目录",
            "4. 选择压缩级别：0=仅打包(最快)，1=快速，6=标准(默认)，9=最小体积",
            "5. 需要分卷时填写分卷大小，如 500MB / 1GB / 650(CD) / 4480(DVD)；留空或 0 表示不分卷",
            "6. 点「压缩打包」；分卷后会生成 xxx.001 / xxx.002 …，点「合并分卷」可还原成单个归档"
        ],
        "example": {
            "sources": "E:/data/photos\nE:/data/report.docx",
            "output": "E:/backup/photos.tar.gz",
            "format": "tar.gz",
            "level": "6",
            "volumeSize": "500MB"
        },
        "formats": [
            { "value": "zip", "label": "ZIP（通用，Windows 自带可解压）" },
            { "value": "7z", "label": "7Z（压缩率最高，需 7-Zip）" },
            { "value": "tar", "label": "TAR（仅打包不压缩）" },
            { "value": "tar.gz", "label": "TAR.GZ（打包 + gzip， Linux 常用）" }
        ],
        "rules": [
            "分卷采用二进制切分：先压缩成单个归档，再按大小切成 .001/.002/…，任何格式都支持",
            "合并时填第一个分卷路径或基本文件名（如 data.tar.gz），会按 .001/.002 顺序拼回原文件",
            "7-Zip 可直接打开第一个 .001 分卷；其他情况可先用「合并分卷」还原再解压",
            "归档内的路径以每个来源的文件名作为顶层，避免把整条磁盘路径带进去",
            "分卷大小支持 B/KB/MB/GB 后缀，纯数字按 MB 计算；过小会产生大量分卷",
            "命令行合并示例：copy /B data.tar.gz.001+data.tar.gz.002 data.tar.gz"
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

fn compress_fields() -> Vec<Value> {
    vec![
        field(
            "sources",
            "要压缩的文件/文件夹（每行一个完整路径）",
            "textarea",
            "",
            "E:/data/photos\nE:/data/report.docx",
            "支持同时打包多个来源；可用资源管理器「复制文件地址」粘贴路径"
        ),
        field(
            "output",
            "输出压缩包路径",
            "text",
            "",
            "E:/backup/data.tar.gz（留空自动命名）",
            "留空则保存在第一个来源的同级目录，并以来源文件名命名"
        ),
        json!({
            "key": "format",
            "label": "压缩格式",
            "type": "select",
            "default": "tar.gz",
            "options": [
                { "label": "TAR.GZ（推荐，tar 包 + gzip）", "value": "tar.gz" },
                { "label": "ZIP（通用）", "value": "zip" },
                { "label": "7Z（压缩率最高）", "value": "7z" },
                { "label": "TAR（仅打包不压缩）", "value": "tar" }
            ]
        }),
        json!({
            "key": "level",
            "label": "压缩级别",
            "type": "select",
            "default": "6",
            "options": [
                { "label": "0 · 仅打包（最快）", "value": "0" },
                { "label": "1 · 快速", "value": "1" },
                { "label": "6 · 标准（推荐）", "value": "6" },
                { "label": "9 · 最小体积", "value": "9" }
            ]
        }),
        field(
            "volumeSize",
            "分卷大小（留空或 0 = 不分卷）",
            "text",
            "",
            "如 500MB / 1GB / 650(CD) / 4480(DVD)",
            "支持 B/KB/MB/GB 后缀；纯数字按 MB 计。仅当归档大于该值时才切分"
        ),
    ]
}

fn manifest() -> Value {
    json!({
        "apiVersion": API_VERSION,
        "id": "raindesk-compress-plugin",
        "name": "压缩与分卷",
        "version": "1.0.0",
        "author": "RainDesk",
        "icon": "🗜️",
        "description": "打包压缩工具：支持 zip / 7z / tar / tar.gz，可对任意格式分卷压缩，并提供分卷合并。",
        "actions": [
            { "id": "help", "name": "使用说明", "description": "查看支持的格式、分卷规则与示例", "fields": [] },
            {
                "id": "compress",
                "name": "压缩打包",
                "description": "把一个或多个文件/文件夹打包成 zip/7z/tar/tar.gz，可设置分卷",
                "fields": compress_fields()
            },
            {
                "id": "merge",
                "name": "合并分卷",
                "description": "把 xxx.001/xxx.002 等分卷合并回原始归档文件",
                "fields": [
                    field("base", "第一个分卷路径或基本文件名", "text", "", "E:/backup/data.tar.gz.001", "也可只填基本名 data.tar.gz；会按 .001/.002 顺序合并")
                ]
            }
        ]
    })
}

// ---------------------------------------------------------------------------
// C ABI 导出
// ---------------------------------------------------------------------------

#[no_mangle]
pub extern "C" fn raindesk_plugin_info() -> *mut c_char {
    to_raw(manifest())
}

#[no_mangle]
pub extern "C" fn raindesk_plugin_init(_ctx: *const c_char) -> i32 {
    0
}

#[no_mangle]
pub extern "C" fn raindesk_plugin_invoke(action: *const c_char, args: *const c_char) -> *mut c_char {
    let action_text = read_c(action, "");
    let args_text = read_c(args, "{}");
    let result = panic::catch_unwind(AssertUnwindSafe(|| -> Value {
        let args: Value = serde_json::from_str(&args_text).unwrap_or_else(|_| json!({}));
        match action_text.as_str() {
            "help" => help(),
            "compress" => do_compress(&args).unwrap_or_else(fail),
            "merge" => merge_parts(&str_arg(&args, "base", "")).unwrap_or_else(fail),
            _ => fail(format!("未知动作：{action_text}")),
        }
    }))
    .unwrap_or_else(|_| fail("插件内部发生异常"));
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

// ---------------------------------------------------------------------------
// 单元测试
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_formats() {
        assert_eq!(normalize_format("zip"), Some(("zip", "zip")));
        assert_eq!(normalize_format(".TAR.GZ"), Some(("tar.gz", "tar.gz")));
        assert_eq!(normalize_format("tgz"), Some(("tar.gz", "tar.gz")));
        assert_eq!(normalize_format("7zip"), Some(("7z", "7z")));
        assert_eq!(normalize_format("rar"), None);
    }

    #[test]
    fn parses_volume_sizes() {
        assert_eq!(parse_volume_size("").unwrap(), 0);
        assert_eq!(parse_volume_size("0").unwrap(), 0);
        assert_eq!(parse_volume_size("1KB").unwrap(), 1024);
        assert_eq!(parse_volume_size("2MB").unwrap(), 2 * 1024 * 1024);
        assert_eq!(parse_volume_size("1.5gb").unwrap(), (1.5 * 1024.0 * 1024.0 * 1024.0) as u64);
        assert_eq!(parse_volume_size("500").unwrap(), 500 * 1024 * 1024);
        assert_eq!(parse_volume_size("4KB").unwrap(), 4096);
    }

    #[test]
    fn rejects_tiny_volume() {
        assert!(parse_volume_size("1B").is_err());
        assert!(parse_volume_size("512B").is_err());
        assert!(parse_volume_size("abc").is_err());
    }

    #[test]
    fn parses_sources_and_strips_quotes() {
        let parsed = parse_sources("  E:/a b\\file.txt  \n\"E:/data/dir\"\n\n");
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0], PathBuf::from("E:/a b\\file.txt"));
        assert_eq!(parsed[1], PathBuf::from("E:/data/dir"));
    }

    #[test]
    fn resolves_base_from_part() {
        assert_eq!(resolve_base("E:/backup/data.tar.gz.001"), PathBuf::from("E:/backup/data.tar.gz"));
        assert_eq!(resolve_base("E:/backup/data.tar.gz.012"), PathBuf::from("E:/backup/data.tar.gz"));
        assert_eq!(resolve_base("E:/backup/data.zip"), PathBuf::from("E:/backup/data.zip"));
    }

    #[test]
    fn part_paths_are_zero_padded() {
        assert_eq!(
            part_path(Path::new("E:/x/data.zip"), 1).file_name().unwrap().to_string_lossy(),
            "data.zip.001"
        );
        assert_eq!(
            part_path(Path::new("E:/x/data.zip"), 12).file_name().unwrap().to_string_lossy(),
            "data.zip.012"
        );
    }

    #[test]
    fn ensures_extension() {
        assert_eq!(
            ensure_extension(PathBuf::from("E:/x/data.zip"), "zip"),
            PathBuf::from("E:/x/data.zip")
        );
        assert_eq!(
            ensure_extension(PathBuf::from("E:/x/data"), "tar.gz"),
            PathBuf::from("E:/x/data.tar.gz")
        );
    }
}
