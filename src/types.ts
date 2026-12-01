export type BackendKind = 'doubao' | 'open_ai_compatible'
export type DoubaoTransport = 'auto' | 'pure_http_only' | 'on_demand_web_view'

export interface OpenAiConfig {
  baseUrl: string
  apiKey: string
  model: string
}

export interface AppConfig {
  enabled: boolean
  backend: BackendKind
  doubaoTransport: DoubaoTransport
  defaultTargetLang: string
  theme: 'system' | 'light' | 'dark'
  shortcut: string
  autoLaunch: boolean
  enabledActions: string[]
  excludedApps: string[]
  openai: OpenAiConfig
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
  action: string
  text: string
  targetLang: string
  editable: boolean
  isWord: boolean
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
