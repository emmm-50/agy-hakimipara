# 哈基米 · Rust 版

`main` 发布 Rust 独立版。需要原来的 JavaScript 插件、Node.js 安装命令或 Windows 启动脚本，请使用 [node 分支](https://github.com/emmm-50/agy-hakimipara/tree/node)。

Rust 程序 `hakimi-continuous` 通过 OneBot v11 连接消息端，按私聊和群聊分别处理唤醒、角色、模型上下文、记忆与消息回执。程序内嵌浏览器控制台、MCP Apps 资源和内置表情，运行时无需 Node.js。网页、语音和图片工具按配置启用。

## 在 Linux 构建

需要 Rust 工具链、C/C++ 构建工具、CMake、pkg-config 和支持 FTS5 的 SQLite 开发库。语音和视频工具另用 FFmpeg、ffprobe 和 eSpeak NG。实际推理需要另行准备已授权的模型 CLI。默认沿用 AGY。实验功能支持为[整个实例选择 Codex 或 DeepSeek Harness](rust/continuous/README.md#选择整个实例的模型后端)。

在仓库根目录执行以下命令。首次构建时 Cargo 会下载锁定版本的依赖。

```sh
cargo build --manifest-path rust/continuous/Cargo.toml --release --locked --target-dir dist/target
install -d -m 700 dist/hakimi
install -m 755 dist/target/release/hakimi-continuous dist/hakimi/
cd dist/hakimi
./hakimi-continuous --export-plugin
./hakimi-continuous --doctor
```

`--export-plugin` 在程序旁生成插件清单、MCP 入口、工具守卫和私有数据目录。移动发行目录后重新执行一次即可。安装桌面插件时使用导出的目录。请为新实例使用空目录，避免覆盖旧插件。

## 启动与迁移

```sh
./hakimi-continuous --start
./hakimi-continuous --status
./hakimi-continuous --console
./hakimi-continuous --stop
```

`--console` 输出本机控制台地址，其中包含访问令牌，请勿公开。新建配置默认关闭模型调用、OneBot 连接、联网工具和消息发送。无参数运行会进入 JSONL 回放模式。

- [运行、权限和旧版快照迁移](rust/continuous/README.md) 介绍如何导入停止写入后的数据副本，选择配置并准备独立的模型环境。
- [日常功能对照](rust/perf/2026-12-26-parity.md) 和 [固定输入性能记录](rust/perf/2026-12-26-standalone.md) 说明测试方法和适用范围。
- [Node.js 版本](https://github.com/emmm-50/agy-hakimipara/tree/node) 保留旧界面和安装入口。主分支保留内嵌控制台的浏览器脚本和离线回放样例。

**数据只保存在本机。** 请勿提交 `hakimi-data/`、旧版 `config.json`、聊天数据库、私人角色卡、运行日志、登录材料或导出后的插件目录。发布前可用 [Rust 隐私扫描器](docs/guides/PRIVACY.md) 检查跟踪文件和 Git 历史。

```sh
cargo run --locked --release --manifest-path rust/privacy-scan/Cargo.toml -- --tracked-only --history
```

## 许可

参见 [LICENSE](LICENSE)、[NOTICE.md](NOTICE.md) 及 [MCP Apps 随附许可](rust/continuous/vendor/ext-apps/LICENSE)。
