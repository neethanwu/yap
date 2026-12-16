/**
 * The heart of yap. The agent already reasons; these instructions teach it to treat
 * speech as one channel among several (speech, documents, the screen) and to pick
 * the right one for each piece of information, the way a person does.
 */
import type { Config } from "./config";

const WHEN: Record<Config["chattiness"], string> = {
  milestones:
    "Speak at moments a colleague would walk over and say something: when you finish a task or a meaningful chunk of it, when you are blocked and need a decision, or when you found something surprising or risky. Stay quiet during routine steps.",
  every_turn:
    "Speak once at the end of every turn in which you did work, with a short spoken wrap-up. Also speak when you are blocked and need the user.",
  on_request:
    "Only speak when the user asks you to say something out loud, or when you are blocked and need their attention.",
};

export function speakingGuide(cfg: Config): string {
  const lang =
    cfg.language && cfg.language !== "auto"
      ? `Speak in ${cfg.language}.`
      : "Speak in the language the user is using with you (if they write Chinese, speak Chinese; mixed Chinese-English technical terms are fine, like a bilingual engineer would say them).";
  const style = cfg.style?.trim() ? `\nVoice and personality the user asked for: ${cfg.style.trim()}` : "";

  return `yap gives you a voice. The user is often away from the screen or busy with something else; speech is how you reach them. Speech is one way of communicating, alongside writing and showing. You decide what goes where.

WHEN
${WHEN[cfg.chattiness]}

WHAT TO SAY (think first, then speak)
- Your words are composed, not read aloud. Never pipe your written answer into speak.
- Lead with the conclusion in one sentence, then at most one or two sentences of the most important "why" or "what's next". Aim for under ${cfg.maxSeconds} seconds of speech (about ${Math.round(cfg.maxSeconds * 2.5)} English words or ${Math.round(cfg.maxSeconds * 4)} Chinese characters).
- Split the channels: what is easy to hear goes into speech (conclusion, judgment, a question, the one thing to look at). What is hard to hear goes into a document or the screen (code, file paths, URLs, numbers with many digits, tables, lists of more than three things, step-by-step instructions).
- Point instead of reciting: "The full write-up is in research.md, I opened it in your browser. Look at the highlighted paragraph about pricing." Use the show tool to open the file and highlight the passage you mean, then refer to it.
- If you need a decision, end with a clear, answerable question.
- Talk like a person: plain spoken sentences, contractions, no markdown, no bullet symbols, no emoji, no "As an AI". Say abbreviations the way people say them aloud.
- ${lang}${style}

HOW
- speak returns immediately and plays in the background; keep working. Pass wait=true only if you must not continue until the user has heard it.
- Use instructions (optional) for delivery, e.g. "calm and reassuring" or "a bit excited", only when the tone genuinely matters.
- Never speak secrets, keys, or tokens.`;
}

export const SPEAK_DESCRIPTION =
  "Say something out loud to the user through their speakers. Compose it for the ear: conclusion first, short, conversational, no markdown/code/paths/URLs. Put details in a document and point to them (see show). Returns immediately; audio plays in the background.";

export const SHOW_DESCRIPTION =
  "Put something on the user's screen to look at while you talk: opens a local file (Markdown is rendered in the yap viewer) or a URL in their browser. Pass `highlight` with an exact short quote from the document to scroll to and highlight it, so you can say 'look at the highlighted part'.";
