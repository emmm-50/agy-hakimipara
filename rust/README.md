# 记忆检索与本地向量的 Rust 迁移

基线 `8caba65`。此文介绍旧版 JS 对照路径。当前主程序见 [Rust 独立版](continuous/README.md)。标准库核心和 Node 22 扩展可独立构建。以下为副本根目录中的显式构造示例，`filePath` 和 `stateDir` 由调用方提供，分别指向隔离账本和 SQLite 目录。仅需评分与融合时，只导入 `rust/node/index.mjs` 即可。

```js
import {
  createSharedMemoryStore, createSqliteMemoryEngine, createSemanticAuxClient,
  buildPrivateCrossGroupMemory,
} from './rust/node/memory.mjs';

const store = createSharedMemoryStore({ filePath });
const engine = createSqliteMemoryEngine({ stateDir });
const client = createSemanticAuxClient({
  getConfig: () => ({ enabled: true, embeddingEnabled: true, embeddingBackend: 'local-hash' }),
});
```

`memory.mjs` 自动传入各计算函数，`buildPrivateCrossGroupMemory(options)` 也沿用原参数。显式传入的 `ranker`、`fuse`、`localVector` 和 `memoryOps` 中的同名函数可覆盖对应默认值。原始 `src/` 模块仍可独立使用 JS。仅导入入口不会启动服务。

将 `client.embedText` 作为 `embedFn` 传给 `syncMissingEmbeddings`、`runSleepConsolidationAsync` 或 `recallAsync`。前两者分别用 `modelName` 和 `embedModel` 记录模型名 `local-hash-256d`。使用结束调用 `engine.close()`。生产入口、外部嵌入和服务未切换。

## 副本内构建

本机 Linux x86_64，Rust 1.100.1，Node 22.23.5。两个包各有锁文件，工具链与依赖已缓存在副本内。构建产物不入库。

```sh
(
  set -e
  export HOME="$PWD/.local-rust" TMPDIR="$PWD/.local-rust/tmp"
  export PATH="$HOME/bin:$PATH" CARGO_HOME="$HOME/cargo" RUSTUP_HOME="$HOME/rustup"
  cargo build --manifest-path rust/Cargo.toml --locked --offline --release
  cargo build --manifest-path rust/node/Cargo.toml --locked --offline --release
  cp rust/node/target/release/libhakimi_bm25_node.so rust/node/target/release/hakimi_bm25.node
)
```

## 本地链路实测

默认 JS 与显式 Rust 使用相同输入的两份临时库。每批限 2 条，连续补向量各写入 2、2、1、0 条，无失败。新增事实后，夜间整理仅传本地向量函数，不传 LLM 回调，各补 1 条，再次同步均为 0。两库 5 条活跃事实均有向量。补向量前归档的事实未写入，之后归档的事实保留已有向量，两条均未参与召回。直接读库核对归档标志、模型、维度、向量 JSON 均一致，两群和一私聊的异步召回结果也一致。

已复核两个包的离线 release 构建及格式检查。临时移开扩展后，`test-bm25-and-cards.mjs` 和 `test-shared-memory.mjs` 均通过，恢复扩展后完成上述组合调用。`test-second-batch.mjs` 定向运行 L0 历史、Issue #8、semantic-backend、向量第三通道、分层存储与夜间整理、高级记忆六项，均通过。原测试中的模型模拟只覆盖接口行为，本地链路实际使用 local-hash。

## 分项证据与边界

### BM25 与共享记忆

Node 负责提取文本及还原对象。为跳过空查询与纯停词的文本提取，先调用 `hasTokens`，有效查询会分词两次。Rust 仅处理 UTF-8，BM25 的孤立代理码元过边界时会被替换。Unicode 大小写版本与对数末位差异可能影响边界输入。火锅样例 17 个词元同序。

Node 22.23.5 直接对照原函数，布偶猫样例仍为下标 1、得分 1.0302。按共享记忆的 content、category、source 拼接、阈值 0.12，含混合文字、非 BMP、NUL 与孤立代理码元的样例返回下标 0、1、2，分数依次为 0.7004、0.7004、0.206，均保留原对象。空查询及纯停词均为空，查询“猫”后接 x0 到 x64 时，对候选“猫”、x63、x64 仅命中 x63，得分 0.1226。字符串参数和 null 转数字的样例也一致。

不传 `memoryOps` 和 `ranker` 时沿用 JS。评分函数由构造器接收，查询与提示词复用，桥接和生产入口未改。查询仍先过滤权限和类别，再排除精确命中。精确匹配拼接 content、source、category，评分拼接 content、category、source。

隔离 Node 22 下，现有 `scripts/test-shared-memory.mjs` 和 `scripts/test-bm25-and-cards.mjs` 通过。同一临时账本对照默认 JS 与显式 Rust，四组查询及四份提示词完全一致。公开和主人分别命中 3 和 4 条，精确优先、模糊补齐，note 限 1 条时总数仍为 2。提示词限 3 条时依次保留置顶、相关旧记忆、最新记忆，限 12 条时仅主人可见私密项。通过 Node 的 `performance.timerify` 观察到扩展入口分别收到 0.12、0.08、0.05 三种阈值。

### SQLite 与融合

同一临时 SQLite 库的 6 组历史搜索、8 组召回及对应提示词在两端一致，含分页、跨群和私聊隔离。原用例仅更换编号的夜宵记录会合并，另用不同城市与餐点确认写入 65 个不同的新 ID。原键盘事实仍排第一，观察到扩展接收 61 个候选，阈值 0.05。

JS 保留原始对象与字符串 ID，按首次出现顺序汇集各路原始名次和权重，仅对首个对象读取衰减，跳过过期项的文本提取。Rust 计算加权倒数排名融合、衰减与归一化，复用分词计算 Jaccard 相似度及 MMR，返回下标。

核心和扩展均通过离线 release 构建。原 `scripts/test-group-style-and-rrf.mjs` 的 BM25 子项通过。Node 22 直接对照两端，咖啡样例均返回原对象 1、3。另含重复 ID、排名空洞、同分、空输入、衰减、孤立代理码元 ID、缺省 ID 等共八组，返回对象与顺序一致。前七组同时核对了回调顺序。

Node 22 通过 `computeLocalSemanticVector` 与 `upsertFactEmbedding` 写入 7 条本地 256 维向量。同库两群、两私聊的同步和异步输出分别与 JS 一致。甲群三路候选 ID 为 [3, 1]、[1, 3, 2, 4]、[1]。48 小时前的短期状态 2 被剔除。同步返回 [3, 1]，异步返回 [1, 3, 4]，其中 4 是同群其他成员的公开事实，两端均可由向量命中。本次群聊未出现其他群或私聊事实，私聊可召回本人跨群事实。

### 本地向量

显式导入 `rust/node/local-vector.mjs` 的 `computeLocalSemanticVector`。Node 保留维度、大小写和空白处理，复用原 L2 归一化及六位小数舍入。Rust 按 ASCII 词元和 Unicode 码点提取特征，按 UTF-16 码元计算 FNV-1a 并依原顺序累计。孤立代理码元输入直接使用原 JS 函数，避免 UTF-8 转换改变特征。

核心与扩展离线 release 构建通过。饭煲、显卡、混合 Unicode、长 ASCII 串、空文本、孤立代理码元及维度上下限等 11 组输入逐维一致。

`createSemanticAuxClient({ getConfig, localVector: computeLocalSemanticVector })` 仅在 `embeddingBackend` 为 `local-hash` 时调用所选函数。原 `test-second-batch.mjs` 的 semantic-backend 子项通过。两端 `embedText` 对照七组一致。直接观察扩展的 `localFeatures` 调用，普通文本和保留完整表情的 2000 码元输入进入 Rust，截断表情时回退 JS，纯空白由客户端返回空数组。

## 热态 BM25 量测（仅共享记忆）

评分时从小写文本借用词片直接计数，所有文档共用一块连续的词频表。对外分词仍返回字符串数组。没有跨请求缓存文本或评分。

在同一台机器用 Node 22.23.5 交替比较默认 JS、旧 Rust（`2ff5742`）和新 Rust。主人视角读取同一份已加载的临时账本，120 条不同记录中 90 条公开、30 条私密、2 条置顶。轮换芒果、火锅、键盘、布偶猫、咖啡、冰雕六个非精确查询。每个入口预热 96 次，再交替测 10 轮，每轮 48 次。下表为单次调用中位数 / P95，单位微秒。

| 入口 | JS | 旧 Rust | 新 Rust |
| --- | ---: | ---: | ---: |
| query | 355.4 / 537.8 | 312.3 / 418.2 | 170.6 / 274.7 |
| buildPromptInjection | 303.8 / 445.3 | 266.4 / 396.6 | 128.7 / 179.6 |
| 同批 rankByBm25，含文本提取 | 327.0 / 560.4 | 287.8 / 353.6 | 145.7 / 174.6 |

8 条和 500 条账本查询中位数分别从旧 Rust 的 26.6、1372.5 降至 16.1、749.9 微秒。三种规模的查询、提示词、评分输出与 JS 一致。现有两份针对性测试和前述边界样例通过。

预先提取文本后，新版 `native.rankTexts` 中位 132.7 微秒，仍含 N-API 转换。未分离转换、大小写处理与词频统计的各自耗时。样本仅反映本机合成负载下的热态表现，不含首次加载、写入及外部服务。

### 第二轮 · 减少无关词片查表

对前 64 个去重查询词记录 UTF-8 末字节。每个文档词片照常计入长度，只有末字节可能匹配时才查完整词片。不同词片即使末字节相同也不会直接判定命中。

沿用上面的 120 条账本、预热与轮换次数，另将六个查询各自追加多个主题的长文本，每次命中 66–88 条。下表为复测第一组的中位数 / P95（微秒）。

| 负载 | JS | 第一轮 Rust（`edeb16b`） | 第二轮 Rust |
| --- | ---: | ---: | ---: |
| 普通查询 | 351.6 / 479.6 | 170.1 / 194.6 | 147.7 / 171.7 |
| 普通提示词 | 302.4 / 415.7 | 129.0 / 153.5 | 108.8 / 120.4 |
| 长查询 | 644.8 / 828.9 | 214.0 / 253.1 | 204.9 / 241.6 |
| 长查询提示词 | 564.4 / 734.3 | 174.2 / 184.6 | 169.0 / 178.2 |

三路输出一致。再次复测，普通查询和提示词的中位耗时较第一轮下降约 13% 和 15%，长查询对应收益约 4% 和 3%。尾延迟有波动，普通提示词第二次复测 P95 从 162.2 升至 194.2 微秒，不能据此保证尾延迟改善。

## SQLite 计算函数

`memoryOps` 接受显式传入的函数集合。缺省函数仍走 JS，原有单独的 `ranker` 和 `fuse` 参数优先。向量通道通过 `cosineSimilarity` 比较向量，JS 负责数组检查和逐项数值转换，Rust 按原顺序累计点积与平方和。14 组输入与 JS 逐项一致，涵盖稀疏数组、无效数值、溢出、零向量及维度不符。相似度恰为 0.05 时不入选，略大于 0.05 时入选。复跑两库批量补向量、归档与异步召回，结果一致。

`tokenizeMultilingual` 用于历史事件和事实的两处分词预筛。冲突判断、写入合并和夜间整理使用 `jaccardBigram`，与 MMR 复用同一套 Rust 分词和集合相似度。SQL、阈值、可见范围与归属过滤仍由原入口处理。

临时 SQLite 两路实测，50 个不同词元中重叠 18 个时不冲突，19 个（0.38）和 38 个（0.76）时产生冲突，39 个（0.78）时合并。两条记录经编辑变为近重复后，夜间整理合并一条。历史搜索、65 条更新记录后的旧中文事实召回、同步和异步结果一致。未测外部向量服务，未切换默认实现。

## 混合召回

单入口中的 `memoryOps` 同时用于共享记忆提示词与 SQLite 历史搜索。跨群摘要可在代码中调用 `buildPrivateCrossGroupMemory(options, memoryOps)`，筛选群与话题共用同一选择器，原有权限过滤在 JS 中完成。单独传入自定义 `ranker` 时沿用原 JS 混合逻辑以保留回调语义。

Rust 负责置顶、BM25 配额和近期补齐。短列表保留重复引用，超限时按原对象身份去重。JS 在进入扩展前读取置顶与时间，回调应是无副作用的取值函数，调用次数和顺序可能与 JS 比较器不同。

14 组直接调用在两端返回相同对象和顺序，包含空查询、纯停词、同分、重复引用、置顶占满与小数上限。观察到 `selectHybrid` 在两页 SQLite 历史、四组共享记忆提示词、跨群选群和话题筛选实际执行。主人和普通好友各自的摘要均与原 JS 一致，未加入任何群的陌生人得到空串。


## 记忆衰减和单入口

JS 保留时间读取、短期状态正则及重要度至少 5 时直接返回 1 的逻辑。Rust 处理缺失时间、未来时间、半衰期、最低权重与短期过期。33 组时序与异常输入对照一致，短期恰好 36 小时仍为 0.15，再过 1 毫秒为 0。其他时间的幂函数末位可能随运行库不同而变化。

使用 `memory.mjs` 复核共享账本、跨群摘要、SQLite 分页、批量补向量、归档、整理及异步召回。真实临时库的同步和异步路径均调用了原生衰减函数，保留 35.9 小时的短期记录和 48 小时的置顶记录，剔除 36.1 小时的普通短期记录，结果与 JS 一致。

## AGY 独立适配入口

`rust/node/usage.mjs` 导出 `normalizeAgyUsage` 和 `agyPromptTokens`。与原 JS 的 10 组冷缓存、字段别名、显式标志和缺失输入对照一致。Claude 冷缓存样例未缓存输入 18090、提示词 27238、总量 27551。原 P0/P2 回归项通过，生产调用未切换。

`rust/node/mux.mjs` 导出 `createMuxQueue`。对照原 JS，A 会话阻塞时 B 先行，同会话先进先出。积压达到 8 条后仅同 turn、同 step 的累计前缀替换队尾。上限 16、突发预留 2 时，单会话积压 48 条仍可读，50 条时复用同一等待 Promise，降至 32 条恢复。消费回调同步抛错后 `flushAll` 正常完成。适配器的 `enqueue` 不返回原 JS 内部 lane 对象，现有桥接未读取该返回值。未接入生产队列。

`rust/node/turn.mjs` 导出 `createTurnCollector`，直接转导原 `unwrap` 与 `blocksToText`。与 JS 对照 26 个交错事件，每步返回、存在状态及活动数一致。覆盖工具前文字清除、空正文、未知回合、重开、跨消息 UTF-16 代理对与 34000 码元长文本。

`rust/node/affection.mjs` 提供分数舍入、关系阶段和好感度增减阻尼。`memory.mjs` 的 SQLite 构造器传入 `computeDampedAffectionDelta`，默认原入口仍走 JS。21 个分数与 12 组增减分对照一致，包含负半数、斗嘴、单次与当日上限及中文说明。两份临时库连续手动改分五次，返回与资料一致，Rust 入口实际执行五次。原好感度纯函数两项通过。

`rust/node/wake.mjs` 与 `src/message-merge.js` 对照，默认等待 2000 毫秒、最大 10000 毫秒。剩余 50 毫秒时不再延迟，51 毫秒时仍等待。14 种触发原因、沉默退避到期前后、关联冷却与两批实际抽签一致。

`rust/node/text.mjs` 转导原 `mdToPlain`。分片与首尾截断的 10 组对照一致，含 70000 码元、换行、上限 1 和畸形代理码元。各分片重组后与输入相同，原 `test-md-to-plain.mjs` 通过。

`rust/node/silence.mjs` 仅替换非直通的评分决策，JS 继续处理直通、统计、轨迹和异步复核。每种模式各对照 22 组同步及无模型异步输入。off 全部直通，shadow 与 active 各有 30 次建议跳过，实际分别拦截 0 与 30 次。结果、统计和最近 20 条轨迹一致。原 message-merge、silence-judge 三项通过。

`rust/node/direct.mjs` 与 `bridge.js` 的直出纯函数切片对照。28 组文本的分类、静默标记与分条一致，覆盖错误提示、令牌相关错误、内部状态、畸形代理和超出分条上限的回复。另对照 7 个发送工具名及反例。仅执行纯函数。

`rust/node/outcome.mjs` 对照桥接原条件和计数分支的 16 组输入。工具已成功、已标读或已配置唤醒时不再考虑直出。静默回合不生成计划，缺失开始事件时不累计无行动，达到限额时给出重置标志。只验证决策，未执行发送、持久化或状态重置。

`rust/node/receipt.mjs` 与桥接原纯函数切片对照。缓冲区从 3 开始，只展示 3、5、6 并引用 4 时水位停在 3，补展示 4 后升至 6。越界及非安全整数请求返回 400。缺少 throughSeq 返回 null，兼容旧版清空；显式传 null 仍拒绝。未接入实际会话。

`rust/node/pending.mjs` 按原因和序号去重。与原桥接优先级及队列代码对照，24 条加重复项保留 20 条，跳过已不相关的高优先级项后，同分的两项依次弹出。重放时应显式传入原相关性判断函数。

`rust/node/schedule.mjs` 复用 wake 的合并规则与数值处理。对照 10 组普通、直达及重放延迟和 5 组已有计划的替换与截止条件，含同优先级按序号替换、消息已超时和剩余 50 毫秒。仅计算计划，未启动计时器。

## 2026-12-25：本批隔离迁移收尾

在本地分支 `codex/rust-migration` 的 `4f0842f` 之上集成剩余四路工件。默认插件仍用 JS；以下是适配器的真实导出，不是切换生产的开关。

| 显式入口（相对 rust/node/） | 覆盖范围 | 与原桥接的分界 |
| --- | --- | --- |
| compact.mjs | 唤醒消息紧凑格式化、已注入记忆行去重 | 保留数字与字符串消息 ID 的区别；输出含孤立 UTF-16 代理码元时沿用原 JS |
| prompt.mjs | Token 估算、各分块排名和报告聚合 | 环形存储与配置沿用 JS；估算不是模型账单 |
| trigger.mjs | 唤醒优先级、关键词和发言人、按需随机抽签 | 调用方显式给出群禁言状态和配置。可更新传入状态，但不写磁盘、不执行日志或唤醒 |
| snapshot.mjs | 消息数和字符预算、触发预览、冷热前情筛选及连续已读水位 | 显式给出可读权限和会话数据；本函数不向模型投递消息，不产生已读回执 |

### 如何复现离线验收

先按上文构建并复制 Node 原生扩展，然后在副本根目录用 Node 22 运行：

```sh
node scripts/prompt-replay-eval.mjs           # 默认 JS，扩展不在磁盘也能运行
node scripts/prompt-replay-eval.mjs --rust    # 显式使用 silence、memory、text 适配器
```

两次均使用仓库同一份回放数据，不连 QQ、不发模型请求。四个报告段逐字段相同：静默 F1=0.9565、私聊/直 @ 误拦 0，历史 Hit@5 为 6/6、上下文 3/3、跨会话泄露 0，输出护栏 9/9，第 4 段预算判定通过。该命令不是四个新模块的全覆盖测试。

另在隔离副本通过原桥接函数、默认 JS 与显式 Rust 导出做了 **797 次差分断言**（并非 797 个独立场景）：提示词估算、记录、报告、清空 205 次；记忆去重与文本 30 次；快照 192 次；唤醒和关联发言人 370 次。覆盖触发预览、聚焦/未聚焦、按读取权限裁剪、畸形 UTF-16、关键词边界、关联发言人、抽签次数及状态变化。首次对照发现部分可选 N-API 对象字段传 null 时会在普通群消息上抛错；修正为 undefined 后通过。群名片清理直接沿用原实现。

两包 locked/offline release 构建和格式检查、19 个适配器全部加载通过。临时移开原生扩展后，7 份完整 JS 测试脚本和 test-second-batch 的 7 个定向项通过；未运行完整 npm test 或真实机器人联调。本轮未测线上性能、未启动或切换服务，未推送远端。这是已派发四模块的闭环，不是整个插件改写完毕。消息 I/O、生产持久化、模型调用与框架绑定仍主要在 JS；历史 BM25 微基准不代表整个插件加速。

CPU / RSS 复测与逐次数据：[隔离性能 A/B](perf/2026-12-25.md)。
