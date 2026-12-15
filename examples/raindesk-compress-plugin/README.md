# RainDesk 压缩与分卷插件（Rust）

一个可被 RainDesk「小工具 / 插件中心」运行时加载的动态库插件，用于**打包压缩**与**分卷压缩**。

## 功能

- 压缩格式：`zip` / `7z` / `tar` / `tar.gz`
  - **tar / tar.gz 为一等公民**：tar 为纯打包，tar.gz = tar 打包 + gzip 压缩（Linux 常用）
  - 每个来源文件/文件夹以自身文件名作为归档内的顶层目录，不会把整条磁盘路径打包进去
- **分卷压缩**：任意格式都能分卷。先把来源压缩成单个归档，再按字节切成 `.001 / .002 / ...`
- **合并分卷**：把 `.001/.002/...` 按序合并回原始归档文件
- 多个来源：可一次把多个文件、文件夹打进同一个压缩包
- 压缩级别：0（仅打包）/ 1（快速）/ 6（标准）/ 9（最小体积）
- 纯 Rust 实现 7z 压缩（sevenz-rust），无需系统安装 7-Zip

## 编译

在项目根目录执行：

```bash
cargo build --release --manifest-path examples/raindesk-compress-plugin/Cargo.toml
```

产物：

```text
examples/raindesk-compress-plugin/target/release/raindesk_compress_plugin.dll
```

Windows 下是 `.dll`，Linux 下是 `.so`，macOS 下是 `.dylib`。

## 安装

1. 在 RainDesk「小工具」页点「安装小工具」，选择上面编译出的 dll；
2. 或手动把 dll 复制到数据目录的 `plugins/` 子目录，然后点「刷新」。

安装后在插件卡片上启用，即可看到三个动作：

| 动作 | 说明 |
| --- | --- |
| 压缩打包 | 把一个或多个文件/文件夹打包成 zip/7z/tar/tar.gz，可设置分卷 |
| 合并分卷 | 把 `xxx.001/xxx.002...` 合并回原始归档 |
| 使用说明 | 查看格式、分卷规则与示例 |

## 用法示例

**压缩 + 分卷（tar.gz，每卷 500MB）**

| 字段 | 值 |
| --- | --- |
| 要压缩的文件/文件夹 | `E:/data/photos`<br>`E:/data/report.docx` |
| 输出压缩包路径 | `E:/backup/photos.tar.gz` |
| 压缩格式 | TAR.GZ |
| 压缩级别 | 6 · 标准 |
| 分卷大小 | `500MB` |

点「压缩打包」后生成：

```text
E:/backup/photos.tar.gz.001
E:/backup/photos.tar.gz.002
...
```

**合并分卷**

把「第一个分卷路径或基本文件名」填 `E:/backup/photos.tar.gz.001`（或 `E:/backup/photos.tar.gz`），点「合并分卷」得到 `E:/backup/photos.tar.gz`。

命令行等价写法（Windows）：

```bat
copy /B E:\backup\photos.tar.gz.001+E:\backup\photos.tar.gz.002 E:\backup\photos.tar.gz
```

7-Zip 可直接打开第一个 `.001` 分卷，无需先合并。

## 分卷大小写法

| 输入 | 含义 |
| --- | --- |
| `500` / `500MB` | 500 MiB |
| `1GB` / `1g` | 1 GiB |
| `650` | 650 MB（一张 CD 容量级别） |
| `4480MB` | 4480 MB（单层 DVD 容量级别） |
| `1KB` / `512B` | 小单位（最小分卷 1KB） |
| 留空 / `0` | 不分卷 |

只有当压缩后的归档**大于**分卷大小时才会真正切分；否则直接输出单个文件。

## 插件接口约定（C ABI）

| 符号 | 签名 | 说明 |
| --- | --- | --- |
| `raindesk_plugin_info` | `extern "C" fn() -> *mut c_char` | 返回元数据 JSON |
| `raindesk_plugin_invoke` | `extern "C" fn(action, args) -> *mut c_char` | 调用动作，args 为 JSON 字符串 |
| `raindesk_plugin_free` | `extern "C" fn(ptr)` | 释放插件返回的字符串 |
| `raindesk_plugin_init` | `extern "C" fn(ctx) -> i32` | 可选，0 表示成功 |
| `raindesk_plugin_shutdown` | `extern "C" fn()` | 可选，卸载前清理 |

`apiVersion` 为 `1`。返回值统一为 JSON，`ok: true` 表示成功，`ok: false` 时带 `error` 字段。

## 备注

- Rust panic 已用 `catch_unwind` 兜住，不会跨越 FFI 边界。
- 归档 writing 采用流式分块（1MB 缓冲），大文件分卷不会一次性读入内存。
- 移除插件时动态库会被移到 `plugins/.trash/`，可手动恢复。
