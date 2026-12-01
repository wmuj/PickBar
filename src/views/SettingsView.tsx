import { useEffect, useState } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import {
  Activity,
  CheckCircle2,
  Cpu,
  ExternalLink,
  KeyRound,
  Loader2,
  LogOut,
  Power,
  QrCode,
  RefreshCw,
  ScanText,
  Sliders,
  Sparkles,
  Trash2,
  Volume2,
  X
} from 'lucide-react'
import { speakText } from '../lib/speech'
import {
  ALL_ACTIONS,
  AppConfig,
  DoubaoStatus,
  DoubaoTransport,
  PlatformInfo,
  QrLoginEvent,
  TARGET_LANGUAGES,
  TTS_VOICES,
  applyResolvedTheme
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

export function SettingsView() {
  const [config, setConfig] = useState<AppConfig | null>(null)
  const [doubao, setDoubao] = useState<DoubaoStatus | null>(null)
  const [platform, setPlatform] = useState<PlatformInfo | null>(null)
  const [probing, setProbing] = useState(false)
  const [probeResult, setProbeResult] = useState<{ ok: boolean; msg: string } | null>(null)
  const [savingMsg, setSavingMsg] = useState('')
  const [qrState, setQrState] = useState<QrLoginEvent>({ stage: 'idle', dataUrl: null, hint: '' })

  useEffect(() => {
    document.body.className = 'view-settings'

    invoke<AppConfig>('get_config').then(setConfig)
    invoke<string>('get_effective_theme').then(applyResolvedTheme)
    invoke<DoubaoStatus>('get_doubao_status').then(setDoubao)
    invoke<PlatformInfo>('get_platform_info').then(setPlatform)

    const unCfg = listen<AppConfig>('config:changed', (ev) => {
      setConfig(ev.payload)
    })
    const unTheme = listen<string>('theme:resolved', (ev) => {
      applyResolvedTheme(ev.payload)
    })
    const unDb = listen<DoubaoStatus>('doubao:status-changed', (ev) => {
      setDoubao(ev.payload)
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
      unQr.then((f) => f())
    }
  }, [])

  const patchConfig = async (next: AppConfig) => {
    setConfig(next)
    try {
      const saved = await invoke<AppConfig>('update_config', { next })
      setConfig(saved)
      setSavingMsg('已保存')
      setTimeout(() => setSavingMsg(''), 1200)
    } catch (err) {
      setSavingMsg(String(err))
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

  const handleProbe = async () => {
    setProbing(true)
    setProbeResult(null)
    try {
      const msg = await invoke<string>('test_doubao_connection')
      setProbeResult({ ok: true, msg })
    } catch (err) {
      setProbeResult({ ok: false, msg: String(err) })
    } finally {
      setProbing(false)
      invoke<DoubaoStatus>('get_doubao_status').then(setDoubao)
    }
  }

  const handleLogout = async () => {
    await invoke('logout_doubao_account')
    setProbeResult(null)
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
            <div className="brand-sub">超轻量跨平台 AI 划词工具栏 · 扫码即销毁，0 后台浏览器常驻</div>
          </div>
        </div>
        <div className="btn-row" style={{ alignItems: 'center' }}>
          {savingMsg && <span className="pill-badge ok">{savingMsg}</span>}
          <button
            type="button"
            className="btn btn-sm"
            onClick={() => void invoke('start_screen_capture', { hideSettings: true })}
            title={`立即框选屏幕识图翻译 / OCR (${config.captureShortcut || 'Alt+S'})`}
          >
            <ScanText size={13} />
            截图识图
          </button>
          <button
            type="button"
            className="btn btn-danger btn-sm"
            onClick={() => void invoke('quit_app')}
            title="彻底退出轻划 PickBar 后台进程"
          >
            <Power size={13} />
            退出程序
          </button>
        </div>
      </header>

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
          </div>

          <div className="segment">
            <button
              type="button"
              className={`segment-btn ${config.backend === 'doubao' ? 'active' : ''}`}
              onClick={() => void patchConfig({ ...config, backend: 'doubao' })}
            >
              豆包账号扫码（免 API Key）
            </button>
            <button
              type="button"
              className={`segment-btn ${config.backend === 'open_ai_compatible' ? 'active' : ''}`}
              onClick={() => void patchConfig({ ...config, backend: 'open_ai_compatible' })}
            >
              自定义 OpenAI 兼容 API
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
                    已捕获豆包登录凭据（{doubao.cookieCount} 项 Cookie）。登录窗口已自动销毁释放内存，划词默认走 Rust 纯 HTTP 直连，无需打开官方豆包客户端。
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

        {/* Section 2: Selection & Preferences */}
        <section className="card">
          <div className="card-title-row">
            <div className="card-title">
              <Sliders size={15} />
              划词与偏好
            </div>
          </div>

          <div className="field-row">
            <div>
              <div className="field-label">启用全局划词工具栏</div>
              <div className="field-desc">在任意应用中拖拽或双击选中文字，光标旁自动弹出工具栏</div>
            </div>
            <button
              type="button"
              className={`switch ${config.enabled ? 'on' : ''}`}
              onClick={() => void patchConfig({ ...config, enabled: !config.enabled })}
              aria-label="启用全局划词工具栏"
            />
          </div>

          <div className="field-row">
            <div>
              <div className="field-label">工具栏动作</div>
              <div className="field-desc">只留你高频使用的动作，保持悬浮条极简紧凑</div>
            </div>
            <div className="action-chips">
              {ALL_ACTIONS.map((a) => (
                <button
                  key={a.id}
                  type="button"
                  className={`chip ${config.enabledActions.includes(a.id) ? 'active' : ''}`}
                  onClick={() => toggleAction(a.id)}
                >
                  {a.label}
                </button>
              ))}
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
              <div className="field-label">手动触发快捷键</div>
              <div className="field-desc">部分特殊软件自动划词不便时，选中后按快捷键唤出</div>
            </div>
            <input
              type="text"
              className="text-input"
              style={{ width: 120, textAlign: 'center' }}
              value={config.shortcut}
              onChange={(e) => void patchConfig({ ...config, shortcut: e.target.value })}
            />
          </div>

          <div className="field-row">
            <div>
              <div className="field-label">截图识图 / OCR 快捷键</div>
              <div className="field-desc">全局任意界面按下即可框选图片文字，直连豆包多模态翻译与提取（0 后台常驻）</div>
            </div>
            <input
              type="text"
              className="text-input"
              style={{ width: 120, textAlign: 'center' }}
              value={config.captureShortcut || 'Alt+S'}
              onChange={(e) => void patchConfig({ ...config, captureShortcut: e.target.value })}
            />
          </div>

          <div className="field-row">
            <div>
              <div className="field-label">豆包语音朗读音色</div>
              <div className="field-desc">直连豆包云端神经语音（英文单词自动切原生英音，离线自动回退系统朗读）</div>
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
                      : '你好，这是轻划豆包原生语音试听，Pronunciation check.'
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
              <div className="field-label">界面外观</div>
              <div className="field-desc">支持跟随系统自动切换浅色 / 暗黑毛玻璃风格</div>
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
            <div>
              <div className="field-label">开机自动启动</div>
              <div className="field-desc">静默驻留系统托盘，开机即享划词</div>
            </div>
            <button
              type="button"
              className={`switch ${config.autoLaunch ? 'on' : ''}`}
              onClick={() => void patchConfig({ ...config, autoLaunch: !config.autoLaunch })}
              aria-label="开机自动启动"
            />
          </div>
        </section>

        <footer className="settings-footer">
          轻划 PickBar v{platform?.version || '0.1.0'} ({platform?.os || 'desktop'}/{platform?.arch || ''}) · MIT Open Source · 关闭本窗口将静默驻留托盘
        </footer>
      </main>
    </div>
  )
}
