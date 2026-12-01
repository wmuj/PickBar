# 轻划 · PickBar

> **超轻量跨平台 AI 划词工具栏（Windows / macOS）**——只做「划词」这一件事，拒绝臃肿大客户端。

[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](./LICENSE)
[![Tauri v2](https://img.shields.io/badge/Tauri-v2-24C8DB.svg)](https://v2.tauri.app/)
[![Platform](https://img.shields.io/badge/Platform-Windows%20%7C%20macOS-lightgrey.svg)](#安装与使用)

## 为什么做 PickBar？

很多桌面 AI 客户端自带了很好用的全局划词工具栏，但为了一个划词功能，却不得不让几百 MB 甚至上 GB 内存的主客户端常驻后台。而市面上多数开源划词工具要么基于重型 Electron，要么必须自备付费 API Key。

**PickBar（轻划）** 基于 **Tauri v2（Rust + 系统原生 WebView）** 从零构建，只聚焦极致的划词体验：

- **极致轻巧**：复用 Windows WebView2 / macOS WKWebView，安装包仅 **~5–10 MB**，远小于 Electron 客户端。
- **扫码即销毁，平时 0 后台浏览器常驻**：
  - 点击「扫码登录豆包」弹出干净的官方网页登录窗；
  - 捕获登录凭据（含 `HttpOnly` Cookie）落盘后**立即 `destroy()` 销毁登录窗口**，释放 100% 网页内存；
  - 划词默认走 **Rust 原生纯 HTTP SSE 直连**；仅在偶发触发字节风控/签名校验时，才按需临时拉起隐藏 WebView 蹭官方签名，**闲置 90 秒自动销毁**。
- **不抢焦点的极简悬浮栏**：
  - Windows 原生低级鼠标钩子 + **UI Automation 零剪贴板优先取词**（回退时自动保存并恢复原剪贴板），窗口启用 `WS_EX_NOACTIVATE`，弹出不打断输入、不消除选中高亮；
  - macOS 原生 `CGEventTap` + `AXUIElement` 辅助功能取词；
  - 只保留高频 5 动作：**翻译 / 解释 / 总结 / 润色 / 复制**，编辑区选区自动置顶「润色」并支持一键**原位替换**。
- **智能双向互译 & 词典卡片**：离线自动判断语种（中 ↔ 英自动互译），划单个英文单词自动呈现紧凑词典卡片（音标、词性、高频搭配与双语例句）；支持流式输出与结果窗内追问一句。
- **开箱支持备选 OpenAI 兼容 API**：随时可切换至火山方舟（豆包官方 API）、DeepSeek、OpenAI 或本地 Ollama。

---

## 架构一览

```text
任意桌面应用划词（鼠标拖拽 / 双击 / 快捷键 Alt+D）
   │
   ▼  Rust 原生全局取词（Win: WH_MOUSE_LL + UIA/剪贴板保护 | macOS: CGEventTap + AXUIElement）
悬浮工具栏（非抢焦点，不打断原窗口）
   │  点击：翻译 / 解释 / 总结 / 润色 / 复制
   ▼
AI 流式通道（Rust 异步调度）
   ├── 通道 1（默认优先）：豆包纯 HTTP SSE 直连（0 后台浏览器，极低内存）
   ├── 通道 2（按需兜底）：遇风控时临时拉起隐藏 WebView 走官方签名，闲置 90s 自动销毁
   └── 通道 3（可选备选）：自定义 OpenAI 兼容接口（火山方舟 / DeepSeek / OpenAI / Ollama）
   │
   ▼
流式 Markdown 结果浮窗（自动中英互译 · 单词词典卡片 · 追问 · 原位替换 · Esc 关闭）
```

---

## 安装与使用

### 下载安装包
前往 GitHub Releases 下载对应平台包：
- **Windows**：`PickBar_*_x64-setup.exe` 或 `.msi`（依赖 Windows 10/11 自带的 Edge WebView2）
- **macOS**：`PickBar_*_aarch64.dmg`（Apple Silicon）或 `PickBar_*_x64.dmg`（Intel）
  > macOS 首次使用请在「系统设置 → 隐私与安全性 → 辅助功能」中勾选 **PickBar**。

### 首次上手（30 秒）
1. 启动 PickBar，应用静默驻留系统托盘（首次未配置会自动弹出设置页）。
2. 点击 **「扫码登录豆包」**，用手机豆包 App 扫码；登录成功后登录窗会**自动销毁**。
3. 切到浏览器、Word、PDF、IDE 或记事本中划选任意文字，点击悬浮工具栏即可体验流式翻译/解释/总结/润色。
4. 如偏好官方 API，也可在设置页一键切换至「自定义 OpenAI 兼容 API」并填入火山方舟 / DeepSeek Key。

---

## 本地开发与构建

前置环境：Node.js 20+、`pnpm`、Rust 1.80+（Windows 需 MSVC Build Tools；macOS 需 Xcode Command Line Tools）。

```bash
# 1. 安装前端依赖
pnpm install

# 2. 开发模式运行（热更新）
pnpm tauri dev

# 3. 运行测试与检查
pnpm build
cd src-tauri && cargo test

# 4. 生产打包（生成极简安装包，位于 src-tauri/target/release/bundle/）
pnpm tauri build
```

---

## 开源协议与免责声明

- 本项目以 **[MIT License](./LICENSE)** 开源。
- 本项目为非官方开源学习与效率工具，与字节跳动、豆包无任何隶属、授权或合作关系。
- 豆包网页会话通道仅在用户本机登录并使用用户**本人账号**，不经由任何第三方中转服务器，不收集任何划词文本或凭据；请勿将网页逆向通道用于高并发爬取或商业滥用，商业或高稳定生产环境请切换至火山方舟官方 API。
