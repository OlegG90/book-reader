import { describe, expect, it } from 'vitest'
import { formatLabel, formatOff, findInLibrary, preferredFile, setFormats } from './catalog'
import type { ModuleInfo } from './settings-panel'

const module = (over: Partial<ModuleInfo> & { id: string }): ModuleInfo => ({
  kind: 'format',
  label: 'X',
  hint: 'X.',
  extensions: [],
  needsNetwork: false,
  optional: true,
  enabled: true,
  ...over,
})

describe('catalog', () => {
  it('prefers EPUB, then FB2, then PDF', () => {
    expect(preferredFile([{ href: 'a', format: 'fb2' }, { href: 'b', format: 'epub' }])?.href).toBe('b')
    expect(preferredFile([{ href: 'a', format: 'pdf' }, { href: 'b', format: 'fb2' }])?.href).toBe('b')
    expect(preferredFile([{ href: 'a', format: 'pdf' }])?.href).toBe('a')
    expect(preferredFile([])).toBeUndefined()
  })

  it('takes the order and labels from the backend list', () => {
    setFormats([
      module({ id: 'format:fb2', label: 'X-FB2', extensions: ['fb2.zip', 'fbz', 'fb2'] }),
      module({ id: 'format:epub', label: 'X-EPUB', extensions: ['epub'] }),
    ])
    expect(formatLabel('epub')).toBe('X-EPUB')
    expect(preferredFile([{ href: 'a', format: 'fb2' }, { href: 'b', format: 'epub' }])?.href).toBe('a')
    setFormats([
      module({ id: 'format:epub', label: 'EPUB', extensions: ['epub'] }),
      module({ id: 'format:fb2', label: 'FB2', extensions: ['fb2.zip', 'fbz', 'fb2'] }),
    ])
  })

  it('ignores an empty or foreign list', () => {
    setFormats([
      module({ id: 'format:epub', label: 'EPUB', extensions: ['epub'] }),
      module({ id: 'format:fb2', label: 'FB2', extensions: ['fb2.zip', 'fbz', 'fb2'] }),
      module({ id: 'capability:catalogs', kind: 'capability', label: 'X', extensions: [] }),
      module({ id: 'format:mobi', label: 'X-Mobi', extensions: ['mobi'] }),
    ])
    expect(formatLabel('epub')).toBe('EPUB')
    expect(preferredFile([{ href: 'a', format: 'fb2' }, { href: 'b', format: 'epub' }])?.href).toBe('b')
    setFormats([])
    expect(formatLabel('epub')).toBe('EPUB')
    expect(preferredFile([{ href: 'a', format: 'fb2' }, { href: 'b', format: 'epub' }])?.href).toBe('b')
  })

  it('skips a disabled format', () => {
    setFormats([
      module({ id: 'format:epub', label: 'EPUB', extensions: ['epub'], enabled: false }),
      module({ id: 'format:fb2', label: 'FB2', extensions: ['fb2.zip', 'fbz', 'fb2'] }),
    ])
    expect(formatOff('epub')).toBe(true)
    expect(preferredFile([{ href: 'a', format: 'epub' }, { href: 'b', format: 'fb2' }])?.href).toBe('b')
    expect(preferredFile([{ href: 'a', format: 'epub' }])).toBeUndefined()
    setFormats([
      module({ id: 'format:epub', label: 'EPUB', extensions: ['epub'] }),
      module({ id: 'format:fb2', label: 'FB2', extensions: ['fb2.zip', 'fbz', 'fb2'] }),
    ])
  })

  it('spots books the library seems to hold', () => {
    const library = [{ title: 'Захар Беркут', authors: ['Іван Якович Франко'], catalogName: null }]
    expect(findInLibrary({ title: 'захар  беркут', authors: ['Іван Франко'] }, library)).toBe(library[0])
    expect(findInLibrary({ title: 'Захар Беркут', authors: ['Someone Else'] }, library)).toBeUndefined()
    expect(findInLibrary({ title: 'Інша книга', authors: ['Іван Франко'] }, library)).toBeUndefined()
  })

  it('spots a book its catalog calls otherwise than its file does', () => {
    const library = [{ title: 'Анабасис Кира', authors: ['Ксенофонт'], catalogName: { title: 'Анабасис', authors: ['Ксенофонт'] } }]
    expect(findInLibrary({ title: 'Анабасис', authors: ['Ксенофонт'] }, library)).toBe(library[0])
    expect(findInLibrary({ title: 'Анабасис Кира', authors: ['Ксенофонт'] }, library)).toBe(library[0])
    expect(findInLibrary({ title: 'Анабасис', authors: ['Арріан'] }, library)).toBeUndefined()
  })
})
