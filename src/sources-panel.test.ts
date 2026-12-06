// @vitest-environment jsdom
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { createSourcesPanel } from './sources-panel'
import type { Source } from './catalog'

const { invokeMock } = vi.hoisted(() => ({ invokeMock: vi.fn() }))
vi.mock('@tauri-apps/api/core', () => ({ invoke: invokeMock }))

const source = (over: Partial<Source> = {}): Source => ({
  id: '1',
  name: 'CWA',
  url: 'https://books.example/opds',
  user: '',
  sync: false,
  version: '1.x',
  unchecked: false,
  hasPassword: false,
  ...over,
})

function page(syncOff = false, cloudReady = false) {
  const host = document.createElement('div')
  const panel = createSourcesPanel(host, { syncOff: () => syncOff, cloudReady: () => cloudReady, onSources: () => {} })
  return { host, panel }
}

describe('sources panel sync state', () => {
  beforeEach(() => {
    invokeMock.mockReset()
  })

  it('says when sync is turned off, without the badge', async () => {
    invokeMock.mockResolvedValue([source({ sync: true })])
    const { host, panel } = page(true)
    await panel.refresh()
    expect(host.textContent).toContain('Progress sync is turned off.')
    expect(host.querySelector('.badge')).toBeNull()
  })

  it('shows the badge for a sync source and stays quiet', async () => {
    invokeMock.mockResolvedValue([source({ sync: true })])
    const { host, panel } = page()
    await panel.refresh()
    expect(host.textContent).toContain('sync')
    expect(host.textContent).not.toContain('Progress sync is turned off.')
    expect(host.textContent).not.toContain('Nothing to sync through')
  })

  it('stays quiet when a cloud carries the sync', async () => {
    invokeMock.mockResolvedValue([source()])
    const { host, panel } = page(false, true)
    await panel.refresh()
    expect(host.textContent).not.toContain('Nothing to sync through')
  })

  it('says when nothing can sync', async () => {
    invokeMock.mockResolvedValue([source()])
    const { host, panel } = page()
    await panel.refresh()
    expect(host.textContent).toContain('Nothing to sync through')
    expect(host.querySelector('.badge')).toBeNull()
  })

  it('clears its own line when sync comes back', async () => {
    invokeMock.mockResolvedValue([source()])
    const host = document.createElement('div')
    let off = true
    const panel = createSourcesPanel(host, { syncOff: () => off, cloudReady: () => false, onSources: () => {} })
    await panel.refresh()
    expect(host.textContent).toContain('Progress sync is turned off.')
    off = false
    invokeMock.mockResolvedValue([source({ sync: true })])
    await panel.refresh()
    expect(host.textContent).not.toContain('Progress sync is turned off.')
  })
})

describe('a catalog without its password', () => {
  const badges = async (over: Partial<Source>) => {
    invokeMock.mockResolvedValue([source(over)])
    const { host, panel } = page()
    await panel.refresh()
    return [...host.querySelectorAll('.badge')].map(b => b.textContent)
  }

  it('is marked when it has a user', async () => {
    expect(await badges({ user: 'me' })).toEqual(['Password needed'])
    expect(await badges({ user: 'me', hasPassword: true })).toEqual([])
    expect(await badges({})).toEqual([])
  })
})

describe('catalog versions', () => {
  /** The inputs `save_catalog_source` was called with. */
  const saves = () => invokeMock.mock.calls.filter(([name]) => name === 'save_catalog_source').map(([, args]) => args.input)
  const button = (host: HTMLElement, text: string) => [...host.querySelectorAll('button')].find(b => b.textContent === text)!
  const submit = async (host: HTMLElement) => {
    host.querySelector('form')!.dispatchEvent(new Event('submit', { cancelable: true }))
    await vi.waitFor(() => expect(host.querySelector('.source-form')!.textContent).not.toContain('Looking for'))
  }
  const both = {
    kind: 'choose',
    options: [
      { version: '2.0', url: 'https://books.example/opds/v2', title: 'Books' },
      { version: '1.x', url: 'https://books.example/opds', title: 'Books' },
    ],
  }
  const answer = (outcomes: object[], sources: Source[] = []) =>
    invokeMock.mockImplementation(async name => (name === 'catalog_sources' ? sources : outcomes.shift()))

  beforeEach(() => {
    invokeMock.mockReset()
  })

  it('asks only when the server has both, and can keep both', async () => {
    answer([both, { kind: 'saved', warning: null }])
    const { host } = page()
    button(host, 'Add catalog…').click()
    const select = host.querySelector('select')!
    expect(select.parentElement!.hidden).toBe(true)
    await submit(host)
    expect(select.parentElement!.hidden).toBe(false)
    expect(select.selectedOptions[0].textContent).toBe('OPDS 2.0 (https://books.example/opds/v2)')
    expect(host.textContent).toContain('Books comes in several formats')
    select.selectedIndex = 2
    await submit(host)
    expect(saves().map(s => s.versions)).toEqual([null, ['2.0', '1.x']])
    expect(host.querySelector('form')!.hidden).toBe(true)
  })

  it('can keep a catalog whose server is out of reach', async () => {
    answer([{ kind: 'offline', message: "books.example doesn't answer" }, { kind: 'saved', warning: null }])
    const { host } = page()
    button(host, 'Add catalog…').click()
    expect(button(host, 'Save anyway').hidden).toBe(true)
    await submit(host)
    expect(host.querySelector('.source-form .error')!.textContent).toContain("books.example doesn't answer. You can save")
    button(host, 'Save anyway').click()
    await vi.waitFor(() => expect(host.querySelector('form')!.hidden).toBe(true))
    expect(saves().map(s => s.unchecked)).toEqual([false, true])
  })

  it('offers that only for what was tried, and never after a refused login', async () => {
    answer([{ kind: 'offline', message: 'timeout' }])
    const { host } = page()
    button(host, 'Add catalog…').click()
    await submit(host)
    expect(button(host, 'Save anyway').hidden).toBe(false)
    host.querySelector('input[type=url]')!.dispatchEvent(new Event('input', { bubbles: true }))
    expect(button(host, 'Save anyway').hidden).toBe(true)
    invokeMock.mockRejectedValue("books.example didn't accept the user name or password")
    await submit(host)
    expect(host.querySelector('.source-form .error')!.textContent).toContain("didn't accept")
    expect(button(host, 'Save anyway').hidden).toBe(true)
    expect(host.querySelector('form')!.hidden).toBe(false)
  })

  it('holds still while a save is on its way', async () => {
    answer([{ kind: 'saved', warning: null }])
    const { host } = page()
    button(host, 'Add catalog…').click()
    const form = host.querySelector('form')!
    form.dispatchEvent(new Event('submit', { cancelable: true }))
    expect(host.inert).toBe(true)
    form.dispatchEvent(new Event('submit', { cancelable: true }))
    await vi.waitFor(() => expect(host.inert).toBe(false))
    expect(saves()).toHaveLength(1)
  })

  it('shows and keeps the version of a saved catalog until its address changes', async () => {
    answer([both], [source({ version: '2.0' })])
    const { host, panel } = page()
    await panel.refresh()
    expect(host.textContent).toContain('OPDS 2.0 · https://books.example/opds')
    button(host, 'Edit').click()
    const select = host.querySelector('select')!
    expect(select.selectedOptions[0].textContent).toBe('OPDS 2.0')
    host.querySelector<HTMLInputElement>('input[type=url]')!.dispatchEvent(new Event('input'))
    expect(select.parentElement!.hidden).toBe(true)
    await submit(host)
    expect(saves()[0].versions).toBeNull()
    expect(select.options).toHaveLength(2)
  })
})
