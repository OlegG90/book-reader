// @vitest-environment jsdom
import { invoke } from '@tauri-apps/api/core'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import type { TextSelection } from 'reader-core'
import type { Correction } from './corrections'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }))
vi.stubGlobal('matchMedia', () => ({ matches: false }))
const { createCorrectionsView } = await import('./corrections-view')

const cfi = (from: number, to: number) => `epubcfi(/6/4!/4/2,/1:${from},/1:${to})`
const wrong: TextSelection = { cfi: cfi(4, 9), text: 'wrnog', before: 'The ', after: ' word', oneParagraph: true, rect: { left: 100, top: 100, right: 140, bottom: 120 } as DOMRect }
const kept: Correction = { id: 'k', cfi: cfi(20, 23), fraction: 0.2, chapter: 'One', text: 'teh', fix: 'the', before: '', after: '' }

/** The backend's corrections. */
let stored: Correction[]
const element = (id: string) => document.getElementById(id)!
const input = () => document.querySelector<HTMLInputElement>('dialog input')!
const press = (label: string) => [...document.querySelectorAll('button')].find(b => b.textContent === label)!.click()
const sent = (name: string) => vi.mocked(invoke).mock.calls.filter(([command]) => command === name).map(([, args]) => args)
const tick = () => new Promise(done => setTimeout(done, 0))

/** The view over an open book. */
async function setup(noSave = false) {
  const book = { setMarks: vi.fn(), clearSelection: vi.fn(), view: { lastLocation: { fraction: 0.4, tocItem: { label: 'Two' } }, goTo: vi.fn(async () => {}) } }
  const showError = vi.fn()
  const view = createCorrectionsView({ book: () => book as never, closePanels: vi.fn(), showError })
  await view.open('fp', noSave)
  return { book, view, showError }
}

beforeEach(() => {
  document.body.innerHTML = '<button id="correct-button" hidden>Correct…</button><span id="correction-count"></span><ol id="correction-list"></ol><p id="corrections-empty"></p>'
  HTMLDialogElement.prototype.showModal = function () { this.open = true }
  HTMLDialogElement.prototype.close = function () { this.open = false }
  stored = [kept]
  vi.mocked(invoke).mockReset().mockImplementation(async (command, args) => {
    const { correction, id } = (args ?? {}) as { correction?: Correction; id?: string }
    if (command === 'save_correction') stored = [...stored.filter(c => c.id !== correction!.id), correction!]
    if (command === 'delete_correction') stored = stored.filter(c => c.id !== id)
    return stored
  })
})

describe('corrections', () => {
  it('keeps what the selected text should read, and underlines it', async () => {
    const { book, view } = await setup()
    view.select(wrong)
    expect(element('correct-button').hidden).toBe(false)
    press('Correct…')
    expect(input().value).toBe('wrnog')
    input().value = ' wrong '
    press('Save')
    await tick()
    expect(sent('save_correction')).toEqual([{ fingerprint: 'fp', correction: expect.objectContaining({ cfi: wrong.cfi, text: 'wrnog', fix: 'wrong', fraction: 0.4, chapter: 'Two', before: 'The ' }) }])
    expect(book.setMarks.mock.lastCall![0].map((m: { text: string }) => m.text)).toEqual(['wrnog', 'teh'])
    expect(element('correction-count').textContent).toBe('(2)')
    expect(element('correct-button').hidden).toBe(true)
    expect(book.clearSelection).toHaveBeenCalled()
  })

  it('keeps nothing when the text stays the same or the reader cancels', async () => {
    const { view } = await setup()
    for (const answer of ['Save', 'Cancel']) {
      view.select(wrong)
      press('Correct…')
      press(answer)
      await tick()
    }
    expect(sent('save_correction')).toEqual([])
  })

  it('keeps nothing when text broken over two lines of the file stays as it reads', async () => {
    const { view } = await setup()
    view.select({ ...wrong, text: 'two\n  words' })
    press('Correct…')
    expect(input().value).toBe('two words')
    press('Save')
    await tick()
    expect(sent('save_correction')).toEqual([])
  })

  it('takes the menu and the question away with the book', async () => {
    const { view } = await setup()
    view.openMark('k', { left: 10, bottom: 20 } as DOMRect)
    view.close()
    expect(document.querySelector('.popup-menu')).toBeNull()
    await view.open('fp', false)
    view.select(wrong)
    press('Correct…')
    input().value = 'wrong'
    view.close()
    await tick()
    expect(document.querySelector('dialog')).toBeNull()
    expect(sent('save_correction')).toEqual([])
  })

  it('changes the correction a selection runs into, and forgets it once the text is right as it was', async () => {
    const { view } = await setup()
    view.select({ ...wrong, cfi: cfi(18, 23), text: 'a teh' })
    press('Correct…')
    expect(input().value).toBe('the')
    input().value = 'teh'
    press('Save')
    await tick()
    expect(sent('delete_correction')).toEqual([{ fingerprint: 'fp', id: 'k' }])
    expect(element('corrections-empty').hidden).toBe(false)
  })

  it('takes the text out when nothing is written', async () => {
    const { view } = await setup()
    view.select(wrong)
    press('Correct…')
    input().value = ''
    press('Save')
    await tick()
    expect(element('correction-list').textContent).toContain('wrnog → (taken out)')
  })

  it('offers a correction, on the text itself, to be changed or deleted', async () => {
    const { view } = await setup()
    view.openMark('k', { left: 10, bottom: 20 } as DOMRect)
    expect(document.querySelector('.popup-menu .heading')!.textContent).toBe('teh → the')
    press('Delete')
    await tick()
    expect(stored).toEqual([])
  })

  it("says when a correction's text isn't in the chapter", async () => {
    const { view } = await setup()
    view.markMissing(['k'])
    expect(element('correction-list').textContent).toContain('not found in the text')
    // A change to another one says nothing new about it.
    view.select(wrong)
    press('Correct…')
    input().value = 'wrong'
    press('Save')
    await tick()
    expect(element('correction-list').textContent).toContain('not found in the text')
  })

  it('takes the button away on a page turn', async () => {
    const { book, view } = await setup()
    view.select(wrong)
    view.moved(book.view.lastLocation.fraction)
    expect(element('correct-button').hidden).toBe(false)
    view.moved(0.5)
    expect(element('correct-button').hidden).toBe(true)
  })

  it('shows what another device changed, also under an open question', async () => {
    const { book, view } = await setup()
    view.openMark('k', { left: 10, bottom: 20 } as DOMRect)
    press('Edit…')
    const other = { ...kept, id: 'phone', cfi: cfi(30, 34), text: 'form', fix: 'from' }
    stored = [{ ...kept }, other]
    await view.refresh()
    expect(element('correction-list').textContent).toContain('form → from')
    expect(book.setMarks.mock.lastCall![0]).toHaveLength(2)
    // The book's own text again deletes the correction, though the list was read anew.
    input().value = 'teh'
    press('Save')
    await tick()
    expect(stored).toEqual([other])
  })

  it('drops a list read before a change made here', async () => {
    const { view } = await setup()
    let answer = (_: unknown) => {}
    vi.mocked(invoke).mockImplementationOnce(() => new Promise(resolve => (answer = resolve)))
    const refreshing = view.refresh()
    view.openMark('k', { left: 10, bottom: 20 } as DOMRect)
    press('Delete')
    await tick()
    answer([{ ...kept }])
    await refreshing
    expect(element('correction-list').textContent).not.toContain('→')
  })

  it('asks for nothing while no book is open', async () => {
    const { view } = await setup()
    view.close()
    vi.mocked(invoke).mockClear()
    await view.refresh()
    expect(invoke).not.toHaveBeenCalled()
  })

  it('changes nothing in a --no-save window', async () => {
    const { view } = await setup(true)
    view.select(wrong)
    expect(element('correct-button').hidden).toBe(true)
    view.openMark('k', { left: 10, bottom: 20 } as DOMRect)
    expect(document.querySelectorAll('.popup-menu button')).toHaveLength(0)
    expect(document.querySelectorAll('.remove')).toHaveLength(0)
  })

  it('says why a correction was not kept', async () => {
    const { view, showError } = await setup()
    vi.mocked(invoke).mockRejectedValue('The disk is full')
    view.select(wrong)
    press('Correct…')
    input().value = 'wrong'
    press('Save')
    await tick()
    expect(showError).toHaveBeenCalledWith("Can't keep the correction", 'The disk is full')
  })
})
