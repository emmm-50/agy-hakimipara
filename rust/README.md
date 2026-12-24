# BM25 迁移

基线 `8caba65`。本阶段只移植 `src/bm25-search.js` 的分词与排序。库仅用标准库，未接入 Node。原调用方继续提取文本、处理权限、置顶及近期召回。Rust 的 `rank_by_bm25` 接受文本切片、查询和数值选项，返回原始下标及分数，默认阈值为 0.05。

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

孤立代理码元过 UTF-8 边界后会被替换，本次样例仍作分隔符。尚未覆盖所有 Unicode 与浮点边界，未测性能。

## 第三阶段 · 共享记忆显式选择评分函数

从副本根目录使用已构建的扩展，`filePath` 指向调用方指定的隔离账本。

```js
import { createSharedMemoryStore } from './src/shared-memory.js';
import { rankByBm25 } from './rust/node/index.mjs';

const store = createSharedMemoryStore({ filePath, ranker: rankByBm25 });
```

不传 `ranker` 时沿用 JS。评分函数由构造器接收，查询与提示词复用，桥接和生产入口未改。查询仍先过滤权限和类别，再排除精确命中。精确匹配拼接 content、source、category，评分拼接 content、category、source。

隔离 Node 22 下，现有 `scripts/test-shared-memory.mjs` 和 `scripts/test-bm25-and-cards.mjs` 通过。同一临时账本对照默认 JS 与显式 Rust，四组查询及四份提示词完全一致。公开和主人分别命中 3 和 4 条，精确优先、模糊补齐，note 限 1 条时总数仍为 2。提示词限 3 条时依次保留置顶、相关旧记忆、最新记忆，限 12 条时仅主人可见私密项。通过 Node 的 `performance.timerify` 观察到扩展入口分别收到 0.12、0.08、0.05 三种阈值。下一步可测真实调用成本，当前未评估性能。
