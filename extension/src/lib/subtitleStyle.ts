import type {OverlayMode} from './subtitleSync'

export type SubtitlePosition = 'top' | 'bottom'

export interface SubtitleStyle {
  fontSizePx: number
  maxCharsPerCue: number
  maxLines: number
  textColor: string
  backgroundColor: string
  position: SubtitlePosition
}

export const DEFAULT_SUBTITLE_STYLE: SubtitleStyle = {
  fontSizePx: 18,
  maxCharsPerCue: 42,
  maxLines: 2,
  textColor: '#ffffff',
  backgroundColor: '#000000',
  position: 'bottom'
}

const FONT_MIN = 12
const FONT_MAX = 48
const CHARS_MIN = 20
const CHARS_MAX = 120
const LINES_MIN = 1
const LINES_MAX = 4
const COLOR_RE = /^#[0-9a-fA-F]{6}$/

function clampInt(value: unknown, min: number, max: number, fallback: number): number {
  const n = typeof value === 'number' && Number.isFinite(value) ? Math.round(value) : fallback
  return Math.min(max, Math.max(min, n))
}

function coerceColor(value: unknown, fallback: string): string {
  return typeof value === 'string' && COLOR_RE.test(value) ? value : fallback
}

export function coerceSubtitleStyle(raw: unknown): SubtitleStyle {
  const r = (raw ?? {}) as Partial<SubtitleStyle>
  return {
    fontSizePx: clampInt(r.fontSizePx, FONT_MIN, FONT_MAX, DEFAULT_SUBTITLE_STYLE.fontSizePx),
    maxCharsPerCue: clampInt(
      r.maxCharsPerCue,
      CHARS_MIN,
      CHARS_MAX,
      DEFAULT_SUBTITLE_STYLE.maxCharsPerCue
    ),
    maxLines: clampInt(r.maxLines, LINES_MIN, LINES_MAX, DEFAULT_SUBTITLE_STYLE.maxLines),
    textColor: coerceColor(r.textColor, DEFAULT_SUBTITLE_STYLE.textColor),
    backgroundColor: coerceColor(r.backgroundColor, DEFAULT_SUBTITLE_STYLE.backgroundColor),
    position: r.position === 'top' ? 'top' : 'bottom'
  }
}

/**
 * Wraps cue text at word boundaries. Counts Unicode code points (not UTF-16
 * units) so emoji wrap exactly like Rust's mirror `wrap_cue_text`.
 */
export function wrapCueText(text: string, maxChars: number): string[] {
  const normalized = text.replace(/\s+/g, ' ').trim()
  const chars = Array.from(normalized)
  if (chars.length === 0 || maxChars <= 0 || chars.length <= maxChars) {
    return chars.length === 0 ? [] : [normalized]
  }
  const lines: string[] = []
  let start = 0
  while (chars.length - start > maxChars) {
    const limit = start + maxChars
    let split = limit
    for (let i = limit; i > start; i--) {
      if (chars[i] === ' ') {
        split = i
        break
      }
    }
    const chunk = chars.slice(start, split).join('').trim()
    if (chunk.length > 0) lines.push(chunk)
    start = split
    while (start < chars.length && chars[start] === ' ') start++
  }
  const last = chars.slice(start).join('').trim()
  if (last.length > 0) lines.push(last)
  return lines
}

/** CSS class for the live preview stage: subtitle pinned to its chosen edge. */
export function previewStageClass(position: SubtitlePosition): string {
  return `style-preview-stage ${position === 'top' ? 'is-top' : 'is-bottom'}`
}

export interface FormattedCue {
  translatedLines: string[]
  sourceLines: string[]
}

/** Splits bilingual cue into display lines, translated first, capped by maxLines. */
export function formatStyledCue(args: {
  translatedText: string
  sourceText: string
  mode: OverlayMode
  style: SubtitleStyle
}): FormattedCue {
  const {translatedText, sourceText, mode, style} = args
  const translatedLines = capLines(
    wrapCueText(translatedText, style.maxCharsPerCue),
    style.maxLines
  )
  const remaining = Math.max(0, style.maxLines - translatedLines.length)
  const sourceLines =
    mode === 'bilingual' && remaining > 0
      ? capLines(wrapCueText(sourceText, style.maxCharsPerCue), remaining)
      : []
  return {translatedLines, sourceLines}
}

// Matches the desktop SRT export: overflow merges into the last line instead
// of dropping words, so the overlay never hides part of a cue.
function capLines(lines: string[], maxLines: number): string[] {
  if (lines.length <= maxLines) return lines
  const kept = lines.slice(0, maxLines - 1)
  const merged = lines.slice(maxLines - 1).join(' ')
  return [...kept, merged]
}
