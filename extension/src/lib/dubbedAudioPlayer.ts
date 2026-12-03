import {AudioDucker, computeSyncedPlaybackRate} from './audioDucker'
import type {ScheduledCue} from './dubbingScheduler'

export class DubbedAudioPlayer {
  private readonly ducker: AudioDucker | null
  private audio: HTMLAudioElement | null = null
  private objectUrl: string | null = null
  private currentCueId: string | null = null
  private finishedCueId: string | null = null
  private disposed = false

  constructor(ducker: AudioDucker | null) {
    this.ducker = ducker
  }

  sync(params: {
    cue: ScheduledCue | null
    videoTimeMs: number
    videoPaused: boolean
    videoPlaybackRate: number
    enabled: boolean
  }): void {
    if (this.disposed) return

    const {cue, videoTimeMs, videoPaused, videoPlaybackRate, enabled} = params

    if (!enabled || videoPaused || !cue || !cue.audioData) {
      if (this.audio && !this.audio.paused) {
        this.audio.pause()
      }
      this.ducker?.setDucked(false)
      if (!cue || !enabled) {
        this.finishedCueId = null
      }
      return
    }

    if (this.finishedCueId === cue.id) {
      this.ducker?.setDucked(false)
      return
    }

    if (this.currentCueId !== cue.id) {
      this.startCue(cue, videoTimeMs, videoPlaybackRate)
      return
    }

    const audio = this.audio
    if (!audio) return

    if (audio.paused) {
      void audio.play().catch(() => undefined)
    }
    this.ducker?.setDucked(true)

    const expectedSec = Math.max(0, (videoTimeMs - cue.start_ms) / 1000)
    const driftMs = (expectedSec - audio.currentTime) * 1000

    if (
      Math.abs(driftMs) > 1500 &&
      Number.isFinite(audio.duration) &&
      expectedSec < audio.duration
    ) {
      audio.currentTime = expectedSec
      audio.playbackRate = videoPlaybackRate
    } else {
      audio.playbackRate = computeSyncedPlaybackRate({
        videoPlaybackRate,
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

  private startCue(cue: ScheduledCue, videoTimeMs: number, videoPlaybackRate: number): void {
    this.stopCurrentAudio()
    if (!cue.audioData) return

    this.currentCueId = cue.id
    this.finishedCueId = null

    const copy = new Uint8Array(cue.audioData.byteLength)
    copy.set(cue.audioData)
    const blob = new Blob([copy], {type: cue.audioMime ?? 'audio/mp3'})
    const url = URL.createObjectURL(blob)
    this.objectUrl = url

    const audio = new Audio(url)
    audio.preservesPitch = true
    audio.playbackRate = videoPlaybackRate
    this.audio = audio

    const initialOffsetSec = Math.max(0, (videoTimeMs - cue.start_ms) / 1000)
    const applyInitialSeek = () => {
      if (this.audio !== audio) return
      if (
        initialOffsetSec > 0.1 &&
        Number.isFinite(audio.duration) &&
        initialOffsetSec < audio.duration
      ) {
        audio.currentTime = initialOffsetSec
      }
    }

    if (audio.readyState >= 1) {
      applyInitialSeek()
    } else {
      audio.addEventListener('loadedmetadata', applyInitialSeek, {once: true})
    }

    audio.addEventListener(
      'ended',
      () => {
        if (this.audio !== audio) return
        this.finishedCueId = cue.id
        this.ducker?.setDucked(false)
      },
      {once: true}
    )

    this.ducker?.setDucked(true)
    void audio.play().catch(() => {
      if (this.audio === audio) {
        this.ducker?.setDucked(false)
      }
    })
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
  }
}
