export type BackendKind = 'doubao' | 'bilibili' | 'open_ai_compatible'
export type DoubaoTransport = 'auto' | 'pure_http_only' | 'on_demand_web_view'

export const BILIBILI_MODELS = [
  { id: 'Index-Translate-35B-A3B', label: 'Index-Translate-35B-A3B（预览 · 推荐）' },
  { id: 'index-mt-9b', label: 'Index-Translate-9B（均衡）' },
  { id: 'index-mt-2b', label: 'Index-Translate-2B（快速）' }
]

export interface OpenAiConfig {
  baseUrl: string
  apiKey: string
  model: string
}

export interface AppConfig {
  enabled: boolean
  backend: BackendKind
  doubaoTransport: DoubaoTransport
  bilibiliModel: string
  defaultTargetLang: string
  theme: 'system' | 'light' | 'dark'
  shortcut: string
  captureShortcut: string
  inputShortcut: string
  ttsVoice: string
  ttsRate?: number
  autoLaunch: boolean
  enabledActions: string[]
  toolbarOffset?: number
  excludedApps: string[]
  openai: OpenAiConfig
  customPrompts?: Record<string, string>
  resultWidth?: number | null
  resultHeight?: number | null
}

export interface HistoryItem {
  id: string
  createdAt: number
  mode: 'text' | 'input' | 'vision' | string
  action: string
  sourceText: string
  resultText: string
  targetLang: string
  starred: boolean
}

export interface UpdateCheckResult {
  currentVersion: string
  latestVersion: string
  hasUpdate: boolean
  releaseUrl: string
  notes: string
}

export interface ScreenCaptureSession {
  originX: number
  originY: number
  width: number
  height: number
  scale?: number
  menuInset?: number
  previewUrl: string
}

export interface DoubaoStatus {
  loggedIn: boolean
  cookieCount: number
  loginWindowOpen: boolean
  workerWindowAlive: boolean
  lastChannel: string
  updatedAt: number
}

export interface QrLoginEvent {
  stage: 'idle' | 'loading' | 'ready' | 'scanned' | 'expired' | 'captcha' | 'success' | 'error'
  dataUrl?: string | null
  hint: string
}

export interface SelectionPayload {
  text: string
  x: number
  y: number
  editable: boolean
  appName: string
}

export interface ResultOpenPayload {
  requestId: string
  mode?: 'text' | 'input' | 'vision'
  action: string
  text: string
  targetLang: string
  editable: boolean
  isWord: boolean
  imageDataUrl?: string | null
  pinned?: boolean
}

export interface StreamEventPayload {
  requestId: string
  kind: 'start' | 'delta' | 'done' | 'error' | 'status'
  text?: string | null
  channel?: string | null
  conversationId?: string | null
  errorCode?: string | null
  error?: string | null
}

export interface PlatformInfo {
  os: string
  arch: string
  accessibilityTrusted: boolean
  version: string
}

export interface ActionMeta {
  id: string
  label: string
  shortLabel: string
}

export interface CustomPromptActionMeta {
  id: string
  label: string
  placeholder: string
  presets: { name: string; prompt: string }[]
}

export const CUSTOM_PROMPT_ACTIONS: CustomPromptActionMeta[] = [
  {
    id: 'translate',
    label: '翻译',
    placeholder: '留空使用内置翻译提示词。例如：请翻译为{lang}，并附带简要句子结构分析和重点词汇：\n{text}',
    presets: [
      {
        name: '翻译 + 句法与重点词',
        prompt:
          '请将以下内容准确、自然地翻译为{lang}，并在译文下方补充：\n1. 句子结构简要分析（主干与从句/修饰关系）\n2. 2~4 个重点词汇或短语（附音标、词性与简明释义）\n\n{text}'
      },
      {
        name: '学术论文精翻',
        prompt: '请以专业学术论文风格将以下文本翻译为{lang}，保持术语准确严谨，只输出译文：\n{text}'
      }
    ]
  },
  {
    id: 'explain',
    label: '解释',
    placeholder: '留空使用内置解释提示词。支持 {text}（选中文本）与 {lang}（目标语言）',
    presets: [
      {
        name: '通俗类比 + 实例',
        prompt: '请用通俗易懂的语言解释以下内容，先一句话概括核心含义，再给一个贴近生活或工程实践的例子：\n{text}'
      }
    ]
  },
  {
    id: 'summarize',
    label: '总结',
    placeholder: '留空使用内置总结提示词。支持 {text}（选中文本）',
    presets: [
      {
        name: 'TL;DR + 三条结论',
        prompt: '请用一句话给出核心结论（TL;DR），再列出不超过 3 条关键要点：\n{text}'
      }
    ]
  },
  {
    id: 'search',
    label: '搜索',
    placeholder: '留空使用内置搜索提示词。支持 {text}（选中文本）',
    presets: [
      {
        name: '要点速查',
        prompt: '请围绕以下关键词给出清晰、客观、结构化的背景说明与最新关键事实：\n{text}'
      }
    ]
  },
  {
    id: 'polish',
    label: '润色',
    placeholder: '留空使用内置润色提示词。支持 {text}（选中文本）',
    presets: [
      {
        name: '职场邮件润色',
        prompt: '请在不改变原意的前提下，将以下文本润色得更加礼貌、专业、简洁，适合正式邮件沟通，只输出润色结果：\n{text}'
      }
    ]
  }
]

export const DEFAULT_ENABLED_ACTIONS: string[] = [
  'translate',
  'explain',
  'summarize',
  'search',
  'polish',
  'copy'
]

export const DEFAULT_TOOLBAR_OFFSET = 14
export const TOOLBAR_OFFSET_MIN = 4
export const TOOLBAR_OFFSET_MAX = 80

export function clampToolbarOffset(raw: number): number {
  if (!Number.isFinite(raw)) return DEFAULT_TOOLBAR_OFFSET
  return Math.max(TOOLBAR_OFFSET_MIN, Math.min(TOOLBAR_OFFSET_MAX, Math.round(raw)))
}

export const ALL_ACTIONS: ActionMeta[] = [
  { id: 'translate', label: '翻译', shortLabel: '翻译' },
  { id: 'explain', label: '解释', shortLabel: '解释' },
  { id: 'summarize', label: '总结', shortLabel: '总结' },
  { id: 'search', label: '搜索', shortLabel: '搜索' },
  { id: 'polish', label: '润色', shortLabel: '润色' },
  { id: 'speak', label: '朗读', shortLabel: '朗读' },
  { id: 'copy', label: '复制', shortLabel: '复制' }
]

export const TARGET_LANGUAGES = [
  { code: 'auto', label: '自动中英' },
  { code: 'zh', label: '简体中文' },
  { code: 'en', label: 'English' },
  { code: 'ja', label: '日本語' },
  { code: 'ko', label: '한국어' },
  { code: 'fr', label: 'Français' },
  { code: 'de', label: 'Deutsch' }
]

export const TTS_VOICES = [
  { id: 'auto', label: '智能中英（女声 · 推荐）' },
  { id: 'taozi', label: '豆包桃子（温柔女声）' },
  { id: 'shuangkuai', label: '豆包爽快（干练女声）' },
  { id: 'tianmei', label: '豆包甜美（清甜女声）' },
  { id: 'qingche', label: '豆包清澈（播音女声）' },
  { id: 'yangguang', label: '豆包阳光（清爽男声）' },
  { id: 'chenwen', label: '豆包沉稳（磁性男声）' },
  { id: 'en_male', label: '英文男声（Adam · 英文专用）' }
]

export function applyResolvedTheme(resolved: string) {
  const root = document.documentElement
  root.dataset.theme = resolved === 'dark' ? 'dark' : 'light'
}

export function applyTheme(theme: string) {
  if (theme === 'light' || theme === 'dark') {
    applyResolvedTheme(theme)
    return
  }
  const prefersDark = window.matchMedia?.('(prefers-color-scheme: dark)').matches
  applyResolvedTheme(prefersDark ? 'dark' : 'light')
}
