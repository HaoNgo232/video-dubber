import {describe, expect, it} from 'vitest'
import {shouldMountVideoPollers} from './videoPageGate'

describe('shouldMountVideoPollers', () => {
  it('mounts pollers on watch pages', () => {
    expect(shouldMountVideoPollers('https://www.youtube.com/watch?v=abc123')).toBe(true)
  })

  it('mounts pollers on shorts pages', () => {
    expect(shouldMountVideoPollers('https://www.youtube.com/shorts/abc123')).toBe(true)
  })

  it('skips pollers on homepage, feed, and channel pages', () => {
    expect(shouldMountVideoPollers('https://www.youtube.com/')).toBe(false)
    expect(shouldMountVideoPollers('https://www.youtube.com/feed/trending')).toBe(false)
    expect(shouldMountVideoPollers('https://www.youtube.com/@somechannel')).toBe(false)
  })

  it('skips pollers on malformed URLs', () => {
    expect(shouldMountVideoPollers('not-a-url')).toBe(false)
  })
})
