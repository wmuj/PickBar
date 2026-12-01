import { useEffect, useRef, useState } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { FileText, Languages, Lightbulb, X } from 'lucide-react'
import { ScreenCaptureSession } from '../types'

interface Rect {
  x: number
  y: number
  w: number
  h: number
}

export function CaptureView() {
  const [session, setSession] = useState<ScreenCaptureSession | null>(null)
  const [dragging, setDragging] = useState(false)
  const [rect, setRect] = useState<Rect | null>(null)
  const [submitting, setSubmitting] = useState(false)

  const startRef = useRef<{ x: number; y: number } | null>(null)
  const shownRef = useRef(false)

  const revealWindowOnce = () => {
    if (shownRef.current) return
    shownRef.current = true
    void invoke('show_capture_window')
  }

  useEffect(() => {
    document.body.className = 'view-capture'
    invoke<ScreenCaptureSession | null>('get_capture_session').then((sess) => {
      if (!sess) {
        void invoke('cancel_screen_capture')
        return
      }
      setSession(sess)
    })

    // Safety net: ensure overlay becomes visible even if img load fires early
    const fallbackTimer = setTimeout(revealWindowOnce, 220)

    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        e.preventDefault()
        void invoke('cancel_screen_capture')
      }
    }
    window.addEventListener('keydown', onKey)
    return () => {
      clearTimeout(fallbackTimer)
      window.removeEventListener('keydown', onKey)
    }
  }, [])

  const submitAction = async (action: 'ocr_translate' | 'ocr_extract' | 'ocr_explain') => {
    if (!session || !rect || rect.w < 8 || rect.h < 8 || submitting) return
    setSubmitting(true)
    const vw = Math.max(window.innerWidth, 1)
    const vh = Math.max(window.innerHeight, 1)
    const scaleX = session.width / vw
    const scaleY = session.height / vh

    const px = Math.max(0, Math.round(rect.x * scaleX))
    const py = Math.max(0, Math.round(rect.y * scaleY))
    const pw = Math.max(4, Math.round(rect.w * scaleX))
    const ph = Math.max(4, Math.round(rect.h * scaleY))
    const anchorX = session.originX + Math.round((rect.x + rect.w / 2) * scaleX)
    const anchorY = session.originY + Math.round((rect.y + rect.h) * scaleY)

    try {
      await invoke('submit_screen_capture', {
        x: px,
        y: py,
        width: pw,
        height: ph,
        action,
        anchorX,
        anchorY
      })
    } catch {
      void invoke('cancel_screen_capture')
    }
  }

  useEffect(() => {
    const onEnter = (e: KeyboardEvent) => {
      if (e.key === 'Enter' && rect && !dragging && rect.w >= 8 && rect.h >= 8) {
        e.preventDefault()
        void submitAction('ocr_translate')
      }
    }
    window.addEventListener('keydown', onEnter)
    return () => window.removeEventListener('keydown', onEnter)
  }, [rect, dragging, session, submitting])

  const handleMouseDown = (e: React.MouseEvent<HTMLDivElement>) => {
    if (e.button === 2) {
      e.preventDefault()
      void invoke('cancel_screen_capture')
      return
    }
    if (e.button !== 0) return
    if ((e.target as HTMLElement).closest('.capture-action-bar')) return

    startRef.current = { x: e.clientX, y: e.clientY }
    setDragging(true)
    setRect({ x: e.clientX, y: e.clientY, w: 0, h: 0 })
  }

  const handleMouseMove = (e: React.MouseEvent<HTMLDivElement>) => {
    if (!dragging || !startRef.current) return
    const sx = startRef.current.x
    const sy = startRef.current.y
    const x = Math.min(sx, e.clientX)
    const y = Math.min(sy, e.clientY)
    const w = Math.abs(e.clientX - sx)
    const h = Math.abs(e.clientY - sy)
    setRect({ x, y, w, h })
  }

  const handleMouseUp = () => {
    if (!dragging) return
    setDragging(false)
    if (rect && (rect.w < 8 || rect.h < 8)) {
      setRect(null)
    }
  }

  const hasSelection = Boolean(rect && rect.w >= 8 && rect.h >= 8)

  // Compute action bar position cleanly inside viewport
  let barLeft = 0
  let barTop = 0
  if (rect && hasSelection) {
    const barW = 308
    const barH = 42
    barLeft = Math.min(
      Math.max(12, rect.x + rect.w - barW),
      Math.max(12, window.innerWidth - barW - 12)
    )
    const belowY = rect.y + rect.h + 10
    barTop =
      belowY + barH < window.innerHeight - 12
        ? belowY
        : Math.max(12, rect.y - barH - 10)
  }

  return (
    <div
      className="capture-overlay"
      onMouseDown={handleMouseDown}
      onMouseMove={handleMouseMove}
      onMouseUp={handleMouseUp}
      onContextMenu={(e) => {
        e.preventDefault()
        void invoke('cancel_screen_capture')
      }}
    >
      {session && (
        <img
          src={session.previewDataUrl}
          alt=""
          className="capture-bg"
          draggable={false}
          onLoad={revealWindowOnce}
        />
      )}

      {!hasSelection && <div className="capture-dim-full" />}

      {!hasSelection && (
        <div className="capture-guide-pill">
          拖拽框选图片或文字区域 · 豆包原生识图翻译 / OCR · 右键或 Esc 取消
        </div>
      )}

      {rect && (rect.w > 1 || rect.h > 1) && (
        <div
          className="capture-marquee"
          style={{
            left: rect.x,
            top: rect.y,
            width: rect.w,
            height: rect.h
          }}
          onDoubleClick={() => void submitAction('ocr_translate')}
        >
          <div className="capture-size-badge">
            {Math.round(rect.w)} × {Math.round(rect.h)}
          </div>
        </div>
      )}

      {hasSelection && !dragging && (
        <div
          className="capture-action-bar"
          style={{ left: barLeft, top: barTop }}
          onMouseDown={(e) => e.stopPropagation()}
        >
          <button
            type="button"
            className="toolbar-btn featured"
            disabled={submitting}
            onClick={() => void submitAction('ocr_translate')}
            title="识别图中文字并翻译 (Enter)"
          >
            <Languages size={14} />
            <span>识图翻译</span>
          </button>
          <button
            type="button"
            className="toolbar-btn"
            disabled={submitting}
            onClick={() => void submitAction('ocr_extract')}
            title="精准提取图中全部文字 (OCR)"
          >
            <FileText size={14} />
            <span>提取文字</span>
          </button>
          <button
            type="button"
            className="toolbar-btn"
            disabled={submitting}
            onClick={() => void submitAction('ocr_explain')}
            title="解释图中内容、公式、代码或图表"
          >
            <Lightbulb size={14} />
            <span>解释内容</span>
          </button>
          <span className="toolbar-divider" />
          <button
            type="button"
            className="toolbar-close"
            onClick={() => void invoke('cancel_screen_capture')}
            title="取消 (Esc)"
          >
            <X size={14} />
          </button>
        </div>
      )}
    </div>
  )
}
