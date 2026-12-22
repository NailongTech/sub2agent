# Herdr App

完整步骤和故障排查见 [Herdr App 集成指南](../../docs/integrations/herdr-app.md)。

在 Herdr App 的终端里启动包含此改动的全屏客户端，直接运行 `sub` 或 `sub2agent` 即可出现在 Agents 列表。客户端在检测到 `HC_TERMINAL_ID` 时通过 OSC 7501 上报状态。无需安装 JavaScript mod。

## 添加到新建菜单

如果还没有自定义程序表，在仓库根目录执行以下命令。

```sh
mkdir -p ~/.config/herdr-app
cp -n integrations/herdr-app/programs.json ~/.config/herdr-app/programs.json
```

如果文件已存在，把示例中的 `programs.sub2agent` 条目合并到已有的 `programs` 对象。Herdr App 会自动重载。默认启动 PATH 中的 `sub`。测试开发版本时，可将 `run` 改为只包含本次构建的 `sub-next` 绝对路径的数组。

## 验证

在 Herdr App 里打开 sub2agent，从另一个终端运行 `hc ls`，再用对应地址执行 `hc get t1`。检查 `status.app` 为 `sub2agent`。选择 Agent 时为 `idle`，执行任务时为 `working`，等待审批或登录时为 `blocked`，回合结束时为 `done`，连接失败或 Agent 异常退出时为 `error`。

状态跟随前台全屏界面。后台会话不单独注册，`sub pty` 内的原生 CLI 保留自己的上报行为。要移除菜单项，删除程序表里的 `sub2agent` 条目即可。
