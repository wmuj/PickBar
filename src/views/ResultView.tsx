import { useEffect, useRef, useState } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import {
  Check,
  ChevronDown,
  ChevronUp,
  Copy,
  Loader2,
  Pin,
  QrCode,
  Replace,
  RotateCcw,
  Send,
  Settings,
  ShieldAlert,
  X
} from 'lucide-react'
import { SimpleMarkdown } from '../lib/markdown'
import {
  AppConfig,
  ResultOpenPayload,
  StreamEventPayload,
  TARGET_LANGUAGES,
  applyTheme
} from '../types'

const RESULT_TABS = [
  { id: 'translate', label: '翻译' },
  { id: 'explain', label: '解释' },
  { id: 'summarize', label: '总结' },
  { id: 'polish', label: '润色' }
]

const CHANNEL_LABEL: Record<string, string> = {
  doubao_http: '豆包纯 HTTP · 0 后台浏览器',
  doubao_webview: '豆包按需通道 · 闲置 90s 释放',
  openai: '自定义 OpenAI API',
  doubao: '豆包账号'
}

export function ResultView() {
  const [session, setSession] = useState<ResultOpenPayload | null>(null)
  const [content, setContent] = useState('')
  const [statusHint, setStatusHint] = useState('')
  const [streaming, setStreaming] = useState(false)
  const [channel, setChannel] = useState('')
  const [errorInfo, setErrorInfo] = useState<{ code: string; message: string } | null>(null)
  const [pinned, setPinned] = useState(false)
  const [sourceExpanded, setSourceExpanded] = useState(false)
  const [copied, setCopied] = useState(false)
  const [followup, setFollowup] = useState('')

  const activeReqRef = useRef<string>('')
  const bodyRef = useRef<HTMLDivElement>(null)

  useEffect(() => {
    document.body.className = 'view-transparent'
    invoke<AppConfig>('get_config').then((cfg) => applyTheme(cfg.theme))

    const unCfg = listen<AppConfig>('config:changed', (ev) => applyTheme(ev.payload.theme))
    const unOpen = listen<ResultOpenPayload>('result:open', (ev) => {
      activeReqRef.current = ev.payload.requestId
      setSession(ev.payload)
      setContent('')
      setStatusHint('')
      setErrorInfo(null)
      setStreaming(true)
      setSourceExpanded(false)
      setFollowup('')
    })

    const unStream = listen<StreamEventPayload>('ai:stream', (ev) => {
      const p = ev.payload
      if (p.requestId !== activeReqRef.current) return

      if (p.channel) setChannel(p.channel)
      if (p.kind === 'start') {
        setStreaming(true)
        setErrorInfo(null)
      } else if (p.kind === 'status' && p.text) {
        setStatusHint(p.text)
      } else if (p.kind === 'delta' && p.text) {
        setStatusHint('')
        setContent((prev) => prev + p.text)
      } else if (p.kind === 'done') {
        setStreaming(false)
        setStatusHint('')
      } else if (p.kind === 'error') {
        setStreaming(false)
        setStatusHint('')
        setErrorInfo({
          code: p.errorCode || 'api_error',
          message: p.error || '请求失败'
        })
      }
    })

    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        void invoke('hide_result_window')
      }
    }
    window.addEventListener('keydown', onKey)

    return () => {
      unCfg.then((f) => f())
      unOpen.then((f) => f())
      unStream.then((f) => f())
      window.removeEventListener('keydown', onKey)
    }
  }, [])

  useEffect(() => {
    if (streaming && bodyRef.current) {
      bodyRef.current.scrollTop = bodyRef.current.scrollHeight
    }
  }, [content, streaming])

  const rerun = async (overrides?: { action?: string; targetLang?: string; followup?: string }) => {
    if (!session) return
    await invoke('trigger_toolbar_action', {
      req: {
        action: overrides?.action ?? session.action,
        text: session.text,
        targetLang: overrides?.targetLang ?? session.targetLang,
        followup: overrides?.followup,
        editable: session.editable
      }
    })
  }

  const togglePin = async () => {
    const next = !pinned
    setPinned(next)
    await invoke('set_result_pinned', { pinned: next })
  }

  const handleCopy = async () => {
    if (!content.trim()) return
    await invoke('copy_text', { text: content.trim() })
    setCopied(true)
    setTimeout(() => setCopied(false), 1400)
  }

  const handleReplace = async () => {
    if (!content.trim()) return
    await invoke('replace_selection_text', { text: content.trim() })
  }

  const handleFollowupSubmit = async (e: React.FormEvent) => {
    e.preventDefault()
    const q = followup.trim()
    if (!q || !session) return
    setFollowup('')
    await rerun({ followup: q })
  }

  return (
    <div className="result-shell">
      <div className="result-card">
        {/* Draggable compact top bar */}
        <div className="result-header" data-tauri-drag-region>
          <div className="result-tabs">
            {RESULT_TABS.map((t) => (
              <button
                key={t.id}
                type="button"
                className={`result-tab ${session?.action === t.id ? 'active' : ''}`}
                onClick={() => void rerun({ action: t.id })}
              >
                {t.label}
              </button>
            ))}
          </div>

          <div className="result-tools">
            {session?.action === 'translate' && (
              <select
                className="lang-select"
                value={session.targetLang}
                onChange={(e) => void rerun({ targetLang: e.target.value })}
                title="切换目标语言"
              >
                {TARGET_LANGUAGES.filter((l) => l.code !== 'auto').map((l) => (
                  <option key={l.code} value={l.code}>
                    {l.label}
                  </option>
                ))}
              </select>
            )}

            <button
              type="button"
              className={`icon-btn ${pinned ? 'active' : ''}`}
              onClick={() => void togglePin()}
              title={pinned ? '取消固定窗口' : '固定窗口（点击外部不关闭）'}
            >
              <Pin size={14} />
            </button>
            <button
              type="button"
              className="icon-btn"
              onClick={() => void invoke('hide_result_window')}
              title="关闭 (Esc)"
            >
              <X size={15} />
            </button>
          </div>
        </div>

        {/* Collapsible source text bar */}
        {session?.text && (
          <div
            className={`source-strip ${sourceExpanded ? 'expanded' : ''}`}
            onClick={() => setSourceExpanded((v) => !v)}
            title="点击展开或折叠原文"
          >
            <span className="source-text">{session.text}</span>
            {sourceExpanded ? <ChevronUp size={14} /> : <ChevronDown size={14} />}
          </div>
        )}

        {/* Main streaming output */}
        <div className="result-body" ref={bodyRef}>
          {errorInfo ? (
            <div
              className={`error-box ${
                errorInfo.code === 'not_logged_in' || errorInfo.code === 'auth_expired' ? 'auth' : ''
              }`}
            >
              <div>{errorInfo.message}</div>
              <div className="error-actions">
                {(errorInfo.code === 'not_logged_in' || errorInfo.code === 'auth_expired') && (
                  <button
                    type="button"
                    className="btn btn-primary btn-sm"
                    onClick={() => void invoke('open_doubao_login', { forceFresh: errorInfo.code === 'auth_expired' })}
                  >
                    <QrCode size={13} />
                    扫码登录豆包
                  </button>
                )}
                {errorInfo.code === 'risk_control' && (
                  <button
                    type="button"
                    className="btn btn-primary btn-sm"
                    onClick={() => void invoke('open_doubao_captcha')}
                  >
                    <ShieldAlert size={13} />
                    打开验证窗
                  </button>
                )}
                <button type="button" className="btn btn-sm" onClick={() => void rerun()}>
                  <RotateCcw size={12} />
                  重试
                </button>
                <button
                  type="button"
                  className="btn btn-sm"
                  onClick={() => void invoke('open_settings')}
                >
                  <Settings size={12} />
                  设置
                </button>
              </div>
            </div>
          ) : content ? (
            <div>
              <SimpleMarkdown content={content} />
              {streaming && <span className="streaming-dot" />}
            </div>
          ) : (
            <div className="loading-state">
              <Loader2 size={15} className="spin" />
              <span>{statusHint || '正在思考…'}</span>
            </div>
          )}
        </div>

        {/* Footer with quick follow-up + channel badge + copy / replace */}
        <div className="result-footer">
          <form className="followup-row" onSubmit={(e) => void handleFollowupSubmit(e)}>
            <input
              type="text"
              className="followup-input"
              placeholder="针对这段内容追问一句… (Enter)"
              value={followup}
              onChange={(e) => setFollowup(e.target.value)}
            />
            <button
              type="submit"
              className="icon-btn"
              disabled={!followup.trim() || streaming}
              title="发送追问"
            >
              <Send size={13} />
            </button>
          </form>

          <div className="footer-meta">
            <span className="channel-tag">
              <span className={channel === 'doubao_webview' ? 'dot-amber' : 'dot-green'} />
              {CHANNEL_LABEL[channel] || '轻划 PickBar'}
            </span>

            <div className="footer-btns">
              <button
                type="button"
                className="btn btn-sm"
                onClick={() => void rerun()}
                disabled={streaming}
                title="重新生成"
              >
                <RotateCcw size={12} />
                重试
              </button>
              <button
                type="button"
                className="btn btn-sm"
                onClick={() => void handleCopy()}
                disabled={!content.trim()}
              >
                {copied ? <Check size={12} /> : <Copy size={12} />}
                {copied ? '已复制' : '复制'}
              </button>
              {session?.editable && (
                <button
                  type="button"
                  className="btn btn-primary btn-sm"
                  onClick={() => void handleReplace()}
                  disabled={!content.trim() || streaming}
                  title="将结果直接替换到原输入框选区"
                >
                  <Replace size={12} />
                  原位替换
                </button>
              )}
            </div>
          </div>
        </div>
      </div>
    </div>
  )
}
