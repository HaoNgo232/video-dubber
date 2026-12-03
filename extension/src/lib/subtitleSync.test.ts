import {describe, expect, it} from 'vitest'
import {findActiveCue, type DisplayCue} from './subtitleSync'

describe('subtitleSync', () => {
  const cues: DisplayCue[] = [
    {
      id: '1',
      start_ms: 1000,
      end_ms: 2500,
      source_text: 'Hello world.',
      translated_text: 'Xin chào thế giới.'
    },
    {
      id: '2',
      start_ms: 3000,
      end_ms: 4500,
      source_text: 'How are you?',
      translated_text: 'Bạn khỏe không?'
    }
  ]

  it('returns the cue active at currentTimeMs and null in gaps', () => {
    expect(findActiveCue(cues, 500)).toBeNull()
    expect(findActiveCue(cues, 1000)?.id).toBe('1')
    expect(findActiveCue(cues, 2499)?.id).toBe('1')
    expect(findActiveCue(cues, 2700)).toBeNull()
    expect(findActiveCue(cues, 3500)?.id).toBe('2')
    expect(findActiveCue(cues, 5000)).toBeNull()
  })
})
