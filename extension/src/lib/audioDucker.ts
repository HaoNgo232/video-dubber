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

  const backend: AudioGainBackend = {
    getCurrentTime: () => graph.ctx.currentTime,
    setTargetAtTime: (target, startTime, timeConstant) => {
      graph.gain.gain.setTargetAtTime(target, startTime, timeConstant)
    },
    resume: () => (graph.ctx.state === 'suspended' ? graph.ctx.resume() : Promise.resolve())
  }

  return new AudioDucker(backend, options)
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
