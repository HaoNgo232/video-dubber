import {describe, expect, it} from 'vitest'
import {
  OpfsAudioCache,
  SEVEN_DAYS_MS,
  computeAudioCacheKey,
  type CacheDirectoryBackend
} from './opfsAudioCache'

function createMemoryBackend(): CacheDirectoryBackend {
  const files = new Map<string, Uint8Array>()
  return {
    async readFile(name: string): Promise<Uint8Array | null> {
      return files.get(name) ?? null
    },
    async writeFile(name: string, data: Uint8Array): Promise<void> {
      files.set(name, new Uint8Array(data))
    },
    async deleteFile(name: string): Promise<void> {
      files.delete(name)
    },
    async listFiles(): Promise<string[]> {
      return Array.from(files.keys())
    }
  }
}

describe('OpfsAudioCache', () => {
  it('computes deterministic keys from text and voice and stores/retrieves audio', async () => {
    const backend = createMemoryBackend()
    const cache = new OpfsAudioCache(backend)

    const key1 = await computeAudioCacheKey('Xin chào', 'vi-VN-HoaiMyNeural')
    const key2 = await computeAudioCacheKey('Xin chào', 'vi-VN-HoaiMyNeural')
    const keyDiffVoice = await computeAudioCacheKey('Xin chào', 'vi-VN-NamMinhNeural')

    expect(key1).toBe(key2)
    expect(key1).not.toBe(keyDiffVoice)

    const bytes = new Uint8Array([1, 2, 3, 4])
    await cache.set(key1, bytes, 'audio/mp3')

    const hit = await cache.get(key1)
    expect(hit).not.toBeNull()
    expect(hit?.mimeType).toBe('audio/mp3')
    expect(Array.from(hit?.data ?? [])).toEqual([1, 2, 3, 4])
  })

  it('expires entries after 7-day TTL and deletes underlying audio file', async () => {
    let nowMs = 1_000_000
    const backend = createMemoryBackend()
    const cache = new OpfsAudioCache(backend, {now: () => nowMs})

    await cache.set('k1', new Uint8Array([10, 20]), 'audio/mp3')
    nowMs += SEVEN_DAYS_MS - 1
    expect(await cache.get('k1')).not.toBeNull()

    nowMs += 1
    expect(await cache.get('k1')).toBeNull()
    const remainingFiles = await backend.listFiles()
    expect(remainingFiles).not.toContain('k1.bin')
  })

  it('evicts least-recently-used entries when maxBytes is exceeded', async () => {
    let nowMs = 1_000
    const backend = createMemoryBackend()
    const cache = new OpfsAudioCache(backend, {maxBytes: 10, now: () => nowMs})

    await cache.set('a', new Uint8Array(4), 'audio/mp3')
    nowMs += 10
    await cache.set('b', new Uint8Array(4), 'audio/mp3')
    nowMs += 10

    // Touch 'a' so 'b' becomes the least-recently-used entry
    expect(await cache.get('a')).not.toBeNull()
    nowMs += 10

    // Adding 'c' (4 bytes -> total 12 > 10) should evict 'b', keeping 'a' and 'c'
    await cache.set('c', new Uint8Array(4), 'audio/mp3')

    expect(await cache.get('b')).toBeNull()
    expect(await cache.get('a')).not.toBeNull()
    expect(await cache.get('c')).not.toBeNull()
  })
})
