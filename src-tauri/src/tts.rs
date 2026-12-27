use crate::config::DoubaoSession;
use crate::prompts::is_mostly_chinese;
use base64::Engine;
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::Duration;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::Message;
use url::Url;

const DOUBAO_TTS_WS: &str = "wss://ws-samantha.doubao.com/samantha/audio/tts";
const CHROME_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/136.0.0.0 Safari/537.36";

pub const DEFAULT_CN_SPEAKER: &str = "zh_female_taozi_conversation_v4_wvae_bigtts";
pub const DEFAULT_EN_SPEAKER: &str = "en_female_sarah_conversation_bigtts";
pub const TTS_RATE_MIN: i32 = -50;
pub const TTS_RATE_MAX: i32 = 100;

/// Clamp speech rate to Doubao TTS supported bounds (`-50` = 0.5x, `0` = 1.0x, `100` = 2.0x).
pub fn clamp_tts_rate(rate: i32) -> i32 {
    rate.clamp(TTS_RATE_MIN, TTS_RATE_MAX)
}

fn build_tts_cache_key(speaker: &str, speech_rate: i32, text: &str) -> String {
    format!("{}|{}|{}", speaker, clamp_tts_rate(speech_rate), text)
}

fn build_tts_ws_url(
    speaker: &str,
    lang: &str,
    speech_rate: i32,
    device_id: &str,
    web_id: &str,
) -> Result<Url, String> {
    let rate_str = clamp_tts_rate(speech_rate).to_string();
    Url::parse_with_params(
        DOUBAO_TTS_WS,
        &[
            ("speaker", speaker),
            ("format", "aac"),
            ("speech_rate", rate_str.as_str()),
            ("pitch", "0"),
            ("language", lang),
            ("aid", "497858"),
            ("version_code", "20800"),
            ("device_id", device_id),
            ("web_id", web_id),
        ],
    )
    .map_err(|e| format!("构造 TTS URL 失败: {}", e))
}

pub struct TtsCache {
    entries: Mutex<VecDeque<(String, String)>>,
}

impl TtsCache {
    pub fn new() -> Self {
        Self {
            entries: Mutex::new(VecDeque::with_capacity(32)),
        }
    }

    pub fn get(&self, key: &str) -> Option<String> {
        let g = self.entries.lock().unwrap();
        g.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone())
    }

    pub fn put(&self, key: String, b64: String) {
        let mut g = self.entries.lock().unwrap();
        if let Some(pos) = g.iter().position(|(k, _)| k == &key) {
            g.remove(pos);
        }
        if g.len() >= 32 {
            g.pop_front();
        }
        g.push_back((key, b64));
    }
}

pub fn pick_speaker_and_lang(text: &str, voice_pref: &str) -> (&'static str, &'static str) {
    let chinese = is_mostly_chinese(text);
    if !chinese {
        // Pure English words/sentences sound far more authentic with Doubao's native English neural speaker
        return match voice_pref {
            "en_male" => ("en_male_adam_conversation_bigtts", "en"),
            "yangguang" => ("zh_male_yangguang_conversation_v4_wvae_bigtts", "zh"),
            _ => (DEFAULT_EN_SPEAKER, "en"),
        };
    }

    match voice_pref {
        "shuangkuai" => ("zh_female_shuangkuai_emo_v3_wvae_bigtts", "zh"),
        "tianmei" => ("zh_female_tianmei_conversation_v4_wvae_bigtts", "zh"),
        "qingche" => ("zh_female_qingche_moon_bigtts", "zh"),
        "yangguang" => ("zh_male_yangguang_conversation_v4_wvae_bigtts", "zh"),
        "chenwen" => ("zh_male_chenwen_moon_bigtts", "zh"),
        _ => (DEFAULT_CN_SPEAKER, "zh"),
    }
}

/// Clean markdown markers and clamp length for snappy neural speech synthesis.
fn sanitize_for_tts(raw: &str) -> String {
    let mut cleaned = String::with_capacity(raw.len().min(600));
    for ch in raw.chars() {
        if matches!(ch, '*' | '#' | '`' | '>' | '~' | '_') {
            cleaned.push(' ');
        } else {
            cleaned.push(ch);
        }
        if cleaned.chars().count() >= 500 {
            break;
        }
    }
    cleaned.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Synthesize crisp ADTS AAC audio via Doubao's native WebSocket TTS endpoint (`ws-samantha.doubao.com`).
/// Returns a ready-to-play base64 AAC string (`data:audio/aac;base64,...` payload without prefix).
pub async fn synthesize_doubao_tts(
    session: &DoubaoSession,
    cache: &TtsCache,
    raw_text: &str,
    voice_pref: &str,
    speech_rate: i32,
) -> Result<String, String> {
    if !session.is_logged_in() {
        return Err("尚未登录豆包账号".to_string());
    }
    let text = sanitize_for_tts(raw_text);
    if text.is_empty() {
        return Err("朗读文本为空".to_string());
    }

    let rate = clamp_tts_rate(speech_rate);
    let (speaker, lang) = pick_speaker_and_lang(&text, voice_pref);
    let cache_key = build_tts_cache_key(speaker, rate, &text);
    if let Some(hit) = cache.get(&cache_key) {
        return Ok(hit);
    }

    let device_id = if session.device_id.is_empty() {
        "714003710229497"
    } else {
        session.device_id.as_str()
    };
    let web_id = if session.web_id.is_empty() {
        "7604137868021548590"
    } else {
        session.web_id.as_str()
    };

    let url = build_tts_ws_url(speaker, lang, rate, device_id, web_id)?;

    let mut req = url
        .as_str()
        .into_client_request()
        .map_err(|e| format!("构造 WS 请求失败: {}", e))?;
    let headers = req.headers_mut();
    headers.insert("Origin", HeaderValue::from_static("https://www.doubao.com"));
    headers.insert("User-Agent", HeaderValue::from_static(CHROME_UA));
    if let Ok(ck) = HeaderValue::from_str(&session.cookie_header()) {
        headers.insert("Cookie", ck);
    }

    let (mut ws, _) = tokio::time::timeout(
        Duration::from_secs(12),
        tokio_tungstenite::connect_async(req),
    )
    .await
    .map_err(|_| "连接豆包语音服务超时".to_string())?
    .map_err(|e| format!("连接豆包语音服务失败: {}", e))?;

    let text_msg = json!({ "event": "text", "text": text }).to_string();
    let finish_msg = json!({ "event": "finish" }).to_string();

    ws.send(Message::Text(text_msg.into()))
        .await
        .map_err(|e| format!("发送朗读文本失败: {}", e))?;
    ws.send(Message::Text(finish_msg.into()))
        .await
        .map_err(|e| format!("发送结束帧失败: {}", e))?;

    let mut audio_buf: Vec<u8> = Vec::with_capacity(24 * 1024);
    let read_fut = async {
        while let Some(frame_res) = ws.next().await {
            match frame_res {
                Ok(Message::Binary(bin)) => {
                    audio_buf.extend_from_slice(&bin);
                }
                Ok(Message::Text(txt)) => {
                    if let Ok(v) = serde_json::from_str::<Value>(&txt) {
                        let ev = v.get("event").and_then(Value::as_str).unwrap_or("");
                        if ev == "finish" {
                            break;
                        }
                        if ev == "error" {
                            let msg = v
                                .get("message")
                                .and_then(Value::as_str)
                                .unwrap_or("TTS 合成失败");
                            return Err(msg.to_string());
                        }
                    }
                }
                Ok(Message::Close(_)) => break,
                Err(e) => return Err(format!("语音流中断: {}", e)),
                _ => {}
            }
        }
        Ok(())
    };

    tokio::time::timeout(Duration::from_secs(18), read_fut)
        .await
        .map_err(|_| "豆包语音合成超时".to_string())??;

    let _ = ws.close(None).await;

    if audio_buf.is_empty() {
        return Err("豆包未返回有效语音数据".to_string());
    }

    let b64 = base64::engine::general_purpose::STANDARD.encode(&audio_buf);
    cache.put(cache_key, b64.clone());
    Ok(b64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_native_english_speaker_for_english_words() {
        let (spk, lang) = pick_speaker_and_lang("Translation", "auto");
        assert_eq!(spk, DEFAULT_EN_SPEAKER);
        assert_eq!(lang, "en");
    }

    #[test]
    fn picks_chinese_speaker_for_chinese_text() {
        let (spk, lang) = pick_speaker_and_lang("你好，轻划", "auto");
        assert_eq!(spk, DEFAULT_CN_SPEAKER);
        assert_eq!(lang, "zh");
    }

    #[test]
    fn clamps_tts_speech_rate_to_doubao_limits() {
        assert_eq!(clamp_tts_rate(-999), TTS_RATE_MIN);
        assert_eq!(clamp_tts_rate(-50), -50);
        assert_eq!(clamp_tts_rate(0), 0);
        assert_eq!(clamp_tts_rate(40), 40);
        assert_eq!(clamp_tts_rate(100), 100);
        assert_eq!(clamp_tts_rate(250), TTS_RATE_MAX);
    }

    #[test]
    fn includes_speech_rate_in_cache_key_and_ws_url() {
        let k_slow = build_tts_cache_key(DEFAULT_EN_SPEAKER, -30, "Hello world");
        let k_normal = build_tts_cache_key(DEFAULT_EN_SPEAKER, 0, "Hello world");
        assert_ne!(k_slow, k_normal);
        assert_eq!(
            build_tts_cache_key(DEFAULT_EN_SPEAKER, -200, "Hello world"),
            build_tts_cache_key(DEFAULT_EN_SPEAKER, -50, "Hello world")
        );

        let url = build_tts_ws_url(DEFAULT_EN_SPEAKER, "en", -30, "dev1", "web1").unwrap();
        let params: std::collections::HashMap<_, _> = url.query_pairs().into_owned().collect();
        assert_eq!(params.get("speech_rate").map(String::as_str), Some("-30"));

        let url_clamped = build_tts_ws_url(DEFAULT_EN_SPEAKER, "en", 180, "dev1", "web1").unwrap();
        let params_clamped: std::collections::HashMap<_, _> =
            url_clamped.query_pairs().into_owned().collect();
        assert_eq!(
            params_clamped.get("speech_rate").map(String::as_str),
            Some("100")
        );
    }
}
