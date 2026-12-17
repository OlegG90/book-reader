import { describe, expect, it } from 'vitest'
import type { BookView } from 'reader-core'
import { shownZoom, stepZoomFactor } from './page-zoom'

/** A page `stated` wide in the file and `shown` px wide on screen. */
const page = (stated: number, shown: number) => ({
  doc: {
    querySelector: () => ({ getAttribute: () => `width=${stated}, height=792` }),
    defaultView: { frameElement: { getBoundingClientRect: () => ({ width: shown }) } },
  },
})
const blank = { doc: { querySelector: () => null } }

/** A fixed-layout book at `zoom` with these pages on screen. */
const book = (zoom: BookView['zoom'], ...pages: object[]) => ({ zoom, view: { renderer: { getContents: () => pages } } }) as unknown as BookView

describe('page zoom', () => {
  it('steps between the scales and stops at the ends', () => {
    expect(stepZoomFactor(1, 1)).toBe(1.25)
    expect(stepZoomFactor(1, -1)).toBe(0.75)
    expect(stepZoomFactor(3, 1)).toBe(3)
    expect(stepZoomFactor(0.5, -1)).toBe(0.5)
  })

  it('steps on from a fitted page the way it was asked to', () => {
    expect(stepZoomFactor(1.36, 1)).toBe(1.5)
    expect(stepZoomFactor(1.36, -1)).toBe(1.25)
    expect(stepZoomFactor(0.59, -1)).toBe(0.5)
    // A page smaller or bigger than every step stays as it is.
    expect(stepZoomFactor(0.4, -1)).toBe(0.4)
    expect(stepZoomFactor(3.4, 1)).toBe(3.4)
  })

  it('reads the scale a fitted page has on screen', () => {
    expect(shownZoom(book('fit-page', page(612, 918)))).toBeCloseTo(1.5)
    expect(shownZoom(book('fit-page', blank, page(612, 918)))).toBeCloseTo(1.5)
    expect(shownZoom(book(2, page(612, 918)))).toBe(2)
    expect(shownZoom(book('fit-width', blank))).toBe(1)
  })
})
