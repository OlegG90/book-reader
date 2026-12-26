// @vitest-environment jsdom
import { describe, expect, it, vi } from 'vitest'
import { createToolsView } from './tools-view'

describe('createToolsView', () => {
  it('says whether Python is there, and has it picked', () => {
    const host = document.createElement('div')
    const pickPython = vi.fn()
    const view = createToolsView(host, { pickPython })
    const state = host.querySelector('[role=status]')!
    expect(state.textContent).toBe('Looking for Python…')

    view.show({ path: 'C:\\Python\\python.exe', version: '3.14' })
    expect(state.textContent).toContain('ready: they run with Python 3.14')
    expect(host.querySelector('.path')!.textContent).toBe('C:\\Python\\python.exe')

    view.show(null)
    expect(state.textContent).toContain('need Python 3.10 or later')
    expect(host.querySelector('.path')!.textContent).toBe('')
    host.querySelector('button')!.click()
    expect(pickPython).toHaveBeenCalledOnce()
  })
})
