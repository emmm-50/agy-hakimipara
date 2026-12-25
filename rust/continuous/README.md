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

每行一个完整 JSON 请求，响应为单行 JSON 并立即刷新。各行独立，不保存之前的状态。输入提供固定毫秒时间戳 `now`、会话 `key`、已入库的内存状态 `st`、触发序号、读取权限和快照配置。读取权限缺省为关闭。除 `op="message"` 和 `op="event"` 外，默认走快照路径，返回 `{packet, text}`，无权限时分别为 null 和空串。

`op="message"` 额外接收 `turn`，其中 `plain` 为进入静默判断的文本，`finalText` 为已转纯文本的回答，`sent` 表示调用方确认发送成功。结果包含 `blocked`、`snapshot`、`direct`、`markedCount` 和 `state`。仅展示的消息及非预览触发项进入回执计算。静默标记或已确认发送的回复按连续水位确认。未执行实际发送、模型调用或状态落盘。

## 离线回放一轮事件

`op="event"` 把 B 路径（Node + N-API）已有的唤醒判断、轮次文本收集、静默判断、快照、直出、回执、延迟与收尾计算串成一次本地调用。C 直接使用 Rust 核心。调用方提供已入队后的状态和本轮事实，进程不接收实时推送、不维护会话队列、不等待定时器，也不调用模型、发送消息或持久化状态。

从副本根目录使用上面构建的可执行文件，回放[事件数据](../perf/2026-12-25-events.jsonl)中的私聊。该条 patch 没有删除字段，因此可用 jq 的对象递归合并 `*`。其他样例中的 null 可能表示删键，批量回放应按下文 RFC 7396 合并。

```sh
(
  export HOME="$PWD/.local-rust" TMPDIR="$PWD/.local-rust/tmp" TZ=Asia/Shanghai
  jq -cs '.[0].base * (map(select(.id == "event-private"))[0].patch)'     rust/perf/2026-12-25-events.jsonl |
    "$HOME/continuous-target/release/hakimi-continuous"
)
```

私聊示例返回 `reason="private"`、`isDirect=true`。这两个字段说明为何唤醒，发送结果由上层提供。

### 输入

- `key`、`st`、`triggerSeq` 对应同一会话和已入队消息。`event` 提供发送者、身份和消息段，`selfUserId`、`selfNickname` 标识自己。上层解析引用目标 `quoteTargetIsSelf`、关联发言人 `related`（含 `id` 和 `directed`，无关联可省略）、`turn.directedAtAi` 和点名判断 `roleCall`，并提供 `muted`、`replayed`。
- `st.wakeConfig` 提供会话触发规则，`wake` 提供发言人概率、别名及时间窗口等配置。快照沿用 `context`、`includeRecent`、`canReadUnread` 和 `canReadRecent`。回放固定 `now`、`turn.turnStart`（毫秒）与 `randomRoll`（[0, 1)）。实时调用时应由上层按实际时钟和随机抽样给值，不能沿用样例常量。
- `turn.plain`、`turn.mode`、`turn.threshold` 用于判断静默。`turn.events` 数组按顺序提供 `turn/start`、`assistant/message`、工具事件和 `turn/end`，轮次号在 `data.turn`，正文在 `data.message.content`，结束原因在 `data.reason.kind`。数组存在时收集结果覆盖 `turn.completed` 和 `turn.finalText`，省略数组时可直接提供这两项。路由计算覆盖 `turn.reason`、`turn.isDirect`。
- `turn.sent` 必须是布尔值，只有上层确认直出实际发送成功才填写 true。工具发送成功单独传 `turn.sendToolSucceeded`。工具事件本身不能代替发送确认。

### 输出与回执

顶层返回 `reason`、`isDirect`、`postMuteWaitExplicitAt`、`speakerWakeBatch` 和以下三项。未唤醒时 `reason` 和三项均为 null。静默拦截时 `result.blocked=true`，`plan` 与 `outcome` 均为 null。

- `plan` 给出延迟安排，`outcome` 给出收尾建议（无动作计数、唤醒配置重置、回复与耗时），不适用时可为 null。
- `result` 沿用 `message` 的结构。当前按 reserved2 开启直出。只有轮次完成、会话键及去空白后的正文非空，且没有静默轮次、工具发送成功、显式标读或显式设置唤醒配置，才考虑直出。
- 自动回执有两种触发条件。`result.direct.kind="silent"` 可直接确认，`"reply"` 还要求 `turn.sent=true`。展示记录和非预览触发项用于计算连续已读水位，单纯引用不能跨过未展示的缺口。`result.markedCount` 和 `result.state` 是本轮计算结果，不代表服务端已写入。

## 同源数据

[固定输入](../perf/2026-12-25-abc.jsonl) 首行只有 `base`，后续各行是 `id` 和 `patch`。每例均在原始 base 的独立副本上按 RFC 7396 合并 patch，对象按字段递归，null 删除键，数组整体替换。只将合并后的完整请求发给进程，不传 id、base 或 patch 包装。JS 对照需将 `st.modelSeenSeqs` 和 `st.shownContextSeqs` 转回 Set，并固定 `TZ=Asia/Shanghai` 与输入时钟。

基线 `b0063e7` 的原 JS 纯函数与 C 比较了 12 个快照和 16 个消息请求，解析 JSON 后一致。基础状态有 12 条未读、36 条历史，含重叠记录；预算 3800 个 UTF-16 码元，显示上限为 12 条未读和 4 条近期消息。低预算预览水位 32、断点水位 28，对应标读 8 条与 4 条。发送成功及静默标记各确认 12 条，失败、拦截和工具已发各确认 0 条。

## 输入边界

无法解析的行仅返回 `{"error":"invalid_json"}`。捕获的处理异常仅返回 `{"error":"processing_failed"}`。同进程交替输入坏 JSON、正常快照、空行、无效 UTF-8 和正常消息，逐行收到响应，错误未泄漏原文。此入口假设字段符合约定，不做完整结构校验。

输入要求合法 Unicode，JSON 内直接携带孤立代理码元不受支持。原 JS 预览截断可能仅保留高代理码元。此时 C 为本行选择未在解码后输入中出现的 BMP 私用字符，按一个码元计预算，序列化时恢复为 JSON 高代理转义。两条连续截断样例含原文 U+FFFD 及 U+E000–U+E002，随后普通请求，均与 JS 一致。若截断时 U+E000–U+F8FF 已无可用字符，该行返回 processing_failed。
