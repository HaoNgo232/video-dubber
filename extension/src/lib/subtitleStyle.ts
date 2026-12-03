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

/** Wraps cue text at word boundaries; exported so desktop-style tests share behavior. */
export function wrapCueText(text: string, maxChars: number): string[] {
  const normalized = text.replace(/\s+/g, ' ').trim()
  if (normalized.length === 0 || normalized.length <= maxChars || maxChars <= 0) {
    return normalized.length === 0 ? [] : [normalized]
  }
  const lines: string[] = []
  let remaining = normalized
  while (remaining.length > maxChars) {
    let splitIdx = remaining.lastIndexOf(' ', maxChars)
    if (splitIdx <= 0) splitIdx = maxChars
    const chunk = remaining.slice(0, splitIdx).trim()
    if (chunk.length > 0) lines.push(chunk)
    remaining = remaining.slice(splitIdx).trimStart()
  }
  if (remaining.length > 0) lines.push(remaining)
  return lines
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
  const translatedLines = wrapCueText(translatedText, style.maxCharsPerCue).slice(0, style.maxLines)
  const remaining = Math.max(0, style.maxLines - translatedLines.length)
  const sourceLines =
    mode === 'bilingual' && remaining > 0
      ? wrapCueText(sourceText, style.maxCharsPerCue).slice(0, remaining)
      : []
  return {translatedLines, sourceLines}
}
