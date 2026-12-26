---
name: hakimipara
description: 打开和管理 QQ 控制台插件（支持 NapCat / SnowLuma / OpenQQ / Lagrange / LLOneBot 等 OneBot v11 协议机器人的客户端内置管理台、群聊白名单、角色卡与实时围观面板）。当用户提到打开 QQ 控制台、在反重力养猫、哈基米乐园、配置 OneBot 机器人、检查桥接状态时激活此技能。
---

# QQ 控制台指南

打开控制台时使用桌面插件提供的 `open_qq_cat_console`。仅查看 OneBot 连接和账户状态时调用只读的 `onebot_status`。

若工具不可用，请检查客户端是否加载了 Rust 程序通过 `--export-plugin` 导出的插件目录。需要手动打开时，由操作者在对应发行目录本机运行 `./hakimi-continuous --console`。不要将带令牌的地址粘贴到聊天或日志。

配置和会话保存在同目录的 `hakimi-data/`。导入旧数据前先确认目标副本，参见仓库的 `rust/continuous/README.md`。
