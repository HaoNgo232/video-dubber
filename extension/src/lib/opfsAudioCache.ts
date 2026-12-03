export const SEVEN_DAYS_MS = 7 * 24 * 60 * 60 * 1000
export const DEFAULT_MAX_CACHE_BYTES = 100 * 1024 * 1024 // 100 MiB

const INDEX_FILE = 'index.json'
const AUDIO_EXT = '.bin'

export interface CacheDirectoryBackend {
  readFile(name: string): Promise<Uint8Array | null>
  writeFile(name: string, data: Uint8Array): Promise<void>
  deleteFile(name: string): Promise<void>
  listFiles(): Promise<string[]>
}

export interface CachedAudioEntry {
  data: Uint8Array
  mimeType: string
}

interface CacheIndexEntry {
  key: string
  size: number
  mimeType: string
  createdAt: number
  lastAccessedAt: number
}

interface CacheIndexFile {
  entries: Record<string, CacheIndexEntry>
}

export interface OpfsAudioCacheOptions {
  maxBytes?: number
  ttlMs?: number
  now?: () => number
}

export async function computeAudioCacheKey(text: string, voice: string): Promise<string> {
  const normalized = `${voice.trim()}::${text.trim()}`
  const bytes = new TextEncoder().encode(normalized)

  if (typeof crypto !== 'undefined' && crypto.subtle?.digest) {
    const hashBuffer = await crypto.subtle.digest('SHA-256', bytes)
    const hashArray = Array.from(new Uint8Array(hashBuffer))
    return hashArray.map((b) => b.toString(16).padStart(2, '0')).join('')
  }

  // Deterministic 64-bit FNV-1a fallback when WebCrypto subtle is unavailable
  let h1 = 0xcbf29ce484222325n
  const prime = 0x100000001b3n
  for (const byte of bytes) {
    h1 ^= BigInt(byte)
    h1 = (h1 * prime) & 0xffffffffffffffffn
  }
  return h1.toString(16).padStart(16, '0')
}

export class OpfsAudioCache {
  private readonly backend: CacheDirectoryBackend
  private readonly maxBytes: number
  private readonly ttlMs: number
  private readonly now: () => number
  private indexLoaded = false
  private index: CacheIndexFile = {entries: {}}
  private queue: Promise<unknown> = Promise.resolve()

  constructor(backend: CacheDirectoryBackend, options: OpfsAudioCacheOptions = {}) {
    this.backend = backend
    this.maxBytes = options.maxBytes ?? DEFAULT_MAX_CACHE_BYTES
    this.ttlMs = options.ttlMs ?? SEVEN_DAYS_MS
    this.now = options.now ?? (() => Date.now())
  }

  private enqueue<T>(task: () => Promise<T>): Promise<T> {
    const next = this.queue.then(task, task)
    this.queue = next.catch(() => undefined)
    return next
  }

  private async ensureIndex(): Promise<void> {
    if (this.indexLoaded) return
    const raw = await this.backend.readFile(INDEX_FILE)
    if (raw) {
      try {
        const parsed = JSON.parse(new TextDecoder().decode(raw)) as CacheIndexFile
        if (parsed && typeof parsed.entries === 'object' && parsed.entries !== null) {
          this.index = {entries: parsed.entries}
        }
      } catch {
        this.index = {entries: {}}
      }
    }
    this.indexLoaded = true
  }

  private async saveIndex(): Promise<void> {
    const encoded = new TextEncoder().encode(JSON.stringify(this.index))
    await this.backend.writeFile(INDEX_FILE, encoded)
  }

  private async evictExpiredAndOverLimit(currentTime: number): Promise<boolean> {
    let dirty = false

    for (const [key, entry] of Object.entries(this.index.entries)) {
      if (currentTime - entry.createdAt >= this.ttlMs) {
        delete this.index.entries[key]
        await this.backend.deleteFile(`${key}${AUDIO_EXT}`)
        dirty = true
      }
    }

    let totalBytes = Object.values(this.index.entries).reduce((sum, e) => sum + e.size, 0)
    if (totalBytes > this.maxBytes) {
      const byLru = Object.values(this.index.entries).sort(
        (a, b) => a.lastAccessedAt - b.lastAccessedAt
      )
      for (const victim of byLru) {
        if (totalBytes <= this.maxBytes) break
        delete this.index.entries[victim.key]
        await this.backend.deleteFile(`${victim.key}${AUDIO_EXT}`)
        totalBytes -= victim.size
        dirty = true
      }
    }

    return dirty
  }

  async get(key: string): Promise<CachedAudioEntry | null> {
    return this.enqueue(async () => {
      await this.ensureIndex()
      const currentTime = this.now()
      const entry = this.index.entries[key]
      if (!entry) return null

      if (currentTime - entry.createdAt >= this.ttlMs) {
        delete this.index.entries[key]
        await this.backend.deleteFile(`${key}${AUDIO_EXT}`)
        await this.saveIndex()
        return null
      }

      const data = await this.backend.readFile(`${key}${AUDIO_EXT}`)
      if (!data) {
        delete this.index.entries[key]
        await this.saveIndex()
        return null
      }

      entry.lastAccessedAt = currentTime
      await this.saveIndex()
      return {data, mimeType: entry.mimeType}
    })
  }

  async set(key: string, data: Uint8Array, mimeType: string): Promise<void> {
    return this.enqueue(async () => {
      await this.ensureIndex()
      const currentTime = this.now()

      if (data.byteLength > this.maxBytes) {
        return
      }

      await this.backend.writeFile(`${key}${AUDIO_EXT}`, data)
      this.index.entries[key] = {
        key,
        size: data.byteLength,
        mimeType,
        createdAt: currentTime,
        lastAccessedAt: currentTime
      }

      await this.evictExpiredAndOverLimit(currentTime)
      await this.saveIndex()
    })
  }

  async prune(): Promise<void> {
    return this.enqueue(async () => {
      await this.ensureIndex()
      const dirty = await this.evictExpiredAndOverLimit(this.now())
      if (dirty) {
        await this.saveIndex()
      }
    })
  }
}

export class BrowserOpfsBackend implements CacheDirectoryBackend {
  private readonly dirName: string
  private dirPromise: Promise<FileSystemDirectoryHandle> | null = null

  constructor(dirName = 'video-dubber-tts-cache') {
    this.dirName = dirName
  }

  private getDir(): Promise<FileSystemDirectoryHandle> {
    if (!this.dirPromise) {
      this.dirPromise = navigator.storage
        .getDirectory()
        .then((root) => root.getDirectoryHandle(this.dirName, {create: true}))
    }
    return this.dirPromise
  }

  async readFile(name: string): Promise<Uint8Array | null> {
    try {
      const dir = await this.getDir()
      const handle = await dir.getFileHandle(name)
      const file = await handle.getFile()
      return new Uint8Array(await file.arrayBuffer())
    } catch {
      return null
    }
  }

  async writeFile(name: string, data: Uint8Array): Promise<void> {
    const dir = await this.getDir()
    const handle = await dir.getFileHandle(name, {create: true})
    const writable = await handle.createWritable()
    const copy = new Uint8Array(data.byteLength)
    copy.set(data)
    await writable.write(copy)
    await writable.close()
  }

  async deleteFile(name: string): Promise<void> {
    try {
      const dir = await this.getDir()
      await dir.removeEntry(name)
    } catch {
      // Ignore missing entry
    }
  }

  async listFiles(): Promise<string[]> {
    const dir = await this.getDir()
    const names: string[] = []
    const iter = (dir as unknown as {keys?: () => AsyncIterable<string>}).keys?.()
    if (iter) {
      for await (const name of iter) {
        names.push(name)
      }
    }
    return names
  }
}

export function createBrowserAudioCache(options?: OpfsAudioCacheOptions): OpfsAudioCache | null {
  if (typeof navigator === 'undefined' || !navigator.storage?.getDirectory) {
    return null
  }
  return new OpfsAudioCache(new BrowserOpfsBackend(), options)
}
