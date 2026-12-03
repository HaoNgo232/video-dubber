import {extractVideoId} from './youtubeExtractor'

const VIDEO_ELEMENT_SELECTOR = 'video.html5-main-video, video'
const POLL_INTERVAL_MS = 500

/**
 * True only on watch/shorts pages. Pollers and observers mount only here so
 * feed, channel, and homepage visits run no background work.
 */
export function shouldMountVideoPollers(href: string = location.href): boolean {
  return extractVideoId(href) !== null
}

export function findVideoElement(
  doc: Pick<Document, 'querySelector'> = document
): HTMLVideoElement | null {
  return doc.querySelector<HTMLVideoElement>(VIDEO_ELEMENT_SELECTOR)
}

export interface VideoPagePoller {
  addEventListener(type: string, listener: () => void): void
  removeEventListener(type: string, listener: () => void): void
  setInterval(handler: () => void, ms: number): number
  clearInterval(id: number): void
  getHref(): string
  findVideo(): HTMLVideoElement | null
}

function browserVideoPagePoller(): VideoPagePoller {
  return {
    addEventListener: (type, listener) => window.addEventListener(type, listener),
    removeEventListener: (type, listener) => window.removeEventListener(type, listener),
    setInterval: (handler, ms) => window.setInterval(handler, ms),
    clearInterval: (id) => window.clearInterval(id),
    getHref: () => location.href,
    findVideo: () => findVideoElement()
  }
}

/**
 * Polls for the video element only while on a watch page, re-evaluating the
 * gate on SPA navigation so a homepage load followed by a watch-page
 * navigation starts polling without a reload. Returns a cleanup function.
 */
export function watchVideoPage(
  onVideo: (video: HTMLVideoElement | null) => void,
  poller: VideoPagePoller = browserVideoPagePoller(),
  intervalMs = POLL_INTERVAL_MS
): () => void {
  let timer: number | null = null

  const poll = () => onVideo(poller.findVideo())

  const apply = () => {
    if (!shouldMountVideoPollers(poller.getHref())) {
      if (timer !== null) {
        poller.clearInterval(timer)
        timer = null
      }
      onVideo(null)
      return
    }
    poll()
    if (timer === null) {
      timer = poller.setInterval(poll, intervalMs)
    }
  }

  apply()
  poller.addEventListener('yt-navigate-finish', apply)
  poller.addEventListener('popstate', apply)
  return () => {
    if (timer !== null) poller.clearInterval(timer)
    timer = null
    poller.removeEventListener('yt-navigate-finish', apply)
    poller.removeEventListener('popstate', apply)
  }
}
