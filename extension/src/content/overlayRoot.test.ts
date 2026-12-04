import {describe, expect, it} from 'vitest'
import {
  ensureOverlayAttached,
  findOverlayHost,
  isOverlayAttached,
  OVERLAY_ROOT_ATTR
} from './overlayRoot'

function makeChild(attrs: Record<string, string> = {}) {
  const attribs = {...attrs}
  return {
    getAttribute: (k: string) => attribs[k] ?? null,
    setAttribute: (k: string, v: string) => {
      attribs[k] = v
    }
  }
}

function makeHost(contents: unknown[] = []) {
  const children = [...contents]
  return {
    children,
    appendChild(el: unknown) {
      if (!children.includes(el)) children.push(el)
      return el
    },
    contains(el: unknown) {
      return children.includes(el)
    },
    querySelector: () => null
  }
}

function makeDoc(host: ReturnType<typeof makeHost>) {
  return {
    body: host,
    querySelector: () => host,
    createElement: () => makeChild()
  }
}

describe('overlayRoot', () => {
  it('prefers the player host over document.body', () => {
    const playerHost = makeHost()
    const body = makeHost()
    const doc = {body, querySelector: () => playerHost, createElement: () => makeChild()}
    expect(findOverlayHost(doc as unknown as Document)).toBe(playerHost)
  })

  it('reports a swapped-player orphan as detached', () => {
    const oldHost = makeHost()
    const root = makeChild({[OVERLAY_ROOT_ATTR]: 'true'})
    oldHost.appendChild(root)
    const newHost = makeHost()
    const doc = {
      body: newHost,
      querySelector: () => newHost,
      createElement: () => makeChild()
    }
    // Root is still connected to the DOM but under the stale host.
    expect(newHost.contains(root)).toBe(false)
    expect(isOverlayAttached(root as unknown as Element, doc as unknown as Document)).toBe(
      false
    )
    void oldHost
  })

  it('re-attaches an orphaned root under the current host', () => {
    const currentHost = makeHost()
    const root = makeChild({[OVERLAY_ROOT_ATTR]: 'true'})
    const doc = makeDoc(currentHost)
    expect(ensureOverlayAttached(root as unknown as Element, doc as unknown as Document)).toBe(
      true
    )
    expect(currentHost.contains(root)).toBe(true)
  })
})
