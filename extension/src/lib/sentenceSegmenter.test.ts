import {describe, expect, it} from 'vitest'
import {segmentCaptionsIntoSentences} from './sentenceSegmenter'
import type {ParsedCaptionEvent} from './youtubeCaptions'

describe('sentenceSegmenter', () => {
  it('merges word-level ASR segments into complete sentences by punctuation', () => {
    const events: ParsedCaptionEvent[] = [
      {
        startMs: 1000,
        endMs: 2800,
        segs: [
          {text: 'Hello', offsetMs: 0},
          {text: ' world', offsetMs: 400},
          {text: '.', offsetMs: 800},
          {text: ' How', offsetMs: 1100},
          {text: ' are', offsetMs: 1400}
        ]
      },
      {
        startMs: 2900,
        endMs: 3600,
        segs: [
          {text: ' you', offsetMs: 0},
          {text: '?', offsetMs: 300}
        ]
      }
    ]

    const cues = segmentCaptionsIntoSentences(events)
    expect(cues).toEqual([
      {id: '1', start_ms: 1000, end_ms: 2100, text: 'Hello world.'},
      {id: '2', start_ms: 2100, end_ms: 3600, text: 'How are you?'}
    ])
  })

  it('splits unpunctuated ASR captions on significant silence gaps', () => {
    const events: ParsedCaptionEvent[] = [
      {
        startMs: 0,
        endMs: 1200,
        segs: [
          {text: 'First', offsetMs: 0},
          {text: ' thought', offsetMs: 400}
        ]
      },
      {
        startMs: 2500,
        endMs: 3700,
        segs: [
          {text: 'Second', offsetMs: 0},
          {text: ' thought', offsetMs: 400}
        ]
      }
    ]

    const cues = segmentCaptionsIntoSentences(events, {silenceGapMs: 900})
    expect(cues).toEqual([
      {id: '1', start_ms: 0, end_ms: 1200, text: 'First thought'},
      {id: '2', start_ms: 2500, end_ms: 3700, text: 'Second thought'}
    ])
  })

  it('splits long unpunctuated streams by maxChars without breaking words', () => {
    const words = [
      'This',
      ' is',
      ' a',
      ' very',
      ' long',
      ' unpunctuated',
      ' sentence',
      ' that',
      ' should',
      ' split',
      ' cleanly'
    ]
    const events: ParsedCaptionEvent[] = [
      {
        startMs: 0,
        endMs: 5500,
        segs: words.map((w, i) => ({text: w, offsetMs: i * 400}))
      }
    ]

    const cues = segmentCaptionsIntoSentences(events, {maxChars: 35})
    expect(cues.length).toBeGreaterThan(1)
    for (const cue of cues) {
      expect(cue.text.length).toBeLessThanOrEqual(35)
      expect(cue.end_ms).toBeGreaterThan(cue.start_ms)
    }
    expect(cues.map((c) => c.text).join(' ')).toBe(
      'This is a very long unpunctuated sentence that should split cleanly'
    )
  })

  it('handles CJK punctuation, overlapping timestamps, and empty input', () => {
    expect(segmentCaptionsIntoSentences([])).toEqual([])

    const events: ParsedCaptionEvent[] = [
      {
        startMs: 1000,
        endMs: 2500,
        segs: [{text: '你好世界。', offsetMs: 0}]
      },
      {
        startMs: 2200,
        endMs: 2200,
        segs: [{text: '再见！', offsetMs: 0}]
      }
    ]

    const cues = segmentCaptionsIntoSentences(events)
    expect(cues).toEqual([
      {id: '1', start_ms: 1000, end_ms: 2500, text: '你好世界。'},
      {id: '2', start_ms: 2500, end_ms: 3000, text: '再见！'}
    ])
  })
})
