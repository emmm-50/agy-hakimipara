# 哈基米 Rust 独立版与 JSONL 入口

无参数时只通过标准输入输出回放。独立运行由同一个可执行文件提供启动、监督、HTTP 控制台、桌面 MCP、会话工具和守卫。发行版不需要 Node、node_modules 或旧版桥接进程。前端仍是内嵌的浏览器 JavaScript，MCP Apps SDK 和内置表情随程序发布。原版安装方法见 [node 分支](https://github.com/emmm-50/agy-hakimipara/tree/node)。

## 独立副本

按[仓库首页](../../README.md)构建并导出后，发行目录为 `dist/hakimi/`。首次导出使用空配置。只用该目录内的 `hakimi-continuous` 操作这份副本。下文的命令示例均在发行目录执行。若移动目录，应在新位置重新执行 `./hakimi-continuous --export-plugin`，它会按当前位置生成桌面插件清单、MCP 和守卫路径及许可文件，不写入任何客户端目录。首次打包时将程序单独复制到新的私有目录，不要覆盖旧插件。

```sh
./hakimi-continuous --init
./hakimi-continuous --doctor
./hakimi-continuous --start
./hakimi-continuous --status
./hakimi-continuous --stop
```

- `--serve` 在前台运行。后台的 `--start` 可重复执行。`--restart` 和 `--stop` 通过私有套接字只控制当前副本。启动后用 `--console` 获取回环地址，返回值带本次访问密钥，不要记录或转发。端口在重启后可能变化。
- 已导出的桌面入口 `--desktop-mcp` 被客户端显式调用时可拉起同目录实例。工作进程重启后只重建协议握手，不重放业务请求。切换配置后需重新连接。模型工作区使用单独的按回合授权套接字，无法从该入口取得管理权限。普通桌面会话的守卫默认只自动允许只读工具和进度操作，其余交客户端询问。旧版宽松行为仅在私有配置顶层显式设置 `normalSessionPolicy="permissive"` 时生效。
- 数据根目录是可执行文件旁的 `hakimi-data/`，目录权限 0700，配置权限 0600。开发构建放在 `.local-rust/continuous-target/release/` 时，仍以原来的 `.local-rust/` 为根。两者不自动探测其他数据目录。
- 当前版本适用于本机 Linux，依赖系统 SQLite 和 FTS5。音视频需要 ffmpeg、ffprobe，系统语音使用 eSpeak NG。模型和生图各自需要授权的外部可执行文件及其独立环境。使用原生二进制可避免引入基于 Node 的外部启动器。默认不启用模型、消息网关、联网服务或发送。

## 导入旧配置与快照

停下目标副本后，将一份已关闭且完成 WAL 检查点的旧版副本置于 `hakimi-data/import/demo/`。下列相对路径从该批次目录起算，不会扫描本机账户或旧插件目录。

| 来源 | 用途 |
|---|---|
| `config.json` | 必需。映射白名单、权限、唤醒、直出、上下文、模型和服务选项 |
| `roles/*.md`、`state/current-role.json`、`state/initial-prompts.json` | 角色卡、会话覆盖、初始提示 |
| `state/mode.json`、`state/bot-permissions.json`、`state/slang.json`、`state/group-styles.json` | 模式、动作权限、词库与群风格 |
| `state/memory-v2.sqlite` | 历史、成员、事实、关系、好感度、冲突、索引及相关记录 |
| `state/social-v2.json`、`shared-memory.json`、`token-usage.jsonl`、`reminders.json`、`feedback.json` | 这五个文件同放在 state 下。导入会话状态、共享记忆、用量、暂停的提醒及反馈 |
| `audio/`、`assets/cat-avatar.png` 或 `.jpg` | 复制合法音频和自定义形象图，PNG 优先 |

```sh
./hakimi-continuous --import demo
./hakimi-continuous --use demo
./hakimi-continuous --doctor
```

导入只读源文件，创建 `profiles/demo.json`、`history/profile-demo.sqlite` 及相应媒体目录。必须显式选用批次。用 `--use default` 可切回空配置。重导核对映射后的设置、媒体和数据库快照，保持已有运行数据。源批次变化时另取名字。缺失已导入库或快照标记不匹配时拒绝启动。备份时应在停止后保留整个数据根目录。Rust 不直接写旧库，不提供双向同步。

导入报告区分跳过项、归档项和已生效内容。无法安全绑定到会话的旧记录不会用于召回。未带入原凭据、正在进行的模型回合或旧的发送授权。缺失自号时保留授权只读查询并禁用唤醒，准备合成批次时可在源配置设置 `selfUserId`。缺失模式默认采用 reserved2，未知非私有代理预设会标记 `needsPresetReview` 并禁用自动唤醒。宿主对显式设为 false 的 `config.permissions.canWake` 或 `config.policy.canWake` 保留已授权的历史记录和查询，禁止新消息、通知及既有定时项自动派发。旧式离线样例未提供该字段时保持原行为。

仅在另行授权的环境配置传输。私有配置内的 `runtime.model` 或 `runtime.onebot` 可以显式选择 `"imported"`，使用已清洗的旧参数，也可直接提供对象。模型必须另设顶层 `modelBin` 绝对路径。顶层 `persistentHome=true` 时，`--model-home private:40001` 这类命令可为当前配置和指定会话准备独立模型目录，不继承日常登录。网关只支持本机回环，反向监听默认分配临时端口。启用顶层 `useAuthFile` 时从数据根目录 `tmp/<批次名>.auth` 读取 0600 的独立认证文件。账号绑定、发送审核、工具权限和 `runtime.services.online` 分开检查。直接 JSONL 的 `--runtime` 仍要求合成模式。托管配置的非合成模式另要求有效自号，不允许后续从标准输入注入业务事件。

### 选择整个实例的模型后端

在停用的私有配置中设置顶层 `modelBin` 和 `runtime.model`。一个实例只运行一个后端，重启后生效。不按群、私聊或消息分流，不在失败时改用其他供应商。省略 `backend`、显式指定 `agy` 或使用原有 AGY 导入配置时沿用原行为。Codex 和 DSH 只使用全局指定的模型和档位，忽略以前保存的 AGY 模型选择。

| `backend` | 程序和协议 | `effort` 可选值 |
| --- | --- | --- |
| `agy` | AGY CLI，默认 `stream`，也支持 `print` | 沿用已有配置 |
| `codex` | Codex CLI 的 `app-server`，常驻，按线程续接 | low、medium、high、xhigh |
| `dsh` | DeepSeek Harness 的 `headless --json`，每轮启动并按会话 ID 续接 | low、high、max |

下例只列需要合并的字段。保留原配置中的 `runtime.synthetic` 和其他设置。把 `modelBin` 换成本机受信任的绝对路径。新后端必须明确指定模型，省略档位或填 `none` 由对应 CLI 决定。模式由后端确定，不必再写 `mode`。

```json
{
  "modelBin": "/opt/bin/codex",
  "persistentHome": true,
  "runtime": {
    "model": {"backend": "codex", "model": "gpt-6.3-astra", "effort": "medium", "mcp": true}
  }
}
```

使用 DSH 时，将程序改为支持外部 `DSH_HOME` 的 DSH 可执行入口，示例为 `/opt/dsh/dsh.sh`，再把 `runtime.model` 整体换成 `{"backend":"dsh","model":"deepseek-flash","effort":"high","mcp":true}`。启动器需自行找到适配的 Node.js。请勿使用会自行追加任务参数、写入日常任务日志的委派脚本。

#### 在控制台切换（实验功能）

进入「模型与引擎」，先选后端，再选模型和推理强度。托管实例需要控制台、状态读取、模型管理和运行管理权限。浏览器只能提交后端名称、模型和档位。程序路径和登录由本机管理。

- 使用 AGY 时，进入模型页会在没有缓存时调用 `agy models`。点击「刷新模型库」可以重新读取。相同模型的不同档位合并展示。没有独立档位的条目跟随模型。点击「应用模型与思考程度」后从下一轮生效，会话单独设置继续保留。
- Codex 从独立的 `CODEX_HOME` 运行 `codex debug models`。展示 CLI 返回的可见模型与适配器支持的档位。没有专用登录时，仅预览 CLI 内置目录，预览不能用于保存。模型库不保证余额或调用权限。
- DSH 使用 `deepseek-official` 的 `GET https://api.deepseek.com/models`，限本机为该会话准备的密钥，不跟随重定向。档位按 DSH 适配器支持的范围显示。缺少密钥时提示配置。
- 切换后端、修改 Codex 或 DSH 的全局模型，需要保存并重启桥接。待生效选择可撤销。切回 AGY 会恢复原有 AGY 全局和会话设置，随后可在模型卡片调整。
- 每次只刷新一个目录。刷新失败保留已有选择和上次成功的列表。缓存保存在副本数据根目录的私有文件，按配置、程序、后端和来源会话区分。多群时用顶层 `modelCatalogScope` 指定白名单中的会话。只有一个群时优先用该群，没有群且只有一个私聊时用该私聊。其他会话仍分别登录，各账号实际权限可能不同。

下面是为 AGY 实例添加两个备选后端的示例。只填已授权程序的真实路径，先准备好各会话的专用登录，再启用对应后端。

```json
{
  "persistentHome": true,
  "modelCatalogScope": "group:1001",
  "modelBackends": {
    "codex": {"modelBin": "/opt/bin/codex"},
    "dsh": {"modelBin": "/opt/dsh/dsh.sh"}
  }
}
```

原始后端继续使用顶层 `modelBin`。可选的 `modelBackends.<后端>.models` 按模型 ID 映射到允许的档位数组，设置后将限制动态列表。AGY 还遵守 `config.allowedModels`。原始后端为 Codex 或 DSH 时，可配置 `modelBackends.agy` 的 `modelBin`、`model` 和 `mode`。

全局选择保存在顶层 `modelSelection`。私有配置文件改动后需重启。要回到原始后端，可在停用副本后移除 `modelSelection`。普通 AGY 模型选择和会话覆盖沿用原有数据库。

**独立登录与工具。** 托管运行需开启 `persistentHome` 并为每个授权会话单独准备凭据。用 `--model-home private:40001` 取得该会话目录，以下路径均相对于该目录。目录权限用 0700，不链接日常开发目录。后端、账号、角色、会话或初始提示变化可能使旧续接标识失效。历史与角色保留在宿主，原生线程不会跨后端传递。

- Codex 在 `codex/.codex` 保存独立登录和线程。从空目录使用该会话的 `HOME`（`codex` 子目录）与 `CODEX_HOME`（`codex/.codex`）执行 `codex login`。不要在其中放 `config.toml`。适配器要求只读的专用权限配置，关闭内置命令、插件、联网搜索和生图，不批准交互请求。只有当前线程及回合成功结束且标记为 `final_answer` 的可展示正文才可直出。未标记最终阶段的模型会取消该轮。
- DSH 从 `dsh/.dsh/api-key` 读取单行密钥，文件必须为 0600 的普通文件，拒绝链接。专用只读配置只放行该轮已有权限的 OneBot MCP 工具。DSH 的思考事件可能延后或截断，思考字数与计时只针对实际收到的事件。只有最后的回合和 `final` 都成功、会话 ID 匹配且进程正常退出才接受回复。
- 两者都支持 `mcp:false`。启用时，工具请求仍由 Rust 按当前会话与授权复核。AGY 本地图片目录不会提供给其他后端。未登录、缺少密钥或额度不足时不会把报错发进 QQ。直接运行合成 `--runtime` 使用临时目录，不能借用托管凭据。

控制台已用隔离托管副本验证模型与档位联动、保存、撤销、重启生效和 AGY 设置保留。用 Codex CLI 0.177.3 在空登录下验证了建线程、权限配置、OneBot MCP 工具发现和未登录取消。DSH 0.3.0-rc.5 仅核对命令、配置合成、事件协议和缺少密钥时的取消。未验证真实推理、跨进程续接、实际模型工具调用或 QQ 收发。

### 模型选择和会话续接

如需比较旧版模型设置，批次的 `state/sessions.json` 和 `state/agy-sessions.json` 须同时存在。程序核对会话映射、策略、预设和白名单，只保留显式选中且不同于全局默认的模型与档位。候选数在导入报告的 `modelSelectionCount` 中显示，候选值位于私有配置的 `config.legacyImport.startup.modelSelections`。不导入旧 CLI 会话标识或工作目录。

旧版的全局切换也可能标记为显式选择，因此默认不套用候选。操作者可在停用的私有配置顶层设置 `restoreSessionModels=true`，下次加载该配置时会初始化一次，已有的会话选择优先。若设置了 `config.allowedModels` 或 `config.allowedEfforts`，超出相应范围的候选会跳过。否则用候选标签补充目录。切回继承后重启仍保留继承。

仅当托管的模型显式开启独立持久目录时，Rust 才保存已结束回合的本地续接标识。标识受当前配置、账号、模型程序、角色和初始提示约束。下一回合开始时先撤掉旧续接记录，避免异常中止后错误续接。重置会清理对应的进程与绑定。普通临时运行不跨进程恢复模型上下文。

下列离线复测使用合成数据和临时回环。[日常功能复核](../perf/2026-12-26-parity.md) 记录了当前发行版的修复与验收。[迁移、重启与性能记录](../perf/2026-12-26-standalone.md) 说明了实测范围和仍需外部环境验证的部分。

## 当前入口与边界

- [本机传输](#本机隔离传输) 由 `--runtime` 显式启用。可选兼容模型子进程、消息回环连接、控制台 HTTP 与两类 MCP 标准流，共用同一 Rust 宿主。只用于授权的本机合成环境。

- [独立宿主](#由-rust-管理回合的离线宿主) 用 `--host` 运行。调用方只需提供可信配置、带外层时间的业务事件、工具参数和执行结果。Rust 自行选择到期会话、准备上下文并分派离线计划。它和逐步驱动的 `--sessions` 共用同一套状态与回执事务。

- 无参数时适合逐条回放快照、message、event 和 incoming。每条由调用方提供状态。
- `--sessions` 由进程按会话保存状态。普通分阶段流程为 enqueue → fire 或 tick → prepare → 可选工具操作与 cliStream → complete → 有待发候选时 confirm。工具发送单独调用 confirmSend。时间、授权、模型结果和实际发送结果都来自可信上层。
- `--history-db 文件名` 只打开构建副本下的隔离历史库。与 `--sessions` 合用可显式启用事实、共享记忆和用量接口。需要跨进程恢复会话时再加 `--persist-sessions`。活动回合、工具授权和计时器不恢复。
- 已做本机合成输入和回环传输验证。回放不需要生产存储、模型账号或生产消息端。只有已确认的气泡会记为成功。

## 构建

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

每行一个完整 JSON 请求，响应为单行 JSON 并立即刷新。默认各行独立，不保存之前的状态。输入提供固定毫秒时间戳 `now`、会话 `key`、会话状态 `st`、触发序号（`incoming` 自动分配）、读取权限和快照配置。读取权限缺省为关闭。未指定 op 时走快照路径，返回 `{packet, text}`，无权限时分别为 null 和空串。

`op="message"` 额外接收 `turn`，其中 `plain` 为进入静默判断的文本，`finalText` 为已转纯文本的回答，`sent` 表示调用方确认发送成功。结果包含 `blocked`、`snapshot`、`direct`、`markedCount` 和 `state`。仅展示的消息及非预览触发项进入回执计算。静默标记或已确认发送的回复按连续水位确认。未执行实际发送、模型调用或状态落盘。

## 离线回放一轮事件

`op="event"` 把 B 路径（Node + N-API）已有的唤醒判断、轮次文本收集、静默判断、快照、直出、回执、延迟与收尾计算串成一次本地调用。C 直接使用 Rust 核心。调用方提供已入队后的状态和本轮事实，进程不接收实时推送、不维护会话队列、不等待定时器，也不调用模型、发送消息或持久化状态。

从副本根目录使用上面构建的可执行文件，回放[事件数据](../perf/2026-12-25-events.jsonl)中的私聊。该条 patch 没有删除字段，因此可用 jq 的对象递归合并 `*`。其他样例中的 null 可能表示删键，批量回放应按下文 RFC 7396 合并。

```sh
(
  export HOME="$PWD/.local-rust" TMPDIR="$PWD/.local-rust/tmp" TZ=Asia/Shanghai
  jq -cs '.[0].base * (map(select(.id == "event-private"))[0].patch)' rust/perf/2026-12-25-events.jsonl |
    "$HOME/continuous-target/release/hakimi-continuous"
)
```

私聊示例返回 `reason="private"`、`isDirect=true`。这两个字段说明为何唤醒，发送结果由上层提供。

### 输入

- `key`、`st`、`triggerSeq` 对应同一会话和已入队消息。`event` 提供发送者、身份和消息段，`selfUserId`、`selfNickname` 标识自己。上层解析引用目标 `quoteTargetIsSelf`、关联发言人 `related`（含 `id` 和 `directed`，无关联可省略），并提供 `muted`、`replayed`。
- `st.wakeConfig` 提供会话触发规则，`wake` 提供发言人概率、别名及时间窗口等配置。快照沿用 `context`、`includeRecent`、`canReadUnread` 和 `canReadRecent`。回放固定 `now`、`turn.turnStart`（毫秒）与 `randomRoll`（[0, 1)）。实时调用时应由上层按实际时钟和随机抽样给值，不能沿用样例常量。
- `turn.plain`、`turn.mode`、`turn.threshold` 用于判断静默。`turn.events` 数组按顺序提供 `turn/start`、`assistant/message`、工具事件和 `turn/end`，轮次号在 `data.turn`，正文在 `data.message.content`，结束原因在 `data.reason.kind`。数组存在时从已结束的轮次收集文本，直出分类前将 Markdown 转成纯文本，收集结果覆盖 `turn.completed` 和 `turn.finalText`，省略数组时可直接提供这两项。路由计算覆盖 `turn.reason`、`turn.isDirect`。
- `turn.sentMessages` 是上层确认已发出的直出文本数组，优先于 `turn.sent`。失败传空数组，部分成功仅传已发部分。缺省时兼容布尔值 `turn.sent=true`，表示候选直出消息均已发出。工具发送成功单独传 `turn.sendToolSucceeded`。工具事件本身不能代替发送确认。

`event` 和 `incoming` 均可显式指定 `turn.directedAtAi` 和 `roleCall`，传 false 也生效。省略前者时，仅在提问触发规则需要时使用未裁剪的 `turn.plain` 判断。省略后者时，关键词触发可根据 `sessionRole`、对应消息正文及引用对象判断点名，决定是否采用直接唤醒的等待窗口。

### 输出与回执

根字段 `delivered` 表示本轮提示是否已投递，省略时沿用已投递的回放语义。它与本轮回复的发送确认 `turn.sent` 不同。显式传 `delivered=false` 时仍可计算快照与延迟计划，但不按已展示处理，不直出，不确认已读，不更新发言人活动或无行动计数。此时 `direct` 和 `outcome` 为 null，`markedCount` 为 0。

顶层返回 `reason`、`isDirect`、`postMuteWaitExplicitAt`、`speakerWakeBatch` 和以下三项。未唤醒时 `reason` 和三项均为 null。静默拦截时 `result.blocked=true`，`plan` 与 `outcome` 均为 null。

- `plan` 给出延迟安排，`outcome` 给出收尾建议（无动作计数、唤醒配置重置、回复与耗时），不适用时可为 null。
- `result` 沿用 `message` 的结构。当前按 reserved2 开启直出。只有轮次完成、会话键及去空白后的正文非空，且没有静默轮次、工具发送成功、显式标读或显式设置唤醒配置，才考虑直出。
- 自动回执有两种触发条件。`result.direct.kind="silent"` 可直接确认，`"reply"` 要求整批正文均确认发送。部分成功只记录已发内容，保留未读。展示记录和非预览触发项用于计算连续已读水位，单纯引用不能跨过未展示的缺口。`result.markedCount` 和 `result.state` 是本轮计算结果，不代表服务端已写入。

## 从入队前开始回放

`op="incoming"` 覆盖 reserved2 的普通消息路径。使用[合成输入](../perf/2026-12-25-incoming.jsonl)的首行即可回放一条群消息。该行的 `base` 本身就是 `incoming-text` 的完整请求。

```sh
(
  export HOME="$PWD/.local-rust" TMPDIR="$PWD/.local-rust/tmp" TZ=Asia/Shanghai
  head -n 1 rust/perf/2026-12-25-incoming.jsonl | jq -c '.base' |
    "$HOME/continuous-target/release/hakimi-continuous"
)
```

输入 `st` 是本条消息**尚未入队**时的状态，包含会话已有的未读、近期消息、读水位、`bootstrapSent` 和唤醒配置。`seenMessageIds` 是按插入顺序排列的 `会话键:消息ID` 字符串数组。非空消息 ID 同时检查此数组和本会话近期记录，新增后最多保留 500 个去重键。空 ID 可重复入队。

上层传入解析后的 `event`、`textContent`、`turn.plain`、`isOwner`、`ownerQQ`、结构化 `media` 和已核验的 `forwardIds`。可选 `quote` 必须由上层确认同群，含 `messageId`、`userId`、`sender`、`text`。本入口先匹配引用或 @，再匹配正文别名，算出 `related`。多位发言人同时符合条件时，沿用 JS 的 `Object.keys(wake.speakerAliases)` 顺序。规范数组索引键（0 至 4294967294）按数值升序排在前面，其余键（包括更大的 QQ 号）按传入顺序匹配。上层仍提供 `quoteTargetIsSelf`、暂停和禁言状态，以及本轮的合成事件与发送确认。

入队成功后只在群聊计算 `focusId`，优先取已确认的关联发言人，否则取入库消息作者。其配置概率须大于 0。私聊不聚焦。省略 `includeRecent` 时，首次唤醒包含近期历史，已完成首次唤醒的会话默认省略；冷场聚焦仍可按读取权限补入相关前情。投递确认且未被静默规则拦截时，根据唤醒原因更新聚焦、本人概率唤醒和关联发言人的时间及沉默退避。收尾仅在计数变化时更新 `st.wakeConfig.noActionCount`，配置重置由上层处理。

响应含 `stored`、`st`、`seenMessageIds`、`related`、`turn`。重复或无效输入返回 `stored=false`。暂停、群禁言或首次仅 @全体时仍可入队，`turn` 为 null。普通首次唤醒可返回 `bootstrap`。进入事件计算后，`turn` 为上述 `event` 响应，静默拦截看 `turn.result.blocked`。

后续离线回放可把 `st` 传给同一会话，把 `seenMessageIds` 按处理顺序传给下一条输入。每轮另传新事件、时间、随机值和确认结果。入队会应用 `context.unreadLimit` 和 `context.recentLimit`。确认直出后追加自己的近期记录并再次执行近期淘汰。可选的 `turn.sentMessageIds` 数组按下标逐一对应 `turn.sentMessages` 中的已确认文本。缺少回传 ID 时原位填 null，该条近期记录省略 `messageId`。`**[SILENT]**` 转纯文本后可按连续水位标读，工具已发会阻止重复直出。无状态入口不执行外部工具，也不补写外部状态变化。

这里仅回放内存中的普通分支。延迟和收尾建议不等于调度已执行。外部网关、模型调用、真实发送、持久化、求真、跟风复读与跑团等特殊流程均不在此入口内。

## 同源数据

[固定输入](../perf/2026-12-25-abc.jsonl) 首行只有 `base`，后续各行是 `id` 和 `patch`。每例均在原始 base 的独立副本上按 RFC 7396 合并 patch，对象按字段递归，null 删除键，数组整体替换。只将合并后的完整请求发给进程，不传 id、base 或 patch 包装。JS 对照需将 `st.modelSeenSeqs` 和 `st.shownContextSeqs` 转回 Set，并固定 `TZ=Asia/Shanghai` 与输入时钟。

基线 `b0063e7` 的原 JS 纯函数与 C 比较了 12 个快照和 16 个消息请求，解析 JSON 后一致。基础状态有 12 条未读、36 条历史，含重叠记录；预算 3800 个 UTF-16 码元，显示上限为 12 条未读和 4 条近期消息。低预算预览水位 32、断点水位 28，对应标读 8 条与 4 条。发送成功及静默标记各确认 12 条，失败、拦截和工具已发各确认 0 条。

## 行为验收范围

本次原 JS（A）、Node + N-API（B）和独立 Rust（C）共对照 249 组合成请求，离线纯函数结果及约定的 JSON 状态均一致。57 组固定输入含 12 组快照、16 组消息、12 组事件和 17 组入站请求。另 192 组一次性变化输入覆盖 UTF-16 边界、预算裁剪、重放、角色称呼、本人及关联发言人、展示与已读回执等，未另存为固定数据。

另测 `delivered=false`，新消息仍入队，保留 5 条未读，已读水位保持 24，未产生新回执或发送记录。本轮未与实际网关、模型、数据库或定时器联调，不据此推断线上行为或性能。

## 输入边界

无法解析的行仅返回 `{"error":"invalid_json"}`。捕获的处理异常仅返回 `{"error":"processing_failed"}`。同进程交替输入坏 JSON、正常快照、空行、无效 UTF-8 和正常消息，逐行收到响应，错误未泄漏原文。此入口假设字段符合约定，不做完整结构校验。

输入要求合法 Unicode，JSON 内直接携带孤立代理码元不受支持。原 JS 预览截断可能仅保留高代理码元。此时 C 为本行选择未在解码后输入中出现的 BMP 私用字符，按一个码元计预算，序列化时恢复为 JSON 高代理转义。两条连续截断样例含原文 U+FFFD 及 U+E000–U+E002，随后普通请求，均与 JS 一致。若截断时 U+E000–U+F8FF 已无可用字符，该行返回 processing_failed。

## 可选离线唤醒上下文

只有显式提供对象 `contextRequest` 才启用。结果分别位于 `message` 的 `context`、`event` 的 `result.context`、`incoming` 的 `turn.result.context`。未触发或被拦截时不生成。输入只能是调用方已授权的合成数据。输出是离线片段，不包含凭据头，也不连接模型、工具或持久化系统。

- 首轮由 `rotatedReason`、bootstrap、尚未首次唤醒或 `first=true` 触发；`first=false` 不会把真实首轮降为续聊。首轮生成本会话的话题、未过期想法和成员印象。续聊按 `st.injectedMemoryLines` 对授权的 `sqliteMemory` 正文去重。内部检索查询不回显。
- `rotatedReason` 非空时忽略旧轮展示记录；具有读取近期历史权限且有快照时才补前情，`carryoverMaxMessages` 默认 14 条，最多 40 条。只读近期历史时按序号和消息 ID 排除重叠未读。补入序号记录在 `packet.carryoverSeqs`，只更新展示历史，不授权已读。
- `delivered=false` 可预览，但不写入新增记忆行和展示记录。实际回放中，轮转补入序号 24、23，关闭未读权限后水位仍为 24。与原函数比对了话题、想法过期、成员排序、轮转摘要与续聊去重。未提供 `contextRequest` 的 28 个快照和消息输入仍与原 JS 一致。

### 无状态入口的权限与分段

- `contextRequest.sharedEntries` 是调用方提供的已规范化合成账本，配置在 `sharedConfig`。群会话只选公开条目，只有 `private:<ownerQQ>` 才允许主人条目。`isOwner` 不能提升会话权限。只要提供了 `sharedEntries`，即使数组为空、配置关闭或没有可见条目，也不会回退到预格式化的 `sharedMemory`。未提供数组时，调用方须已对预格式化文本完成授权过滤。
- `groupEntries` 仅在首轮私聊按 `allowedGroupIds` 白名单选取。主人身份由会话键和根部 `ownerQQ` 判断。普通好友须有本人发言，仅引入本人消息与紧接的助手回复等原规则允许内容。关闭 `context.privateReadGroupMemory` 或不提供白名单时不加入跨群摘要。
- 根部 `sessionRole` 与 `contextRequest.rolePick.full/text` 决定角色段。首轮可附 `initialPrompt`、`initialPromptMaxChars`、`companion` 与群聊的 `groupStyle`。另可显式传入已筛选的 `stickerLine`。首轮 `directReplyEnabled` 默认 true。参与度与主动提示沿用会话及全局配置，`participationHintEnabled` 和 `proactiveHintEnabled` 可逐次指定。媒体、等待提示分别需要根部 `canReadImages` 和 `canWaitMessages` 授权。提示中出现的工具名只作离线文案。
- `context.text` 按原顺序拼接可用片段，`context.auditSections.snapshot` 在快照正文非空时为单个换行加正文，否则为空串。未生成令牌头，不访问角色文件、真实数据库或任何外部工具。这是上下文片段，不能当作完整生产提示词。

原共享账本与跨群函数的 10 组合成对照覆盖群聊、主人与普通好友、授权缺失、空账本、关闭、续聊和读取权限差异。共享与跨群文本及快照换行均一致。

## 显式排队与到期选择

`enqueue` 只入队、判断唤醒与静默、计算调度。返回 `stored`、`st`、`seenMessageIds`、`related` 和 `dispatch`。关闭或无授权时拒绝入队，暂停或群禁言时只记录。传入 `busy` 的 pendingWake、promptRunning、promptQueued、turnStartedAt 描述繁忙状态。排队后由调用方传回同一会话状态和当前毫秒时间，`resume` 重放仍相关的候选，`fire` 仅处理到期计划，两者返回 `st` 与 `dispatch`。

`dispatch` 含 action、reason、seq 和 dueAt。无动作 idle、拒绝 ignored 和静默拦截 blocked 的后三项为 null。忙时 queued，首次安排 armed，合并已有计划 merged，到期选中 ready。进程不自行启动定时器。17 组入站数据改用 enqueue 后都未提前标读。忙队列回放在到期前 1 毫秒保持 idle，暂停、群禁言、关闭和权限不足时不消费计划，到期选中时 5 条未读和水位 24 保持不变。

## 可选离线 L0 历史库

本机使用系统 SQLite 和 FTS5。直接运行 JSONL 时提供 `--history-db 文件名` 才开启，托管入口自动选用当前配置的库。文件名解析到数据根目录的 `history/` 下，也可直接指定该目录下的绝对路径。首次创建空库并写入本程序的 application_id 和 schema 版本；重开检查这两个标记，拒绝链接、其他目录和未标记的库。请求行不能改库路径。标记用于识别隔离测试库，不是授权凭据。

`incoming`、`enqueue` 成功入队才写入正文，暂停或群禁言仍记入，关闭、拒绝和重复不写。调用方确认的直出文本作为自发事件记入。每行输入及发送记录共用事务，响应编码成功才提交。三个只读请求为 `searchHistory`、`getHistoryContext`、`listHistoryPage`。同一行的 `key` 限定会话，冲突的 `scope` 被拒绝。无启动参数时返回 history_disabled。

用 Node 22 原 SQLite 引擎和隔离新库比对两组各 13 条搜索、上下文、分页和范围检查，包含中文、跨群、私聊及第 280 个 UTF-16 码元截断。查询在截断前预留所有结果行中已有的私用区字符，避免后续行的正文或昵称被当作截断占位。

## 显式会话与投递

启动时加 `--sessions`，进程按规范化的 `group:数字` 或 `private:数字` 分别维护状态。每次传同一 key、毫秒 now 和授权条件。仅首次可传合成 st，不接收外部 seenMessageIds、readyWake 种子或跨群账本。输入和回执只在本次成功处理、编码及可选历史事务提交后更新。普通无状态入口仍须由调用方保存最新 st，不能抵御旧状态重放。

`fire` 选中后写入同会话 readyWake。`deliver` 按该原因和序号复核相关性、消费一次并返回 st 和 turn，调用方提供快照权限、上下文及合成回合结果。暂停或群禁言保留待投递项，投递失败须显式传 delivered=false，此时消费选择但不标读。进程内已有定时、就绪或排队项时，直接 incoming 返回 session_busy，请用 enqueue。交错两群验证了后续同群排队、另一群可独立就绪、重复 fire 与 deliver、权限拒绝、忙租约 15 分钟边界和直接点名合并优先级。

`contextRequest.roleCard` 优先于 rolePick，接收合成 text、revision、sessionTag、rotationCount、conversationId、injectEveryNWakes 和 maxChars，仅确认投递后更新角色注入计数。显式 `contextRequest.audit=true` 时在 context.audit 返回分段用量，`turn.usage` 为对象时返回归一化 usage。二者不写正文日志。

## 精简响应与跨进程恢复

在 `--sessions` 下，逐行指定 `replyMode="compact"` 可只取决策、正文和 receipt。完整会话状态仍用于后续处理，readThroughSeq 是展示候选，lastReadThroughSeq 才是已确认水位。会话按当前建议初始化，确认投递后的无行动次数达到上限时恢复默认唤醒配置。无状态入口仍只返回该重置信号。

同时指定 `--sessions --persist-sessions --history-db 文件名` 才将状态和历史写到同一隔离库。持久化实例在整个生命周期持有本机独占文件锁，第二个同库持久化实例拒绝启动。每次响应编码和数据库事务提交成功后才更新内存。首次访问已有会话时拒绝外部 st 覆盖。冷启动承接筛选后的消息、已读水位与普通配置，按当前建议刷新默认触发条件，清除待投递项、定时器和临时阅读授权。重投去重依赖仍保留的近期消息 ID，未提供永久去重保证。

两群实测重启后已读水位分别为 29 和 24，第二群保留 5 条未读，重复消息未写入历史。同库第二个持久化实例启动失败，首个退出后可重开。自发消息在第 200 个 UTF-16 单元截断表情时，库内仅为该条消息保留高代理数值，重启重新选取无冲突占位，未向请求响应暴露内部字段。

## 会话限频与续接

仅 `--sessions` 的 enqueue、fire、deliver 链启用限频。fire 按 wake.maxWakePerMinute 与每会话优先的 maxWakePerHour 检查，私聊和直接唤醒放宽。普通超限返回 retry 和 dueAt，届时再传 now 调 fire。概率发言人候选超限放弃。待重试期间 incoming 返回 session_busy。实际 deliver 才记入 wakeTimes 和 wakeCount，投递失败撤销本次频率记录，保留累计唤醒次数与原未读。

本地验证覆盖分钟和小时窗口、关键词放宽、到期前 1 毫秒与到期时刻，以及失败后再次入队。原 28 组无状态快照和消息逐项与 JS 一致。已有 deliver 仍接受调用方提供的离线回合结果。分阶段入口见下文。

## 分阶段回合

仅 `--sessions`。同一会话 enqueue、fire 选中 ready 后，可用下列协议替代 deliver。每行携带 key 和当前毫秒 now，仍不连接模型或收发服务。

- prepare 传本轮快照权限和可选 contextRequest。结果为 prepared，含 turnId、expiresAt 与 turn.result 的 snapshot、context。程序只组装一次，私下保存展示序号和可连续确认的上限，准备时不标读。根部或 contextRequest 的 directReplyEnabled 显式 false 会禁用本轮直出和静默标读。
- complete 带 turnId 和 turn.events 或 turn.completed、turn.finalText。返回的 turn.result.direct 是候选。普通回复等待确认时状态为 awaiting_confirmation，已明确给出发送结果、静默或无候选时直接 finished。
- confirm 传相同 turnId 及 turn.sent，或 turn.sentMessages 表示实际成功的有序子序列。可选 turn.sentMessageIds 须与成功条数相同。错误的顺序、次数、正文和 ID 数量不会消耗候选。发送失败用 false 或空数组。
- cancel 或 delivered=false 放弃本轮，15 分钟后按传入时钟过期。turnId 仅作进程内关联，重启不恢复。确认前可继续 enqueue，新消息排队，不进入本次准备时冻结的回执。

两气泡仅第二条成功时实测读至 29，期间新入站的 30 仍未读。跨群、重复确认、取消、过期及关闭直出均未误标读。完整响应的 st 用于获授权的离线调用方，不能直接转交模型。精简模式保留 turnId 与状态。

## 入站片段和会话策略

`--sessions` 的 incoming 或 enqueue 可显式传 normalizeEvent=true，从合成 event.message 归一化文字、提及、卡片、转发 ID 与媒体摘要。引用内容仍须由调用方核实，引用 ID 不匹配时丢弃提供的引用信息。无可处理正文和有效引用时返回 ignored。程序不解析真实媒体文件或访问外部地址。

上层可按 key 提供可信 policy 对象，指定 allow、deny、ownerQQ、selfUserId、tools 及 botPermissions 等。显式配置后本进程内沿用最后一次策略，拒绝也保留策略更新，重启须由上层重新提供。合成验证中 @本人、文本和图片组合触发 atMention，发送禁用时完成回合无候选，更新为关闭后下一次省略策略仍拒绝。确认已发送的结果只作记账。

## 回合内授权操作

prepare 和 complete 之间可凭同 key 和 turnId 调用 getUnread、getRecent、markRead、setWakeConfig、appendMemory。相应的 canReadUnread、canReadRecent、canMarkRead、canSetWakeConfig、canAppendMemory 须在 prepare 和调用时均为 true。工具只返回操作结果，不返回内部 st。markRead 省略 throughSeq 时最多确认已展示的连续水位，仅双方明确开启 allowLegacyMarkAll 才使用旧的全部标读。定制版 preSleepWaitEnabled 默认关闭。

实测准备后新增 30，直接标读 30 被拒，按 afterSeq=29 补拉后可确认 30。完成回合保留工具更新。未授权发送的一次性回合不能用自报的 sentMessages 标读。已发候选在撤权后追认只返回关联标识、状态和回执。

## 可选的分条和发送限额

prepare 时显式传 send 对象，可指定 burstEnabled、burstMaxMessages、maxMessageChars、maxSendPerMinute、maxSendPerHour 和间隔范围。complete 的 turn.result.sendPlan 给出本次候选和相邻间隔。它只预占限额，不执行发送。可信上层可通过 send.auditAllowed=false 或 complete 的 auditAllowed=false 拒绝。确认须按实际规划后的候选校验。已验证两条间隔 420 毫秒时只确认第二条，sendTimes 从两项回退到一项。未确认即退出时，重新打开同一隔离库不承接该次预占。

## 显式隔离事实库

仅 `--sessions --history-db 文件名` 下按 key 隔离读写。addFact、archiveFact、restoreFact 需 canAppendMemory=true，recallFacts 需 canRecallFacts=true。若当前有活动回合，操作还要带相同 turnId，并与 prepare 权限求交。appendMemory 显式传 persistFact=true 可在成功时联动写库。prepare 的 contextRequest.recallFacts=true 仅在根部具备 canRecallFacts 时注入，权限不足不会回退至外部 sqliteMemory。可显式启用 localVector 本地向量通道，不调用模型服务。

临时库验证同内容合并、异群无结果、归档后不返回、恢复后可注入，且无权限时伪造的预拼接文本未出现在结果。该隔离表不导入既有生产库，也未覆盖原引擎的全部维护操作。

## 合成会话通知

`--sessions` 的 notice 读取经过授权且匹配 key 的 event。禁言会清理唤醒队列、取消尚无候选的回合，禁言中普通消息仍记录。解禁保留等待显式点名。撤回在 unread 和 recentMessages 中原位替换为占位，保留序号，不改写独立 L0 历史。拍一拍与新人入群按当前策略和忙碌状态排队，欢迎模板仅返回候选。已实测回合期间拍一拍 queued、撤回替换、禁言后旧回合拒绝及解禁后等待点名。

## 显式上下文轮转

prepare 的 contextGuard 对象开启轮转判断，可设 maxContextTokens、maxTurnsPerConv、idleResetMinutes、idleMinTokens 和 carryoverMessages。需要轮转时返回 rotationReason，已有 contextRequest 走首轮前情逻辑。计数提案只在回合结束时提交，不写模型正文、真实会话标识或令牌日志。实测 70500 超过 65000 后，确认前保留旧计数，确认后新会话计 1 轮、18000 输入用量，结束时间取 complete 的时钟。

## 合成流式事件

准备后可逐批传 cliStream 和 turn.cliEvents，最后用 complete 提交尾批或结束已有流。每批需要同 key、turnId 和 now。中间只回 streaming 与关联标识。错误批次丢弃流缓存，完整处理沿用直出、确认及可选轮转计数。实测两批正文拼为一个候选，最后用量进入本轮统计。仅解析调用方提供的合成事件，不启动 CLI 或外部进程。

## 工具发送、等待与读取

- sendMessage 在 prepare 和本次均需 canSendMessage=true，本次另需 auditAllowed=true。只生成带 sendId 的候选计划。confirmSend 提供同 turnId、sendId 和 sent 或 sentMessages，按成功子序列记账。部分成功不标读，完整成功后才按授权的 throughSeq 尝试标读。只要有实际成功的气泡，complete 就不会再次直出。撤权追认只返回最小回执。
- waitForMessages 以 phase 为 begin、poll、cancel，用 now 推进。需 canWaitMessages 及至少一种读取权限。私有等待记录只随当前回合存在。getMyRecent、getMessageDetail 分别需 canReadMyRecent、canReadMessageDetail。仅允许近期读取时，按序号、消息 ID 和引用排除未读内容，不能因此提升标读上限。
- 合成验证中，新增 30 后两条工具消息仅后条成功，水位仍 24；全部成功并标至 29 时仍留 30。只有近期权限时，轮询未出现新增未读正文，标读 30 返回 invalid_through_seq。

## 授权共享账本

在同一隔离库中，querySharedMemory 需要 canReadSharedMemory，upsertSharedMemory、pinSharedMemory 和 removeSharedMemory 需要 canWriteSharedMemory。回合内调用还要匹配 turnId 及准备时权限。prepare 若显式授权读取共享记忆，则从库中筛选并注入已请求的上下文。会话入口拒绝外部提供的账本、共享预拼接文本或共享配置，配置与主人身份来自已绑定 policy。公开写入还要求可信调用方明确传 sharedPublicApproved=true，程序本身不代做外部审核。合成库检查未审核公开写入被拒，主人私聊看到两项，群提示只有公开的一项。

## 手动时钟

tick 由调用方传当前毫秒 now，处理同会话到期、重试和待重放项，返回 dispatch 和 nextDueAt。显式 proactive 配置可启用主动检查，私聊限主人。直接回复不挂回复检查，工具成功且未自动标读时才按预睡设置安排。prepare 或 deliver 消费定时选择时仍须满足相同配置。实测固定间隔 60000 毫秒，到期前 1 毫秒 idle，到期时选中 proactiveCheck 并可 prepare。程序不使用后台计时器。

## 会话内记忆维护

getMemory、updateMemory、removeMemory 分别要求 canReadMemory、canUpdateMemory、canRemoveMemory 在准备和本次调用都为 true。处理本会话话题、待办想法或成员印象。实测追加话题、改名、读取、删除、再次读取按序生效，各步工具响应都不含 st。该路径不联动删除长期事实或共享条目。

## 隔离用量记录

启用历史库后，prepare 可选择 recordUsage=true，用 turnId 在 complete 记录一次，confirm 不重复计算。incoming 和 deliver 的单次调用需另给正整数 usageTurn 去重。usageSummary、usageSeries、usageRecent、usageTurns 查询仅限当前 key，需 canReadUsage=true，回合内另需同 turnId 与准备时授权。仅保留规范化计数、已知模型名和可选审计数字。汇总使用随包的本地价格表，分币种估算，未知价格单列。估值未经供应商账单验证。合成 12 未缓存、3 缓存命中、2 缓存写入和 5 输出合计 22，推理用量不重复累加；追认后仍为 1 轮，异群为 0。


## 原工具名映射

`--sessions` 下使用 `op="toolCall"`。可信上层提供 key、turnId、now、对应 can* 权限及需要的审核结果。工具只能提供 `tool.name` 和 `tool.arguments`。等待工具映射到 begin，后续由宿主用 waitForMessages 的 poll 或 cancel 推进。确认发送必须使用宿主的 confirmSend。

| 工具名 | 会话操作 |
| --- | --- |
| qq_get_unread_messages | getUnread |
| qq_get_recent_messages | getRecent |
| qq_mark_read | markRead |
| qq_set_wake_config | setWakeConfig |
| qq_send_message | sendMessage，可选随成功回执调整好感度 |
| qq_send_burst | sendMessage，校验当前群和分条权限 |
| qq_adjust_affection | adjustAffection，仅作用于当前会话可见成员 |
| qq_wait_for_messages | waitForMessages |
| qq_get_my_recent_messages | getMyRecent |
| qq_get_message_detail | getMessageDetail |
| qq_memory_append | appendMemory |
| qq_memory_query | getMemory |
| qq_memory_remove | removeMemory |
| qq_memory_clear | clearMemory，仅清理指定类别或本会话的三类轻量记忆 |
| qq_get_active_members | getActiveMembers |
| qq_get_prompt | getPrompt |
| qq_get_message_images | getImages |
| qq_get_forward_msg | getForwardMsg |
| qq_list_stickers | listStickers |
| qq_search_history | searchHistory |
| qq_get_history_context | getHistoryContext |
| qq_social_state | socialState |

还支持下表中的扩展。反馈和提醒需经宿主授权，管理套接字有独立工具集。

| 工具名 | 用途 |
| --- | --- |
| qq_get_sticker_image、qq_send_sticker | 查看和发送已授权的内置表情 |
| qq_send_group_message、qq_send_private_message、qq_reply | 兼容文本入口，目标必须与绑定键一致 |
| qq_send_poke、qq_react_emoji、qq_recall_message | 拍一拍、表态、撤回本会话已确认的自发消息 |
| qq_shared_memory_list、qq_shared_memory_add | 授权范围内查写共享账本 |
| qq_report_feedback | 仅向本地控制台报告 |
| qq_reminder_list、qq_reminder_add、qq_reminder_remove | 查询、增加与删除本会话提醒 |

首批 11 项用合成事件通过同一 JSONL 入口验证，响应均不带内部 st。跨会话 key、工具参数内篡改权限及未知工具名均被拒绝。未映射的操作不会回退为任意会话命令。

## 宿主的会话边界

- `config.context.privateReadGroupMemory=true` 才会在 reserved2 私聊首轮或上下文轮换时从本机授权群读取近期摘要。需已授予读取记忆、近期和未读权限。主人可以查看明确允许的群。普通好友必须在私聊白名单内，只展示带消息 ID 的本人发言，相同昵称、相邻机器人回复或其他人的发言均不作为身份依据。会话层仍拒绝外部传入群语料。撤销权限后会更新后续上下文，不能撤回已交给模型的文字。
- `/silent` 或 `/quiet` 不因上一条管理命令待确认而失效，忙时命令本身的提示可能不发送。静默阻止普通 AI 尚未交付的后续分段，已提交到传输层的请求仍可回收回执。恢复发言不会重启已拦截的旧批次。主人私聊与管理端操作沿用原授权。管理命令的 `message_id` 缺失或为 null 时回退到 `msg_id`。
- 如需限制原始历史，可信启动配置 `config.maxRawEvents` 可设为正整数。手动整理或刷新记忆时，每个授权会话分别保留最近相应条数。**该设置也会裁剪已导入的历史。** 默认不设置或设为 0 都保留原记录，控制台请求体不能指定删除预算。

## 由 Rust 管理回合的离线宿主

`--host` 与 `--sessions` 二选一，可搭配上述隔离库和持久化参数。普通模式每行输入的 now 由可信上层传入，必须单调不减；实时模式由宿主自行计时。可信 init 和 configure 提供完整配置，普通消息与模型只交事件或结果。不得提供真实数据和凭据。输入只应来自能区分控制命令、业务消息与模型回传的可信调用方，标准输入没有身份认证。

```jsonl
{"op":"init","now":1000,"config":{"maxConcurrentTurns":2,"policy":{"selfUserId":"900","allow":{"group":["1001"]}},"permissions":{"canReadUnread":true,"canSendMessage":true},"send":{"auditAllowed":true}}}
{"op":"message","now":1100,"event":{"group_id":1001,"user_id":103,"message_id":77,"message":"周末路线"}}
{"op":"tick","now":20100}
```

收到 effects 中的 model 后，用其 turnId 替换下列示意值。也可通过 cliStream 分批提交合成事件，或通过 toolCall 提交受限的工具调用。

```jsonl
{"op":"complete","now":20200,"turnId":"本轮ID","turn":{"completed":true,"finalText":"建议走河岸"}}
{"op":"confirm","now":20300,"turnId":"本轮ID","sent":true}
```

只有可信上层确认实际成功后才能传 sent=true。发送需要配置授权与可信 send.auditAllowed=true，示例仅表示合成内容已获批。程序不替代内容审核。send 计划用 confirm 追认，toolSend 计划用 confirmSend 和 sendId 追认。等待由后续事件或 tick 推进，结束返回 toolResult。中断可返回 cancelled。fail 只接受分类 rateLimited、upstream、failed，不接收原始错误文本。默认两槽，0 不限，正数上限 16；相同 key 串行，已派发会话移至队尾。nextDueAt 是外部下次推进时刻，进程不自行唤醒。未启用历史库时共享读取许可不会单独触发开库，显式用量记录或库召回会在应用配置前拒绝。


### 无网络启动示例

在副本根目录按上文完成构建后，可运行以下命令。示例只使用合成群，手动唤醒后中止，不启动模型、平台或 HTTP 监听。

```sh
(
  export HOME="$PWD/.local-rust" TMPDIR="$PWD/.local-rust/tmp" TZ=Asia/Shanghai
  "$HOME/continuous-target/release/hakimi-continuous" --host <<'JSONL'
{"op":"init","now":1000,"config":{"model":"local-a","allowedModels":["local-a","local-b"],"policy":{"selfUserId":"900","allow":{"group":["1001"]}},"permissions":{"canUseConsole":true,"canReadStatus":true,"canManageModels":true,"canWake":true,"canAbortTurn":true}}}
{"op":"console","now":1001,"request":{"method":"POST","path":"/api/session/model","body":{"key":"group:1001","model":"local-b"}}}
{"op":"console","now":1002,"request":{"method":"POST","path":"/api/socialV2/wake","body":{"key":"group:1001","reason":"admin"}}}
{"op":"console","now":1003,"request":{"method":"POST","path":"/api/live/abort","body":{"key":"group:1001"}}}
JSONL
)
```

模型效果中应有 `model=local-b`，最后一行应有 `stopped=true` 和同轮 `cancelled`。

### 宿主控制台和数据范围

`--console` 输出的地址含访问令牌，默认只在当前标签页保存授权。若希望个人浏览器跨标签页记住授权，首次打开时在这个地址末尾加 `&remember=1`。页面加载后可收藏去掉令牌的地址。令牌会保存在当前浏览器用户资料中该站点的本地存储里，能使用这份用户资料的人也能进入控制台。清除该站点数据并关闭所有控制台标签页即可取消记住授权。

可信控制请求使用 `{"op":"console","now":21000,"request":{"method":"GET","path":"/api/sessions"}}`。配置需授予 canUseConsole 与该操作的具体权限，例如 canReadStatus。单会话可在顶层指定 key，或在 request.query、request.body 中指定 key、scope 或 groupId。冲突或未获授权的范围会被拒绝。角色卡、初始提示词与会话提示覆盖默认只保留在进程内。configure 用完整可信配置替换旧配置，已开始的回合不会因此获得更大的工具权限。

- 已接入的控制操作涵盖状态、会话列表、角色与提示词、用量、部分实时统计、唤醒配置、上下文轮转和单会话重置。compact 只重置上下文统计，保留短期消息。reset 删除指定键的短期会话、回执、去重与排队状态，终止旧回合，独立历史、事实和共享记忆继续保留。在线更新请求始终拒绝。
- 画像和好感度使用隔离历史库，支持按会话查询维护、阻尼、锁定和日志。无范围的记忆概览只汇总当前授权的群，排除私聊。历史工具同时检查当前和准备时的 canReadHistory、canReadRecent。独立宿主对可读媒体返回元数据和读取计划。绑定本机平台后，读取结果需通过当前权限和撤回状态复核。撤回会移除关联引用及媒体，冷加载也会清除旧引用。
- 单独使用 `--host` 时，调用方提供身份与审核、时间、模型结果及确认回执。console 的本地 JSONL 映射也由可选传输层复用。未覆盖原控制台全部路由、插件或外部协议。未知命令不转发。重启恢复不自动派发旧回合，用户界面和默认 Node 路径均未切换。

本轮合成实测包括两群单槽轮转、CLI 中途禁言取消、等待权限撤销后释放槽位、发送部分成功、会话重启与按权限聚合。已验证重置一群后另一群仍可恢复，历史计数未清零，收回授权后概览只统计剩余群。未进行线上联调。

### 控制台变更与回执

可信启动配置确定权限上限。管理请求只能调整已授权数据，不能传入命令、账号、网络地址或文件路径。控制台需要 `canUseConsole`，查询状态需要 `canReadStatus`。下面的变更还要分别授权。

| 范围 | 入口和生效条件 |
| --- | --- |
| 模型 | 静态配置下，`canManageModels` 允许在 `/api/engine/model` 选择启动型号或 `allowedModels` 中的标签，档位来自启动值与 `allowedEfforts`。`/api/session/model` 还要指定 key，可用 `inherit=true` 恢复继承。切换从下一轮生效。角色卡、初始提示或模型变化时为该键重新准备引导，重启也不会续用旧进程。 |
| 群和私聊 | `canManageWhitelist` 只允许在启动策略内停用和恢复。不能更换主人。`canManagePermissions` 调整群动作限制，不能越过可信授权。私聊仍校验私聊和对应工具授权。 |
| 静默与调度 | `canManageSilence` 控制 `/api/silence-judge` 的 off、shadow、active 与阈值。`canManageRoles` 管理角色和静默模式。`canSetWakeConfig` 管理授权唤醒配置和自定义预设。`canManageActivity` 控制暂停。`canWake`、`canAbortTurn`、`canResetSession` 分别控制唤醒、中止和重置。 |
| 插话 | `canInjectTurn` 允许 `POST /api/live/inject` 提交 key 和至多 4000 个 UTF-16 单元的 text。与同键任务串行，返回 queued 仅表示入队。指令不记成群友消息，不交付未读快照，不允许普通正文直出或自动标读。 |
| 控制消息 | 群友斜杠命令不交模型。已确认主人可按相应控制台权限使用 /status、/reset、/new、/role、/silent、/quiet、/active、/speak。命令回复、受限复读和入群模板均使用发送计划，只有成功确认后才记自发消息，不抬读水位。 |
| 反馈 | `canReportFeedback` 允许报告，`canReadFeedback` 允许查看，清空另需 `canClearFeedback`。每键每分钟 5 条、每小时 20 条，默认 500 个 UTF-16 单元，总共保留最近 500 条。敏感内容拒绝，不外发通知。持久会话可恢复正文，限频计数留在进程内。 |
| 提醒 | 需隔离库。控制台使用 `canManageReminders`，模型使用 `canUseReminders`。到期和手动测试复核该键的提醒、唤醒和已审核发送权限。启用 `speakVoice` 且运行时 TTS、有效语音权限和文本发送权限都允许时，提示模型可调用 `qq_speak` 追加一条短语音。是否调用由模型决定。到点只排入模型指令，经工具请求和回执完成发送。静默、暂停或撤权时不派发。 |
| 共享记忆 | 模型工具分别需要 `canReadSharedMemory`、`canWriteSharedMemory`。主人私聊可读私密层。群只读公开层，非主人写入另需 `policy.sharedMemory.allowCatWritePublic=true`，公开写入还要可信 `sharedPublicApproved=true`。管理 MCP 的 desktop_hakimi_memory_list、add、delete 与模型工具隔离。 |

兼容文本别名需 `canUseTextAliases`。互动另需 `canSendPoke`、`canReactEmoji` 或 `canRecallMessage`，同时校验准备时和当前的发送、读取、会话范围与审核。互动只派发固定动作，使用 toolSend 和 confirmSend 追认。撤回只接受本键近期可见、带成功消息 ID 的自发记录，重撤和外部消息被拒绝。

### 进程内实时推进

仅显式 `--host --realtime` 启用。沿用宿主 JSONL，去掉每行外层 now，传入时拒绝并返回 host_clock_owned。启动时取一次系统时间，以单调时钟经过的毫秒数推进，空闲时阻塞等待标准输入或下一个期限。输入采用一个读取线程和容量为 1 的同步通道，状态、SQLite 和标准输出仍由主线程串行处理。输出除逐条响应外，还可能有带 `"event":"timer"` 的到期事件，按 effects 处理并用原 turnId 确认。输入结束后进程退出，不等待未来的到期项。默认 `--host` 仍由外层显式传 now 和 tick。没有新增监听、服务或后台计划任务。


### 可选控制台设置持久化

使用 `--host --persist-sessions --history-db 文件名`，在可信 config 中设 persistConsoleSettings=true，并在 permissions 中同时授予 canUseConsole、canPersistConsoleSettings 与相应的角色、初始提示或唤醒管理权限。该模式还可保存模型覆盖、静默判官、受限的权限与白名单、上下文控制和暂停状态。授权变更按本次可信配置收窄。重启时按当前授权恢复，不从会话输入读取文件路径。未提供持锁库或权限不足会拒绝该配置。合成验证覆盖跨进程恢复、显式删除、撤权过滤和错误写入回滚。

### 本地内容审核

宿主默认开启 send.contentGuard，分阶段 `--sessions` 可在 prepare 的 send 中显式开启。离线规则识别常见本地路径、疑似凭据赋值、部分兼容字符和一层可解码文本。直出与工具发送检查整条、分气泡和合并内容，欢迎模板也在返回前筛查。推荐继续由可信上层执行独立审核。规则不会访问真实凭据，也不能保证识别所有敏感内容。设置、事实与公开账本写入同样进行本地筛查。公开写入仍需明确批准。

本地审核拦截已获发送许可的直出时，按本轮实际展示水位收尾，更新 lastActionAt 并重置无行动计数，不记为成功回复，不扣发送额度，不外发通知。工具失败、未授权和外层审核拒绝不会触发该标读。实测展示 1 后又收到 2，本地拦截只确认 1，外层审核拒绝则保留两条未读。正常讨论 Token 的提示词可以保存和恢复。


## 本机隔离传输

`--runtime` 与 `--host`、`--sessions` 互斥，自动使用进程内时钟。沿用可选隔离库参数。标准输入保持打开，每行一条 JSON，EOF 收束本次进程、监听和临时工作区。启动配置只允许首行 init 指定，后续 configure 只变更宿主业务配置。下面是只开本机临时控制台的合成输入。

```jsonl
{"op":"init","config":{"policy":{"selfUserId":"900","allow":{"group":["1001"]}},"permissions":{"canUseConsole":true,"canReadStatus":true,"canReadUnread":true}},"runtime":{"synthetic":true,"console":{}}}
```

成功启动返回 runtime_ready。未启用的组件为 null。控制台初始 URL 只给可信操作者，含一次运行的访问秘密，不应记录或转发。除非明确要求，程序不会启动模型或连接消息端。

### 模型与工具

- 兼容 CLI 必须由可信启动命令显式给出 `--model-bin 绝对路径`，并在 runtime.model 配置 mode、model 和可选 effort。只在授权的合成隔离环境使用。消息和控制台无法指定可执行文件。命令按参数数组直接执行，清空继承环境，不经过 shell，不自动跳过模型权限。
- AGY 模式 stream 使用逐行 stream-json，同键常驻，按 result 收束。模式 print 使用 `--print=`，并要求冷进程成功退出。每个键各有独立 HOME，空闲回收后可在本次运行内沿用底层会话。轮转使用新工作区。正文预算为 24,000 个 UTF-16 单元。普通会话在冻结回执前为唤醒引导和快照留出空间，辅助段放不下时整段省略。引导和快照自身仍超限时移除快照，不新增可标读水位，按权限提示补读。最终传输仍保留截断保护。模型步骤只保留必要字段和数字用量，不把思考、工具日志或 stderr 当作实际回执。单步思考默认上限 75 秒和 5500 个 UTF-16 单元，maxThinkingMs 和 maxThinkingChars 各自设为 0 可关闭对应限制。默认最多保留 4 个热进程，warmIdleTtlMs 默认 2 小时，turnTimeoutMs 默认 10 分钟无活动，另受宿主回合租期约束。
- 模型工具在每次子进程的独立工作目录内注册，`--mcp` 经私有 Unix 套接字转发。每次工具调用绑定当时的回合及权限。runtime.model.mcp=false 可以关闭。runtime.adminMcp=true 独立提供仅供操作员使用的 `--mcp-console` 套接字，管理路径不注入模型。控制台 App 使用随程序内嵌的 ext-apps 资源。

AGY 隔离工作区只生成本仓 `cat-workspace/AGENTS.md` 的会话约束、静态插件清单、当前 MCP 注册和 PreToolUse 配置。旧工具传令牌说明已移除。`--guard <私有模型套接字>` 从标准输入读一条工具请求，向当前绑定核对工具名与目标键。无绑定、管理工具、命令、文件操作、未知请求和异群均拒绝。`--guard -` 用于工具关闭的工作区。实际调用仍要再次检查权限。此钩子依赖兼容 CLI 执行，不能隔离任意不可信可执行文件。

### 消息与控制台

- runtime.onebot.mode 可选 ws、ws-reverse 或 hybrid，仅支持本机 IPv4 回环。正向指定 wsUrl，反向默认分配临时端口，混合模式另用 httpUrl。排除生产端口。合成认证仅由可信启动参数 `--onebot-auth-file` 指向本副本 .local-rust/tmp 下权限 0600 的临时文件，禁止 JSONL 传认证值。发送逐项等待回执，不明确的结果停止后续发送并阻止同回合重发。
- runtime.console={} 使用随机回环端口，复用已有前端、控制台权限、服务端事件流和同一业务状态。SSE 按授权键接收实际回合与工具转换，正文只显示字符数。重新配置会撤销旧订阅。诊断和安全概览只报告本机已知状态。模型已配置与子进程当前存活分别显示。任何更新请求仍拒绝。
- 已绑定模型时不接受标准输入伪造的模型结果、工具请求或失败，已绑定消息端时不接受标准输入冒充确认。未绑定时可用可信合成结果驱动。HTTP、MCP 和平台共享有界事件队列，等待和工具发送在实际完成或取消后回传。

### 验证边界

迁移时的子进程验证复用旧版冷启动及常驻离线 CLI 夹具，涵盖续聊、同键复用、跨键隔离、用量累计差分、超时和取消。回环验收覆盖三种消息模式、HTTP、模型及管理 MCP、SSE、权限变化和回执。没有启动真实 AGY、接入真实 QQ 或切换生产后端。本轮没有验证真实账号登录、外部站点扩展、语音或图像生成、任意插件及全站设置迁移。版本 `f5f1559` 的离线路径对照和合成回环结果见 [2026-12-26 实测报告](../perf/2026-12-26.md)，附 [A/B/C 数据](../perf/2026-12-26-abc.csv) 和 [运行时回环数据](../perf/2026-12-26-runtime.csv)。

日常功能版 `ac0aef4` 的四类负载和本机回环见 [同口径复测](../perf/2026-12-26-final.md)，附 [A/B/C 数据](../perf/2026-12-26-final-abc.csv) 和 [运行时回环数据](../perf/2026-12-26-final-runtime.csv)。两轮均使用合成消息和离线模型夹具。

## 自用网页、语音与图片服务

仅由 `--runtime` 的首行 `runtime.services` 启用。省略时不创建目录、不注册这些工具、不发起网络请求。仍使用合成环境，模型和消息端继续按前文显式配置。下例只允许本地语音库、试听和形象图管理，不配置模型和消息端。写入归属为本副本的 `.local-rust/services/demo/`。

```jsonl
{"op":"init","config":{"policy":{"selfUserId":"20001","allow":{"private":["40001"]}},"permissions":{"canUseConsole":true,"canManageVoice":true,"canManageImages":true}},"runtime":{"synthetic":true,"services":{"enabled":true,"profile":"demo","voice":{"tts":{"engine":"system"}}}}}
{"op":"console","request":{"method":"POST","path":"/api/voice/tts/preview","body":{"text":"这是本地试听。","config":{"engine":"system"}}}}
```

请求由后台工作线程执行。HTTP 和两类 MCP 会等待结果，直接走 JSONL 时读取 `service_result` 事件，按顺序逐条发送请求。试听返回 `audioBase64`，仅供操作者使用。系统语音通过独立的 eSpeak NG 子进程合成 WAV，不使用扬声器。采样、时长探测和转码使用系统 ffprobe、ffmpeg。

| 功能 | 模型工具 | config.permissions | 启动限制 |
|---|---|---|---|
| 查询机器人登录状态 | qq_status | canReadAccountStatus | 已绑定的本机平台端 |
| 查网页、搜图 | web_search、web_image_search | canSearchWeb | online |
| 取网页 | web_fetch | canFetchWeb | online |
| 发送公网图片 | qq_send_web_image | canSendWebImage | online |
| 朗读、查库、发库内语音 | qq_speak、qq_list_voices、qq_send_voice | canSendVoice | 朗读用 voice.tts.enabled，库工具用 voice.enabled |
| 读取可见短视频 | qq_get_message_video | canReadVideo | 只返回九宫格预览，远端下载另需授权 |
| 听可见消息 | qq_get_message_audio | canReadAudio | 可见的近期或未读消息，下载还需 online 和 voice.online |
| 读取、发送形象图 | qq_get_self_image、qq_send_self_image | canGetSelfImage、canSendSelfImage | 默认用副本内置图 |
| 发送已生成的图片 | qq_send_generated_image | canSendGeneratedImage | 仅当前模型会话的隔离工作区及其生成目录 |
| 生图和改图后发送 | qq_codex_generate_image | canGenerateImage | online、imagegen.enabled 和显式 imagegen.codexBin，引用图另需 canReadImages |

表中启动限制均相对 `runtime.services`。profile 只接受 1 到 64 位 ASCII 字母、数字、下划线和连字符。服务开关和路径只在启动时指定。模型权限还受当前会话、回合开始时的授权和工具开关共同限制。发消息还需 `canSendMessage`、`config.send.auditAllowed`、可用的隔离消息端和发送额度。消息端拒绝或回执不明都不能报成功。语音 `verified` 仅在回读到对应消息的 record 段时为真。收听返回 MCP 音频块和可取得的转写，未解码的 SILK 只能使用转写。文字兜底只用于允许降级的合成失败或平台明确拒绝，不会在投递状态未知时重发。

管理端使用相同的控制台鉴权。另授予 `canManageVoice` 可列出 profile 下的 audio/、试发或 dryRun、保存和试听 TTS。已有的 `/api/voice/list`、`/api/voice/send`、`/api/voice/tts/config`、`/api/voice/tts/preview` 和功能面板中的 TTS 开关共用同一份设置。语音配置落在权限 0600 的 tts.json，API 返回脱敏配置。另授予 `canManageImages` 可通过 GET/POST /api/self-image 获取或替换形象图，POST /api/self-image/delete 恢复内置图。模型拿不到管理接口。

`online` 缺省关闭。网页工具只取公网 IPv4 的 80、443、8080、8443 端口，每次跳转重新解析检查。搜索支持 Bing 和配置的 DeepSeek，`web.provider` 可选 bing、deepseek 或 auto，不从环境或用户目录找密钥。MCP 将站外文本标为不可信并限长。在线语音另需 `voice.online`，回环合成地址要与可信启动值一致，Edge 需要单独可用的 edge-tts 程序。生图以只读参数启动受信任的命令行程序，使用 profile 内独立的 imagegen-codex 目录，校验会话来源、文件稳定性、尺寸和 PNG 结构再发送。该目录不继承真实登录。不要在合成环境填入真实凭据。

本次自用范围排除 B 站、抖音、跑团、求真和通用插件加载。保留既有内置表情的查询、读取和发送。旧版对照代码与共享前端资源仍保留在仓库中。

自用网页、语音及生图服务的同机复测见 [隔离服务复测](../perf/2026-12-26-services.md)。
