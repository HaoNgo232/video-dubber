import {describe, expect, it} from 'vitest'
import {watchVideoPage, type VideoPagePoller} from './videoPageGate'

const WATCH = 'https://www.youtube.com/watch?v=abc123'
const HOME = 'https://www.youtube.com/'

function makePoller(initialHref: string, video: HTMLVideoElement | null) {
  let href = initialHref
  const listeners = new Map<string, Set<() => void>>()
  const timers = new Set<number>()
  let nextId = 1

  const poller: VideoPagePoller = {
    addEventListener: (type, listener) => {
      const set = listeners.get(type) ?? new Set()
      set.add(listener)
      listeners.set(type, set)
    },
    removeEventListener: (type, listener) => {
      listeners.get(type)?.delete(listener)
    },
    setInterval: () => {
      const id = nextId++
      timers.add(id)
      return id
    },
    clearInterval: (id) => {
      timers.delete(id)
    },
    getHref: () => href,
    findVideo: () => video
  }

  return {
    poller,
    navigate(nextHref: string) {
      href = nextHref
      for (const listener of listeners.get('yt-navigate-finish') ?? []) listener()
    },
    intervalCount: () => timers.size
  }
}

describe('watchVideoPage', () => {
  it('does not poll while on the homepage', () => {
    const seen: Array<HTMLVideoElement | null> = []
    const env = makePoller(HOME, null)
    const stop = watchVideoPage((video) => seen.push(video), env.poller)
    expect(env.intervalCount()).toBe(0)
    expect(seen.at(-1) ?? null).toBeNull()
    stop()
  })

  it('starts polling after SPA navigation from home to a watch page', () => {
    const video = {} as HTMLVideoElement
    const seen: Array<HTMLVideoElement | null> = []
    const env = makePoller(HOME, video)
    const stop = watchVideoPage((found) => seen.push(found), env.poller)
    expect(env.intervalCount()).toBe(0)
    env.navigate(WATCH)
    expect(env.intervalCount()).toBe(1)
    expect(seen.at(-1)).toBe(video)
    stop()
  })

  it('stops polling after navigating from a watch page to the homepage', () => {
    const video = {} as HTMLVideoElement
    const seen: Array<HTMLVideoElement | null> = []
    const env = makePoller(WATCH, video)
    const stop = watchVideoPage((found) => seen.push(found), env.poller)
    expect(env.intervalCount()).toBe(1)
    env.navigate(HOME)
    expect(env.intervalCount()).toBe(0)
    expect(seen.at(-1) ?? null).toBeNull()
    stop()
  })

  it('stops polling on cleanup', () => {
    const env = makePoller(WATCH, {} as HTMLVideoElement)
    const stop = watchVideoPage(() => undefined, env.poller)
    expect(env.intervalCount()).toBe(1)
    stop()
    expect(env.intervalCount()).toBe(0)
  })
})
