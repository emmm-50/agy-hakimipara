# C 路径 · 本地连续 JSONL

从独立副本根目录构建。本机隔离目录已缓存 x86_64 Linux 所需依赖。包有自己的锁文件，复用上层 Rust 核心，不加载 Node 或连接服务。

```sh
(
  export HOME="$PWD/.local-rust" TMPDIR="$PWD/.local-rust/tmp"
  export PATH="$HOME/bin:$PATH" CARGO_HOME="$HOME/cargo" RUSTUP_HOME="$HOME/rustup"
  export CARGO_TARGET_DIR="$HOME/continuous-target" TZ=Asia/Shanghai
  cargo build --manifest-path rust/continuous/Cargo.toml --release --locked --offline &&
    "$CARGO_TARGET_DIR/release/hakimi-continuous"
)
```

每行一个完整 JSON 请求，响应为单行 JSON 并立即刷新。各行独立，不保存之前的状态。输入提供固定毫秒时间戳 `now`、会话 `key`、已入库的内存状态 `st`、触发序号、读取权限和快照配置。读取权限缺省为关闭。非 `message` 请求返回 `{packet, text}`，无权限时分别为 null 和空串。

`op="message"` 额外接收 `turn`，其中 `plain` 为进入静默判断的文本，`finalText` 为已转纯文本的回答，`sent` 表示调用方确认发送成功。结果包含 `blocked`、`snapshot`、`direct`、`markedCount` 和 `state`。仅展示的消息及非预览触发项进入回执计算。静默标记或已确认发送的回复按连续水位确认。未执行实际发送、模型调用或状态落盘。

## 同源数据

[固定输入](../perf/2026-12-25-abc.jsonl) 首行只有 `base`，后续各行是 `id` 和 `patch`。每例均在原始 base 的独立副本上按 RFC 7396 合并 patch，对象按字段递归，null 删除键，数组整体替换。只将合并后的完整请求发给进程，不传 id、base 或 patch 包装。JS 对照需将 `st.modelSeenSeqs` 和 `st.shownContextSeqs` 转回 Set，并固定 `TZ=Asia/Shanghai` 与输入时钟。

基线 `b0063e7` 的原 JS 纯函数与 C 比较了 12 个快照和 16 个消息请求，解析 JSON 后一致。基础状态有 12 条未读、36 条历史，含重叠记录；预算 3800 个 UTF-16 码元，显示上限为 12 条未读和 4 条近期消息。低预算预览水位 32、断点水位 28，对应标读 8 条与 4 条。发送成功及静默标记各确认 12 条，失败、拦截和工具已发各确认 0 条。

## 输入边界

无法解析的行仅返回 `{"error":"invalid_json"}`。捕获的处理异常仅返回 `{"error":"processing_failed"}`。同进程交替输入坏 JSON、正常快照、空行、无效 UTF-8 和正常消息，逐行收到响应，错误未泄漏原文。此入口假设字段符合约定，不做完整结构校验。

输入要求合法 Unicode，JSON 内直接携带孤立代理码元不受支持。原 JS 预览截断可能仅保留高代理码元。此时 C 为本行选择未在解码后输入中出现的 BMP 私用字符，按一个码元计预算，序列化时恢复为 JSON 高代理转义。两条连续截断样例含原文 U+FFFD 及 U+E000–U+E002，随后普通请求，均与 JS 一致。若截断时 U+E000–U+F8FF 已无可用字符，该行返回 processing_failed。
