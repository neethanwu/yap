//! Splitting text into pieces that are synthesized separately, for services that don't
//! stream. The first piece is short so sound starts early; later pieces are bigger so the
//! voice keeps its flow. Ported from the TypeScript prototype, with one fix: a full stop
//! inside a number or a file name ("3.5", "main.rs") no longer ends a sentence.

/// Sentence ends: Latin and CJK marks, the ellipsis, Arabic and Urdu question mark and
/// full stop, the Devanagari danda, and the half-width Japanese full stop.
const ENDS: &[char] = &[
    '。', '！', '？', '!', '?', '.', ';', '；', '…', '؟', '۔', '।', '॥', '｡',
];
const CLOSERS: &[char] = &[
    '"', '\'', '\u{201D}', '\u{2019}', '』', '」', ')', '）', '】', '»', '›',
];
/// Places to break a sentence too long to send in one piece, best first.
const SOFT_BREAKS: &[char] = &[',', '，', '、', '،', ':', '：', '—'];
const LATER_CHUNK: usize = 220;

/// Scripts that pack a lot into few characters, so a short first piece is enough:
/// Han, kana and Hangul.
fn is_dense(c: char) -> bool {
    ('\u{3040}'..='\u{30ff}').contains(&c)
        || ('\u{3400}'..='\u{9fff}').contains(&c)
        || ('\u{ac00}'..='\u{d7af}').contains(&c)
}

/// Split a sentence longer than `max` characters: at the last comma-like mark that
/// fits, else the last space, else (Thai, long CJK runs) a hard cut.
fn split_long(sentence: &str, max: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest: Vec<char> = sentence.chars().collect();
    while rest.len() > max {
        let window = &rest[..max];
        let cut = window
            .iter()
            .rposition(|c| SOFT_BREAKS.contains(c))
            .or_else(|| window.iter().rposition(|c| c.is_whitespace()))
            .map(|i| i + 1)
            .filter(|&i| i > max / 4)
            .unwrap_or(max);
        out.push(rest[..cut].iter().collect());
        rest.drain(..cut);
    }
    if !rest.is_empty() {
        out.push(rest.into_iter().collect());
    }
    out
}

/// Sentences, each with its own trailing punctuation, closing quotes and space.
fn sentences(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        cur.push(c);
        i += 1;
        let ends = ENDS.contains(&c)
            // A half-width full stop only ends a sentence before a space or the end.
            && (c != '.' || chars.get(i).is_none_or(|n| n.is_whitespace() || CLOSERS.contains(n) || *n == '.'));
        if ends {
            loop {
                if i < chars.len() && (ENDS.contains(&chars[i]) || CLOSERS.contains(&chars[i])) {
                    cur.push(chars[i]);
                    i += 1;
                } else if i + 1 < chars.len() && chars[i] == ' ' && CLOSERS.contains(&chars[i + 1])
                {
                    // French spacing: « Oui. »
                    cur.push(chars[i]);
                    cur.push(chars[i + 1]);
                    i += 2;
                } else {
                    break;
                }
            }
            while i < chars.len() && chars[i].is_whitespace() {
                cur.push(chars[i]);
                i += 1;
            }
            out.push(std::mem::take(&mut cur));
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

pub fn chunk_text(text: &str) -> Vec<String> {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let first_min = if text.chars().any(is_dense) { 8 } else { 24 };
    let mut chunks: Vec<String> = Vec::new();
    let mut cur = String::new();
    let pieces = sentences(&text)
        .into_iter()
        .flat_map(|s| split_long(&s, LATER_CHUNK));
    for s in pieces {
        let len = cur.chars().count();
        let full = if chunks.is_empty() {
            len >= first_min
        } else {
            len + s.chars().count() > LATER_CHUNK
        };
        if !cur.is_empty() && full {
            chunks.push(cur.trim().to_string());
            cur.clear();
        }
        cur.push_str(&s);
    }
    if !cur.trim().is_empty() {
        chunks.push(cur.trim().to_string());
    }
    chunks.retain(|c| !c.is_empty());
    chunks
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_text_is_one_chunk() {
        assert_eq!(chunk_text("Tests pass."), ["Tests pass."]);
    }

    #[test]
    fn first_chunk_goes_out_once_it_is_a_real_sentence() {
        let chunks = chunk_text("Done. The tests pass now. I left one question in the PR for you.");
        assert_eq!(
            chunks,
            [
                "Done. The tests pass now.",
                "I left one question in the PR for you."
            ]
        );
    }

    #[test]
    fn chinese_uses_a_shorter_first_chunk() {
        let chunks = chunk_text("好了，测试都过了。我在 PR 里留了一个问题，你有空看一下。");
        assert_eq!(
            chunks,
            [
                "好了，测试都过了。",
                "我在 PR 里留了一个问题，你有空看一下。"
            ]
        );
    }

    #[test]
    fn later_chunks_group_up_to_the_limit() {
        let sentence = "This sentence is about forty characters. ";
        let text = sentence.repeat(20);
        let chunks = chunk_text(&text);
        assert!(chunks.len() > 2);
        for c in &chunks[1..] {
            assert!(
                c.chars().count() <= LATER_CHUNK,
                "{} chars",
                c.chars().count()
            );
        }
        assert_eq!(chunks.join(" "), text.trim());
    }

    #[test]
    fn numbers_and_file_names_do_not_split() {
        let chunks = chunk_text("Version 3.5 is out and main.rs compiles cleanly now. Next up.");
        assert_eq!(
            chunks[0],
            "Version 3.5 is out and main.rs compiles cleanly now."
        );
    }

    #[test]
    fn closing_quotes_stay_with_their_sentence() {
        let s = sentences("He said \u{201C}ship it.\u{201D} Then left.");
        assert_eq!(s, ["He said \u{201C}ship it.\u{201D} ", "Then left."]);
    }

    #[track_caller]
    fn splits(text: &str, want: &[&str]) {
        assert_eq!(chunk_text(text), want);
    }

    #[test]
    fn japanese() {
        splits(
            "テストは全部通りました。PRに質問を一つ残したので、時間があるときに見てください。",
            &[
                "テストは全部通りました。",
                "PRに質問を一つ残したので、時間があるときに見てください。",
            ],
        );
    }

    #[test]
    fn korean() {
        splits(
            "테스트가 모두 통과했어요. PR에 질문을 하나 남겼으니 시간 될 때 봐 주세요.",
            &[
                "테스트가 모두 통과했어요.",
                "PR에 질문을 하나 남겼으니 시간 될 때 봐 주세요.",
            ],
        );
    }

    #[test]
    fn spanish_opening_marks_stay_with_their_sentence() {
        splits(
            "¡Listo! Todas las pruebas pasan ahora. ¿Puedes revisar la pregunta que dejé en el PR?",
            &[
                "¡Listo! Todas las pruebas pasan ahora.",
                "¿Puedes revisar la pregunta que dejé en el PR?",
            ],
        );
    }

    #[test]
    fn french_spaced_quotes_and_marks() {
        let s = sentences("Il a dit « C'est prêt. » Vraiment ? Oui.");
        assert_eq!(s, ["Il a dit « C'est prêt. » ", "Vraiment ? ", "Oui."]);
    }

    #[test]
    fn german_and_russian() {
        splits(
            "Fertig. Alle Tests laufen jetzt durch. Ich habe eine Frage im PR hinterlassen.",
            &[
                "Fertig. Alle Tests laufen jetzt durch.",
                "Ich habe eine Frage im PR hinterlassen.",
            ],
        );
        splits(
            "Готово. Все тесты теперь проходят. Я оставил один вопрос в PR.",
            &[
                "Готово. Все тесты теперь проходят.",
                "Я оставил один вопрос в PR.",
            ],
        );
    }

    #[test]
    fn arabic_question_mark_and_hindi_danda_end_sentences() {
        splits(
            "انتهيت من كل الاختبارات بنجاح؟ نعم، كلها نجحت الآن.",
            &["انتهيت من كل الاختبارات بنجاح؟", "نعم، كلها نجحت الآن."],
        );
        splits(
            "सभी टेस्ट अब पास हो गए हैं। मैंने PR में एक सवाल छोड़ा है।",
            &["सभी टेस्ट अब पास हो गए हैं।", "मैंने PR में एक सवाल छोड़ा है।"],
        );
    }

    #[test]
    fn text_without_sentence_marks_is_still_split() {
        // Thai has no full stop; long runs must not become one huge request.
        let thai = "ทดสอบผ่านทั้งหมดแล้ว ".repeat(30);
        let chunks = chunk_text(&thai);
        assert!(chunks.len() > 1);
        assert!(chunks.iter().all(|c| c.chars().count() <= LATER_CHUNK));
        assert_eq!(chunks.join(" "), thai.trim());
        // A long run with no spaces at all gets a hard cut, and nothing is lost.
        let run = "字".repeat(500);
        assert_eq!(chunk_text(&run).concat(), run);
    }

    #[test]
    fn long_sentences_break_at_commas_first() {
        let text = format!(
            "{}, {}.",
            "word ".repeat(30).trim(),
            "more ".repeat(30).trim()
        );
        let chunks = chunk_text(&text);
        assert!(chunks[0].ends_with(','), "{:?}", chunks[0]);
    }

    #[test]
    fn whitespace_is_normalised_and_nothing_is_lost() {
        let chunks = chunk_text("  one\n\ntwo   three  ");
        assert_eq!(chunks, ["one two three"]);
        assert!(chunk_text("   ").is_empty());
    }
}
