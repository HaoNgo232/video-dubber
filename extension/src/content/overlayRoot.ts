/**
 * Helpers for keeping the overlay root attached across YouTube SPA player
 * swaps. Kept free of react-dom so unit tests can import it under node.
 */

export const OVERLAY_ROOT_ATTR = 'data-video-dubber-root'

export const OVERLAY_ROOT_STYLE =
  'all: initial !important; position: absolute !important; inset: 0 !important; pointer-events: none !important; z-index: 60 !important;'

export function findOverlayHost(doc: Document = document): Element {
  return (
    doc.querySelector('#movie_player, #shorts-player, .html5-video-player') ?? doc.body
  )
}

export function createOverlayRoot(doc: Document = document): HTMLDivElement {
  const rootDiv = doc.createElement('div')
  rootDiv.setAttribute(OVERLAY_ROOT_ATTR, 'true')
  rootDiv.style.cssText = OVERLAY_ROOT_STYLE
  return rootDiv
}

/**
 * True when the overlay root is still attached under the current player host.
 * A detached-but-connected node (after a player swap) counts as orphaned.
 */
export function isOverlayAttached(root: Element, doc: Document = document): boolean {
  return findOverlayHost(doc).contains(root) && root.getAttribute(OVERLAY_ROOT_ATTR) === 'true'
}

/**
 * Re-attaches an orphaned root under the current player host. Returns true
 * when the root ends up attached.
 */
export function ensureOverlayAttached(root: Element, doc: Document = document): boolean {
  if (isOverlayAttached(root, doc)) return true
  findOverlayHost(doc).appendChild(root)
  return isOverlayAttached(root, doc)
}
