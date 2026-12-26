# 发布前隐私检查（PRIVACY）

> 本项目会接触真实 QQ 号、群号、本机路径、令牌和聊天内容。误提交后，敏感信息可能长期保留在
> 公开 Git 历史及已有克隆、fork 中。发布前扫描是必要步骤，扫描结果仍需人工判读，不能机械忽略。

## 一、运行扫描

从仓库根目录构建独立的 [Rust 扫描器](../../rust/privacy-scan)。默认使用 Git 列出已跟踪文件和未忽略的新文件。构建依赖已缓存时可以给 Cargo 加 `--offline`，扫描过程只读本地文件和 Git 对象。

```sh
cargo build --locked --release --manifest-path rust/privacy-scan/Cargo.toml --target-dir dist/target
dist/target/release/privacy-scan
dist/target/release/privacy-scan --tracked-only
dist/target/release/privacy-scan --history
dist/target/release/privacy-scan --tracked-only --history --json
```

- `--history` 需要完整克隆；浅克隆可先运行 `git fetch --unshallow`。
- 历史扫描按历史 blob 检查，同一内容不会因出现在多个提交中而重复报告。
- 当前工作树扫描通过不代表历史干净，普通修复提交也不会消除历史命中。

退出码：`0` = 未发现命中，`1` = 有命中，`2` = 规则或扫描目录等执行错误。

普通模式在源码包没有 Git 元数据时按忽略规则遍历目录，跳过符号链接。`--tracked-only` 必须能读取 Git 索引。`--history` 遇到浅克隆、对象缺失或批量读取失败会返回 2。

工作树检查文件名、角色卡、账号和内容。历史扫描对本地全部引用可达的文本对象检查 Windows 路径、私钥头、带凭据 URL 和已知密钥前缀。两者的规则范围不同。

## 二、内置规则

| 规则 | 说明 |
| --- | --- |
| 本机绝对路径 | 例如 Windows 用户目录和其他工作盘路径 |
| QQ 号 / 群号 | 识别常见真实账号长度；文档占位符与测试夹具按规则排除 |
| 高熵串 | 检查疑似令牌，同时降低 Git SHA、环境变量名和文件名等误报 |
| 凭据赋值 | 检查 `accessToken` 等字段后的实际值，不把空值或键名当作泄漏 |
| 私钥与带凭据 URL | 检查私钥头和 `https://user:pass@host` 等形式 |
| 不应入库的文件 | 包括 `config.json`、`state/`、`audio/`、日志和备份文件 |

## 三、命中后怎么处理

| 情况 | 处理 |
| --- | --- |
| 真实账号、路径、令牌或聊天内容 | 删除或替换为占位符；凭据应立即轮换，不能只改显示文本 |
| 文件本就不应入库 | 从版本控制移除并加入 `.gitignore`；已经提交过的，继续评估历史处置 |
| 脱敏模板、测试夹具或文档示例的误报 | 先核实内容，再添加精确豁免，不要直接关闭整条规则 |

### 本地规则文件

模板为 [`privacy-rules.example.json`](../../scripts/privacy-rules.example.json)。复制为
`scripts/privacy-rules.json` 后填写本机真实标识；该文件必须保持被 `.gitignore` 排除。
本地规则与内置默认规则合并。`deny` 使用 Rust 的 `fancy-regex` 语法，支持前后查找和 `i`、`m`、`s` 标志。全局匹配和 Unicode 默认开启，兼容 `g`、`u`。无法解析的规则或不支持的标志会使扫描失败。

```jsonc
{
  "deny": [
    { "name": "我的真实群号", "pattern": "1001[0-9]{6}", "flags": "" }
  ],
  "denyFiles": ["notes/", "*.private.md"],
  "allowPaths": ["examples/public-templates/"]
}
```

`denyFiles` 中以斜杠结尾的目录规则覆盖子文件。`allowPaths` 支持前缀或 `*` 通配。它是已核实内容的误报豁免，不表示该文件以后无需检查。

## 四、敏感信息已经提交或公开

| 情况 | 建议 |
| --- | --- |
| 尚未提交 | 从工作区和暂存区移除敏感内容，再重新检查 |
| 已提交但未推送 | 回退相应提交并清理内容；保留需要的非敏感修改 |
| 已推送或可能已被克隆 / fork | 先轮换全部相关凭据，再评估历史清理、协作者通知和必要的重新发布方案 |

历史重写会影响所有已有克隆、分支和 fork，需要单独制定协调方案。不要认为删除最新提交、
重发 release 或简单 force push 就能撤销已经发生的泄露。

## 五、CI 用法

```yaml
- name: Privacy scan
  run: cargo run --locked --release --manifest-path rust/privacy-scan/Cargo.toml -- --tracked-only --history
```

CI 使用完整克隆，同时扫描跟踪文件和 Git 历史。

## 六、历史扫描存档

### 2026-09-20 首次扫描

当时发现的主要问题包括：控制台中的真实群号、本地文档中的 QQ 号与本机路径，以及测试夹具和
配置键名造成的误报。当时的处理方向是替换真实占位内容、区分误报，并限制本地文档进入公开仓库。
这些结论只用于追溯，不代表当前文件清单或当前扫描结果。

### 2026-10-31 发布前复核

历史扫描报告 15 处旧提交中的本机路径；当前工作树未命中。本次未改写公开历史。
后续如需清理，应另行评估凭据轮换、协作者通知和已有克隆 / fork 的影响。
