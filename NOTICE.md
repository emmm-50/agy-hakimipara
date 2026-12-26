# NOTICE

本文件载明 `agy-hakimipara`（下称「本软件」）的著作权归属、许可范围、第三方组件与数据传输说明。

本文件不是许可条款，亦不构成对许可条款的补充、限制或解释。本软件的许可条款以 [`LICENSE`](LICENSE) 为准；
本文件与 `LICENSE` 不一致时，以 `LICENSE` 为准。

---

## 一、著作权与许可

### 1.1 著作权归属与上游致谢

- 上游基础代码（`qq-bridge`）著作权由 **Derpyu520 and qq-bridge contributors** 享有。
- 本项目的 Google Antigravity 客户端插件化改造、免 CLI 客户端内置 `Language Server` 引擎驱动、原生 OneBot v11 协议栈实现、全框架配置导入向导与双引擎安全沙箱适配由 `agy-hakimipara` 贡献者完成。
- 本软件整体依 **PolyForm Noncommercial License 1.0.0**（SPDX 标识符：`PolyForm-Noncommercial-1.0.0`）授权。许可全文见 [`LICENSE`](LICENSE)，官方文本见 <https://polyformproject.org/licenses/noncommercial/1.0.0>。

Required Notice:
> Copyright 2026 Derpyu520 and qq-bridge contributors

### 1.2 许可范围摘要

以下为条款索引，仅供查阅；权利义务以 `LICENSE` 正文为准。

| 事项 | 规定 |
| --- | --- |
| 使用目的 | 限于非商业目的（个人学习、研究、实验、业余项目及非商业组织使用） |
| 修改 | 允许 |
| 分发 | 允许，包括分发含修改的版本 |
| 商业使用 | **不允许**（严禁付费托管、代搭、售卖或并入商业产品） |
| 分发时的义务 | 须随附本许可条款或其 URL，以及 `LICENSE` 中 `Required Notice:` 行 |

---

## 二、第三方组件与架构合规说明

### 2.1 Rust 与控制台组件

Rust 依赖版本见源码中的 `rust/continuous/Cargo.lock`。控制台内嵌 MIT 许可的 `@modelcontextprotocol/ext-apps`，发行目录附带 `ext-apps.LICENSE` 与 `ext-apps.NOTICE`。旧版组件说明见 [Node 分支](https://github.com/emmm-50/agy-hakimipara/blob/node/NOTICE.md)。

### 2.1.1 内置开源组件与贴图资源致谢

| 组件 / 资源包 | 许可 | 著作权与来源 |
| --- | --- | --- |
| `assets/stickers/gemini-neko/`（Gemini猫娘 v2.2，48 张） | MIT | Copyright (c) 2026 jiangnanquan (<https://github.com/jiangnanquan/agy-meme>)，完整许可文本随附于 `assets/stickers/gemini-neko/LICENSE` |

### 2.2 已彻底移除的组件声明

为确保开源合规与协议通用性，本软件已**完全剥离并移除**上游曾使用的 `@snowluma/sdk`、`@snowluma/mcp`、`@deepseek-ai/*` 及任何 `postinstall` 补丁脚本：
- 仓库中不包含任何第三方 QQ 客户端专有二进制、注入模块或非公开协议代码。
- Rust 机器人通信层按公开的 [OneBot v11 标准规范](https://github.com/botuniverse/onebot-11) 实现。

### 2.3 独立关系声明

本软件是社区独立维护的开源插件工具，与 Google、腾讯 / QQ、以及各 OneBot 机器人框架项目之间不存在隶属、官方合作或背书关系。

---

## 三、数据传输说明

本软件默认仅在本机回环地址（`127.0.0.1`）监听服务，不包含任何遥测、统计或暗网上传机制。运行时的网络出口如下：

| 目的地 | 传输的数据 | 默认状态 | 控制方式 |
| --- | --- | --- | --- |
| 用户授权的模型 CLI | 允许访问的会话上下文、图片与工具结果 | 关闭 | 模型与会话配置 |
| 用户配置的 OneBot v11 端点 | 消息段、媒体、群与好友查询 | 关闭 | 连接与发送权限 |
| 搜索、网页抓取与媒体服务 | 查询词、目标 URL 或媒体内容 | 关闭 | 对应服务及工具权限 |
| 用户指定的语音或生图服务 | 合成文本、提示词或参考素材 | 关闭 | 对应服务及外部程序配置 |

---

## 四、使用风险与免责

1. 使用非官方协议框架接入即时通讯平台可能违反对应平台服务条款并引发账号风控，相关风险由部署者自行评估并承担。
2. 部署者应始终配置严格的群聊与私聊白名单（见 [`RULES.md`](RULES.md)），切勿在开启 `allowAllWhenEmpty` 的情况下向陌生群开放，亦切勿将本地控制台端口直接暴露至公网。
3. 本软件按「现状」提供，不附带任何明示或默示担保。在适用法律允许的最大范围内，著作权人与贡献者不对使用本软件产生的任何后果承担责任。
