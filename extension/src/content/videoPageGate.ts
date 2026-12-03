import {extractVideoId} from './youtubeExtractor'

/**
 * True only on watch/shorts pages. Pollers and observers mount only here so
 * feed, channel, and homepage visits run no background work.
 */
export function shouldMountVideoPollers(href: string = location.href): boolean {
  return extractVideoId(href) !== null
}
