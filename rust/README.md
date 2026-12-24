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

仅做样例对照。Rust UTF-8 无法直接表示 JS 孤立代理码元，大小写转换所用 Unicode 版本及对数末位差异可能影响边界结果。下一步可从 `src/shared-memory.js:200` 的文本拼接与下标映射核对接口，再决定是否接入。尚未验证运行时或性能。
