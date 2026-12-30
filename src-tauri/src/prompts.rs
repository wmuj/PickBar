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
    /// Concise native command used with Doubao `chat_ability` (e.g. "翻译为中文（简体）", "解释", "总结").
    pub native_cmd: Option<String>,
    /// When set on Doubao, attaches the captured native `chat_ability` hint for fastest streaming.
    pub ability_type: Option<i32>,
    pub ability_param: Option<String>,
    pub reference_text: Option<String>,
}

/// Build clean, direct, zero-chatter prompts for PickBar actions.
/// When `custom_prompt` is non-empty (and no follow-up is active), it overrides the
/// built-in action prompt and disables Doubao's native `chat_ability` so the model
/// follows the user's custom instructions verbatim.
pub fn build_action_prompt(
    action: &str,
    text: &str,
    target_lang: &str,
    followup: Option<&str>,
    custom_prompt: Option<&str>,
) -> BuiltPrompt {
    let trimmed = text.trim();

    if let Some(q) = followup.map(str::trim).filter(|s| !s.is_empty()) {
        return BuiltPrompt {
            system: "你是轻划 AI 助手，回答简洁、准确、重点清晰。".to_string(),
            user: format!("针对以下文本：\n「{}」\n\n用户追问：{}", trimmed, q),
            native_cmd: None,
            ability_type: None,
            ability_param: None,
            reference_text: None,
        };
    }

    if let Some(tpl) = custom_prompt.map(str::trim).filter(|s| !s.is_empty()) {
        let lang_name = target_language_label(target_lang);
        let rendered = tpl.replace("{lang}", lang_name);
        let user = if rendered.contains("{text}") {
            rendered.replace("{text}", trimmed)
        } else {
            format!("{}\n\n{}", rendered, trimmed)
        };
        return BuiltPrompt {
            system: "你是轻划 AI 助手，请严格按用户要求处理给定文本，输出清晰、准确、简洁。"
                .to_string(),
            user,
            native_cmd: None,
            ability_type: None,
            ability_param: None,
            reference_text: None,
        };
    }

    match action {
        "translate" => {
            let lang_name = target_language_label(target_lang);
            let native_translate_cmd = format!("翻译为{}", lang_name);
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
                    native_cmd: Some(native_translate_cmd),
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
                    native_cmd: Some(native_translate_cmd),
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
            native_cmd: Some("解释".to_string()),
            ability_type: Some(103),
            ability_param: Some(
                json!({
                    "scene_id": 20,
                    "language": "zh",
                    "text": trimmed,
                    "web_content": trimmed
                })
                .to_string(),
            ),
            reference_text: Some(trimmed.to_string()),
        },
        "summarize" => BuiltPrompt {
            system: "你是精炼的文本总结助手。请直接对用户给出的文本进行总结：先用一句话概括核心主旨，再用 2~5 条简短要点提炼关键信息、结论与数据。直接输出总结结果本身，不要寒暄，不要要求用户再次提供原文。".to_string(),
            user: format!("请提炼以下内容的核心要点：\n{}", trimmed),
            native_cmd: None,
            ability_type: None,
            ability_param: None,
            reference_text: None,
        },
        "search" => BuiltPrompt {
            system: "你是高效的 AI 搜索与知识检索助手。直接围绕用户选中的关键词或问题，给出最新、准确、条理清晰的要点解答。".to_string(),
            user: format!("搜索并简明解答：\n{}", trimmed),
            native_cmd: Some("搜索一下".to_string()),
            ability_type: Some(4),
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
        "polish" => BuiltPrompt {
            system: "你是文字润色助手。在不改变原意的前提下，让表达更自然、流畅、专业、简洁。保持原语言，只输出润色后的文本本身，不要附带说明。".to_string(),
            user: format!("请润色以下文本（直接给出润色结果）：\n{}", trimmed),
            native_cmd: None,
            ability_type: None,
            ability_param: None,
            reference_text: None,
        },
        _ => BuiltPrompt {
            system: "你是简洁高效的 AI 划词助手。".to_string(),
            user: trimmed.to_string(),
            native_cmd: None,
            ability_type: None,
            ability_param: None,
            reference_text: None,
        },
    }
}

/// Build the Doubao `/chat/completion` JSON body.
/// Uses the official captured ephemeral selection layout (`conversation_id: "0"`, `support_lazy_fetch_stream: true`,
/// native `chat_ability: 101/103/107`) for fast sub-second streaming without polluting Doubao chat history.
pub fn build_doubao_completion_payload(
    prompt: &BuiltPrompt,
    bot_id: &str,
    fp: &str,
    use_native_ability: bool,
    conversation_id: Option<&str>,
) -> Value {
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);

    let active_conv = conversation_id
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "0");
    let need_create = active_conv.is_none();

    let mut content_blocks: Vec<Value> = Vec::new();
    let mut chat_ability = json!({});
    let mut using_native = false;

    if use_native_ability && need_create {
        if let (Some(ab_type), Some(ab_param), Some(ref_text)) = (
            prompt.ability_type,
            prompt.ability_param.as_ref(),
            prompt.reference_text.as_ref(),
        ) {
            using_native = true;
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

    let full_text = if using_native {
        prompt
            .native_cmd
            .clone()
            .unwrap_or_else(|| prompt.user.clone())
    } else if prompt.system.is_empty() {
        prompt.user.clone()
    } else {
        format!("{}\n\n{}", prompt.system, prompt.user)
    };

    content_blocks.push(json!({
        "block_type": 10000,
        "content": {
            "text_block": {
                "text": full_text
            }
        },
        "block_id": Uuid::new_v4().to_string()
    }));

    json!({
        "client_meta": {
            "local_conversation_id": if need_create { "0" } else { "" },
            "conversation_id": active_conv.unwrap_or("0"),
            "bot_id": bot_id
        },
        "messages": [{
            "local_message_id": Uuid::new_v4().to_string(),
            "content_block": content_blocks,
            "message_status": 0
        }],
        "option": {
            "send_message_scene": "",
            "create_time_ms": now_ms,
            "need_create_conversation": need_create,
            "sse_recv_event_options": { "support_chunk_delta": true },
            "support_lazy_fetch_stream": true,
            "message_storage_type": 1,
            "need_deep_think": 0
        },
        "chat_ability": chat_ability,
        "ext": {
            "answer_with_suggest": "0",
            "is_finish": "1",
            "use_deep_think": "0",
            "fp": fp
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

    #[test]
    fn applies_custom_prompt_with_placeholders_and_disables_native_ability() {
        let p = build_action_prompt(
            "translate",
            "Serendipity happens unexpectedly.",
            "zh",
            None,
            Some("请将以下内容翻译为{lang}，并分析句子结构与重点词汇：\n{text}"),
        );
        assert!(p.ability_type.is_none());
        assert!(p.native_cmd.is_none());
        assert!(p.user.contains("中文（简体）"));
        assert!(p.user.contains("Serendipity happens unexpectedly."));
        assert!(!p.user.contains("{lang}"));
        assert!(!p.user.contains("{text}"));
    }

    #[test]
    fn appends_selected_text_when_custom_prompt_omits_text_placeholder() {
        let p = build_action_prompt(
            "translate",
            "Hello world",
            "zh",
            None,
            Some("翻译为{lang}并标出重点词"),
        );
        assert_eq!(p.user, "翻译为中文（简体）并标出重点词\n\nHello world");
        assert!(p.ability_type.is_none());
    }

    #[test]
    fn ignores_blank_custom_prompt_and_keeps_builtin_default() {
        let p = build_action_prompt("translate", "Hello world", "zh", None, Some("   \n\t "));
        assert_eq!(p.ability_type, Some(101));
    }

    #[test]
    fn followup_takes_precedence_over_custom_prompt() {
        let p = build_action_prompt(
            "translate",
            "Hello world",
            "zh",
            Some("再举两个例句"),
            Some("翻译为{lang}：{text}"),
        );
        assert!(p.user.contains("用户追问：再举两个例句"));
    }

    #[test]
    fn summarize_embeds_source_text_in_doubao_payload() {
        let sample = "轻划 PickBar 基于 Tauri v2 从零构建，主打轻量快速、开箱即用。";
        let p = build_action_prompt("summarize", sample, "zh", None, None);
        assert!(p.ability_type.is_none());
        let payload = build_doubao_completion_payload(&p, "bot_1", "fp_1", true, None);
        let text = payload["messages"][0]["content_block"][0]["content"]["text_block"]["text"]
            .as_str()
            .expect("text_block.text should be present");
        assert!(text.contains(sample));
        assert_eq!(payload["chat_ability"], json!({}));
    }
}
