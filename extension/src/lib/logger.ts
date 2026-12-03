export type LogLevel = 'debug' | 'info' | 'warn' | 'error'

export interface LogEntry {
  timestamp: string
  level: LogLevel
  scope: string
  message: string
}

const MAX_LOG_ENTRIES = 100
const STORAGE_KEY = 'vd_debug_logs'
const entries: LogEntry[] = []

export function logEvent(level: LogLevel, scope: string, message: string): void {
  const entry: LogEntry = {
    timestamp: new Date().toISOString(),
    level,
    scope,
    message
  }
  entries.push(entry)
  if (entries.length > MAX_LOG_ENTRIES) {
    entries.splice(0, entries.length - MAX_LOG_ENTRIES)
  }

  console.debug(`[${level}] [${scope}] ${message}`)

  if (typeof chrome !== 'undefined' && chrome.storage?.session?.set) {
    void chrome.storage.session.set({[STORAGE_KEY]: [...entries]}).catch(() => undefined)
  }
}

export function getLogEntries(): LogEntry[] {
  return [...entries]
}

export function clearLogEntries(): void {
  entries.length = 0
}
