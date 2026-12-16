//! Splitting text into pieces that are synthesized separately, for services that don't
//! stream. The first piece is short so sound starts early; later pieces are bigger so the
//! voice keeps its flow. Ported from the TypeScript prototype, with one fix: a full stop
//! inside a number or a file name ("3.5", "main.rs") no longer ends a sentence.

const ENDS: &[char] = &['。', '！', '？', '!', '?', '.', ';', '；'];
const CLOSERS: &[char] = &['"', '\u{201D}', '』', '」', ')'];
const LATER_CHUNK: usize = 220;

fn is_cjk(c: char) -> bool {
    ('\u{3400}'..='\u{9fff}').contains(&c)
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
            while i < chars.len() && (ENDS.contains(&chars[i]) || CLOSERS.contains(&chars[i])) {
                cur.push(chars[i]);
                i += 1;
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
    let first_min = if text.chars().any(is_cjk) { 8 } else { 24 };
    let mut chunks: Vec<String> = Vec::new();
    let mut cur = String::new();
    for s in sentences(&text) {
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

    #[test]
    fn whitespace_is_normalised_and_nothing_is_lost() {
        let chunks = chunk_text("  one\n\ntwo   three  ");
        assert_eq!(chunks, ["one two three"]);
        assert!(chunk_text("   ").is_empty());
    }
}
