export interface AudioGainBackend {
  getCurrentTime(): number
  setTargetAtTime(target: number, startTime: number, timeConstant: number): void
  resume(): Promise<void>
}

export interface AudioDuckerOptions {
  duckGain?: number
  fullGain?: number
  timeConstantSec?: number
}

export interface SyncedPlaybackRateInput {
  videoPlaybackRate: number
  /** Positive when TTS lags behind expected position, negative when TTS is ahead. */
  driftMs: number
  deadbandMs?: number
  maxCorrectionRatio?: number
}

export interface AdaptiveRatesInput {
  ttsDurationMs: number
  allowedWindowMs: number
  baseVideoRate: number
  maxTtsSpeedupRatio?: number
  minVideoSlowdownRatio?: number
}

export interface AdaptiveRatesResult {
  ttsRate: number
  videoRate: number
}

export function computeAllowedWindowMs(
  cue: {start_ms: number; end_ms: number},
  nextCue: {start_ms: number} | null | undefined,
  safetyMarginMs = 80
): number {
  const cueDuration = cue.end_ms - cue.start_ms
  if (!nextCue) return cueDuration
  return Math.max(cueDuration, nextCue.start_ms - cue.start_ms - safetyMarginMs)
}

export function computeAdaptiveRates({
  ttsDurationMs,
  allowedWindowMs,
  baseVideoRate,
  maxTtsSpeedupRatio = 1.35,
  minVideoSlowdownRatio = 0.85
}: AdaptiveRatesInput): AdaptiveRatesResult {
  const safeBase = Number.isFinite(baseVideoRate) && baseVideoRate > 0 ? baseVideoRate : 1.0
  if (
    !Number.isFinite(ttsDurationMs) ||
    ttsDurationMs <= 0 ||
    !Number.isFinite(allowedWindowMs) ||
    allowedWindowMs <= 0 ||
    ttsDurationMs <= allowedWindowMs
  ) {
    return {ttsRate: safeBase, videoRate: safeBase}
  }

  const neededRatio = ttsDurationMs / allowedWindowMs
  if (neededRatio <= maxTtsSpeedupRatio) {
    return {
      ttsRate: safeBase * neededRatio,
      videoRate: safeBase
    }
  }

  const videoSlowRatio = Math.max(minVideoSlowdownRatio, maxTtsSpeedupRatio / neededRatio)
  return {
    ttsRate: safeBase * maxTtsSpeedupRatio,
    videoRate: safeBase * videoSlowRatio
  }
}

export function computeSyncedPlaybackRate({
  videoPlaybackRate,
  driftMs,
  deadbandMs = 80,
  maxCorrectionRatio = 0.15
}: SyncedPlaybackRateInput): number {
  const baseRate = Number.isFinite(videoPlaybackRate) && videoPlaybackRate > 0 ? videoPlaybackRate : 1.0
  if (Math.abs(driftMs) <= deadbandMs) {
    return baseRate
  }

  const rawDelta = driftMs * 0.0005
  const clampedDelta = Math.max(-maxCorrectionRatio, Math.min(maxCorrectionRatio, rawDelta))
  const corrected = baseRate * (1 + clampedDelta)
  return Math.max(0.5, Math.min(4.0, corrected))
}

interface AttachedMediaGraph {
  ctx: AudioContext
  gain: GainNode
}

const mediaGraphCache = new WeakMap<HTMLMediaElement, AttachedMediaGraph>()

export function createVideoAudioDucker(
  video: HTMLMediaElement,
  options?: AudioDuckerOptions
): AudioDucker | null {
  const AudioCtx =
    typeof window !== 'undefined'
      ? window.AudioContext || (window as unknown as {webkitAudioContext?: typeof AudioContext}).webkitAudioContext
      : undefined
  if (!AudioCtx) return null

  let graph = mediaGraphCache.get(video)
  if (!graph) {
    const ctx = new AudioCtx({latencyHint: 'interactive'})
    const source = ctx.createMediaElementSource(video)
    const gain = ctx.createGain()
    gain.gain.value = options?.fullGain ?? 1.0
    source.connect(gain)
    gain.connect(ctx.destination)
    graph = {ctx, gain}
    mediaGraphCache.set(video, graph)
  }

  const {ctx, gain} = graph
  let disposed = false

  const cleanupActivationListeners = () => {
    if (typeof window !== 'undefined') {
      window.removeEventListener('pointerdown', onUserActivation, true)
      window.removeEventListener('keydown', onUserActivation, true)
      window.removeEventListener('click', onUserActivation, true)
    }
    video.removeEventListener('play', onUserActivation)
  }

  const tryResume = (): Promise<void> => {
    if (disposed || ctx.state !== 'suspended') {
      if (ctx.state === 'running') cleanupActivationListeners()
      return Promise.resolve()
    }
    return ctx
      .resume()
      .then(() => {
        if (ctx.state === 'running') cleanupActivationListeners()
      })
      .catch(() => undefined)
  }

  const onUserActivation = () => {
    void tryResume()
  }

  if (ctx.state === 'suspended') {
    if (typeof window !== 'undefined') {
      window.addEventListener('pointerdown', onUserActivation, {capture: true, passive: true})
      window.addEventListener('keydown', onUserActivation, {capture: true, passive: true})
      window.addEventListener('click', onUserActivation, {capture: true, passive: true})
    }
    video.addEventListener('play', onUserActivation, {passive: true})
    void tryResume()
  }

  const backend: AudioGainBackend = {
    getCurrentTime: () => ctx.currentTime,
    setTargetAtTime: (target, startTime, timeConstant) => {
      gain.gain.setTargetAtTime(target, startTime, timeConstant)
    },
    resume: tryResume
  }

  const ducker = new AudioDucker(backend, options)
  const originalDispose = ducker.dispose.bind(ducker)
  ducker.dispose = () => {
    disposed = true
    cleanupActivationListeners()
    originalDispose()
  }
  return ducker
}

export class AudioDucker {
  private readonly backend: AudioGainBackend
  private readonly duckGain: number
  private readonly fullGain: number
  private readonly timeConstantSec: number
  private ducked = false
  private disposed = false

  constructor(backend: AudioGainBackend, options: AudioDuckerOptions = {}) {
    this.backend = backend
    this.duckGain = options.duckGain ?? 0.18
    this.fullGain = options.fullGain ?? 1.0
    this.timeConstantSec = options.timeConstantSec ?? 0.08
  }

  isDucked(): boolean {
    return this.ducked
  }

  setDucked(ducked: boolean): void {
    if (this.disposed) return
    if (this.ducked === ducked) return
    this.ducked = ducked

    if (ducked) {
      void this.backend.resume().catch(() => undefined)
    }

    const target = ducked ? this.duckGain : this.fullGain
    this.backend.setTargetAtTime(target, this.backend.getCurrentTime(), this.timeConstantSec)
  }

  dispose(): void {
    if (this.disposed) return
    this.setDucked(false)
    this.disposed = true
  }
}
