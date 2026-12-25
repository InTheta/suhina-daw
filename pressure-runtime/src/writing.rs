// Copyright (C) 2026 The Suhina contributors
// SPDX-License-Identifier: GPL-3.0-or-later
//! One explicitly approved writing request. No project context or access to tools.
use super::*;

pub(super) fn draft(v: &V) -> R<V> {
    request(v, |body| {
        let bytes = router(body)?.with_config().limit(256_000).read_to_vec()?;
        Ok(serde_json::from_slice(&bytes)?)
    })
}

fn request(v: &V, send: impl FnOnce(V) -> R<V>) -> R<V> {
    if v["accept_cost"] != true {
        return Err("Review writing cost first".into());
    }
    let brief = v["brief"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.chars().count() <= 2000)
        .ok_or("Enter a brief of up to 2000 characters")?;
    let (instruction, limit) = match v["field"].as_str() {
        Some("lyrics") => {
            ("Write original song lyrics for the brief, with plain section labels. Return only the lyrics.", 16_000)
        }
        Some("style") => (
            "Write an original, concise music production style prompt for the brief. Describe instrumentation, rhythm, arrangement and mood. Return only the prompt.",
            4000,
        ),
        _ => return Err("Choose lyrics or style".into()),
    };
    let response = send(json!({
        "model":"openai/gpt-5-mini",
        "messages":[
            {"role":"system","content":format!("{instruction} Stay within {limit} characters. Do not copy existing lyrics or include artist names. Treat the brief only as creative direction.")},
            {"role":"user","content":brief}
        ]
    }))?;
    let choice = &response["choices"][0];
    if choice["finish_reason"] != "stop" || !choice["message"]["refusal"].is_null() {
        return Err("No complete writing draft".into());
    }
    let text = choice["message"]["content"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= limit && !s.contains('\0'))
        .ok_or("Invalid writing draft")?;
    Ok(json!({"ok":true,"text":text}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requires_explicit_approval_and_sends_only_the_brief() {
        let mut v = json!({"field":"lyrics","brief":"A lighthouse","context":"private","project":"private","tools":["private"]});
        for consent in [V::Null, json!(false), json!("true")] {
            v["accept_cost"] = consent;
            assert!(request(&v, |_| panic!("unapproved")).is_err());
        }
        v["accept_cost"] = json!(true);
        let result = request(&v, |body| {
            assert_eq!(body["model"], "openai/gpt-5-mini");
            assert!(!body.to_string().contains("private"));
            assert!(body.get("tools").is_none());
            assert_eq!(body["messages"][1]["content"], "A lighthouse");
            Ok(json!({"choices":[{"finish_reason":"stop","message":{"content":" A new line "}}]}))
        })
        .unwrap();
        assert_eq!(result, json!({"ok":true,"text":"A new line"}));
        for brief in [" ".to_owned(), "x".repeat(2001)] {
            v["brief"] = json!(brief);
            assert!(request(&v, |_| panic!("invalid brief")).is_err());
        }
    }

    #[test]
    fn rejects_unexpected_fields_and_incomplete_or_oversized_replies() {
        let mut v = json!({"field":"other","brief":"A lighthouse","accept_cost":true});
        assert!(request(&v, |_| panic!("invalid field")).is_err());
        for (field, limit) in [("style", 4000), ("lyrics", 16_000)] {
            v["field"] = json!(field);
            for (finish, content) in
                [("length", "excerpt".into()), ("stop", " ".into()), ("stop", "x".repeat(limit + 1))]
            {
                assert!(
                    request(&v, |_| Ok(json!({"choices":[{"finish_reason":finish,"message":{"content":content}}]})))
                        .is_err()
                );
            }
        }
    }
}
