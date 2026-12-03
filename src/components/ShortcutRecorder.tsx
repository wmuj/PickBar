import { useEffect, useState } from 'react'
import { Keyboard, X } from 'lucide-react'

interface ShortcutRecorderProps {
  value: string
  onChange: (next: string) => void
  placeholder?: string
}

const MODIFIER_CODES = new Set([
  'ControlLeft',
  'ControlRight',
  'AltLeft',
  'AltRight',
  'ShiftLeft',
  'ShiftRight',
  'MetaLeft',
  'MetaRight'
])

function codeToTauriKey(code: string, key: string): string | null {
  if (MODIFIER_CODES.has(code)) return null
  if (/^Key[A-Z]$/.test(code)) return code.slice(3)
  if (/^Digit[0-9]$/.test(code)) return code.slice(5)
  if (/^F([1-9]|1[0-2])$/.test(code)) return code
  switch (code) {
    case 'Space':
      return 'Space'
    case 'Tab':
      return 'Tab'
    case 'Enter':
      return 'Enter'
    case 'ArrowUp':
      return 'Up'
    case 'ArrowDown':
      return 'Down'
    case 'ArrowLeft':
      return 'Left'
    case 'ArrowRight':
      return 'Right'
    case 'Minus':
      return '-'
    case 'Equal':
      return '='
    case 'BracketLeft':
      return '['
    case 'BracketRight':
      return ']'
    case 'Backquote':
      return '`'
    case 'Slash':
      return '/'
    case 'Backslash':
      return '\\'
    case 'Semicolon':
      return ';'
    case 'Quote':
      return "'"
    case 'Comma':
      return ','
    case 'Period':
      return '.'
    default:
      if (key.length === 1 && /[a-zA-Z0-9]/.test(key)) return key.toUpperCase()
      return null
  }
}

export function ShortcutRecorder({
  value,
  onChange,
  placeholder = '点击录制快捷键'
}: ShortcutRecorderProps) {
  const [recording, setRecording] = useState(false)

  useEffect(() => {
    if (!recording) return

    const onKeyDown = (e: KeyboardEvent) => {
      e.preventDefault()
      e.stopPropagation()

      if (e.key === 'Escape') {
        setRecording(false)
        return
      }
      if ((e.key === 'Backspace' || e.key === 'Delete') && !e.ctrlKey && !e.altKey && !e.shiftKey && !e.metaKey) {
        onChange('')
        setRecording(false)
        return
      }

      const mainKey = codeToTauriKey(e.code, e.key)
      if (!mainKey) return

      const mods: string[] = []
      if (e.ctrlKey) mods.push('Ctrl')
      if (e.altKey) mods.push('Alt')
      if (e.shiftKey) mods.push('Shift')
      if (e.metaKey) mods.push('Super')

      const isFnKey = /^F([1-9]|1[0-2])$/.test(mainKey)
      if (mods.length === 0 && !isFnKey) {
        // Ignore bare single-letter keys so user doesn't hijack normal typing
        return
      }

      const combo = [...mods, mainKey].join('+')
      onChange(combo)
      setRecording(false)
    }

    const onBlur = () => setRecording(false)
    window.addEventListener('keydown', onKeyDown, true)
    window.addEventListener('blur', onBlur)
    return () => {
      window.removeEventListener('keydown', onKeyDown, true)
      window.removeEventListener('blur', onBlur)
    }
  }, [recording, onChange])

  return (
    <div className="shortcut-recorder-wrap">
      <button
        type="button"
        className={`shortcut-recorder ${recording ? 'recording' : ''} ${!value ? 'empty' : ''}`}
        onClick={() => setRecording((r) => !r)}
        title="点击后直接按下想要的组合键（按 Esc 取消，Backspace 清除）"
      >
        <Keyboard size={12} />
        <span>{recording ? '请按组合键…' : value || placeholder}</span>
      </button>
      {value && !recording && (
        <button
          type="button"
          className="icon-btn"
          style={{ width: 22, height: 22 }}
          onClick={() => onChange('')}
          title="清除快捷键"
        >
          <X size={12} />
        </button>
      )}
    </div>
  )
}
