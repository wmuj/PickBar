import { useEffect, useRef, useState } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { getCurrentWindow } from '@tauri-apps/api/window'
type ResizeDirection = Parameters<ReturnType<typeof getCurrentWindow>['startResizeDragging']>[0]
import {
  Check,
  ChevronDown,
  ChevronUp,
  Clock,
  Copy,
  Image as ImageIcon,
  Loader2,
  Pin,
  QrCode,
  Replace,
  RotateCcw,
  ScanText,
  Send,
  Settings,
  ShieldAlert,
  Star,
  Volume2,
  VolumeX,
  X
} from 'lucide-react'
import { SimpleMarkdown } from '../lib/markdown'
import { speakText, stopSpeaking } from '../lib/speech'
import {
  HistoryItem,
  ResultOpenPayload,
  StreamEventPayload,
  TARGET_LANGUAGES,
  applyResolvedTheme
} from '../types'

const TEXT_TABS = [
  { id: 'translate', label: '翻译' },
  { id: 'explain', label: '解释' },
  { id: 'summarize', label: '总结' },
  { id: 'search', label: '搜索' },
  { id: 'polish', label: '润色' }
]

const VISION_TABS = [
  { id: 'ocr_translate', label: '识图翻译' },
  { id: 'ocr_extract', label: '提取文字' },
  { id: 'ocr_explain', label: '解释图片' }
]

const RESIZE_HANDLES: { dir: ResizeDirection; className: string }[] = [
  { dir: 'North', className: 'resize-handle resize-n' },
  { dir: 'South', className: 'resize-handle resize-s' },
  { dir: 'East', className: 'resize-handle resize-e' },
  { dir: 'West', className: 'resize-handle resize-w' },
  { dir: 'NorthWest', className: 'resize-handle resize-nw' },
  { dir: 'NorthEast', className: 'resize-handle resize-ne' },
  { dir: 'SouthWest', className: 'resize-handle resize-sw' },
  { dir: 'SouthEast', className: 'resize-handle resize-se' }
]

const CHANNEL_LABEL: Record<string, string> = {
  doubao_http: '豆包直连流式 · 0 后台浏览器',
  doubao_vision: '豆包原生识图 · 0 后台浏览器',
  doubao_webview: '豆包按需通道 · 闲置 90s 释放',
  bilibili: '哔哩翻译 · Index-Translate',
  cache: '本地热词缓存 · 0ms 秒出',
  history: '本地查词历史',
  openai: '自定义 OpenAI API',
  doubao: '豆包账号'
}

export function ResultView() {
  const [session, setSession] = useState<ResultOpenPayload | null>(null)
  const [inputDraft, setInputDraft] = useState('')
  const [content, setContent] = useState('')
  const [statusHint, setStatusHint] = useState('')
  const [streaming, setStreaming] = useState(false)
  const [channel, setChannel] = useState('')
  const [conversationId, setConversationId] = useState<string | null>(null)
  const [speakingTarget, setSpeakingTarget] = useState<'source' | 'result' | null>(null)
  const [speakingLoading, setSpeakingLoading] = useState<'source' | 'result' | null>(null)
  const [errorInfo, setErrorInfo] = useState<{ code: string; message: string } | null>(null)
  const [pinned, setPinned] = useState(false)
  const [sourceExpanded, setSourceExpanded] = useState(false)
  const [thumbExpanded, setThumbExpanded] = useState(false)
  const [copied, setCopied] = useState(false)
  const [followup, setFollowup] = useState('')

  // Inline quick history drawer
  const [historyOpen, setHistoryOpen] = useState(false)
  const [historyItems, setHistoryItems] = useState<HistoryItem[]>([])

  const activeReqRef = useRef<string>('')
  const bodyRef = useRef<HTMLDivElement>(null)
  const inputRef = useRef<HTMLTextAreaElement>(null)
  const historyOpenRef = useRef(false)
  const pinSeqRef = useRef(0)

  const handleResizeMouseDown = (dir: ResizeDirection) => (e: React.MouseEvent) => {
    if (e.button !== 0) return
    e.preventDefault()
    e.stopPropagation()
    void getCurrentWindow().startResizeDragging(dir)
  }

  const refreshHistory = async () => {
    const items = await invoke<HistoryItem[]>('list_history', { limit: 30 })
    setHistoryItems(items)
  }

  useEffect(() => {
    historyOpenRef.current = historyOpen
  }, [historyOpen])

  const closeResultWindow = () => {
    pinSeqRef.current += 1
    stopSpeaking()
    setSpeakingTarget(null)
    setSpeakingLoading(null)
    setPinned(false)
    void invoke('hide_result_window')
  }

  useEffect(() => {
    document.body.className = 'view-transparent'
    invoke<string>('get_effective_theme').then(applyResolvedTheme)

    const unTheme = listen<string>('theme:resolved', (ev) => applyResolvedTheme(ev.payload))
    const unOpen = listen<ResultOpenPayload>('result:open', (ev) => {
      activeReqRef.current = ev.payload.requestId
      stopSpeaking()
      setSpeakingTarget(null)
      setSpeakingLoading(null)
      pinSeqRef.current += 1
      setPinned(Boolean(ev.payload.pinned))
      setSession(ev.payload)
      setHistoryOpen(false)
      setContent('')
      setStatusHint('')
      setErrorInfo(null)
      setSourceExpanded(false)
      setThumbExpanded(false)
      setFollowup('')

      const isEmptyQuickInput = ev.payload.mode === 'input' && !ev.payload.text.trim()
      setStreaming(!isEmptyQuickInput)
      if (ev.payload.mode === 'input') {
        setInputDraft(ev.payload.text || '')
        if (isEmptyQuickInput) {
          setTimeout(() => inputRef.current?.focus(), 40)
        }
      }
    })

    const unPinned = listen<boolean>('result:pinned', (ev) => {
      pinSeqRef.current += 1
      setPinned(Boolean(ev.payload))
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
        if (p.conversationId) setConversationId(p.conversationId)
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
        if (historyOpenRef.current) {
          setHistoryOpen(false)
          return
        }
        closeResultWindow()
      }
    }
    window.addEventListener('keydown', onKey)

    return () => {
      unTheme.then((f) => f())
      unOpen.then((f) => f())
      unPinned.then((f) => f())
      unStream.then((f) => f())
      window.removeEventListener('keydown', onKey)
    }
  }, [])

  useEffect(() => {
    if (streaming && bodyRef.current) {
      bodyRef.current.scrollTop = bodyRef.current.scrollHeight
    }
  }, [content, streaming])

  const isVision = session?.mode === 'vision'
  const isInput = session?.mode === 'input'
  const tabs = isVision ? VISION_TABS : TEXT_TABS
  const showLangSelect = session?.action === 'translate' || session?.action === 'ocr_translate'

  const rerun = async (overrides?: {
    action?: string
    text?: string
    targetLang?: string
    followup?: string
    bypassCache?: boolean
  }) => {
    if (!session) return
    const nextAction = overrides?.action ?? session.action
    const nextLang = overrides?.targetLang ?? session.targetLang
    const isFollowup = Boolean(overrides?.followup)
    if (!isFollowup) {
      setConversationId(null)
    }

    if (session.mode === 'vision') {
      await invoke('rerun_vision_action', {
        action: nextAction,
        targetLang: nextLang,
        followup: overrides?.followup ?? null,
        conversationId: isFollowup ? conversationId : null
      })
      return
    }

    const queryText = (overrides?.text ?? (isInput ? inputDraft : session.text)).trim()
    if (!queryText) {
      setSession({ ...session, action: nextAction, targetLang: nextLang })
      inputRef.current?.focus()
      return
    }

    await invoke('trigger_toolbar_action', {
      req: {
        action: nextAction,
        text: queryText,
        targetLang: nextLang,
        followup: overrides?.followup,
        conversationId: isFollowup ? conversationId : null,
        bypassCache: overrides?.bypassCache ?? false,
        editable: session.editable,
        mode: isInput ? 'input' : 'text'
      }
    })
  }

  const toggleSpeak = (target: 'source' | 'result', text: string) => {
    if (!text.trim()) return
    if (speakingTarget === target || speakingLoading === target) {
      stopSpeaking()
      setSpeakingTarget(null)
      setSpeakingLoading(null)
      return
    }
    speakText(text, {
      onLoading: () => {
        setSpeakingTarget(null)
        setSpeakingLoading(target)
      },
      onStart: () => {
        setSpeakingLoading((prev) => (prev === target ? null : prev))
        setSpeakingTarget(target)
      },
      onEnd: () => {
        setSpeakingLoading((prev) => (prev === target ? null : prev))
        setSpeakingTarget((prev) => (prev === target ? null : prev))
      }
    })
  }

  const togglePin = async () => {
    const seq = ++pinSeqRef.current
    const next = !pinned
    setPinned(next)
    try {
      const saved = await invoke<boolean>('set_result_pinned', { pinned: next })
      if (pinSeqRef.current === seq) setPinned(Boolean(saved))
    } catch {
      if (pinSeqRef.current === seq) setPinned(!next)
    }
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

  const openHistoryDrawer = async () => {
    const next = !historyOpen
    setHistoryOpen(next)
    if (next) {
      await refreshHistory()
    }
  }

  const loadFromHistory = (item: HistoryItem) => {
    stopSpeaking()
    setSpeakingTarget(null)
    setSpeakingLoading(null)
    activeReqRef.current = `hist_${item.id}`
    setHistoryOpen(false)
    setStreaming(false)
    setErrorInfo(null)
    setChannel('history')
    setSession({
      requestId: `hist_${item.id}`,
      mode: 'text',
      action: item.action.startsWith('ocr_') ? 'translate' : item.action,
      text: item.sourceText,
      targetLang: item.targetLang || 'zh',
      editable: false,
      isWord: false,
      imageDataUrl: null
    })
    setContent(item.resultText)
  }

  const renderSpeakIcon = (target: 'source' | 'result', size: number) => {
    if (speakingLoading === target) return <Loader2 size={size} className="spin" />
    if (speakingTarget === target) return <VolumeX size={size} />
    return <Volume2 size={size} />
  }

  return (
    <div className="result-shell">
      <div className="result-card">
        {/* Draggable compact top bar */}
        <div className="result-header" data-tauri-drag-region>
          <div className="result-tabs">
            {tabs.map((t) => (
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
            {showLangSelect && session && (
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

            {isVision && (
              <button
                type="button"
                className="icon-btn"
                onClick={() => void invoke('start_screen_capture', { hideSettings: false })}
                title="重新框选截图"
              >
                <ScanText size={14} />
              </button>
            )}

            <button
              type="button"
              className={`icon-btn ${historyOpen ? 'active' : ''}`}
              onClick={() => void openHistoryDrawer()}
              title="最近查词历史与收藏"
            >
              <Clock size={14} />
            </button>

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
              onClick={closeResultWindow}
              title="关闭 (Esc)"
            >
              <X size={15} />
            </button>
          </div>
        </div>

        {/* Standalone Quick Input textarea (Alt+Q) */}
        {isInput && !historyOpen && (
          <div className="quick-input-wrap">
            <textarea
              ref={inputRef}
              className="quick-input-box"
              rows={2}
              placeholder="输入或粘贴中英文单词、段落… 按 Enter 立即翻译/解析，Shift+Enter 换行"
              value={inputDraft}
              onChange={(e) => setInputDraft(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === 'Enter' && !e.shiftKey) {
                  e.preventDefault()
                  void rerun({ text: inputDraft })
                }
              }}
            />
            <div className="quick-input-actions">
              {inputDraft.trim() && (
                <button
                  type="button"
                  className={`icon-btn ${speakingTarget === 'source' || speakingLoading === 'source' ? 'active' : ''}`}
                  onClick={() => toggleSpeak('source', inputDraft)}
                  title="豆包语音朗读输入内容"
                >
                  {renderSpeakIcon('source', 13)}
                </button>
              )}
              <button
                type="button"
                className="btn btn-primary btn-sm"
                disabled={!inputDraft.trim() || streaming}
                onClick={() => void rerun({ text: inputDraft })}
              >
                <Send size={12} />
                发送
              </button>
            </div>
          </div>
        )}

        {/* Vision thumbnail bar when in screenshot OCR mode */}
        {isVision && !historyOpen && session?.imageDataUrl && (
          <div className={`vision-thumb-strip ${thumbExpanded ? 'expanded' : ''}`}>
            <div className="vision-thumb-row" onClick={() => setThumbExpanded((v) => !v)}>
              <img src={session.imageDataUrl} alt="已框选截图" className="vision-thumb-img" />
              <span className="vision-thumb-label">
                <ImageIcon size={12} />
                {thumbExpanded ? '点击收起截图预览' : '已框选截图 · 点击展开大图'}
              </span>
              <span className="icon-btn" aria-hidden="true">
                {thumbExpanded ? <ChevronUp size={14} /> : <ChevronDown size={14} />}
              </span>
            </div>
            {thumbExpanded && (
              <div className="vision-thumb-large">
                <img src={session.imageDataUrl} alt="截图原图预览" />
              </div>
            )}
          </div>
        )}

        {/* Collapsible source text bar with inline Doubao neural TTS speaker */}
        {!isVision && !isInput && !historyOpen && session?.text && (
          <div className={`source-strip ${sourceExpanded ? 'expanded' : ''}`}>
            <span
              className="source-text"
              onClick={() => setSourceExpanded((v) => !v)}
              title="点击展开或折叠原文"
            >
              {session.text}
            </span>
            <div className="source-actions">
              <button
                type="button"
                className={`icon-btn ${speakingTarget === 'source' || speakingLoading === 'source' ? 'active' : ''}`}
                onClick={(e) => {
                  e.stopPropagation()
                  toggleSpeak('source', session.text)
                }}
                title={
                  speakingLoading === 'source'
                    ? '正在合成豆包语音…'
                    : speakingTarget === 'source'
                      ? '停止朗读'
                      : '豆包语音朗读原文 / 单词发音'
                }
              >
                {renderSpeakIcon('source', 14)}
              </button>
              {session.text.length > 34 && (
                <button
                  type="button"
                  className="icon-btn"
                  onClick={() => setSourceExpanded((v) => !v)}
                  title={sourceExpanded ? '折叠原文' : '展开原文'}
                >
                  {sourceExpanded ? <ChevronUp size={14} /> : <ChevronDown size={14} />}
                </button>
              )}
            </div>
          </div>
        )}

        {/* Main body OR inline recent history drawer */}
        <div className="result-body" ref={bodyRef}>
          {historyOpen ? (
            <div className="history-drawer">
              <div className="history-drawer-head">
                <span>最近查词与收藏（点击回看）</span>
                <button
                  type="button"
                  className="btn btn-sm"
                  onClick={() => void invoke('open_settings')}
                >
                  打开完整生词本
                </button>
              </div>
              {historyItems.length === 0 ? (
                <div className="empty-hint">暂无历史记录，划词或按 Alt+Q 查词后自动记录。</div>
              ) : (
                historyItems.map((it) => (
                  <div
                    key={it.id}
                    className="history-mini-item"
                    onClick={() => loadFromHistory(it)}
                  >
                    <div className="history-mini-main">
                      <div className="history-mini-src">{it.sourceText || '[截图识图]'}</div>
                      <div className="history-mini-res">{it.resultText}</div>
                    </div>
                    <button
                      type="button"
                      className={`icon-btn ${it.starred ? 'star-on' : ''}`}
                      onClick={(e) => {
                        e.stopPropagation()
                        void invoke('toggle_history_star', { id: it.id }).then(() => refreshHistory())
                      }}
                      title={it.starred ? '取消生词收藏' : '加入生词收藏'}
                    >
                      <Star size={13} fill={it.starred ? 'currentColor' : 'none'} />
                    </button>
                  </div>
                ))
              )}
            </div>
          ) : errorInfo ? (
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
                    onClick={() => {
                      void invoke('open_settings')
                      void invoke('start_inline_doubao_qr', { forceFresh: errorInfo.code === 'auth_expired' })
                    }}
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
          ) : streaming ? (
            <div className="loading-state">
              <Loader2 size={15} className="spin" />
              <span>{statusHint || (isVision ? '豆包正在识图解析…' : '正在思考…')}</span>
            </div>
          ) : (
            <div className="empty-hint">
              在上方输入任意单词或段落并按 <strong>Enter</strong>，即可流式翻译或解析（支持词典音标、多语种翻译与语音朗读）。
            </div>
          )}
        </div>

        {/* Footer with quick follow-up + channel badge + Doubao neural TTS + copy / replace */}
        <div className="result-footer">
          {!isInput && (
            <form className="followup-row" onSubmit={(e) => void handleFollowupSubmit(e)}>
              <input
                type="text"
                className="followup-input"
                placeholder={isVision ? '针对这张截图继续追问… (Enter)' : '针对这段内容追问一句… (Enter)'}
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
          )}

          <div className="footer-meta">
            <span className="channel-tag">
              <span className={channel === 'doubao_webview' ? 'dot-amber' : 'dot-green'} />
              {CHANNEL_LABEL[channel] || '轻划 PickBar'}
            </span>

            <div className="footer-btns">
              <button
                type="button"
                className={`icon-btn ${speakingTarget === 'result' || speakingLoading === 'result' ? 'active' : ''}`}
                onClick={() => toggleSpeak('result', content)}
                disabled={!content.trim()}
                title={
                  speakingLoading === 'result'
                    ? '正在合成豆包语音…'
                    : speakingTarget === 'result'
                      ? '停止朗读译文'
                      : '豆包语音朗读结果'
                }
              >
                {renderSpeakIcon('result', 13)}
              </button>
              <button
                type="button"
                className="btn btn-sm"
                onClick={() => void rerun({ bypassCache: true })}
                disabled={streaming || (isInput && !inputDraft.trim())}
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
              {!isVision && !isInput && session?.editable && (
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
      {RESIZE_HANDLES.map((h) => (
        <div
          key={h.dir}
          className={h.className}
          onMouseDown={handleResizeMouseDown(h.dir)}
          aria-hidden="true"
        />
      ))}
    </div>
  )
}
