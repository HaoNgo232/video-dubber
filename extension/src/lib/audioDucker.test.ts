import {describe, expect, it, vi} from 'vitest'
import {
  AudioDucker,
  computeAdaptiveRates,
  computeAllowedWindowMs,
  computeSyncedPlaybackRate,
  type AudioGainBackend
} from './audioDucker'
import {DubbedAudioPlayer} from './dubbedAudioPlayer'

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

describe('computeAllowedWindowMs', () => {
  it('uses gap to next cue minus safety margin when larger than cue duration', () => {
    expect(
      computeAllowedWindowMs({start_ms: 1000, end_ms: 2000}, {start_ms: 3000}, 80)
    ).toBe(1920)
  })

  it('falls back to cue duration when no next cue or gap is smaller', () => {
    expect(computeAllowedWindowMs({start_ms: 1000, end_ms: 2500}, null, 80)).toBe(1500)
    expect(
      computeAllowedWindowMs({start_ms: 1000, end_ms: 2500}, {start_ms: 2400}, 80)
    ).toBe(1500)
  })
})

describe('computeAdaptiveRates', () => {
  it('keeps base rates when TTS fits inside allowed window', () => {
    expect(
      computeAdaptiveRates({
        ttsDurationMs: 1800,
        allowedWindowMs: 2000,
        baseVideoRate: 1.25
      })
    ).toEqual({ttsRate: 1.25, videoRate: 1.25})
  })

  it('speeds up TTS up to 1.35x without slowing video when within maxTtsSpeedupRatio', () => {
    const res = computeAdaptiveRates({
      ttsDurationMs: 2400,
      allowedWindowMs: 2000,
      baseVideoRate: 1.0
    })
    expect(res.ttsRate).toBeCloseTo(1.2, 5)
    expect(res.videoRate).toBe(1.0)
  })

  it('caps TTS at 1.35x and temporarily slows video down to 0.85x', () => {
    const res = computeAdaptiveRates({
      ttsDurationMs: 3000,
      allowedWindowMs: 2000,
      baseVideoRate: 1.0
    })
    expect(res.ttsRate).toBeCloseTo(1.35, 5)
    expect(res.videoRate).toBeCloseTo(0.9, 5)

    const clamped = computeAdaptiveRates({
      ttsDurationMs: 5000,
      allowedWindowMs: 2000,
      baseVideoRate: 1.0
    })
    expect(clamped.ttsRate).toBeCloseTo(1.35, 5)
    expect(clamped.videoRate).toBeCloseTo(0.85, 5)
  })
})

describe('DubbedAudioPlayer narration lifetime', () => {
  function createMockAudio() {
    const listeners = new Map<string, Array<() => void>>()
    const audio = {
      preservesPitch: false,
      playbackRate: 1.0,
      currentTime: 0,
      duration: 8.0,
      readyState: 0,
      paused: false,
      src: '',
      play: vi.fn(async () => undefined),
      pause: vi.fn(),
      addEventListener: vi.fn((event: string, cb: () => void) => {
        const list = listeners.get(event) ?? []
        list.push(cb)
        listeners.set(event, list)
      })
    }
    return {audio, listeners}
  }

  function createCue(id: string, startMs: number, endMs: number) {
    return {
      id,
      start_ms: startMs,
      end_ms: endMs,
      source_text: 'hello',
      translated_text: 'xin chào',
      status: 'ready' as const,
      audioData: new Uint8Array([1, 2, 3]),
      audioMime: 'audio/mp3',
      ttsModel: null,
      error: null
    }
  }

  it('keeps narration playing when the display cue becomes null', () => {
    const {audio} = createMockAudio()
    const origAudio = globalThis.Audio
    const origCreateObjectURL = URL.createObjectURL
    const origRevokeObjectURL = URL.revokeObjectURL
    globalThis.Audio = vi.fn(() => audio) as unknown as typeof Audio
    URL.createObjectURL = vi.fn(() => 'blob:mock')
    URL.revokeObjectURL = vi.fn()

    try {
      const ducker = new AudioDucker({
        getCurrentTime: () => 0,
        setTargetAtTime: vi.fn(),
        resume: vi.fn(async () => undefined)
      })
      const player = new DubbedAudioPlayer(ducker)

      player.sync({
        cue: createCue('c1', 0, 3000),
        videoTimeMs: 0,
        videoPaused: false,
        videoPlaybackRate: 1.0,
        enabled: true
      })
      expect(ducker.isDucked()).toBe(true)

      player.sync({
        cue: null,
        videoTimeMs: 3500,
        videoPaused: false,
        videoPlaybackRate: 1.0,
        enabled: true
      })

      expect(audio.pause).not.toHaveBeenCalled()
      expect(ducker.isDucked()).toBe(true)
    } finally {
      globalThis.Audio = origAudio
      URL.createObjectURL = origCreateObjectURL
      URL.revokeObjectURL = origRevokeObjectURL
    }
  })

  it('lets the current narration finish when the next cue starts', () => {
    const first = createMockAudio()
    const second = createMockAudio()
    const audioMocks = [first.audio, second.audio]
    let audioIndex = 0
    const audioCtor = vi.fn(() => audioMocks[audioIndex++])
    const origAudio = globalThis.Audio
    const origCreateObjectURL = URL.createObjectURL
    const origRevokeObjectURL = URL.revokeObjectURL
    globalThis.Audio = audioCtor as unknown as typeof Audio
    URL.createObjectURL = vi.fn(() => 'blob:mock')
    URL.revokeObjectURL = vi.fn()

    try {
      const player = new DubbedAudioPlayer(null)
      const cueA = createCue('c1', 0, 3000)
      const cueB = createCue('c2', 4500, 7000)

      player.sync({
        cue: cueA,
        videoTimeMs: 0,
        videoPaused: false,
        videoPlaybackRate: 1.0,
        enabled: true
      })
      expect(audioCtor).toHaveBeenCalledTimes(1)

      player.sync({
        cue: cueB,
        videoTimeMs: 4500,
        videoPaused: false,
        videoPlaybackRate: 1.0,
        enabled: true
      })
      expect(audioCtor).toHaveBeenCalledTimes(1)
      expect(first.audio.pause).not.toHaveBeenCalled()

      first.audio.paused = true
      first.listeners.get('ended')?.forEach((cb) => cb())

      player.sync({
        cue: cueB,
        videoTimeMs: 4600,
        videoPaused: false,
        videoPlaybackRate: 1.0,
        enabled: true
      })
      expect(audioCtor).toHaveBeenCalledTimes(2)
      expect(second.audio.play).toHaveBeenCalledTimes(1)
    } finally {
      globalThis.Audio = origAudio
      URL.createObjectURL = origCreateObjectURL
      URL.revokeObjectURL = origRevokeObjectURL
    }
  })
})

describe('DubbedAudioPlayer adaptive sync', () => {
  it('slows video temporarily when TTS exceeds max rate and restores on ended', () => {
    const listeners = new Map<string, Array<() => void>>()
    const mockAudio = {
      preservesPitch: false,
      playbackRate: 1.0,
      currentTime: 0,
      duration: 3.0,
      readyState: 0,
      paused: false,
      src: '',
      play: vi.fn(async () => undefined),
      pause: vi.fn(),
      addEventListener: vi.fn((event: string, cb: () => void) => {
        const list = listeners.get(event) ?? []
        list.push(cb)
        listeners.set(event, list)
      })
    }

    const origAudio = globalThis.Audio
    const origCreateObjectURL = URL.createObjectURL
    const origRevokeObjectURL = URL.revokeObjectURL
    globalThis.Audio = vi.fn(() => mockAudio) as unknown as typeof Audio
    URL.createObjectURL = vi.fn(() => 'blob:mock')
    URL.revokeObjectURL = vi.fn()

    try {
      const player = new DubbedAudioPlayer(null)
      const setVideoPlaybackRate = vi.fn()
      const cue = {
        id: 'c1',
        start_ms: 1000,
        end_ms: 3000,
        source_text: 'hello',
        translated_text: 'xin chào',
        status: 'ready' as const,
        audioData: new Uint8Array([1, 2, 3]),
        audioMime: 'audio/mp3',
        ttsModel: null,
        error: null
      }
      const nextCue = {
        id: 'c2',
        start_ms: 3080,
        end_ms: 4000,
        source_text: 'next',
        translated_text: '',
        status: 'pending' as const,
        audioData: null,
        audioMime: null,
        ttsModel: null,
        error: null
      }

      player.sync({
        cue,
        nextCue,
        videoTimeMs: 1000,
        videoPaused: false,
        videoPlaybackRate: 1.0,
        enabled: true,
        setVideoPlaybackRate
      })

      // Trigger loadedmetadata: 3000ms TTS in 2000ms window -> ttsRate=1.35, videoRate=0.9
      listeners.get('loadedmetadata')?.forEach((cb) => cb())
      expect(mockAudio.playbackRate).toBeCloseTo(1.35, 5)
      expect(setVideoPlaybackRate).toHaveBeenLastCalledWith(0.9)

      // Drift correction while playing
      mockAudio.currentTime = 0.0
      player.sync({
        cue,
        nextCue,
        videoTimeMs: 1500,
        videoPaused: false,
        videoPlaybackRate: 0.9,
        enabled: true,
        setVideoPlaybackRate
      })
      expect(mockAudio.playbackRate).toBeGreaterThan(1.35)

      // Cue ends -> restores user base rate (1.0)
      listeners.get('ended')?.forEach((cb) => cb())
      expect(setVideoPlaybackRate).toHaveBeenLastCalledWith(1.0)
    } finally {
      globalThis.Audio = origAudio
      URL.createObjectURL = origCreateObjectURL
      URL.revokeObjectURL = origRevokeObjectURL
    }
  })
})
