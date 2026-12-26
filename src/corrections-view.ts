import { invoke } from '@tauri-apps/api/core'
import { el, type BookView, type TextSelection } from 'reader-core'
import { askText, closePopup, showMenu } from './book-menu'
import { bookmarkLabel } from './bookmarks'
import { correctionLabel, inBookOrder, isCorrectable, oneLine, overlapping, type Correction } from './corrections'
import { $ } from './dom'

export interface CorrectionsDeps {
  book(): BookView | null
  closePanels(): void
  showError(title: string, error: unknown): void
}

/** How far the button stands from the selected text; the phone's own handles hang below it. */
const BUTTON_GAP_PX = matchMedia('(pointer: coarse)').matches ? 32 : 8
const EDGE_PX = 8

/**
 * The corrections of the open book: the button beside selected text, the
 * lines under what was corrected with their menu, and the drawer's list.
 */
export function createCorrectionsView(deps: CorrectionsDeps) {
  let list: Correction[] = []
  let fingerprint = ''
  /** `--no-save` windows show the corrections and change none. */
  let readOnly = false
  /** Corrections whose text isn't at its place in this book, as far as the chapters shown tell. */
  let missing = new Set<string>()
  /** How many times the list was shown: one read before the last is out of date. */
  let shown = 0
  let selected: TextSelection | null = null
  /** Where the book was when the text was selected: a page turn takes the button away. */
  let selectedAt: number | undefined

  const button = $('correct-button')
  // The press must not take the selection away before the click.
  button.addEventListener('pointerdown', e => e.preventDefault())
  button.addEventListener('click', () => void correctSelection())

  /** Shows a book's corrections as it opens. */
  async function open(of: string, noSave: boolean) {
    const book = deps.book()
    const stored = await invoke<Correction[]>('get_corrections', { fingerprint: of }).catch((e): Correction[] => {
      console.error(e)
      return []
    })
    // Another book opened meanwhile: its own open() shows its corrections.
    if (deps.book() !== book) return
    fingerprint = of
    readOnly = noSave
    show(stored)
  }

  /** Corrections changed in another window or on another device: the open book shows them. */
  async function refresh() {
    const of = fingerprint
    if (!of) return
    const before = shown
    const stored = await invoke<Correction[]>('get_corrections', { fingerprint: of }).catch(() => null)
    if (stored && before === shown) show(stored)
  }

  /** The book closed, and a menu or question about its text goes with it. */
  function close() {
    if (fingerprint) closePopup()
    fingerprint = ''
    select(null)
    show([])
  }

  /** Shows these corrections in the text and in the drawer. */
  function show(corrections: Correction[]) {
    shown++
    list = inBookOrder(corrections)
    missing = new Set(list.filter(c => missing.has(c.id)).map(c => c.id))
    render()
    deps.book()?.setMarks(list.map(({ id, cfi, text }) => ({ id, cfi, text })))
  }

  /** Text was selected in the book, or let go of: the button comes and goes. */
  function select(selection: TextSelection | null) {
    selected = selection && !readOnly && fingerprint && isCorrectable(selection) ? selection : null
    selectedAt = deps.book()?.view.lastLocation?.fraction
    button.hidden = !selected
    if (!selected) return
    const { width, height } = button.getBoundingClientRect()
    const { left, top, right, bottom } = selected.rect
    const below = bottom + BUTTON_GAP_PX
    button.style.left = `${Math.max(EDGE_PX, Math.min((left + right - width) / 2, innerWidth - width - EDGE_PX))}px`
    button.style.top = `${below + height + EDGE_PX <= innerHeight ? below : Math.max(EDGE_PX, top - height - EDGE_PX)}px`
  }

  /** The book moved: a button beside text of another page goes. */
  function moved(fraction: number) {
    if (selected && fraction !== selectedAt) select(null)
  }

  /** Asks how the selected text should read, and keeps it. */
  async function correctSelection() {
    const selection = selected
    const location = deps.book()?.view.lastLocation
    if (!selection || !location) return
    select(null)
    const known = overlapping(list, selection.cfi)
    if (known) await edit(known)
    else
      await edit({
        id: crypto.randomUUID(),
        cfi: selection.cfi,
        fraction: location.fraction,
        chapter: location.tocItem?.label?.trim() ?? '',
        text: selection.text,
        fix: oneLine(selection.text),
        before: selection.before,
        after: selection.after,
      })
    deps.book()?.clearSelection()
  }

  /** Asks how a correction should read; the book's own text again means there is nothing to correct. */
  async function edit(correction: Correction) {
    const of = fingerprint
    const answer = await askText({
      title: `Correct “${oneLine(correction.text)}”`,
      text: `…${correction.before}${correction.text}${correction.after}…`,
      label: 'It should read (leave it empty to take the text out)',
      value: correction.fix,
      confirm: 'Save',
    })
    const fix = answer?.trim()
    if (fix === undefined || of !== fingerprint) return
    if (fix !== oneLine(correction.text)) await change('save_correction', { correction: { ...correction, fix } })
    else if (list.some(c => c.id === correction.id)) await remove(correction)
  }

  /** Forgets a correction. */
  const remove = ({ id }: Correction) => change('delete_correction', { id })

  /** Has the backend keep a change, and shows the corrections it then has. */
  async function change(command: string, what: object) {
    const of = fingerprint
    try {
      const now = await invoke<Correction[]>(command, { fingerprint: of, ...what })
      if (of === fingerprint) show(now)
    } catch (e) {
      deps.showError("Can't keep the correction", e)
    }
  }

  /** A corrected place was clicked: what it should read, and what can be done with it. */
  function openMark(id: string, rect: DOMRect) {
    const correction = list.find(c => c.id === id)
    if (!correction) return
    showMenu(
      { x: rect.left, y: rect.bottom + EDGE_PX },
      readOnly
        ? []
        : [
            { label: 'Edit…', action: () => void edit(correction) },
            { label: 'Delete', danger: true, action: () => void remove(correction) },
          ],
      correctionLabel(correction),
    )
  }

  /** The chapter on screen doesn't have the text of these. */
  function markMissing(ids: string[]) {
    if (ids.every(id => missing.has(id))) return
    ids.forEach(id => missing.add(id))
    render()
  }

  /** What the list says when there is nothing in it. */
  function emptyNote() {
    if (deps.book()?.fixedLayout) return 'Corrections are for books whose text flows (EPUB, FB2), not for fixed pages.'
    if (readOnly) return 'No corrections. This window keeps none (--no-save).'
    return 'No corrections yet: select a wrong word in the book and choose Correct…'
  }

  /** Draws the drawer's Corrections tab and its count. */
  function render() {
    $('correction-count').textContent = list.length ? `(${list.length})` : ''
    $('corrections-empty').hidden = list.length > 0
    $('corrections-empty').textContent = emptyNote()
    $('correction-list').replaceChildren(
      ...list.map(correction =>
        el(
          'li',
          {},
          el(
            'button',
            {
              className: 'go',
              onclick: () => {
                deps.book()?.view.goTo(correction.cfi).catch(console.error)
                deps.closePanels()
              },
            },
            correctionLabel(correction),
            el('small', { className: 'muted', textContent: bookmarkLabel(correction) + (missing.has(correction.id) ? ' · not found in the text' : '') }),
          ),
          readOnly ? '' : el('button', { className: 'remove', textContent: '×', title: 'Delete correction', onclick: () => void remove(correction) }),
        ),
      ),
    )
  }

  return { open, refresh, close, select, moved, openMark, markMissing }
}
