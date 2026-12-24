# 记忆检索与本地向量的 Rust 迁移

基线 `8caba65`。标准库核心与 Node 22 扩展已提供 BM25、RRF/MMR 和本地向量特征计算。共享记忆、SQLite 和 local-hash 客户端通过构造参数显式选择，默认路径仍为 JS。构建 Node 扩展见第二阶段。

## 第一阶段 · 独立 BM25 核心

`rank_by_bm25` 接收已提取的文本、查询及数值选项，返回原始下标和分数，默认阈值为 0.05。

在副本根目录使用已隔离的工具链构建，工具链和产物均不入库。

```sh
(
  export HOME="$PWD/.local-rust" TMPDIR="$PWD/.local-rust/tmp"
  export PATH="$HOME/bin:$PATH" CARGO_HOME="$HOME/cargo" RUSTUP_HOME="$HOME/rustup"
  cargo build --manifest-path rust/Cargo.toml --locked --offline --release
)
```

Rust 1.100.1 构建通过。直接调用 Node 22.23.5 原导出函数与 Rust 库，`scripts/test-bm25-and-cards.mjs` 的火锅样例 17 个词元顺序一致，布偶猫查询均仅命中下标 1，得分 1.0302。混合查询 `我们猫𠀀かな😀한글 K9 THE AB_2` 对 `["猫 AB_2", "猫 ab_2", "かな", ""]` 使用 0.12 阈值，两端均依次返回 (2, 0.8644)、(0, 0.4119)、(1, 0.4119)。

仅做样例对照。Rust UTF-8 无法直接表示 JS 孤立代理码元，大小写转换所用 Unicode 版本及对数末位差异可能影响边界结果。

## 第二阶段 · Node 22 显式调用

`rust/node` 是独立的 napi-rs 扩展，锁文件与核心库分开。仅显式导入 `rust/node/index.mjs` 才加载本地二进制，默认路径仍为 JS。Node 保留对象、调用 `getText`、转换数值并按下标映回原对象。Rust 处理分词、非有限参数的默认值及评分。为避免空查询或纯停词查询触发文本提取，先调用 `hasTokens`，有效查询会分词两次。

本机 Linux x86_64 从副本根目录构建。首次下载依赖时去掉扩展构建命令中的 `--offline`，当前副本已缓存。

```sh
(
  set -e
  export HOME="$PWD/.local-rust" TMPDIR="$PWD/.local-rust/tmp"
  export PATH="$HOME/bin:$PATH" CARGO_HOME="$HOME/cargo" RUSTUP_HOME="$HOME/rustup"
  cargo build --manifest-path rust/node/Cargo.toml --locked --offline --release
  cp rust/node/target/release/libhakimi_bm25_node.so rust/node/target/release/hakimi_bm25.node
  /home/c/.local/node-v22/bin/node --input-type=module -e 'import {rankByBm25} from "./rust/node/index.mjs"; console.log(rankByBm25(["猫", "狗"], "猫"))'
)
```

Node 22.23.5 直接对照原函数，布偶猫样例仍为下标 1、得分 1.0302。按共享记忆的 content、category、source 拼接、阈值 0.12，含混合文字、非 BMP、NUL 与孤立代理码元的样例返回下标 0、1、2，分数依次为 0.7004、0.7004、0.206，均保留原对象。空查询及纯停词均为空，查询“猫”后接 x0 到 x64 时，对候选“猫”、x63、x64 仅命中 x63，得分 0.1226。字符串参数和 null 转数字的样例也一致。

孤立代理码元过 UTF-8 边界后会被替换，本次样例仍作分隔符。尚未覆盖所有 Unicode 与浮点边界。

## 第三阶段 · 共享记忆显式选择评分函数

从副本根目录使用已构建的扩展，`filePath` 指向调用方指定的隔离账本。

```js
import { createSharedMemoryStore } from './src/shared-memory.js';
import { rankByBm25 } from './rust/node/index.mjs';

const store = createSharedMemoryStore({ filePath, ranker: rankByBm25 });
```

不传 `ranker` 时沿用 JS。评分函数由构造器接收，查询与提示词复用，桥接和生产入口未改。查询仍先过滤权限和类别，再排除精确命中。精确匹配拼接 content、source、category，评分拼接 content、category、source。

隔离 Node 22 下，现有 `scripts/test-shared-memory.mjs` 和 `scripts/test-bm25-and-cards.mjs` 通过。同一临时账本对照默认 JS 与显式 Rust，四组查询及四份提示词完全一致。公开和主人分别命中 3 和 4 条，精确优先、模糊补齐，note 限 1 条时总数仍为 2。提示词限 3 条时依次保留置顶、相关旧记忆、最新记忆，限 12 条时仅主人可见私密项。通过 Node 的 `performance.timerify` 观察到扩展入口分别收到 0.12、0.08、0.05 三种阈值。

## 第四阶段 · 热态评分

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

## 第五阶段 · SQLite 历史与事实

`createSqliteMemoryEngine({ stateDir, ranker: rankByBm25 })` 可显式传入第二阶段的 Rust 适配器。省略 `ranker` 仍走 JS。仅替换 `searchHistory` 的混合排序与 `recall` 的 BM25 评分，SQL 预筛、权限、衰减、融合及异步逻辑保持原样。

同一临时 SQLite 库的 6 组历史搜索、8 组召回及对应提示词在两端一致，含分页、跨群和私聊隔离。原用例仅更换编号的夜宵记录会合并，另用不同城市与餐点确认写入 65 个不同的新 ID。原键盘事实仍排第一，观察到扩展接收 61 个候选，阈值 0.05。

阶段五曾因缺少 `@modelcontextprotocol/sdk` 仅单独运行两段原用例，阶段七已从原测试文件补跑。

## 第六阶段 · RRF 融合与 MMR 去重

按第二阶段命令重新构建后，显式导入 `rust/node/index.mjs` 的 `fuseRrfAndMmr(rankLists, opts)`。JS 保留原始对象与字符串 ID，按首次出现顺序汇集各路原始名次和权重，仅对首个对象读取衰减，跳过过期项的文本提取。Rust 计算加权倒数排名融合、衰减与归一化，复用分词计算 Jaccard 相似度及 MMR，返回下标。

核心和扩展均通过离线 release 构建。原 `scripts/test-group-style-and-rrf.mjs` 的 BM25 子项通过。Node 22 直接对照两端，咖啡样例均返回原对象 1、3。另含重复 ID、排名空洞、同分、空输入、衰减、孤立代理码元 ID、缺省 ID 等共八组，返回对象与顺序一致。前七组同时核对了回调顺序。

## 第七阶段 · SQLite 同步和异步融合

`createSqliteMemoryEngine({ stateDir, ranker: rankByBm25, fuse: fuseRrfAndMmr })` 可选择第二、六阶段的 Rust 适配器。默认仍走 JS。同步召回融合 BM25 与近期候选，异步召回先调用同步召回，再融合文本、向量与置顶候选。

Node 22 通过 `computeLocalSemanticVector` 与 `upsertFactEmbedding` 写入 7 条本地 256 维向量。同库两群、两私聊的同步和异步输出分别与 JS 一致。甲群三路候选 ID 为 [3, 1]、[1, 3, 2, 4]、[1]。48 小时前的短期状态 2 被剔除。同步返回 [3, 1]，异步返回 [1, 3, 4]，其中 4 是同群其他成员的公开事实，两端均可由向量命中。本次群聊未出现其他群或私聊事实，私聊可召回本人跨群事实。

独立副本依锁文件安装普通项目依赖，禁用生命周期脚本。临时数据目录指向隔离区。原文件 `test-group-style-and-rrf.mjs` 的 BM25 和 SQLite 子项、`test-second-batch.mjs` 的 L0 历史和 Issue #8 子项均通过。未接入生产入口或外部嵌入服务。

## 第八阶段 · 本地向量

显式导入 `rust/node/local-vector.mjs` 的 `computeLocalSemanticVector`。Node 保留维度、大小写和空白处理，复用原 L2 归一化及六位小数舍入。Rust 按 ASCII 词元和 Unicode 码点提取特征，按 UTF-16 码元计算 FNV-1a 并依原顺序累计。孤立代理码元输入直接使用原 JS 函数，避免 UTF-8 转换改变特征。

核心与扩展离线 release 构建通过。饭煲、显卡、混合 Unicode、长 ASCII 串、空文本、孤立代理码元及维度上下限等 11 组输入逐维一致。

`createSemanticAuxClient({ getConfig, localVector: computeLocalSemanticVector })` 仅在 `embeddingBackend` 为 `local-hash` 时调用所选函数。原 `test-second-batch.mjs` 的 semantic-backend 子项通过。两端 `embedText` 对照七组一致。直接观察扩展的 `localFeatures` 调用，普通文本和保留完整表情的 2000 码元输入进入 Rust，截断表情时回退 JS，纯空白由客户端返回空数组。

复用第七阶段的七条事实，两个客户端产生的入库向量逐维一致。用各自的 `embedText` 调用同库 `recallAsync`，两群两私聊的输出一致。未连接外部嵌入服务。续接可从 SQLite 的 `syncMissingEmbeddings` 核对批量补向量路径，本轮仅验证单条写入和召回。
