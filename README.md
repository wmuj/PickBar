<div align="center">

# ✨ 轻划 · PickBar
### `PickBar` · Ultra-Lightweight Cross-Platform AI Selection, Vision OCR & Neural TTS Bar

[![Tauri v2](https://img.shields.io/badge/Tauri-v2-24C8DB?style=for-the-badge&logo=tauri&logoColor=white)](https://v2.tauri.app/)
[![Rust](https://img.shields.io/badge/Rust-Native-000000?style=for-the-badge&logo=rust&logoColor=white)](https://www.rust-lang.org/)
[![Platform](https://img.shields.io/badge/Platform-Windows%20%7C%20macOS-0078D6?style=for-the-badge)](https://github.com/wmuj/PickBar/releases)
[![License](https://img.shields.io/badge/License-MIT-green?style=for-the-badge)](LICENSE)
[![Community](https://img.shields.io/badge/Community-LINUX%20DO-24292e?style=for-the-badge&logo=linux&logoColor=white)](https://linux.do)
[![GitHub stars](https://img.shields.io/github/stars/wmuj/PickBar?style=for-the-badge&color=gold)](https://github.com/wmuj/PickBar/stargazers)

<br/>

**⚡️ Windows 安装包仅 2.28 MB · macOS DMG 仅 3.42 MB · 私有内存 8.73 MB · 页内扫码即销毁（0 后台浏览器）· 豆包原生神经语音 + 4K 截图识图 ⚡️**

[💡 项目初衷](#-项目初衷) •
[📸 界面与性能实测](#-界面展示与性能实测) •
[🥊 方案对比](#-方案对比为什么做-pickbar) •
[🧠 核心特性](#-核心特性与工程亮点) •
[🏗️ 系统架构](#-系统工程架构) •
[🚀 快速上手](#-快速上手) •
[⌨️ 快捷键一览](#️-默认快捷键一览) •
[❓ 常见问题](#-常见问题-faq) •
[⚖️ 免责声明](#️-免责声明-disclaimer) •
[⭐ Star 趋势](#-star-history)

</div>

---

## 💡 项目初衷

> **"我只想要一个顺手的全局 AI 划词工具栏，不想为了划几个词，在后台养着几百 MB 甚至上 GB 内存的重型客户端。"**

很多桌面 AI 客户端自带了非常好用的划词翻译与识图功能，但代价是必须让庞大的主客户端常驻后台；而市面上绝大多数开源划词/翻译工具，要么基于重型 Electron + Playwright（动辄 150–400 MB 安装包、常驻数百 MB 内存），要么必须用户自备付费 API Key。

**轻划 · PickBar** 基于 **Tauri v2（Rust 原生底层 + 系统自带 WebView）** 从零构建，只专注一件事——**把全局划词、截图识图、云端神经朗读与独立查词做到极致轻、极致快、开箱即用**：

- **无须常驻任何官方重客户端，也不绑架后台浏览器**；
- **内置三套 AI 通道**：免 API Key 的**豆包官方页内直扫**、免登录免 Key 的**哔哩翻译（B 站 Index-Translate，实验性公共通道）**，以及一键切换 **火山方舟 / DeepSeek / OpenAI / 本地 Ollama**；
- **高度顺手与可定制**：支持**按动作自定义提示词（Prompt）**、**悬浮工具栏动作排序与弹出距离调节（`4 ~ 80 px`）**、**0.5x ~ 2.0x 神经语音语速调节**、**结果浮窗八方向拖拽缩放与尺寸记忆**、**悬浮工具栏拖曳柄**、**零依赖原生开机自启**，以及深度优化的 **macOS 多屏/Retina 零闪屏截屏与划词体验**；
- **完全开源（MIT）**，所有登录凭据与历史生词仅保存在你本机目录，绝不经由任何第三方中转服务器。

---

## 📸 界面展示与性能实测

### ⚡ 实测体积与性能基准（GitHub Release `v0.2.0` & Windows 11 实机采样）

<div align="center">
  <img src="assets/benchmark_perf.png" width="960" alt="PickBar v0.2.0 实测体积与性能基准对比图"/>
  <br/>
  <sub>GitHub Actions 三端云端实测：Windows NSIS <code>2.27 MB</code> · macOS Apple Silicon <code>3.44 MB</code> · Intel <code>3.62 MB</code> · 托盘常驻私有内存 <code>8.73 MB</code></sub>
</div>

<br/>

### 🖥️ 核心场景实机界面

<div align="center">
  <p><b>① 全局不抢焦点划词栏 & 零缓冲流式词典卡片 + 豆包原生英音朗读</b></p>
  <img src="assets/demo_selection_translate.png" width="960" alt="PickBar 悬浮划词栏与流式词典卡片"/>
  <br/><br/>
  <p><b>② <code>Alt+S</code> 4K 零压缩 BMP 瞬冻框选截图 & 豆包原生多模态识图翻译 / OCR</b></p>
  <img src="assets/demo_capture_ocr.png" width="960" alt="PickBar 4K 截图识图与 OCR"/>
  <br/><br/>
  <p><b>③ 懒销毁设置页（页内扫码 / 8 音色 / 组合键录制 / 黑名单）& 本地生词本（Anki TSV 导出）</b></p>
  <img src="assets/demo_settings_vocab.png" width="960" alt="PickBar 偏好设置与本地历史生词本"/>
</div>

---

## 🥊 方案对比：为什么做 PickBar？

| 维度 | 官方重型 AI 客户端 | Electron / Playwright 开源同类 | 传统多源翻译工具 | 🌟 轻划 · PickBar (`v0.3.2`) |
| :--- | :--- | :--- | :--- | :--- |
| **安装包体积** | 150 ~ 400 MB | 120 ~ 300 MB | 10 ~ 35 MB | **⚡ Win `2.28 MB` / macOS `3.42 MB`**（`v0.3.2` 三端云端实测） |
| **静默常驻内存** | 300 MB ~ 1.2 GB | 250 ~ 800 MB | 30 ~ 120 MB | **⚡ Rust 主进程仅 `8.73 MB`**，设置窗关闭即销毁 |
| **免 API Key AI 能力** | ✅ 完整能力（但主程序重） | ⚠️ 常驻隐藏浏览器吃内存 | ❌ 大多需自备付费 API Key | **🎯 豆包页内直扫（0 后台浏览器）+ 哔哩翻译免登录直连** |
| **流式响应速度** | 偶发缓冲 | 易被代理缓冲整段憋出 | 视 API 供应商而定 | **⚡ 直连零缓冲网关**（20–50ms 逐字流式 + 64 条热词 0ms 缓存） |
| **语音朗读音质** | 云端神经语音 | 多为机械系统语音 | 需额外部署 / 付费 TTS | **🔊 直连豆包原生 WS 神经语音**（8 音色 + 0.5x–2.0x 语速 + 英音自动切换 + 32 条缓存） |
| **截图识图 / OCR** | ✅ 支持 | 多缺失或外挂大体积模型 | 需下载本地 OCR 模型或付费 Key | **📸 4K 瞬冻（Win GDI / macOS CGDisplay 零闪屏）+ 豆包多模态** |
| **剪贴板安全** | 视实现而定 | 常见覆盖用户原剪贴板图片 | 多数仅备份纯文本 | **🛡️ Win32 全格式快照保护**（文本 / 图片 / 文件拖拽 / HTML / RTF 全保） |

---

## 🧠 核心特性与工程亮点

### 1. 三引擎流式调度：页内直扫豆包 + 哔哩翻译免登录 + OpenAI 兼容
- **豆包页内直扫（默认推荐）**：在设置页内嵌渲染官方二维码，捕获登录态（含 `HttpOnly` Cookie）落盘后**立即 `destroy()` 销毁临时 WebView**，释放 100% 网页内存；划词直连豆包桌面端零缓冲流式网关（`api5-normal-lq.doubao.com`，不污染聊天记录），风控时按需拉起临时签名通道并在**闲置 90 秒后自动销毁**；
- **哔哩翻译 Index-Translate（免登录 · 实验性公共通道）**：Rust 原生流式直连 B 站 Index 团队公开翻译大模型（支持 `Index-Translate-35B-A3B` / `9B` / `2B` 与一键测试连接），零新增依赖，主打纯文本开箱即译（若已登录豆包，截图识图自动回落豆包多模态）；
- **OpenAI 兼容 API**：一键预设火山方舟 / DeepSeek / OpenAI / 本地 Ollama，SSE 流式解析采用字节级按行切分后再 UTF-8 解码，彻底避免中文跨 TCP 分片乱码与错误体切片崩溃。

### 2. 豆包原生云端神经语音（WebSocket 真人音质）
- Rust 原生直连 `wss://ws-samantha.doubao.com/samantha/audio/tts` 合成 ADTS AAC 音频流；
- 划选英文单词/句子自动切换**豆包原生英文发音人**，内置 8 种中英音色、**0.5x ~ 2.0x 语速滑块**（同步生效于豆包神经语音与离线系统朗读）与设置页一键试听；
- 内置 **32 条音频 LRU 缓存**（二次点击喇叭 0ms 秒播），离线或未登录豆包时自动无缝回退系统语音。

### 3. 4K 瞬冻跨平台截图识图 / OCR（`Alt+S`）
- **Windows**：通过原生 GDI `BitBlt` 单次分配 **54 字节零压缩 32-bit BMP**，经 Tauri 自定义协议 `pickbarcap` 直接喂给前端 `<img>`，彻底砍掉全屏 PNG 压缩与 10+ MB Base64 JSON IPC；
- **macOS**：通过原生 `CGDisplay` 直接抓屏当前光标所在显示器（彻底消除 `screencapture` 系统闪屏），按屏识别 Window Server 菜单栏高度精确裁剪，结合 `alpha=0` 预渲染去闪与 Retina/外接屏 1:1 逻辑坐标对齐，多屏不同 DPI 同样丝滑；
- 框选完毕立即销毁全屏遮罩窗并释放像素缓存（0 闲置内存）；
- 纯 HTTP 两步上传直连豆包多模态流式接口，支持 **「识图翻译 / 提取文字 OCR / 解释图片」** 与多轮追问，同一张截图切换模式或目标语言**直接复用已上传 URI，零重复上传延迟**。

### 4. 独立输入查词窗（`Alt+Q`）+ 查词历史与生词本
- 无需划词，任意界面按下 `Alt+Q` 复用已有结果浮窗（**0 额外 WebView 内存**）弹出极速输入框，按 `Enter` 流式输出；
- 自动记录划词、输入查词与截图识图历史（自动去重，上限 300 条，★ 星标生词永不淘汰）；
- 支持结果浮窗内嵌历史抽屉随时回看、设置页搜索/收藏/豆包朗读，以及一键导出 **Anki TSV** 或 **Markdown** 笔记。

### 5. 不抢焦点的极简交互、自定义提示词 & 全格式剪贴板保护
- **自定义提示词（Prompt）**：在设置页按动作（翻译 / 解释 / 总结 / 搜索 / 润色）自由定制 Prompt，支持 `{text}` 与 `{lang}` 占位符及 **「翻译 + 句法与重点词」** 等一键模板；启用后自动绕过豆包原生快捷能力并纳入缓存键隔离，确保豆包与自定义 API 均按自定义指令输出；
- **自由缩放、动作排序与防遮挡交互**：结果浮窗支持**四边/四角八方向无边框拖拽缩放**并自动防抖记忆窗口尺寸（带多屏工作区边界裁剪）；悬浮工具栏支持在设置页**拖拽或按钮自定义动作顺序**、自由调节**与鼠标光标的弹出距离（`4 ~ 80 px`）**，并通过左侧**拖曳柄**随时临时移开避免遮挡原文；
- **Windows**：低级鼠标钩子（`WH_MOUSE_LL`）+ **UI Automation 零剪贴板优先取词**；回退 `Ctrl+C` 时通过 Win32 原生多格式快照完整保留剪贴板中的**图片（DIB/PNG）、资源管理器复制的文件（CF_HDROP）、HTML 与 RTF**（超过 32 MB 超大剪贴板内容自动跳过防误伤）；工具栏启用 `WS_EX_NOACTIVATE`，弹出不打断输入、不清除选区高亮；
- **macOS**：原生 `CGEventTap`（超时自动恢复 + 权限降级保护）+ `AXUIElement`（带 `AXBoundsForRange` 几何校验防 WebKit/Chromium 旧选区滞后）+ `acceptFirstMouse` 单击即触发 + `Accessory` 静默顶部托盘模式；
- **产品化打磨**：支持可视化**应用屏蔽黑名单**、**真实组合键录制器**、**系统深浅色实时跟随**、**编辑区一键原位替换**、**脱敏诊断报告一键复制**与**一键检查更新**。

---

## 🏗️ 系统工程架构

```text
┌──────────────────────────────────────────────────────────────────────────┐
│  任意桌面应用：划词 (UIA/AX)  │  独立输入 (Alt+Q)  │  4K 截图 (Alt+S)     │
└──────────────┬─────────────────────────┬──────────────────────┬──────────┘
               ▼                         ▼                      ▼
┌────────────────────────────┐  ┌────────────────────┐  ┌──────────────────┐
│ 非抢焦点悬浮条 (Toolbar)    │  │ 复用浮窗快速输入     │  │ 零压缩 BMP 叠加层 │
│ 翻译/解释/总结/搜索/润色/读  │  │ (0 额外 WebView)   │  │ (裁切即 destroy) │
└──────────────┬─────────────┘  └────────┬───────────┘  └────────┬─────────┘
               └─────────────────────────┼───────────────────────┘
                                         ▼
┌──────────────────────────────────────────────────────────────────────────┐
│                       Rust 异步 AI & 媒体调度中枢                         │
├──────────────────────────────────────────────────────────────────────────┤
│ • 通道 1（默认优先）：豆包 api5-normal-lq 纯 HTTP 零缓冲流式 + 64 条热词缓存 │
│ • 通道 2（原生语音）：ws-samantha.doubao.com 神经 TTS + 32 条音频缓存      │
│ • 通道 3（原生识图）：纯 HTTP 两步上传 + 同图 URI 复用多模态流式            │
│ • 通道 4（按需兜底）：风控时临时签名 WebView（闲置 90s 自动 destroy）       │
│ • 通道 5（免登录实验）：哔哩翻译 Index-Translate 原生流式直连               │
│ • 通道 6（开放兼容）：OpenAI 兼容 API（火山方舟 / DeepSeek / Ollama）       │
└────────────────────────────────────────┬─────────────────────────────────┘
                                         ▼
┌──────────────────────────────────────────────────────────────────────────┐
│  八方向缩放结果窗 · 自定义 Prompt · 词典卡片 · 神经朗读 · 多轮追问 · 生词本  │
└──────────────────────────────────────────────────────────────────────────┘
```

---

## 📂 仓库目录结构

```text
PickBar/
├── README.md                        # 项目文档
├── LICENSE                          # MIT 开源许可证
├── .github/workflows/
│   ├── ci.yml                       # Windows + macOS 双端自动构建与单测
│   └── release.yml                  # 打 Tag 自动发布 Win (.exe/.msi) & macOS (.dmg)
├── src/                             # React + TypeScript 极简前端 (~65 kB gzip)
│   ├── components/
│   │   └── ShortcutRecorder.tsx     # 真实组合键录制器
│   ├── lib/
│   │   ├── markdown.tsx             # 轻量流式 Markdown 渲染器
│   │   └── speech.ts                # 豆包云端 AAC 播放 + 离线系统语音回退
│   └── views/
│       ├── ToolbarView.tsx          # 非抢焦点悬浮划词栏（自定义排序 / 拖曳柄）
│       ├── ResultView.tsx           # 八方向拖拽缩放结果窗 / 独立查词 / 识图预览 / 历史抽屉
│       ├── CaptureView.tsx          # 全屏零闪屏框选截图层（Win GDI / macOS CGDisplay）
│       └── SettingsView.tsx         # 懒创建设置页（三引擎 / 自定义提示词 / 黑名单 / 生词本）
└── src-tauri/src/                   # Rust 原生核心引擎
    ├── lib.rs                       # Tauri 命令、pickbarcap 协议、快捷键与托盘调度
    ├── doubao.rs                    # 豆包零缓冲流式、哔哩翻译直连、OpenAI 流式与多模态识图
    ├── tts.rs                       # 豆包 WebSocket 原生神经语音引擎（支持语速调节）+ 缓存
    ├── autostart.rs                 # 零依赖原生开机自启（Win 注册表/StartupApproved & macOS LaunchAgent）
    ├── screenshot.rs                # Win 4K 零压缩 BMP / macOS CGDisplay 单屏去闪截屏
    ├── history.rs                   # 本地查词历史、星标生词本与 Anki TSV / MD 导出
    ├── diag.rs                      # 脱敏排障报告与 SemVer 更新检查
    ├── prompts.rs                   # 离线语种检测、词典卡片、原生能力与自定义 Prompt 渲染
    ├── windows.rs                   # 多屏 HiDPI 定位（可调弹出距离）、尺寸记忆防抖、macOS 原生拖拽与懒销毁
    └── selection/
        ├── windows.rs               # Win32 WH_MOUSE_LL + UIA + 全格式剪贴板快照
        └── macos.rs                 # macOS CGEventTap（自恢复）+ AXBounds 校验 + 自窗口识别
```

---

## 🚀 快速上手

### 1. 下载安装包（推荐）
前往 **[GitHub Releases](https://github.com/wmuj/PickBar/releases)** 下载对应平台预编译包：
- **Windows**：`PickBar_0.3.2_x64-setup.exe`（仅 `2.28 MB`，直接复用 Windows 10/11 自带 WebView2）
- **macOS**：`PickBar_0.3.2_aarch64.dmg`（Apple Silicon，`3.42 MB`）或 `PickBar_0.3.2_x64.dmg`（Intel，`3.60 MB`）
  > macOS 首次使用请在「系统设置 → 隐私与安全性 → 辅助功能」中勾选 **PickBar**；使用截图识图时请同时授权「录屏」权限。

### 2. 30 秒开箱使用
1. 启动 PickBar，静默驻留系统托盘（首次运行自动弹出设置页）。
2. 点击 **「扫码登录豆包」**，用手机豆包 / 飞书 App 直接在设置页内扫码（登录后临时登录页**立即销毁释放内存**）；也可切到 **「哔哩翻译（免登录）」** 零配置直接体验纯文本翻译。
3. 切到浏览器、PDF、Word、IDE 或任意应用，拖拽或双击选中文字即可体验逐字秒出翻译、云端真人发音、联网搜索与原位替换；需要时可按住工具栏左侧拖曳柄临时移开，或拖拽结果窗任意边缘自由调整大小。
4. 随时按 **`Alt+S`** 截图识图翻译 / OCR，或按 **`Alt+Q`** 弹出独立查词框；如需定制输出格式（如翻译附带句法分析与重点词汇），在设置页 **「自定义提示词（Prompt）」** 中配置即可。
5. 如偏好自有 API，可在设置页一键切换至「自定义 OpenAI API」并填入火山方舟 / DeepSeek / Ollama 地址。

### 3. 本地开发与从源码构建
前置环境：Node.js 22+、`pnpm 11`、Rust 1.89+（Windows 需 MSVC Build Tools；macOS 需 Xcode Command Line Tools）。

```bash
git clone https://github.com/wmuj/PickBar.git
cd PickBar

# 1. 安装前端依赖
pnpm install

# 2. 开发模式运行（热更新）
pnpm tauri dev

# 3. 运行类型检查与 Rust 单元测试
pnpm build
cd src-tauri && cargo test --no-fail-fast

# 4. 生产打包（产物位于 src-tauri/target/release/bundle/）
cd .. && pnpm tauri build
```

---

## ⌨️ 默认快捷键一览

所有快捷键均支持在设置页中点击**直接按下组合键录制**自定义：

| 快捷键 | 功能说明 |
| :---: | :--- |
| **划词自动弹出** | 在任意非黑名单应用中拖拽或双击文字自动浮现极简工具栏 |
| `Alt + D` | 手动触发当前选区取词（适用于部分不支持鼠标自动取词的特殊软件） |
| `Alt + S` | 4K 瞬冻全屏框选截图 → 豆包原生「识图翻译 / 提取文字 OCR / 解释内容」 |
| `Alt + Q` | 独立输入查词 / 翻译浮窗（无需划词，按 `Enter` 立即流式输出） |
| `Esc` | 立即关闭悬浮栏、结果窗或取消当前截图框选 |

---

## ❓ 常见问题 (FAQ)

### Q1：划词会不会把我剪贴板里刚复制的图片或文件弄丢？
不会。Windows 端优先使用零剪贴板的 **UI Automation** 读取选区；在 Chrome / PDF / Electron 等必须回退 `Ctrl+C` 的应用中，PickBar 会通过 Win32 原生 API 对剪贴板中的**文本、DIB/PNG 图片、资源管理器文件列表、HTML 与 RTF** 做完整快照并在毫秒内还原（遇到 >32 MB 超大图像时直接安全跳过）。

### Q2：关掉设置窗口后程序退出了吗？常驻占多少内存？
点击设置页右上角 `×` 会**真正销毁设置页 WebView2 进程释放内存**，但 PickBar 会继续静默驻留系统托盘（主进程私有内存约 **`8.2 MB`**）。如需彻底退出，点击设置页顶栏「退出」或右键托盘图标选择「退出轻划 PickBar」即可干净卸载全局钩子并退出，绝无残留进程。

### Q3：为什么我的部分软件（游戏 / Photoshop / 远程桌面）里不希望弹出划词条？
在设置页的 **「应用屏蔽黑名单」** 中直接点击常用预设或输入进程名（如 `Photoshop.exe`、`mstsc.exe`、`WeChat.exe`）即可屏蔽。

---

## 🤝 鸣谢与社区认可

本项目由 **[LINUX DO 社区](https://linux.do/)** 提供交流与开源推广支持，认可并践行「真诚、友善、团结、专业」的开源极客精神！

---

## ⚖️ 免责声明 (Disclaimer)

1. **开源协议**：本项目以 **[MIT License](./LICENSE)** 开源。
2. **非官方说明**：本项目为非官方开源效率工具与技术学习项目，与字节跳动、豆包、飞书、哔哩哔哩（Index-Translate）无任何隶属、授权或商业合作关系。
3. **本地隐私与合规**：豆包网页会话通道仅在用户本机登录并使用用户**本人账号**，不经由任何第三方中转服务器，不上传或收集任何划词文本、凭据或历史记录；请勿用于高并发自动化爬取或商业滥用，高稳定商业生产场景请切换至火山方舟官方 API。

---

<div align="center">
  <b>如果 轻划 · PickBar 帮你省下了几百 MB 后台内存、提升了日常阅读与查词效率，欢迎点一个 ⭐ Star 支持一下！</b>
</div>

---

## ⭐ Star History

<div align="center">
  <a href="https://www.star-history.com/#wmuj/PickBar&Date">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/svg?repos=wmuj/PickBar&type=Date&theme=dark" />
      <source media="(prefers-color-scheme: light)" srcset="https://api.star-history.com/svg?repos=wmuj/PickBar&type=Date" />
      <img alt="Star History Chart" src="https://api.star-history.com/svg?repos=wmuj/PickBar&type=Date" />
    </picture>
  </a>
</div>
