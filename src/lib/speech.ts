/**
 * Zero-bloat cross-platform TTS speech helper using native WebView2 / WKWebView SpeechSynthesis.
 * Automatically picks a natural voice matching Chinese / English / Japanese / Korean text.
 */

let currentUtterance: SpeechSynthesisUtterance | null = null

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

  // Prefer natural neural / online voices when available
  const preferred = matched.find((v) =>
    /xiaoxiao|yunxi|aria|jenny|natural|neural|tingting|samantha/i.test(v.name)
  )
  return preferred || matched[0]
}

export function stopSpeaking() {
  if (typeof window !== 'undefined' && window.speechSynthesis) {
    window.speechSynthesis.cancel()
  }
  currentUtterance = null
}

export function speakText(
  text: string,
  callbacks?: { onStart?: () => void; onEnd?: () => void }
): boolean {
  const cleaned = text.trim().replace(/[*#`>_~]/g, ' ')
  if (!cleaned || typeof window === 'undefined' || !window.speechSynthesis) {
    callbacks?.onEnd?.()
    return false
  }

  stopSpeaking()

  const lang = detectSpeechLang(cleaned)
  const utter = new SpeechSynthesisUtterance(cleaned.slice(0, 1500))
  utter.lang = lang
  utter.rate = lang.startsWith('en') ? 0.98 : 1.05
  const voice = pickBestVoice(lang)
  if (voice) utter.voice = voice

  utter.onstart = () => callbacks?.onStart?.()
  utter.onend = () => {
    if (currentUtterance === utter) currentUtterance = null
    callbacks?.onEnd?.()
  }
  utter.onerror = () => {
    if (currentUtterance === utter) currentUtterance = null
    callbacks?.onEnd?.()
  }

  currentUtterance = utter
  window.speechSynthesis.speak(utter)
  return true
}
