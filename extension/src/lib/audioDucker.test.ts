import {describe, expect, it, vi} from 'vitest'
import {
  AudioDucker,
  computeSyncedPlaybackRate,
  type AudioGainBackend
} from './audioDucker'

describe('computeSyncedPlaybackRate', () => {
  it('tracks video playbackRate within deadband and applies bounded correction for drift', () => {
    // Within deadband (80ms) -> exact video.playbackRate
    expect(
      computeSyncedPlaybackRate({
        videoPlaybackRate: 1.5,
        driftMs: 40
      })
    ).toBe(1.5)

    // TTS is behind (+400ms) -> speeds up, bounded by maxCorrectionRatio (15%)
    const spedUp = computeSyncedPlaybackRate({
      videoPlaybackRate: 1.25,
      driftMs: 400
    })
    expect(spedUp).toBeGreaterThan(1.25)
    expect(spedUp).toBeLessThanOrEqual(1.25 * 1.15)

    // Huge drift -> still bounded by maxCorrectionRatio
    const maxSpedUp = computeSyncedPlaybackRate({
      videoPlaybackRate: 1.0,
      driftMs: 5000
    })
    expect(maxSpedUp).toBeCloseTo(1.15, 5)

    // TTS is ahead (-5000ms) -> slows down, bounded by -15%
    const slowedDown = computeSyncedPlaybackRate({
      videoPlaybackRate: 1.0,
      driftMs: -5000
    })
    expect(slowedDown).toBeCloseTo(0.85, 5)
  })
})

describe('AudioDucker', () => {
  it('smoothly ducks original audio when TTS plays and restores on silence/dispose', () => {
    const setTargetAtTime = vi.fn()
    const resume = vi.fn(async () => undefined)
    const backend: AudioGainBackend = {
      getCurrentTime: () => 12.5,
      setTargetAtTime,
      resume
    }

    const ducker = new AudioDucker(backend, {
      duckGain: 0.18,
      fullGain: 1.0,
      timeConstantSec: 0.08
    })

    ducker.setDucked(true)
    expect(resume).toHaveBeenCalledTimes(1)
    expect(setTargetAtTime).toHaveBeenLastCalledWith(0.18, 12.5, 0.08)

    // Idempotent when already ducked
    ducker.setDucked(true)
    expect(setTargetAtTime).toHaveBeenCalledTimes(1)

    ducker.setDucked(false)
    expect(setTargetAtTime).toHaveBeenLastCalledWith(1.0, 12.5, 0.08)

    ducker.setDucked(true)
    ducker.dispose()
    expect(setTargetAtTime).toHaveBeenLastCalledWith(1.0, 12.5, 0.08)
  })
})
