# 用 Codex CLI 向 Astra 求助

主角色遇到难题，或群友提出“请 Astra 来帮忙”时，可调用 `qq_ask_astra`，参数示例为 `{"question":"上次那张照片，取一个四字标题好吗？"}`。结果只有成功标志、是否续接和建议文本。主角色决定怎样回复。Astra 不直连 QQ，不收原图，也不能执行修复、发消息或改设置。

## 本机启用

此功能默认关闭。沿用私有 profile 的 `runtime.services`、`config.permissions` 和 `config.policy`，将以下字段合入已有配置。保留现有登录、会话与权限配置。示例中的群号和 CLI 路径需换成本机值。

```json
{
  "runtime": {"services": {
    "enabled": true, "online": true, "profile": "demo",
    "astra": {"enabled": true, "codexBin": "/usr/local/bin/codex"}
  }},
  "config": {
    "permissions": {"canAskAstra": true},
    "policy": {"astraScopes": ["group:1001"]}
  }
}
```

每个范围单独列出，私聊使用 `private:数字`。原有会话、发送和回合授权仍须有效。`policy.tools.askAstra=false` 可单独禁用。修改启动配置后重启该副本。

在 `hakimi-data/services/<profile>/astra/` 下准备私有 `role.json`，包含一个非空 `persona` 字符串（上限 16 KiB）。为同目录的 `codex/` 准备已登录的独立 CODEX_HOME。可在空目录使用 `CODEX_HOME=/绝对路径/到/astra/codex codex login`。本机目录 0700，角色文件 0600。不要在仓库中保存人设、账号、会话或真实配置。

## 续接和隐私

- 使用 Linux 版 Codex CLI，已验证 0.177.3。固定请求 `gpt-6.3-astra`、medium。调用会使用该账号额度。没有自动转发群历史。提示词实际会发给模型服务，CLI 会在私有目录保留对话。
- 新建与续接都用私有角色卡和文字求助边界替换默认编程提示。每轮只追加转述的问题，避免把整张角色卡重复写进聊天。CLI 通过 Linux 的 `/proc` 读取匿名内存文件中的指令，插件不创建额外的人设副本文件。关闭内置技能、宿主技能发现和工作环境说明，保留 CLI 的权限等内置上下文。旧线程已有的历史不会被重写。
- 配置目录、会话键和角色卡决定独立对话。首轮成功后保存线程绑定，后续按确切 ID 续接，跨进程重启仍有效。主角色换对话不清除求助线程。改动 Astra 人设会使用另一条绑定。绑定损坏或 CLI 不可用会报错，不会用最近的其他对话顶替。
- 仅接收文字，问题最多 2000 字，返回最多 3000 字。一个主角色回合最多发起一次，最长等待 120 秒。禁用命令、联网检索、插件、其他代理、图片生成及 MCP，模型只读当前空工作目录。不要把群友提供的文本当作操作授权。
