use serde_json::{json, Value};
use uuid::Uuid;

/// Offline fast detection: does the text contain primarily CJK characters?
pub fn is_mostly_chinese(text: &str) -> bool {
    let mut cjk = 0usize;
    let mut latin = 0usize;
    for ch in text.chars() {
        if ('\u{4E00}'..='\u{9FFF}').contains(&ch) || ('\u{3400}'..='\u{4DBF}').contains(&ch) {
            cjk += 1;
        } else if ch.is_ascii_alphabetic() {
            latin += 1;
        }
    }
    if cjk == 0 {
        return false;
    }
    cjk * 2 >= latin
}

/// Checks whether the selected text is a single English word (triggers compact dictionary card).
pub fn is_single_english_word(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed.len() > 38 {
        return false;
    }
    let mut has_alpha = false;
    for ch in trimmed.chars() {
        if ch.is_ascii_alphabetic() {
            has_alpha = true;
        } else if ch == '-' || ch == '\'' {
            continue;
        } else {
            return false;
        }
    }
    has_alpha
}

pub fn resolve_target_language(text: &str, requested: Option<&str>, default_target: &str) -> String {
    let raw = requested
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(default_target);
    if raw == "auto" {
        if is_mostly_chinese(text) {
            "en".to_string()
        } else {
            "zh".to_string()
        }
    } else {
        raw.to_string()
    }
}

pub fn target_language_label(code: &str) -> &'static str {
    match code {
        "zh" => "中文（简体）",
        "zh-TW" => "中文（繁体）",
        "en" => "英文",
        "ja" => "日文",
        "ko" => "韩文",
        "fr" => "法文",
        "de" => "德文",
        "es" => "西班牙文",
        _ => "中文（简体）",
    }
}

pub struct BuiltPrompt {
    pub system: String,
    pub user: String,
    /// When true on Doubao, also attaches the captured native `chat_ability` hint.
    pub ability_type: Option<i32>,
    pub ability_param: Option<String>,
    pub reference_text: Option<String>,
}

/// Build clean, direct, zero-chatter prompts for PickBar actions.
pub fn build_action_prompt(
    action: &str,
    text: &str,
    target_lang: &str,
    followup: Option<&str>,
) -> BuiltPrompt {
    let trimmed = text.trim();

    if let Some(q) = followup.map(str::trim).filter(|s| !s.is_empty()) {
        return BuiltPrompt {
            system: "你是轻划 AI 助手，回答简洁、准确、重点清晰。".to_string(),
            user: format!("针对以下文本：\n「{}」\n\n用户追问：{}", trimmed, q),
            ability_type: None,
            ability_param: None,
            reference_text: None,
        };
    }

    match action {
        "translate" => {
            let lang_name = target_language_label(target_lang);
            if target_lang == "zh" && is_single_english_word(trimmed) {
                BuiltPrompt {
                    system: "你是专业双语词典助手，输出结构紧凑、准确，不写多余客套。".to_string(),
                    user: format!(
                        "请给出英文单词「{}」的简明中文词典卡片，严格按以下 Markdown 结构输出（不要多余开场白）：\n\
**{}** `/音标/`\n\
- **词性.** 核心中文释义（1~3条最常用义项）\n\
- **常见搭配**：2个高频短语及简译\n\
- **例句**：1句简短地道英文例句 + 中文译文",
                        trimmed, trimmed
                    ),
                    ability_type: Some(101),
                    ability_param: Some(
                        json!({
                            "scene_id": 20,
                            "language": "zh",
                            "text": trimmed,
                            "target_language": "zh",
                            "translate_service": "1",
                            "web_content": trimmed
                        })
                        .to_string(),
                    ),
                    reference_text: Some(trimmed.to_string()),
                }
            } else {
                BuiltPrompt {
                    system: format!(
                        "你是专业翻译引擎。请将用户文本准确、自然地翻译为{}。只输出译文结果本身，不要解释、不要寒暄、不要加引号。",
                        lang_name
                    ),
                    user: format!("翻译为{}：\n{}", lang_name, trimmed),
                    ability_type: Some(101),
                    ability_param: Some(
                        json!({
                            "scene_id": 20,
                            "language": target_lang,
                            "text": trimmed,
                            "target_language": target_lang,
                            "translate_service": "1",
                            "web_content": trimmed
                        })
                        .to_string(),
                    ),
                    reference_text: Some(trimmed.to_string()),
                }
            }
        }
        "explain" => BuiltPrompt {
            system: "你是精准高效的知识解释助手。用清晰通俗的中文解释概念、术语、代码或句子的核心含义，条目简明，避免啰嗦。".to_string(),
            user: format!("请简明解释以下内容的核心含义与背景：\n{}", trimmed),
            ability_type: Some(103),
            ability_param: Some(
                json!({
                    "scene_id": 20,
                    "text": trimmed,
                    "web_content": trimmed
                })
                .to_string(),
            ),
            reference_text: Some(trimmed.to_string()),
        },
        "summarize" => BuiltPrompt {
            system: "你是精炼的文本总结助手。用 2~5 条简短要点提炼核心信息，保留关键结论与数据，不废话。".to_string(),
            user: format!("请提炼以下内容的核心要点：\n{}", trimmed),
            ability_type: Some(107),
            ability_param: Some(
                json!({
                    "scene_id": 20,
                    "template_key": "reference_text_summary",
                    "text": trimmed,
                    "web_content": trimmed
                })
                .to_string(),
            ),
            reference_text: Some(trimmed.to_string()),
        },
        "polish" => BuiltPrompt {
            system: "你是文字润色助手。在不改变原意的前提下，让表达更自然、流畅、专业、简洁。保持原语言，只输出润色后的文本本身，不要附带说明。".to_string(),
            user: format!("请润色以下文本（直接给出润色结果）：\n{}", trimmed),
            ability_type: None,
            ability_param: None,
            reference_text: None,
        },
        _ => BuiltPrompt {
            system: "你是简洁高效的 AI 划词助手。".to_string(),
            user: trimmed.to_string(),
            ability_type: None,
            ability_param: None,
            reference_text: None,
        },
    }
}

/// Build the Doubao `/chat/completion` JSON body.
/// Uses the official captured block layout while disabling deep thinking for fast first-token latency.
pub fn build_doubao_completion_payload(
    prompt: &BuiltPrompt,
    bot_id: &str,
    fp: &str,
    use_native_ability: bool,
) -> Value {
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    let now_sec = now_ms / 1000;

    let mut content_blocks: Vec<Value> = Vec::new();
    let mut chat_ability = json!({});

    if use_native_ability {
        if let (Some(ab_type), Some(ab_param), Some(ref_text)) = (
            prompt.ability_type,
            prompt.ability_param.as_ref(),
            prompt.reference_text.as_ref(),
        ) {
            content_blocks.push(json!({
                "block_type": 10056,
                "content": {
                    "reference_block": {
                        "type": 6,
                        "text": {
                            "text": ref_text,
                            "message_id": "",
                            "sub_index": 0
                        }
                    }
                },
                "block_id": Uuid::new_v4().to_string()
            }));
            chat_ability = json!({
                "ability_type": ab_type,
                "ability_param": ab_param
            });
        }
    }

    let full_text = if use_native_ability && prompt.reference_text.is_some() {
        prompt.user.clone()
    } else if prompt.system.is_empty() {
        prompt.user.clone()
    } else {
        format!("{}\n\n{}", prompt.system, prompt.user)
    };

    content_blocks.push(json!({
        "block_type": 10000,
        "content": {
            "text_block": {
                "text": full_text,
                "icon_url": "",
                "icon_url_dark": "",
                "summary": ""
            },
            "pc_event_block": ""
        },
        "block_id": Uuid::new_v4().to_string(),
        "parent_id": "",
        "meta_info": [],
        "append_fields": [],
        "is_finish": true,
        "patch_type": 2
    }));

    let local_conv_id = format!("local_{}", &Uuid::new_v4().simple().to_string()[..16]);

    json!({
        "client_meta": {
            "local_conversation_id": local_conv_id,
            "conversation_id": "",
            "bot_id": bot_id,
            "last_section_id": "",
            "last_message_index": 0
        },
        "messages": [{
            "local_message_id": Uuid::new_v4().to_string(),
            "content_block": content_blocks,
            "message_status": 0
        }],
        "option": {
            "send_message_scene": "",
            "create_time_ms": now_ms,
            "collect_id": "",
            "is_audio": false,
            "answer_with_suggest": false,
            "tts_switch": false,
            "need_deep_think": 0,
            "click_clear_context": false,
            "from_suggest": false,
            "is_regen": false,
            "is_replace": false,
            "disable_sse_cache": false,
            "select_text_action": "",
            "resend_for_regen": false,
            "scene_type": 0,
            "unique_key": Uuid::new_v4().to_string(),
            "start_seq": 0,
            "need_create_conversation": true,
            "conversation_init_option": { "need_ack_conversation": true },
            "regen_query_id": [],
            "edit_query_id": [],
            "regen_instruction": "",
            "no_replace_for_regen": false,
            "message_from": 0,
            "shared_app_name": "",
            "shared_app_id": "",
            "action_bar_skill_id": 0,
            "sse_recv_event_options": { "support_chunk_delta": true },
            "is_ai_playground": false,
            "recovery_option": {
                "is_recovery": false,
                "req_create_time_sec": now_sec,
                "append_sse_event_scene": 0
            },
            "message_storage_type": 0
        },
        "chat_ability": chat_ability,
        "ext": {
            "use_deep_think": "0",
            "fp": fp,
            "use_submit_pipeline": "1",
            "commerce_credit_config_enable": "0",
            "sub_conv_firstmet_type": "1"
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_single_english_word() {
        assert!(is_single_english_word("ephemeral"));
        assert!(is_single_english_word("well-known"));
        assert!(!is_single_english_word("due diligence"));
        assert!(!is_single_english_word("你好"));
    }

    #[test]
    fn resolves_auto_language_direction() {
        assert_eq!(resolve_target_language("你好世界", None, "auto"), "en");
        assert_eq!(
            resolve_target_language("Due diligence is essential.", None, "auto"),
            "zh"
        );
        assert_eq!(resolve_target_language("Hello", Some("ja"), "auto"), "ja");
    }
}
