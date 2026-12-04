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
        userOverrideCueId: null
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
        userOverrideCueId: null
      })
    ).toEqual({pauseVideo: false, resumeVideo: true, pausedForBuffering: false})
  })

  it('does not re-pause the same cue after the user resumed it', () => {
    // Play/seek cleared the stall flag; the override must keep the cue from
    // pausing again on the next timeupdate.
    expect(
      decideBufferPause({
        dubbingEnabled: true,
        active: untranslated,
        pausedForBuffering: false,
        videoPaused: false,
        userOverrideCueId: untranslated.id
      })
    ).toEqual({pauseVideo: false, resumeVideo: false, pausedForBuffering: false})
  })

  it('clears the stall when the user overrides the cue', () => {
    expect(
      decideBufferPause({
        dubbingEnabled: true,
        active: untranslated,
        pausedForBuffering: true,
        videoPaused: false,
        userOverrideCueId: untranslated.id
      })
    ).toEqual({pauseVideo: false, resumeVideo: false, pausedForBuffering: false})
  })

  it('still pauses a newly active cue after an earlier user override', () => {
    expect(
      decideBufferPause({
        dubbingEnabled: true,
        active: untranslated,
        pausedForBuffering: false,
        videoPaused: false,
        userOverrideCueId: 'another-cue'
      })
    ).toEqual({pauseVideo: true, resumeVideo: false, pausedForBuffering: true})
  })

  it('resumes a translated cue even when the user overrode it', () => {
    expect(
      decideBufferPause({
        dubbingEnabled: true,
        active: translated,
        pausedForBuffering: true,
        videoPaused: true,
        userOverrideCueId: translated.id
      })
    ).toEqual({pauseVideo: false, resumeVideo: true, pausedForBuffering: false})
  })
})
