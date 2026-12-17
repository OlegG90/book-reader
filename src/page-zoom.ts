import type { BookView } from 'reader-core'

/** The scales the zoom steps between. */
const ZOOM_FACTORS = [0.5, 0.75, 1, 1.25, 1.5, 2, 3]
/** How close to a step a scale counts as being on it: a fitted page rarely lands on one exactly. */
const TOLERANCE = 0.01

/** The next scale up (1) or down (-1) from `current`; `current` itself past the last one. */
export function stepZoomFactor(current: number, direction: 1 | -1): number {
  const next =
    direction > 0 ? ZOOM_FACTORS.find(z => z > current + TOLERANCE) : [...ZOOM_FACTORS].reverse().find(z => z < current - TOLERANCE)
  return next ?? current
}

/**
 * The scale a fixed-layout book's page has on screen, also when it is fitted to
 * the window: the width it takes there against the width the page states. 1 when
 * no page states one (it is still loading, or the book gives the size elsewhere).
 */
export function shownZoom(book: BookView): number {
  if (typeof book.zoom === 'number') return book.zoom
  // Two pages may show side by side, one of them blank.
  for (const { doc } of book.view.renderer.getContents()) {
    const stated = /width=([\d.]+)/.exec(doc?.querySelector('meta[name="viewport"]')?.getAttribute('content') ?? '')
    const shown = doc?.defaultView?.frameElement?.getBoundingClientRect().width
    if (stated && shown) return shown / Number(stated[1])
  }
  return 1
}
