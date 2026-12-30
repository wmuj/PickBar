import { useEffect, useRef, useState } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import {
  Activity,
  BookMarked,
  CheckCircle2,
  ChevronLeft,
  ChevronRight,
  ClipboardCopy,
  Copy,
  Cpu,
  Download,
  ExternalLink,
  GripVertical,
  KeyRound,
  Keyboard,
  Loader2,
  LogOut,
  MessageSquareText,
  Plus,
  Power,
  QrCode,
  RefreshCw,
  ScanText,
  Search,
  ShieldBan,
  Sliders,
  Sparkles,
  Star,
  Stethoscope,
  Trash2,
  Volume2,
  X
} from 'lucide-react'
import { ShortcutRecorder } from '../components/ShortcutRecorder'
import {
  TTS_RATE_MAX,
  TTS_RATE_MIN,
  clampTtsRate,
  formatTtsRateLabel,
  speakText
} from '../lib/speech'
import {
  ALL_ACTIONS,
  AppConfig,
  BILIBILI_MODELS,
  CUSTOM_PROMPT_ACTIONS,
  DEFAULT_ENABLED_ACTIONS,
  DEFAULT_TOOLBAR_OFFSET,
  DoubaoStatus,
  DoubaoTransport,
  HistoryItem,
  PlatformInfo,
  QrLoginEvent,
  TARGET_LANGUAGES,
  TOOLBAR_OFFSET_MAX,
  TOOLBAR_OFFSET_MIN,
  TTS_VOICES,
  UpdateCheckResult,
  applyResolvedTheme,
  clampToolbarOffset
} from '../types'

const OPENAI_PRESETS = [
  {
    name: '火山方舟 (豆包 API)',
    baseUrl: 'https://ark.cn-beijing.volces.com/api/v3',
    model: 'doubao-seed-1-6-flash-250615'
  },
  {
    name: 'DeepSeek',
    baseUrl: 'https://api.deepseek.com/v1',
    model: 'deepseek-chat'
  },
  {
    name: 'OpenAI',
    baseUrl: 'https://api.openai.com/v1',
    model: 'gpt-4o-mini'
  },
  {
    name: '本地 Ollama',
    baseUrl: 'http://127.0.0.1:11434/v1',
    model: 'qwen2.5:7b'
  }
]

const COMMON_EXCLUDED_PRESETS = [
  'Photoshop.exe',
  'WindowsTerminal.exe',
  'mstsc.exe',
  'obs64.exe',
  'WeChat.exe',
  'League of Legends.exe'
]

export function SettingsView() {
  const [activeTab, setActiveTab] = useState<'general' | 'history'>('general')
  const [config, setConfig] = useState<AppConfig | null>(null)
  const [doubao, setDoubao] = useState<DoubaoStatus | null>(null)
  const [platform, setPlatform] = useState<PlatformInfo | null>(null)
  const [probing, setProbing] = useState(false)
  const [probeResult, setProbeResult] = useState<{ ok: boolean; msg: string } | null>(null)
  const probeSeqRef = useRef(0)
  const [savingMsg, setSavingMsg] = useState<{ ok: boolean; text: string } | null>(null)
  const [autoLaunchError, setAutoLaunchError] = useState('')
  const [qrState, setQrState] = useState<QrLoginEvent>({ stage: 'idle', dataUrl: null, hint: '' })

  // Custom prompts editor
  const [promptAction, setPromptAction] = useState<string>('translate')
  const [promptDraft, setPromptDraft] = useState<string>('')
  const [ttsRateDraft, setTtsRateDraft] = useState<number>(0)
  const ttsRateTimerRef = useRef<number | null>(null)
  const [toolbarOffsetDraft, setToolbarOffsetDraft] = useState<number>(DEFAULT_TOOLBAR_OFFSET)
  const toolbarOffsetTimerRef = useRef<number | null>(null)
  const [draggingActionId, setDraggingActionId] = useState<string | null>(null)
  const [dragOverActionId, setDragOverActionId] = useState<string | null>(null)
  const configRef = useRef<AppConfig | null>(null)
  configRef.current = config

  // Blacklist input
  const [newExcluded, setNewExcluded] = useState('')

  // Diagnostics & update check
  const [diagMsg, setDiagMsg] = useState('')
  const [checkingUpdate, setCheckingUpdate] = useState(false)

  // History & vocabulary state
  const [historyList, setHistoryList] = useState<HistoryItem[]>([])
  const [historyQuery, setHistoryQuery] = useState('')
  const [starredOnly, setStarredOnly] = useState(false)
  const [historyNotice, setHistoryNotice] = useState('')

  const loadHistory = async (q = historyQuery, onlyStar = starredOnly) => {
    const items = await invoke<HistoryItem[]>('list_history', {
      query: q || null,
      starredOnly: onlyStar,
      limit: 200
    })
    setHistoryList(items)
  }

  useEffect(() => {
    document.body.className = 'view-settings'

    invoke<AppConfig>('get_config').then(setConfig)
    invoke<string>('get_effective_theme').then(applyResolvedTheme)
    invoke<DoubaoStatus>('get_doubao_status').then(setDoubao)
    invoke<PlatformInfo>('get_platform_info').then(setPlatform)
    void loadHistory('', false)

    const unCfg = listen<AppConfig>('config:changed', (ev) => {
      setConfig(ev.payload)
    })
    const unTheme = listen<string>('theme:resolved', (ev) => {
      applyResolvedTheme(ev.payload)
    })
    const unDb = listen<DoubaoStatus>('doubao:status-changed', (ev) => {
      setDoubao(ev.payload)
    })
    const unHist = listen<number>('history:changed', () => {
      void loadHistory()
    })
    const unQr = listen<QrLoginEvent>('doubao:qr-update', (ev) => {
      setQrState(ev.payload)
      if (ev.payload.stage === 'success') {
        setProbeResult({ ok: true, msg: ev.payload.hint })
        setTimeout(() => {
          setQrState({ stage: 'idle', dataUrl: null, hint: '' })
        }, 1200)
      }
    })

    return () => {
      unCfg.then((f) => f())
      unTheme.then((f) => f())
      unDb.then((f) => f())
      unHist.then((f) => f())
      unQr.then((f) => f())
    }
  }, [])

  useEffect(() => {
    void loadHistory(historyQuery, starredOnly)
  }, [historyQuery, starredOnly])

  const patchConfig = async (next: AppConfig) => {
    const prev = config
    const autoLaunchChanged = Boolean(prev && prev.autoLaunch !== next.autoLaunch)
    if (autoLaunchChanged) setAutoLaunchError('')
    setConfig(next)
    try {
      const saved = await invoke<AppConfig>('update_config', { next })
      setConfig(saved)
      setSavingMsg({ ok: true, text: '已保存' })
      setTimeout(() => setSavingMsg((cur) => (cur?.ok ? null : cur)), 1200)
    } catch (err) {
      const msg = String(err)
      setSavingMsg({ ok: false, text: msg })
      setTimeout(() => setSavingMsg((cur) => (!cur?.ok && cur?.text === msg ? null : cur)), 4500)
      if (prev) setConfig(prev)
      if (autoLaunchChanged) setAutoLaunchError(msg)
    }
  }

  const toggleAction = (id: string) => {
    if (!config) return
    const exists = config.enabledActions.includes(id)
    if (exists && config.enabledActions.length <= 1) return
    const nextActions = exists
      ? config.enabledActions.filter((a) => a !== id)
      : [...config.enabledActions, id]
    void patchConfig({ ...config, enabledActions: nextActions })
  }

  const moveAction = (fromIndex: number, toIndex: number) => {
    if (!config) return
    const list = [...config.enabledActions]
    if (
      fromIndex < 0 ||
      toIndex < 0 ||
      fromIndex >= list.length ||
      toIndex >= list.length ||
      fromIndex === toIndex
    ) {
      return
    }
    const [moved] = list.splice(fromIndex, 1)
    list.splice(toIndex, 0, moved)
    void patchConfig({ ...config, enabledActions: list })
  }

  const reorderActionById = (sourceId: string, targetId: string) => {
    if (!config || sourceId === targetId) return
    const fromIndex = config.enabledActions.indexOf(sourceId)
    const toIndex = config.enabledActions.indexOf(targetId)
    if (fromIndex === -1 || toIndex === -1) return
    moveAction(fromIndex, toIndex)
  }

  const addExcludedApp = (rawName: string) => {
    if (!config) return
    const name = rawName.trim()
    if (!name) return
    if (config.excludedApps.some((x) => x.toLowerCase() === name.toLowerCase())) {
      setNewExcluded('')
      return
    }
    void patchConfig({ ...config, excludedApps: [...config.excludedApps, name] })
    setNewExcluded('')
  }

  const removeExcludedApp = (name: string) => {
    if (!config) return
    void patchConfig({
      ...config,
      excludedApps: config.excludedApps.filter((x) => x !== name)
    })
  }

  const currentSavedPrompt = config?.customPrompts?.[promptAction] ?? ''
  const currentSavedTtsRate = clampTtsRate(config?.ttsRate ?? 0)
  const currentSavedToolbarOffset = clampToolbarOffset(
    config?.toolbarOffset ?? DEFAULT_TOOLBAR_OFFSET
  )

  useEffect(() => {
    setPromptDraft(currentSavedPrompt)
  }, [promptAction, currentSavedPrompt])

  useEffect(() => {
    setTtsRateDraft(currentSavedTtsRate)
  }, [currentSavedTtsRate])

  useEffect(() => {
    setToolbarOffsetDraft(currentSavedToolbarOffset)
  }, [currentSavedToolbarOffset])

  useEffect(() => {
    return () => {
      if (ttsRateTimerRef.current !== null) {
        window.clearTimeout(ttsRateTimerRef.current)
      }
      if (toolbarOffsetTimerRef.current !== null) {
        window.clearTimeout(toolbarOffsetTimerRef.current)
      }
    }
  }, [])

  const commitToolbarOffset = (rawOffset: number) => {
    if (toolbarOffsetTimerRef.current !== null) {
      window.clearTimeout(toolbarOffsetTimerRef.current)
      toolbarOffsetTimerRef.current = null
    }
    const latest = configRef.current
    if (!latest) return
    const nextOffset = clampToolbarOffset(rawOffset)
    setToolbarOffsetDraft(nextOffset)
    if (nextOffset === clampToolbarOffset(latest.toolbarOffset ?? DEFAULT_TOOLBAR_OFFSET)) return
    void patchConfig({ ...latest, toolbarOffset: nextOffset })
  }

  const handleToolbarOffsetInput = (rawOffset: number) => {
    const nextOffset = clampToolbarOffset(rawOffset)
    setToolbarOffsetDraft(nextOffset)
    if (toolbarOffsetTimerRef.current !== null) {
      window.clearTimeout(toolbarOffsetTimerRef.current)
    }
    toolbarOffsetTimerRef.current = window.setTimeout(() => {
      toolbarOffsetTimerRef.current = null
      commitToolbarOffset(nextOffset)
    }, 240)
  }

  const commitTtsRate = (rawRate: number) => {
    if (ttsRateTimerRef.current !== null) {
      window.clearTimeout(ttsRateTimerRef.current)
      ttsRateTimerRef.current = null
    }
    const latest = configRef.current
    if (!latest) return
    const nextRate = clampTtsRate(rawRate)
    setTtsRateDraft(nextRate)
    if (nextRate === clampTtsRate(latest.ttsRate ?? 0)) return
    void patchConfig({ ...latest, ttsRate: nextRate })
  }

  const handleTtsRateInput = (rawRate: number) => {
    const nextRate = clampTtsRate(rawRate)
    setTtsRateDraft(nextRate)
    if (ttsRateTimerRef.current !== null) {
      window.clearTimeout(ttsRateTimerRef.current)
    }
    ttsRateTimerRef.current = window.setTimeout(() => {
      ttsRateTimerRef.current = null
      commitTtsRate(nextRate)
    }, 240)
  }

  const saveCustomPrompt = async (actionId: string, rawText: string) => {
    if (!config) return
    const trimmed = rawText.trim()
    const nextPrompts: Record<string, string> = { ...(config.customPrompts || {}) }
    if (trimmed) {
      nextPrompts[actionId] = trimmed
    } else {
      delete nextPrompts[actionId]
    }
    await patchConfig({ ...config, customPrompts: nextPrompts })
  }

  const switchBackend = (nextBackend: AppConfig['backend']) => {
    if (!config || config.backend === nextBackend) return
    probeSeqRef.current += 1
    setProbing(false)
    setProbeResult(null)
    if (nextBackend !== 'doubao' && qrState.stage !== 'idle') {
      setQrState({ stage: 'idle', dataUrl: null, hint: '' })
      void invoke('cancel_doubao_login')
    }
    void patchConfig({ ...config, backend: nextBackend })
  }

  const handleProbe = async () => {
    const seq = ++probeSeqRef.current
    setProbing(true)
    setProbeResult(null)
    try {
      const msg = await invoke<string>('test_doubao_connection')
      if (probeSeqRef.current === seq) setProbeResult({ ok: true, msg })
    } catch (err) {
      if (probeSeqRef.current === seq) setProbeResult({ ok: false, msg: String(err) })
    } finally {
      if (probeSeqRef.current === seq) {
        setProbing(false)
        invoke<DoubaoStatus>('get_doubao_status').then(setDoubao)
      }
    }
  }

  const handleProbeBilibili = async () => {
    const seq = ++probeSeqRef.current
    setProbing(true)
    setProbeResult(null)
    try {
      const msg = await invoke<string>('test_bilibili_connection', {
        model: config?.bilibiliModel || 'Index-Translate-35B-A3B'
      })
      if (probeSeqRef.current === seq) setProbeResult({ ok: true, msg })
    } catch (err) {
      if (probeSeqRef.current === seq) setProbeResult({ ok: false, msg: String(err) })
    } finally {
      if (probeSeqRef.current === seq) setProbing(false)
    }
  }

  const handleLogout = async () => {
    await invoke('logout_doubao_account')
    setProbeResult(null)
  }

  const handleCopyDiag = async () => {
    const report = await invoke<string>('get_diagnostic_report')
    await invoke('copy_text', { text: report })
    setDiagMsg('脱敏诊断报告已复制到剪贴板（不含 Cookie / Key / 原文）')
    setTimeout(() => setDiagMsg(''), 2800)
  }

  const handleCheckUpdate = async () => {
    setCheckingUpdate(true)
    setDiagMsg('')
    try {
      const res = await invoke<UpdateCheckResult>('check_for_updates', { repo: null })
      if (res.hasUpdate) {
        setDiagMsg(`发现新版本 ${res.latestVersion}（当前 v${res.currentVersion}）：${res.releaseUrl}`)
      } else {
        setDiagMsg(`当前已是最新版 v${res.currentVersion}。${res.notes || ''}`)
      }
    } catch (err) {
      setDiagMsg(String(err))
    } finally {
      setCheckingUpdate(false)
    }
  }

  const handleExport = async (format: 'anki_tsv' | 'markdown') => {
    try {
      await invoke<string>('export_history', { format, starredOnly })
      setHistoryNotice(
        format === 'anki_tsv'
          ? '已复制 Anki TSV 到剪贴板（可直接粘贴导入 Anki）'
          : '已复制 Markdown 笔记到剪贴板'
      )
      setTimeout(() => setHistoryNotice(''), 2400)
    } catch (err) {
      setHistoryNotice(String(err))
    }
  }

  if (!config) return null

  return (
    <div className="settings-page">
      <header className="settings-header">
        <div className="brand-row">
          <div className="brand-badge">
            <Sparkles size={18} />
          </div>
          <div>
            <div className="brand-title">轻划 · PickBar</div>
            <div className="brand-sub">超轻量跨平台 AI 划词 / 识图 / 查词 · 关闭设置即销毁释放内存</div>
          </div>
        </div>
        <div className="btn-row" style={{ alignItems: 'center' }}>
          {savingMsg && (
            <span
              className={`pill-badge ${savingMsg.ok ? 'ok' : 'err'}`}
              title={savingMsg.text}
            >
              {savingMsg.ok ? savingMsg.text : '保存失败'}
            </span>
          )}
          <button
            type="button"
            className="btn btn-sm"
            onClick={() => void invoke('open_quick_input')}
            title={`独立输入查词 (${config.inputShortcut || 'Alt+Q'})`}
          >
            <Keyboard size={13} />
            查词
          </button>
          <button
            type="button"
            className="btn btn-sm"
            onClick={() => void invoke('start_screen_capture', { hideSettings: true })}
            title={`立即框选屏幕识图翻译 / OCR (${config.captureShortcut || 'Alt+S'})`}
          >
            <ScanText size={13} />
            识图
          </button>
          <button
            type="button"
            className="btn btn-danger btn-sm"
            onClick={() => void invoke('quit_app')}
            title="彻底退出轻划 PickBar 后台进程"
          >
            <Power size={13} />
            退出
          </button>
        </div>
      </header>

      {/* Top navigation tabs */}
      <div className="settings-nav-bar">
        <button
          type="button"
          className={`settings-nav-btn ${activeTab === 'general' ? 'active' : ''}`}
          onClick={() => setActiveTab('general')}
        >
          <Sliders size={13} />
          偏好与引擎设置
        </button>
        <button
          type="button"
          className={`settings-nav-btn ${activeTab === 'history' ? 'active' : ''}`}
          onClick={() => setActiveTab('history')}
        >
          <BookMarked size={13} />
          历史与生词本 ({historyList.length})
        </button>
      </div>

      {activeTab === 'general' ? (
        <main className="settings-scroll">
          {platform?.os === 'macos' && !platform.accessibilityTrusted && (
            <div className="notice-banner">
              <strong>macOS 权限提示：</strong>请前往「系统设置 → 隐私与安全性 → 辅助功能」勾选{' '}
              <strong>PickBar</strong>，以启用全局自动划词取词。
            </div>
          )}

          {/* Section 1: AI Backend */}
          <section className="card">
            <div className="card-title-row">
              <div className="card-title">
                <Cpu size={15} />
                AI 引擎通道
              </div>
              {config.backend === 'doubao' && (
                <span className={`pill-badge ${doubao?.loggedIn ? 'ok' : 'warn'}`}>
                  {doubao?.loggedIn
                    ? doubao.workerWindowAlive
                      ? '已登录 · 按需通道热态'
                      : '已登录 · 0 后台浏览器'
                    : '未登录豆包'}
                </span>
              )}
              {config.backend === 'bilibili' && (
                <span className="pill-badge ok">免登录 · 实验性公共通道</span>
              )}
            </div>

            <div className="segment">
              <button
                type="button"
                className={`segment-btn ${config.backend === 'doubao' ? 'active' : ''}`}
                onClick={() => switchBackend('doubao')}
              >
                豆包扫码（免 Key）
              </button>
              <button
                type="button"
                className={`segment-btn ${config.backend === 'bilibili' ? 'active' : ''}`}
                onClick={() => switchBackend('bilibili')}
              >
                哔哩翻译（免登录）
              </button>
              <button
                type="button"
                className={`segment-btn ${config.backend === 'open_ai_compatible' ? 'active' : ''}`}
                onClick={() => switchBackend('open_ai_compatible')}
              >
                自定义 OpenAI API
              </button>
            </div>
            {config.backend === 'doubao' ? (
              <div className="doubao-box">
                <div className="status-line">
                  {doubao?.loggedIn ? (
                    <>
                      <CheckCircle2
                        size={13}
                        style={{ display: 'inline', verticalAlign: '-2px', color: 'var(--success)', marginRight: 5 }}
                      />
                      已捕获豆包登录凭据（{doubao.cookieCount} 项 Cookie）。划词、云端语音与截图识图均走 Rust 原生通道直连，0 后台浏览器常驻。
                    </>
                  ) : (
                    <>
                      点击下方按钮即可在当前页面直接展开豆包官方二维码扫码登录。登录成功后临时通道会<strong>立即自动销毁</strong>，平时不驻留任何浏览器进程。
                    </>
                  )}
                </div>

                <div className="btn-row">
                  <button
                    type="button"
                    className="btn btn-primary"
                    onClick={() => {
                      setProbeResult(null)
                      if (doubao?.loggedIn) {
                        void invoke('open_doubao_login', { forceFresh: false })
                      } else {
                        setQrState({ stage: 'loading', dataUrl: null, hint: '正在获取官方豆包二维码…' })
                        void invoke('start_inline_doubao_qr', { forceFresh: false })
                      }
                    }}
                  >
                    <QrCode size={14} />
                    {doubao?.loggedIn ? '打开豆包验证 / 刷新' : '扫码登录豆包'}
                  </button>

                  {!doubao?.loggedIn && qrState.stage === 'idle' && (
                    <button
                      type="button"
                      className="btn"
                      onClick={() => void invoke('open_doubao_login', { forceFresh: false })}
                    >
                      <ExternalLink size={13} />
                      网页 / 手机号登录
                    </button>
                  )}

                  {doubao?.loggedIn && (
                    <>
                      <button
                        type="button"
                        className="btn"
                        disabled={probing}
                        onClick={() => void handleProbe()}
                      >
                        <Activity size={14} />
                        {probing ? '测活中…' : '测活验证'}
                      </button>
                      {doubao.workerWindowAlive && (
                        <button
                          type="button"
                          className="btn"
                          onClick={() => void invoke('destroy_doubao_worker')}
                        >
                          <Trash2 size={14} />
                          立即释放通道内存
                        </button>
                      )}
                      <button
                        type="button"
                        className="btn btn-danger"
                        onClick={() => void handleLogout()}
                      >
                        <LogOut size={14} />
                        退出账号
                      </button>
                    </>
                  )}
                </div>

                {qrState.stage !== 'idle' && !doubao?.loggedIn && (
                  <div className="qr-inline-panel">
                    <div className="qr-frame">
                      {qrState.dataUrl ? (
                        <img src={qrState.dataUrl} alt="豆包扫码登录二维码" />
                      ) : (
                        <div className="qr-loading-placeholder">
                          <Loader2 size={22} className="spin" />
                          <span>加载二维码中…</span>
                        </div>
                      )}
                      {qrState.stage === 'scanned' && (
                        <div className="qr-scanned-mask">
                          <CheckCircle2 size={26} />
                          <span>已扫码，请确认</span>
                        </div>
                      )}
                    </div>

                    <div className="qr-side">
                      <div className="qr-title">使用豆包 / 飞书 App 扫码</div>
                      <div className={`qr-hint ${qrState.stage === 'scanned' || qrState.stage === 'success' ? 'ok' : ''}`}>
                        {qrState.hint || '请打开手机豆包或飞书 App 扫描左侧二维码'}
                      </div>
                      <div className="btn-row" style={{ marginTop: 4 }}>
                        <button
                          type="button"
                          className="btn btn-sm"
                          onClick={() => {
                            setQrState({ stage: 'loading', dataUrl: null, hint: '正在刷新二维码…' })
                            void invoke('start_inline_doubao_qr', { forceFresh: false })
                          }}
                        >
                          <RefreshCw size={12} />
                          刷新
                        </button>
                        <button
                          type="button"
                          className="btn btn-sm"
                          onClick={() => void invoke('reveal_doubao_login')}
                        >
                          <ExternalLink size={12} />
                          改用网页 / 手机号
                        </button>
                        <button
                          type="button"
                          className="btn btn-sm"
                          onClick={() => void invoke('cancel_doubao_login')}
                        >
                          <X size={12} />
                          取消
                        </button>
                      </div>
                    </div>
                  </div>
                )}

                {probeResult && (
                  <div className={`probe-msg ${probeResult.ok ? 'ok' : 'err'}`}>{probeResult.msg}</div>
                )}

                <div className="field-row" style={{ paddingBottom: 0, borderBottom: 'none' }}>
                  <div>
                    <div className="field-label">传输策略</div>
                    <div className="field-desc">智能模式平时 0 浏览器，遇风控才按需临时拉起并于 90s 后销毁</div>
                  </div>
                  <select
                    className="select-input"
                    value={config.doubaoTransport}
                    onChange={(e) =>
                      void patchConfig({
                        ...config,
                        doubaoTransport: e.target.value as DoubaoTransport
                      })
                    }
                  >
                    <option value="auto">智能（推荐）</option>
                    <option value="pure_http_only">仅纯 HTTP</option>
                    <option value="on_demand_web_view">按需内置通道</option>
                  </select>
                </div>
              </div>
            ) : config.backend === 'bilibili' ? (
              <div className="doubao-box">
                <div className="status-line">
                  <CheckCircle2
                    size={13}
                    style={{ display: 'inline', verticalAlign: '-2px', color: 'var(--success)', marginRight: 5 }}
                  />
                  B 站 Index 团队公开的免费翻译大模型（Index-Translate），<strong>无需登录、无需 API Key</strong>，走 Rust 原生流式直连。主打纯文本翻译（联网搜索/复杂问答建议用豆包或自定义通用模型）；实验性公共接口可能限流或调整，截图识图若已登录豆包会自动回落豆包识图。
                </div>

                <div className="field-row" style={{ paddingBottom: 0, borderBottom: 'none' }}>
                  <div>
                    <div className="field-label">翻译模型</div>
                    <div className="field-desc">35B 质量最高，9B 均衡，2B 响应最快</div>
                  </div>
                  <select
                    className="select-input"
                    value={config.bilibiliModel || 'Index-Translate-35B-A3B'}
                    onChange={(e) => {
                      probeSeqRef.current += 1
                      setProbing(false)
                      setProbeResult(null)
                      void patchConfig({
                        ...config,
                        bilibiliModel: e.target.value
                      })
                    }}
                  >
                    {BILIBILI_MODELS.map((m) => (
                      <option key={m.id} value={m.id}>
                        {m.label}
                      </option>
                    ))}
                  </select>
                </div>

                <div className="btn-row">
                  <button
                    type="button"
                    className="btn btn-sm"
                    disabled={probing}
                    onClick={() => void handleProbeBilibili()}
                  >
                    <Activity size={13} />
                    {probing ? '测试中…' : '测试连接'}
                  </button>
                </div>

                {probeResult && (
                  <div className={`probe-msg ${probeResult.ok ? 'ok' : 'err'}`}>{probeResult.msg}</div>
                )}
              </div>
            ) : (
              <div className="form-stack">
                <div className="action-chips">
                  {OPENAI_PRESETS.map((p) => (
                    <button
                      key={p.name}
                      type="button"
                      className={`chip ${config.openai.baseUrl === p.baseUrl ? 'active' : ''}`}
                      onClick={() =>
                        void patchConfig({
                          ...config,
                          openai: { ...config.openai, baseUrl: p.baseUrl, model: p.model }
                        })
                      }
                    >
                      {p.name}
                    </button>
                  ))}
                </div>
                <div className="form-item">
                  <label>Base URL</label>
                  <input
                    type="text"
                    className="text-input"
                    value={config.openai.baseUrl}
                    onChange={(e) =>
                      void patchConfig({
                        ...config,
                        openai: { ...config.openai, baseUrl: e.target.value }
                      })
                    }
                    placeholder="https://ark.cn-beijing.volces.com/api/v3"
                  />
                </div>
                <div className="form-item">
                  <label>
                    <KeyRound size={11} style={{ display: 'inline', marginRight: 4 }} />
                    API Key
                  </label>
                  <input
                    type="password"
                    className="text-input"
                    value={config.openai.apiKey}
                    onChange={(e) =>
                      void patchConfig({
                        ...config,
                        openai: { ...config.openai, apiKey: e.target.value }
                      })
                    }
                    placeholder="sk-..."
                  />
                </div>
                <div className="form-item">
                  <label>模型名称</label>
                  <input
                    type="text"
                    className="text-input"
                    value={config.openai.model}
                    onChange={(e) =>
                      void patchConfig({
                        ...config,
                        openai: { ...config.openai, model: e.target.value }
                      })
                    }
                    placeholder="doubao-seed-1-6-flash-250615"
                  />
                </div>
              </div>
            )}
          </section>

          {/* Section 2: Selection, Voice & Shortcuts */}
          <section className="card">
            <div className="card-title-row">
              <div className="card-title">
                <Sliders size={15} />
                划词、语音与快捷键
              </div>
            </div>

            <div className="field-row">
              <div>
                <div className="field-label">启用全局划词工具栏</div>
                <div className="field-desc">拖拽或双击选中文字自动弹出（全格式剪贴板保护，不冲掉图片与文件）</div>
              </div>
              <button
                type="button"
                className={`switch ${config.enabled ? 'on' : ''}`}
                onClick={() => void patchConfig({ ...config, enabled: !config.enabled })}
                aria-label="启用全局划词工具栏"
              />
            </div>

            {(() => {
              const actionById = new Map(ALL_ACTIONS.map((a) => [a.id, a]))
              const enabledMetas = config.enabledActions
                .map((id) => actionById.get(id))
                .filter((a): a is NonNullable<typeof a> => Boolean(a))
              const disabledMetas = ALL_ACTIONS.filter(
                (a) => !config.enabledActions.includes(a.id)
              )
              const isDefaultActions =
                config.enabledActions.length === DEFAULT_ENABLED_ACTIONS.length &&
                config.enabledActions.every((id, i) => id === DEFAULT_ENABLED_ACTIONS[i])
              return (
                <div className="field-block">
                  <div className="field-block-head">
                    <div>
                      <div className="field-label">工具栏动作与排序</div>
                      <div className="field-desc">
                        拖拽或点击箭头调整悬浮工具栏按钮顺序，排在首位将作为默认主按钮高亮
                      </div>
                    </div>
                    {!isDefaultActions && (
                      <button
                        type="button"
                        className="btn btn-sm"
                        onClick={() =>
                          void patchConfig({ ...config, enabledActions: [...DEFAULT_ENABLED_ACTIONS] })
                        }
                        title="恢复默认动作与顺序"
                      >
                        恢复默认
                      </button>
                    )}
                  </div>

                  <div className="sortable-chips">
                    {enabledMetas.map((a, idx) => (
                      <div
                        key={a.id}
                        className={`sortable-chip${draggingActionId === a.id ? ' is-dragging' : ''}${
                          dragOverActionId === a.id && draggingActionId !== a.id ? ' is-drop-target' : ''
                        }`}
                        draggable
                        onDragStart={(e) => {
                          setDraggingActionId(a.id)
                          e.dataTransfer.effectAllowed = 'move'
                          e.dataTransfer.setData('text/plain', a.id)
                        }}
                        onDragOver={(e) => {
                          e.preventDefault()
                          e.dataTransfer.dropEffect = 'move'
                          if (dragOverActionId !== a.id) setDragOverActionId(a.id)
                        }}
                        onDragLeave={() => {
                          if (dragOverActionId === a.id) setDragOverActionId(null)
                        }}
                        onDrop={(e) => {
                          e.preventDefault()
                          const sourceId =
                            draggingActionId || e.dataTransfer.getData('text/plain')
                          setDraggingActionId(null)
                          setDragOverActionId(null)
                          if (sourceId) reorderActionById(sourceId, a.id)
                        }}
                        onDragEnd={() => {
                          setDraggingActionId(null)
                          setDragOverActionId(null)
                        }}
                      >
                        <GripVertical size={11} className="sortable-grip" />
                        <span className="sortable-label">{a.label}</span>
                        <button
                          type="button"
                          className="sortable-btn"
                          disabled={idx === 0}
                          onClick={() => moveAction(idx, idx - 1)}
                          title="左移一位"
                          aria-label={`左移${a.label}`}
                        >
                          <ChevronLeft size={11} />
                        </button>
                        <button
                          type="button"
                          className="sortable-btn"
                          disabled={idx === enabledMetas.length - 1}
                          onClick={() => moveAction(idx, idx + 1)}
                          title="右移一位"
                          aria-label={`右移${a.label}`}
                        >
                          <ChevronRight size={11} />
                        </button>
                        <button
                          type="button"
                          className="sortable-btn sortable-remove"
                          disabled={enabledMetas.length <= 1}
                          onClick={() => toggleAction(a.id)}
                          title={enabledMetas.length <= 1 ? '至少保留 1 个动作' : `隐藏「${a.label}」`}
                          aria-label={`隐藏${a.label}`}
                        >
                          <X size={11} />
                        </button>
                      </div>
                    ))}
                  </div>

                  {disabledMetas.length > 0 && (
                    <div className="preset-row" style={{ marginTop: 8 }}>
                      <span className="preset-label">未启用动作：</span>
                      {disabledMetas.map((a) => (
                        <button
                          key={a.id}
                          type="button"
                          className="chip"
                          style={{ height: 24, fontSize: 11.5 }}
                          onClick={() => toggleAction(a.id)}
                          title={`添加到工具栏末尾：${a.label}`}
                        >
                          + {a.label}
                        </button>
                      ))}
                    </div>
                  )}
                </div>
              )
            })()}

            <div className="field-row">
              <div>
                <div className="field-label">划词工具栏弹出距离</div>
                <div className="field-desc">
                  自定义划词后悬浮工具栏与光标的垂直间距（调大可避免遮挡上方文字）
                </div>
              </div>
              <div className="rate-control">
                <input
                  type="range"
                  className="range-slider"
                  min={TOOLBAR_OFFSET_MIN}
                  max={TOOLBAR_OFFSET_MAX}
                  step={2}
                  value={toolbarOffsetDraft}
                  aria-label="划词工具栏弹出距离"
                  onChange={(e) => handleToolbarOffsetInput(Number(e.target.value))}
                  onPointerUp={(e) => commitToolbarOffset(Number(e.currentTarget.value))}
                  onKeyUp={(e) => commitToolbarOffset(Number(e.currentTarget.value))}
                  onBlur={(e) => commitToolbarOffset(Number(e.currentTarget.value))}
                />
                <span className="rate-badge">
                  {toolbarOffsetDraft === DEFAULT_TOOLBAR_OFFSET
                    ? `${toolbarOffsetDraft} px（默认）`
                    : `${toolbarOffsetDraft} px`}
                </span>
                {toolbarOffsetDraft !== DEFAULT_TOOLBAR_OFFSET && (
                  <button
                    type="button"
                    className="btn btn-sm"
                    onClick={() => commitToolbarOffset(DEFAULT_TOOLBAR_OFFSET)}
                    title={`恢复默认距离 (${DEFAULT_TOOLBAR_OFFSET} px)`}
                  >
                    重置
                  </button>
                )}
              </div>
            </div>

            <div className="field-row">
              <div>
                <div className="field-label">默认翻译目标语言</div>
                <div className="field-desc">「自动中英」会离线识别语种：中文→英文，外文→简体中文</div>
              </div>
              <select
                className="select-input"
                value={config.defaultTargetLang}
                onChange={(e) => void patchConfig({ ...config, defaultTargetLang: e.target.value })}
              >
                {TARGET_LANGUAGES.map((l) => (
                  <option key={l.code} value={l.code}>
                    {l.label}
                  </option>
                ))}
              </select>
            </div>

            <div className="field-row">
              <div>
                <div className="field-label">豆包语音朗读音色</div>
                <div className="field-desc">直连豆包云端神经语音（英文单词自动切原生英音，离线自动回退）</div>
              </div>
              <div style={{ display: 'flex', alignItems: 'center', gap: 6 }}>
                <select
                  className="select-input"
                  value={config.ttsVoice || 'auto'}
                  onChange={(e) => void patchConfig({ ...config, ttsVoice: e.target.value })}
                >
                  {TTS_VOICES.map((v) => (
                    <option key={v.id} value={v.id}>
                      {v.label}
                    </option>
                  ))}
                </select>
                <button
                  type="button"
                  className="btn btn-sm"
                  onClick={() =>
                    speakText(
                      config.ttsVoice === 'en_male'
                        ? 'PickBar native voice preview, crisp and natural.'
                        : '你好，这是轻划豆包原生语音试听，Pronunciation check.',
                      { rate: ttsRateDraft }
                    )
                  }
                  title="试听当前豆包神经语音音色"
                >
                  <Volume2 size={13} />
                  试听
                </button>
              </div>
            </div>

            <div className="field-row">
              <div>
                <div className="field-label">语音朗读语速</div>
                <div className="field-desc">调节豆包神经语音与离线系统朗读语速（长英文句子建议 0.7x ~ 0.9x）</div>
              </div>
              <div className="rate-control">
                <input
                  type="range"
                  className="range-slider"
                  min={TTS_RATE_MIN}
                  max={TTS_RATE_MAX}
                  step={10}
                  value={ttsRateDraft}
                  aria-label="语音朗读语速"
                  onChange={(e) => handleTtsRateInput(Number(e.target.value))}
                  onPointerUp={(e) => commitTtsRate(Number(e.currentTarget.value))}
                  onKeyUp={(e) => commitTtsRate(Number(e.currentTarget.value))}
                  onBlur={(e) => commitTtsRate(Number(e.currentTarget.value))}
                />
                <span className="rate-badge">{formatTtsRateLabel(ttsRateDraft)}</span>
                {ttsRateDraft !== 0 && (
                  <button
                    type="button"
                    className="btn btn-sm"
                    onClick={() => commitTtsRate(0)}
                    title="恢复默认语速 (1.0x)"
                  >
                    重置
                  </button>
                )}
                <button
                  type="button"
                  className="btn btn-sm"
                  onClick={() =>
                    speakText(
                      'Adjusting the speech rate makes full English sentences much easier to follow.',
                      { rate: ttsRateDraft }
                    )
                  }
                  title="以当前语速试听英文长句"
                >
                  <Volume2 size={13} />
                  试听
                </button>
              </div>
            </div>

            <div className="field-row">
              <div>
                <div className="field-label">手动划词快捷键</div>
                <div className="field-desc">点击录制组合键；特殊软件不便自动划词时选中后按下唤出</div>
              </div>
              <ShortcutRecorder
                value={config.shortcut}
                onChange={(val) => void patchConfig({ ...config, shortcut: val })}
              />
            </div>

            <div className="field-row">
              <div>
                <div className="field-label">截图识图 / OCR 快捷键</div>
                <div className="field-desc">全局瞬冻屏幕框选图片文字，直连豆包多模态翻译与 OCR 提取</div>
              </div>
              <ShortcutRecorder
                value={config.captureShortcut}
                placeholder="点击录制（默认 Alt+S）"
                onChange={(val) => void patchConfig({ ...config, captureShortcut: val })}
              />
            </div>

            <div className="field-row">
              <div>
                <div className="field-label">独立输入查词快捷键</div>
                <div className="field-desc">无需划词，任意界面按下直接打字翻译、查词典或联网搜索</div>
              </div>
              <ShortcutRecorder
                value={config.inputShortcut}
                placeholder="点击录制（默认 Alt+Q）"
                onChange={(val) => void patchConfig({ ...config, inputShortcut: val })}
              />
            </div>

            <div className="field-row">
              <div>
                <div className="field-label">界面外观</div>
                <div className="field-desc">实时跟随系统深浅色自动切换毛玻璃风格</div>
              </div>
              <select
                className="select-input"
                value={config.theme}
                onChange={(e) =>
                  void patchConfig({
                    ...config,
                    theme: e.target.value as AppConfig['theme']
                  })
                }
              >
                <option value="system">跟随系统</option>
                <option value="light">浅色</option>
                <option value="dark">深色</option>
              </select>
            </div>

            <div className="field-row">
              <div style={{ flex: 1, minWidth: 0 }}>
                <div className="field-label">开机自动启动</div>
                <div className="field-desc">静默驻留系统托盘，开机即享划词</div>
                {autoLaunchError && (
                  <div className="field-error" role="alert">
                    {autoLaunchError}
                  </div>
                )}
              </div>
              <button
                type="button"
                className={`switch ${config.autoLaunch ? 'on' : ''}`}
                onClick={() => void patchConfig({ ...config, autoLaunch: !config.autoLaunch })}
                aria-label="开机自动启动"
              />
            </div>
          </section>

          {/* Section 3: Custom Prompts */}
          {(() => {
            const customMap = config.customPrompts || {}
            const activeMeta =
              CUSTOM_PROMPT_ACTIONS.find((a) => a.id === promptAction) || CUSTOM_PROMPT_ACTIONS[0]
            const customCount = Object.values(customMap).filter((v) => v && v.trim()).length
            const isDirty = promptDraft.trim() !== (customMap[activeMeta.id] ?? '').trim()
            return (
              <section className="card">
                <div className="card-title-row">
                  <div className="card-title">
                    <MessageSquareText size={15} />
                    自定义提示词（Prompt）
                  </div>
                  <span className={`pill-badge ${customCount > 0 ? 'ok' : 'neutral'}`}>
                    {customCount > 0 ? `已自定义 ${customCount} 项` : '使用内置默认'}
                  </span>
                </div>
                <div className="field-desc" style={{ marginBottom: 10 }}>
                  按动作自定义 AI 提示词，支持 <code>{'{text}'}</code>（选中文本，未写时自动附在末尾）与{' '}
                  <code>{'{lang}'}</code>（目标语言）。留空即恢复内置默认；配置自定义提示词后，豆包会自动切换为自定义指令模式。
                </div>

                <div className="action-chips" style={{ marginBottom: 10 }}>
                  {CUSTOM_PROMPT_ACTIONS.map((a) => {
                    const hasCustom = Boolean(customMap[a.id]?.trim())
                    return (
                      <button
                        key={a.id}
                        type="button"
                        className={`chip ${promptAction === a.id ? 'active' : ''}`}
                        onClick={() => setPromptAction(a.id)}
                      >
                        {a.label}
                        {hasCustom && <span className="chip-dot" title="已配置自定义提示词" />}
                      </button>
                    )
                  })}
                </div>

                <textarea
                  className="prompt-textarea"
                  rows={4}
                  value={promptDraft}
                  placeholder={activeMeta.placeholder}
                  onChange={(e) => setPromptDraft(e.target.value)}
                />

                <div className="preset-row" style={{ marginTop: 8 }}>
                  <span className="preset-label">快捷模板：</span>
                  {activeMeta.presets.map((preset) => (
                    <button
                      key={preset.name}
                      type="button"
                      className="chip"
                      style={{ height: 23, fontSize: 11 }}
                      onClick={() => {
                        setPromptDraft(preset.prompt)
                        void saveCustomPrompt(activeMeta.id, preset.prompt)
                      }}
                    >
                      {preset.name}
                    </button>
                  ))}
                </div>

                <div className="btn-row" style={{ marginTop: 10 }}>
                  <button
                    type="button"
                    className="btn btn-primary btn-sm"
                    disabled={!isDirty}
                    onClick={() => void saveCustomPrompt(activeMeta.id, promptDraft)}
                  >
                    保存提示词
                  </button>
                  <button
                    type="button"
                    className="btn btn-sm"
                    disabled={!customMap[activeMeta.id]?.trim() && !promptDraft.trim()}
                    onClick={() => {
                      setPromptDraft('')
                      void saveCustomPrompt(activeMeta.id, '')
                    }}
                  >
                    恢复默认
                  </button>
                </div>
              </section>
            )
          })()}

          {/* Section 4: App Blacklist */}
          <section className="card">
            <div className="card-title-row">
              <div className="card-title">
                <ShieldBan size={15} />
                应用屏蔽黑名单
              </div>
              <span className="pill-badge neutral">{config.excludedApps.length} 项</span>
            </div>
            <div className="field-desc" style={{ marginBottom: 10 }}>
              在以下进程（密码管理器、游戏、绘图软件、远程桌面等）内划选文字时不会自动弹出工具栏。
            </div>

            <div className="blacklist-tags">
              {config.excludedApps.map((appName) => (
                <span key={appName} className="tag-pill">
                  <span>{appName}</span>
                  <button
                    type="button"
                    className="tag-remove"
                    onClick={() => removeExcludedApp(appName)}
                    title={`移出黑名单: ${appName}`}
                  >
                    <X size={11} />
                  </button>
                </span>
              ))}
            </div>

            <form
              className="blacklist-add-row"
              onSubmit={(e) => {
                e.preventDefault()
                addExcludedApp(newExcluded)
              }}
            >
              <input
                type="text"
                className="text-input"
                style={{ flex: 1 }}
                placeholder="输入进程名，如 Photoshop.exe / Code.exe / WeChat"
                value={newExcluded}
                onChange={(e) => setNewExcluded(e.target.value)}
              />
              <button type="submit" className="btn btn-sm" disabled={!newExcluded.trim()}>
                <Plus size={12} />
                添加
              </button>
            </form>

            <div className="preset-row">
              <span className="preset-label">常用快速屏蔽：</span>
              {COMMON_EXCLUDED_PRESETS.filter(
                (p) => !config.excludedApps.some((x) => x.toLowerCase() === p.toLowerCase())
              ).map((preset) => (
                <button
                  key={preset}
                  type="button"
                  className="chip"
                  style={{ height: 23, fontSize: 11 }}
                  onClick={() => addExcludedApp(preset)}
                >
                  + {preset}
                </button>
              ))}
            </div>
          </section>

          {/* Section 4: Diagnostics & Updates */}
          <section className="card">
            <div className="card-title-row">
              <div className="card-title">
                <Stethoscope size={15} />
                诊断与版本
              </div>
              <span className="pill-badge neutral">v{platform?.version || '0.3.1'}</span>
            </div>
            <div className="btn-row">
              <button type="button" className="btn btn-sm" onClick={() => void handleCopyDiag()}>
                <ClipboardCopy size={12} />
                复制脱敏诊断报告
              </button>
              <button
                type="button"
                className="btn btn-sm"
                disabled={checkingUpdate}
                onClick={() => void handleCheckUpdate()}
              >
                <Download size={12} />
                {checkingUpdate ? '检查中…' : '检查更新'}
              </button>
            </div>
            {diagMsg && <div className="probe-msg ok" style={{ marginTop: 8 }}>{diagMsg}</div>}
          </section>

          <footer className="settings-footer">
            轻划 PickBar v{platform?.version || '0.3.1'} ({platform?.os || 'desktop'}/{platform?.arch || ''}) · MIT Open Source · 关闭本窗口立即销毁释放内存
          </footer>
        </main>
      ) : (
        <main className="settings-scroll">
          <section className="card">
            <div className="history-toolbar">
              <div className="history-search-box">
                <Search size={13} />
                <input
                  type="text"
                  placeholder="搜索查过的单词、句子或译文…"
                  value={historyQuery}
                  onChange={(e) => setHistoryQuery(e.target.value)}
                />
              </div>
              <button
                type="button"
                className={`chip ${starredOnly ? 'active' : ''}`}
                onClick={() => setStarredOnly((v) => !v)}
              >
                <Star size={11} style={{ display: 'inline', marginRight: 3, verticalAlign: '-1px' }} />
                仅看生词收藏
              </button>
            </div>

            <div className="btn-row" style={{ marginTop: 10 }}>
              <button
                type="button"
                className="btn btn-sm"
                onClick={() => void handleExport('anki_tsv')}
              >
                <Download size={12} />
                导出 Anki (TSV)
              </button>
              <button
                type="button"
                className="btn btn-sm"
                onClick={() => void handleExport('markdown')}
              >
                <Copy size={12} />
                导出 Markdown
              </button>
              <button
                type="button"
                className="btn btn-danger btn-sm"
                onClick={() => void invoke('clear_history', { includeStarred: false }).then(() => loadHistory())}
                title="清空未收藏的普通历史，星标生词完整保留"
              >
                <Trash2 size={12} />
                清空非收藏
              </button>
            </div>

            {historyNotice && (
              <div className="probe-msg ok" style={{ marginTop: 8 }}>{historyNotice}</div>
            )}
          </section>

          <div className="history-list">
            {historyList.length === 0 ? (
              <div className="card empty-hint">
                {starredOnly
                  ? '还没有星标收藏的生词，点击任意记录右侧的 ★ 即可收藏。'
                  : '暂无查词记录。划词、按 Alt+Q 独立查词或按 Alt+S 截图识图后会自动记录在这里。'}
              </div>
            ) : (
              historyList.map((item) => (
                <div key={item.id} className="history-card">
                  <div className="history-card-head">
                    <span className="history-src">{item.sourceText || '[截图识图]'}</span>
                    <div className="history-card-actions">
                      {item.sourceText && item.sourceText !== '[截图识图]' && (
                        <button
                          type="button"
                          className="icon-btn"
                          onClick={() => speakText(item.sourceText)}
                          title="豆包神经语音朗读"
                        >
                          <Volume2 size={13} />
                        </button>
                      )}
                      <button
                        type="button"
                        className={`icon-btn ${item.starred ? 'star-on' : ''}`}
                        onClick={() =>
                          void invoke('toggle_history_star', { id: item.id }).then(() => loadHistory())
                        }
                        title={item.starred ? '取消收藏' : '加入生词本'}
                      >
                        <Star size={13} fill={item.starred ? 'currentColor' : 'none'} />
                      </button>
                      <button
                        type="button"
                        className="icon-btn"
                        onClick={() => void invoke('copy_text', { text: item.resultText })}
                        title="复制译文"
                      >
                        <Copy size={13} />
                      </button>
                      <button
                        type="button"
                        className="icon-btn"
                        onClick={() =>
                          void invoke('delete_history_item', { id: item.id }).then(() => loadHistory())
                        }
                        title="删除"
                      >
                        <Trash2 size={13} />
                      </button>
                    </div>
                  </div>
                  <div className="history-res">{item.resultText}</div>
                </div>
              ))
            )}
          </div>
        </main>
      )}
    </div>
  )
}
