# RainDesk 数据库驱动 DLL 协议

导入 / 导出小工具通过本协议调用数据库驱动，内置 MySQL、Oracle 驱动也按此实现。把按协议编译的动态库放到**数据目录下的 `db-drivers/`**，小工具即可在「驱动」字段中按 `name` 使用，无需改宿主代码。

> `raindesk_db_query` 为查询扩展（SELECT 返回结果行），旧驱动不实现也能继续用于导入；导出工具会给出明确提示。

## 目录

```
<数据目录>/db-drivers/
  raindesk_mysql_driver.dll     # name = mysql
  raindesk_oracle_driver.dll    # name = oracle
  your_driver.dll               # 自定义驱动
```

数据目录位置可在小工具页面顶部看到，也可用 `get_data_dir` 命令读取。

## 导出函数（C ABI，所有返回字符串由驱动分配）

| 函数 | 签名 | 说明 |
| --- | --- | --- |
| `raindesk_db_info` | `fn() -> *mut c_char` | 返回驱动元数据 JSON |
| `raindesk_db_connect` | `fn(config: *const c_char) -> *mut c_char` | 建立连接，返回 handle |
| `raindesk_db_exec` | `fn(handle: *const c_char, sql: *const c_char, params: *const c_char) -> *mut c_char` | 执行非查询语句 |
| `raindesk_db_query` | `fn(handle: *const c_char, sql: *const c_char, params: *const c_char) -> *mut c_char` | 执行查询语句，返回列名与结果行（可选扩展） |
| `raindesk_db_begin` | `fn(handle: *const c_char) -> *mut c_char` | 开启事务 |
| `raindesk_db_commit` | `fn(handle: *const c_char) -> *mut c_char` | 提交事务 |
| `raindesk_db_rollback` | `fn(handle: *const c_char) -> *mut c_char` | 回滚事务 |
| `raindesk_db_close` | `fn(handle: *const c_char) -> i32` | 关闭连接，0 成功 |
| `raindesk_db_free` | `fn(ptr: *mut c_char)` | 释放上面函数返回的字符串 |

- 所有字符串均为 UTF-8、以 NUL 结尾，由驱动用 `CString::into_raw` 分配，调用方用 `raindesk_db_free` 释放。
- 驱动内部 panic 必须自行 `catch_unwind`，不能跨 FFI 传播。
- 接口版本 `apiVersion` 当前为 **1**。

### `raindesk_db_info` 返回

```json
{"apiVersion":1,"name":"mysql","displayName":"MySQL","description":"MySQL 数据库驱动"}
```

`name` 是导入小工具里填写的驱动标识，建议小写英文、不带空格。

### `raindesk_db_connect(config)` 返回

```json
{"ok":true,"handle":"c_1"}
```

失败时：

```json
{"ok":false,"error":"连接失败：..."}
```

`config` 是导入小工具传入的连接参数 JSON，驱动自行定义字段。小工具页面用「主机 / 端口 / 用户名 / 密码 / 库名」等常规字段收集后组装该 JSON；自定义驱动还可用「附加配置（JSON）」补充私有字段。内置驱动格式：

- MySQL：`{"host":"127.0.0.1","port":3306,"database":"test","user":"root","password":"123456"}`
- Oracle：`{"user":"scott","password":"tiger","connectString":"localhost:1521/orcl"}`

### `raindesk_db_exec(handle, sql, params)` 返回

```json
{"ok":true,"affected":1,"lastInsertId":"12"}
```

失败时：

```json
{"ok":false,"error":"SQL 错误：..."}
```

- `sql` 中的占位符统一写 `?`，驱动负责转成自己数据库的写法（Oracle 转成 `:p1`、`:p2`…）。
- `params` 是 JSON 数组字符串，如 `["1","tom",null]`；元素为字符串或 `null`，驱动按目标列类型绑定。

### `raindesk_db_query(handle, sql, params)` 返回

```json
{"ok":true,"columns":["id","name"],"rows":[["1","tom"],["2","jerry"]]}
```

- `columns` 为查询结果的列名；`rows` 的每一项与 `columns` 一一对应，统一为字符串，`NULL` 返回空字符串。
- 无结果行时返回 `{"ok":true,"columns":[],"rows":[]}`，仍视为成功。
- 失败时同样返回 `{"ok":false,"error":"..."}`。
- 占位符与参数格式与 `raindesk_db_exec` 完全一致：`?` 由驱动转成数据库自身写法，参数传 JSON 数组字符串。
- 该接口为**可选扩展**：只做导入的驱动可以不实现；数据库导出文本工具依赖它。

事务函数统一返回 `{"ok":true}` 或 `{"ok":false,"error":"..."}`。

## 开发自定义驱动

1. 新建 Rust `cdylib` crate，按上表导出 C 函数。
2. `raindesk_db_info` 里声明 `apiVersion: 1` 和唯一的 `name`。
3. 用 `CString::into_raw` 返回 JSON，导出 `raindesk_db_free` 释放。
4. `cargo build --release`，把生成的 `.dll` 复制到 `<数据目录>/db-drivers/`。
5. 在小工具页刷新，导入小工具的「驱动」字段填你的 `name` 即可。

可以参考 `examples/db-drivers/mysql/src/lib.rs`，它包含字符串分配、panic 兜底、句柄管理和占位符转换的完整实现。
