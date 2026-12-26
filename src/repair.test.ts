// @vitest-environment jsdom
import { invoke } from '@tauri-apps/api/core'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { closePopup } from './book-menu'
import type { LibraryBook } from './library'
import { repairEpub } from './repair'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }))
const invokeMock = vi.mocked(invoke)

const book = { key: 'A/One.epub', title: 'One' } as LibraryBook
const dialog = () => document.querySelector('dialog')
const button = (label: string) => [...document.querySelectorAll('button')].find(b => b.textContent === label)!

/** The backend: looking at the book gives `report`, repairing it a copy. */
function backend(report: object) {
  invokeMock.mockImplementation((command: string) => Promise.resolve(command === 'check_epub' ? report : 'A/One (2).epub'))
}

const repaired = () => invokeMock.mock.calls.some(([command]) => command === 'repair_epub')

describe('repairEpub', () => {
  beforeEach(() => {
    invokeMock.mockReset()
    document.body.replaceChildren()
    // jsdom has no modal dialogs.
    HTMLDialogElement.prototype.showModal = function () { this.open = true }
    HTMLDialogElement.prototype.close = function () { this.open = false }
  })

  it('repairs a broken book once the reader agrees', async () => {
    backend({ status: 'broken', reason: '', paragraphs: 16957, broken: 10408 })
    const done = repairEpub(book)
    expect(dialog()!.textContent).toContain('Looking at “One”')
    // Esc or Back while it works: taken, and the dialog stays.
    expect(closePopup()).toBe(true)
    expect(dialog()).not.toBeNull()
    await vi.waitFor(() => expect(button('Repair')).toBeDefined())
    expect(dialog()!.textContent).toContain('10,408 of its 16,957 paragraphs')
    expect(repaired()).toBe(false)
    button('Repair').click()
    expect(await done).toBe('A/One (2).epub')
    expect(invokeMock).toHaveBeenLastCalledWith('repair_epub', { key: 'A/One.epub' })
    expect(dialog()).toBeNull()
    expect(closePopup()).toBe(false)
  })

  it('does nothing when the reader cancels', async () => {
    backend({ status: 'broken', reason: '', paragraphs: 100, broken: 50 })
    const done = repairEpub(book)
    await vi.waitFor(() => expect(button('Cancel')).toBeDefined())
    button('Cancel').click()
    expect(await done).toBeNull()
    expect(repaired()).toBe(false)
  })

  it('says that a sound book needs no repair', async () => {
    backend({ status: 'sound', reason: 'its paragraphs are whole (0 of 778 look broken)', paragraphs: 778, broken: 0 })
    const done = repairEpub(book)
    await vi.waitFor(() => expect(button('OK')).toBeDefined())
    expect(dialog()!.textContent).toContain('its paragraphs are whole')
    button('OK').click()
    expect(await done).toBeNull()
    expect(repaired()).toBe(false)
  })

  it('fails with the reason, leaving no dialog open', async () => {
    invokeMock.mockRejectedValue('It needs Python 3.10 or later')
    await expect(repairEpub(book)).rejects.toBe('It needs Python 3.10 or later')
    expect(dialog()).toBeNull()
  })
})
