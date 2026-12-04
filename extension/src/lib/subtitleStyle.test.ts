import {afterEach, describe, expect, it, vi} from 'vitest'
import {
  coerceSubtitleStyle,
  DEFAULT_SUBTITLE_STYLE,
  formatStyledCue,
  previewStageClass,
  wrapCueText,
  type SubtitleStyle
} from './subtitleStyle'

describe('subtitleStyle', () => {
  it('exposes sane global defaults', () => {
    expect(DEFAULT_SUBTITLE_STYLE).toMatchObject({
      fontSizePx: 18,
      maxCharsPerCue: 42,
      maxLines: 2,
      textColor: '#ffffff',
      backgroundColor: '#000000',
      position: 'bottom'
    })
  })

  it('coerces partial and invalid stored values back into range', () => {
    const coerced = coerceSubtitleStyle({
      fontSizePx: 200,
      maxCharsPerCue: 5,
      maxLines: 99,
      textColor: 'not-a-color',
      backgroundColor: '#123456',
      position: 'sideways'
    })
    expect(coerced).toEqual({
      fontSizePx: 48,
      maxCharsPerCue: 20,
      maxLines: 4,
      textColor: DEFAULT_SUBTITLE_STYLE.textColor,
      backgroundColor: '#123456',
      position: 'bottom'
    })
  })

  it('accepts a fully valid stored style unchanged', () => {
    const valid: SubtitleStyle = {
      fontSizePx: 24,
      maxCharsPerCue: 60,
      maxLines: 3,
      textColor: '#ffe082',
      backgroundColor: '#101418',
      position: 'top'
    }
    expect(coerceSubtitleStyle(valid)).toEqual(valid)
  })

  it('wraps long cue text at word boundaries without losing words', () => {
    const lines = wrapCueText('Xin chào các bạn đây là một câu phụ đề mẫu rất dài', 20)
    expect(lines.length).toBeGreaterThan(1)
    for (const line of lines) {
      expect(line.length).toBeLessThanOrEqual(20)
    }
    expect(lines.join(' ')).toBe('Xin chào các bạn đây là một câu phụ đề mẫu rất dài')
  })

  it('wraps by Unicode code points so emoji count as one char', () => {
    const lines = wrapCueText('😀😀😀 😀😀', 3)
    expect(lines).toEqual(['😀😀😀', '😀😀'])
    for (const line of lines) {
      expect(Array.from(line).length).toBeLessThanOrEqual(3)
    }
  })

  it('maps subtitle position to the preview stage class', () => {
    expect(previewStageClass('top')).toBe('style-preview-stage is-top')
    expect(previewStageClass('bottom')).toBe('style-preview-stage is-bottom')
  })

  it('keeps translated lines within maxLines and fills remainder with source', () => {
    const style: SubtitleStyle = {...DEFAULT_SUBTITLE_STYLE, maxCharsPerCue: 12, maxLines: 3}
    const formatted = formatStyledCue({
      translatedText: 'Xin chào các bạn thân mến của tôi',
      sourceText: 'Hello my dear friends everyone',
      mode: 'bilingual',
      style
    })
    const total = formatted.translatedLines.length + formatted.sourceLines.length
    expect(total).toBeLessThanOrEqual(3)
    expect(formatted.translatedLines.length).toBeGreaterThan(0)
  })

  it('merges overflow lines instead of dropping cue words', () => {
    const style: SubtitleStyle = {...DEFAULT_SUBTITLE_STYLE, maxCharsPerCue: 10, maxLines: 2}
    const text = 'one two three four five six seven eight'
    const formatted = formatStyledCue({
      translatedText: text,
      sourceText: '',
      mode: 'translated',
      style
    })
    expect(formatted.translatedLines).toHaveLength(2)
    expect(formatted.translatedLines.join(' ')).toBe(text)
  })

  it('hides source lines in translated-only mode', () => {
    const formatted = formatStyledCue({
      translatedText: 'Xin chào thế giới',
      sourceText: 'Hello world',
      mode: 'translated',
      style: DEFAULT_SUBTITLE_STYLE
    })
    expect(formatted.sourceLines).toEqual([])
    expect(formatted.translatedLines).toEqual(['Xin chào thế giới'])
  })

  it('persists style through storage and notifies subscribers', async () => {
    let store: Record<string, unknown> = {}
    type ChangeListener = (changes: Record<string, {newValue?: unknown}>, areaName: string) => void
    const listeners = new Set<ChangeListener>()
    vi.stubGlobal('chrome', {
      storage: {
        local: {
          get: vi.fn(async () => ({...store})),
          set: vi.fn(async (next: Record<string, unknown>) => {
            const changes: Record<string, {newValue?: unknown}> = {}
            for (const [k, v] of Object.entries(next)) {
              changes[k] = {newValue: v}
            }
            store = {...store, ...next}
            for (const l of listeners) l(changes, 'local')
          })
        },
        onChanged: {
          addListener: vi.fn((l) => listeners.add(l)),
          removeListener: vi.fn((l) => listeners.delete(l))
        }
      }
    })

    try {
      const {getSettings, saveSettings, subscribeSettings} = await import('../shared/storage')
      const seen: string[] = []
      const unsubscribe = subscribeSettings((s) => {
        seen.push(s.style.position)
      })
      await saveSettings({
        style: {...DEFAULT_SUBTITLE_STYLE, position: 'top', fontSizePx: 24}
      })
      const loaded = await getSettings()
      expect(loaded.style.position).toBe('top')
      expect(loaded.style.fontSizePx).toBe(24)
      expect(seen).toContain('top')
      unsubscribe()
    } finally {
      vi.unstubAllGlobals()
    }
  })

  afterEach(() => {
    vi.unstubAllGlobals()
    vi.resetModules()
  })
})
