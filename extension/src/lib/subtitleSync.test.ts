import {describe, expect, it} from 'vitest'
import {decideBufferPause, findActiveCue, type DisplayCue} from './subtitleSync'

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

describe('decideBufferPause', () => {
  const untranslated: DisplayCue = {
    id: '1',
    start_ms: 1000,
    end_ms: 2500,
    source_text: 'Hello world.',
    translated_text: ''
  }
  const translated: DisplayCue = {...untranslated, translated_text: 'Xin chào thế giới.'}

  it('pauses a playing video on an untranslated active cue', () => {
    expect(
      decideBufferPause({
        dubbingEnabled: true,
        active: untranslated,
        pausedForBuffering: false,
        videoPaused: false,
        userInitiated: false
      })
    ).toEqual({pauseVideo: true, resumeVideo: false, pausedForBuffering: true})
  })

  it('resumes a stalled video once the cue is translated', () => {
    expect(
      decideBufferPause({
        dubbingEnabled: true,
        active: translated,
        pausedForBuffering: true,
        videoPaused: true,
        userInitiated: false
      })
    ).toEqual({pauseVideo: false, resumeVideo: true, pausedForBuffering: false})
  })

  it('does not re-pause after the user presses play during a stall', () => {
    expect(
      decideBufferPause({
        dubbingEnabled: true,
        active: untranslated,
        pausedForBuffering: true,
        videoPaused: false,
        userInitiated: true
      })
    ).toEqual({pauseVideo: false, resumeVideo: false, pausedForBuffering: false})
  })

  it('clears the stall after a user seek without re-pausing', () => {
    expect(
      decideBufferPause({
        dubbingEnabled: true,
        active: untranslated,
        pausedForBuffering: true,
        videoPaused: true,
        userInitiated: true
      })
    ).toEqual({pauseVideo: false, resumeVideo: false, pausedForBuffering: false})
  })
})
