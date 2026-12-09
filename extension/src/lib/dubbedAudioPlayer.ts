import {
  AudioDucker,
  computeAdaptiveRates,
  computeAllowedWindowMs,
  computeSyncedPlaybackRate
} from './audioDucker'
import type {ScheduledCue} from './dubbingScheduler'

export class DubbedAudioPlayer {
  private readonly ducker: AudioDucker | null
  private audio: HTMLAudioElement | null = null
  private objectUrl: string | null = null
  private currentCueId: string | null = null
  private finishedCueId: string | null = null
  private disposed = false
  private userBaseRate = 1.0
  private appliedVideoRate: number | null = null
  private currentAllowedWindowMs = 0
  private targetTtsRate = 1.0
  private effectiveVideoRate = 1.0
  private setVideoPlaybackRateCb: ((rate: number) => void) | null = null

  constructor(ducker: AudioDucker | null) {
    this.ducker = ducker
  }

  sync(params: {
    cue: ScheduledCue | null
    nextCue?: ScheduledCue | null
    videoTimeMs: number
    videoPaused: boolean
    videoPlaybackRate: number
    enabled: boolean
    setVideoPlaybackRate?: (rate: number) => void
  }): void {
    if (this.disposed) return

    const {
      cue,
      nextCue = null,
      videoTimeMs,
      videoPaused,
      videoPlaybackRate,
      enabled,
      setVideoPlaybackRate
    } = params

    if (setVideoPlaybackRate) {
      this.setVideoPlaybackRateCb = setVideoPlaybackRate
    }

    if (
      Number.isFinite(videoPlaybackRate) &&
      videoPlaybackRate > 0 &&
      (this.appliedVideoRate === null || Math.abs(videoPlaybackRate - this.appliedVideoRate) >= 0.001)
    ) {
      this.userBaseRate = videoPlaybackRate
    }

    if (!enabled) {
      if (this.audio && !this.audio.paused) {
        this.audio.pause()
      }
      this.ducker?.setDucked(false)
      this.finishedCueId = null
      this.restoreVideoRate()
      return
    }

    if (videoPaused) {
      if (this.audio && !this.audio.paused) {
        this.audio.pause()
      }
      this.ducker?.setDucked(false)
      return
    }

    if (!cue) {
      if (!this.audio || this.audio.paused) {
        this.ducker?.setDucked(false)
        this.restoreVideoRate()
      }
      return
    }

    if (this.finishedCueId === cue.id) {
      this.ducker?.setDucked(false)
      this.restoreVideoRate()
      return
    }

    if (this.currentCueId !== cue.id) {
      if (this.audio && !this.audio.paused) return
      this.startCue(cue, nextCue, videoTimeMs)
      return
    }

    const audio = this.audio
    if (!audio) return

    if (audio.paused) {
      void audio.play().catch(() => undefined)
    }
    this.ducker?.setDucked(true)

    const rateRatio = this.effectiveVideoRate > 0 ? this.targetTtsRate / this.effectiveVideoRate : 1.0
    const expectedSec = Math.max(0, (videoTimeMs - cue.start_ms) / 1000) * rateRatio
    const driftMs = (expectedSec - audio.currentTime) * 1000

    if (
      Math.abs(driftMs) > 1500 &&
      Number.isFinite(audio.duration) &&
      expectedSec < audio.duration
    ) {
      audio.currentTime = expectedSec
      audio.playbackRate = this.targetTtsRate
    } else {
      audio.playbackRate = computeSyncedPlaybackRate({
        videoPlaybackRate: this.targetTtsRate,
        driftMs
      })
    }
  }

  handleSeek(): void {
    this.stopCurrentAudio()
    this.finishedCueId = null
    this.ducker?.setDucked(false)
  }

  isDucked(): boolean {
    return this.ducker?.isDucked() ?? false
  }

  dispose(): void {
    if (this.disposed) return
    this.disposed = true
    this.stopCurrentAudio()
    this.ducker?.dispose()
  }

  private startCue(cue: ScheduledCue, nextCue: ScheduledCue | null, videoTimeMs: number): void {
    this.stopCurrentAudio()
    if (!cue.audioData) return

    this.currentCueId = cue.id
    this.finishedCueId = null
    this.currentAllowedWindowMs = computeAllowedWindowMs(cue, nextCue)
    this.targetTtsRate = this.userBaseRate
    this.effectiveVideoRate = this.userBaseRate

    const copy = new Uint8Array(cue.audioData.byteLength)
    copy.set(cue.audioData)
    const blob = new Blob([copy], {type: cue.audioMime ?? 'audio/mp3'})
    const url = URL.createObjectURL(blob)
    this.objectUrl = url

    const audio = new Audio(url)
    audio.preservesPitch = true
    audio.playbackRate = this.targetTtsRate
    this.audio = audio

    const initialOffsetSec = Math.max(0, (videoTimeMs - cue.start_ms) / 1000)
    const onMetadata = () => {
      if (this.audio !== audio) return
      if (Number.isFinite(audio.duration) && audio.duration > 0) {
        const {ttsRate, videoRate} = computeAdaptiveRates({
          ttsDurationMs: audio.duration * 1000,
          allowedWindowMs: this.currentAllowedWindowMs,
          baseVideoRate: this.userBaseRate
        })
        this.targetTtsRate = ttsRate
        this.effectiveVideoRate = videoRate
        audio.playbackRate = ttsRate

        if (Math.abs(videoRate - this.userBaseRate) >= 0.001) {
          this.appliedVideoRate = videoRate
          this.setVideoPlaybackRateCb?.(videoRate)
        } else {
          this.restoreVideoRate()
        }
      }

      const rateRatio = this.effectiveVideoRate > 0 ? this.targetTtsRate / this.effectiveVideoRate : 1.0
      const scaledOffsetSec = initialOffsetSec * rateRatio
      if (
        scaledOffsetSec > 0.1 &&
        Number.isFinite(audio.duration) &&
        scaledOffsetSec < audio.duration
      ) {
        audio.currentTime = scaledOffsetSec
      }
    }

    if (audio.readyState >= 1) {
      onMetadata()
    } else {
      audio.addEventListener('loadedmetadata', onMetadata, {once: true})
    }

    audio.addEventListener(
      'ended',
      () => {
        if (this.audio !== audio) return
        this.finishedCueId = cue.id
        this.ducker?.setDucked(false)
        this.restoreVideoRate()
      },
      {once: true}
    )

    this.ducker?.setDucked(true)
    void audio.play().catch(() => {
      if (this.audio === audio) {
        this.ducker?.setDucked(false)
        this.restoreVideoRate()
      }
    })
  }

  private restoreVideoRate(): void {
    if (this.appliedVideoRate !== null) {
      this.appliedVideoRate = null
      this.setVideoPlaybackRateCb?.(this.userBaseRate)
    }
  }

  private stopCurrentAudio(): void {
    if (this.audio) {
      this.audio.pause()
      this.audio.src = ''
      this.audio = null
    }
    if (this.objectUrl) {
      URL.revokeObjectURL(this.objectUrl)
      this.objectUrl = null
    }
    this.currentCueId = null
    this.restoreVideoRate()
  }
}
