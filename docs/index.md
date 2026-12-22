---
layout: home
hero:
  name: sub2agent
  text: 在本地项目里使用编程助手
  tagline: 打开全屏终端，选择本地或云端 Agent。任务可以在后台继续，也可以交给另一个 Agent。
  image:
    src: /shades.svg
    alt: Shades，sub2agent 的像素兔子吉祥物
  actions:
    - theme: brand
      text: 快速开始
      link: /guide/quickstart
    - theme: alt
      text: 自建服务
      link: /guide/self-host
features:
  - title: 选择 Agent
    details: 在统一的界面使用 Claude Code、Codex 或本机的 ACP 程序。也可以打开云端 CLI 的原生终端。
    link: /reference/cli
    linkText: 查看命令
  - title: 在本地执行工具
    details: 云端 Agent 可以请求读写项目文件或运行命令。客户端检查本机设置，限制写入路径和 Shell 调用。
    link: /guide/architecture
    linkText: 了解权限
  - title: 接回后台任务
    details: 退出界面时让当前轮继续。回到同一目录，可以查看进度、回答审批请求或选择其他会话。
    link: /guide/quickstart#background
    linkText: 试试会话切换
---
