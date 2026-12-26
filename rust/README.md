# 哈基米 Rust 源码

[构建和启动](../README.md)使用 `continuous/Cargo.toml`。该包通过本地路径依赖同目录上层的 `hakimi-bm25`，由 Cargo 一次构建。

- [src](src) 包含记忆检索、唤醒、排队、静默和回执等核心逻辑。
- [continuous](continuous/README.md) 提供独立服务、控制台、MCP、旧版数据导入和 JSONL 回放入口。构建时需要仓库里的控制台、表情、工作区模板与许可文件。
- [privacy-scan](../docs/guides/PRIVACY.md) 独立扫描源码和历史，不链接到服务程序。
- [perf](perf) 保留迁移时的固定输入、性能数据和验证范围。历史报告里的 B 路径使用过 [N-API 适配器](https://github.com/emmm-50/agy-hakimipara/tree/cd506f4b502b6b91cf469b5573d95269c5896c96/rust/node)，当前程序直接调用 Rust 核心。
