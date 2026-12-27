import { invoke } from '@tauri-apps/api/core'

/**
 * Doubao Native Neural TTS (wss://ws-samantha.doubao.com -> ADTS AAC) with instant LRU caching
 * and seamless offline WebView SpeechSynthesis fallback when not logged into Doubao.
 */

export const TTS_RATE_MIN = -50
export const TTS_RATE_MAX = 100

export function clampTtsRate(rate: number): number {
  if (!Number.isFinite(rate)) return 0
  return Math.max(TTS_RATE_MIN, Math.min(TTS_RATE_MAX, Math.round(rate)))
}

export function formatTtsRateLabel(rate: number): string {
  const clamped = clampTtsRate(rate)
  const multiplier = (1 + clamped / 100).toFixed(1)
  if (clamped === 0) return '1.0x（默认）'
  const sign = clamped > 0 ? '+' : ''
  return `${multiplier}x (${sign}${clamped}%)`
}

let currentUtterance: SpeechSynthesisUtterance | null = null
let currentAudio: HTMLAudioElement | null = null
let currentBlobUrl: string | null = null
let playSeq = 0

function detectSpeechLang(text: string): string {
  let cjk = 0
  let kana = 0
  let hangul = 0
  let latin = 0
  for (const ch of text) {
    const code = ch.charCodeAt(0)
    if (code >= 0x3040 && code <= 0x30ff) kana++
    else if (code >= 0xac00 && code <= 0xd7af) hangul++
    else if (code >= 0x4e00 && code <= 0x9fff) cjk++
    else if ((code >= 65 && code <= 90) || (code >= 97 && code <= 122)) latin++
  }
  if (kana > 0) return 'ja-JP'
  if (hangul > 0) return 'ko-KR'
  if (cjk * 2 >= latin && cjk > 0) return 'zh-CN'
  return 'en-US'
}

function pickBestVoice(lang: string): SpeechSynthesisVoice | null {
  const synth = window.speechSynthesis
  if (!synth) return null
  const voices = synth.getVoices()
  if (!voices.length) return null
  const prefix = lang.split('-')[0].toLowerCase()
  const matched = voices.filter((v) => v.lang.toLowerCase().startsWith(prefix))
  if (!matched.length) return null

  const preferred = matched.find((v) =>
    /xiaoxiao|yunxi|aria|jenny|natural|neural|tingting|samantha/i.test(v.name)
  )
  return preferred || matched[0]
}

function cleanupAudio() {
  if (currentAudio) {
    try {
      currentAudio.onplaying = null
      currentAudio.onended = null
      currentAudio.onerror = null
      currentAudio.pause()
      currentAudio.src = ''
    } catch {
      // ignore
    }
    currentAudio = null
  }
  if (currentBlobUrl) {
    URL.revokeObjectURL(currentBlobUrl)
    currentBlobUrl = null
  }
}

export function stopSpeaking() {
  playSeq++
  cleanupAudio()
  if (typeof window !== 'undefined' && window.speechSynthesis) {
    window.speechSynthesis.cancel()
  }
  currentUtterance = null
}

function fallbackSpeechSynthesis(
  cleaned: string,
  seq: number,
  ttsRate: number,
  callbacks?: { onStart?: () => void; onEnd?: () => void }
) {
  if (seq !== playSeq) return
  if (typeof window === 'undefined' || !window.speechSynthesis) {
    callbacks?.onEnd?.()
    return
  }
  const lang = detectSpeechLang(cleaned)
  const utter = new SpeechSynthesisUtterance(cleaned.slice(0, 1200))
  utter.lang = lang
  const baseRate = lang.startsWith('en') ? 0.98 : 1.05
  const multiplier = 1 + clampTtsRate(ttsRate) / 100
  utter.rate = Math.max(0.5, Math.min(2.1, Number((baseRate * multiplier).toFixed(2))))
  const voice = pickBestVoice(lang)
  if (voice) utter.voice = voice

  utter.onstart = () => {
    if (seq === playSeq) callbacks?.onStart?.()
  }
  utter.onend = () => {
    if (currentUtterance === utter) currentUtterance = null
    if (seq === playSeq) callbacks?.onEnd?.()
  }
  utter.onerror = () => {
    if (currentUtterance === utter) currentUtterance = null
    if (seq === playSeq) callbacks?.onEnd?.()
  }

  currentUtterance = utter
  window.speechSynthesis.speak(utter)
}

function base64ToBlobUrl(b64: string, mime: string): string {
  const binary = atob(b64)
  const bytes = new Uint8Array(binary.length)
  for (let i = 0; i < binary.length; i++) {
    bytes[i] = binary.charCodeAt(i)
  }
  return URL.createObjectURL(new Blob([bytes], { type: mime }))
}

export function speakText(
  text: string,
  callbacks?: { onLoading?: () => void; onStart?: () => void; onEnd?: () => void; rate?: number }
): boolean {
  const cleaned = text.trim().replace(/[*#`>_~]/g, ' ').replace(/\s+/g, ' ')
  if (!cleaned || typeof window === 'undefined') {
    callbacks?.onEnd?.()
    return false
  }

  stopSpeaking()
  const seq = playSeq
  const rateOverride = typeof callbacks?.rate === 'number' ? clampTtsRate(callbacks.rate) : undefined
  callbacks?.onLoading?.()

  const runFallback = () => {
    void (async () => {
      let effectiveRate = rateOverride
      if (effectiveRate === undefined) {
        try {
          const cfg = await invoke<{ ttsRate?: number }>('get_config')
          effectiveRate = clampTtsRate(cfg?.ttsRate ?? 0)
        } catch {
          effectiveRate = 0
        }
      }
      fallbackSpeechSynthesis(cleaned, seq, effectiveRate, callbacks)
    })()
  }

  void (async () => {
    try {
      const b64Aac = await invoke<string>('synthesize_speech', {
        text: cleaned,
        ...(rateOverride !== undefined ? { rate: rateOverride } : {})
      })
      if (seq !== playSeq) return

      const blobUrl = base64ToBlobUrl(b64Aac, 'audio/aac')
      const audio = new Audio(blobUrl)
      currentAudio = audio
      currentBlobUrl = blobUrl

      audio.onplaying = () => {
        if (seq === playSeq) callbacks?.onStart?.()
      }
      audio.onended = () => {
        if (currentAudio === audio) cleanupAudio()
        if (seq === playSeq) callbacks?.onEnd?.()
      }
      audio.onerror = () => {
        if (currentAudio === audio) cleanupAudio()
        runFallback()
      }

      await audio.play()
    } catch {
      cleanupAudio()
      runFallback()
    }
  })()

  return true
}
