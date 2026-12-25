// @vitest-environment jsdom
import { describe, expect, it } from 'vitest'
import { readSettings } from './settings'

describe('readSettings', () => {
  it('fills in every default', () => {
    const settings = readSettings({})
    expect(settings.flow).toBe('paginated')
    expect(settings.librarySort).toBe('author')
    expect(settings.libraryStatus).toBe('all')
    expect(settings.libraryAddMode).toBe('move')
    expect(settings.savePositions).toBe(true)
    expect(settings.offerLibrary).toBe(true)
    expect(settings.pureBlack).toBe(false)
    expect(settings.volumeKeys).toBe(false)
    expect(settings.brightnessSwipe).toBe(true)
    expect(settings.historyLength).toBe(3)
    expect(settings.uiFont).toBe('classic')
  })

  it('keeps what was stored', () => {
    const settings = readSettings({ flow: 'scrolled', pureBlack: true, volumeKeys: true, historyLength: 5, librarySort: 'title', disabledModules: ['format:fb2'] })
    expect(settings.flow).toBe('scrolled')
    expect(settings.pureBlack).toBe(true)
    expect(settings.volumeKeys).toBe(true)
    expect(settings.historyLength).toBe(5)
    expect(settings.librarySort).toBe('title')
    expect(settings.disabledModules).toEqual(['format:fb2'])
  })

  it('tolerates a corrupt disabledModules', () => {
    expect(readSettings({ disabledModules: 'fb2' }).disabledModules).toEqual([])
    expect(readSettings({ disabledModules: ['format:fb2', 42, null] }).disabledModules).toEqual(['format:fb2'])
  })

  it('covers exactly the known keys', () => {
    // A new key needs a default here (and only here): the backend stores
    // settings opaquely, and appearance keys default in reader-core.
    expect(Object.keys(readSettings({})).sort()).toEqual(
      ['booksWifiOnly', 'brightnessSwipe', 'disabledModules', 'flow', 'font', 'fontSize', 'historyLength', 'libraryAddMode', 'libraryLayout', 'librarySort', 'libraryStatus', 'libraryToTray', 'lineHeight', 'lineLength', 'offerLibrary', 'pureBlack', 'recentLayout', 'savePositions', 'seriesLayout', 'swipePages', 'swipePanels', 'theme', 'uiFont', 'volumeKeys'],
    )
  })

  it('falls back on unknown values', () => {
    const settings = readSettings({ flow: 'sideways', librarySort: 'colour', historyLength: 99, uiFont: 'comic sans' })
    expect(settings.flow).toBe('paginated')
    expect(settings.librarySort).toBe('author')
    expect(settings.historyLength).toBe(3)
    expect(settings.uiFont).toBe('classic')
  })
})
